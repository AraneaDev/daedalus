use super::*;

#[test]
fn agent_drawer_claim_explains_managed_work_until_it_is_released() {
    use daedalus_proto::agent_bus::{Participant, Reply};

    let mut w = Workbench::new();
    let ws = workspace("Managed claim blocker");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let mut snapshot = Board {
        participants: vec![Participant {
            name: "builder".into(),
            pane: PaneId::new(),
            online: true,
            client: None,
            model: None,
            nudges: true,
            last_output_at: None,
            role: None,
            auto_approve: false,
            branch: None,
            agent_state: None,
            last_line: None,
        }],
        tasks: vec![Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "builder".into(),
            goal: "Check the output".into(),
            done_when: "Record checks".into(),
            artifacts: vec![],
            claimed: false,
            claimed_at_ms: None,
            created_at_ms: 0,
        }],
        managed_busy: vec!["builder".into()],
        ..Board::default()
    };
    let claim = Action::Request(Request::Claim {
        name: "builder".into(),
    });
    let blocker = "builder has a managed task to finish or recover.";
    show_board(&mut w, id, snapshot.clone());
    // The agent's drawer says why Claim next is missing.
    open_agent_drawer(&mut w, id, "builder", snapshot.clone());
    let layout = rendered_board(&w);
    assert!(layout.items.iter().any(|item| item.label == blocker));
    assert!(
        layout
            .items
            .iter()
            .all(|item| item.action.as_ref() != Some(&claim))
    );

    snapshot.managed_busy.clear();
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let ticket = poll_read(&mut w, id);
    board_reply(&mut w, id, ticket, Ok(snapshot.clone()));
    let layout = rendered_board(&w);
    assert!(layout.items.iter().all(|item| item.label != blocker));
    assert!(
        layout
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&claim))
    );

    w.app.activate_agent_board(claim.clone());
    let ticket = board_request(
        &w,
        id,
        Request::Claim {
            name: "builder".into(),
        },
    );
    board_detail(&mut w, id, ticket, Reply::Claimed { task: None });
    assert_eq!(
        w.app
            .state
            .agent_board
            .notice
            .as_ref()
            .map(|(message, _)| message.as_str()),
        Some("No standalone task is ready to claim.")
    );
    snapshot.managed_busy.push("builder".into());
    board_reply(&mut w, id, ticket, Ok(snapshot));
    let layout = rendered_board(&w);
    assert!(layout.items.iter().any(|item| item.label == blocker));
    assert!(
        layout
            .items
            .iter()
            .all(|item| item.action.as_ref() != Some(&claim))
    );
}

