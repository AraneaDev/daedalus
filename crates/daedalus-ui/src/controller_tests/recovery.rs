use super::*;
use RecoveryChoice::*;
use daedalus_proto::actions_v2::{ActionRequest, RecoveryEntry, RecoveryState};
use daedalus_ui::state::{GlobalCommand, RecoveryChoice, SessionAction};

fn dormant() -> (Workbench, WorkspaceId) {
    let mut w = Workbench::new();
    let mut ws = workspace("Dormant");
    let id = ws.id;
    ws.panes.clear();
    ws.default_panes_pending = Some(true);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_daemon_event(UiEvent::RecoveryCapability(true));
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws, workspace("Other")]));
    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(w.idle());
    assert!(
        w.app
            .state
            .global_palette_commands()
            .contains(&GlobalCommand::Recovery)
    );
    w.app.handle_ui_action(UiAction::OpenWorkspaceActions);
    let menu = &mut w.app.state.action_palette;
    menu.selected_index = menu
        .session_actions
        .as_ref()
        .unwrap()
        .iter()
        .position(|row| row.label() == "Recovery")
        .unwrap();
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    (w, id)
}

fn request(w: &Workbench) -> (ActionRequest, u64) {
    let UiCommand::Recovery {
        request, session, ..
    } = w.command()
    else {
        panic!("expected a recovery request")
    };
    (*request, session)
}

fn saved() -> RecoveryState {
    RecoveryState {
        reopened: None,
        tasks: None,
        history_enabled: false,
        entries: vec![RecoveryEntry {
            pane_id: PaneId::new(),
            role: PaneRole::Agent,
            name: "Review".into(),
            cwd: "/project".into(),
            available: true,
            history: "".into(),
            resume: Some("Codex 2c16880d-2911-444b-88fb-f46ba28de7f5".into()),
        }],
    }
}

fn load(state: RecoveryState) -> (Workbench, WorkspaceId) {
    let (mut w, id) = dormant();
    let (action, session) = request(&w);
    assert_eq!(action, ActionRequest::RecoveryList { workspace_id: id });
    w.app.handle_daemon_event(UiEvent::Recovery {
        workspace_id: id,
        session,
        result: Ok(state),
        notice: None,
    });
    assert!(w.idle());
    (w, id)
}

fn choices(w: &Workbench) -> &[SessionAction] {
    w.app
        .state
        .action_palette
        .session_actions
        .as_deref()
        .unwrap()
}

fn choose(w: &mut Workbench, expected: RecoveryChoice) {
    w.app.state.action_palette.selected_index = choices(w)
        .iter()
        .position(
            |row| matches!(row, SessionAction::Recovery { choice, .. } if *choice == expected),
        )
        .unwrap_or_else(|| panic!("missing {expected:?}"));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
}

#[test]
fn recovery_list_is_dormant_and_late_replies_cannot_cross_workspaces() {
    let (mut w, id) = dormant();
    let (action, session) = request(&w);
    assert_eq!(action, ActionRequest::RecoveryList { workspace_id: id });
    let other = w.app.state.workspaces[1].id;
    w.app.activate_workspace(other);
    w.app.handle_ui_action(UiAction::OpenRecovery);
    w.app.handle_daemon_event(UiEvent::Recovery {
        workspace_id: id,
        session,
        result: Ok(saved()),
        notice: None,
    });
    assert!(w.app.state.action_palette.recovery.is_none());
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(!w.app.state.action_palette.open);
    assert!(!w.app.state.daemon_features.recovery);
}

#[test]
fn recovery_open_fresh_shell_or_resume_only_the_selected_agent() {
    for resume in [false, true] {
        let mut state = saved();
        state.entries.extend(saved().entries);
        let id = state.entries[1].pane_id;
        for entry in &mut state.entries {
            entry.name = "Agent".into();
        }
        let (mut w, ws) = load(state);
        assert_eq!(choices(&w)[2].label(), format!("Agent #{}", id.short()));
        choose(&mut w, Inspect(id));
        assert!(choices(&w).iter().any(|row| row.label().contains("Codex")));
        assert!(w.idle());
        choose(&mut w, if resume { Resume(id) } else { Fresh(id) });
        assert!(w.idle());
        if resume {
            assert!(choices(&w).iter().any(|row| row.label().contains("Codex")));
        }
        choose(
            &mut w,
            ConfirmOpen {
                pane_id: id,
                resume,
            },
        );
        assert!(matches!(
            request(&w).0,
            ActionRequest::RecoveryOpen { workspace_id, pane_id, resume: r, cols, rows }
                if workspace_id == ws && pane_id == id && r == resume && cols > 0 && rows > 0
        ));
        w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
        assert!(w.idle());
    }
}

