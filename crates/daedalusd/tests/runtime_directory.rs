#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tempfile::TempDir;
use tokio::net::UnixStream;
use tokio::process::{Child, Command};

fn daemon(xdg: &Path, state_file: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_daedalusd"));
    command
        .arg("--state-file")
        .arg(state_file)
        .env("XDG_RUNTIME_DIR", xdg)
        .env_remove("DAEDALUS_RUNTIME_DIR")
        .env_remove("DAEDALUS_SOCKET")
        .env_remove("DAEDALUS_EVENTS_SOCKET")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

async fn wait_for_sockets(child: &mut Child, rpc: &Path, events: &Path) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            assert!(child.try_wait().unwrap().is_none(), "daemon exited");
            if UnixStream::connect(rpc).await.is_ok() && UnixStream::connect(events).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("daemon did not bind both sockets");
}

#[tokio::test]
async fn managed_runtime_is_created_private_and_reused() {
    let temp = TempDir::new().unwrap();
    let xdg = temp.path().join("xdg");
    let alias = temp.path().join("r");
    fs::create_dir(&xdg).unwrap();
    fs::set_permissions(&xdg, fs::Permissions::from_mode(0o700)).unwrap();
    symlink("xdg", &alias).unwrap();
    let runtime = alias.join("daedalus");
    let mut command = daemon(&alias, &temp.path().join("state.json"));
    let rpc = runtime.join("daedalusd.sock");
    let events = runtime.join("events.sock");
    // The UI supplies the socket explicitly even when it uses the managed default.
    command.arg("--socket").arg(&rpc);
    for _ in 0..2 {
        let mut child = command.spawn().unwrap();
        wait_for_sockets(&mut child, &rpc, &events).await;
        let mode = fs::metadata(&runtime).unwrap().permissions().mode() & 0o777;
        child.kill().await.unwrap();
        assert_eq!(mode, 0o700);
    }
}