#[test]
fn failed_agent_write_keeps_the_editor_and_drops_the_waiting_action() {
    use daedalus_proto::agent_bus::{Outcome, Participant};
    use daedalus_ui::agent_board::{EditorKind, Field};

    let mut w = Workbench::new();
    let ws = workspace("Finish review");
    let id = ws.id;
    let task = uuid::Uuid::new_v4();
    let initial = Board {
        tasks: vec![Task {
            id: task,
            from: "lead".into(),
            to: "builder".into(),
            goal: "Check the release".into(),
            done_when: "Result recorded".into(),
            artifacts: Vec::new(),
            claimed: true,
            claimed_at_ms: None,
            created_at_ms: 0,
        }],
        participants: vec![Participant {
            name: "builder".into(),
            pane: ws.panes[0].id,
            online: true,
            client: None,
            model: None,
            nudges: true,
            last_output_at: None,
            role: None,
            auto_approve: false,
            branch: None,
            agent_state: None,
            last_line: None,
        }],
        ..Board::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, initial.clone());
    w.app.activate_agent_board(Action::Edit(EditorKind::Finish {
        name: "builder".into(),
        task,
    }));
    let editor = w.app.state.agent_board.editor.as_ref().unwrap().session;
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle());
    assert!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .error
            .as_deref()
            .unwrap()
            .contains("result")
    );

    w.app
        .activate_agent_board(Action::SetOutcome(Outcome::Blocked));
    w.app.commit_text("Waiting for credentials".into());
    w.app.activate_agent_board(Action::Submit);
    let finish = Request::Finish {
        name: "builder".into(),
        task,
        outcome: Outcome::Blocked,
        result: "Waiting for credentials".into(),
    };
    let mutation = board_request(&w, id, finish.clone());
    assert!(w.app.agent_board_deadline().is_none());
    w.app
        .activate_agent_board(Action::Request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        }));
    w.app.activate_agent_board(Action::Lead("builder".into()));
    assert!(w.idle());
    assert_eq!(
        w.app.state.agent_board.deferred,
        Some(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart
        })
    );
    assert!(
        matches!(w.app.state.toast.current.as_ref(), Some((message, false, _)) if message.contains("Wait for the current"))
    );

    board_reply(
        &mut w,
        id,
        mutation,
        Err("The task changed while you were editing.".into()),
    );
    assert!(w.idle());
    let panel = &w.app.state.agent_board;
    assert!(panel.pending.is_none() && panel.deferred.is_none());
    assert_eq!(panel.snapshot.as_ref(), Some(&initial));
    assert_eq!(
        panel.error.as_deref(),
        Some("The task changed while you were editing.")
    );
    assert_eq!(panel.editor.as_ref().unwrap().session, editor);
    assert_eq!(
        panel.editor.as_ref().unwrap().value(Field::Result),
        "Waiting for credentials"
    );
    assert!(
        matches!(w.app.state.toast.current.as_ref(), Some((message, true, _)) if message.contains("was not sent"))
    );

    let rendered = rendered_board(&w);
    assert!(
        rendered
            .items
            .iter()
            .any(|item| item.label == "The task changed while you were editing.")
    );
    assert!(
        rendered
            .items
            .iter()
            .any(|item| item.label == "Result · Waiting for credentials")
    );

    let due = w.app.agent_board_deadline().unwrap();
    w.app.poll_agent_board(due);
    let refresh = poll_read(&mut w, id);
    board_reply(&mut w, id, refresh, Ok(initial.clone()));
    assert!(w.app.state.agent_board.needs_review);
    assert!(w.app.state.agent_board.error.is_some());
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle());
    w.app.activate_agent_board(Action::CheckBoard);
    let check = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, check, Ok(initial.clone()));
    // A refresh reads the conversation too.
    answer_poll(&mut w, id, initial);
    assert!(w.app.state.agent_board.error.is_none());
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().session,
        editor
    );
    w.app.activate_agent_board(Action::Submit);
    let retry = board_request(&w, id, finish);
    assert_ne!(retry, mutation);
    board_reply(&mut w, id, retry, Ok(Board::default()));
    assert!(w.app.state.agent_board.editor.is_none());
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CheckBoard));
    assert!(
        w.app
            .state
            .agent_board
            .snapshot
            .as_ref()
            .unwrap()
            .tasks
            .is_empty()
    );
    assert!(w.idle());
}

#[test]
fn stale_painted_agent_board_controls_cannot_apply_to_a_new_draft_or_removed_proposal() {
    use daedalus_ui::agent_board::{EditorKind, Field};

    let mut w = Workbench::new();
    let ws = workspace("Snapshot safety");
    let id = ws.id;
    let pane = ws.panes[0].id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Review stale input".into(),
        done_when: "Review recorded".into(),
        artifacts: Vec::new(),
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    let metrics = ViewportMetrics {
        size: (1450, 840).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: vec![proposal.clone()],
            ..Board::default()
        },
    );
    let paint = |w: &mut Workbench, action: Action| {
        let board = w.app.layout_for(metrics).agent_board.unwrap();
        let button = board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action))
            .unwrap()
            .rect;
        w.app.pointer.position = (button.x + 2., button.y + 2.);
        w.app.pointer.painted_agent_board = Some((id, board));
        assert_eq!(w.app.agent_board_action_at(metrics), Some(action));
    };
    w.app.activate_agent_board(Action::TaskDetails(proposal.id));
    paint(&mut w, Action::Reject(proposal.id));
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let refresh = poll_read(&mut w, id);
    let replacement = Task {
        id: uuid::Uuid::new_v4(),
        goal: "Review the new proposal".into(),
        ..proposal
    };
    board_reply(
        &mut w,
        id,
        refresh,
        Ok(Board {
            proposals: vec![replacement.clone()],
            ..Board::default()
        }),
    );
    assert_eq!(w.app.agent_board_action_at(metrics), None);
    w.app
        .activate_agent_board(Action::TaskDetails(replacement.id));
    paint(&mut w, Action::Reject(replacement.id));
    w.app.click_at(metrics);
    w.app.handle_left_mouse_up();
    let reject = board_request(
        &w,
        id,
        Request::Reject {
            task: replacement.id,
        },
    );
    board_reply(&mut w, id, reject, Ok(Board::default()));

    w.app
        .activate_agent_board(Action::Edit(EditorKind::Join(pane)));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    paint(&mut w, Action::Field(Field::Name, session));
    w.app.activate_agent_board(Action::CancelEdit);
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Join(pane)));
    assert_eq!(w.app.agent_board_action_at(metrics), None);
    assert!(w.idle());
}

