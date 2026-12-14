use super::*;

#[test]
fn approval_policy_save_retires_when_refresh_already_confirms_the_choice() {
    let mut w = Workbench::new();
    let ws = workspace("Approval policy refresh");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    let mode = ApprovalMode::AutoStart;
    w.app
        .activate_agent_board(Action::Popover(Some(Popover::Policy)));
    w.app.activate_agent_board(Action::Mode(mode));
    assert!(rendered_board(&w).items.iter().any(|item| {
        item.label == "Direct dispatch" && item.appearance == Appearance::PendingChoice
    }));
    // A background check is already reading the board when the person saves.
    w.app.state.agent_board.refresh_queued = true;
    w.app.state.agent_board.refresh_at = None;
    w.app.poll_agent_board(std::time::Instant::now());
    let read = board_request(&w, id, Request::Board);
    w.app.activate_agent_board(Action::SaveMode);
    assert!(w.idle());
    board_reply(
        &mut w,
        id,
        read,
        Ok(Board {
            mode,
            ..Board::default()
        }),
    );
    // A refresh reads the conversation too; no policy write follows it.
    answer_poll(
        &mut w,
        id,
        Board {
            mode,
            ..Board::default()
        },
    );
    assert!(w.idle(), "the latest policy already matches the choice");
    assert!(w.app.state.agent_board.approval_draft.is_none());
    assert!(
        !rendered_board(&w)
            .items
            .iter()
            .any(|item| item.action == Some(Action::SaveMode)),
        "the matching policy closes the popover"
    );
    assert_eq!(
        w.app
            .state
            .agent_board
            .notice
            .as_ref()
            .map(|(message, failed)| (message.as_str(), *failed)),
        Some(("Approval mode is already current.", false))
    );
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Popover(Some(Popover::Policy)))
    );
}

#[test]
fn task_drawer_returns_focus_and_announces_successful_approval() {
    use accesskit::{Live, Role};
    use daedalus_ui::agent_board::layout;
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Task review");
    let id = ws.id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Review readiness".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    let mut proposals = (0..20)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            goal: format!("Earlier proposal {index}"),
            ..proposal.clone()
        })
        .collect::<Vec<_>>();
    proposals.push(proposal.clone());
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: proposals.clone(),
            ..Default::default()
        },
    );
    // The last of 21 proposals waits behind Show all.
    w.app.activate_agent_board(Action::ExpandNeedsYou);
    let review = layout(&w.app.state, Rect::new(0., 0., 440., 560.), 1.)
        .work_scroll
        .unwrap()
        .actions
        .into_iter()
        .find(
            |action| matches!(action, Action::Attention(target) if target.opens_task(proposal.id)),
        )
        .unwrap();
    w.app.activate_agent_board(review.clone());
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(w.app.state.agent_board.focused.as_ref(), Some(&review));
    let compact = layout(&w.app.state, Rect::new(0., 0., 440., 560.), 1.);
    assert!(
        compact
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&review))
    );

    w.app.activate_agent_board(review);
    w.app.activate_agent_board(Action::Approve(proposal.id));
    let ticket = board_request(&w, id, Request::Approve { task: proposal.id });
    proposals.pop();
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            proposals,
            tasks: vec![proposal.clone()],
            ..Default::default()
        }),
    );
    assert!(w.app.state.agent_board.details.is_none());
    assert_eq!(w.app.state.agent_board.focused, first_task_approval(&w));
    let layout = w.app.layout_for(ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(440, 560),
        scale_factor: 1.,
        cell: (8., 18.),
    });
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        440.,
        560.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Status
                && node.live() == Some(Live::Polite)
                && node.label() == Some("Task approved."))
    );
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus
            && node.label() == Some("Review task")
            && node
                .description()
                .is_some_and(|text| text.starts_with("Earlier proposal 0. From lead → builder"))
    }));

    w.app.activate_agent_board(Action::TaskDetails(proposal.id));
    w.app.activate_agent_board(Action::CheckBoard);
    let refresh = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, refresh, Ok(Board::default()));
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CheckBoard));
}

