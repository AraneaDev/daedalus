//! Resolve names in the foreground program's environment. Relative names in
//! cmdline and PATH are relative to that process, not to the daemon.
use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub(super) fn matches(pid: u32, image: &Path, executable: &str) -> bool {
    let proc = Path::new("/proc").join(pid.to_string());
    let cwd = proc.join("cwd");
    let resolve = |name: &str| {
        if name.contains('/') {
            return cwd.join(name).canonicalize().ok();
        }
        let env = std::fs::read(proc.join("environ")).ok()?;
        let path = env
            .split(|&b| b == 0)
            .find_map(|s| s.strip_prefix(b"PATH="))?;
        std::env::split_paths(OsStr::from_bytes(path))
            .map(|dir| cwd.join(dir).join(name))
            .find(|path| {
                path.metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })?
            .canonicalize()
            .ok()
    };
    let Some(expected) = resolve(executable) else {
        return false;
    };
    if image == expected {
        return true;
    }

    // The kernel places the script immediately after the interpreter in
    // argv. An incidental argument naming a script is insufficient evidence.
    let Ok(args) = std::fs::read(proc.join("cmdline")) else {
        return false;
    };
    let Some(script) = args.split(|&b| b == 0).nth(1).filter(|s| !s.is_empty()) else {
        return false;
    };
    if cwd
        .join(OsStr::from_bytes(script))
        .canonicalize()
        .ok()
        .as_ref()
        != Some(&expected)
    {
        return false;
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOFOLLOW)
        .open(expected)
    else {
        return false;
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut header = [0; 256];
    let Ok(n) = file.read(&mut header) else {
        return false;
    };
    let Some(first) = header[..n]
        .split(|&b| b == b'\n')
        .next()
        .and_then(|line| line.strip_prefix(b"#!"))
    else {
        return false;
    };
    let Ok(line) = std::str::from_utf8(first) else {
        return false;
    };
    let mut words = line.split_ascii_whitespace();
    let interpreter = match words.next() {
        Some("/usr/bin/env" | "/bin/env") => words.next(),
        other => other,
    };
    interpreter
        .is_some_and(|name| words.next().is_none() && resolve(name).as_deref() == Some(image))
}

#[test]
fn shell_agent_alias_matches_symlinked_and_relative_scripts_only_under_their_interpreter() {
    use std::os::unix::fs::symlink;
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("codex.js");
    std::fs::write(&script, "#!/bin/sh\nprintf ready\nread line\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    symlink("codex.js", dir.path().join("codex")).unwrap();
    for name in ["codex", "./codex"] {
        let mut child = Command::new(name)
            .current_dir(dir.path())
            .env("PATH", dir.path())
            .stdout(Stdio::piped())
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        // Observe the interpreter only after it has loaded the script.
        let mut ready = [0; 5];
        child.stdout.take().unwrap().read_exact(&mut ready).unwrap();
        assert_eq!(&ready, b"ready");
        let image = std::fs::read_link(format!("/proc/{}/exe", child.id())).unwrap();
        assert!(matches(child.id(), &image, name));
        assert!(!matches(child.id(), Path::new("/bin/cat"), name));
        assert!(!matches(child.id(), &image, "missing"));
        drop(child.stdin.take());
        child.wait().unwrap();
    }
}