#[test]
fn unavailable_bridge_releases_the_board_and_disconnect_retires_pending_actions() {
    use daedalus_proto::agent_bus::Reply;

    let mut w = Workbench::new();
    let ws = workspace("Board reconnect");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();

    let bridge = w.app.bridge.take();
    w.app.poll_agent_board(Instant::now());
    assert!(w.app.state.agent_board.pending.is_none());
    assert!(w.app.state.agent_board.active_request.is_none());
    assert!(w.idle());
    w.app.bridge = bridge;

    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let bootstrap = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, bootstrap, Ok(Board::default()));
    load_timeline(&mut w, id, Board::default());
    let claim = Request::Claim {
        name: "builder".into(),
    };
    w.app.activate_agent_board(Action::Request(claim.clone()));
    let pending = board_request(&w, id, claim);
    board_detail(&mut w, id, pending, Reply::Claimed { task: None });
    assert_eq!(
        w.app
            .state
            .agent_board
            .notice
            .as_ref()
            .map(|(message, _)| message.as_str()),
        Some("No standalone task is ready to claim.")
    );
    w.app
        .activate_agent_board(Action::Request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        }));
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::Disconnected);
    let panel = &w.app.state.agent_board;
    assert!(panel.pending.is_none() && panel.deferred.is_none());
    assert!(panel.snapshot.is_none());
    assert!(panel.error.as_deref().unwrap().contains("Reconnect"));
    board_reply(&mut w, id, pending, Ok(Board::default()));
    w.app
        .activate_agent_board(Action::Request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        }));
    assert!(w.idle());

    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.poll_agent_board(Instant::now());
    // The conversation stays loaded across the reconnect, so the poll reads it.
    let recovered = poll_read(&mut w, id);
    assert_ne!(recovered, pending);
    board_reply(&mut w, id, recovered, Ok(Board::default()));
    assert!(w.app.state.agent_board.needs_review);
    assert!(
        w.app
            .state
            .agent_board
            .error
            .as_deref()
            .unwrap()
            .contains("Operation succeeded")
    );
    w.app.activate_agent_board(Action::CheckBoard);
    let check = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, check, Ok(Board::default()));
    answer_poll(&mut w, id, Board::default());
    assert!(w.app.state.agent_board.error.is_none());
    assert!(w.idle());
}

#[test]
fn the_short_scaled_report_form_exposes_every_control_within_its_board() {
    use daedalus_ui::agent_board::{EditorKind, Field, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Scaled report");
    let id = ws.id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Check the workspace".repeat(8),
        done_when: "Checks pass".into(),
        artifacts: vec!["report".into()],
        claimed: true,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    w.app
        .state
        .set_workspaces(vec![ws, workspace("Another workspace")]);
    w.app.state.select_workspace(id);
    show_board(
        &mut w,
        id,
        Board {
            tasks: vec![task.clone()],
            ..Default::default()
        },
    );
    w.app.activate_agent_board(Action::Edit(EditorKind::Finish {
        name: task.to,
        task: task.id,
    }));
    use accesskit::{Role, Toggled};
    use daedalus_proto::agent_bus::Outcome;

    let wide_metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(1100, 800),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let wide_layout = w.app.layout_for(wide_metrics);
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1100.,
        800.,
        1.,
        &mut controls,
        None,
        Some(&wide_layout),
    );
    let (_, group) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::RadioGroup && node.label() == Some("Outcome"))
        .expect("a single accessible Outcome group");
    let radios: Vec<_> = group
        .children()
        .iter()
        .map(|id| {
            tree.nodes
                .iter()
                .find(|(node_id, _)| node_id == id)
                .unwrap()
        })
        .map(|(_, node)| (node.role(), node.label(), node.toggled()))
        .collect();
    assert_eq!(
        radios,
        [
            (Role::RadioButton, Some("Completed"), Some(Toggled::True)),
            (Role::RadioButton, Some("Blocked"), Some(Toggled::False)),
        ]
    );
    w.app
        .focus_agent_board(Action::SetOutcome(Outcome::Completed));
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::ArrowRight), None, false)
    );
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::SetOutcome(Outcome::Blocked))
    );
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().outcome,
        Outcome::Blocked
    );
    assert!(w.idle(), "changing the selection stays in the draft");

    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    let bounds = Rect::new(0., 0., 820., 300.);
    let first = layout(&w.app.state, bounds, 2.);
    assert!(first.drawer_scroll.as_ref().unwrap().scrollbar.is_some());
    assert!(
        first
            .items
            .iter()
            .any(|item| item.action == Some(Action::WorkspacePicker))
    );
    let action_bounds = |layout: &daedalus_ui::agent_board::BoardLayout, action| {
        layout
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action))
            .unwrap()
            .rect
    };
    assert!(
        first.items.iter().any(|item| {
            item.action == Some(Action::Submit) && item.label == "Save task outcome"
        })
    );
    assert!(first.items.iter().any(|item| item.label == "Report result"));
    let submit = action_bounds(&first, Action::Submit);
    let cancel = action_bounds(&first, Action::CancelEdit);
    assert!(cancel.width < submit.width && cancel.right() <= submit.x);
    let footer = first.editor_footer.unwrap();
    assert!(footer.y <= submit.y && footer.y <= cancel.y);
    assert!(footer.bottom() >= submit.bottom() && footer.bottom() <= bounds.bottom());
    let mut reached = Vec::new();
    w.app.focus_agent_board(Action::CancelEdit);
    loop {
        let current = layout(&w.app.state, bounds, 2.);
        let scroll = current.drawer_scroll.as_ref().unwrap();
        assert_eq!(action_bounds(&current, Action::Submit), submit);
        assert_eq!(action_bounds(&current, Action::CancelEdit), cancel);
        assert_eq!(current.editor_footer, Some(footer));
        for item in current.items {
            if !matches!(item.action, Some(Action::Submit | Action::CancelEdit)) {
                assert!(item.visible_rect().bottom() <= footer.y);
            }
            assert!(item.visible_rect().bottom() <= bounds.bottom());
            reached.extend(item.action);
        }
        if scroll.offset >= scroll.max_offset {
            break;
        }
        w.app.state.agent_board.drawer_offset = scroll.offset + scroll.page_step();
    }
    assert!(reached.contains(&Action::Field(Field::Result, session)));
    assert!(reached.contains(&Action::SetOutcome(
        daedalus_proto::agent_bus::Outcome::Blocked
    )));
    assert!(reached.contains(&Action::Submit));
    w.app.state.agent_board.drawer_offset = 0.;
    w.app.activate_agent_board(Action::Submit);
    let invalid = layout(&w.app.state, bounds, 2.);
    assert!(
        invalid
            .items
            .iter()
            .any(|item| item.label.contains("result"))
    );
}

