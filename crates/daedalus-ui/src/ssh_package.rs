//! Noninteractive Debian package maintenance. Only fixed shell code crosses SSH.
use daedalus_proto::remote::SshTarget;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) fn fields(package: &str) -> Result<[&str; 4], String> {
    let bad = "Invalid SSH package proposal.";
    let [old, arch, digest, machine]: [&str; 4] = package
        .split(' ')
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| bad)?;
    if !(old == "absent"
        || (!old.is_empty()
            && old.starts_with(|c: char| c.is_ascii_digit())
            && old
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".+~-:".contains(&b))))
        || !matches!(arch, "amd64" | "arm64")
        || machine.len() != 64
        || !machine.bytes().all(|b| b.is_ascii_hexdigit())
        || digest.len() != 64
        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(bad.into());
    }
    Ok([old, arch, digest, machine])
}

pub(super) const GATEWAY: &str = "Forwarded server. Install manually on the destination machine.";

pub(super) fn validate_release() -> Result<(), String> {
    if !VERSION.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Err("Maintenance requires a stable release.".into());
    }
    Ok(())
}

fn command(
    endpoint: &str,
    proposal: Option<&str>,
    socket: Option<&Path>,
) -> Result<Command, String> {
    let target = SshTarget::parse(endpoint)?;
    // A TCP forward can terminate beyond the SSH host. Maintenance would
    // otherwise run on the gateway rather than the selected machine.
    if !target.forwards_to_ssh_host() {
        return Err(GATEWAY.into());
    }
    validate_release()?;
    let mut cmd = Command::new(if socket.is_some() {
        "/usr/bin/ssh"
    } else {
        "ssh"
    });
    if let Some(socket) = socket {
        // Never fall back to a different connection after the master exits.
        cmd.args(["-F", "/dev/null", "-S"])
            .arg(socket)
            .args(["-o", "ProxyCommand=/bin/false"]);
    } else {
        cmd.args(["-o", "ControlPath=none"]);
    }
    daedalus_proto::hosts::scrub_credentials(cmd.as_std_mut());
    cmd.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "ForwardAgent=no",
    ]);
    if let Some(port) = target.port {
        cmd.arg("-p").arg(port.to_string());
    }
    cmd.arg("--")
        .arg(target.display_label())
        .args(["bash", "-s", "--", VERSION]);
    // SSH joins the command words for the remote shell. Revalidate each one.
    if let Some(package) = proposal {
        cmd.args(fields(package)?);
    }
    cmd.kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(cmd)
}

async fn execute(mut cmd: Command, apply: bool, script: &[u8]) -> Result<String, String> {
    let io = |_| "SSH package check interrupted. Check the machine before retrying.";
    let mut child = cmd.spawn().map_err(io)?;
    let mut input = child.stdin.take().ok_or("Missing SSH input")?;
    input.write_all(script).await.map_err(io)?;
    drop(input);
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .ok_or("Missing SSH output")?
        .take(512)
        .read_to_end(&mut bytes)
        .await
        .map_err(io)?;
    if bytes.len() == 512 {
        return Err("Unexpected SSH response.".into());
    }
    let status = child.wait().await.map_err(io)?;
    response(status.code(), bytes, apply)
}

pub(super) fn response(status: Option<i32>, bytes: Vec<u8>, apply: bool) -> Result<String, String> {
    match status {
        Some(0) => {}
        Some(20) => return Err("Already installed at this version or newer.".into()),
        Some(21) => return Err("Release download or package verification failed.".into()),
        Some(22) => return Err("Remote machine or package changed. Review again.".into()),
        Some(23) => {
            return Err("Install failed. Check noninteractive sudo and apt dependencies.".into());
        }
        Some(24) => return Err("Could not verify the installed package version.".into()),
        Some(25) => return Err("Missing sudo. Ask an administrator to install the release .deb manually.".into()),
        Some(26) => return Err("Cannot verify machine identity. Install the release manually.".into()),
        Some(255) => return Err("SSH unavailable. Check credentials and host key.".into()),
        _ => return Err("Automatic setup requires Debian-compatible amd64 or arm64, bash, curl and apt. Install manually using the matching Linux package, macOS .pkg or Windows .msi.".into()),
    }
    let message = String::from_utf8(bytes).map_err(|_| "Invalid SSH response")?;
    let message = message.trim_end();
    if apply {
        if message != "installed" {
            return Err("Unexpected installation result.".into());
        }
    } else {
        fields(message)?;
    }
    Ok(message.into())
}

// Both SSH transports feed this script to Bash on a Unix destination,
// including when the desktop was built from a Windows checkout.
pub(super) fn script() -> String {
    unix_script(include_str!("ssh_package.sh"))
}

fn unix_script(source: &str) -> String {
    source.replace("\r\n", "\n")
}