#[test]
fn agent_board_approves_the_visible_proposal_and_ignores_retired_replies() {
    let mut workbench = Workbench::new();
    let ws = workspace("Agent review");
    let id = ws.id;
    workbench.app.state.set_workspaces(vec![ws]);
    workbench.app.state.agent_board.supported = true;
    workbench.app.open_agent_board();
    workbench
        .app
        .commit_text("Don’t send this to the terminal".into());
    assert!(workbench.idle());
    workbench.app.poll_agent_board(Instant::now());
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::Board,
        ..
    } = workbench.command()
    else {
        panic!("opening the board must read its snapshot");
    };
    assert_eq!(workspace_id, id);

    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Check the workspace".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    workbench.app.receive_agent_board(
        id,
        ticket,
        Ok(Board {
            orchestrator: Some("lead".into()),
            proposals: vec![task.clone()],
            ..Default::default()
        }),
    );
    let opened = workbench.app.state.agent_board.snapshot.clone().unwrap();
    load_timeline(&mut workbench, id, opened);

    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(1450, 840),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let layout = workbench.app.layout_for(metrics);
    assert!(
        layout.panes.is_empty(),
        "the Agent Board replaces the terminal destination even at desktop widths"
    );
    let board = layout.agent_board.unwrap();
    // Needs you offers Approve task beside Review task; nothing else approves it.
    assert_eq!(
        board
            .items
            .iter()
            .filter(|item| item.action == Some(Action::Approve(task.id)))
            .map(|item| board.region_of(item))
            .collect::<Vec<_>>(),
        [daedalus_ui::agent_board::Region::NeedsYou]
    );
    let task_card = board
        .items
        .iter()
        .find(|item| matches!(&item.action, Some(Action::Attention(target)) if target.opens_task(task.id)))
        .unwrap();
    workbench
        .app
        .activate_agent_board(task_card.action.clone().unwrap());
    let board = workbench.app.layout_for(metrics).agent_board.unwrap();
    assert!(
        board
            .items
            .iter()
            .any(|item| item.label.contains("Checks pass"))
    );
    let approve = board
        .items
        .iter()
        .find(|item| {
            item.action == Some(Action::Approve(task.id))
                && board.region_of(item) == daedalus_ui::agent_board::Region::Drawer
        })
        .unwrap()
        .rect;
    let theme = daedalus_ui::theme::Theme::dark();
    let collect_quads = |app: &DaedalusApp| {
        daedalus_ui::renderer::collect_quads(
            &app.state,
            &app.layout_for(metrics),
            &theme,
            1450.,
            840.,
            1.,
            metrics.cell,
        )
        .0
    };
    let idle = collect_quads(&workbench.app);
    // Approve task is a framed primary button: a click anywhere in its frame approves.
    workbench
        .app
        .move_pointer(approve.right() - 2., approve.y + 2., Some(metrics));
    workbench.app.leave_pointer();

    workbench.app.focus_agent_board(Action::Approve(task.id));
    let focused = collect_quads(&workbench.app);
    let added = focused
        .iter()
        .filter(|quad| approve.contains(quad.rect[0], quad.rect[1]) && !idle.contains(quad))
        .collect::<Vec<_>>();
    // Focus adds one 2 px ring in the primary text colour around the approval control.
    assert_eq!(added.len(), 1, "focus adds one ring: {added:?}");
    let [x, y, width, height] = added[0].rect;
    assert_eq!(added[0].color, theme.text_primary.to_array());
    assert!(x >= approve.x && y >= approve.y);
    assert!(y + height <= approve.bottom() && x + width <= approve.right());

    workbench.app.pointer.painted_agent_board = Some((id, board));
    workbench.app.click_at(metrics);

    let UiCommand::AgentBoard {
        ticket: mutation,
        request: Request::Approve { task: target },
        ..
    } = workbench.command()
    else {
        panic!("clicking Approve must approve the presented proposal");
    };
    assert_eq!(target, task.id);

    workbench
        .app
        .activate_agent_board(Action::Request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        }));
    assert!(workbench.idle());
    workbench
        .app
        .receive_agent_board(id, ticket, Ok(Board::default()));
    assert_eq!(workbench.app.state.agent_board.pending, Some(mutation));
    assert_eq!(
        workbench
            .app
            .state
            .agent_board
            .snapshot
            .as_ref()
            .unwrap()
            .proposals
            .len(),
        1
    );
    workbench.app.receive_agent_board(
        id,
        mutation,
        Ok(Board {
            tasks: vec![task],
            ..Default::default()
        }),
    );
    assert!(
        workbench
            .app
            .state
            .agent_board
            .snapshot
            .as_ref()
            .unwrap()
            .proposals
            .is_empty()
    );

    assert!(matches!(
        workbench.command(),
        UiCommand::AgentBoard {
            request: Request::SetApprovalMode {
                mode: ApprovalMode::AutoStart
            },
            ..
        }
    ));
}