#[test]
fn submitted_standalone_board_editor_pauses_edits_until_failure() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Field};
    use winit::keyboard::{Key, NamedKey};

    let mut w = Workbench::new();
    let ws = workspace("Submitted standalone draft");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = Board {
        mode: ApprovalMode::RequireApproval,
        orchestrator: Some("lead".into()),
        participants: vec![Participant {
            name: "lead".into(),
            pane: daedalus_proto::PaneId::new(),
            online: true,
            client: None,
            model: None,
            nudges: true,
            last_output_at: None,
            role: None,
            auto_approve: false,
            branch: None,
            agent_state: None,
            last_line: None,
        }],
        ..Default::default()
    };
    show_board(&mut w, id, board.clone());
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Dispatch));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    for (field, value) in [
        (Field::To, "lead"),
        (Field::DoneWhen, "Checks pass"),
        (Field::Goal, "Run checks"),
    ] {
        w.app
            .activate_agent_board(Action::SetField(field, session, value.into()));
    }
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, false)
    );
    let UiCommand::AgentBoard {
        request: Request::Dispatch { goal, .. },
        ticket,
        ..
    } = w.command()
    else {
        panic!("expected standalone dispatch");
    };
    assert_eq!(goal, "Run checks");
    w.app.commit_text(" with newer text".into());
    let editor = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(editor.value(Field::Goal), "Run checks");
    w.app.activate_agent_board(Action::SetField(
        Field::Goal,
        session,
        "stale accessibility edit".into(),
    ));
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Goal),
        "Run checks"
    );
    let pending = rendered_board(&w);
    assert!(
        pending
            .items
            .iter()
            .any(|item| item.action == Some(Action::CancelEdit))
    );
    assert!(
        !pending
            .items
            .iter()
            .any(|item| matches!(item.action, Some(Action::Field(..))))
    );

    board_reply(
        &mut w,
        id,
        ticket,
        Err("Could not complete dispatch".into()),
    );
    assert_eq!(
        w.app.state.agent_board.editor.as_ref().unwrap().session,
        session
    );
    w.app.activate_agent_board(Action::SetField(
        Field::Goal,
        session,
        "Retry these checks".into(),
    ));
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Goal),
        "Retry these checks"
    );
    assert!(w.idle());
}

