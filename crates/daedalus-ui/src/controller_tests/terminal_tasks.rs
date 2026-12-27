use super::*;
use daedalus_proto::actions_v2::{ActionRequest, TerminalTask, TerminalTasks};
use daedalus_ui::state::SessionAction;
use daedalus_ui::state::tasks::{TaskChoice, TaskPrompt};
use uuid::Uuid;

fn fixture() -> (Workbench, WorkspaceInfo, TerminalTasks) {
    let mut w = Workbench::new();
    let mut ws = workspace("Shells");
    for pane in &mut ws.panes {
        pane.role = PaneRole::Agent;
    }
    for _ in 0..2 {
        ws.panes.push(PaneSummary {
            id: PaneId::new(),
            ..ws.panes[0].clone()
        });
    }
    let tasks = TerminalTasks {
        revision: 7,
        tabs: vec![
            TerminalTask {
                id: Uuid::new_v4(),
                name: "Deploy".into(),
                panes: ws.panes[..4].iter().map(|pane| pane.id).collect(),
                vertical: false,
                ratio: 40,
            },
            TerminalTask {
                id: Uuid::new_v4(),
                name: "Check".into(),
                panes: vec![],
                vertical: true,
                ratio: 50,
            },
        ],
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws.clone()]);
    w.app.handle_daemon_event(UiEvent::TasksCapability(true));
    w.app.refresh_tasks();
    let UiCommand::TerminalTasks {
        request,
        navigation,
        select,
    } = w.command()
    else {
        panic!()
    };
    assert_eq!(
        *request,
        ActionRequest::TerminalTasks {
            workspace_id: ws.id
        }
    );
    w.app.handle_daemon_event(UiEvent::TerminalTasks {
        workspace_id: ws.id,
        navigation,
        select,
        result: Ok(tasks.clone()),
    });
    (w, ws, tasks)
}

#[test]
fn pane_view_target_rejects_parked_machine_generation() {
    use daedalus_proto::actions_v2::client_local::{Completion, Failure, Prompt};
    use daedalus_proto::hosts::HostEdit;

    let (mut w, ws, tasks) = fixture();
    let app = &mut w.app;
    let local = app.machines.generation;
    let panes = &tasks.tabs[0].panes;
    app.state.select_session(ws.id, PaneRole::Agent, panes[0]);
    assert!(app.state.task_membership_verified(ws.id));
    assert!(!app.state.zoomed());
    app.edit_machine(HostEdit::Add {
        name: "Build".into(),
        endpoint: "ssh://build".into(),
        token_env: None,
    })
    .unwrap();
    let remote = app.machine_rows()[1].id;
    app.choose_machine(remote, None, None, None);
    assert_ne!(app.machines.generation, local);
    // Give both hosts the same workspace and pane IDs to exercise routing.
    app.state.set_workspaces(vec![ws.clone()]);
    app.state.update_tasks(ws.id, tasks.clone());
    app.state.select_session(ws.id, PaneRole::Agent, panes[1]);
    assert!(!app.state.zoomed());

    let registration = std::sync::Arc::new(());
    let approval_id = Uuid::new_v4();
    app.route_machine_event(
        local,
        UiEvent::ApplyPaneView {
            prompt: Box::new(Prompt {
                approval_id,
                requester: daedalus_proto::actions::ActionOrigin::HumanAuthenticated,
                request: ActionRequest::PaneView {
                    workspace_id: ws.id,
                    pane_id: panes[3],
                    revision: tasks.revision,
                    zoom: Some(true),
                },
                expires_in_ms: 5000,
            }),
            registration: std::sync::Arc::downgrade(&registration),
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
        },
    );
    assert_eq!(app.state.focused_pane_id(), Some(panes[1]));
    assert!(!app.state.zoomed());
    assert!(w.commands.try_iter().any(|command| matches!(command,
        UiCommand::FinishLocalAction {
            approval_id: id,
            outcome: Completion::Failed(Failure::Unavailable),
        } if id == approval_id
    )));
    app.choose_machine(Uuid::nil(), None, None, None);
    assert_eq!(app.machines.generation, local);
    assert_eq!(app.state.focused_pane_id(), Some(panes[0]));
    assert!(!app.state.zoomed());
}

#[test]
fn pane_view_target_native() {
    use daedalus_proto::actions_v2::client_local::{Completion, Output, Prompt};
    let (mut w, ws, tasks) = fixture();
    let mut second = Workbench::new();
    second.app.state.set_workspaces(vec![ws.clone()]);
    second.app.state.update_tasks(ws.id, tasks.clone());
    second.app.state.switch_task(Some(tasks.tabs[0].id));
    let untouched = second.app.state.focused_pane_id();
    let registration = std::sync::Arc::new(());
    let event = |pane_id, revision, zoom| UiEvent::ApplyPaneView {
        prompt: Box::new(Prompt {
            approval_id: Uuid::new_v4(),
            requester: daedalus_proto::actions::ActionOrigin::HumanAuthenticated,
            request: ActionRequest::PaneView {
                workspace_id: ws.id,
                pane_id,
                revision,
                zoom,
            },
            expires_in_ms: 5000,
        }),
        registration: std::sync::Arc::downgrade(&registration),
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
    };
    let pane = tasks.tabs[0].panes[3];
    w.app
        .handle_daemon_event(event(pane, tasks.revision, Some(true)));
    assert!(matches!(
        w.command(),
        UiCommand::FinishLocalAction {
            outcome: Completion::Completed(Output::Done),
            ..
        }
    ));
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
    assert!(w.app.state.zoomed());
    w.app.handle_daemon_event(event(
        tasks.tabs[0].panes[0],
        tasks.revision - 1,
        Some(false),
    ));
    assert!(matches!(
        w.command(),
        UiCommand::FinishLocalAction {
            outcome: Completion::Failed(_),
            ..
        }
    ));
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
    assert!(w.app.state.zoomed());
    for settings in [true, false] {
        w.app.state.settings.open = settings;
        w.app.sync_agent_board_workspace();
        w.app.state.agent_board.visible = Some(!settings);
        assert_eq!(w.app.state.has_input_overlay(), settings);
        assert_eq!(w.app.state.agent_board_visible(), !settings);
        w.app
            .handle_daemon_event(event(tasks.tabs[0].panes[0], tasks.revision, Some(false)));
        assert!(matches!(
            w.command(),
            UiCommand::FinishLocalAction {
                outcome: Completion::Failed(
                    daedalus_proto::actions_v2::client_local::Failure::Unavailable
                ),
                ..
            }
        ));
        assert_eq!(w.app.state.focused_pane_id(), Some(pane));
        assert!(w.app.state.zoomed());
    }
    assert_eq!(w.app.state.tasks(), Some(&tasks));
    assert_eq!(second.app.state.focused_pane_id(), untouched);
    assert!(!second.app.state.zoomed());
}

fn choose(w: &mut Workbench, target: TaskChoice) {
    if !w.app.state.action_palette.open {
        w.app.open_tasks();
    }
    let palette = &mut w.app.state.action_palette;
    palette.selected_index = palette
        .session_actions
        .as_ref()
        .unwrap()
        .iter()
        .position(|row| matches!(row,SessionAction::Task{choice,..} if *choice==target))
        .expect("task action");
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
}

