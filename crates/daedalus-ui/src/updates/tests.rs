use super::*;
use sha2::{Digest, Sha256};
use std::fs;

const AUTO: Policy = Policy {
    mode: Mode::Automatic,
    channel: Channel::Stable,
    request: Request::Poll,
};

fn hex_digest(image: &[u8]) -> String {
    use std::fmt::Write;
    let mut value = String::new();
    for byte in Sha256::digest(image) {
        write!(value, "{byte:02x}").unwrap();
    }
    value
}

fn payload() -> Vec<u8> {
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

const RELEASE: &[u8] = br#"{"tag_name":"v99.10.0","draft":false,"prerelease":false}"#;

#[test]
fn only_newer_stable_tags_are_offered() {
    assert_eq!(
        newer(RELEASE, "99.9.9", Channel::Stable).unwrap(),
        Some(Version::new(99, 10, 0))
    );
    for version in ["99.10.0", "100.0.0"] {
        assert_eq!(newer(RELEASE, version, Channel::Stable).unwrap(), None);
    }
    for tag in [
        "v99.10.0-rc.1",
        "99.10.0",
        "v99.10.0/other",
        "v99.10.0+build",
    ] {
        let json = serde_json::json!({"tag_name": tag, "draft": false, "prerelease": false});
        assert!(newer(json.to_string().as_bytes(), "1.0.0", Channel::Stable).is_err());
    }
}

#[test]
fn manual_default_and_opt_out_never_poll() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    assert_eq!(Mode::load(dir).unwrap(), Mode::Manual);
    for (mode, manual) in [
        (Mode::Manual, false),
        (Mode::PackageManager, true),
        (Mode::PackageManager, false),
    ] {
        mode.save(dir).unwrap();
        assert_eq!(Mode::load(dir).unwrap(), mode);
        let result = check_release(
            dir,
            dir,
            Policy {
                mode,
                request: if manual {
                    Request::Check
                } else {
                    Request::Poll
                },
                ..AUTO
            },
            |_| -> io::Result<&[u8]> { panic!("unexpected network request") },
            || panic!(),
        );
        assert!(result.unwrap().is_none());
    }
}

#[test]
fn package_installations_only_fetch_metadata_and_link_to_release_notes() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for mode in [Mode::Manual, Mode::Notify, Mode::Automatic] {
        mode.save(dir).unwrap();
        let result = check_release(
            dir,
            &dir.join("package"),
            Policy {
                mode,
                request: if mode == Mode::Manual {
                    Request::Check
                } else {
                    Request::Poll
                },
                ..AUTO
            },
            |url| {
                assert_eq!(url, LATEST);
                Ok(RELEASE)
            },
            || panic!(),
        )
        .unwrap()
        .unwrap();
        let Outcome::Message(result) = result else {
            panic!()
        };
        assert!(result.contains("99.10.0") && result.contains("release notes"));
    }
    assert_eq!(
        NOTES,
        "https://github.com/AraneaDev/daedalus/releases/latest"
    );
    assert!(UpdateCommand::Notes.label().contains("release notes"));
}

fn fixture() -> Option<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("portable");
    fs::create_dir(&folder).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let exe = folder.join(format!("daedalus-ui{}", std::env::consts::EXE_SUFFIX));
    fs::write(&exe, b"old client").unwrap();
    fs::write(folder.join("managed-v1"), b"daedalus-ui-v1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(folder.join("managed-v1"), fs::Permissions::from_mode(0o600)).unwrap();
    }
    #[cfg(windows)]
    for path in [&folder, &exe, &folder.join("managed-v1")] {
        portable::set_new_owner(path).unwrap();
    }
    Mode::Automatic.save(dir.path()).unwrap();
    #[cfg(unix)]
    if nix::unistd::Uid::effective().is_root() {
        assert!(portable::managed(dir.path(), &exe).is_err());
        return None;
    }
    Some((dir, exe))
}

