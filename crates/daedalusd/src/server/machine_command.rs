use super::action_auth::Grant;
use crate::registry::Registry;
use daedalus_proto::{ProtoError, ResponsePayload, rpc::MachineCommand};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(super) struct Review {
    // Confirmation carries only the challenge. Never accept replacement
    // arguments or a different directory after the owner has reviewed them.
    command: MachineCommand,
    owner: Grant,
    instance: PathBuf,
    challenge: Uuid,
    expires: Instant,
}

fn denied() -> ProtoError {
    ProtoError::Unauthorized("Machine commands require owner authentication and explicit enablement on the target server.".into())
}

fn authorize<'a>(
    registry: &'a Registry,
    grant: Grant,
    machine: &str,
) -> Result<&'a Path, ProtoError> {
    use super::machine_policy::{self, Permission};
    machine_policy::authorize(registry, grant, machine, Permission::Command)?;
    registry.state_path().ok_or_else(denied)
}

#[cfg(windows)]
fn local_drive_path(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', rest @ ..]
        if drive.is_ascii_alphabetic() && !rest.contains(&b':'))
}

#[cfg(windows)]
fn pin_command_paths(
    command: &MachineCommand,
) -> Result<super::machine_windows::CommandPaths, ProtoError> {
    super::machine_windows::command_paths(Path::new(&command.argv[0]), Path::new(&command.directory))
        .map_err(|_| ProtoError::InvalidRequest("Use existing, exact-case paths on fixed local drives without junctions or symbolic links.".into()))
}

impl Review {
    pub(super) fn prepare(
        registry: &Registry,
        grant: Grant,
        command: MachineCommand,
    ) -> Result<Self, ProtoError> {
        let instance = authorize(registry, grant, &command.machine)?;
        #[cfg(windows)]
        if !local_drive_path(&command.directory) {
            return Err(ProtoError::InvalidRequest("Specify --directory with a drive-qualified working directory on the Windows machine.".into()));
        }
        if !(1..=60).contains(&command.timeout_seconds)
            || command.argv.len() > 256
            || command
                .argv
                .first()
                .is_none_or(|s| !Path::new(s).is_absolute())
            || !Path::new(&command.directory).is_absolute()
            || command.directory.contains('\0')
            || command.directory.len() > 4096
            || command.argv.iter().any(|arg| arg.contains('\0'))
            || command.argv.iter().map(String::len).sum::<usize>() > 32768
        {
            return Err(ProtoError::InvalidRequest("Expected a machine ID, absolute program and working directory (up to 4 KiB for the directory), up to 256 arguments (32 KiB total) and a timeout of 1–60 seconds.".into()));
        }
        // A batch file would introduce a command interpreter and its own
        // quoting rules. Only launch a native executable by its full name.
        #[cfg(windows)]
        if !local_drive_path(&command.argv[0])
            || !Path::new(&command.argv[0])
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(ProtoError::InvalidRequest(
                "Windows commands require a drive-qualified path to a native .exe.".into(),
            ));
        }
        #[cfg(windows)]
        drop(pin_command_paths(&command)?);
        Ok(Self {
            command,
            instance: instance.to_owned(),
            owner: grant,
            challenge: Uuid::new_v4(),
            expires: Instant::now() + Duration::from_secs(60),
        })
    }

    pub(super) fn response(&self) -> ResponsePayload {
        ResponsePayload::MachineCommandReview {
            challenge: self.challenge,
            command: self.command.clone(),
        }
    }

    fn consume(
        self,
        registry: &Registry,
        grant: Grant,
        challenge: Uuid,
    ) -> Result<MachineCommand, ProtoError> {
        if challenge != self.challenge
            || self.owner != grant
            || authorize(registry, grant, &self.command.machine)? != self.instance
            || Instant::now() >= self.expires
        {
            return Err(denied());
        }
        Ok(self.command)
    }
}

pub(super) async fn confirm(
    registry: &Registry,
    grant: Grant,
    review: Option<Review>,
    challenge: Uuid,
) -> Result<ResponsePayload, ProtoError> {
    let review = review.ok_or_else(denied)?;
    // Reopen after interactive review and keep both paths pinned through
    // process creation. Recheck the grant, policy and deadline before launch.
    #[cfg(windows)]
    let _paths = pin_command_paths(&review.command)?;
    let command = review.consume(registry, grant, challenge)?;
    crate::process::one_shot::run(command)
        .await
        .map(ResponsePayload::MachineCommandOutput)
        .map_err(|error| ProtoError::IoError(error.to_string()))
}

