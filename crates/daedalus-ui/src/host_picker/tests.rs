use super::*;
use crate::{AgentPreset, BridgeConfig, UiConfig};

pub(crate) fn fixture() -> (tempfile::TempDir, DaedalusApp, SavedHost) {
    let root = tempfile::tempdir().unwrap();
    let config = BridgeConfig {
        bootstrap_explicit_dir: false,
        socket_path: root.path().join("socket"),
        auth_token: None,
        initial_dir: root.path().into(),
        default_agent: AgentPreset::Codex,
        auto_spawn_daemon: false,
    };
    let mut app = DaedalusApp::new(
        config,
        UiConfig::default(),
        None,
        &root.path().join("config.toml"),
        None,
    );
    app.edit_machine(HostEdit::Add {
        name: "Builder".into(),
        endpoint: "ssh://dev@build:2222".into(),
        token_env: None,
    })
    .unwrap();
    let host = app.machines.package_host(app.machine_rows()[1].id).unwrap();
    (root, app, host)
}

pub(crate) fn toast(app: &DaedalusApp, error: bool, expected: &str) {
    let (text, failed, _) = app.state.toast.current.as_ref().unwrap();
    assert_eq!(*failed, error, "{text}");
    assert!(text.contains(expected), "{text}");
}

pub(super) fn picker(app: &DaedalusApp) -> &MachinePicker {
    app.state.action_palette.machine_picker.as_ref().unwrap()
}

#[test]
fn setup_rejects_bad_fields_and_reconnects_with_the_saved_token_variable() {
    let (_root, mut app, host) = fixture();
    for (choice, value, error) in [
        (Choice::Name, "", "machine name"),
        (
            Choice::Endpoint("Other".into()),
            "ssh://user:pw@host",
            "without a password",
        ),
        (
            Choice::Review {
                id: Uuid::new_v4(),
                enabled: true,
            },
            "",
            "unavailable",
        ),
    ] {
        assert!(
            app.run_machine_choice(choice, value.into())
                .unwrap_err()
                .contains(error)
        );
    }
    let id = host.id;
    let key = "DAEDALUS_HOST_TOKEN_BUILD";
    app.run_machine_choice(Choice::TokenVariable(id), String::new())
        .unwrap();
    app.state.action_palette.query = format!("  {key} ");
    app.confirm_machine(0);
    assert!(app.machines.package_host(id).unwrap_err().contains(key));
    app.machines.tokens.insert(key.into(), "fixture".into());
    assert_eq!(
        app.machines.package_host(id).unwrap().token_env.as_deref(),
        Some(key)
    );
    app.run_machine_choice(Choice::TokenVariable(id), String::new())
        .unwrap();
    app.confirm_machine(0);
    assert_eq!(app.machines.package_host(id).unwrap(), host);
    app.run_machine_choice(Choice::Review { id, enabled: false }, String::new())
        .unwrap();
    assert!(
        picker(&app).choices[1]
            .label()
            .contains("Disable monitoring")
    );
    app.confirm_machine(1);
    assert!(app.test_machine(id).unwrap_err().contains("enable"));
    assert!(app.machines.package_host(id).is_err());
}

