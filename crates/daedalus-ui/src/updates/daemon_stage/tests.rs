use super::super::Mode;
use super::*;
use sha2::{Digest, Sha256};
use std::io::Cursor;

const POLICY: Policy = Policy {
    mode: Mode::Manual,
    channel: Channel::Preview,
    request: Request::Download,
};

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("portable");
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(folder.join("daemon-managed-v1"), b"daedalusd-v1\n").unwrap();
    fs::set_permissions(
        folder.join("daemon-managed-v1"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let exe = folder.join("daedalusd");
    fs::write(&exe, b"working").unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
    Channel::Preview.save(dir.path()).unwrap();
    (dir, exe)
}

fn image() -> Vec<u8> {
    let mut image = vec![0; 64];
    image[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    image[16] = 3;
    image[18] = if cfg!(target_arch = "aarch64") {
        183
    } else {
        62
    };
    image
}

enum Transfer {
    Complete,
    Truncated(&'static str),
    WrongChecksum,
    InvalidArchive,
}

fn prepare_fixture(
    dir: &Path,
    exe: &Path,
    image: &[u8],
    transfer: Transfer,
    api: u32,
) -> io::Result<Staged> {
    let release = format!(
        "daedalus-v2.0.0-rc.1-{}-unknown-linux-gnu",
        std::env::consts::ARCH
    );
    let source = tempfile::tempdir()?;
    fs::create_dir(source.path().join(&release))?;
    fs::write(source.path().join(&release).join("daedalusd"), image)?;
    let archive = Command::new("/usr/bin/tar")
        .env_clear()
        .current_dir(source.path())
        .args(["-czf", "-", &release])
        .output()?;
    assert!(archive.status.success());
    let body = if matches!(transfer, Transfer::InvalidArchive) {
        b"invalid archive".to_vec()
    } else {
        archive.stdout
    };
    use std::fmt::Write;
    let mut digest = String::new();
    for byte in Sha256::digest(&body) {
        write!(digest, "{byte:02x}").unwrap();
    }
    let url = format!("{DOWNLOAD}/v2.0.0-rc.1/{release}.tar.gz");
    let releases = br#"[
        {"tag_name":"v2.0.0-rc.1","draft":false,"prerelease":true},
        {"tag_name":"v3.0.0","draft":true,"prerelease":false}
    ]"#;
    prepare_with(dir, exe, "1.0.0", POLICY, |request| {
        let mut response = if request == PREVIEW {
            releases.to_vec()
        } else if request.ends_with(".api") {
            api.to_string().into_bytes()
        } else if request == format!("{url}.sha256") {
            format!("{digest}  {release}.tar.gz\n").into_bytes()
        } else {
            assert_eq!(request, url);
            body.clone()
        };
        match transfer {
            Transfer::Truncated(suffix) if request.ends_with(suffix) => {
                response.truncate(response.len() / 2);
            }
            Transfer::WrongChecksum if request.ends_with(".sha256") => {
                response[0] ^= 1;
            }
            _ => {}
        }
        Ok(Cursor::new(response))
    })?
    .ok_or_else(|| io::Error::other("missing candidate"))
}

fn reviewed(dir: &Path, exe: &Path) -> Staged {
    prepare_fixture(
        dir,
        exe,
        &image(),
        Transfer::Complete,
        daedalus_proto::actions::VERSION,
    )
    .unwrap()
}

#[test]
fn verified_daemon_stage_package_and_offline() {
    let (dir, exe) = fixture();
    let dir = dir.path();
    let denied = |exe: &Path| {
        prepare_with(dir, exe, "1.0.0", POLICY, |_| -> io::Result<&[u8]> {
            panic!("unexpected fetch")
        })
    };
    let package = dir.join("usr/bin/daedalusd");
    fs::create_dir_all(package.parent().unwrap()).unwrap();
    fs::copy(&exe, &package).unwrap();
    assert!(denied(&package).is_err());
    assert_eq!(fs::read(package).unwrap(), b"working");
    Mode::PackageManager.save(dir).unwrap();
    assert!(denied(&exe).is_err());
    Mode::Manual.save(dir).unwrap();
    let result = prepare_with(dir, &exe, "1.0.0", POLICY, |_| -> io::Result<&[u8]> {
        Err(io::Error::other("offline"))
    });
    if !nix::unistd::Uid::effective().is_root() {
        assert_eq!(result.unwrap_err().to_string(), "offline");
    }
    let marker = dir.join("portable/daemon-managed-v1");
    fs::remove_file(&marker).unwrap();
    assert!(denied(&exe).is_err());
    fs::write(dir.join("marker"), b"daedalusd-v1\n").unwrap();
    std::os::unix::fs::symlink(dir.join("marker"), marker).unwrap();
    assert!(denied(&exe).is_err());
    assert_clean(&exe);
}

#[test]
fn verified_daemon_stage_rejects_bad_artifacts_and_stale_review() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let (dir, exe) = fixture();
    let dir = dir.path();
    let api = daedalus_proto::actions::VERSION;
    let mut wrong = image();
    wrong[18] = if wrong[18] == 183 { 62 } else { 183 };
    assert!(prepare_fixture(dir, &exe, &wrong, Transfer::Complete, api).is_err());
    assert!(prepare_fixture(dir, &exe, &image(), Transfer::WrongChecksum, api).is_err());
    assert!(prepare_fixture(dir, &exe, &image(), Transfer::Complete, api + 1).is_err());
    let candidate = prepare_fixture(dir, &exe, &image(), Transfer::Complete, api).unwrap();
    fs::write(candidate.candidate(), b"changed").unwrap();
    assert!(candidate.apply(|_, _| panic!()).is_err());
    let candidate = prepare_fixture(dir, &exe, &image(), Transfer::Complete, api).unwrap();
    Channel::Stable.save(dir).unwrap();
    assert!(candidate.apply(|_, _| panic!()).is_err());
    assert_clean(&exe);
}

#[test]
fn verified_daemon_stage_rechecks_ownership_after_probe() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    for change_policy in [true, false] {
        let (dir, exe) = fixture();
        let staged = reviewed(dir.path(), &exe);
        let result = staged.apply_checked(
            |candidate, _| {
                assert!(portable::update_lock(&dir.path().join("portable")).is_err());
                if change_policy {
                    Mode::PackageManager.save(dir.path())
                } else {
                    fs::hard_link(candidate, dir.path().join("other-install"))
                }
            },
            |_, _| panic!("must not publish"),
            || panic!("no rollback required"),
        );
        assert!(result.is_err());
        assert_clean(&exe);
    }
}

