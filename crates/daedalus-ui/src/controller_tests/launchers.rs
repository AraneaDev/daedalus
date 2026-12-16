use super::*;
use daedalus_proto::hosts::{HostBook, HostEdit, SavedLauncher};
use uuid::Uuid;

fn submit(app: &mut DaedalusApp, query: &str) {
    app.state.set_palette_query(query.into());
    app.confirm_machine(0);
}

fn confirm_last(app: &mut DaedalusApp) {
    app.confirm_machine(app.state.palette_len() - 1);
}

#[test]
fn saved_transport_argv_picker_previews_cancels_and_requires_explicit_connection() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let profile = w.root.path().join("config.toml");
    let input = serde_json::json!({"name":"Lab","argv":["wsl","--distribution", "Linux Box", "界".repeat(300)]}).to_string();
    let spec = SavedLauncher::parse(&input).unwrap();
    app.open_machines();
    submit(app, "add custom launcher");
    submit(app, &input);
    let picker = app.state.action_palette.machine_picker.as_ref().unwrap();
    let details = picker.choices[1..picker.choices.len() - 1]
        .iter()
        .map(|action| action.label())
        .collect::<String>();
    assert!(details.ends_with(&spec.preview()));
    app.confirm_machine(0);
    assert!(HostBook::load(&profile).unwrap().launchers.is_empty());
    submit(app, "add custom launcher");
    submit(app, &input);
    confirm_last(app);
    let saved = HostBook::load(&profile).unwrap().launchers.remove(0);
    assert_eq!(saved.argv, spec.argv);
    assert_eq!(app.machine_rows().len(), 1);
    app.choose_machine(saved.id, None, None, None);
    assert!(app.machine_rows()[0].active);
    app.open_machines();
    submit(app, "review and connect");
    app.confirm_machine(0);
    assert_eq!(app.machine_rows().len(), 1);
    submit(app, "review and connect");
    confirm_last(app);
    assert!(
        app.machine_rows()
            .iter()
            .any(|r| r.active && r.id == saved.id)
    );
    app.close_machine(saved.id, app.machines.generation)
        .unwrap();
    assert_eq!(app.machine_rows().len(), 1);
    app.open_machines();
    submit(app, "edit launcher");
    submit(app, r#"{"name":"Fly","argv":["fly","ssh","console"]}"#);
    confirm_last(app);
    let edited = HostBook::load(&profile).unwrap().launchers.remove(0);
    assert_eq!(edited.id, saved.id);
    assert_eq!(edited.name, "Fly");
    assert!(app.connect_launcher(&saved).is_err());
    assert_eq!(app.machine_rows().len(), 1);
    submit(app, "remove launcher");
    confirm_last(app);
    assert!(HostBook::load(&profile).unwrap().launchers.is_empty());
}

#[test]
fn saved_transport_argv_external_edits_revoke_active_and_parked_approvals() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let mut spec = SavedLauncher::parse(r#"{"name":"Box","argv":["wsl"]}"#).unwrap();
    app.edit_machine(HostEdit::SaveLauncher(spec.clone()))
        .unwrap();
    assert!(
        app.machines
            .add_temporary(r#"{"name":"BOX","argv":["fly"]}"#)
            .is_err()
    );
    for parked in [true, false] {
        app.connect_launcher(&spec).unwrap();
        if parked {
            app.choose_machine(Uuid::nil(), None, None, None);
        }
        let stale = spec.clone();
        spec.argv.push("changed".to_owned());
        HostBook::edit(
            &app.machines.profile,
            HostEdit::ReplaceLauncher(spec.clone()),
        )
        .unwrap();
        assert!(app.reload_machines());
        assert!(app.connect_launcher(&stale).is_err());
        assert_eq!(app.machine_rows().len(), 1);
        assert!(app.machine_rows()[0].active);
    }
}