async fn assert_startup_rejects(mut command: Command) {
    let output = tokio::time::timeout(Duration::from_secs(2), command.output())
        .await
        .expect("daemon accepted an unsafe managed runtime")
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("managed runtime directory"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn managed_runtime_rejects_shared_writable_directory_before_preparing_shell() {
    let xdg = TempDir::new().unwrap();
    let runtime = xdg.path().join("daedalus");
    fs::set_permissions(xdg.path(), fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o775)).unwrap();
    assert_startup_rejects(daemon(xdg.path(), &xdg.path().join("state.json"))).await;
    assert!(!runtime.join("shell").exists());
    assert_eq!(
        fs::metadata(runtime).unwrap().permissions().mode() & 0o777,
        0o775
    );
}

#[tokio::test]
async fn managed_runtime_tightens_owned_legacy_directories() {
    for (parent_mode, runtime_mode) in [(0o755, 0o755), (0o700, 0o775)] {
        let xdg = TempDir::new().unwrap();
        let runtime = xdg.path().join("daedalus");
        fs::set_permissions(xdg.path(), fs::Permissions::from_mode(parent_mode)).unwrap();
        fs::create_dir(&runtime).unwrap();
        fs::set_permissions(&runtime, fs::Permissions::from_mode(runtime_mode)).unwrap();
        let mut child = daemon(xdg.path(), &xdg.path().join("state.json"))
            .spawn()
            .unwrap();
        wait_for_sockets(
            &mut child,
            &runtime.join("daedalusd.sock"),
            &runtime.join("events.sock"),
        )
        .await;
        child.kill().await.unwrap();
        assert_eq!(
            fs::metadata(runtime).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
}

#[tokio::test]
async fn managed_runtime_requires_a_real_directory() {
    let xdg = TempDir::new().unwrap();
    let runtime = xdg.path().join("daedalus");
    fs::write(&runtime, "fixture").unwrap();
    assert_startup_rejects(daemon(xdg.path(), &xdg.path().join("state.json"))).await;
    fs::remove_file(&runtime).unwrap();
    let target = TempDir::new().unwrap();
    symlink(target.path(), &runtime).unwrap();
    assert_startup_rejects(daemon(xdg.path(), &xdg.path().join("state.json"))).await;
    assert!(!target.path().join("shell").exists());
}

#[tokio::test]
async fn aliased_managed_endpoint_parent_is_validated_with_an_explicit_shell_runtime() {
    let temp = TempDir::new().unwrap();
    let xdg = temp.path().join("xdg");
    let runtime = xdg.join("daedalus");
    let alias = temp.path().join("r");
    fs::create_dir_all(&runtime).unwrap();
    fs::set_permissions(&xdg, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o775)).unwrap();
    symlink("xdg", &alias).unwrap();
    let explicit_runtime = temp.path().join("runtime");
    let mut command = daemon(&xdg, &temp.path().join("state.json"));
    command
        .arg("--runtime-dir")
        .arg(&explicit_runtime)
        .arg("--socket")
        .arg(alias.join("daedalus/daedalusd.sock"))
        .arg("--events-socket")
        .arg(temp.path().join("events.sock"));
    assert_startup_rejects(command).await;
    assert!(!explicit_runtime.exists());
}

#[tokio::test]
async fn explicit_runtime_alias_creates_missing_managed_directory_private() {
    let temp = TempDir::new().unwrap();
    let xdg = temp.path().join("xdg");
    let alias = temp.path().join("r");
    fs::create_dir(&xdg).unwrap();
    symlink("xdg", &alias).unwrap();
    let runtime = xdg.join("daedalus");
    let rpc = temp.path().join("daemon.sock");
    let events = temp.path().join("events.sock");
    let mut child = daemon(&xdg, &temp.path().join("state.json"))
        .arg("--runtime-dir")
        .arg(alias.join("daedalus"))
        .arg("--socket")
        .arg(&rpc)
        .arg("--events-socket")
        .arg(&events)
        .spawn()
        .unwrap();
    wait_for_sockets(&mut child, &rpc, &events).await;
    child.kill().await.unwrap();
    assert_eq!(
        fs::metadata(runtime).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[tokio::test]
async fn managed_runtime_requires_trusted_ancestry_for_direct_aliases() {
    let temp = TempDir::new().unwrap();
    let xdg = temp.path().join("xdg");
    let runtime = xdg.join("daedalus");
    fs::create_dir_all(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    let alias_parent = temp.path().join("aliases");
    fs::create_dir(&alias_parent).unwrap();
    fs::set_permissions(&alias_parent, fs::Permissions::from_mode(0o777)).unwrap();
    let alias = alias_parent.join("runtime");
    symlink(&runtime, &alias).unwrap();
    let mut command = daemon(&xdg, &temp.path().join("state.json"));
    command
        .arg("--runtime-dir")
        .arg(&alias)
        .arg("--socket")
        .arg(temp.path().join("daemon.sock"))
        .arg("--events-socket")
        .arg(temp.path().join("events.sock"));
    assert_startup_rejects(command).await;
    assert!(!runtime.join("shell").exists());
}

#[tokio::test]
async fn managed_runtime_requires_trusted_ancestry() {
    let xdg = TempDir::new().unwrap();
    fs::set_permissions(xdg.path(), fs::Permissions::from_mode(0o777)).unwrap();
    assert_startup_rejects(daemon(xdg.path(), &xdg.path().join("state.json"))).await;
    assert!(!xdg.path().join("daedalus").exists());
}

#[tokio::test]
async fn fallback_runtime_is_created_private() {
    let temp = TempDir::new().unwrap();
    let runtime = temp
        .path()
        .join(format!("daedalus-{}", nix::unistd::Uid::current()));
    let mut child = daemon(temp.path(), &temp.path().join("state.json"))
        .env_remove("XDG_RUNTIME_DIR")
        .env("TMPDIR", temp.path())
        .spawn()
        .unwrap();
    wait_for_sockets(
        &mut child,
        &runtime.join("daedalusd.sock"),
        &runtime.join("events.sock"),
    )
    .await;
    child.kill().await.unwrap();
    assert_eq!(
        fs::metadata(runtime).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[tokio::test]
async fn explicit_paths_keep_existing_socket_parent_permissions() {
    let temp = TempDir::new().unwrap();
    let rpc_dir = temp.path().join("control");
    let events_dir = temp.path().join("status");
    let runtime = temp.path().join("shell-runtime");
    for dir in [&rpc_dir, &events_dir] {
        fs::create_dir(dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let rpc = rpc_dir.join("control.sock");
    let events = events_dir.join("events.sock");
    let mut child = daemon(temp.path(), &temp.path().join("state.json"))
        .arg("--runtime-dir")
        .arg(&runtime)
        .arg("--socket")
        .arg(&rpc)
        .arg("--events-socket")
        .arg(&events)
        .spawn()
        .unwrap();
    wait_for_sockets(&mut child, &rpc, &events).await;
    child.kill().await.unwrap();
    for dir in [&rpc_dir, &events_dir] {
        assert_eq!(
            fs::metadata(dir).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
    assert!(runtime.join("shell").exists());
    assert!(!temp.path().join("daedalus").exists());
}