#[test]
fn managed_replacement_keeps_previous_image_and_ignores_daemon() {
    let Some((dir, exe)) = fixture() else { return };
    let dir = dir.path();
    let daemon = dir.join("portable/daedalusd");
    fs::write(&daemon, b"unchanged").unwrap();
    let name = portable::asset(&Version::new(99, 10, 0)).unwrap();
    let url = format!("{DOWNLOAD}/v99.10.0/{name}");
    let payload = payload();
    let digest = hex_digest(&payload);
    let result = check_release(
        dir,
        &exe,
        AUTO,
        |request| {
            if request == LATEST {
                return Ok(io::Cursor::new(RELEASE.to_vec()));
            }
            if request.ends_with(".api") {
                return Ok(io::Cursor::new(
                    daedalus_proto::actions::VERSION.to_string().into_bytes(),
                ));
            }
            if request == url {
                return Ok(io::Cursor::new(payload.clone()));
            }
            assert_eq!(request, format!("{url}.sha256"));
            Ok(io::Cursor::new(format!("{digest}  {name}\n").into_bytes()))
        },
        || Ok(()),
    )
    .unwrap()
    .unwrap();
    assert!(matches!(result, Outcome::Ready(_, _)));
    assert_eq!(fs::read(&exe).unwrap(), payload);
    portable::managed(dir, &exe).expect("replacement remains user-owned and eligible");
    assert_eq!(
        fs::read(dir.join("portable/daedalus-ui.previous")).unwrap(),
        b"old client"
    );
    assert_eq!(fs::read(daemon).unwrap(), b"unchanged");
}

#[test]
fn corrupt_partial_mislabeled_or_cancelled_update_leaves_original() {
    let Some((dir, exe)) = fixture() else { return };
    let dir = dir.path();
    let image = payload();
    let digest = hex_digest(&image);
    let original = portable::installed_hash(&exe).unwrap();
    let checksum = format!("{digest}  client\n");
    for (name, body) in [
        ("client", "new"),
        ("client", "corruption"),
        ("other", "new client"),
    ] {
        assert!(
            portable::install(dir, &exe, name, &checksum, original, body.as_bytes(), AUTO).is_err()
        );
    }
    Mode::PackageManager.save(dir).unwrap();
    assert!(portable::install(dir, &exe, "client", &checksum, original, &image[..], AUTO).is_err());
    Mode::Automatic.save(dir).unwrap();
    fs::create_dir(dir.join("portable/daedalus-ui.previous")).unwrap();
    assert!(portable::install(dir, &exe, "client", &checksum, original, &image[..], AUTO).is_err());
    assert_eq!(fs::read(&exe).unwrap(), b"old client");
}

#[test]
fn marker_and_install_location_are_both_required() {
    let Some((dir, exe)) = fixture() else { return };
    let dir = dir.path();
    let marker = dir.join("portable/managed-v1");
    assert!(portable::managed(dir, &exe).is_ok());
    assert!(portable::managed(dir, &dir.join("daedalus-ui")).is_err());
    fs::write(&marker, "other").unwrap();
    assert!(portable::managed(dir, &exe).is_err());
    fs::remove_file(&marker).unwrap();
    assert!(portable::managed(dir, &exe).is_err());
    #[cfg(unix)]
    {
        let other = dir.join("other");
        fs::write(&other, "daedalus-ui-v1\n").unwrap();
        std::os::unix::fs::symlink(&other, &marker).unwrap();
        assert!(portable::managed(dir, &exe).is_err());
    }
}

#[test]
fn palette_offers_all_client_controls_without_a_daemon() {
    use daedalus_ui::{input::UiAction, state::AppState};
    let mut state = AppState::new();
    state.action_palette.query = "client updates".into();
    let actions: Vec<_> = state
        .global_palette_commands()
        .iter()
        .map(|entry| entry.ui_action())
        .collect();
    assert_eq!(
        actions,
        [
            UpdateCommand::Check,
            UpdateCommand::Stable,
            UpdateCommand::Preview,
            UpdateCommand::Download,
            UpdateCommand::Restart,
            UpdateCommand::Daemon,
            UpdateCommand::StageDaemon,
            UpdateCommand::Notes,
            UpdateCommand::ReplayNotes,
            UpdateCommand::Status,
            UpdateCommand::Manual,
            UpdateCommand::Notify,
            UpdateCommand::Automatic,
            UpdateCommand::PackageManager,
        ]
        .map(UiAction::ClientUpdate)
    );
}

#[test]
fn delayed_check_preserves_the_first_upgrade_and_rollback_copy() {
    let image = payload();
    let api = daedalus_proto::actions::VERSION.to_string();
    for installed in [&image[..], &b"different upgrade"[..]] {
        let Some((dir, exe)) = fixture() else { return };
        let dir = dir.path();
        let backup = dir.join("portable/daedalus-ui.previous");
        let name = portable::asset(&Version::new(99, 10, 0)).unwrap();
        let checksum = format!("{}  {name}\n", hex_digest(&image));
        let result = check_release(
            dir,
            &exe,
            AUTO,
            |request| {
                if request == LATEST {
                    // Simulate a faster launch replacing the executable while metadata is in flight.
                    fs::rename(&exe, &backup)?;
                    fs::copy(&backup, &exe)?;
                    fs::write(&exe, installed)?;
                    #[cfg(windows)]
                    portable::set_new_owner(&exe)?;
                    return Ok(RELEASE);
                }
                if request.ends_with(".sha256") {
                    return Ok(checksum.as_bytes());
                }
                if request.ends_with(".api") {
                    return Ok(api.as_bytes());
                }
                Ok(&image[..])
            },
            || Ok(()),
        );
        assert_eq!(result.is_ok(), installed == image);
        assert_eq!(fs::read(&exe).unwrap(), installed);
        assert_eq!(fs::read(&backup).unwrap(), b"old client");
    }
}

