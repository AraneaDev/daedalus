use super::action_auth::Grant;
use crate::registry::Registry;
use daedalus_proto::{ProtoError, ResponsePayload, actions::ActionOrigin, rpc::MachineCommand};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(super) struct Review {
    command: MachineCommand,
    challenge: Uuid,
    expires: Instant,
}

fn denied() -> ProtoError {
    ProtoError::Unauthorized("Machine commands require owner authentication and explicit enablement on the target server.".into())
}

fn authorize(registry: &Registry, grant: Grant, machine: &str) -> Result<(), ProtoError> {
    if grant != Grant::full(ActionOrigin::HumanAuthenticated)
        || registry
            .managed_runner
            .load(std::sync::atomic::Ordering::Acquire)
    {
        return Err(denied());
    }
    #[cfg(unix)]
    if let Some(state) = registry.state_path()
        && enabled(state, machine)
    {
        return Ok(());
    }
    #[cfg(not(unix))]
    let _ = machine;
    Err(denied())
}

#[cfg(unix)]
fn enabled(state: &std::path::Path, machine: &str) -> bool {
    use std::{
        fs::File,
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Policy {
        enabled: bool,
        machine: String,
    }
    fn load(state: &std::path::Path) -> Option<Policy> {
        let mut path = state.as_os_str().to_owned();
        path.push(".commands.json");
        let file = File::options()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file()
            || meta.uid() != nix::unistd::geteuid().as_raw()
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
        {
            return None;
        }
        let mut data = Vec::new();
        file.take(4097).read_to_end(&mut data).ok()?;
        if data.len() > 4096 {
            return None;
        }
        serde_json::from_slice(&data).ok()
    }
    load(state).is_some_and(|policy| policy.enabled && policy.machine == machine)
}

impl Review {
    pub(super) fn prepare(
        registry: &Registry,
        grant: Grant,
        command: MachineCommand,
    ) -> Result<Self, ProtoError> {
        authorize(registry, grant, &command.machine)?;
        if !(1..=60).contains(&command.timeout_seconds)
            || !(1..=128).contains(&command.machine.len())
            || !command
                .machine
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || command.argv.len() > 256
            || command.argv.first().is_none_or(|s| !s.starts_with('/'))
            || command.argv.iter().any(|arg| arg.contains('\0'))
            || command.argv.iter().map(String::len).sum::<usize>() > 32768
        {
            return Err(ProtoError::InvalidRequest("Expected a machine ID, absolute program path, up to 256 arguments (32 KiB total) and a timeout of 1–60 seconds.".into()));
        }
        Ok(Self {
            command,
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

    fn consume(self, challenge: Uuid) -> Result<MachineCommand, ProtoError> {
        if challenge != self.challenge || Instant::now() >= self.expires {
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
    let command = review.ok_or_else(denied)?.consume(challenge)?;
    authorize(registry, grant, &command.machine)?;
    #[cfg(unix)]
    {
        crate::process::one_shot::run(command)
            .await
            .map(ResponsePayload::MachineCommandOutput)
            .map_err(|error| ProtoError::IoError(error.to_string()))
    }
    #[cfg(not(unix))]
    Err(denied())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    #[test]
    fn policy_is_private_per_server_and_machine() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("one");
        let policy = dir.path().join("one.commands.json");
        assert!(!enabled(&state, "lab"));
        fs::write(&policy, r#"{"machine":"lab","enabled":true}"#).unwrap();
        fs::set_permissions(&policy, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!enabled(&state, "lab"));
        fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(enabled(&state, "lab"));
        assert!(!enabled(&state, "other"));
        symlink(&policy, dir.path().join("two.commands.json")).unwrap();
        assert!(!enabled(&dir.path().join("two"), "lab"));
        fs::write(&policy, r#"{"machine":"lab","enabled":false}"#).unwrap();
        assert!(!enabled(&state, "lab"));
    }
}