#[test]
fn verified_daemon_stage_cancel_and_concurrent_replace() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let (dir, exe) = fixture();
    let prepare = || reviewed(dir.path(), &exe);
    let staged = prepare();
    let path = staged.candidate().to_owned();
    drop(staged);
    assert!(!path.exists());
    assert_eq!(fs::read(&exe).unwrap(), b"working");
    let staged = prepare();
    fs::write(&exe, b"other release").unwrap();
    assert!(staged.apply(|_, _| panic!()).is_err());
    assert_eq!(fs::read(&exe).unwrap(), b"other release");
    assert!(!exe.with_file_name("daedalusd.previous").exists());
}

#[test]
fn verified_daemon_stage_health_and_interrupted_handoff() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let (dir, exe) = fixture();
    for failure in [Some("interrupted"), Some("unhealthy"), None] {
        let staged = reviewed(dir.path(), &exe);
        assert_eq!(fs::read(&exe).unwrap(), b"working");
        assert_eq!(fs::read(staged.candidate()).unwrap(), image());
        let mut recovered = false;
        let result = staged.apply_checked(
            |_, _| Ok(()),
            |published, version| {
                assert_eq!(version.to_string(), "2.0.0-rc.1");
                assert_eq!(fs::read(published)?, image());
                assert_eq!(
                    fs::read(published.with_file_name("daedalusd.previous"))?,
                    b"working"
                );
                failure.map_or(Ok(()), |why| Err(io::Error::other(why)))
            },
            || {
                assert!(portable::update_lock(&dir.path().join("portable")).is_err());
                assert_clean(&exe);
                recovered = true;
                Ok(())
            },
        );
        assert_eq!(recovered, failure.is_some());
        if let Some(why) = failure {
            assert!(result.unwrap_err().to_string().contains(why));
            assert_eq!(fs::read(&exe).unwrap(), b"working");
        } else {
            result.unwrap();
            assert_eq!(fs::read(&exe).unwrap(), image());
            assert_eq!(
                fs::read(exe.with_file_name("daedalusd.previous")).unwrap(),
                b"working"
            );
        }
    }
}

fn assert_clean(exe: &Path) {
    assert_eq!(fs::read(exe).unwrap(), b"working");
    for entry in fs::read_dir(exe.parent().unwrap()).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(
            matches!(
                name.to_str(),
                Some("daedalusd" | "daemon-managed-v1" | ".update-lock")
            ),
            "{name:?}"
        );
    }
}