fn submit(w: &mut Workbench, prompt: TaskPrompt, text: &str) {
    choose(w, TaskChoice::Prompt(prompt));
    w.app
        .handle_ui_action(UiAction::CommandPaletteText(text.into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
}

fn saved(w: &mut Workbench) -> TerminalTasks {
    loop {
        let UiCommand::TerminalTasks {
            request,
            navigation,
            select,
        } = w.command()
        else {
            panic!()
        };
        if let ActionRequest::TerminalSaveTasks {
            workspace_id,
            mut tasks,
        } = *request
        {
            assert_eq!(tasks.revision, w.app.state.tasks().unwrap().revision);
            tasks.revision += 1;
            w.app.handle_daemon_event(UiEvent::TerminalTasks {
                workspace_id,
                navigation,
                select,
                result: Ok(tasks.clone()),
            });
            return tasks;
        }
    }
}

#[test]
fn terminal_tasks_search_and_focus_same_role_tabs_per_viewer() {
    let (mut w, ws, tasks) = fixture();
    let mut second = Workbench::new();
    second.app.state.set_workspaces(vec![ws.clone()]);
    second.app.state.update_tasks(ws.id, tasks.clone());
    second.app.state.switch_task(Some(tasks.tabs[0].id));
    w.app.open_tasks();
    w.app
        .handle_ui_action(UiAction::CommandPaletteText("dEpLoY".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert_eq!(w.app.state.task().unwrap().id, tasks.tabs[0].id);
    assert_eq!(w.app.state.task_positions(), tasks.tabs[0].panes[..3]);
    let target = ws.panes[3].id;
    w.app.activate_session(HitTarget::SelectSession(target));
    assert_eq!(w.app.state.focused_role, PaneRole::Runner);
    assert_eq!(w.app.state.focused_process_role(), PaneRole::Agent);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    assert!(w.app.state.zoomed());
    assert!(!second.app.state.zoomed());
    assert_eq!(second.app.state.focused_pane_id(), Some(ws.panes[0].id));
    w.app.handle_ui_action(UiAction::SendBytes(vec![65]));
    assert!(matches!(w.command(), UiCommand::TerminalTasks { .. }));
    assert!(matches!(w.command(),UiCommand::SendInput{pane_id,..} if pane_id==target));
    let mut reordered = tasks.clone();
    reordered.tabs[0].panes.reverse();
    reordered.revision += 1;
    w.app.state.update_tasks(ws.id, reordered);
    assert_eq!(w.app.state.focused_pane_id(), Some(target));
    assert_eq!(w.app.state.focused_role, PaneRole::Agent);
    assert!(w.app.state.zoomed());
    w.app.handle_ui_action(UiAction::ToggleZoom);
    for width in [340, 1240] {
        let layout = w.app.layout_for(ViewportMetrics {
            size: winit::dpi::PhysicalSize::new(width, 700),
            scale_factor: 1.,
            cell: (8., 16.),
        });
        assert_eq!(layout.panes.len(), 3);
        assert!(layout.panes[0].outer.right() <= layout.panes[1].outer.x);
        assert!(
            layout
                .task_tabs
                .iter()
                .any(|tab| tab.selected && tab.label == "Deploy")
        );
        assert!(layout.dividers(1.).is_empty());
    }
    w.app.handle_daemon_event(UiEvent::TasksCapability(false));
    assert!(w.app.state.tasks().is_none());
}

#[test]
fn terminal_save_tasks_moves_swaps_resizes_parks_and_restores_by_id() {
    use TaskChoice::*;
    let (mut w, ws, tasks) = fixture();
    let pane = ws.panes[0].id;
    let other = ws.panes[1].id;
    w.app.state.switch_task(Some(tasks.tabs[0].id));
    choose(&mut w, Swap(pane, other));
    assert_eq!(saved(&mut w).tabs[0].panes[0], other);
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
    choose(&mut w, Split(true));
    assert!(saved(&mut w).tabs[0].vertical);
    submit(&mut w, TaskPrompt::Ratio, "60");
    assert_eq!(saved(&mut w).tabs[0].ratio, 60);
    let layout = w.app.layout_for(ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(900, 700),
        scale_factor: 1.,
        cell: (8., 16.),
    });
    assert!(layout.panes[0].outer.bottom() <= layout.panes[1].outer.y);
    assert!((layout.panes[0].outer.height / layout.panes[1].outer.height - 3.).abs() < 0.01);
    submit(&mut w, TaskPrompt::Name(pane), "Worker A");
    assert_eq!(saved(&mut w).names[&pane.to_string()], "Worker A");
    choose(&mut w, Move(pane, Some(tasks.tabs[1].id)));
    let moved = saved(&mut w);
    assert!(!moved.tabs[0].panes.contains(&pane));
    assert_eq!(moved.tabs[1].panes, vec![pane]);
    w.app.state.panes.get_mut(&pane).unwrap().viewport_rows = vec![daedalus_proto::GridRow {
        images: Vec::new(),
        links: vec![],
        wraps: false,
        wrap_column: None,
        row_index: 0,
        abs_row: 1,
        cells: vec![daedalus_proto::Cell {
            text: "hello".into(),
            ..Default::default()
        }],
    }];
    w.app.open_tasks();
    w.app
        .handle_ui_action(UiAction::CommandPaletteText(pane.to_string()));
    assert_eq!(w.app.state.palette_len(), 1);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(
        w.app
            .state
            .action_palette
            .session_actions
            .as_ref()
            .unwrap()
            .iter()
            .any(|row| row.label() == "hello")
    );
    choose(&mut w, Park(pane));
    assert_eq!(saved(&mut w).parked, vec![pane]);
    assert!(w.app.state.focused_pane_id().is_none());
    assert!(w.app.state.panes.contains_key(&pane));
    choose(&mut w, Peek(pane));
    choose(&mut w, Keep(pane));
    assert!(saved(&mut w).parked.is_empty());
    assert_eq!(w.app.state.focused_pane_id(), Some(pane));
    submit(&mut w, TaskPrompt::Create, "Third");
    assert_eq!(saved(&mut w).tabs[2].name, "Third");
    submit(&mut w, TaskPrompt::Rename, "Review");
    assert_eq!(saved(&mut w).tabs[2].name, "Review");
}

#[test]
fn invalid_ratio_stays_editable_until_navigation_invalidates_the_prompt() {
    let (mut w, _, tasks) = fixture();
    w.app.state.switch_task(Some(tasks.tabs[0].id));
    submit(&mut w, TaskPrompt::Ratio, "86");
    let palette = &w.app.state.action_palette;
    assert!(palette.open);
    assert_eq!(palette.query, "86");
    assert_eq!(
        palette.session_actions.as_ref().unwrap()[0].label(),
        "Enter a number between 15 and 85"
    );
    w.app.state.advance_terminal_navigation();
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(!w.app.state.action_palette.open);
    assert_eq!(w.app.state.tasks(), Some(&tasks));
    assert!(w.commands.try_iter().all(|cmd| matches!(
        cmd, UiCommand::TerminalTasks { request, .. }
        if matches!(*request, ActionRequest::TerminalTasks { .. })
    )));
}

#[test]
fn terminal_new_shell_targets_selected_sibling_and_explicit_daemon_directory() {
    let (mut w, ws, tasks) = fixture();
    let pane = ws.panes[1].id;
    w.app.activate_session(HitTarget::SelectSession(pane));
    for cwd in [
        None,
        Some("/daemon/project"),
        Some("/daemon/project with spaces  "),
    ] {
        if let Some(path) = cwd {
            submit(&mut w, TaskPrompt::Directory, path);
        } else {
            choose(&mut w, TaskChoice::Shell);
        }
        loop {
            let UiCommand::TerminalTasks {
                request, select, ..
            } = w.command()
            else {
                panic!()
            };
            if matches!(*request, ActionRequest::TerminalTasks { .. }) {
                continue;
            }
            assert!(
                matches!(*request,ActionRequest::TerminalNewShell{workspace_id,sibling:Some(id),cwd:ref path,..} if workspace_id==ws.id && id==pane && path.as_deref()==cwd)
            );
            assert_eq!(
                select,
                Some(daedalus_ui::bridge::TaskSelection::Focus(
                    Some(tasks.tabs[0].id),
                    None
                ))
            );
            break;
        }
    }
    choose(&mut w, TaskChoice::Prompt(TaskPrompt::Directory));
    w.app.state.switch_task(None);
    w.app
        .handle_ui_action(UiAction::CommandPaletteText("/wrong".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(!w.commands.try_iter().any(|cmd|matches!(cmd,UiCommand::TerminalTasks{request,..} if matches!(*request,ActionRequest::TerminalNewShell{..}))));
}

#[test]
fn terminal_paste_image_confirms_exact_target_and_rejects_stale_navigation() {
    use base64::prelude::*;
    let (mut w, ws, tasks) = fixture();
    let session = Uuid::new_v4();
    w.app
        .handle_daemon_event(UiEvent::PasteImageCapability(Some(session)));
    let pane = ws.panes[1].id;
    let path = w.root.path().join("photo.png");
    let png=BASE64_STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
    w.app.activate_session(HitTarget::SelectSession(pane));
    let review = |w: &mut Workbench| {
        w.app
            .review_terminal_image(pane, w.app.state.terminal_navigation(), &path)
    };
    for invalid in [vec![0; 1024 * 1024 + 1], b"bad image".to_vec()] {
        std::fs::write(&path, invalid).unwrap();
        review(&mut w);
        assert!(w.app.state.action_palette.image_upload.is_none());
        assert!(w.idle());
    }
    std::fs::write(&path, &png).unwrap();
    review(&mut w);
    assert!(w.idle());
    let rows = w.app.state.action_palette.session_actions.as_ref().unwrap();
    assert!(rows.iter().any(|r| r.label() == ws.id.to_string()));
    assert!(rows.iter().any(|r| r.label() == pane.to_string()));
    let confirm = rows.len() - 1;
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert!(w.idle());
    w.app.state.remote_host = Some("ssh-build".into());
    w.app.review_png(
        pane,
        w.app.state.terminal_navigation(),
        "Clipboard PNG",
        png.clone(),
    );
    let rows = w.app.state.action_palette.session_actions.as_ref().unwrap();
    assert!(rows.iter().any(|r| r.label() == "Host · ssh-build"));
    assert!(rows.iter().any(|r| r.label() == pane.to_string()));
    assert!(w.idle());
    w.app.state.remote_host = Some("ssh-other".into());
    w.app.confirm_terminal_image(confirm);
    assert!(w.idle());
    review(&mut w);
    std::fs::write(&path, b"replaced").unwrap();
    w.app.confirm_terminal_image(confirm);
    assert!(
        matches!(w.command(),UiCommand::PasteImage(upload) if upload.workspace==ws.id && upload.pane==pane && upload.session==session && upload.png==png)
    );
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::ImagePasted {
        session,
        pane_id: pane,
        result: Err("denied".into()),
    });
    assert_eq!(w.app.state.toast.current.as_ref().unwrap().0, "denied");
    std::fs::write(&path, &png).unwrap();
    review(&mut w);
    w.app.state.switch_task(Some(tasks.tabs[1].id));
    w.app.confirm_terminal_image(confirm);
    assert!(w.idle());
    w.app.activate_session(HitTarget::SelectSession(pane));
    review(&mut w);
    w.app
        .handle_daemon_event(UiEvent::PasteImageCapability(Some(Uuid::new_v4())));
    w.app.confirm_terminal_image(confirm);
    assert!(w.idle());
    review(&mut w);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    assert!(w.app.state.action_palette.image_upload.is_none());
    assert!(w.idle());
}

fn assert_input_paused(w: &mut Workbench) {
    w.app
        .handle_ui_action(UiAction::SendBytes(b"typing".to_vec()));
    w.app.commit_text("日本語".into());
    w.app.handle_ui_action(UiAction::PasteClipboard);
    w.app
        .send_focused_terminal_input(|pane_id| UiCommand::Paste {
            pane_id,
            data: b"clipboard".to_vec(),
        });
    assert!(!w.commands.try_iter().any(|cmd| matches!(
        cmd,
        UiCommand::SendInput { .. } | UiCommand::SendTerminalText { .. } | UiCommand::Paste { .. }
    )));
}

#[test]
fn remote_task_parking_suspends_input_until_an_explicit_terminal_selection() {
    let (mut w, ws, mut tasks) = fixture();
    w.app.state.switch_task(Some(tasks.tabs[0].id));
    let first = ws.panes[0].id;
    let second = ws.panes[1].id;
    assert_eq!(w.app.state.focused_pane_id(), Some(first));
    tasks.parked.push(first);
    tasks.revision += 1;
    w.app.handle_daemon_event(UiEvent::TerminalTasks {
        workspace_id: ws.id,
        navigation: w.app.state.terminal_navigation(),
        select: None,
        result: Ok(tasks.clone()),
    });
    assert_eq!(w.app.state.focused_pane_id(), Some(second));
    assert!(
        w.app
            .state
            .toast
            .current
            .as_ref()
            .unwrap()
            .0
            .contains("resume input")
    );
    assert_input_paused(&mut w);
    // Refreshes and unrelated navigation can't authorize the fallback pane.
    w.app.state.advance_terminal_navigation();
    tasks.revision += 1;
    w.app.state.update_tasks(ws.id, tasks);
    assert_input_paused(&mut w);
    w.app.activate_session(HitTarget::SelectSession(second));
    w.app.commit_text("confirmed".into());
    assert!(matches!(w.command(),UiCommand::SendTerminalText{pane_id,..} if pane_id==second));
}

#[test]
fn initial_task_read_and_reconnect_block_input_until_verified_even_after_an_error() {
    let mut w = Workbench::new();
    let ws = workspace("Delayed tasks");
    let id = ws.id;
    let first = ws.panes[0].id;
    w.app.handle_daemon_event(UiEvent::TasksCapability(true));
    w.app.state.set_workspaces(vec![ws]);
    w.app.refresh_tasks();
    assert!(matches!(w.command(), UiCommand::TerminalTasks { .. }));
    assert_eq!(w.app.state.focused_pane_id(), None);
    assert_input_paused(&mut w);
    w.app
        .receive_tasks(id, 0, None, Err("temporarily unavailable".into()));
    assert_input_paused(&mut w);
    let tasks = TerminalTasks {
        parked: vec![first],
        revision: 12,
        ..Default::default()
    };
    w.app.receive_tasks(id, 0, None, Ok(tasks.clone()));
    let pane = w.app.state.focused_pane_id().unwrap();
    assert_ne!(pane, first);
    w.app.commit_text("verified".into());
    assert!(matches!(w.command(),UiCommand::SendTerminalText{pane_id,..} if pane_id==pane));
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_daemon_event(UiEvent::TasksCapability(true));
    w.app.handle_daemon_event(UiEvent::Connected);
    assert_input_paused(&mut w);
    w.app.receive_tasks(id, 0, None, Ok(tasks));
    w.app.commit_text("verified again".into());
    assert!(matches!(w.command(),UiCommand::SendTerminalText{pane_id,..} if pane_id==pane));
    w.app.handle_daemon_event(UiEvent::TasksCapability(false));
    w.app.state.focus_clicked_pane(PaneRole::Agent);
    w.app.commit_text("legacy".into());
    assert!(matches!(w.command(),UiCommand::SendTerminalText{pane_id,..} if pane_id==first));
}

#[test]
fn remote_task_closure_pauses_input_before_and_after_the_task_reply() {
    let (mut w, mut ws, mut tasks) = fixture();
    w.app.state.switch_task(Some(tasks.tabs[0].id));
    let first = ws.panes.remove(0).id;
    let second = ws.panes[0].id;
    let workspace_id = ws.id;
    assert_eq!(w.app.state.focused_pane_id(), Some(first));

    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![ws]));
    assert_eq!(w.app.state.focused_pane_id(), Some(second));
    assert_input_paused(&mut w);

    tasks.tabs[0].panes.retain(|pane| *pane != first);
    tasks.revision += 1;
    w.app.handle_daemon_event(UiEvent::TerminalTasks {
        workspace_id,
        navigation: w.app.state.terminal_navigation(),
        select: None,
        result: Ok(tasks),
    });
    assert_eq!(w.app.state.focused_pane_id(), Some(second));
    assert_input_paused(&mut w);

    w.app.activate_session(HitTarget::SelectSession(second));
    w.app.commit_text("confirmed".into());
    assert!(matches!(w.command(),UiCommand::SendTerminalText{pane_id,..} if pane_id==second));
}

#[test]
fn phase_09_native_task_trees() {
    use daedalus_proto::task_tree::{Axis, TaskLayout};
    let (mut w, ws, mut tasks) = fixture();
    tasks.tabs[0].panes.truncate(3);
    tasks.revision += 1;
    let task = tasks.tabs[0].id;
    let focus = tasks.tabs[0].panes[1];
    let other = tasks.tabs[0].panes[2];
    w.app
        .handle_daemon_event(UiEvent::TaskTreesCapability(true));
    w.app.refresh_tasks();
    let UiCommand::TerminalTasks {
        request,
        navigation,
        select,
    } = w.command()
    else {
        panic!()
    };
    assert_eq!(
        *request,
        ActionRequest::TerminalTaskTrees {
            workspace_id: ws.id
        }
    );
    w.app.handle_daemon_event(UiEvent::TerminalTaskTrees {
        workspace_id: ws.id,
        navigation,
        select,
        layout: TaskLayout {
            tasks,
            trees: Default::default(),
        },
    });
    w.app.state.switch_task(Some(task));
    w.app.activate_session(HitTarget::SelectSession(focus));
    choose(&mut w, TaskChoice::Nest(focus, other, Axis::Vertical));
    loop {
        let command = w.command();
        if let UiCommand::TerminalTasks {
            request,
            navigation,
            select,
        } = command
            && let ActionRequest::TerminalSaveTaskTrees {
                workspace_id,
                mut layout,
            } = *request
        {
            assert!(layout.trees[&task.to_string()].matches(&layout.tasks.tabs[0]));
            layout.tasks.revision += 1;
            w.app.handle_daemon_event(UiEvent::TerminalTaskTrees {
                workspace_id,
                navigation,
                select,
                layout,
            });
            break;
        }
    }
    let layout = w.app.layout_for(ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(900, 700),
        scale_factor: 1.,
        cell: (8., 16.),
    });
    let rects = layout.panes.iter().map(|p| p.outer).collect::<Vec<_>>();
    assert_eq!(rects.len(), 3);
    assert_eq!(rects[1].x, rects[2].x);
    assert!(rects[0].x < rects[1].x);
    assert_eq!(rects[1].bottom(), rects[2].y);
    assert_eq!(rects[0].height, rects[1].height + rects[2].height);
    assert_eq!(w.app.state.focused_pane_id(), Some(focus));
}

#[test]
fn phase_09_native_reveals_split_pair_only_after_current_success() {
    use daedalus_proto::task_tree::Axis;
    for (success, navigate) in [(true, false), (false, false), (true, true)] {
        let (mut w, ws, tasks) = fixture();
        let tab = &tasks.tabs[0];
        let focus = tab.panes[2];
        let other = tab.panes[3];
        w.app
            .handle_daemon_event(UiEvent::TaskTreesCapability(true));
        w.app.state.switch_task(Some(tab.id));
        w.app.activate_session(HitTarget::SelectSession(focus));
        w.app.handle_ui_action(UiAction::ToggleZoom);
        choose(&mut w, TaskChoice::Nest(focus, other, Axis::Vertical));
        assert!(w.app.state.zoomed());
        assert_eq!(w.app.state.task_positions(), tab.panes[..3]);
        loop {
            let command = w.command();
            if let UiCommand::TerminalTasks {
                request,
                navigation,
                select,
            } = command
                && let ActionRequest::TerminalSaveTaskTrees { mut layout, .. } = *request
            {
                if navigate {
                    w.app
                        .activate_session(HitTarget::SelectSession(tab.panes[0]));
                }
                layout.tasks.revision += 1;
                let result = if success {
                    Ok(layout)
                } else {
                    Err("revision conflict".into())
                };
                w.app.receive_layout(ws.id, navigation, select, result);
                break;
            }
        }
        assert_eq!(w.app.state.zoomed(), !success || navigate);
        assert_eq!(
            w.app.state.focused_pane_id(),
            Some(if navigate { tab.panes[0] } else { focus })
        );
        let start = usize::from(success && !navigate);
        assert_eq!(w.app.state.task_positions(), tab.panes[start..start + 3]);
    }
}

fn nested_task() -> (
    Workbench,
    WorkspaceInfo,
    daedalus_proto::task_tree::TaskLayout,
) {
    use daedalus_proto::task_tree::{Axis, SplitNode, TaskLayout};
    let (mut w, ws, mut tasks) = fixture();
    let tab = &mut tasks.tabs[0];
    let [hidden, a, b, c] = tab.panes[..] else {
        unreachable!()
    };
    let task = tab.id;
    let mut tree = SplitNode::Leaf(hidden);
    tree.split_after(hidden, a, Axis::Vertical);
    tree.split_after(a, b, Axis::Horizontal);
    tree.split_after(b, c, Axis::Vertical);
    tree.resize(&[true, true], 30);
    tree.project(tab);
    tasks.parked.push(hidden);
    tasks.revision += 1;
    let layout = TaskLayout {
        tasks,
        trees: [(task.to_string(), tree)].into_iter().collect(),
    };
    w.app
        .handle_daemon_event(UiEvent::TaskTreesCapability(true));
    w.app.receive_layout(ws.id, 0, None, Ok(layout.clone()));
    w.app.state.switch_task(Some(task));
    (w, ws, layout)
}

#[test]
fn split_launch_keeps_owner() {
    let (mut w, ws, original) = nested_task();
    let task = &original.tasks.tabs[0];
    w.app
        .state
        .select_session(ws.id, PaneRole::Agent, task.panes[2]);
    let metrics = ViewportMetrics {
        size: (1531, 909).into(),
        scale_factor: 1.25,
        cell: (9.5, 19.25),
    };
    assert!(w.app.layout_for(metrics).sidebar.is_some());
    let launch = w.app.task_shell_size(Some(metrics)).unwrap();
    // Complete the same append, save and selection path as a successful spawn.
    let shell = ws.panes.last().unwrap().id;
    assert!(!task.panes.contains(&shell));
    w.app.receive_task_shell(
        ws.id,
        w.app.state.terminal_navigation(),
        Some(task.id),
        Ok(shell),
    );
    let UiCommand::TerminalTasks {
        request,
        navigation,
        select,
    } = w.command()
    else {
        panic!()
    };
    let ActionRequest::TerminalSaveTaskTrees { mut layout, .. } = *request else {
        panic!()
    };
    layout.tasks.revision += 1;
    w.app.receive_layout(ws.id, navigation, select, Ok(layout));
    assert_eq!(w.app.state.focused_pane_id(), Some(shell));
    let result = w.app.layout_for(metrics);
    let viewport = result.pane(w.app.state.focused_role).unwrap().viewport;
    let measured = (
        (viewport.width / metrics.cell.0).floor() as u16,
        (viewport.height / metrics.cell.1).floor() as u16,
    );
    assert_eq!(launch, measured);
}

#[test]
fn moving_a_nested_pane_saves_one_projected_tree_and_focus_target() {
    use daedalus_ui::bridge::TaskSelection;
    let (mut w, ws, mut expected) = nested_task();
    let source = expected.tasks.tabs[0].id.to_string();
    let target = expected.tasks.tabs[1].id;
    let pane = w.app.state.focused_pane_id().unwrap();
    let remaining = expected
        .trees
        .remove(&source)
        .unwrap()
        .map_leaves(&|id| (id != pane).then_some(id))
        .unwrap();
    remaining.project(&mut expected.tasks.tabs[0]);
    expected.trees.insert(source, remaining);
    expected.tasks.tabs[1].panes.push(pane);
    choose(&mut w, TaskChoice::Move(pane, Some(target)));
    let mut saves = w.commands.try_iter().filter_map(|command| match command {
        UiCommand::TerminalTasks {
            request, select, ..
        } if matches!(*request, ActionRequest::TerminalSaveTaskTrees { .. }) => {
            Some((*request, select))
        }
        _ => None,
    });
    assert_eq!(
        saves.next(),
        Some((
            ActionRequest::TerminalSaveTaskTrees {
                workspace_id: ws.id,
                layout: expected
            },
            Some(TaskSelection::Focus(Some(target), Some(pane))),
        ))
    );
    assert!(saves.next().is_none());
}

#[test]
fn phase_10_native_directional_focus_swap_and_keyboard_capture() {
    use winit::keyboard::{KeyCode, ModifiersState};
    let (mut w, ws, original) = nested_task();
    let [hidden, a, b, c] = original.tasks.tabs[0].panes[..] else {
        unreachable!()
    };
    assert_eq!(w.app.state.focused_pane_id(), Some(a));
    let primary = if cfg!(target_os = "macos") {
        ModifiersState::SUPER
    } else {
        ModifiersState::CONTROL
    };
    w.app.modifiers = primary | ModifiersState::SHIFT;
    w.app.key_pressed(
        KeyCode::KeyL.into(),
        &Key::Character("L".into()),
        Some("L"),
        false,
    );
    assert_eq!(w.app.state.focused_pane_id(), Some(c));
    w.app.modifiers |= ModifiersState::ALT;
    w.app.key_pressed(
        KeyCode::KeyL.into(),
        &Key::Character("L".into()),
        Some("L"),
        false,
    );
    assert!(w.idle());
    w.app
        .ui_config
        .personalization
        .reload("[personalization.keys]\nswap_left='I'")
        .unwrap();
    w.app.key_pressed(
        KeyCode::KeyI.into(),
        &Key::Character("I".into()),
        Some("I"),
        false,
    );
    w.app.key_pressed(
        KeyCode::KeyI.into(),
        &Key::Character("I".into()),
        Some("I"),
        true,
    );
    let UiCommand::TerminalTasks {
        request,
        navigation,
        select,
    } = w.command()
    else {
        panic!()
    };
    let ActionRequest::TerminalSaveTaskTrees { mut layout, .. } = *request else {
        panic!()
    };
    let tab = &layout.tasks.tabs[0];
    assert_eq!(tab.panes, [hidden, c, b, a]);
    assert!(layout.trees[&tab.id.to_string()].matches(tab));
    assert_eq!(layout.tasks.revision, original.tasks.revision);
    layout.tasks.revision += 1;
    w.app.receive_layout(ws.id, navigation, select, Ok(layout));
    assert_eq!(w.app.state.focused_pane_id(), Some(c));
    assert!(w.idle());
}

#[test]
fn phase_10_native_deep_drag_preview_cancel_and_stale_refresh() {
    use winit::keyboard::KeyCode;
    let metrics = ViewportMetrics {
        size: (900, 700).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let (mut w, ws, mut original) = nested_task();
    let task = original.tasks.tabs[0].id.to_string();
    let focus = w.app.state.focused_pane_id();
    for mode in ["escape", "stale", "release"] {
        let handles = w.app.layout_for(metrics).dividers(1.);
        assert_eq!(handles.len(), 2);
        let row = handles[1];
        assert!(!row.divider.is_column());
        let x = row.bounds.x + row.bounds.width / 2.;
        w.app.move_pointer(x, row.center, Some(metrics));
        w.app.click_at(metrics);
        assert!(w.app.pointer.dragging_divider());
        w.app
            .move_pointer(x, row.center + row.extent, Some(metrics));
        let preview = w.app.layout_for(metrics).dividers(1.);
        assert_eq!(preview[0], handles[0]);
        assert!((preview[1].center - row.origin - row.extent * 0.85).abs() < 0.01);
        assert_eq!(w.app.state.task_tree(), Some(&original.trees[&task]));
        assert!(w.idle());
        match mode {
            "escape" => w.app.key_pressed(
                KeyCode::Escape.into(),
                &Key::Named(NamedKey::Escape),
                None,
                false,
            ),
            "stale" => {
                original.tasks.revision += 1;
                original
                    .trees
                    .get_mut(&task)
                    .unwrap()
                    .resize(&[true, true], 55);
                w.app.receive_layout(ws.id, 0, None, Ok(original.clone()));
            }
            _ => {}
        }
        w.app.handle_left_mouse_up();
        assert_eq!(w.app.state.focused_pane_id(), focus);
        if mode != "release" {
            assert!(w.idle());
            assert_eq!(w.app.state.task_tree(), Some(&original.trees[&task]));
        }
    }
    let UiCommand::TerminalTasks { request, .. } = w.command() else {
        panic!()
    };
    let ActionRequest::TerminalSaveTaskTrees { layout, .. } = *request else {
        panic!()
    };
    original
        .trees
        .get_mut(&task)
        .unwrap()
        .resize(&[true, true], 85);
    assert_eq!(layout, original);
    assert!(w.idle());
}

#[test]
fn phase_10_native_zoom_hides_directional_targets() {
    use daedalus_proto::task_tree::Direction;
    let (mut w, _, _) = nested_task();
    let focus = w.app.state.focused_pane_id();
    assert!(w.app.state.task_neighbor(Direction::Right).is_some());
    w.app.state.toggle_zoom();
    assert_eq!(w.app.state.task_neighbor(Direction::Right), None);
    w.app.handle_ui_action(UiAction::FocusDir(Direction::Right));
    w.app.handle_ui_action(UiAction::SwapDir(Direction::Right));
    assert_eq!(w.app.state.focused_pane_id(), focus);
    assert!(w.idle());
}

#[test]
fn phase_11_order_hidden_tab() {
    let (mut w, ws, mut tasks) = fixture();
    for _ in 0..10 {
        tasks.tabs.push(TerminalTask {
            id: Uuid::new_v4(),
            ..tasks.tabs[1].clone()
        });
    }
    let tab = tasks.tabs.remove(0);
    tasks.tabs.push(tab.clone());
    tasks
        .names
        .insert(tab.panes[0].to_string(), "Compiler".into());
    w.app.state.update_tasks(ws.id, tasks.clone());
    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(840, 700),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    assert!(
        !w.app
            .layout_for(metrics)
            .task_tabs
            .iter()
            .any(|t| t.label == tab.name)
    );
    choose(&mut w, TaskChoice::Show(Some(tab.id)));
    assert_eq!(w.app.state.focused_pane_id(), Some(tab.panes[0]));
    w.app.move_task_before(tab.id, Some(tasks.tabs[0].id));
    let reordered = saved(&mut w);
    assert_eq!(reordered.tabs[0], tab);
    assert_eq!(reordered.names, tasks.names);
    assert_eq!(w.app.state.focused_pane_id(), Some(tab.panes[0]));
    assert!(
        w.app
            .layout_for(metrics)
            .task_tabs
            .iter()
            .any(|t| t.selected && t.label == tab.name)
    );
}

#[test]
fn phase_11_order_stale_drop() {
    let (mut w, _, tasks) = fixture();
    w.app
        .move_task_before(tasks.tabs[0].id, Some(Uuid::new_v4()));
    assert!(w.idle());
    assert_eq!(w.app.state.tasks(), Some(&tasks));
}

#[test]
fn phase_11_order_drag_and_key_preserve_tree_and_capture_escape() {
    use winit::keyboard::{KeyCode, ModifiersState};
    let (mut w, ws, original) = nested_task();
    let focused = w.app.state.focused_pane_id();
    let metrics = ViewportMetrics {
        size: (1520, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = w.app.layout_for(metrics);
    let at = |i: usize| {
        let r = layout.task_tabs[i].rect;
        (r.x + r.width / 2., r.y + r.height / 2.)
    };
    w.app.pointer.position = at(3);
    w.app.click_at(metrics);
    w.app.pointer.position = at(2);
    w.app.key_pressed(
        KeyCode::Escape.into(),
        &Key::Named(NamedKey::Escape),
        None,
        false,
    );
    w.app.handle_left_mouse_up();
    assert!(w.idle());
    w.app.pointer.position = at(3);
    w.app.click_at(metrics);
    w.app.pointer.position = at(2);
    w.app.handle_left_mouse_up();
    let mut expected = original.clone();
    expected.tasks.tabs.reverse();
    for _ in 0..2 {
        let UiCommand::TerminalTasks {
            request,
            navigation,
            select,
        } = w.command()
        else {
            panic!()
        };
        assert_eq!(
            *request,
            ActionRequest::TerminalSaveTaskTrees {
                workspace_id: ws.id,
                layout: expected.clone()
            }
        );
        assert!(select.is_none());
        expected.tasks.revision += 1;
        w.app
            .receive_layout(ws.id, navigation, select, Ok(expected.clone()));
        assert_eq!(w.app.state.focused_pane_id(), focused);
        expected.tasks.tabs.reverse();
        w.app.modifiers = ModifiersState::ALT | ModifiersState::SHIFT;
        w.app.key_pressed(
            KeyCode::ArrowLeft.into(),
            &Key::Named(NamedKey::ArrowLeft),
            None,
            false,
        );
    }
    assert!(w.idle());
}

#[test]
fn phase_11_order_workspace_is_local_and_grouped() {
    use winit::keyboard::{KeyCode, ModifiersState};
    let mut w = Workbench::new();
    let mut a = workspace("A");
    let mut b = workspace("B");
    let mut c = workspace("C");
    let d = workspace("D");
    let e = workspace("E");
    a.project.repository = Some("/one".into());
    b.project.repository = Some("/one".into());
    c.project.repository = Some("/two".into());
    let rows = vec![a.clone(), c.clone(), b.clone(), d.clone(), e.clone()];
    w.app.state.set_workspaces(rows.clone());
    let focus = w.app.state.focused_pane_id();
    w.app.modifiers = ModifiersState::ALT | ModifiersState::SHIFT;
    w.app.key_pressed(
        KeyCode::ArrowDown.into(),
        &Key::Named(NamedKey::ArrowDown),
        None,
        false,
    );
    w.app.state.set_workspaces(rows.clone());
    w.app.state.move_workspace_before(a.id, Some(c.id));
    w.app.state.move_workspace_before(e.id, Some(d.id));
    let ids = |w: &Workbench| {
        w.app
            .state
            .workspaces_in_sidebar_order()
            .into_iter()
            .map(|ws| ws.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&w), [b.id, a.id, c.id, d.id, e.id]);
    assert_eq!(focus, w.app.state.focused_pane_id());
    assert!(w.idle());
    let mut second = Workbench::new();
    second.app.state.set_workspaces(rows);
    assert_eq!(ids(&second), [a.id, b.id, c.id, d.id, e.id]);

    let metrics = ViewportMetrics {
        size: (1520, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let list = w.app.layout_for(metrics).sidebar_content.unwrap();
    let at = |i| {
        use daedalus_ui::sidebar_content::SidebarRow;
        let r = list.rows[list.visible.clone()]
            .iter()
            .zip(&list.rects)
            .find_map(|(row, rect)| (*row == SidebarRow::Workspace(i)).then_some(rect))
            .unwrap();
        (r.x + 30., r.y + r.height / 2.)
    };
    w.app.pointer.position = at(2);
    w.app.click_at(metrics);
    w.app.pointer.position = at(0);
    w.app.handle_left_mouse_up();
    assert_eq!(ids(&w), ids(&second));
    assert_eq!(focus, w.app.state.focused_pane_id());
    assert!(w.idle());
}

#[test]
fn automatic_titles_survive_reload_and_follow_only_member_activity() {
    let (mut w, mut ws, tasks) = fixture();
    let dir = tempfile::tempdir().unwrap();
    w.app.preferences = daedalus_ui::view_preferences::ViewPreferences::new(
        &dir.path().join("profile"),
        std::path::Path::new("local"),
    );
    let tab = &tasks.tabs[0];
    w.app.choose_task(Some(tab.id));
    submit(&mut w, TaskPrompt::WorkspaceTitle, "Review");
    let title = |w: &Workbench| {
        w.app
            .state
            .workspace_title(w.app.state.active_workspace().unwrap())
    };
    assert_eq!(title(&w), "Review");
    assert_eq!(w.app.state.active_workspace().unwrap().name, "Shells");
    submit(&mut w, TaskPrompt::WorkspaceTitle, "");
    submit(&mut w, TaskPrompt::Rename, "");
    ws.panes[0].cwd = Some("/tmp/frontend".into());
    w.app.state.titles.clear();
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![ws.clone()]));
    assert_eq!(title(&w), "Agent · frontend · Running");
    assert_eq!(w.app.state.task_title(tab), "Agent · frontend · Running");
    assert_eq!(w.app.state.task_title(&tasks.tabs[1]), "Check");
    ws.panes[0].status = PaneStatus::Idle;
    ws.panes[1].session_name = Some("Build".into());
    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![ws]));
    assert_eq!(title(&w), "Build · Running");
    assert_eq!(w.app.state.task_title(tab), "Build · Running");
    submit(&mut w, TaskPrompt::Rename, "Deploy");
    assert_eq!(w.app.state.task_title(tab), "Deploy");
}

#[test]
fn temporary_view_replaces_exact_slot_and_returns_without_editing_membership() {
    use TaskChoice::*;
    let (mut w, ws, tasks) = fixture();
    let task = tasks.tabs[0].id;
    let original = ws.panes[0].id;
    let other = ws.panes[4].id;
    choose(&mut w, Show(Some(task)));
    choose(&mut w, Substitute(other));
    assert_eq!(w.app.state.pane_id_at(PaneRole::Agent), Some(other));
    assert_eq!(
        w.app.state.pane_id_at(PaneRole::Service),
        Some(ws.panes[1].id)
    );
    assert_eq!(w.app.state.task().unwrap().id, task);
    w.app.state.labels.tab = "Custom {workspace}".into();
    let tabs = w
        .app
        .state
        .visible_terminal_tabs(w.app.state.active_workspace().unwrap());
    assert!(
        tabs.iter()
            .any(|(id, title)| *id == other && title.ends_with("Custom Shells"))
    );
    assert!(!tabs.iter().any(|(id, _)| *id == original));
    choose(&mut w, Return);
    assert_eq!(w.app.state.focused_pane_id(), Some(original));
    assert_eq!(w.app.state.tasks(), Some(&tasks));
    choose(&mut w, Substitute(other));
    let mut changed = ws;
    changed.panes.remove(0);
    w.app.state.set_workspaces(vec![changed]);
    assert!(w.app.state.return_terminal().is_none());
    assert_ne!(w.app.state.focused_pane_id(), Some(original));
}

#[test]
fn temporary_views_wake_on_new_attention_only_and_leave_other_viewer_unchanged() {
    use TaskChoice::*;
    let (mut w, mut ws, tasks) = fixture();
    let task = tasks.tabs[0].id;
    let (mut other, _, _) = fixture();
    other.app.state.set_workspaces(vec![ws.clone()]);
    other.app.state.update_tasks(ws.id, tasks.clone());
    choose(&mut w, Show(Some(task)));
    choose(&mut w, HideTab);
    assert!(w.app.state.hidden_task(task));
    assert!(!other.app.state.hidden_task(task));
    let focus = w.app.state.focused_pane_id();
    ws.panes[0].tab_activity = Some(daedalus_proto::types::PaneTabActivity {
        attention_seq: 1,
        working_frame: None,
    });
    w.app.state.set_workspaces(vec![ws.clone()]);
    assert!(!w.app.state.hidden_task(task));
    assert_eq!(w.app.state.focused_pane_id(), focus);
    choose(&mut w, Show(Some(task)));
    choose(&mut w, HideTab);
    w.app.state.set_workspaces(vec![ws.clone()]);
    assert!(w.app.state.hidden_task(task));
    choose(&mut w, HideTab);
    assert!(w.app.state.hidden_terminal(ws.panes[4].id));
    ws.panes[4].tab_activity = ws.panes[0].tab_activity;
    w.app.state.set_workspaces(vec![ws]);
    assert_eq!(w.app.state.focused_pane_id(), focus);
    assert_eq!(w.app.state.tasks(), Some(&tasks));
}

#[test]
fn temporary_view_blocks_slot_edits_and_retires_when_parked() {
    use TaskChoice::*;
    let (mut w, ws, tasks) = fixture();
    let borrowed = ws.panes[4].id;
    choose(&mut w, Show(Some(tasks.tabs[0].id)));
    choose(&mut w, Substitute(borrowed));
    w.app.open_tasks();
    let palette = &mut w.app.state.action_palette;
    assert!(
        !palette
            .session_actions
            .as_ref()
            .unwrap()
            .iter()
            .any(|row| matches!(
                row,
                SessionAction::Task {
                    choice: Swap(..) | Nest(..),
                    ..
                }
            ))
    );
    palette.close();
    let mut parked = tasks.clone();
    parked.parked.push(borrowed);
    w.app.state.update_tasks(ws.id, parked);
    assert_eq!(w.app.state.return_target(), None);
    w.app.state.update_tasks(ws.id, tasks);
    assert_eq!(
        w.app.state.pane_id_at(PaneRole::Agent),
        Some(ws.panes[0].id)
    );
}

#[test]
fn native_place_shell_reviews_destination() {
    use daedalus_proto::task_tree::{Direction, PaneDestination};
    let (mut w, source, tasks) = fixture();
    let pane_id = w.app.state.focused_pane_id().unwrap();
    let mut target = workspace("Other");
    target.panes.push(PaneSummary {
        id: PaneId::new(),
        ..target.panes[0].clone()
    });
    let neighbor = target.panes[3].id;
    let destination = target.id;
    let mut indexed = tasks.clone();
    indexed.revision = 42;
    indexed.tabs[0].panes = target.panes.iter().map(|pane| pane.id).collect();
    w.app.state.set_workspaces(vec![source.clone(), target]);
    w.app
        .handle_daemon_event(UiEvent::PlacePaneCapability(true));
    w.app.state.inbox.task_index.insert(destination, indexed);
    let prompt = TaskPrompt::PlaceSplit(destination, 42, neighbor, Direction::Up);
    choose(&mut w, TaskChoice::Prompt(prompt));
    w.app
        .state
        .inbox
        .task_index
        .get_mut(&destination)
        .unwrap()
        .revision += 1;
    w.app
        .handle_ui_action(UiAction::CommandPaletteText("35".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    loop {
        let UiCommand::TerminalTasks {
            request, select, ..
        } = w.command()
        else {
            panic!()
        };
        if matches!(*request, ActionRequest::TerminalTasks { .. }) {
            continue;
        }
        assert!(select.is_none());
        assert_eq!(
            *request,
            ActionRequest::TerminalPlacePane {
                workspace_id: source.id,
                pane_id,
                revision: tasks.revision,
                destination: PaneDestination::Split {
                    workspace_id: destination,
                    revision: 42,
                    neighbor,
                    direction: Direction::Up,
                    ratio: 35,
                },
            }
        );
        break;
    }
}

#[test]
fn native_place_shell_repairs_focus_in_either_order() {
    for layout_first in [true, false] {
        let (mut w, mut source, mut tasks) = fixture();
        let task = tasks.tabs[0].id;
        let sibling = source.panes[1].id;
        let borrowed = source.panes[4].id;
        let mut other = Workbench::new();
        other.app.state.set_workspaces(vec![source.clone()]);
        other.app.state.update_tasks(source.id, tasks.clone());
        w.app.state.switch_task(Some(task));
        other
            .app
            .state
            .select_session(source.id, PaneRole::Agent, sibling);
        other.app.state.substitute_terminal(borrowed);
        assert_eq!(other.app.state.return_target(), Some(sibling));
        let mut target = workspace("Destination");
        let mut departing = source.panes.remove(0);
        assert_eq!(w.app.state.focused_pane_id(), Some(departing.id));
        departing.workspace_id = target.id;
        target.panes.push(departing);
        tasks.tabs[0].panes.remove(0);
        tasks.revision += 1;
        for viewer in [&mut w, &mut other] {
            if layout_first {
                viewer.app.state.update_tasks(source.id, tasks.clone());
            }
            viewer
                .app
                .state
                .set_workspaces(vec![source.clone(), target.clone()]);
            if !layout_first {
                viewer.app.state.update_tasks(source.id, tasks.clone());
            }
        }
        assert_eq!(w.app.state.focused_pane_id(), Some(sibling));
        assert!(w.app.state.terminal_input_notice().is_some());
        assert_eq!(other.app.state.focused_pane_id(), Some(borrowed));
        assert_eq!(other.app.state.return_terminal(), Some(sibling));
    }
}

#[test]
fn native_move_shell_updates_focus() {
    let (mut w, mut source, tasks) = fixture();
    let mut target = workspace("Other");
    let pane_id = w.app.state.focused_pane_id().unwrap();
    let workspace_id = source.id;
    let destination = target.id;
    w.app
        .state
        .set_workspaces(vec![source.clone(), target.clone()]);
    w.app.handle_daemon_event(UiEvent::MovePaneCapability(true));
    w.app.state.inbox.task_index.insert(
        destination,
        TerminalTasks {
            revision: 7,
            ..Default::default()
        },
    );
    choose(&mut w, TaskChoice::Transfer(pane_id, destination, 7));
    loop {
        let UiCommand::TerminalTasks { request, .. } = w.command() else {
            panic!()
        };
        if matches!(*request, ActionRequest::TerminalTasks { .. }) {
            continue;
        }
        assert_eq!(
            *request,
            ActionRequest::TerminalMovePane {
                workspace_id,
                pane_id,
                revision: tasks.revision,
                destination,
                destination_revision: 7
            }
        );
        break;
    }
    let mut pane = source
        .panes
        .remove(source.panes.iter().position(|p| p.id == pane_id).unwrap());
    pane.workspace_id = destination;
    target.panes.push(pane);
    w.app.state.set_workspaces(vec![source, target]);
    assert_ne!(w.app.state.focused_pane_id(), Some(pane_id));
    assert_eq!(
        w.app.state.panes[&pane_id].summary.workspace_id,
        destination
    );
    assert!(w.app.state.terminal_input_notice().is_some());
}

#[test]
fn native_terminal_records_filter_and_keep() {
    let (mut w, ws, _) = fixture();
    w.app.handle_daemon_event(UiEvent::RecordsCapability(true));
    choose(&mut w, TaskChoice::Records);
    let id = PaneId::new();
    loop {
        let UiCommand::TerminalTasks {
            request,
            navigation,
            ..
        } = w.command()
        else {
            panic!()
        };
        if matches!(*request, ActionRequest::TerminalRecords { .. }) {
            w.app.handle_daemon_event(UiEvent::TerminalRecords {
                workspace_id: ws.id,
                navigation,
                saved: false,
                result: Ok(daedalus_proto::actions_v2::TerminalRecords {
                    revision: 3,
                    finished: vec![daedalus_proto::actions_v2::FinishedTerminal {
                        pane_id: id,
                        role: PaneRole::Runner,
                        code: Some(4),
                        kept: false,
                        alias: None,
                        labels: vec!["Regression".into()],
                    }],
                    ..Default::default()
                }),
            });
            break;
        }
    }
    w.app
        .handle_ui_action(UiAction::CommandPaletteText("regression".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    let UiCommand::TerminalTasks { request, .. } = w.command() else {
        panic!()
    };
    assert!(matches!(*request, ActionRequest::TerminalSaveRecords {
        pane_id, revision: 3, kept: Some(true), remove: false, ..
    } if pane_id == id));
}

#[test]
fn native_labels_preserve_eight_full_names_and_reject_truncated_pastes() {
    let (mut w, ws, _) = fixture();
    let id = ws.panes[0].id;
    let labels: Vec<_> = (0..8).map(|i| format!("{i}{}", "x".repeat(39))).collect();
    let input = labels.join(", ");
    w.app.open_records(Default::default());
    submit(&mut w, TaskPrompt::Labels(id, 0), &format!("{input},extra"));
    assert!(w.app.state.action_palette.open);
    assert!(w.idle());
    w.app.state.action_palette.set_query(input);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    let UiCommand::TerminalTasks { request, .. } = w.command() else {
        panic!()
    };
    assert!(matches!(*request, ActionRequest::TerminalSaveRecords {
        pane_id, labels: Some(sent), ..
    } if pane_id == id && sent == labels));
}

#[test]
fn peek_addresses_require_a_live_daemon_workspace_and_pane() {
    use daedalus_proto::actions_v2::{EventCursor, EventPage};
    use daedalus_ui::state::ConnectionState;

    let (mut w, ws, _) = fixture();
    let target = ws.panes[1].id;
    let original = w.app.state.focused_pane_id();
    let epoch = Uuid::new_v4();
    let address = format!("daedalus://peek/{epoch}/{}/{target}", ws.id);
    w.app.action_feed.connection(true, Some(epoch));
    let UiCommand::ReadActionEvents { token, .. } = w
        .app
        .action_feed
        .request(std::time::Instant::now())
        .unwrap()
    else {
        panic!()
    };
    w.app.handle_daemon_event(UiEvent::ActionFeedPage {
        token,
        result: Ok(EventPage {
            cursor: EventCursor { epoch, sequence: 1 },
            gap: false,
            events: vec![],
        }),
    });
    for stale in [
        format!("daedalus://peek/{}/{}/{target}", Uuid::new_v4(), ws.id),
        format!("daedalus://peek/{epoch}/{}/{target}", WorkspaceId::new()),
        format!("daedalus://peek/{epoch}/{}/{}", ws.id, PaneId::new()),
        format!("{address}?input=foo"),
    ] {
        w.app.peek_address(&stale);
        assert!(!w.app.state.action_palette.open);
    }
    w.app.state.connection = ConnectionState::Reconnecting;
    w.app.peek_address(&address);
    assert!(!w.app.state.action_palette.open);
    w.app.state.connection = ConnectionState::Connected;
    let pane = w.app.state.panes.get_mut(&original.unwrap()).unwrap();
    pane.scroll_offset = 1;
    pane.scrolled_rows = Some(vec![daedalus_proto::GridRow {
        images: vec![],
        row_index: 0,
        abs_row: 0,
        wraps: false,
        wrap_column: None,
        links: vec![],
        cells: address
            .chars()
            .map(|ch| daedalus_proto::Cell {
                text: ch.to_string(),
                ..Default::default()
            })
            .collect(),
    }]);
    // The row changed under the pointer. The first click must only update the preview URL.
    w.app.pointer.hovered_url = Some(format!(
        "daedalus://peek/{epoch}/{}/{}",
        ws.id, ws.panes[2].id
    ));
    w.app.open_clicked_link(PaneRole::Agent, 2, 0);
    assert_eq!(w.app.pointer.hovered_url.as_deref(), Some(address.as_str()));
    assert!(!w.app.state.action_palette.open);
    assert_eq!(w.app.state.focused_pane_id(), original);
    w.app.open_clicked_link(PaneRole::Agent, 2, 0);
    let palette = &w.app.state.action_palette;
    assert!(palette.open);
    assert!(
        palette
            .session_actions
            .as_ref()
            .unwrap()
            .iter()
            .any(|row| matches!(row,
        SessionAction::Task { choice: TaskChoice::CopyAddress(id), .. } if *id == target))
    );
    assert_eq!(w.app.state.focused_pane_id(), original);
}

#[test]
fn task_shell_depth_limit_blocks_launch_before_layout() {
    use daedalus_proto::task_tree::{Axis, MAX_DEPTH, SplitNode, TaskLayout};
    let (mut w, mut ws, mut tasks) = fixture();
    let mut last = ws.panes[0].id;
    let mut tree = SplitNode::Leaf(last);
    for _ in 0..MAX_DEPTH {
        let id = PaneId::new();
        ws.panes.push(PaneSummary {
            id,
            ..ws.panes[0].clone()
        });
        tree.split_after(last, id, Axis::Horizontal);
        last = id;
    }
    let tab = &mut tasks.tabs[0];
    let task = tab.id;
    tree.project(tab);
    assert!(tree.matches(tab));
    let deepest = tab.panes[MAX_DEPTH - 1..].to_vec();
    tasks.revision += 1;
    w.app.state.set_workspaces(vec![ws.clone()]);
    w.app
        .handle_daemon_event(UiEvent::TaskTreesCapability(true));
    let layout = TaskLayout {
        tasks,
        trees: [(task.to_string(), tree)].into_iter().collect(),
    };
    w.app.receive_layout(ws.id, 0, None, Ok(layout));
    w.app.state.switch_task(Some(task));
    w.app.state.select_session(ws.id, PaneRole::Agent, last);
    assert!(w.app.state.task_positions().ends_with(&deepest));
    let metrics = ViewportMetrics {
        size: (1531, 909).into(),
        scale_factor: 1.25,
        cell: (9.5, 19.25),
    };
    assert!(w.app.task_shell_size(Some(metrics)).is_err());
    for zoomed in [false, true] {
        assert_eq!(w.app.state.zoomed(), zoomed);
        choose(&mut w, TaskChoice::Shell);
        assert!(
            w.app
                .state
                .toast
                .current
                .as_ref()
                .unwrap()
                .0
                .contains("Flatten")
        );
        assert!(!w.commands.try_iter().any(|cmd| matches!(
            cmd, UiCommand::TerminalTasks { request, .. }
            if matches!(*request, ActionRequest::TerminalNewShell { .. })
        )));
        w.app.state.toggle_zoom();
    }
}
