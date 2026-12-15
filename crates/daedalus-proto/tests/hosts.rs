use daedalus_proto::hosts::{HostBook, HostEdit};
use std::fs;

fn add(name: &str, endpoint: &str, token: Option<&str>) -> HostEdit {
    HostEdit::Add {
        name: name.into(),
        endpoint: endpoint.into(),
        token_env: token.map(String::from),
    }
}

#[test]
fn rejects_ambiguous_or_credential_bearing_entries_without_changing_disk() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("dev.profile.toml");
    let path = profile.with_extension("hosts.json");
    HostBook::edit(
        &profile,
        add("Lab", "ssh://dev", Some("DAEDALUS_HOST_TOKEN_DEV")),
    )
    .unwrap();
    let saved = fs::read(&path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    for edit in [
        add("lab", "ssh://other", None),
        add("other", "ssh://DEV?tcp=127.0.0.1:7777", None),
        add("Local", "ssh://other", None),
        add("other", "tcp://127.0.0.1:7777", None),
        add("other", "ssh://user:secret@remote", None),
        add("other", "ssh://remote?token=secret", None),
        add("other", "ssh://remote?tcp=host&token=secret:23", None),
        add(
            "other",
            "ssh://remote",
            Some("DAEDALUS_HOST_TOKEN_A=secret"),
        ),
        add("other", "ssh://remote", Some("DAEDALUS_AUTH_TOKEN")),
        add("other", "ssh://remote", Some("DAEDALUS_HOST_TOKEN_")),
    ] {
        assert!(
            !HostBook::edit(&profile, edit)
                .unwrap_err()
                .contains("secret")
        );
        assert_eq!(fs::read(&path).unwrap(), saved);
    }
    fs::write(&path, r#"{"token":"secret"}"#).unwrap();
    assert!(!HostBook::load(&profile).unwrap_err().contains("secret"));
    assert!(HostBook::edit(&profile, add("other", "ssh://remote", None)).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), r#"{"token":"secret"}"#);
}

#[test]
fn imports_only_literal_host_aliases_once_without_enabling_connections() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("config.toml");
    let path = dir.path().join("config");
    fs::write(
        &path,
        "
        Host one TWO *.org !ignored a? foo,bar -oBad $HOME # comment
          HostName ignored
          ProxyCommand echo ignored
        Include ignored
        Match host ignored
        host=two
        HOST = build-3.example.org
        Host *
        Host \"not an alias\"
        Host not#literal
    ",
    )
    .unwrap();
    let edit = HostEdit::Import { path };
    let book = HostBook::edit(&profile, edit.clone()).unwrap();
    assert_eq!(
        book.hosts
            .iter()
            .map(|h| h.name.as_str())
            .collect::<Vec<_>>(),
        ["one", "TWO", "build-3.example.org"]
    );
    assert!(
        book.hosts
            .iter()
            .all(|h| !h.enabled && h.token_env.is_none())
    );
    let id = book.hosts[0].id;
    HostBook::edit(
        &profile,
        HostEdit::Rename {
            id,
            name: "Renamed".into(),
        },
    )
    .unwrap();
    let book = HostBook::edit(&profile, edit).unwrap();
    assert_eq!(book.hosts.len(), 3);
    assert_eq!(book.hosts[0].id, id);
    assert_eq!(book.hosts[0].name, "Renamed");
}

#[test]
fn concurrent_edits_merge_and_stale_ids_cannot_target_replacements() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("config.toml");
    std::thread::scope(|scope| {
        for i in 0..8 {
            let profile = &profile;
            scope.spawn(move || {
                HostBook::edit(
                    profile,
                    add(&format!("box{i}"), &format!("ssh://box{i}"), None),
                )
                .unwrap()
            });
        }
    });
    let book = HostBook::load(&profile).unwrap();
    assert_eq!(book.hosts.len(), 8);
    let first = &book.hosts[0];
    let id = first.id;
    HostBook::edit(&profile, HostEdit::Remove { id }).unwrap();
    HostBook::edit(&profile, add(&first.name, &first.endpoint, None)).unwrap();
    assert!(HostBook::edit(&profile, HostEdit::Remove { id }).is_err());
    assert_eq!(HostBook::load(&profile).unwrap().hosts.len(), 8);
}