#[test]
fn verified_daemon_stage_truncated_transfer() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let (dir, exe) = fixture();
    for suffix in [PREVIEW, ".api", ".sha256", ".tar.gz"] {
        let result = prepare_fixture(
            dir.path(),
            &exe,
            &image(),
            Transfer::Truncated(suffix),
            daedalus_proto::actions::VERSION,
        );
        assert!(result.is_err(), "{suffix}");
        assert_clean(&exe);
    }
}

#[test]
fn verified_daemon_stage_ownership_changed_after_review() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    for change in ["package", "opt-out", "marker", "candidate", "shared"] {
        let (dir, exe) = fixture();
        let staged = reviewed(dir.path(), &exe);
        let marker = exe.with_file_name("daemon-managed-v1");
        match change {
            "package" => Mode::PackageManager.save(dir.path()).unwrap(),
            "opt-out" => fs::remove_file(marker).unwrap(),
            "marker" => fs::write(marker, b"daedalusd-v2\n").unwrap(),
            "candidate" => {
                // The bytes and permissions match but the reviewed inode is gone.
                let replacement = dir.path().join("replacement");
                fs::copy(staged.candidate(), &replacement).unwrap();
                fs::rename(replacement, staged.candidate()).unwrap();
            }
            _ => fs::hard_link(staged.candidate(), dir.path().join("other-install")).unwrap(),
        }
        let result = staged.apply_checked(
            |_, _| panic!("unexpected probe after {change}"),
            |_, _| panic!("unexpected restart"),
            || panic!("unexpected recovery"),
        );
        assert!(result.is_err());
        assert_clean(&exe);
    }
}

#[test]
fn verified_daemon_stage_corrupt_archive_with_matching_checksum() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let (dir, exe) = fixture();
    let result = prepare_fixture(
        dir.path(),
        &exe,
        &image(),
        Transfer::InvalidArchive,
        daedalus_proto::actions::VERSION,
    );
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("Empty update asset") || error.contains("Cannot extract daemon"),
        "{error}"
    );
    assert_clean(&exe);
}

#[test]
fn verified_daemon_stage_rollback_preserves_intervening_installation() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    for (name, replace) in [
        ("daedalusd", true),
        ("daedalusd.previous", true),
        ("daedalusd", false),
        ("daedalusd.previous", false),
    ] {
        let (dir, exe) = fixture();
        let backup = exe.with_file_name("daedalusd.previous");
        let files = || {
            [&exe, &backup].map(|path| (path.metadata().unwrap().ino(), fs::read(path).unwrap()))
        };
        let mut expected = None;
        let error = reviewed(dir.path(), &exe)
            .apply_checked(
                |_, _| Ok(()),
                |published, _| {
                    let target = published.with_file_name(name);
                    if replace {
                        // A second installer can publish the same version on a new inode.
                        let other = dir.path().join("replacement");
                        fs::copy(&target, &other)?;
                        fs::rename(other, target)?;
                    } else {
                        fs::write(target, b"external release")?;
                    }
                    expected = Some(files());
                    Err(io::Error::other("unhealthy"))
                },
                || panic!("conflict must not trigger a restart"),
            )
            .unwrap_err();
        assert_eq!(files(), expected.unwrap());
        assert!(error.to_string().contains("manual recovery"), "{error}");
    }
}

#[test]
fn verified_daemon_stage_rollback_checks_ownership_after_health_failure() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    for change in ["channel", "notify", "package", "opt-out"] {
        let (dir, exe) = fixture();
        let mut recovered = false;
        let error = reviewed(dir.path(), &exe)
            .apply_checked(
                |_, _| Ok(()),
                |published, _| {
                    assert_eq!(fs::read(published)?, image());
                    match change {
                        "channel" => Channel::Stable.save(dir.path())?,
                        "notify" => Mode::Notify.save(dir.path())?,
                        "package" => Mode::PackageManager.save(dir.path())?,
                        _ => fs::remove_file(exe.with_file_name("daemon-managed-v1"))?,
                    }
                    Err(io::Error::other("unhealthy"))
                },
                || {
                    assert_eq!(fs::read(&exe)?, b"working");
                    recovered = true;
                    Ok(())
                },
            )
            .unwrap_err();
        let restore = matches!(change, "channel" | "notify");
        assert_eq!(recovered, restore, "{change}: {error}");
        if restore {
            assert_clean(&exe);
        } else {
            assert!(error.to_string().contains("manual recovery"), "{error}");
            assert_eq!(fs::read(&exe).unwrap(), image());
            assert_eq!(
                fs::read(exe.with_file_name("daedalusd.previous")).unwrap(),
                b"working"
            );
        }
    }
}
