use daedalus_proto::{
    hosts::{HostBook, HostEdit, SavedLauncher},
    transport::IpcStream,
};
use serde_json::json;
use std::fs;

fn launcher(name: &str, argv: &[&str]) -> SavedLauncher {
    SavedLauncher::parse(
        &json!({
            "name": name, "argv": argv, "token_env": "DAEDALUS_HOST_TOKEN_DEV"
        })
        .to_string(),
    )
    .unwrap()
}

#[test]
fn saved_transport_argv_round_trips_and_edits_without_enabling_connections() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("config.toml");
    let path = profile.with_extension("hosts.json");
    let wsl = launcher(
        "WSL",
        &[
            "C:\\Program Files\\wsl.exe",
            "-d",
            "Linux Box",
            "--exec",
            "socat",
            "-",
            "UNIX-CONNECT:/tmp/dev.sock",
        ],
    );
    let fly = launcher(
        "Fly",
        &[
            "fly",
            "ssh",
            "console",
            "--app",
            "Dev app",
            "-C",
            "socat - UNIX-CONNECT:/tmp/dev.sock",
            "",
        ],
    );
    assert_eq!(
        serde_json::from_str::<Vec<String>>(&fly.preview()).unwrap(),
        fly.argv
    );
    assert!(!path.exists());
    fs::write(&path, r#"{"hosts":[]}"#).unwrap();
    for spec in [&wsl, &fly] {
        HostBook::edit(&profile, HostEdit::SaveLauncher(spec.clone())).unwrap();
    }
    let before = HostBook::load(&profile).unwrap();
    assert!(before.hosts.is_empty());
    assert_eq!(before.launchers, [wsl.clone(), fly.clone()]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    for edit in [
        HostEdit::SaveLauncher(launcher("wsl", &["other"])),
        HostEdit::Add {
            name: "FLY".into(),
            endpoint: "ssh://dev".into(),
            token_env: None,
        },
        HostEdit::Enable {
            id: wsl.id,
            enabled: true,
        },
        HostEdit::Rename {
            id: wsl.id,
            name: "Fly".into(),
        },
        HostEdit::ReplaceLauncher(launcher("New", &["other"])),
    ] {
        assert!(HostBook::edit(&profile, edit).is_err());
        assert_eq!(HostBook::load(&profile).unwrap(), before);
    }
    let mut edited = fly.clone();
    edited.argv[0] = "flyctl".into();
    HostBook::edit_if_current(
        &profile,
        HostEdit::ReplaceLauncher(edited.clone()),
        Some(&before),
    )
    .unwrap();
    let remove = HostEdit::Remove { id: wsl.id };
    assert!(HostBook::edit_if_current(&profile, remove.clone(), Some(&before)).is_err());
    HostBook::edit(&profile, remove).unwrap();
    assert_eq!(HostBook::load(&profile).unwrap().launchers, [edited]);
}

#[test]
fn saved_transport_argv_rejects_credentials_on_input_edit_and_reload() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("config.toml");
    for args in [
        vec![],
        vec!["  "],
        vec!["fly", "--token", "private"],
        vec!["fly", "--access-token=private"],
        vec!["curl", "https://dev:private@host"],
        vec!["curl", "https://private@host"],
        vec!["tool", "--auth=private"],
        vec!["env", "API_KEY=private"],
        vec!["sh", "-c", "AUTH_TOKEN=private exec fly"],
        vec!["tool", "Authorization: Bearer private"],
        vec!["tool", "--password=private"],
        vec!["tool", "--client-secret", "private"],
        vec!["tool", "--credential=private"],
        vec!["tool", "\nprivate"],
    ] {
        let input = json!({"name":"Example", "argv":args});
        assert!(
            !SavedLauncher::parse(&input.to_string())
                .unwrap_err()
                .contains("private")
        );
    }
    let mut invalid = launcher("Lab", &["launcher"]);
    invalid.argv.push("--password=private".to_owned());
    assert!(HostBook::edit(&profile, HostEdit::SaveLauncher(invalid.clone())).is_err());
    let path = profile.with_extension("hosts.json");
    assert!(!path.exists());
    fs::write(path, json!({"hosts":[],"launchers":[invalid]}).to_string()).unwrap();
    assert!(!HostBook::load(&profile).unwrap_err().contains("private"));
}