#[test]
fn dispatch_form_uses_shared_bounds_and_editable_accesskit_fields() {
    use accesskit::{Action as AccessAction, ActionData, ActionRequest, Role, TreeId};
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Field};
    let mut w = Workbench::new();
    let workspace = workspace("Dispatch review");
    let id = workspace.id;
    w.app.state.set_workspaces(vec![workspace]);
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let UiCommand::AgentBoard { ticket, .. } = w.command() else {
        panic!("expected board request")
    };
    w.app.receive_agent_board(
        id,
        ticket,
        Ok(Board {
            orchestrator: Some("lead".into()),
            participants: ["lead", "builder"]
                .into_iter()
                .map(|name| Participant {
                    name: name.into(),
                    pane: daedalus_proto::PaneId::new(),
                    online: true,
                    client: None,
                    model: None,
                    nudges: true,
                    last_output_at: None,
                    role: None,
                    auto_approve: false,
                    branch: None,
                    agent_state: None,
                    last_line: None,
                })
                .collect(),
            ..Default::default()
        }),
    );
    let opened = w.app.state.agent_board.snapshot.clone().unwrap();
    load_timeline(&mut w, id, opened);
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Dispatch));
    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(400, 600),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let layout = w.app.layout_for(metrics);
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        400.,
        600.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let recipient = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Recipient · builder"))
        .unwrap();
    assert_eq!(recipient.1.is_expanded(), Some(false));
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("To"))
    );
    let (_, goal) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Goal"))
        .unwrap();
    assert_eq!(goal.role(), Role::MultilineTextInput);
    assert!(goal.is_required());
    assert!(goal.supports_action(AccessAction::SetValue));
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    let field = layout
        .agent_board
        .as_ref()
        .unwrap()
        .items
        .iter()
        .find(|item| item.action == Some(Action::Field(Field::Goal, session)))
        .unwrap()
        .rect;
    assert_eq!(goal.bounds().unwrap().x0, f64::from(field.x));
    let press = |w: &mut Workbench, key| {
        assert!(w.app.agent_board_key(&Key::Named(key), None, false));
    };
    press(&mut w, NamedKey::ArrowDown);
    let picker_layout = w.app.layout_for(metrics);
    let expanded = accessibility::workbench_tree_with_layout(
        &w.app.state,
        400.,
        600.,
        1.,
        &mut controls,
        None,
        Some(&picker_layout),
    );
    let picker = expanded
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Recipient · builder"))
        .unwrap();
    assert_eq!(picker.1.is_expanded(), Some(true));
    let option = expanded
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("lead"))
        .unwrap()
        .0;
    let (_, manual) = expanded
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("To"))
        .unwrap();
    assert!(manual.supports_action(AccessAction::SetValue));

    press(&mut w, NamedKey::ArrowDown);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::SelectParticipant(Field::To, session, "lead".into()))
    );
    press(&mut w, NamedKey::Enter);
    let editor = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(editor.value(Field::To), "lead");
    assert_eq!(editor.open_participant_picker, None);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::ParticipantPicker(Field::To, session))
    );
    let late_option = ActionRequest {
        action: AccessAction::Click,
        data: None,
        target_tree: TreeId::ROOT,
        target_node: option,
    };
    assert!(
        accessibility::agent_board_action(&w.app.state, &w.app.layout_for(metrics), &late_option)
            .is_none()
    );

    press(&mut w, NamedKey::ArrowDown);
    w.app
        .activate_agent_board(Action::SetField(Field::To, session, "builder".into()));
    let online_snapshot = w.app.state.agent_board.snapshot.clone();
    w.app
        .state
        .agent_board
        .snapshot
        .as_mut()
        .unwrap()
        .participants[1]
        .online = false;
    w.app.activate_agent_board(Action::SelectParticipant(
        Field::To,
        session,
        "builder".into(),
    ));
    assert!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .open_participant_picker
            == Some(Field::To)
    );
    press(&mut w, NamedKey::Escape);
    assert!(
        w.app
            .layout_for(metrics)
            .agent_board
            .unwrap()
            .items
            .iter()
            .any(|item| item.label == "Recipient · builder · unavailable")
    );
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::ParticipantPicker(Field::To, session))
    );

    w.app.state.agent_board.snapshot = online_snapshot;

    let submit = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label() == Some("Propose task") && node.supports_action(AccessAction::Click)
        })
        .unwrap()
        .0;
    let submit_request = ActionRequest {
        action: AccessAction::Click,
        data: None,
        target_tree: TreeId::ROOT,
        target_node: submit,
    };
    w.app.activate_agent_board(Action::CancelEdit);
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Dispatch));
    assert!(
        accessibility::agent_board_action(
            &w.app.state,
            &w.app.layout_for(metrics),
            &submit_request
        )
        .is_none()
    );
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        400.,
        600.,
        1.,
        &mut controls,
        None,
        Some(&layout),
    );
    let field_node = |label| {
        let (id, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap();
        assert_eq!(node.role(), Role::MultilineTextInput);
        assert!(node.is_required());
        *id
    };
    let request = ActionRequest {
        action: AccessAction::SetValue,
        data: Some(ActionData::Value("Run checks\r\nCollect logs".into())),
        target_tree: TreeId::ROOT,
        target_node: field_node("Goal"),
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request).unwrap();
    w.app.activate_agent_board(action);
    let request = ActionRequest {
        action: AccessAction::SetValue,
        data: Some(ActionData::Value("Checks pass".into())),
        target_tree: TreeId::ROOT,
        target_node: field_node("Done when"),
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request).unwrap();
    w.app.activate_agent_board(action);
    w.app.modifiers = winit::keyboard::ModifiersState::SHIFT;
    press(&mut w, NamedKey::Enter);
    w.app.modifiers = winit::keyboard::ModifiersState::empty();
    assert!(w.app.agent_board_text("Logs are saved"));
    let &(artifact_node, ref artifacts) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Artifact references, one per line"))
        .unwrap();
    assert_eq!(artifacts.role(), Role::MultilineTextInput);
    assert!(!artifacts.is_required());
    let request = ActionRequest {
        action: AccessAction::SetValue,
        data: Some(ActionData::Value("reports/a,b.txt\r\nnotes.md".into())),
        target_tree: TreeId::ROOT,
        target_node: artifact_node,
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request).unwrap();
    w.app.activate_agent_board(action);
    w.app.modifiers = winit::keyboard::ModifiersState::SHIFT;
    press(&mut w, NamedKey::Enter);
    w.app.modifiers = winit::keyboard::ModifiersState::empty();
    assert!(w.app.agent_board_text("logs/test.txt"));
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, true)
    );
    let editor = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(
        editor.value(Field::Artifacts),
        "reports/a,b.txt\nnotes.md\nlogs/test.txt"
    );
    press(&mut w, NamedKey::Enter);
    assert!(
        matches!(w.command(), UiCommand::AgentBoard { request: Request::Dispatch { from, to, goal, done_when, artifacts }, .. } if from == "lead" && to == "builder" && goal == "Run checks\nCollect logs" && done_when == "Checks pass\nLogs are saved" && artifacts == ["reports/a,b.txt", "notes.md", "logs/test.txt"])
    );
    assert_eq!(
        w.app.state.agent_board.snapshot.as_ref().unwrap().mode,
        ApprovalMode::RequireApproval
    );
}

