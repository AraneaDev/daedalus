use super::Policy;
use semver::Version;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use tempfile::NamedTempFile;

const MARKER: &[u8] = b"daedalus-ui-v1\n";
const MAX_SIZE: u64 = 256 * 1024 * 1024;

pub(super) fn asset(version: &Version) -> io::Result<String> {
    let target = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "macos-arm64",
        ("macos", "x86_64") => "macos-x86_64",
        ("linux", "aarch64") => "linux-arm64",
        ("linux", "x86_64") => "linux-x86_64",
        ("windows", "x86_64") => "windows-x86_64.exe",
        _ => return Err(io::Error::other("No portable build for this system")),
    };
    Ok(format!("daedalus-ui-{version}-{target}"))
}

#[cfg(unix)]
fn owned(_path: &Path, meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let user = nix::unistd::Uid::effective();
    !user.is_root()
        && meta.uid() == user.as_raw()
        && meta.mode() & 0o022 == 0
        && (!meta.is_dir() || meta.mode() & 0o077 == 0)
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::owned;
#[cfg(all(windows, test))]
pub(super) use windows::set_new_owner;

pub(super) fn managed(dir: &Path, exe: &Path) -> io::Result<()> {
    let folder = dir.join("portable");
    let expected = folder.join(format!("daedalus-ui{}", std::env::consts::EXE_SUFFIX));
    let marker = folder.join("managed-v1");
    let denied = || io::Error::other("Downloads require the managed portable client");
    if exe != expected || !exe.is_absolute() {
        return Err(denied());
    }
    for path in [&folder, &expected, &marker] {
        let meta = path.symlink_metadata().map_err(|_| denied())?;
        if !(if path == &folder {
            meta.is_dir()
        } else {
            meta.is_file()
        }) || !owned(path, &meta)
            || (path == &marker && meta.len() != MARKER.len() as u64)
        {
            return Err(denied());
        }
    }
    if fs::read(marker)? != MARKER {
        return Err(denied());
    }
    Ok(())
}

fn copy_and_hash(mut body: impl Read, mut out: impl Write) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    let mut size = 0;
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > MAX_SIZE {
            return Err(io::Error::other("Client asset too large"));
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    if size == 0 {
        return Err(io::Error::other("Empty client image"));
    }
    Ok(hash.finalize().into())
}

pub(super) fn installed_hash(exe: &Path) -> io::Result<[u8; 32]> {
    copy_and_hash(File::open(exe)?, io::sink())
}

pub(super) fn install(
    dir: &Path,
    exe: &Path,
    name: &str,
    checksum: &str,
    original: [u8; 32],
    body: impl Read,
    policy: Policy,
) -> io::Result<()> {
    managed(dir, exe)?;
    let folder = dir.join("portable");
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(".update-lock"))?;
    lock.try_lock().map_err(io::Error::other)?;
    let mut stage = NamedTempFile::new_in(&folder)?;
    let digest = copy_and_hash(body, &mut stage)?;
    let mut expected = String::new();
    for byte in digest {
        use std::fmt::Write;
        write!(expected, "{byte:02x}").expect("writing to a string");
    }
    expected.push_str("  ");
    expected.push_str(name);
    if checksum.trim_end() != expected {
        return Err(io::Error::other("Client checksum mismatch"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        stage
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    windows::set_new_owner(stage.path())?;
    #[cfg(target_os = "linux")]
    elf::verify(File::open(stage.path())?, std::env::consts::ARCH)?;
    stage.as_file().sync_all()?;
    managed(dir, exe)?;
    if !policy.active(dir)? {
        return Err(io::Error::other("Update preferences changed"));
    }
    // A second launch may have completed its download and swap before we took
    // the lock. Preserve the rollback copy and never overwrite a different upgrade.
    let installed = installed_hash(exe)?;
    if installed == digest {
        return Ok(());
    }
    if installed != original {
        return Err(io::Error::other("Desktop client changed during update"));
    }
    replace(stage, exe, &folder.join("daedalus-ui.previous"))
}

// Keep the prior image available for manual recovery. A failed atomic swap leaves
// the executable in place. Windows requires moving the running image aside first.
#[cfg(unix)]
fn replace(stage: NamedTempFile, exe: &Path, backup: &Path) -> io::Result<()> {
    let link = exe.with_file_name(format!(".backup-{}", uuid::Uuid::new_v4()));
    fs::hard_link(exe, &link)?;
    if let Err(e) = fs::rename(&link, backup) {
        let _ = fs::remove_file(link);
        return Err(e);
    }
    stage.persist(exe)?;
    Ok(())
}

#[cfg(windows)]
fn replace(stage: NamedTempFile, exe: &Path, backup: &Path) -> io::Result<()> {
    fs::rename(exe, backup)?;
    if let Err(e) = stage.persist(exe) {
        fs::rename(backup, exe)?;
        return Err(e.error);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod elf;