#[tokio::test]
async fn saved_transport_argv_catalog_ids_never_authorize_execution() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("config.toml");
    let missing = dir.path().join("missing launcher");
    let spec = launcher("Missing", &[missing.to_str().unwrap()]);
    HostBook::edit(&profile, HostEdit::SaveLauncher(spec.clone())).unwrap();
    let loaded = HostBook::load(&profile).unwrap();
    let address = format!("temporary://{}", spec.id);
    let expired = IpcStream::connect(address.as_ref()).await.unwrap_err();
    assert!(expired.to_string().contains("expired"));
    let approved = loaded.launchers[0].register(&profile).unwrap();
    assert_ne!(approved.id(), spec.id);
    assert_eq!(
        IpcStream::connect(&approved.endpoint())
            .await
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
}

#[cfg(unix)]
#[tokio::test]
async fn saved_transport_argv_runs_only_on_explicit_connection() {
    use tokio::io::AsyncReadExt;
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("config.toml");
    let marker = dir.path().join("started launcher");
    let spec = launcher("Test", &["touch", marker.to_str().unwrap()]);
    HostBook::edit(&profile, HostEdit::SaveLauncher(spec)).unwrap();
    let loaded = HostBook::load(&profile).unwrap();
    let cancelled = loaded.launchers[0].register(&profile).unwrap();
    let revoked = cancelled.endpoint();
    drop(cancelled);
    assert!(IpcStream::connect(&revoked).await.is_err());
    let approved = loaded.launchers[0].register(&profile).unwrap();
    assert!(!marker.exists());
    let mut stream = IpcStream::connect(&approved.endpoint()).await.unwrap();
    stream.read_to_end(&mut Vec::new()).await.unwrap();
    assert!(marker.exists());

    let original = loaded.launchers[0].clone();
    let mut changed = original.clone();
    changed.argv.push(marker.to_str().unwrap().to_owned());
    HostBook::edit(&profile, HostEdit::ReplaceLauncher(changed)).unwrap();
    assert_eq!(
        IpcStream::connect(&approved.endpoint())
            .await
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    HostBook::edit(&profile, HostEdit::ReplaceLauncher(original)).unwrap();
    assert!(IpcStream::connect(&approved.endpoint()).await.is_err());
}

#[test]
fn saved_transport_argv_accepts_curl_attached_option_values() {
    for arg in [
        "-ooutput",
        "-sSoOUTPUT",
        "-Acurl",
        "-XPUT",
        "-dvalue",
        "-HUnit: test",
    ] {
        launcher("Lab", &["curl", arg, "https://dev"]);
    }
}

#[test]
fn saved_transport_argv_rejects_program_specific_credential_options() {
    for argv in [
        vec!["sshpass", "-p", "example123", "ssh", "dev"],
        vec!["curl", "-su", "user:example123", "https://dev"],
        vec!["curl", "-sHAuthorization: Basic example", "https://dev"],
        vec!["curl", "-dpassword=example", "https://dev"],
        vec!["curl", "-ooutput", "-sSuuser:example123", "https://dev"],
        vec!["curl", "-sUuser:example123", "https://dev"],
        vec!["/usr/bin/curl", "-u", "user:example123", "https://dev"],
        vec!["curl.exe", "--user=user:example123", "https://dev"],
    ] {
        assert!(SavedLauncher::parse(&json!({"name":"Build","argv":argv}).to_string()).is_err());
    }
    launcher("Lab", &["ssh", "-p", "2222", "dev"]);
}