#[test]
fn rejected_checked_dispatch_preserves_the_draft_until_the_operator_retries() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Field};

    for (before, after) in [
        (ApprovalMode::RequireApproval, ApprovalMode::AutoStart),
        (ApprovalMode::AutoStart, ApprovalMode::RequireApproval),
    ] {
        let mut w = Workbench::new();
        let ws = workspace("Reviewed dispatch policy");
        let id = ws.id;
        w.app.state.set_workspaces(vec![ws]);
        let mut board = Board {
            mode: before,
            orchestrator: Some("lead".into()),
            participants: vec![Participant {
                name: "lead".into(),
                pane: daedalus_proto::PaneId::new(),
                online: true,
                client: None,
                model: None,
                nudges: true,
                last_output_at: None,
                role: None,
                auto_approve: false,
                branch: None,
                agent_state: None,
                last_line: None,
            }],
            ..Default::default()
        };
        show_board(&mut w, id, board.clone());
        w.app
            .activate_agent_board(Action::Edit(EditorKind::Dispatch));
        let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
        for (field, value) in [
            (Field::To, "lead"),
            (Field::Goal, "Review the change"),
            (Field::DoneWhen, "Record the decision"),
            (Field::Artifacts, "review.md"),
        ] {
            w.app
                .activate_agent_board(Action::SetField(field, session, value.into()));
        }
        w.app.activate_agent_board(Action::Submit);
        let UiCommand::AgentBoard {
            ticket,
            request,
            check,
            ..
        } = w.command()
        else {
            panic!("expected the reviewed dispatch");
        };
        assert!(matches!(request, Request::Dispatch { .. }));
        assert_eq!(check.mode, Some(before));

        board_reply(
            &mut w,
            id,
            ticket,
            Err("The approval policy changed. Review the draft and submit again.".into()),
        );
        assert!(w.app.state.agent_board.needs_review);
        w.app.activate_agent_board(Action::Submit);
        assert!(w.idle());

        w.app.activate_agent_board(Action::CheckBoard);
        let refresh = board_request(&w, id, Request::Board);
        board.mode = after;
        board_reply(&mut w, id, refresh, Ok(board.clone()));
        // A refresh reads the conversation too.
        answer_poll(&mut w, id, board);
        let editor = w.app.state.agent_board.editor.as_ref().unwrap();
        assert_eq!(editor.session, session);
        assert_eq!(editor.mode, after);
        assert_eq!(editor.request().unwrap(), request);
        assert!(w.idle());

        w.app.activate_agent_board(Action::Submit);
        let UiCommand::AgentBoard {
            request: retry,
            check,
            ..
        } = w.command()
        else {
            panic!("expected a new reviewed dispatch");
        };
        assert_eq!(retry, request);
        assert_eq!(check.mode, Some(after));
        assert!(w.idle());
    }
}