#[test]
fn approval_policy_is_reviewed_before_desktop_saves_it() {
    let mut w = Workbench::new();
    let ws = workspace("Approval policy");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    let save_action = |w: &Workbench| {
        rendered_board(w)
            .items
            .into_iter()
            .find(|item| item.label == "Save approval mode")
            .and_then(|item| item.action)
    };
    // The policy lives in a popover under the header chip.
    assert_eq!(save_action(&w), None, "the popover starts closed");
    w.app
        .activate_agent_board(Action::Popover(Some(Popover::Policy)));
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Mode(ApprovalMode::RequireApproval))
    );
    w.app
        .activate_agent_board(Action::Mode(ApprovalMode::RequireApproval));
    assert!(w.idle());
    w.app
        .activate_agent_board(Action::Mode(ApprovalMode::AutoStart));
    assert!(w.idle(), "choosing a mode must not write it");
    let board = rendered_board(&w);
    let popover = board.popover.expect("the policy popover is drawn");
    for item in &board.items {
        if matches!(item.action, Some(Action::Mode(_) | Action::SaveMode)) {
            assert!(popover.contains(item.rect.x + 0.5, item.rect.y + 0.5));
            assert!(item.rect.right() <= popover.right());
        }
    }
    let save = save_action(&w).unwrap();
    assert_eq!(
        w.app.state.agent_board.snapshot.as_ref().unwrap().mode,
        ApprovalMode::RequireApproval
    );
    w.app.state.agent_board.refresh_queued = true;
    w.app.state.agent_board.refresh_at = None;
    w.app.poll_agent_board(std::time::Instant::now());
    let read = board_request(&w, id, Request::Board);
    w.app.activate_agent_board(save);
    assert!(w.idle(), "the reviewed write waits for the current read");
    board_reply(&mut w, id, read, Ok(Board::default()));
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::SetApprovalMode { mode },
        check,
        ..
    } = w.command()
    else {
        panic!("Save approval mode must send the chosen policy");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(mode, ApprovalMode::AutoStart);
    assert_eq!(check.mode, Some(ApprovalMode::RequireApproval));
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            mode,
            ..Board::default()
        }),
    );
    assert_eq!(save_action(&w), None, "a saved policy closes its popover");
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Popover(Some(Popover::Policy)))
    );
    assert_eq!(
        w.app
            .state
            .agent_board
            .notice
            .as_ref()
            .map(|(message, _)| message.as_str()),
        Some("Approval mode updated.")
    );
}

#[test]
fn late_approval_keeps_a_new_task_detail_open() {
    use daedalus_proto::agent_bus::Reply;
    use daedalus_ui::agent_board::Details;

    let mut w = Workbench::new();
    let ws = workspace("Concurrent review");
    let id = ws.id;
    let first = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "First proposal".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    let second = Task {
        id: uuid::Uuid::new_v4(),
        goal: "Second proposal".into(),
        ..first.clone()
    };
    let board = Board {
        proposals: vec![first.clone(), second.clone()],
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, board);
    w.app.activate_agent_board(Action::TaskDetails(first.id));
    w.app.activate_agent_board(Action::Approve(first.id));
    let ticket = board_request(&w, id, Request::Approve { task: first.id });
    w.app.activate_agent_board(Action::TaskDetails(second.id));
    board_detail(
        &mut w,
        id,
        ticket,
        Reply::Dispatched {
            task: first.clone(),
        },
    );
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            proposals: vec![second.clone()],
            tasks: vec![first],
            ..Default::default()
        }),
    );
    assert_eq!(
        w.app.state.agent_board.details,
        Some(Details::Task(second.id))
    );
}