/// A stream review lives only on this stack, never in the captured-command
/// slot. Its only valid continuation is a stream confirmation on this socket.
pub(super) async fn stream(
    socket: &mut daedalus_proto::transport::IpcStream,
    registry: &Registry,
    credentials: &super::action_auth::Credentials,
    grant: Grant,
    id: u64,
    command: MachineCommand,
) -> Result<(), daedalus_proto::CodecError> {
    use daedalus_proto::{
        ClientMessage, Request, ServerMessage, read_frame_with_limit, write_frame,
    };
    let owner = || credentials.revalidate(grant);
    let review = match owner().and_then(|_| Review::prepare(registry, grant, command)) {
        Ok(review) => review,
        Err(error) => {
            return write_frame(
                socket,
                &ServerMessage::Response {
                    id,
                    result: Err(error),
                },
            )
            .await;
        }
    };
    let confirmation = async {
        write_frame(
            socket,
            &ServerMessage::Response {
                id,
                result: Ok(review.response()),
            },
        )
        .await?;
        read_frame_with_limit::<_, Request>(socket, 1024).await
    };
    let Ok(Ok(Some(Request {
        id,
        payload: ClientMessage::ConfirmMachineStream { challenge },
    }))) = tokio::time::timeout(Duration::from_secs(60), confirmation).await
    else {
        return Ok(());
    };
    #[cfg(windows)]
    let Ok(_paths) = pin_command_paths(&review.command) else {
        return Ok(());
    };
    let Ok(command) = owner().and_then(|_| review.consume(registry, grant, challenge)) else {
        return write_frame(
            socket,
            &ServerMessage::Response {
                id,
                result: Err(denied()),
            },
        )
        .await;
    };
    let machine = command.machine.clone();
    let revoked = async {
        loop {
            if owner().is_err() || authorize(registry, grant, &machine).is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    tokio::select! {
        biased;
        _ = revoked => Ok(()),
        result = async {
            write_frame(socket, &ServerMessage::Response { id, result: Ok(ResponsePayload::Ok) }).await?;
            crate::process::stream::run(command, socket).await
        } => result,
    }
}

#[cfg(test)]
mod owner_command_bound {
    #[cfg(windows)]
    use super::super::machine_windows::protect_fixture;
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[cfg(windows)]
    #[test]
    #[ignore = "spawned to check literal arguments and working directory"]
    fn write_marker() {
        use std::io::Write;
        if std::env::args().any(|arg| arg == "$literal") {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open("marker")
                .unwrap();
            file.write_all(b"$literal").unwrap();
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn junction_swap_after_review_blocks_both_command_paths() {
        use crate::{
            persistence::StateStore,
            shell_integration::ShellIntegration,
            supervisor::{IsolationMode, Supervisor},
        };
        use daedalus_proto::actions::ActionOrigin;

        let dir = tempfile::tempdir().unwrap();
        let root =
            daedalus_proto::strip_windows_verbatim_prefix(dir.path().canonicalize().unwrap());
        protect_fixture(&root);
        let policy = root.join("state.commands.json");
        fs::write(&policy, r#"{"machine":"lab","enabled":true}"#).unwrap();
        protect_fixture(&policy);
        let registry = Registry::new_with_state_store(
            Supervisor::with_mode(IsolationMode::WindowsProcessTree),
            ShellIntegration::prepare(&root).unwrap(),
            tokio::sync::broadcast::channel(16).0,
            Some(StateStore::acquire(root.join("state")).unwrap()),
        );
        let owner = Grant::full(ActionOrigin::HumanAuthenticated);
        let alias = root.join("bin");
        fs::create_dir(&alias).unwrap();
        let file = alias.join("tool.exe");
        fs::write(&file, b"fixture").unwrap();
        fs::hard_link(&file, root.join("tool.exe")).unwrap();
        let prepare = |program: &Path, directory: &Path| {
            Review::prepare(
                &registry,
                owner,
                MachineCommand {
                    machine: "lab".into(),
                    directory: directory.to_str().unwrap().into(),
                    argv: vec![program.to_str().unwrap().into()],
                    timeout_seconds: 3,
                },
            )
        };
        let executable = prepare(&file, &root).unwrap();
        let directory = prepare(&root.join("tool.exe"), &alias).unwrap();
        fs::rename(&alias, root.join("original")).unwrap();
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J", "bin", "original"])
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
        assert!(alias.join("tool.exe").is_file());
        assert!(prepare(&file, &root).is_err());
        assert!(prepare(&root.join("tool.exe"), &alias).is_err());
        for review in [executable, directory] {
            let challenge = review.challenge;
            assert!(matches!(
                confirm(&registry, owner, Some(review), challenge).await,
                Err(ProtoError::InvalidRequest(_))
            ));
        }
    }

    #[tokio::test]
    async fn only_the_original_owner_instance_and_unexpired_review_can_launch_once() {
        use crate::{
            persistence::StateStore,
            shell_integration::ShellIntegration,
            supervisor::{IsolationMode, Supervisor},
        };
        use daedalus_proto::actions::ActionOrigin;

        let dir = tempfile::tempdir().unwrap();
        let root =
            daedalus_proto::strip_windows_verbatim_prefix(dir.path().canonicalize().unwrap());
        #[cfg(unix)]
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        #[cfg(windows)]
        protect_fixture(&root);
        let registry = |store| {
            Registry::new_with_state_store(
                #[cfg(unix)]
                Supervisor::with_mode(IsolationMode::PgidFallback),
                #[cfg(windows)]
                Supervisor::with_mode(IsolationMode::WindowsProcessTree),
                ShellIntegration::prepare(&root).unwrap(),
                tokio::sync::broadcast::channel(16).0,
                Some(store),
            )
        };
        // Use the daemon's real state acquisition path, including Windows
        // verbatim-prefix normalization, before looking up the private policy.
        let one =
            registry(StateStore::acquire(dir.path().canonicalize().unwrap().join("one")).unwrap());
        assert_eq!(one.state_path().unwrap(), root.join("one"));
        let two = registry(StateStore::new(root.join("two")));
        let owner = Grant::full(ActionOrigin::HumanAuthenticated);
        let shared = Grant::full(ActionOrigin::DaemonRpc);
        let command = MachineCommand {
            machine: "lab".into(),
            directory: root.to_str().unwrap().into(),
            #[cfg(windows)]
            argv: vec![
                daedalus_proto::strip_windows_verbatim_prefix(std::env::current_exe().unwrap())
                    .to_str()
                    .unwrap()
                    .into(),
                "--ignored".into(),
                "--exact".into(),
                "server::machine_command::owner_command_bound::write_marker".into(),
                "--skip".into(),
                "$literal".into(),
            ],
            #[cfg(unix)]
            argv: vec![
                "/bin/sh".into(),
                "-c".into(),
                r#"printf %s "$1" >> marker"#.into(),
                "sh".into(),
                "$literal".into(),
            ],
            timeout_seconds: 3,
        };
        let prepare = || Review::prepare(&one, owner, command.clone());
        assert!(prepare().is_err());
        for name in ["one", "two"] {
            let path = root.join(format!("{name}.commands.json"));
            fs::write(&path, r#"{"machine":"lab","enabled":true}"#).unwrap();
            #[cfg(unix)]
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
            #[cfg(windows)]
            protect_fixture(&path);
        }
        assert!(Review::prepare(&one, shared, command.clone()).is_err());
        assert!(
            Review::prepare(
                &one,
                Grant::full(ActionOrigin::AutomationAuthenticated),
                command.clone()
            )
            .is_err()
        );
        assert!(
            Review::prepare(
                &one,
                owner,
                MachineCommand {
                    machine: "other".into(),
                    ..command.clone()
                }
            )
            .is_err()
        );
        #[cfg(windows)]
        for program in [
            r"C:\file.cmd",
            r"C:\file.bat",
            r"C:\file:stream.exe",
            r"\\host\share\app.exe",
        ] {
            let mut invalid = command.clone();
            invalid.argv[0] = program.into();
            assert!(matches!(
                Review::prepare(&one, owner, invalid),
                Err(ProtoError::InvalidRequest(_))
            ));
        }
        #[cfg(windows)]
        for directory in ["/", r"C:relative", r"\\host\share", r"C:\folder:stream"] {
            let mut invalid = command.clone();
            invalid.directory = directory.into();
            assert!(matches!(
                Review::prepare(&one, owner, invalid),
                Err(ProtoError::InvalidRequest(_))
            ));
        }
        for directory in ["", "relative", "/bad\0path"] {
            assert!(
                Review::prepare(
                    &one,
                    owner,
                    MachineCommand {
                        directory: directory.into(),
                        ..command.clone()
                    }
                )
                .is_err()
            );
        }
        let review = prepare().unwrap();
        let challenge = review.challenge;
        assert!(confirm(&two, owner, Some(review), challenge).await.is_err());
        let review = prepare().unwrap();
        let challenge = review.challenge;
        assert!(
            confirm(&one, shared, Some(review), challenge)
                .await
                .is_err()
        );
        let mut expired = prepare().unwrap();
        expired.expires = Instant::now();
        let challenge = expired.challenge;
        assert!(
            confirm(&one, owner, Some(expired), challenge)
                .await
                .is_err()
        );
        let review = prepare().unwrap();
        let mut changed = command.clone();
        changed.argv.push("changed".into());
        changed.directory = root.parent().unwrap().to_str().unwrap().into();
        let altered = Review::prepare(&one, owner, changed).unwrap();
        assert!(
            confirm(&one, owner, Some(review), altered.challenge)
                .await
                .is_err()
        );
        let review = prepare().unwrap();
        let challenge = review.challenge;
        let policy = root.join("one.commands.json");
        fs::write(&policy, r#"{"machine":"lab","enabled":false}"#).unwrap();
        assert!(confirm(&one, owner, Some(review), challenge).await.is_err());
        assert!(!root.join("marker").exists());

        fs::write(&policy, r#"{"machine":"lab","enabled":true}"#).unwrap();
        let review = prepare().unwrap();
        let challenge = review.challenge;
        assert!(
            matches!(confirm(&one, owner, Some(review), challenge).await,
            Ok(ResponsePayload::MachineCommandOutput(output)) if output.exit_code == Some(0))
        );
        assert!(confirm(&one, owner, None, challenge).await.is_err());
        assert_eq!(fs::read(root.join("marker")).unwrap(), b"$literal");
        assert!(one.list_workspaces().await.is_empty());
    }
}