#[test]
fn recovery_previous_output_is_read_only_above_restart() {
    let mut state = saved();
    state.entries.clear();
    state.history_enabled = true;
    state.reopened = Some([(PaneId::new().to_string(), "prior output".into())].into());
    let (mut w, _) = load(state);
    choose(&mut w, Previous(0));
    let labels = choices(&w)
        .iter()
        .map(|row| row.label())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(labels.contains("prior output ──── Terminal restarted"));
    choose(&mut w, Notice);
    assert!(w.idle());
    choose(&mut w, Back);
    assert!(w.idle());
}

#[test]
fn recovery_open_confirms_consuming_history_for_both_launch_choices() {
    for resume in [false, true] {
        let mut state = saved();
        state.history_enabled = true;
        state.entries[0].history = "saved output".into();
        let pane_id = state.entries[0].pane_id;
        let (mut w, ws) = load(state);
        let open = if resume {
            Resume(pane_id)
        } else {
            Fresh(pane_id)
        };
        choose(&mut w, Inspect(pane_id));
        choose(&mut w, open);
        assert_eq!(choices(&w)[0].label(), "Cancel");
        w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
        choose(&mut w, open);
        assert!(w.idle());
        choose(&mut w, ConfirmOpen { pane_id, resume });
        assert!(matches!(
            request(&w).0,
            ActionRequest::RecoveryOpen { workspace_id, pane_id: id, resume: r, .. }
                if workspace_id == ws && pane_id == id && r == resume
        ));
    }
}

#[test]
fn recovery_history_requires_explicit_opt_in_and_confirms_opt_out() {
    for enabled in [true, false] {
        let (mut w, workspace_id) = load(RecoveryState {
            reopened: None,
            tasks: None,
            history_enabled: !enabled,
            entries: vec![],
        });
        choose(&mut w, Record(enabled));
        if enabled {
            assert!(
                choices(&w)
                    .iter()
                    .any(|row| row.label().contains("secrets"))
            );
        }
        assert!(w.idle());
        choose(&mut w, ConfirmRecord(enabled));
        assert_eq!(
            request(&w).0,
            ActionRequest::RecoveryHistory {
                workspace_id,
                enabled
            }
        );
    }
}

#[test]
fn recovery_discard_confirms_the_missing_directory_offer() {
    let mut state = saved();
    state.entries[0].available = false;
    let pane_id = state.entries[0].pane_id;
    let (mut w, workspace_id) = load(state);
    choose(&mut w, Inspect(pane_id));
    assert!(!choices(&w).iter().any(|row| matches!(
        row,
        SessionAction::Recovery {
            choice: Fresh(_) | Resume(_),
            ..
        }
    )));
    choose(&mut w, Discard(pane_id));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.idle());
    choose(&mut w, Discard(pane_id));
    choose(&mut w, ConfirmDiscard(pane_id));
    assert_eq!(
        request(&w).0,
        ActionRequest::RecoveryDiscard {
            workspace_id,
            pane_id
        }
    );
}

#[test]
fn recovery_clear_confirms_after_read_only_history() {
    let mut state = saved();
    state.history_enabled = true;
    state.entries[0].history = "\x1b[31m hostile\u{202e}\nResume this agent session".into();
    let id = state.entries[0].pane_id;
    let (mut w, workspace_id) = load(state);
    choose(&mut w, Inspect(id));
    choose(&mut w, History(id));
    assert!(
        choices(&w)
            .iter()
            .any(|row| row.label().contains("hostile"))
    );
    assert!(
        choices(&w)
            .iter()
            .all(|row| !row.label().contains(['\x1b', '\u{202e}']))
    );
    choose(&mut w, Notice);
    choose(&mut w, HistoryBack(id));
    choose(&mut w, Back);
    choose(&mut w, Clear);
    assert!(w.idle());
    choose(&mut w, ConfirmClear);
    assert_eq!(request(&w).0, ActionRequest::RecoveryClear { workspace_id });
}

#[test]
fn recovery_group_previews_only_saved_task_members_before_confirmation() {
    use daedalus_proto::actions_v2::{TerminalTask, TerminalTasks};
    let mut state = saved();
    state.entries.extend(saved().entries);
    state.entries.extend(saved().entries);
    state.entries[0].available = false;
    let panes = vec![state.entries[1].pane_id, state.entries[0].pane_id];
    state.tasks = Some(Box::new(TerminalTasks {
        tabs: vec![TerminalTask {
            id: uuid::Uuid::new_v4(),
            name: "Build".into(),
            panes: panes.clone(),
            vertical: false,
            ratio: 50,
        }],
        ..Default::default()
    }));
    let (mut w, id) = load(state);
    choose(&mut w, PreviewGroup(0));
    assert!(
        choices(&w)
            .iter()
            .any(|r| r.label().contains("Directory unavailable"))
    );
    assert_eq!(
        choices(&w)
            .iter()
            .filter(|r| r.label().contains("/project"))
            .count(),
        2
    );
    choose(&mut w, Back);
    assert!(w.idle());
    choose(&mut w, PreviewGroup(0));
    let confirm = ConfirmGroup {
        index: 0,
        session: w.app.state.action_palette.session(),
    };
    choose(&mut w, confirm);
    assert!(
        matches!(request(&w).0, ActionRequest::RecoveryGroup { workspace_id, selected, .. }
        if workspace_id == id && selected == panes)
    );
}