#[test]
fn keyboard_focus_recovers_when_the_last_approval_disappears() {
    use winit::keyboard::{Key, NamedKey};

    let mut w = Workbench::new();
    let ws = workspace("Approval count focus");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: vec![Task {
                id: uuid::Uuid::new_v4(),
                from: "lead".into(),
                to: "reviewer".into(),
                goal: "Review readiness".into(),
                done_when: "Checks pass".into(),
                artifacts: vec![],
                claimed: false,
                claimed_at_ms: None,
                created_at_ms: 0,
            }],
            ..Default::default()
        },
    );
    let review = rendered_board(&w)
        .items
        .iter()
        .find(|item| item.label == "Review task")
        .and_then(|item| item.action.clone())
        .expect("the proposal waits in Needs you");
    w.app.focus_agent_board(review);
    w.app.activate_agent_board(Action::CheckBoard);
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(Board::default()));

    assert_eq!(w.app.state.agent_board.focused, Some(Action::CheckBoard));
    w.app
        .agent_board_key(&Key::Named(NamedKey::Enter), None, false);
    assert!(daedalus_ui::agent_board::is_visible(&w.app.state));
}

#[test]
fn managed_board_refreshes_after_a_stale_approval_without_approving_a_new_revision() {
    use daedalus_proto::actions_v2::ActionRequest;
    use daedalus_proto::agent_plan::{self, Command, PlanStatus, TaskStatus};
    use daedalus_ui::agent_board::{PlanAction, PlanView};

    let mut w = Workbench::new();
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let plan_id = plan.id;
    let id = start_managed_board(
        &mut w,
        workspace("Plan approval"),
        agent_plan::Board {
            active: Some(plan.clone()),
            ..Default::default()
        },
    );
    w.app
        .activate_agent_board(Action::Plan(PlanAction::Open(PlanView::Plan(plan_id))));

    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(500, 780),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let rendered = w.app.layout_for(metrics).agent_board.unwrap();
    let approval = Action::Plan(PlanAction::Approve {
        plan_id,
        revision: 2,
    });
    let control = rendered
        .items
        .iter()
        .find(|item| item.action.as_ref() == Some(&approval))
        .unwrap()
        .rect;
    assert!(rendered.bounds.contains(control.x, control.y));
    w.app.pointer.painted_agent_board = Some((id, rendered));
    w.app.pointer.position = (control.x + 2., control.y + 2.);
    w.app.click_at(metrics);
    let UiCommand::AgentPlan {
        ticket,
        request:
            ActionRequest::AgentPlanApply {
                workspace_id,
                command:
                    Command::Approve {
                        plan_id: approved,
                        revision: 2,
                    },
            },
        ..
    } = w.command()
    else {
        panic!("approval must name the rendered proposal revision");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(approved, plan_id);
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket,
        result: Box::new(Err("Revision changed to 3.".into())),
    });
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    let UiCommand::AgentPlan {
        ticket: refresh,
        request: ActionRequest::AgentPlanGet { workspace_id },
        ..
    } = w.command()
    else {
        panic!("a stale approval must refresh the proposal");
    };
    assert_eq!(workspace_id, id);
    plan.revision = 3;
    w.app.handle_daemon_event(UiEvent::AgentPlan {
        workspace_id: id,
        ticket: refresh,
        result: Box::new(Ok(agent_plan::Board {
            active: Some(plan),
            ..Default::default()
        })),
    });

    assert!(rendered_board(&w).items.iter().any(|item| {
        item.action
            == Some(Action::Plan(PlanAction::Approve {
                plan_id,
                revision: 3,
            }))
    }));
    assert_eq!(w.app.agent_board_action_at(metrics), None);
    w.app.activate_agent_board(approval);
    assert!(
        w.idle(),
        "an old keyboard or accessibility action cannot approve revision 3"
    );
    w.app.focus_agent_board(Action::Plan(PlanAction::Approve {
        plan_id,
        revision: 3,
    }));
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, false)
    );
    assert!(matches!(
        w.command(),
        UiCommand::AgentPlan {
            request: ActionRequest::AgentPlanApply {
                workspace_id,
                command: Command::Approve { plan_id: approved, revision: 3 },
            },
            ..
        } if workspace_id == id && approved == plan_id
    ));
}

