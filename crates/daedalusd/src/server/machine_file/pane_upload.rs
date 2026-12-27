use super::{Authorization, Upload, denied};
use crate::process::monitor_root::MonitorRoot;
use crate::registry::Registry;
use crate::server::action_auth::{Credentials, Grant};
use daedalus_proto::{
    ProtoError,
    machine_file::{Operation, Reply, Request},
};
use std::sync::Arc;

pub(super) struct Binding {
    id: daedalus_proto::PaneId,
    root: MonitorRoot,
    basename: String,
}

impl Binding {
    fn accepts(&self, current: &Self) -> bool {
        self.id == current.id
            && self.root.same_instance(&current.root)
            && self.basename == current.basename
    }

    fn target(&self) -> Result<String, ProtoError> {
        if !self.root.is_current() {
            return Err(denied());
        }
        let pid = self.root.live_pid().ok_or_else(denied)?;
        let target = pane_upload_target(pid, &self.basename)?;
        if !self.root.is_current() {
            return Err(denied());
        }
        Ok(target)
    }

    pub(super) fn check(&self, path: &std::path::Path) -> Result<(), ProtoError> {
        if path.to_str() != Some(self.target()?.as_str()) {
            return Err(denied());
        }
        Ok(())
    }
}

pub(in crate::server) async fn execute_for_connection(
    registry: &Registry,
    credentials: Arc<Credentials>,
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
        Operation::Append { .. } | Operation::Commit { .. } => pending
            .as_ref()
            .and_then(|upload| upload.pane.as_ref())
            .map(|binding| binding.id),
        _ => None,
    };
    let binding = if let Some(id) = pane {
        let handle = registry.get_pane(id).await?;
        let root = handle.monitor_root().ok_or_else(denied)?;
        Some(Binding {
            id,
            root,
            basename: request.path.clone(),
        })
    } else {
        None
    };
    let active = Arc::new(());
    let authorization = Authorization {
        credentials,
        grant,
        request: Arc::downgrade(&active),
    };
    tokio::task::spawn_blocking(move || {
        let mut begin = None;
        if let Some(binding) = binding {
            if matches!(request.operation, Operation::BeginPaneUpload { .. }) {
                request.path = binding.target()?;
                request.operation = Operation::Begin { revision: None };
                begin = Some(binding);
            } else {
                let upload = pending.as_ref().ok_or_else(denied)?;
                let original = upload.pane.as_ref().ok_or_else(denied)?;
                if !original.accepts(&binding) {
                    return Err(denied());
                }
                original.check(&upload.path)?;
                request.path = upload.path.to_str().ok_or_else(denied)?.to_owned();
            }
        }
        let (reply, mut upload) = super::execute(&path, request, pending, authorization)?;
        if let Some(binding) = begin {
            let upload = upload.as_mut().ok_or_else(denied)?;
            // Re-sample while the grant's destination is pinned.
            binding.check(&upload.path)?;
            upload.pane = Some(binding);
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
    #[cfg(windows)]
    if !crate::server::machine_windows::component(basename) {
        return Err(denied());
    }
    let Some(dir) = crate::process::process_directory(pid).filter(|dir| dir.is_absolute()) else {
        #[cfg(windows)]
        return Err(ProtoError::InvalidRequest(
            "Cannot verify the pane directory. Upload to an explicit permitted path.".into(),
        ));
        #[cfg(not(windows))]
        return Err(denied());
    };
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

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
#[test]
fn granted_file_transaction_rejects_replaced_pane_at_same_pid_and_path() {
    let root = MonitorRoot::new(std::process::id());
    let replacement = MonitorRoot::new(std::process::id());
    let id = daedalus_proto::PaneId::new();
    let binding = |root, file: &str| Binding {
        id,
        root,
        basename: file.to_owned(),
    };
    let original = binding(root.clone(), "file");
    assert!(original.accepts(&binding(root.clone(), "file")));
    assert!(!original.accepts(&binding(root, "FILE")));
    assert!(!original.accepts(&binding(replacement, "file")));
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn granted_file_transaction_windows_pane() {
    use crate::server::machine_windows::protect_fixture;
    use std::{path::PathBuf, process::Stdio, time::Duration};
    use tokio::{
        io::AsyncWriteExt,
        process::Command,
        time::{sleep, timeout},
    };

    async fn wait(marker: PathBuf) {
        timeout(Duration::from_secs(10), async {
            while !marker.is_file() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("shell did not reach test marker");
    }

    let base = tempfile::tempdir().unwrap();
    let path = daedalus_proto::strip_windows_verbatim_prefix(base.path().canonicalize().unwrap());
    let real_dir = path.join("real");
    for dir in [&path, &real_dir] {
        std::fs::create_dir_all(dir).unwrap();
        protect_fixture(dir);
    }
    let mut child = Command::new("cmd.exe")
        .args(["/d", "/q"])
        .current_dir(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"type nul >ready\r\n").await.unwrap();
    wait(path.join("ready")).await;
    let resolve = |name| PathBuf::from(pane_upload_target(pid, name).unwrap());
    assert_eq!(resolve("sample.bin"), path.join("sample.bin"));
    input
        .write_all(
            b"cd real\r\necho \x1b]7;file://localhost/C:/elsewhere\x07\r\ntype nul >inside\r\n",
        )
        .await
        .unwrap();
    wait(real_dir.join("inside")).await;
    let target = resolve("sample.bin");
    assert_eq!(target, real_dir.join("sample.bin"));
    assert_eq!(resolve("測試 🐈"), real_dir.join("測試 🐈"));
    for bad in [
        "",
        ".",
        "..",
        "a/b",
        r"a\b",
        r"\\host\share",
        "x:stream",
        "NUL.txt",
        "COM¹",
        "x.",
        "x ",
        "FOO~1",
    ] {
        assert!(pane_upload_target(pid, bad).is_err());
    }
    input
        .write_all(b"cmd.exe /d /q /k \"type nul >nested\" & type nul >returned\r\n")
        .await
        .unwrap();
    wait(real_dir.join("nested")).await;
    assert!(pane_upload_target(pid, "sample.bin").is_err());
    input.write_all(b"exit 0\r\n").await.unwrap();
    wait(real_dir.join("returned")).await;
    input
        .write_all(b"cd .. && mklink /J alias real && cd alias && type nul >linked\r\n")
        .await
        .unwrap();
    wait(real_dir.join("linked")).await;
    assert!(pane_upload_target(pid, "sample.bin").is_err());
    drop(input);
    timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(pane_upload_target(pid, "sample.bin").is_err());

    std::fs::remove_dir(path.join("alias")).unwrap();
    let mut shell = Command::new("powershell.exe")
        .args(["-NoLogo", "-NoProfile", "-Command", concat!(
            "Set-Location real; if ($PWD.Path -eq [Environment]::CurrentDirectory) { exit 1 }; ",
            "New-Item -ItemType File -Path different; [Console]::ReadLine()"
        )])
        .current_dir(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn().unwrap();
    wait(real_dir.join("different")).await;
    assert!(matches!(
        pane_upload_target(shell.id().unwrap(), "sample.bin"),
        Err(ProtoError::InvalidRequest(message))
            if message == "Cannot verify the pane directory. Upload to an explicit permitted path."
    ));
    assert!(
        timeout(Duration::from_secs(5), shell.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}
