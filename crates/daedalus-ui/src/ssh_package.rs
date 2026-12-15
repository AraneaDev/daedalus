//! Noninteractive Debian package maintenance. Only fixed shell code crosses SSH.
use daedalus_proto::remote::SshTarget;
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) fn fields(package: &str) -> Result<[&str; 3], String> {
    let bad = "Invalid SSH package proposal.";
    let [old, arch, digest]: [&str; 3] = package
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
        || digest.len() != 64
        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(bad.into());
    }
    Ok([old, arch, digest])
}

fn command(endpoint: &str, proposal: Option<&str>) -> Result<Command, String> {
    let target = SshTarget::parse(endpoint)?;
    if !VERSION.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Err("Maintenance requires a stable release.".into());
    }
    let mut cmd = Command::new("ssh");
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

async fn execute(mut cmd: Command, apply: bool) -> Result<String, String> {
    let io = |_| "SSH package check interrupted. Check the machine before retrying.";
    let mut child = cmd.spawn().map_err(io)?;
    let mut input = child.stdin.take().ok_or("Missing SSH input")?;
    input
        .write_all(include_bytes!("ssh_package.sh"))
        .await
        .map_err(io)?;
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
    match status.code() {
        Some(0) => {}
        Some(20) => return Err("Already installed at this version or newer.".into()),
        Some(21) => return Err("Release download or package verification failed.".into()),
        Some(22) => return Err("Remote package changed. Review again.".into()),
        Some(23) => {
            return Err("Install failed. Check noninteractive sudo and apt dependencies.".into());
        }
        Some(24) => return Err("Could not verify the installed package version.".into()),
        Some(255) => return Err("SSH unavailable. Check credentials and host key.".into()),
        _ => return Err("Requires Debian amd64 or arm64, bash, curl, sudo and apt.".into()),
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

pub(super) fn run(endpoint: &str, proposal: Option<&str>) -> Result<String, String> {
    let cmd = command(endpoint, proposal)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Cannot start SSH worker")?;
    runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(if proposal.is_some() { 300 } else { 110 }),
            execute(cmd, proposal.is_some()),
        )
        .await
        .map_err(|_| "SSH timed out. Check remote package state before retrying.")?
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_validated_package_fields_enter_remote_command() {
        let digest = "a".repeat(64);
        for old in ["absent", "0.1.0-1"] {
            let cmd = command(
                "ssh://dev@build:2222/socket",
                Some(&format!("{old} amd64 {digest}")),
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
                &digest
            ]));
        }
        for proposal in [
            format!("1;id amd64 {digest}"),
            format!("absent amd64\nid {digest}"),
            "absent amd64 123".into(),
        ] {
            assert!(command("ssh://dev", Some(&proposal)).is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn fixture_ssh_package_verifies_before_apt_and_checks_installed_version() {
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
            execute(cmd, proposal.is_some())
        };
        let install = run(None, "").await.unwrap();
        assert!(install.starts_with("absent amd64 "));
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
