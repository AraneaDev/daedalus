use super::*;
use daedalus_ui::plugins::{Grant, PluginError, PluginKey};

const JSON: &str = include_str!("../../../../examples/plugins/counter.json");
const WAT: &str = include_str!("../../../../examples/plugins/counter.wat");

fn load(app: &mut DaedalusApp, json: &str, wat: &str) -> PluginKey {
    app.plugins
        .host
        .load(json.as_bytes(), &wat::parse_str(wat).unwrap())
        .unwrap()
}

fn select(app: &mut DaedalusApp, index: usize) {
    app.state.action_palette.selected_index = index;
    app.handle_ui_action(UiAction::ActionPaletteConfirm);
}

fn open(app: &mut DaedalusApp, index: usize) {
    app.handle_ui_action(UiAction::ToggleCommandPalette);
    app.handle_ui_action(UiAction::CommandPaletteSetQuery("local plugins".into()));
    select(app, 0);
    select(app, index);
}

#[test]
fn plugins_revoke_queued_action() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let first = load(app, JSON, WAT);
    let second = load(app, &JSON.replace("counter", "other"), WAT);
    open(app, 1);
    for row in 0..3 {
        select(app, row);
    }
    app.plugins.host.invoke(&first, 0).unwrap();
    let stale = app.plugins.host.status(&first).unwrap().generation;
    app.plugins.host.dispatch(&first, stale).unwrap();
    select(app, 1);
    assert_eq!(
        app.plugins.host.dispatch(&first, stale),
        Err(PluginError::Denied)
    );
    let status = app.plugins.host.status(&first).unwrap();
    assert!(!status.granted(Grant::Shortcut));
    assert!(!status.registered(Grant::Action));
    assert_eq!(status.value, 0);
    select(app, 0);
    app.poll_plugins();
    assert!(app.state.plugin_panels.is_empty());
    assert!(app.plugins.host.status(&second).is_some());
    assert!(w.idle());
}

#[test]
fn plugins_replacement_needs_new_consent() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let ws = workspace("Plugin and widgets");
    let mut previous = daedalus_ui::workspace_widgets::WorkspaceWidgets::default();
    previous.runner.label = Some("Original".into());
    app.state.workspace_widgets.insert(ws.id, previous);
    app.state.set_workspaces(vec![ws]);
    let widgets = app.state.workspace_widgets.clone();
    let first = load(app, &JSON.replace("Ctrl+Alt+I", "Ctrl+K"), WAT);
    open(app, 1);
    select(app, 1);
    select(app, 2);
    assert!(
        !app.plugins
            .host
            .status(&first)
            .unwrap()
            .granted(Grant::Shortcut)
    );
    let replacement = load(
        app,
        &JSON.replace("Ctrl+Alt+I", "Ctrl+K"),
        &WAT.replace("i32.const 1", "i32.const 2"),
    );
    assert_ne!(first, replacement);
    select(app, 0);
    let status = app.plugins.host.status(&replacement).unwrap();
    for grant in [Grant::Panel, Grant::Action, Grant::Shortcut] {
        assert!(!status.granted(grant));
    }
    assert_eq!(widgets, app.state.workspace_widgets);
}

fn settle(app: &mut DaedalusApp) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.plugins.host.has_pending() {
        assert!(Instant::now() < deadline);
        app.poll_plugins();
        std::thread::yield_now();
    }
}

#[test]
fn plugins_counter_action_keyboard_conflict_and_disable() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let first = load(app, JSON, WAT);
    let second = load(app, &JSON.replace("counter", "other"), WAT);
    open(app, 1);
    select(app, 2);
    assert!(
        !app.plugins
            .host
            .status(&first)
            .unwrap()
            .granted(Grant::Shortcut)
    );
    for row in 0..3 {
        select(app, row);
    }
    settle(app);
    assert_eq!(app.state.plugin_panels, ["0 · Teller · counter"]);
    select(app, 3);
    settle(app);
    assert_eq!(app.state.plugin_panels, ["1 · Teller · counter"]);
    app.modifiers = ModifiersState::CONTROL | ModifiersState::ALT;
    let key = Key::Character("i".into());
    app.key_pressed(winit::keyboard::KeyCode::KeyI.into(), &key, None, false);
    settle(app);
    assert_eq!(app.state.plugin_panels, ["2 · Teller · counter"]);
    app.modifiers = ModifiersState::empty();
    open(app, 2);
    select(app, 1);
    select(app, 2);
    assert!(
        !app.plugins
            .host
            .status(&second)
            .unwrap()
            .granted(Grant::Shortcut)
    );
    select(app, 5);
    assert!(app.plugins.host.status(&second).is_none());
    open(app, 1);
    select(app, 2);
    settle(app);
    assert!(
        app.plugins
            .host
            .status(&first)
            .unwrap()
            .registered(Grant::Action)
    );
    assert!(
        !app.plugins
            .host
            .status(&first)
            .unwrap()
            .registered(Grant::Shortcut)
    );
    select(app, 5);
    assert!(app.state.plugin_panels.is_empty());
    assert!(w.idle());
}