pub(super) fn run(
    endpoint: &str,
    proposal: Option<&str>,
    socket: Option<&Path>,
) -> Result<String, String> {
    let cmd = command(endpoint, proposal, socket)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Cannot start SSH worker")?;
    runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(if proposal.is_some() { 300 } else { 110 }),
            execute(cmd, proposal.is_some(), script().as_bytes()),
        )
        .await
        .map_err(|_| "SSH timed out. Check remote package state before retrying.")?
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssh_login_reprobe_package_script_normalizes_windows_checkout() {
        let expected = script();
        assert!(!expected.contains('\r'));
        assert_eq!(unix_script(&expected.replace('\n', "\r\n")), expected);
        assert_eq!(unix_script("echo x\r\necho y\n"), "echo x\necho y\n");
    }

    #[test]
    fn ssh_login_reprobe_never_installs_on_a_forwarding_gateway() {
        let endpoint = "ssh://dev@gateway?tcp=other:7777";
        assert!(
            command(endpoint, None, None)
                .unwrap_err()
                .contains("manually")
        );
        let socket = Path::new("/tmp/fixture/master");
        let probe = command("ssh://dev@build?tcp=127.0.0.1:7777", None, Some(socket)).unwrap();
        let args = probe.as_std().get_args().collect::<Vec<_>>();
        assert!(args.contains(&socket.as_os_str()));
        assert!(args.contains(&std::ffi::OsStr::new("ProxyCommand=/bin/false")));
    }

    #[test]
    fn only_validated_package_fields_enter_remote_command() {
        let digest = "a".repeat(64);
        for old in ["absent", "0.1.0-1"] {
            let cmd = command(
                "ssh://dev@build:2222/socket",
                Some(&format!("{old} amd64 {digest} {digest}")),
                None,
            )
            .unwrap();
            let args = cmd
                .as_std()
                .get_args()
                .map(|arg| arg.to_str().unwrap())
                .collect::<Vec<_>>();
            assert!(args.ends_with(&[
                "-p",
                "2222",
                "--",
                "dev@build",
                "bash",
                "-s",
                "--",
                VERSION,
                old,
                "amd64",
                &digest,
                &digest
            ]));
        }
        for proposal in [
            format!("1;id amd64 {digest} {digest}"),
            format!("absent amd64\nid {digest} {digest}"),
            format!("absent amd64 123 {digest}"),
            format!("absent amd64 {digest} 123"),
        ] {
            assert!(command("ssh://dev", Some(&proposal), None).is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn ssh_login_reprobe_verifies_identity_before_apt_and_checks_installed_version() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        // A fake remote shell, with no SSH, network, credentials or privilege changes.
        for (name, body) in [
            (
                "dpkg",
                "if [[ $1 == --print-architecture ]]; then echo amd64; fi",
            ),
            ("dpkg-query", "cat state || exit 1"),
            (
                "dpkg-deb",
                r#"case $3 in Package) echo daedalus;; Version) echo "$RELEASE";; Architecture) echo amd64;; esac"#,
            ),
            (
                "sudo",
                r#"[[ $1 == -n && $2 == apt-get ]] || exit 1
touch invoked
[[ $MODE != fail ]] || exit 1
echo "installed $RELEASE" >state"#,
            ),
            ("apt-get", "exit 1"),
            (
                "curl",
                r#"if [[ ${!#} == *.sha256 ]]; then
    printf fixture | sha256sum | sed "s/  -/  daedalus-$RELEASE-amd64.deb/"
else
    while [[ $1 != -o ]]; do shift; done
    if [[ $MODE == fail ]]; then MODE=fixture; fi
    printf %s "${MODE:-fixture}" > "$2"
fi"#,
            ),
        ] {
            let path = dir.join(name);
            fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let fixture = script().replace("/etc/machine-id", "machine-id");
        let no_sudo = fixture.replace("command -v sudo", "command -v daedalus_test_missing_sudo");
        fs::write(dir.join("machine-id"), format!("{}\n", "1".repeat(32))).unwrap();
        let run = |proposal: Option<&str>, mode: &str| {
            let mut cmd = Command::new("/bin/bash");
            cmd.current_dir(dir)
                .env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
                .env("RELEASE", VERSION)
                .env("MODE", mode)
                .args(["-s", "--", VERSION]);
            if let Some(package) = proposal {
                cmd.args(fields(package).unwrap());
            }
            cmd.stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            execute(
                cmd,
                proposal.is_some(),
                if mode == "missing" {
                    no_sudo.as_bytes()
                } else {
                    fixture.as_bytes()
                },
            )
        };
        let install = run(None, "").await.unwrap();
        assert!(install.starts_with("absent amd64 "));
        fs::write(dir.join("machine-id"), format!("{}\n", "2".repeat(32))).unwrap();
        assert!(
            run(Some(&install), "")
                .await
                .unwrap_err()
                .contains("changed")
        );
        fs::write(dir.join("machine-id"), format!("{}\n", "1".repeat(32))).unwrap();
        assert!(run(None, "missing").await.unwrap_err().contains("manually"));

        assert!(!dir.join("invoked").exists());
        assert!(
            run(Some(&install), "bad")
                .await
                .unwrap_err()
                .contains("verification")
        );
        fs::write(dir.join("state"), "installed 0.0.1").unwrap();
        assert!(
            run(Some(&install), "")
                .await
                .unwrap_err()
                .contains("changed")
        );
        assert!(!dir.join("invoked").exists());
        let upgrade = run(None, "").await.unwrap();
        assert!(
            run(Some(&upgrade), "fail")
                .await
                .unwrap_err()
                .contains("Install failed")
        );
        assert!(dir.join("invoked").exists());
        assert_eq!(run(Some(&upgrade), "").await.unwrap(), "installed");
    }
}
