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

fn prepare_fixture(
    dir: &Path,
    exe: &Path,
    image: &[u8],
    corrupt: bool,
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
    use std::fmt::Write;
    let mut digest = String::new();
    for byte in Sha256::digest(&archive.stdout) {
        write!(digest, "{byte:02x}").unwrap();
    }
    let url = format!("{DOWNLOAD}/v2.0.0-rc.1/{release}.tar.gz");
    let releases = br#"[
        {"tag_name":"v2.0.0-rc.1","draft":false,"prerelease":true},
        {"tag_name":"v3.0.0","draft":true,"prerelease":false}
    ]"#;
    prepare_with(dir, exe, "1.0.0", POLICY, |request| {
        let response = if request == PREVIEW {
            releases.to_vec()
        } else if request.ends_with(".api") {
            api.to_string().into_bytes()
        } else if request == format!("{url}.sha256") {
            format!("{digest}  {release}.tar.gz\n").into_bytes()
        } else {
            assert_eq!(request, url);
            let mut bytes = archive.stdout.clone();
            if corrupt {
                bytes.push(1);
            }
            bytes
        };
        Ok(Cursor::new(response))
    })?
    .ok_or_else(|| io::Error::other("missing candidate"))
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
    assert!(denied(&dir.join("package/daedalusd")).is_err());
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
    assert_eq!(fs::read(exe).unwrap(), b"working");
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
    assert!(prepare_fixture(dir, &exe, &wrong, false, api).is_err());
    assert!(prepare_fixture(dir, &exe, &image(), true, api).is_err());
    assert!(prepare_fixture(dir, &exe, &image(), false, api + 1).is_err());
    let candidate = prepare_fixture(dir, &exe, &image(), false, api).unwrap();
    fs::write(candidate.candidate(), b"changed").unwrap();
    assert!(candidate.apply(|_, _| panic!()).is_err());
    let candidate = prepare_fixture(dir, &exe, &image(), false, api).unwrap();
    Channel::Stable.save(dir).unwrap();
    assert!(candidate.apply(|_, _| panic!()).is_err());
    assert_eq!(fs::read(exe).unwrap(), b"working");
}

#[test]
fn verified_daemon_stage_rechecks_ownership_after_probe() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let (dir, exe) = fixture();
    let staged = prepare_fixture(
        dir.path(),
        &exe,
        &image(),
        false,
        daedalus_proto::actions::VERSION,
    )
    .unwrap();
    let result = staged.apply_checked(
        |_, _| Mode::PackageManager.save(dir.path()),
        |_, _| panic!("must not publish"),
        || panic!("no rollback required"),
    );
    assert!(result.is_err());
    assert_eq!(fs::read(exe).unwrap(), b"working");
}

#[test]
fn verified_daemon_stage_cancel_and_concurrent_replace() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let (dir, exe) = fixture();
    let prepare = || {
        prepare_fixture(
            dir.path(),
            &exe,
            &image(),
            false,
            daedalus_proto::actions::VERSION,
        )
        .unwrap()
    };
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
        let staged = prepare_fixture(
            dir.path(),
            &exe,
            &image(),
            false,
            daedalus_proto::actions::VERSION,
        )
        .unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"working");
        assert_eq!(fs::read(staged.candidate()).unwrap(), image());
        let result = staged.apply(|published, version| {
            assert_eq!(version.to_string(), "2.0.0-rc.1");
            assert_eq!(fs::read(published)?, image());
            assert_eq!(
                fs::read(published.with_file_name("daedalusd.previous"))?,
                b"working"
            );
            failure.map_or(Ok(()), |why| Err(io::Error::other(why)))
        });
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
