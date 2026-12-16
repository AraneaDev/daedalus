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
    grant.require_file_owner().map_err(|_| denied())?;
    if registry
        .managed_runner
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Err(denied());
    }
    if let Some(state) = registry.state_path()
        && enabled(state, machine)
    {
        return Ok(state);
    }
    Err(denied())
}

fn enabled(state: &Path, machine: &str) -> bool {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Policy {
        enabled: bool,
        machine: String,
    }
    super::machine_policy::load::<Policy>(state, ".commands.json", 4096)
        .is_some_and(|policy| policy.enabled && policy.machine == machine)
}

#[cfg(windows)]
fn local_drive_path(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', rest @ ..]
        if drive.is_ascii_alphabetic() && !rest.contains(&b':'))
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
            || !(1..=128).contains(&command.machine.len())
            || !command
                .machine
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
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
    let command = review
        .ok_or_else(denied)?
        .consume(registry, grant, challenge)?;
    crate::process::one_shot::run(command)
        .await
        .map(ResponsePayload::MachineCommandOutput)
        .map_err(|error| ProtoError::IoError(error.to_string()))
}

#[cfg(test)]
mod owner_command_bound {
    #[cfg(windows)]
    use super::super::machine_windows::protect_fixture;
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[cfg(unix)]
    #[test]
    fn policy_is_private_per_server_and_machine() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let state = root.join("one");
        let policy = dir.path().join("one.commands.json");
        assert!(!enabled(&state, "lab"));
        fs::write(&policy, r#"{"machine":"lab","enabled":true}"#).unwrap();
        fs::set_permissions(&policy, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!enabled(&state, "lab"));
        fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(enabled(&state, "lab"));
        assert!(!enabled(&state, "other"));
        symlink(&root, root.join("link")).unwrap();
        assert!(!enabled(&root.join("link/one"), "lab"));
        fs::set_permissions(&root, fs::Permissions::from_mode(0o770)).unwrap();
        assert!(!enabled(&state, "lab"));
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&policy, dir.path().join("two.commands.json")).unwrap();
        assert!(!enabled(&root.join("two"), "lab"));
        fs::write(&policy, r#"{"machine":"lab","enabled":false}"#).unwrap();
        assert!(!enabled(&state, "lab"));
    }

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
