use super::*;
use crate::updates::{Mode, Outcome, daemon_stage};
use daedalus_proto::{PongInfo, ResponsePayload, ServerMessage, encode_frame};
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use uuid::Uuid;

fn compile(path: &Path, version: &str) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/updates/live/session_fixture.c");
    assert!(
        Command::new("cc")
            .arg(format!(r#"-DVERSION="{version}""#))
            .arg(source)
            .arg("-o")
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn responses(version: &str, ids: &[Uuid]) -> Vec<u8> {
    let id = Uuid::new_v4();
    let panes: Vec<_> = ids
        .iter()
        .map(|pane| {
            serde_json::json!({
                "id": pane, "workspace_id": id, "role": "agent", "status": "idle",
                "cols": 80, "rows": 24, "has_failure_trace": false
            })
        })
        .collect();
    let workspace = serde_json::from_value(serde_json::json!({
        "id": id, "name": "local", "root_dir": "/project",
        "slot_index": 0, "injected_env": {}, "panes": panes
    }))
    .unwrap();
    let frame = |id, reply| {
        encode_frame(&ServerMessage::Response {
            id,
            result: Ok(reply),
        })
        .unwrap()
    };
    let mut bytes = frame(
        2,
        ResponsePayload::Pong(PongInfo {
            version: version.into(),
            ..Default::default()
        }),
    )
    .into_vec();
    bytes.extend_from_slice(&frame(901, ResponsePayload::Workspaces(vec![workspace])));
    bytes
}

struct Supervisor(Child);
impl Drop for Supervisor {
    fn drop(&mut self) {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(self.0.id() as i32),
            nix::sys::signal::Signal::SIGTERM,
        );
        let _ = self.0.wait();
    }
}

fn release(root: &Path, version: &str) -> Vec<u8> {
    let folder = format!(
        "daedalus-v2.0.0-{}-unknown-linux-gnu",
        std::env::consts::ARCH
    );
    let source = root.join(&folder);
    fs::create_dir_all(&source).unwrap();
    compile(&source.join("daedalusd"), version);
    let output = Command::new("/usr/bin/tar")
        .current_dir(root)
        .args(["-czf", "-", &folder])
        .output()
        .unwrap();
    assert!(output.status.success());
    output.stdout
}

fn review(host: &MachineEndpoint, root: &Path, archive: &[u8]) -> Review {
    let outcome = stage_with(host, root, |dir, exe, current, policy| {
        daemon_stage::prepare_with(dir, exe, current, policy, |url| {
            let bytes = if url == crate::updates::LATEST {
                br#"{"tag_name":"v2.0.0","draft":false,"prerelease":false}"#.to_vec()
            } else if url.ends_with(".api") {
                daedalus_proto::actions::VERSION.to_string().into_bytes()
            } else if let Some(name) = url.strip_suffix(".sha256") {
                let name = name.rsplit('/').next().unwrap();
                use std::fmt::Write;
                let mut digest = String::new();
                for byte in Sha256::digest(archive) {
                    write!(digest, "{byte:02x}").unwrap();
                }
                format!("{digest}  {name}\n").into_bytes()
            } else {
                assert!(url.ends_with(".tar.gz"));
                archive.to_vec()
            };
            Ok(io::Cursor::new(bytes))
        })
    })
    .unwrap();
    let Outcome::ReviewDaemon(review) = outcome else {
        panic!("expected a review")
    };
    *review
}

#[test]
fn rejects_remote_hosts_and_invalid_capability_probes() {
    let host = MachineEndpoint {
        id: Uuid::new_v4(),
        endpoint: "ssh://example".into(),
        token: None,
    };
    assert!(handoff(&host).is_err());
    let root = tempfile::tempdir().unwrap();
    let result = stage_with(&host, root.path(), |_, _, _, _| panic!("remote download"));
    assert_eq!(result.err().unwrap().to_string(), unsupported().to_string());
    assert!(fs::read_dir(root.path()).unwrap().next().is_none());
    assert!(daemon(std::process::id() as i32).is_err());
    assert!(field("Name: process", "PPid:").is_err());
    let exe = root.path().join("probe");
    for script in ["exit 1", "echo invalid", "/usr/bin/head -c 4097 /dev/zero"] {
        fs::write(&exe, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(capabilities(&exe).is_err());
    }
}

#[test]
fn local_handoff_rechecks_session_and_rolls_back_before_retry() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let portable = root.join("portable");
    fs::create_dir(&portable).unwrap();
    fs::set_permissions(&portable, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(portable.join("daemon-managed-v1"), b"daedalusd-v1\n").unwrap();
    fs::set_permissions(
        portable.join("daemon-managed-v1"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let exe = portable.join("daedalusd");
    compile(&exe, "1.0.0");
    let panes = [Uuid::from_u128(2), Uuid::from_u128(1)];
    for version in ["1.0.0", "2.0.0"] {
        fs::write(root.join(version), responses(version, &panes)).unwrap();
    }
    let host = MachineEndpoint {
        id: Uuid::new_v4(),
        endpoint: root.join("socket"),
        token: None,
    };
    let supervisor = Supervisor(
        Command::new(&exe)
            .current_dir(&root)
            .arg("--live-runner")
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let initial = loop {
        if let Ok(session) = inspect(&host) {
            break session;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(initial.parent as u32, supervisor.0.id());
    assert_eq!(initial.panes, [panes[1], panes[0]]);
    assert!(handoff(&host).unwrap().contains("Handoff requested"));
    initial.wait_for_worker(&host, "v1.0.0", false).unwrap();
    // Portable installs explicitly exclude root.
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    Mode::PackageManager.save(&root).unwrap();
    assert!(stage_with(&host, &root, |_, _, _, _| panic!("disabled")).is_err());
    Mode::Manual.save(&root).unwrap();
    assert!(
        matches!(stage_with(&host, &root, |_,_,_,_| Ok(None)).unwrap(),
        Outcome::Message(s) if s.contains("No newer"))
    );
    fs::write(root.join("1.0.0"), responses("1.0.0", &[])).unwrap();
    assert!(matches!(
        stage_with(&host, &root, |_, _, _, _| panic!("no panes to transfer")),
        Err(e) if e.to_string().contains("Live transfer unavailable")
    ));
    fs::write(root.join("1.0.0"), responses("1.0.0", &panes)).unwrap();

    // An externally replaced binary may have identical contents but is not
    // the running image. Keep the original inode to restore it for the retry.
    let original = root.join("original");
    fs::hard_link(&exe, &original).unwrap();
    fs::copy(&exe, root.join("replacement")).unwrap();
    fs::rename(root.join("replacement"), &exe).unwrap();
    assert!(matches!(
        stage_with(&host, &root, |_, _, _, _| panic!("image changed")),
        Err(e) if e.to_string().contains("differs from this worker")
    ));
    fs::rename(original, &exe).unwrap();
    let invalid = release(&root, "1.9.9");
    let error = review(&host, &root, &invalid).apply(&host).unwrap_err();
    assert!(error.to_string().contains("Incompatible daemon"));
    let archive = release(&root, "2.0.0");
    let switched = review(&host, &root, &archive);
    let path = switched.staged.candidate().to_owned();
    let mut desktop = crate::updates::control::tests::desktop(&root);
    assert_ne!(switched.generation, desktop.machines.generation);
    desktop.update_finished(Ok(Some(Outcome::ReviewDaemon(Box::new(switched)))));
    let (message, error, _) = desktop.state.toast.current.as_ref().unwrap();
    assert!(*error && message.contains("Active machine changed"));
    assert!(!path.exists());

    let stale = review(&host, &root, &archive);
    fs::write(root.join("1.0.0"), responses("1.0.0", &panes[..1])).unwrap();
    assert!(
        stale
            .apply(&host)
            .unwrap_err()
            .to_string()
            .contains("terminals changed")
    );
    fs::write(root.join("1.0.0"), responses("1.0.0", &panes)).unwrap();

    // A real expired pidfd fails after publication. The old worker must
    // still match the restored executable, and a fresh review must work.
    let mut failed = review(&host, &root, &archive);
    let mut exited = Command::new("/bin/true").spawn().unwrap();
    failed.session.fd = pidfd_open(
        Pid::from_raw(exited.id() as i32).unwrap(),
        PidfdFlags::empty(),
    )
    .unwrap();
    exited.wait().unwrap();
    let error = failed.apply(&host).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Previous daemon executable restored"),
        "{error}"
    );
    assert!(initial.check_disk().is_err());
    let before = inspect(&host).unwrap();
    before.check_disk().unwrap();
    assert_eq!(before.version, "1.0.0");
    let update = review(&host, &root, &archive);
    assert!(update.message().contains("2 live terminals"));
    assert!(
        update
            .apply(&host)
            .unwrap()
            .contains("verified transferred terminals")
    );
    let after = inspect(&host).unwrap();
    assert_eq!(after.parent, initial.parent);
    assert_ne!(after.worker, before.worker);
    assert_eq!(after.version, "2.0.0");
    assert_eq!(after.panes, initial.panes);
    assert_eq!(
        capabilities(&portable.join("daedalusd.previous"))
            .unwrap()
            .version,
        "1.0.0"
    );
}