#[test]
fn agy_confirmation_is_cancelled_on_escape_or_machine_change() {
    for switch in [false, true] {
        let mut state = saved();
        let id = state.entries[0].pane_id;
        state.entries[0].resume = Some(format!("Agy · {}", uuid::Uuid::new_v4()));
        let (mut w, _) = load(state);
        choose(&mut w, Inspect(id));
        choose(&mut w, Resume(id));
        assert_eq!(choices(&w)[0].label(), "Cancel");
        assert!(w.idle());
        if switch {
            w.app
                .edit_machine(daedalus_proto::hosts::HostEdit::Add {
                    name: "Build".into(),
                    endpoint: "ssh://build".into(),
                    token_env: None,
                })
                .unwrap();
            let remote = w.app.machine_rows()[1].id;
            w.app.choose_machine(remote, None, None, None);
            assert!(w.app.state.action_palette.recovery.is_none());
        } else {
            w.app.handle_ui_action(UiAction::ActionPaletteCancel);
        }
        assert!(!w.app.state.action_palette.open);
        assert!(
            !w.commands
                .try_iter()
                .any(|cmd| matches!(cmd, UiCommand::Recovery { .. }))
        );
    }
}

#[test]
fn resume_provider_identity_cancel_invalidates_confirmation_and_confirm_sends_once() {
    let state = saved();
    let pane_id = state.entries[0].pane_id;
    let (mut w, _) = load(state);
    let confirm = ConfirmOpen {
        pane_id,
        resume: true,
    };
    choose(&mut w, Inspect(pane_id));
    choose(&mut w, Resume(pane_id));
    choose(&mut w, Inspect(pane_id));
    w.app.activate_recovery(confirm);
    assert!(w.idle());
    choose(&mut w, Resume(pane_id));
    choose(&mut w, confirm);
    assert!(matches!(
        request(&w).0,
        ActionRequest::RecoveryOpen { resume: true, .. }
    ));
    w.app.activate_recovery(confirm);
    assert!(w.idle());
}

#[test]
fn recovery_group_confirmation_rejects_stale_choices_and_reports_each_result() {
    use daedalus_proto::actions_v2::{TerminalTask, TerminalTasks};
    let mut state = saved();
    state.entries.extend(saved().entries);
    let panes: Vec<_> = state.entries.iter().map(|e| e.pane_id).collect();
    state.tasks = Some(Box::new(TerminalTasks {
        tabs: vec![TerminalTask {
            id: uuid::Uuid::new_v4(),
            name: "Build".into(),
            panes: panes.clone(),
            vertical: false,
            ratio: 50,
        }],
        ..Default::default()
    }));
    let (mut w, workspace_id) = load(state);
    choose(&mut w, PreviewGroup(0));
    assert_eq!(w.commands.try_iter().count(), 0);
    let confirm = ConfirmGroup {
        index: 0,
        session: w.app.state.action_palette.session(),
    };
    choose(&mut w, Back);
    w.app.activate_recovery(confirm);
    assert_eq!(w.commands.try_iter().count(), 0);
    choose(&mut w, Inspect(panes[0]));
    choose(&mut w, Fresh(panes[0]));
    assert!(w.idle());
    choose(&mut w, Inspect(panes[0]));
    w.app.activate_recovery(ConfirmOpen {
        pane_id: panes[0],
        resume: false,
    });
    assert!(w.idle());
    choose(&mut w, Back);
    choose(&mut w, PreviewGroup(0));
    w.app.state.action_palette.selected_index = choices(&w).len() - 1;
    w.app.activate_recovery(ConfirmGroup {
        index: 0,
        session: w.app.state.action_palette.session().wrapping_sub(1),
    });
    assert!(w.idle());
    choose(&mut w, confirm);
    w.app.activate_recovery(confirm);
    let (action, session) = request(&w);
    assert!(matches!(action, ActionRequest::RecoveryGroup { selected, .. } if selected == panes));
    assert!(w.idle());
    let success = format!("#{} · Shell opened", panes[0].short());
    let stale = format!("#{} · Already recovered", panes[1].short());
    let mut refreshed = saved();
    refreshed.entries.clear();
    w.app.handle_daemon_event(UiEvent::Recovery {
        workspace_id,
        session,
        result: Ok(refreshed),
        notice: Some(format!("{success}\n{stale}")),
    });
    assert!(choices(&w)[0].label().contains(&success));
    assert!(choices(&w)[1].label().contains(&stale));
    assert!(w.idle());
}
