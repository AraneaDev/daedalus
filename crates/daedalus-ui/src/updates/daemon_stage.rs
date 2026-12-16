//! A reviewed candidate lives in the managed directory until approved or dropped.
use super::{Channel, DOWNLOAD, LATEST, PREVIEW, Policy, Request, fetch, newer, portable};
use semver::Version;
use std::fs;
use std::io::{self, Read, Seek};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::{NamedTempFile, TempPath};

#[derive(Debug)]
pub(super) struct Staged {
    pub(super) version: Version,
    pub(super) exe: PathBuf,
    dir: PathBuf,
    candidate: TempPath,
    original: [u8; 32],
    digest: [u8; 32],
    policy: Policy,
}

pub(super) fn eligible(dir: &Path, exe: &Path, policy: Policy) -> io::Result<()> {
    if policy.request != Request::Download || !policy.active(dir)? {
        return Err(io::Error::other(
            "Daemon update disabled or preferences changed",
        ));
    }
    portable::managed_image(
        dir,
        exe,
        "daedalusd",
        "daemon-managed-v1",
        b"daedalusd-v1\n",
    )?;
    if exe.canonicalize()? != exe || exe.metadata()?.permissions().mode() & 0o100 == 0 {
        return Err(io::Error::other("Expected a managed daemon executable"));
    }
    Ok(())
}

pub(super) fn prepare(
    dir: &Path,
    exe: &Path,
    current: &str,
    policy: Policy,
) -> io::Result<Option<Staged>> {
    let client = super::release_client()?;
    prepare_with(dir, exe, current, policy, |url| fetch(&client, url))
}

fn sidecar(body: impl Read) -> io::Result<String> {
    let mut text = String::new();
    body.take(513).read_to_string(&mut text)?;
    if text.len() > 512 {
        return Err(io::Error::other("Oversized release metadata"));
    }
    Ok(text)
}

pub(super) fn prepare_with<R: Read>(
    dir: &Path,
    exe: &Path,
    current: &str,
    policy: Policy,
    get: impl Fn(&str) -> io::Result<R>,
) -> io::Result<Option<Staged>> {
    eligible(dir, exe, policy)?;
    let original = portable::installed_hash(exe)?;
    let mut metadata = Vec::new();
    get(match policy.channel {
        Channel::Stable => LATEST,
        Channel::Preview => PREVIEW,
    })?
    .take(4 * 1024 * 1024)
    .read_to_end(&mut metadata)?;
    let Some(version) = newer(&metadata, current, policy.channel)? else {
        return Ok(None);
    };
    let base = format!("{DOWNLOAD}/v{version}");
    // Release bundles and the portable UI are built together from one action API.
    let ui = portable::asset(&version)?;
    if sidecar(get(&format!("{base}/{ui}.api"))?)?.trim()
        != daedalus_proto::actions::VERSION.to_string()
    {
        return Err(io::Error::other("Incompatible daemon action API"));
    }
    let folder = dir.join("portable");
    let release = format!(
        "daedalus-v{version}-{}-unknown-linux-gnu",
        std::env::consts::ARCH
    );
    let name = format!("{release}.tar.gz");
    let checksum = sidecar(get(&format!("{base}/{name}.sha256"))?)?;
    let mut archive = tempfile::tempfile_in(&folder)?;
    let hash = portable::copy_and_hash(get(&format!("{base}/{name}"))?, &mut archive)?;
    portable::verify_checksum(&name, &checksum, hash)?;
    archive.rewind()?;
    eligible(dir, exe, policy)?;
    let mut stage = NamedTempFile::new_in(&folder)?;
    let digest = extract(archive, &format!("{release}/daedalusd"), &mut stage)?;
    portable::verify_elf(stage.path())?;
    stage
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o700))?;
    stage.as_file().sync_all()?;
    Ok(Some(Staged {
        version,
        exe: exe.to_owned(),
        dir: dir.to_owned(),
        candidate: stage.into_temp_path(),
        original,
        digest,
        policy,
    }))
}

// Stream just the selected binary, never unpack archive paths into the installation.
fn extract(archive: fs::File, member: &str, stage: &mut NamedTempFile) -> io::Result<[u8; 32]> {
    let mut child = Command::new("/usr/bin/tar")
        .env_clear()
        .args(["-xzOf", "-", "--", member])
        .stdin(archive)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = portable::copy_and_hash(child.stdout.take().expect("piped output"), stage);
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let digest = result?;
    if !status.success() {
        return Err(io::Error::other(
            "Cannot extract daemon from release archive",
        ));
    }
    Ok(digest)
}

impl Staged {
    #[cfg(test)]
    pub(super) fn candidate(&self) -> &Path {
        &self.candidate
    }

    #[cfg(test)]
    fn apply(self, health: impl FnOnce(&Path, &Version) -> io::Result<()>) -> io::Result<()> {
        self.apply_checked(|_, _| Ok(()), health, || Ok(()))
    }

    pub(super) fn apply_checked(
        self,
        verify: impl FnOnce(&Path, &Version) -> io::Result<()>,
        health: impl FnOnce(&Path, &Version) -> io::Result<()>,
        recover: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        eligible(&self.dir, &self.exe, self.policy)?;
        let _lock = portable::update_lock(&self.dir.join("portable"))?;
        let meta = self.candidate.symlink_metadata()?;
        if !meta.is_file()
            || meta.permissions().mode() & 0o7777 != 0o700
            || portable::installed_hash(&self.candidate)? != self.digest
            || portable::installed_hash(&self.exe)? != self.original
        {
            return Err(io::Error::other("Daemon changed since review"));
        }
        eligible(&self.dir, &self.exe, self.policy)?;
        verify(&self.candidate, &self.version)?;
        eligible(&self.dir, &self.exe, self.policy)?;
        let meta = self.candidate.symlink_metadata()?;
        if !meta.is_file()
            || meta.permissions().mode() & 0o7777 != 0o700
            || portable::installed_hash(&self.candidate)? != self.digest
            || portable::installed_hash(&self.exe)? != self.original
        {
            return Err(io::Error::other("Daemon changed during verification"));
        }
        let backup = self.exe.with_file_name("daedalusd.previous");
        portable::backup_image(&self.exe, &backup)?;
        self.candidate.persist(&self.exe).map_err(|e| e.error)?;
        if let Err(error) = health(&self.exe, &self.version) {
            fs::rename(&backup, &self.exe).map_err(|rollback| {
                io::Error::other(format!(
                    "{error} · Could not restore {}: {rollback}",
                    backup.display()
                ))
            })?;
            recover().map_err(|why| {
                io::Error::other(format!(
                    "{error} · Previous executable restored but session recovery failed: {why}"
                ))
            })?;
            return Err(io::Error::other(format!(
                "{error} · Previous daemon executable restored"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