#[test]
fn sign_in_and_install_require_current_host_and_an_idle_worker() {
    let (_root, mut app, mut host) = fixture();
    let id = host.id;
    app.run_machine_choice(Choice::Login(id), String::new())
        .unwrap();
    assert!(picker(&app).choices[1].label().contains(&host.endpoint));
    app.confirm_machine(1);
    toast(&app, true, "event loop unavailable");
    assert!(!app.machines.package_busy);
    app.machines.package_busy = true;
    assert!(
        app.run_machine_choice(Choice::Maintenance(id), String::new())
            .unwrap_err()
            .contains("in progress")
    );
    app.machines.package_busy = false;
    host.endpoint = "ssh://replaced".into();
    for choice in [
        Choice::ConfirmLogin(host.clone()),
        Choice::ApplyPackage(host, "proposal".into()),
    ] {
        assert!(
            app.run_machine_choice(choice, String::new())
                .unwrap_err()
                .contains("Machine changed")
        );
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn login_lifetime_follows_probe_and_review_even_when_the_palette_is_dismissed() {
    let (_root, mut app, host) = fixture();
    let ticket = Uuid::new_v4();
    app.machines.login = Some(login::Session::new(&host).unwrap());
    app.machine_field("Checking", "", Choice::CancelProbe(ticket), "Cancel");
    app.cancel_closed_login();
    assert!(app.machines.login.is_some());
    let package = format!("0.0.1 arm64 {} {} batch", "a".repeat(64), "b".repeat(64));
    app.package_finished(
        ticket,
        host.clone(),
        false,
        Ok(package),
        Some(Ok("1".into())),
        |_, _| panic!(),
    );
    let choices = &picker(&app).choices;
    assert!(choices[3].label().contains("Connected · daemon 1"));
    assert!(choices.last().unwrap().label().contains("Upgrade 0.0.1"));
    app.cancel_closed_login();
    assert!(app.machines.login.is_some());
    app.state.action_palette.close();
    app.cancel_closed_login();
    assert!(app.machines.login.is_none());

    app.machines.login = Some(login::Session::new(&host).unwrap());
    app.machine_field("Checking", "", Choice::CancelProbe(ticket), "Cancel");
    app.confirm_machine(0);
    assert!(app.machines.login.is_none());
    app.package_finished(
        ticket,
        host,
        false,
        Err("late".into()),
        None,
        |_, _| panic!(),
    );
    assert_eq!(picker(&app).title, "Machines");
}

#[test]
fn package_results_include_daemon_status_without_a_second_probe() {
    let (_root, mut app, host) = fixture();
    let ticket = Uuid::new_v4();
    app.machine_field("Checking", "", Choice::CancelProbe(ticket), "Cancel");
    app.package_finished(
        ticket,
        host.clone(),
        false,
        Err("checksum".into()),
        Some(Err("offline".into())),
        |_, _| panic!(),
    );
    toast(
        &app,
        true,
        "Builder · Daemon check failed · offline · checksum",
    );
    app.package_finished(
        ticket,
        host,
        true,
        Ok("installed".into()),
        Some(Ok("2".into())),
        |_, _| panic!(),
    );
    toast(&app, false, "installed · Connected · daemon 2");
}

#[test]
fn machine_setup_keeps_a_long_endpoint_and_rejects_overflow_before_save() {
    let (_root, mut app, _) = fixture();
    app.run_machine_choice(Choice::Add, String::new()).unwrap();
    let oversized = "x".repeat(4097);
    app.state.set_palette_query("Other".into());
    app.state.edit_palette_query(Some(&oversized));
    app.confirm_machine(0);
    toast(&app, true, "Edit rejected");
    assert_eq!(app.state.action_palette.query, "Other");
    app.state.edit_palette_query(Some(" host"));
    app.confirm_machine(0);

    let endpoint = format!("ssh://{}{}:2222", "a".repeat(58), ".example".repeat(22));
    assert_eq!(endpoint.len(), 245);
    app.state.set_palette_query(endpoint.clone());
    app.state.set_palette_query(oversized.clone());
    app.confirm_machine(0);
    assert_eq!(app.state.action_palette.query, endpoint);
    app.state.set_palette_query(endpoint.clone());
    app.confirm_machine(0);
    assert!(picker(&app).choices[0].label().contains(&endpoint));

    app.state.edit_palette_query(Some(&oversized));
    app.confirm_machine(0);
    assert_eq!(app.machine_rows().len(), 2);
    app.state.set_palette_query(String::new());
    app.confirm_machine(0);
    let id = app
        .machine_rows()
        .into_iter()
        .find(|row| row.name == "Other host")
        .unwrap()
        .id;
    assert_eq!(app.machines.package_host(id).unwrap().endpoint, endpoint);
}

#[test]
fn editing_a_machine_cannot_save_a_prefix_after_an_oversized_paste() {
    let (_root, mut app, host) = fixture();
    for (choice, draft) in [
        (Choice::Rename(host.id), "Renamed"),
        (Choice::TokenVariable(host.id), "DAEDALUS_HOST_TOKEN_NEW"),
    ] {
        app.run_machine_choice(choice, String::new()).unwrap();
        app.state.set_palette_query(draft.into());
        app.state.edit_palette_query(Some(&"x".repeat(4096)));
        app.confirm_machine(0);
        toast(&app, true, "Edit rejected");
        assert_eq!(app.state.action_palette.query, draft);
        assert_eq!(app.machines.package_host(host.id).unwrap(), host);
        app.state.action_palette.close();
    }
}

#[test]
fn ssh_login_reprobe_platform_rejects_gateway_before_opening_a_terminal() {
    let (_, _, mut host) = fixture();
    host.endpoint = "ssh://dev@gateway:2222?tcp=destination:7777".into();
    assert!(matches!(login::Session::new(&host), Err(reason) if reason.contains("destination")));
}