#[test]
fn plugins_trap_removes_only_its_own_panel() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let first = load(
        app,
        JSON,
        &WAT.replace("(else (global.set", "(else unreachable (global.set"),
    );
    let other = load(app, &JSON.replace("counter", "other"), WAT);
    open(app, 2);
    select(app, 0);
    app.handle_ui_action(UiAction::ActionPaletteCancel);
    open(app, 1);
    select(app, 0);
    select(app, 1);
    settle(app);
    assert_eq!(app.state.plugin_panels.len(), 2);
    select(app, 3);
    settle(app);
    assert_eq!(
        app.plugins.host.status(&first).unwrap().error,
        Some(PluginError::Trap)
    );
    assert!(
        app.plugins
            .host
            .status(&other)
            .unwrap()
            .registered(Grant::Panel)
    );
    assert_eq!(app.state.plugin_panels, ["0 · Teller · other"]);
}

#[test]
fn plugins_disable_wins_over_pending_same_id_install() {
    use daedalus_ui::plugins::Prepared;

    let mut w = Workbench::new();
    let app = &mut w.app;
    let key = load(app, JSON, WAT);
    let tx = app.plugins.start_load();
    open(app, 1);
    select(app, 5);
    assert!(app.plugins.host.status(&key).is_none());
    let changed = wat::parse_str(WAT.replace("i32.const 1", "i32.const 2")).unwrap();
    let result = Prepared::new(JSON.as_bytes(), &changed).unwrap();
    assert!(tx.send(Ok(result)).is_ok());
    app.poll_plugins();
    assert_eq!(app.plugins.host.keys().count(), 0);

    // A fresh user request after Disable may explicitly load the ID again.
    let tx = app.plugins.start_load();
    let result = Prepared::new(JSON.as_bytes(), &changed).unwrap();
    assert!(tx.send(Ok(result)).is_ok());
    app.poll_plugins();
    assert_eq!(app.plugins.host.keys().count(), 1);

    // Removing a different ID cannot discard the files the user selected.
    let tx = app.plugins.start_load();
    open(app, 1);
    select(app, 5);
    let json = JSON.replace("counter", "other");
    let result = Prepared::new(json.as_bytes(), &changed).unwrap();
    assert!(tx.send(Ok(result)).is_ok());
    app.poll_plugins();
    assert_eq!(app.plugins.host.keys().next().unwrap().id, "other");
}

#[test]
fn plugins_long_labels_keep_identity_shortcut_and_value_visible() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let json = JSON.replace("Teller", &"W".repeat(128));
    for suffix in ["A", "B"] {
        let id = format!("{}{suffix}", "W".repeat(63));
        load(app, &json.replace("counter", &id), WAT);
    }
    app.open_plugins();
    let labels = |app: &DaedalusApp| {
        app.state
            .action_palette
            .session_actions
            .as_ref()
            .unwrap()
            .iter()
            .map(|row| row.label())
            .collect::<Vec<_>>()
    };
    let rows = labels(app);
    assert!(rows[1].starts_with("API 1 · "));
    for (width, expected) in [(1440., 560.), (320., 296.)] {
        let layout =
            daedalus_ui::layout::picker::action_palette_choices_layout(width, 900., 1., &app.state);
        assert_eq!(layout.modal.width, expected);
        assert_eq!(layout.modal.x * 2. + expected, width);
    }
    assert_ne!(
        &rows[1][.."API 1 · ".len() + 16],
        &rows[2][.."API 1 · ".len() + 16]
    );
    select(app, 1);
    assert!(labels(app)[2].starts_with("Allow shortcut · Ctrl+Alt+I"));
    select(app, 0);
    settle(app);
    assert!(app.state.plugin_panels[0].starts_with("0 · "));
}