#[test]
fn agent_board_keyboard_edits_a_join_request_and_escape_returns_terminal_focus() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{EditorKind, Field, is_visible};
    use winit::keyboard::{KeyCode, ModifiersState};

    let mut w = Workbench::new();
    let ws = workspace("Keyboard registration");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    let shortcut = Key::Character("G".into());
    w.app.modifiers = ModifiersState::CONTROL | ModifiersState::SHIFT;
    w.app
        .key_pressed(KeyCode::KeyG.into(), &shortcut, None, false);
    assert!(is_visible(&w.app.state));
    w.app
        .key_pressed(KeyCode::KeyG.into(), &shortcut, None, true);
    assert!(is_visible(&w.app.state));
    w.app.modifiers = ModifiersState::empty();
    w.app.poll_agent_board(Instant::now());
    let opened = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, opened, Ok(Board::default()));
    load_timeline(&mut w, id, Board::default());

    w.app
        .activate_agent_board(Action::Edit(EditorKind::Join(pane)));
    let initial_session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    w.app.commit_text("ignored old draft".into());
    w.app.key_pressed(
        KeyCode::Escape.into(),
        &Key::Named(NamedKey::Escape),
        None,
        false,
    );
    assert!(w.app.state.agent_board.editor.is_none());
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Edit(EditorKind::Join(pane)))
    );
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Join(pane)));
    w.app.activate_agent_board(Action::SetField(
        Field::Name,
        initial_session,
        "stale draft".into(),
    ));
    assert!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Name)
            .is_empty()
    );
    w.app.commit_text("replaced name".into());
    w.app.modifiers = ModifiersState::CONTROL;
    w.app.key_pressed(
        KeyCode::KeyA.into(),
        &Key::Character("a".into()),
        Some("a"),
        false,
    );
    w.app.modifiers = ModifiersState::empty();
    w.app.commit_text("review\n".into());
    w.app.key_pressed(
        KeyCode::KeyP.into(),
        &Key::Character("p".into()),
        Some("p"),
        false,
    );
    w.app.key_pressed(
        KeyCode::Backspace.into(),
        &Key::Named(NamedKey::Backspace),
        None,
        false,
    );
    w.app.key_pressed(
        KeyCode::KeyE.into(),
        &Key::Character("e".into()),
        None,
        false,
    );
    w.app.key_pressed(
        KeyCode::KeyR.into(),
        &Key::Character("r".into()),
        None,
        false,
    );
    w.app.key_pressed(
        KeyCode::Home.into(),
        &Key::Named(NamedKey::Home),
        None,
        false,
    );
    w.app.modifiers = ModifiersState::SHIFT;
    w.app.key_pressed(
        KeyCode::ArrowRight.into(),
        &Key::Named(NamedKey::ArrowRight),
        None,
        false,
    );
    w.app.modifiers = ModifiersState::empty();
    let metrics = ViewportMetrics {
        size: (1200, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1200.,
        900.,
        1.,
        &mut Default::default(),
        None,
        Some(&layout),
    );
    let (_, field) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert_eq!(field.label(), Some("Name"));
    let selection = field.text_selection().unwrap();
    assert_eq!(
        (
            selection.anchor.character_index,
            selection.focus.character_index
        ),
        (0, 1)
    );
    w.app.commit_text("R".into());
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Name),
        "Reviewer"
    );
    w.app.key_pressed(
        KeyCode::Home.into(),
        &Key::Named(NamedKey::Home),
        None,
        false,
    );
    w.app.key_pressed(
        KeyCode::Delete.into(),
        &Key::Named(NamedKey::Delete),
        None,
        false,
    );
    w.app.commit_text("r".into());
    assert_eq!(
        w.app
            .state
            .agent_board
            .editor
            .as_ref()
            .unwrap()
            .value(Field::Name),
        "reviewer"
    );
    w.app.key_pressed(
        KeyCode::Enter.into(),
        &Key::Named(NamedKey::Enter),
        None,
        true,
    );
    assert!(w.idle());
    w.app.key_pressed(
        KeyCode::Enter.into(),
        &Key::Named(NamedKey::Enter),
        None,
        false,
    );
    let joined = board_request(
        &w,
        id,
        Request::Join {
            name: "reviewer".into(),
            pane,
            model: None,
            client: None,
            deliver_brief: true,
        },
    );
    board_reply(
        &mut w,
        id,
        joined,
        Ok(Board {
            participants: vec![Participant {
                name: "reviewer".into(),
                pane,
                online: true,
                client: None,
                model: None,
                nudges: true,
                last_output_at: None,
                role: None,
                auto_approve: false,
                branch: None,
                agent_state: None,
                last_line: None,
            }],
            ..Board::default()
        }),
    );
    assert!(w.app.state.agent_board.editor.is_none());
    // Focus lands on the new agent's card.
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::FilterWork(Some("reviewer".into())))
    );
    w.app.key_pressed(
        KeyCode::Escape.into(),
        &Key::Named(NamedKey::Escape),
        None,
        false,
    );
    assert!(w.app.state.agent_board.focused.is_none());
    w.app.key_pressed(
        KeyCode::KeyX.into(),
        &Key::Character("x".into()),
        Some("x"),
        false,
    );
    assert!(
        matches!(w.command(), UiCommand::SendInput { pane_id, data } if pane_id == pane && data == b"x")
    );
}

