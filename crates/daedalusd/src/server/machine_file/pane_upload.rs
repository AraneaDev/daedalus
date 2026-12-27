use super::{Upload, denied};
use crate::registry::Registry;
use crate::server::action_auth::Grant;
use daedalus_proto::{
    ProtoError,
    machine_file::{Operation, Reply, Request},
};

pub(in crate::server) async fn execute_for_connection(
    registry: &Registry,
    grant: Grant,
    mut request: Request,
    pending: Option<Upload>,
) -> Result<(Reply, Option<Upload>), ProtoError> {
    grant.require_file_owner()?;
    if registry
        .managed_runner
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Err(ProtoError::Unauthorized(
            "Machine files unavailable.".into(),
        ));
    }
    let path = registry.state_path().ok_or_else(denied)?.to_owned();
    let pane = match &request.operation {
        Operation::BeginPaneUpload { pane_id } => Some(*pane_id),
        Operation::Append { .. } | Operation::Commit { .. } => {
            pending.as_ref().and_then(|upload| upload.pane)
        }
        _ => None,
    };
    let root = if let Some(id) = pane {
        let handle = registry.get_pane(id).await?;
        Some(handle.monitor_root().ok_or_else(denied)?)
    } else {
        None
    };
    tokio::task::spawn_blocking(move || {
        if let Some(root) = root {
            let pid = root.live_pid().ok_or_else(denied)?;
            request.path = pane_upload_target(pid, &request.path)?;
            if !root.is_current() {
                return Err(denied());
            }
            if matches!(request.operation, Operation::BeginPaneUpload { .. }) {
                request.operation = Operation::Begin { revision: None };
            }
        }
        let (reply, mut upload) = super::execute(&path, request, pending)?;
        if let Some(upload) = &mut upload {
            upload.pane = pane;
        }
        Ok((reply, upload))
    })
    .await
    .map_err(|_| ProtoError::Internal("File worker failed.".into()))?
}

// OSC 7 is terminal output. Only an OS sample of the live PTY root may
// determine the destination of an owner-authorized upload.
fn pane_upload_target(pid: u32, basename: &str) -> Result<String, ProtoError> {
    if std::path::Path::new(basename).file_name() != Some(std::ffi::OsStr::new(basename))
        || basename.contains('\\')
        || basename.chars().any(char::is_control)
    {
        return Err(denied());
    }
    let dir = crate::process::process_directory(pid)
        .filter(|dir| dir.is_absolute())
        .ok_or_else(denied)?;
    dir.join(basename)
        .into_os_string()
        .into_string()
        .map_err(|_| denied())
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[test]
fn granted_file_transaction_uses_only_the_live_directory_and_a_basename() {
    let pid = std::process::id();
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(
        std::path::PathBuf::from(pane_upload_target(pid, "log 1.txt").unwrap()),
        cwd.join("log 1.txt")
    );
    for bad in ["", "..", ".", "../secret", "/tmp/x", "x/", "a\\b", "x\n"] {
        assert!(pane_upload_target(pid, bad).is_err());
    }
    assert!(pane_upload_target(u32::MAX, "file").is_err());
}
