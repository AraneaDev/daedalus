use super::*;
use std::fs;

const RELEASE: &[u8] = br#"{"tag_name":"v99.10.0","draft":false,"prerelease":false}"#;

#[test]
fn only_newer_stable_tags_are_offered() {
    assert_eq!(
        newer(RELEASE, "99.9.9").unwrap(),
        Some(Version::new(99, 10, 0))
    );
    for version in ["99.10.0", "100.0.0"] {
        assert_eq!(newer(RELEASE, version).unwrap(), None);
    }
    for tag in [
        "v99.10.0-rc.1",
        "99.10.0",
        "v99.10.0/other",
        "v99.10.0+build",
    ] {
        let json = serde_json::json!({"tag_name": tag, "draft": false, "prerelease": false});
        assert!(newer(json.to_string().as_bytes(), "1.0.0").is_err());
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
        let result = check_release(dir, dir, mode, manual, |_| -> io::Result<&[u8]> {
            panic!("unexpected network request")
        });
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
            mode,
            mode == Mode::Manual,
            |url| {
                assert_eq!(url, LATEST);
                Ok(RELEASE)
            },
        )
        .unwrap()
        .unwrap();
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
    let payload = b"new client";
    let digest = "9dd5705a50137d908b547dbb9429c7ff4e3913fa2a899104f5816967bff5b7d7";
    let result = check_release(dir, &exe, Mode::Automatic, false, |request| {
        if request == LATEST {
            return Ok(io::Cursor::new(RELEASE.to_vec()));
        }
        if request == url {
            return Ok(io::Cursor::new(payload.to_vec()));
        }
        assert_eq!(request, format!("{url}.sha256"));
        Ok(io::Cursor::new(format!("{digest}  {name}\n").into_bytes()))
    })
    .unwrap()
    .unwrap();
    assert!(result.contains("next launch"));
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
    let digest = "9dd5705a50137d908b547dbb9429c7ff4e3913fa2a899104f5816967bff5b7d7";
    let original = portable::installed_hash(&exe).unwrap();
    let checksum = format!("{digest}  client\n");
    for (name, body) in [
        ("client", "new"),
        ("client", "corruption"),
        ("other", "new client"),
    ] {
        assert!(portable::install(dir, &exe, name, &checksum, original, body.as_bytes()).is_err());
    }
    Mode::PackageManager.save(dir).unwrap();
    assert!(
        portable::install(dir, &exe, "client", &checksum, original, &b"new client"[..]).is_err()
    );
    Mode::Automatic.save(dir).unwrap();
    fs::create_dir(dir.join("portable/daedalus-ui.previous")).unwrap();
    assert!(
        portable::install(dir, &exe, "client", &checksum, original, &b"new client"[..]).is_err()
    );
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
    let commands = state.global_palette_commands();
    for command in [
        UpdateCommand::Manual,
        UpdateCommand::Notify,
        UpdateCommand::Automatic,
        UpdateCommand::PackageManager,
        UpdateCommand::Notes,
        UpdateCommand::Check,
        UpdateCommand::Status,
    ] {
        assert!(
            commands
                .iter()
                .any(|entry| entry.ui_action() == UiAction::ClientUpdate(command))
        );
    }
}

#[test]
fn delayed_check_preserves_the_first_upgrade_and_rollback_copy() {
    for installed in ["new client", "different upgrade"] {
        let Some((dir, exe)) = fixture() else { return };
        let dir = dir.path();
        let backup = dir.join("portable/daedalus-ui.previous");
        let name = portable::asset(&Version::new(99, 10, 0)).unwrap();
        let checksum =
            format!("9dd5705a50137d908b547dbb9429c7ff4e3913fa2a899104f5816967bff5b7d7  {name}\n");
        let result = check_release(dir, &exe, Mode::Automatic, false, |request| {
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
            Ok(&b"new client"[..])
        });
        assert_eq!(result.is_ok(), installed == "new client");
        assert_eq!(fs::read_to_string(&exe).unwrap(), installed);
        assert_eq!(fs::read(&backup).unwrap(), b"old client");
    }
}
