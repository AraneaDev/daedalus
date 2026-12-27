//! Pi checks every local session header before trying prefixes or other projects.
//! Only permit a unique exact local match. Never parse conversation entries.
use crate::file_read::{open_relative, open_workspace_path};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::{fs::MetadataExt, io::AsRawFd};
use std::path::Path;
use uuid::Uuid;

#[derive(Deserialize)]
struct Header {
    #[serde(rename = "type")]
    kind: String,
    version: u32,
    id: String,
    cwd: String,
}

pub(super) fn record(home: &Path, cwd: &Path, id: Uuid) -> Option<(u64, u64)> {
    if !cwd.is_absolute() || cwd.canonicalize().ok()? != cwd || id.is_nil() {
        return None;
    }
    let project = cwd
        .to_str()?
        .strip_prefix('/')?
        .replace(['/', '\\', ':'], "-");
    let relative = Path::new(".pi/agent/sessions").join(format!("--{project}--"));
    let dir = open_workspace_path(home, &relative, true).ok()?;
    let entries = std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd())).ok()?;
    let mut found = None;
    let expected = id.to_string();
    for (index, entry) in entries.enumerate() {
        if index >= 256 {
            return None;
        }
        let name = entry.ok()?.file_name();
        if !name.to_str()?.ends_with(".jsonl") {
            continue;
        }
        let file = open_relative(dir.try_clone().ok()?, Path::new(&name), false).ok()?;
        let meta = file.metadata().ok()?;
        let mut line = Vec::new();
        BufReader::new(file.take(8192))
            .read_until(b'\n', &mut line)
            .ok()?;
        if !line.ends_with(b"\n") {
            return None;
        }
        let header: Header = serde_json::from_slice(&line).ok()?;
        if header.id == expected {
            if found.is_some()
                || header.version != 3
                || header.kind != "session"
                || header.cwd != cwd.to_str()?
                || meta.uid() != nix::unistd::geteuid().as_raw()
                || meta.nlink() != 1
            {
                return None;
            }
            found = Some((meta.dev(), meta.ino()));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exact_unique_local_header_only() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let cwd = Path::new("/tmp");
        let dir = home.join(".pi/agent/sessions/--tmp--");
        fs::create_dir_all(&dir).unwrap();
        let id = Uuid::new_v4();
        let header = format!(r#"{{"type":"session","version":3,"id":"{id}","cwd":"/tmp"}}"#);
        let path = dir.join("first.jsonl");
        let other = dir.join("other.jsonl");
        let read = || record(home, cwd, id);
        assert!(read().is_none());
        fs::write(&path, format!("{header}\nnot parsed")).unwrap();
        let original = read().unwrap();
        fs::copy(&path, &other).unwrap();
        assert!(read().is_none());
        fs::rename(&other, &path).unwrap();
        assert_ne!(original, read().unwrap());
        fs::write(&path, format!("{}\n", header.replace("/tmp", "/else"))).unwrap();
        assert!(read().is_none());
        fs::write(&path, format!("{header}{}\n", " ".repeat(8192))).unwrap();
        assert!(read().is_none());
        fs::rename(&path, &other).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert!(read().is_none());
    }
}

#[test]
fn resume_provider_identity_pi_rejects_prefixes_overrides_and_wrappers() {
    use super::Session;
    use daedalus_proto::PaneRole;
    let id = Uuid::new_v4();
    let command = Session::Pi(id).argv();
    let recognize = |argv: &[String]| Session::recognize(PaneRole::Agent, Some(argv));
    assert_eq!(recognize(&command), Some(Session::Pi(id)));
    for (i, value) in [
        (0, "/tmp/pi"),
        (1, "--online"),
        (2, "--extension"),
        (3, "--session-id"),
        (4, "1234"),
    ] {
        let mut bad = command.clone();
        bad[i] = value.into();
        assert_eq!(recognize(&bad), None);
    }
    let mut bad = command;
    bad.push("--resume".into());
    assert_eq!(recognize(&bad), None);
}