#[test]
fn compact_accessible_dispatch_shows_its_validation_error() {
    use accesskit::{Action as AccessAction, ActionRequest, Live, Role, TreeId};
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::EditorKind;

    let mut w = Workbench::new();
    let ws = workspace("Compact dispatch");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            orchestrator: Some("lead".into()),
            participants: ["lead", "builder"]
                .into_iter()
                .map(|name| Participant {
                    name: name.into(),
                    pane: PaneId::new(),
                    online: true,
                    client: None,
                    model: None,
                    nudges: true,
                    last_output_at: None,
                    role: None,
                    auto_approve: false,
                    branch: None,
                    agent_state: None,
                    last_line: None,
                })
                .collect(),
            ..Default::default()
        },
    );
    w.app
        .activate_agent_board(Action::Edit(EditorKind::Dispatch));
    assert!(matches!(
        w.app.state.agent_board.focused,
        Some(Action::ParticipantPicker(_, _))
    ));

    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(820, 300),
        scale_factor: 2.,
        cell: (16., 36.),
    };
    let layout = w.app.layout_for(metrics);
    let mut controls = accessibility::TerminalControls::default();
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        820.,
        300.,
        2.,
        &mut controls,
        None,
        Some(&layout),
    );
    let (submit, _) = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label() == Some("Propose task") && node.supports_action(AccessAction::Click)
        })
        .unwrap();
    let request = ActionRequest {
        action: AccessAction::Click,
        data: None,
        target_tree: TreeId::ROOT,
        target_node: *submit,
    };
    let action = accessibility::agent_board_action(&w.app.state, &layout, &request).unwrap();
    w.app.activate_agent_board(action);
    assert!(w.idle(), "invalid drafts stay local");
    let layout = w.app.layout_for(metrics);
    assert!(
        layout
            .agent_board
            .as_ref()
            .unwrap()
            .items
            .iter()
            .any(|item| item.label == "Enter goal."),
        "the validation error is visible even when Recipient previously held focus"
    );
    let updated = accessibility::workbench_tree_with_layout(
        &w.app.state,
        820.,
        300.,
        2.,
        &mut controls,
        None,
        Some(&layout),
    );
    assert_eq!(updated.focus, *submit);
    let feedback: Vec<_> = updated
        .nodes
        .iter()
        .filter_map(|(_, node)| (node.label() == Some("Enter goal.")).then_some(node))
        .collect();
    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].role(), Role::Alert);
    assert_eq!(feedback[0].live(), Some(Live::Assertive));

    let footer = layout.agent_board.as_ref().unwrap().editor_footer.unwrap();
    let theme = daedalus_ui::theme::Theme::dark();
    let (quads, _) = daedalus_ui::renderer::collect_quads(
        &w.app.state,
        &layout,
        &theme,
        820.,
        300.,
        2.,
        metrics.cell,
    );
    assert!(quads.iter().any(|quad| {
        quad.rect == [footer.x, footer.y, footer.width, 2.]
            && quad.color == theme.border_unfocused.to_array()
    }));
}