#[test]
fn preview_is_opt_in_and_selects_highest_published_semver() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(Channel::load(dir.path()).unwrap(), Channel::Stable);
    Channel::Preview.save(dir.path()).unwrap();
    assert_eq!(Channel::load(dir.path()).unwrap(), Channel::Preview);
    let list = br#"[
        {"tag_name":"v3.0.0","draft":true,"prerelease":false},
        {"tag_name":"v2.0.0-rc.2","draft":false,"prerelease":true},
        {"tag_name":"v1.1.0","draft":false,"prerelease":false}
    ]"#;
    assert_eq!(
        newer(list, "1.0.0", Channel::Preview).unwrap(),
        Some(Version::parse("2.0.0-rc.2").unwrap())
    );
    assert_eq!(newer(list, "2.0.0", Channel::Preview).unwrap(), None);
}

#[test]
fn offline_and_incompatible_downloads_never_replace_the_client() {
    let Some((dir, exe)) = fixture() else { return };
    Mode::Manual.save(dir.path()).unwrap();
    let policy = Policy {
        mode: Mode::Manual,
        request: Request::Download,
        ..AUTO
    };
    let api = daedalus_proto::actions::VERSION.to_string();
    for metadata in [None, Some("99"), Some(api.as_str())] {
        let result = check_release(
            dir.path(),
            &exe,
            policy,
            |url| {
                if url == LATEST {
                    return Ok(RELEASE);
                }
                assert!(url.ends_with(".api"));
                metadata
                    .map(str::as_bytes)
                    .ok_or_else(|| io::Error::other("offline"))
            },
            || {
                assert_eq!(metadata, Some(api.as_str()));
                Err(io::Error::other("incompatible host"))
            },
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"old client");
        assert!(!exe.with_file_name("daedalus-ui.previous").exists());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn valid_checksum_for_wrong_architecture_cannot_replace_the_client() {
    let Some((dir, exe)) = fixture() else { return };
    let mut image = payload();
    image[18] = if image[18] == 183 { 62 } else { 183 };
    let checksum = format!("{}  client", hex_digest(&image));
    let original = portable::installed_hash(&exe).unwrap();
    let error = portable::install(
        dir.path(),
        &exe,
        "client",
        &checksum,
        original,
        &image[..],
        AUTO,
    )
    .unwrap_err();
    assert!(error.to_string().contains("Linux executable"));
    assert_eq!(fs::read(&exe).unwrap(), b"old client");
}

#[test]
fn one_time_download_preserves_manual_mode_and_leaves_restart_to_the_user() {
    let Some((dir, exe)) = fixture() else { return };
    Mode::Manual.save(dir.path()).unwrap();
    let policy = Policy {
        mode: Mode::Manual,
        request: Request::Download,
        ..AUTO
    };
    let image = payload();
    let asset = portable::asset(&Version::new(99, 10, 0)).unwrap();
    let result = check_release(
        dir.path(),
        &exe,
        policy,
        |url| {
            let bytes = if url == LATEST {
                RELEASE.to_vec()
            } else if url.ends_with(".api") {
                daedalus_proto::actions::VERSION.to_string().into_bytes()
            } else if url.ends_with(".sha256") {
                format!("{}  {asset}", hex_digest(&image)).into_bytes()
            } else {
                image.clone()
            };
            Ok(io::Cursor::new(bytes))
        },
        || Ok(()),
    )
    .unwrap();
    assert!(matches!(result,Some(Outcome::Ready(path,_)) if path==exe));
    assert_eq!(Mode::load(dir.path()).unwrap(), Mode::Manual);
    assert_eq!(fs::read(&exe).unwrap(), image);
    let backup = exe.with_file_name("daedalus-ui.previous");
    fs::copy(backup, &exe).unwrap();
    assert_eq!(fs::read(&exe).unwrap(), b"old client");
}
