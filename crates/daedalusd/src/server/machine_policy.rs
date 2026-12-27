use super::action_auth::Grant;
#[cfg(unix)]
use crate::file_read::{open_relative, open_workspace_path};
use crate::registry::Registry;
use daedalus_proto::ProtoError;
#[cfg(unix)]
use nix::unistd::Uid;
use serde::de::DeserializeOwned;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{io::Read, path::Path};

#[derive(Clone, Copy)]
pub(super) enum Permission {
    #[cfg(any(unix, test))]
    Commit,
    Command,
    #[cfg_attr(not(test), allow(dead_code))]
    Forward(u16),
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    enabled: bool,
    machine: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardPolicy {
    enabled: bool,
    machine: String,
    ports: Vec<u16>,
}

const MAX_POLICY_BYTES: u64 = 4096;

/// The caller must also revalidate the connection credential at each check.
pub(super) fn authorize(
    registry: &Registry,
    grant: Grant,
    machine: &str,
    permission: Permission,
) -> Result<(), ProtoError> {
    if grant.is_machine_owner()
        && (1..=128).contains(&machine.len())
        && machine
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && !registry
            .managed_runner
            .load(std::sync::atomic::Ordering::Acquire)
        && registry
            .state_path()
            .is_some_and(|state| enabled(state, machine, permission))
    {
        return Ok(());
    }
    let operation = match permission {
        Permission::Command => "Machine commands",
        #[cfg(any(unix, test))]
        Permission::Commit => "Machine commits",
        Permission::Forward(_) => "Forwarded ports",
    };
    Err(ProtoError::Unauthorized(format!(
        "{operation} require owner authentication and explicit enablement on the target server."
    )))
}

#[cfg(unix)]
pub(super) fn commit_machine(registry: &Registry, grant: Grant) -> Option<String> {
    if !grant.is_machine_owner() {
        return None;
    }
    let policy: Policy = load(registry.state_path()?, ".commits.json", MAX_POLICY_BYTES)?;
    authorize(registry, grant, &policy.machine, Permission::Commit).ok()?;
    Some(policy.machine)
}

fn enabled(state: &Path, machine: &str, permission: Permission) -> bool {
    let suffix = match permission {
        Permission::Command => ".commands.json",
        #[cfg(any(unix, test))]
        Permission::Commit => ".commits.json",
        Permission::Forward(port) => {
            return port != 0
                && load::<ForwardPolicy>(state, ".forwards.json", MAX_POLICY_BYTES).is_some_and(
                    |policy| {
                        policy.enabled
                            && policy.machine == machine
                            && policy.ports.contains(&port)
                            && !policy.ports.contains(&0)
                    },
                );
        }
    };
    load::<Policy>(state, suffix, MAX_POLICY_BYTES)
        .is_some_and(|policy| policy.enabled && policy.machine == machine)
}

/// Reopen the policy for each authorization. Keep the validated directory
/// descriptor for the final lookup so a path change cannot redirect it.
pub(super) fn load<T: DeserializeOwned>(state: &Path, suffix: &str, max: u64) -> Option<T> {
    #[cfg(windows)]
    let file = super::machine_windows::policy(state, suffix)?;
    #[cfg(unix)]
    let file = open_private(state, suffix, max)?;
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(unix)]
fn open_private(state: &Path, suffix: &str, max: u64) -> Option<std::fs::File> {
    let dir = open_workspace_path(state.parent()?, Path::new(""), true).ok()?;
    let owner = Uid::effective().as_raw();
    let folder = dir.metadata().ok()?;
    if folder.uid() != owner || folder.mode() & 0o022 != 0 {
        return None;
    }
    let mut name = state.file_name()?.to_owned();
    name.push(suffix);
    let file = open_relative(dir, Path::new(&name), false).ok()?;
    let meta = file.metadata().ok()?;
    if meta.uid() != owner || meta.mode() & 0o077 != 0 || meta.nlink() != 1 || meta.len() > max {
        return None;
    }
    Some(file)
}

#[cfg(all(test, unix))]
#[test]
fn machine_permission_is_private_per_server_and_machine() {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    let enabled = |state: &Path, machine: &str| enabled(state, machine, Permission::Command);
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

#[cfg(test)]
#[tokio::test]
async fn machine_permission_matrix() {
    #[cfg(windows)]
    use super::machine_windows::protect_fixture;
    use crate::{
        persistence::StateStore,
        shell_integration::ShellIntegration,
        supervisor::{IsolationMode, Supervisor},
    };
    use Permission::*;
    use daedalus_proto::{WorkspaceId, actions::ActionOrigin::*};
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let root = daedalus_proto::strip_windows_verbatim_prefix(dir.path().canonicalize().unwrap());
    #[cfg(unix)]
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    #[cfg(windows)]
    protect_fixture(&root);
    let registry = Registry::new_with_state_store(
        #[cfg(unix)]
        Supervisor::with_mode(IsolationMode::PgidFallback),
        #[cfg(windows)]
        Supervisor::with_mode(IsolationMode::WindowsProcessTree),
        ShellIntegration::prepare(&root).unwrap(),
        tokio::sync::broadcast::channel(16).0,
        Some(StateStore::new(root.join("state"))),
    );
    let write = |kind: &str, body: &str| {
        let path = root.join(format!("state.{kind}.json"));
        fs::write(&path, body).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        #[cfg(windows)]
        protect_fixture(&path);
    };
    let owner = Grant::full(HumanAuthenticated);
    let allow = |permission| authorize(&registry, owner, "lab", permission);
    let enabled = r#"{"enabled":true,"machine":"lab"}"#;
    write(
        "files",
        &serde_json::json!({"machine":"lab", "read":[root], "write":[root]}).to_string(),
    );
    assert!(allow(Command).is_err() && allow(Commit).is_err() && allow(Forward(5432)).is_err());
    write("commands", enabled);
    assert!(allow(Command).is_ok());
    assert!(allow(Commit).is_err() && allow(Forward(5432)).is_err());
    write("commits", enabled);
    assert!(allow(Commit).is_ok() && allow(Forward(5432)).is_err());
    write("forwards", enabled);
    assert!(allow(Forward(5432)).is_err());
    write(
        "forwards",
        r#"{"enabled":true,"machine":"lab","ports":[0,5432,80]}"#,
    );
    assert!(allow(Forward(0)).is_err() && allow(Forward(5432)).is_err());
    write(
        "forwards",
        r#"{"enabled":true,"machine":"lab","ports":[80,5432]}"#,
    );
    assert!(allow(Forward(22)).is_err());
    for permission in [Command, Commit, Forward(5432)] {
        assert!(allow(permission).is_ok());
        assert!(authorize(&registry, owner, "other", permission).is_err());
        for role in [
            DaemonRpc,
            DesktopDeclared,
            CliDeclared,
            Http,
            AutomationAuthenticated,
            DaemonBackground,
            LocalHook,
        ] {
            assert!(authorize(&registry, Grant::full(role), "lab", permission).is_err());
        }
        let mut scoped = owner;
        scoped.workspace = Some(WorkspaceId::new());
        assert!(authorize(&registry, scoped, "lab", permission).is_err());
        registry
            .managed_runner
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(allow(permission).is_err());
        registry
            .managed_runner
            .store(false, std::sync::atomic::Ordering::Release);
    }
    for machine in ["", " ", "lab\n", "lab\t"] {
        let body = serde_json::json!({"enabled":true, "machine":machine});
        write("commands", &body.to_string());
        write("commits", &body.to_string());
        write(
            "forwards",
            &serde_json::json!({"enabled":true, "machine":machine, "ports":[80]}).to_string(),
        );
        for permission in [Command, Commit, Forward(80)] {
            assert!(authorize(&registry, owner, machine, permission).is_err());
        }
    }
    write(
        "commits",
        r#"{"enabled":true,"machine":"lab","ports":[80]}"#,
    );
    assert!(allow(Commit).is_err());
    write(
        "forwards",
        r#"{"enabled":true,"machine":"lab","ports":[80],"extra":1}"#,
    );
    assert!(allow(Forward(80)).is_err());
    write("commands", &format!("{enabled:4097}"));
    assert!(allow(Command).is_err());
    write("commands", "{");
    assert!(allow(Command).is_err());
    write("commands", r#"{"enabled":false,"machine":"lab"}"#);
    assert!(allow(Command).is_err());
    #[cfg(unix)]
    {
        write("commits", enabled);
        fs::set_permissions(
            root.join("state.commits.json"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert!(allow(Commit).is_err());
    }
}