#[test]
fn inbox_rechecks_the_exact_plan_revision_before_review() {
    use daedalus_proto::actions_v2::ActionRequest;
    use daedalus_proto::agent_plan::{self, PlanStatus, TaskStatus};
    use daedalus_ui::agent_board::PlanView;
    let mut w = Workbench::new();
    let ws = workspace("Review");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    w.app.state.agent_board.plans_supported = true;
    let mut plan = managed_plan(
        PlanStatus::AwaitingApproval,
        TaskStatus::WaitingOnPrerequisites,
    );
    let deliver = |w: &mut Workbench, plan: agent_plan::Plan| {
        let ticket = board_request(w, id, Request::Board);
        let UiCommand::AgentPlan {
            ticket: plan_ticket,
            request: ActionRequest::AgentPlanGet { workspace_id },
            ..
        } = w.command()
        else {
            panic!("inbox reads never submit a plan")
        };
        assert_eq!(workspace_id, id);
        w.app.handle_daemon_event(UiEvent::AgentPlan {
            workspace_id,
            ticket: plan_ticket,
            result: Box::new(Ok(agent_plan::Board {
                active: Some(plan),
                ..Default::default()
            })),
        });
        board_reply(w, id, ticket, Ok(Board::default()));
    };
    w.app.handle_ui_action(UiAction::OpenInbox);
    deliver(&mut w, plan.clone());
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    plan.revision += 1;
    deliver(&mut w, plan.clone());
    assert!(w.app.state.action_palette.inbox);
    assert!(w.app.state.agent_board.plans.view.is_none());
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::ActionPaletteDown);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    deliver(&mut w, plan.clone());
    assert_eq!(
        w.app.state.agent_board.plans.view,
        Some(PlanView::Plan(plan.id))
    );
    assert!(w.idle());
}

#[test]
fn inbox_does_not_read_through_an_editor_and_keeps_older_results_after_poll() {
    use daedalus_proto::agent_bus::{Event, EventKind, Outcome};
    use daedalus_ui::agent_board::{Drawer, Editor, EditorKind, result_event};
    let mut w = Workbench::new();
    let ws = workspace("Review");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    let recent = (1..=65)
        .map(|sequence| Event {
            sequence,
            at_ms: 0,
            kind: EventKind::TaskFinished {
                name: "reviewer".into(),
                task: uuid::Uuid::new_v4(),
                outcome: Outcome::Completed,
                result: format!("Result {sequence}"),
            },
        })
        .collect();
    let mut history = Board {
        recent,
        ..Default::default()
    };
    w.app.state.agent_board.editor = Some(Editor::new(EditorKind::Dispatch, &history));
    w.app.handle_ui_action(UiAction::OpenInbox);
    let deliver = |w: &mut Workbench, history: &Board| {
        let ticket = board_request(w, id, Request::Board);
        board_reply(w, id, ticket, Ok(history.clone()));
    };
    deliver(&mut w, &history);
    w.app.handle_ui_action(UiAction::ActionPaletteUp);
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    deliver(&mut w, &history);
    assert_eq!(
        w.app.state.agent_board.drawer(),
        Some(Drawer::Edit(EditorKind::Dispatch))
    );
    assert!(w.app.state.action_palette.inbox);
    assert_eq!(w.app.state.inbox.commands("Completed").len(), 65);
    w.app.state.agent_board.editor = None;
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    deliver(&mut w, &history);
    assert_eq!(w.app.state.agent_board.drawer(), Some(Drawer::Result(1)));
    assert_eq!(w.app.state.inbox.commands("Completed").len(), 64);
    history.recent.remove(0);
    w.app.poll_agent_board(Instant::now());
    answer_poll(&mut w, id, history);
    assert_eq!(w.app.state.agent_board.drawer(), Some(Drawer::Result(1)));
    assert!(result_event(&w.app.state.agent_board, 1).is_some());
}
