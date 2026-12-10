use super::*;

#[test]
fn a_confirmed_offline_cancellation_keeps_the_redispatch_draft_after_a_failed_refresh() {
    use daedalus_proto::agent_bus::{Participant, Reply};
    use daedalus_ui::agent_board::{Field, Stage};

    let mut w = Workbench::new();
    let ws = workspace("Offline recovery");
    let id = ws.id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Check the workspace".into(),
        done_when: "Checks pass".into(),
        artifacts: vec!["report".into()],
        claimed: true,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    let board = Board {
        tasks: vec![task.clone()],
        participants: vec![
            Participant {
                name: "lead".into(),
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
            },
            Participant {
                name: "builder".into(),
                pane: PaneId::new(),
                online: false,
                client: None,
                model: None,
                nudges: true,
                last_output_at: None,
                role: None,
                auto_approve: false,
                branch: None,
                agent_state: None,
                last_line: None,
            },
        ],
        orchestrator: Some("lead".into()),
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, board);
    w.app.activate_agent_board(Action::TaskDetails(task.id));
    w.app.activate_agent_board(Action::ConfirmCancel {
        task: task.id,
        redispatch: true,
    });
    w.app.activate_agent_board(Action::CancelTask {
        task: task.id,
        redispatch: true,
    });
    let UiCommand::AgentBoard {
        ticket,
        request,
        check,
        ..
    } = w.command()
    else {
        panic!("cancellation must use the current workspace board");
    };
    assert_eq!(
        request,
        Request::Cancel {
            from: "lead".into(),
            task: task.id
        }
    );
    assert_eq!(check.cancel_stage, Some(Stage::Claimed));
    board_detail(
        &mut w,
        id,
        ticket,
        Reply::Updated {
            sequence: 5,
            joined_as: None,
            brief: None,
        },
    );
    board_reply(&mut w, id, ticket, Err("Refresh failed".into()));
    let panel = &w.app.state.agent_board;
    assert!(
        panel
            .error
            .as_deref()
            .unwrap()
            .contains("Operation succeeded")
    );
    let draft = panel.editor.as_ref().unwrap();
    assert_eq!(draft.value(Field::Goal), task.goal);
    assert_eq!(draft.value(Field::DoneWhen), task.done_when);
    assert_eq!(draft.value(Field::Artifacts), "report");
    assert!(draft.value(Field::To).is_empty());
    w.app.activate_agent_board(Action::Submit);
    assert!(w.idle());
}

#[test]
fn agent_board_keeps_the_selected_task_beside_its_inspector_on_wide_windows() {
    use daedalus_ui::agent_board::{Appearance, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Inspector layout");
    let id = ws.id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Review the readiness probe".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: vec![proposal.clone()],
            ..Default::default()
        },
    );
    let review = w.app.state.agent_board.first_task_approval().unwrap();
    w.app.activate_agent_board(review.clone());

    let board = layout(&w.app.state, Rect::new(0., 0., 1800., 760.), 1.);
    let by_action = |action| {
        board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action))
            .unwrap()
            .rect
    };
    let back = by_action(Action::Toggle);
    let task = by_action(review.clone());
    let approve = by_action(Action::Approve(proposal.id));
    assert!(back.width <= 160., "the back action should fit its label");
    assert!(
        task.right() < approve.x,
        "leave room between task list and inspector"
    );
    assert!(
        approve.right() < 1300.,
        "keep the inspector within reading distance"
    );
    let title = board
        .items
        .iter()
        .find(|item| item.label == proposal.goal && item.appearance == Appearance::Section)
        .expect("the inspector is titled with the task's goal");
    assert_eq!(title.rect.y, by_action(Action::CloseDetails).y);
    assert!(!board.items.iter().any(|item| item.label == "Task details"));

    let narrow = layout(&w.app.state, Rect::new(0., 0., 440., 760.), 1.);
    assert!(
        narrow
            .items
            .iter()
            .any(|item| item.action == Some(Action::Approve(proposal.id)))
    );
    assert!(
        !narrow
            .items
            .iter()
            .any(|item| item.action == Some(review.clone()))
    );
}

#[test]
fn compact_task_inspector_keeps_board_controls_and_can_switch_sections() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{Appearance, EditorKind, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Compact inspection");
    let id = ws.id;
    let lead = ws.panes[0].id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "reviewer".into(),
        goal: "Review deployment".into(),
        done_when: "Check each deployment note in the release log. ".repeat(35),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            orchestrator: Some("lead".into()),
            participants: vec![Participant {
                name: "lead".into(),
                pane: lead,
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
            proposals: vec![task.clone()],
            ..Default::default()
        },
    );
    w.app.activate_agent_board(Action::TaskDetails(task.id));

    for height in [480., 218.] {
        let board = layout(&w.app.state, Rect::new(0., 0., 376., height), 1.);
        let inspector = board.drawer().unwrap();
        let scroll = board.drawer_scroll.as_ref().unwrap();
        assert!(scroll.viewport.height >= 32.);
        assert!(scroll.scrollbar.is_some());
        let refresh = board
            .items
            .iter()
            .find(|item| item.action == Some(Action::CheckBoard))
            .expect("compact board keeps Refresh available");
        assert!(refresh.rect.width <= 44., "the icon uses a compact button");
        for header in [Action::CheckBoard, Action::Toggle] {
            let item = board
                .items
                .iter()
                .find(|item| item.action == Some(header.clone()))
                .expect("the header stays reachable from task details");
            assert!(item.visible_rect().bottom() <= inspector.y);
            assert_ne!(item.appearance, Appearance::Selected);
        }
        // The compact drawer covers the goal and action rows; closing it brings them back.
        let dispatch = Action::Edit(EditorKind::Dispatch);
        assert!(
            !board
                .items
                .iter()
                .any(|item| item.action == Some(dispatch.clone()))
        );
        assert!(
            board
                .items
                .iter()
                .any(|item| item.action == Some(Action::CloseDetails))
        );
        assert!(
            !board
                .items
                .iter()
                .any(|item| item.action == Some(Action::TaskDetails(task.id)))
        );
    }

    let metrics = ViewportMetrics {
        size: (376, 480).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let refresh = w
        .app
        .layout_for(metrics)
        .agent_board
        .unwrap()
        .items
        .into_iter()
        .find(|item| item.action == Some(Action::CheckBoard))
        .unwrap();
    w.app
        .move_pointer(refresh.rect.x + 10., refresh.rect.y + 10., Some(metrics));
    assert_eq!(
        w.app.state.agent_board.hovered_action,
        Some(Action::CheckBoard)
    );
    w.app.leave_pointer();
    assert_eq!(w.app.state.agent_board.hovered_action, None);
    let has_refresh_tooltip = |app: &DaedalusApp| {
        daedalus_ui::renderer::collect_quads(
            &app.state,
            &app.layout_for(metrics),
            &daedalus_ui::theme::Theme::dark(),
            376.,
            480.,
            1.,
            metrics.cell,
        )
        .0
        .iter()
        .any(|quad| {
            quad.rect[1] == refresh.rect.bottom() + 2.
                && quad.rect[2] > refresh.rect.width
                && quad.rect[3] == 25.
        })
    };
    assert!(!has_refresh_tooltip(&w.app));
    w.app.focus_agent_board(Action::CheckBoard);
    assert!(
        has_refresh_tooltip(&w.app),
        "keyboard focus shows the icon's label"
    );

    w.app.focus_agent_board(Action::CloseDetails);
    assert!(
        !has_refresh_tooltip(&w.app),
        "moving focus dismisses the label"
    );
    w.app.activate_agent_board(Action::CloseDetails);
    assert!(w.app.state.agent_board.details.is_none());
    // The task is a proposal, so closing the drawer returns focus to its decision card in
    // Needs you, which is on screen.
    let board = layout(&w.app.state, Rect::new(0., 0., 376., 480.), 1.);
    assert!(board.drawer().is_none());
    let card = board
        .items
        .iter()
        .find(|item| item.action.is_some() && item.action == w.app.state.agent_board.focused)
        .expect("the focused control is on screen");
    assert!(matches!(card.action, Some(Action::Attention(_))));
    assert_eq!(
        board.region_of(card),
        daedalus_ui::agent_board::Region::NeedsYou
    );
    assert!(
        board
            .items
            .iter()
            .any(|item| item.action == Some(Action::Edit(EditorKind::Dispatch)))
    );
    assert!(
        board
            .items
            .iter()
            .any(|item| matches!(item.action, Some(Action::Mode(_))))
    );
}

#[test]
fn agent_board_accessibility_has_distinct_scrollbars_for_the_list_and_inspector() {
    use accesskit::{Action as AccessAction, ActionData, ActionRequest, Role, TreeId};

    let mut w = Workbench::new();
    let ws = workspace("Board scrolling");
    let id = ws.id;
    let proposals: Vec<_> = (0..30)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "reviewer".into(),
            goal: format!("Check report {index}"),
            done_when: "Check each deployment note in the release log. ".repeat(35),
            artifacts: vec!["tests/report.txt".into()],
            claimed: false,
            claimed_at_ms: None,
            created_at_ms: 0,
        })
        .collect();
    let first = proposals[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals,
            ..Default::default()
        },
    );
    let metrics = ViewportMetrics {
        // Wide enough beside the sidebar for Needs you to stay beside the drawer.
        size: (1800, 360).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    w.app.activate_agent_board(Action::TaskDetails(first));
    let tree = |app: &mut DaedalusApp, layout: &daedalus_ui::layout::WorkspaceLayout| {
        accessibility::workbench_tree_with_layout(
            &app.state,
            1800.,
            360.,
            1.,
            &mut app.terminal_controls,
            None,
            Some(layout),
        )
    };
    let layout = w.app.layout_for(metrics);
    let initial = tree(&mut w.app, &layout);
    let scroll = |label| {
        let (id, node) = initial
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::ScrollBar && node.label() == Some(label))
            .unwrap_or_else(|| panic!("missing scrollbar for {label}"));
        assert!(node.supports_action(AccessAction::SetValue));
        assert_eq!(node.numeric_value(), Some(0.));
        assert_eq!(node.max_numeric_value(), Some(100.));
        ActionRequest {
            action: AccessAction::SetValue,
            data: Some(ActionData::NumericValue(100.)),
            target_tree: TreeId::ROOT,
            target_node: *id,
        }
    };
    let list_request = scroll("Agent Board needs you");
    let details_request = scroll("Agent Board details");
    let contains = |tree: &accesskit::TreeUpdate, label| {
        tree.nodes
            .iter()
            .any(|(_, node)| node.label() == Some(label))
    };
    assert!(!contains(&initial, "Check report 29"));
    // The decision is pinned below the brief, so it is reachable before any scrolling.
    assert!(contains(&initial, "Approve task"));
    assert!(
        w.app
            .handle_agent_board_accessibility(&layout, &details_request)
    );
    let layout = w.app.layout_for(metrics);
    let details_end = tree(&mut w.app, &layout);
    assert!(contains(&details_end, "Approve task"));
    assert!(!contains(&details_end, "Check report 29"));
    assert!(
        w.app
            .handle_agent_board_accessibility(&layout, &list_request)
    );
    let layout = w.app.layout_for(metrics);
    let list_end = tree(&mut w.app, &layout);
    assert!(contains(&list_end, "Check report 29"));
    assert!(contains(&list_end, "Approve task"));
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CloseDetails));
    let task_node = list_end
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label() == Some("Review task")
                && node.description() == Some("Check report 29. To reviewer · Awaiting approval")
        })
        .unwrap()
        .0;
    let focus_request = ActionRequest {
        action: AccessAction::Focus,
        data: None,
        target_tree: TreeId::ROOT,
        target_node: task_node,
    };
    assert!(
        w.app
            .handle_agent_board_accessibility(&layout, &focus_request)
    );
    let layout = w.app.layout_for(metrics);
    let list_start = ActionRequest {
        data: Some(ActionData::NumericValue(0.)),
        ..list_request
    };
    assert!(w.app.handle_agent_board_accessibility(&layout, &list_start));
    assert_eq!(w.app.state.agent_board.focused, Some(Action::Toggle));
    w.app.activate_agent_board(Action::CloseDetails);
    let layout = w.app.layout_for(metrics);
    assert!(
        !w.app
            .handle_agent_board_accessibility(&layout, &details_request)
    );
}

#[test]
fn task_inspector_scrolls_long_briefs_and_keeps_back_visible() {
    use daedalus_ui::agent_board::Appearance;
    use winit::event::MouseScrollDelta;
    let mut w = Workbench::new();
    let ws = workspace("Long task brief");
    let id = ws.id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "reviewer".into(),
        goal: "Review the deployment notes".into(),
        done_when: "Check each deployment note in the release log. ".repeat(35),
        artifacts: vec!["tests/report.txt".into()],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: vec![proposal.clone()],
            ..Default::default()
        },
    );
    for width in [440, 1200] {
        let metrics = ViewportMetrics {
            size: (width, 360).into(),
            scale_factor: 1.,
            cell: (8., 18.),
        };
        w.app.activate_agent_board(Action::TaskDetails(proposal.id));
        let top = w.app.layout_for(metrics).agent_board.unwrap();
        let back = |board: &daedalus_ui::agent_board::BoardLayout| {
            board
                .items
                .iter()
                .find(|item| item.action == Some(Action::CloseDetails))
                .unwrap()
                .rect
        };
        let scroll = top.drawer_scroll.as_ref().unwrap();
        assert!(scroll.max_offset > 0. && scroll.scrollbar.is_some());
        assert_eq!(scroll.offset, 0.);
        let prose = top
            .items
            .iter()
            .filter(|item| item.appearance == Appearance::BriefLine)
            .flat_map(|item| item.label.split_whitespace())
            .collect::<Vec<_>>();
        assert!(prose.contains(&"deployment"));
        assert!(
            prose.iter().all(|word| [
                "Goal",
                "Done",
                "when",
                "·",
                "Review",
                "the",
                "deployment",
                "notes",
                "Check",
                "each",
                "note",
                "in",
                "release",
                "log."
            ]
            .contains(word)),
            "{prose:?}"
        );
        if width == 440 {
            assert!(
                !top.items
                    .iter()
                    .any(|item| matches!(item.label.as_str(), "Previous" | "Next"))
            );
        }
        // A header control holds focus, so the keys scroll the open drawer.
        let tab = Action::CheckBoard;
        w.app.focus_agent_board(tab.clone());
        // Beside the sidebar, neither board leaves the work room next to the drawer.
        assert!(top.work_scroll.is_none());
        assert!(w.app.scroll_agent_board_by_key(&top, &tab, NamedKey::End));
        let end = w.app.layout_for(metrics).agent_board.unwrap();
        assert_eq!(
            end.drawer_scroll.as_ref().unwrap().offset,
            scroll.max_offset
        );
        assert_eq!(w.app.state.agent_board.focused, Some(tab.clone()));
        assert!(w.app.scroll_agent_board_by_key(&end, &tab, NamedKey::Home));
        w.app.focus_agent_board(Action::CloseDetails);
        w.app.pointer.position = (scroll.viewport.x + 10., scroll.viewport.y + 10.);
        w.app.scroll_at(
            Some(metrics),
            MouseScrollDelta::PixelDelta((0., -6.).into()),
        );
        let partially_scrolled = w.app.layout_for(metrics).agent_board.unwrap();
        assert_eq!(
            partially_scrolled.drawer_scroll.as_ref().unwrap().offset,
            6.
        );
        assert_eq!(
            partially_scrolled
                .work_scroll
                .as_ref()
                .map(|scroll| scroll.offset),
            top.work_scroll.as_ref().map(|scroll| scroll.offset),
        );
        assert_eq!(back(&partially_scrolled), back(&top));
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., -1000.));
        let bottom = w.app.layout_for(metrics).agent_board.unwrap();
        let scrolled = bottom.drawer_scroll.as_ref().unwrap();
        assert_eq!(scrolled.offset, scrolled.max_offset);
        assert_eq!(
            bottom.work_scroll.as_ref().map(|scroll| scroll.offset),
            top.work_scroll.as_ref().map(|scroll| scroll.offset),
            "scrolling the inspector leaves the task list in place"
        );
        assert_eq!(back(&top), back(&bottom));
        assert_eq!(w.app.state.agent_board.focused, Some(Action::CloseDetails));
        assert!(
            bottom
                .items
                .iter()
                .any(|item| item.action == Some(Action::Approve(proposal.id)))
        );
        let (track, thumb) = scrolled.scrollbar.unwrap();
        let x = thumb.x + thumb.width / 2.;
        w.app.pointer.position = (x, thumb.y + thumb.height / 2.);
        w.app.click_at(metrics);
        w.app.move_pointer(x, track.y + 1., Some(metrics));
        w.app.handle_left_mouse_up();
        let dragged = w.app.layout_for(metrics).agent_board.unwrap();
        assert_eq!(dragged.drawer_scroll.unwrap().offset, 0.);
        w.app.focus_agent_board(Action::Approve(proposal.id));
        let focused = w.app.layout_for(metrics).agent_board.unwrap();
        assert!(
            focused
                .items
                .iter()
                .any(|item| item.action == Some(Action::Approve(proposal.id)))
        );
        w.app.activate_agent_board(Action::CloseDetails);
        // A proposal has no Work row, so focus returns to its decision card in Needs you.
        let focused = w.app.state.agent_board.focused.clone();
        assert!(matches!(focused, Some(Action::Attention(_))), "{focused:?}");
        let closed = w.app.layout_for(metrics).agent_board.unwrap();
        let card = closed
            .items
            .iter()
            .find(|item| item.action == focused)
            .expect("the decision card is on screen");
        assert_eq!(
            closed.region_of(card),
            daedalus_ui::agent_board::Region::NeedsYou
        );
    }
}

#[test]
fn task_rows_expose_descriptions_for_identical_goals() {
    let mut w = Workbench::new();
    let ws = workspace("Duplicate task goals");
    let id = ws.id;
    let proposals = ["reviewer", "lead"].map(|to| Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: to.into(),
        goal: "Review deployment notes".into(),
        done_when: format!("Check {to} notes"),
        artifacts: Vec::new(),
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    });
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            tasks: proposals.to_vec(),
            ..Default::default()
        },
    );
    for (width, height) in [(320, 900), (1100, 660)] {
        let layout = w.app.layout_for(ViewportMetrics {
            size: (width, height).into(),
            scale_factor: 1.,
            cell: (8., 18.),
        });
        let tree = accessibility::workbench_tree_with_layout(
            &w.app.state,
            width as f32,
            height as f32,
            1.,
            &mut accessibility::TerminalControls::default(),
            None,
            Some(&layout),
        );
        let descriptions = tree
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.role() == accesskit::Role::Button
                    && node.label() == Some("Review deployment notes")
            })
            .map(|(_, node)| node.description())
            .collect::<Vec<_>>();
        assert_eq!(descriptions, [Some("To reviewer"), Some("To lead")]);
    }

    w.app
        .activate_agent_board(Action::TaskDetails(proposals[1].id));
    assert!(
        rendered_board(&w)
            .items
            .iter()
            .any(|item| item.label == "Done when · Check lead notes")
    );
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::TaskDetails(proposals[1].id))
    );
}

#[test]
fn task_filter_keeps_the_roster_collapsed_and_supports_keyboard_selection() {
    use daedalus_proto::agent_bus::Participant;
    use winit::keyboard::{Key, NamedKey};

    let mut w = Workbench::new();
    let ws = workspace("Task filter");
    let id = ws.id;
    let names = (0..20)
        .map(|i| format!("worker-{i:02}"))
        .collect::<Vec<_>>();
    let participants = names
        .iter()
        .enumerate()
        .map(|(index, name)| Participant {
            name: name.clone(),
            pane: PaneId::new(),
            online: index == 0,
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
        .collect();
    let board = Board {
        participants,
        tasks: vec![Task {
            id: uuid::Uuid::new_v4(),
            from: names[0].clone(),
            to: names.last().unwrap().clone(),
            goal: "Collect the build output".into(),
            done_when: "Output is recorded".into(),
            artifacts: vec![],
            claimed: false,
            claimed_at_ms: None,
            created_at_ms: 0,
        }],
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, board);
    let metrics = ViewportMetrics {
        // A desktop window: the work column sits beside the team, not under it.
        size: winit::dpi::PhysicalSize::new(1800, 700),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let items = |w: &Workbench| w.app.layout_for(metrics).agent_board.unwrap().items;
    let collapsed = items(&w);
    let filter = collapsed
        .iter()
        .find(|item| item.action == Some(Action::TaskFilter))
        .unwrap();
    assert_eq!(filter.label, "Standalone tasks for · All participants");
    assert_eq!(filter.rect.height, 34.);
    assert_eq!(filter.rect.width, 316.);
    assert!(
        !collapsed
            .iter()
            .any(|item| matches!(item.action, Some(Action::FilterWork(_))))
    );

    w.app.activate_agent_board(Action::TaskFilter);
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1800.,
        700.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus
            && node.label() == Some("Standalone tasks for · All participants")
            && node.is_expanded() == Some(true)
    }));
    for _ in 0..=names.len() {
        assert!(
            w.app
                .agent_board_key(&Key::Named(NamedKey::ArrowDown), None, false)
        );
    }
    let last = Action::FilterWork(names.last().cloned());
    assert_eq!(w.app.state.agent_board.focused.as_ref(), Some(&last));
    assert!(
        items(&w)
            .iter()
            .any(|item| item.action.as_ref() == Some(&last))
    );
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, false)
    );
    assert_eq!(w.app.state.agent_board.work_filter.as_ref(), names.last());
    assert_eq!(w.app.state.agent_board.focused, Some(Action::TaskFilter));
    assert!(!w.app.state.agent_board.task_filter_open);

    w.app.activate_agent_board(Action::TaskFilter);
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Escape), None, false)
    );
    assert!(!w.app.state.agent_board.task_filter_open);
    assert_eq!(w.app.state.agent_board.focused, Some(Action::TaskFilter));
    assert_eq!(w.app.state.agent_board.work_filter.as_ref(), names.last());
    assert!(w.idle(), "the filter uses the current snapshot");

    let mut snapshot = w.app.state.agent_board.snapshot.clone().unwrap();
    snapshot.tasks.push(Task {
        id: uuid::Uuid::new_v4(),
        from: names[0].clone(),
        to: names.last().unwrap().clone(),
        goal: "Keep focus in the task list".into(),
        done_when: "The next control is usable".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    });
    w.app.activate_agent_board(Action::CheckBoard);
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(snapshot.clone()));
    w.app
        .focus_agent_board(Action::TaskDetails(snapshot.tasks[0].id));
    w.app
        .poll_agent_board(Instant::now() + std::time::Duration::from_secs(5));
    let ticket = poll_read(&mut w, id);
    snapshot.tasks.clear();
    board_reply(&mut w, id, ticket, Ok(snapshot));
    assert_eq!(w.app.state.agent_board.focused, Some(Action::TaskFilter));

    w.app.activate_agent_board(Action::CheckBoard);
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(Board::default()));
    assert!(w.app.state.agent_board.work_filter.is_none());
    assert_eq!(w.app.state.agent_board.focused, Some(Action::CheckBoard));
}

#[test]
fn agent_board_list_moves_on_a_subrow_trackpad_delta() {
    use winit::event::MouseScrollDelta;

    let mut w = Workbench::new();
    let ws = workspace("Board trackpad scrolling");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let proposals = (0..20)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "builder".into(),
            goal: format!("Review change {index}"),
            done_when: "Checks pass".into(),
            artifacts: vec![],
            claimed: false,
            claimed_at_ms: None,
            created_at_ms: 0,
        })
        .collect();
    show_board(
        &mut w,
        id,
        Board {
            proposals,
            ..Default::default()
        },
    );
    let metrics = ViewportMetrics {
        size: (1200, 500).into(),
        scale_factor: 1.5,
        cell: (12., 24.),
    };
    let start = w.app.layout_for(metrics).agent_board.unwrap();
    let scroll = start.work_scroll.as_ref().unwrap();
    assert!(scroll.scrollbar.is_some());
    let action = start
        .items
        .iter()
        .filter(|item| item.rect.y >= scroll.viewport.y + 6.)
        .filter_map(|item| item.action.as_ref())
        .find(|action| scroll.actions.contains(action))
        .unwrap()
        .clone();
    let action_top = |board: &daedalus_ui::agent_board::BoardLayout| {
        board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action))
            .unwrap()
            .rect
            .y
    };
    w.app.pointer.position = (scroll.viewport.x + 10., scroll.viewport.y + 10.);
    w.app.scroll_at(
        Some(metrics),
        MouseScrollDelta::PixelDelta((0., -6.).into()),
    );
    let moved = w.app.layout_for(metrics).agent_board.unwrap();
    assert_eq!(action_top(&moved), action_top(&start) - 6.);

    let distance = action_top(&start) - scroll.viewport.y;
    w.app.scroll_at(
        Some(metrics),
        MouseScrollDelta::PixelDelta((0., -f64::from(distance)).into()),
    );
    let clipped = w.app.layout_for(metrics).agent_board.unwrap();
    let item = clipped
        .items
        .iter()
        .find(|item| item.action.as_ref() == Some(&action))
        .unwrap();
    let visible = item.visible_rect();
    let x = visible.x + visible.width / 2.;
    assert_eq!(item.rect.y, scroll.viewport.y - 6.);
    assert_eq!(visible.y, scroll.viewport.y);
    assert_ne!(
        clipped
            .action_at(x, visible.y - 3.)
            .and_then(|item| item.action.as_ref()),
        Some(&action)
    );
    assert_eq!(
        clipped
            .action_at(x, visible.y + 3.)
            .and_then(|item| item.action.as_ref()),
        Some(&action)
    );
}

#[test]
fn cancellation_keeps_the_activity_tab_at_the_same_pointer_target() {
    use daedalus_proto::agent_bus::{Event, EventKind, Participant, Reply};

    let mut w = Workbench::new();
    let ws = workspace("Queued cancellation");
    let id = ws.id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Review the queued work".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    let mut board = Board {
        tasks: vec![task.clone()],
        participants: vec![
            Participant {
                name: "lead".into(),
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
            },
            Participant {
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
            },
        ],
        orchestrator: Some("lead".into()),
        mode: ApprovalMode::AutoStart,
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, board.clone());
    w.app.activate_agent_board(Action::TaskDetails(task.id));
    w.app.activate_agent_board(Action::ConfirmCancel {
        task: task.id,
        redispatch: false,
    });
    w.app.activate_agent_board(Action::CancelTask {
        task: task.id,
        redispatch: false,
    });
    let job = board_request(
        &w,
        id,
        Request::Cancel {
            from: "lead".into(),
            task: task.id,
        },
    );

    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(1450, 840),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    // The board's header control stays put while the cancellation settles.
    let activity = Action::CheckBoard;
    let bounds = |w: &Workbench| {
        w.app
            .layout_for(metrics)
            .agent_board
            .unwrap()
            .items
            .into_iter()
            .find(|item| item.action.as_ref() == Some(&activity))
            .unwrap()
            .rect
    };
    let pending = bounds(&w);
    assert_eq!(
        daedalus_ui::agent_board::feedback(&w.app.state),
        Some(("Canceling task…", false))
    );

    board_detail(
        &mut w,
        id,
        job,
        Reply::Updated {
            sequence: 5,
            joined_as: None,
            brief: None,
        },
    );
    board.tasks.clear();
    board.recent.push(Event {
        sequence: 5,
        kind: EventKind::TaskCancelled {
            by: "lead".into(),
            to: "builder".into(),
            task: task.id,
        },
        at_ms: 0,
    });
    board_reply(&mut w, id, job, Ok(board));

    assert_eq!(
        bounds(&w),
        pending,
        "Activity moves while a pointer click is in flight"
    );
    w.app.activate_agent_board(activity);
    let model = w.app.layout_for(metrics).agent_board.unwrap();
    assert!(
        model
            .items
            .iter()
            .any(|item| item.label == "Task cancelled · lead → builder")
    );
}

#[test]
fn agent_board_keeps_a_scrolled_task_visible_through_inspection_and_cancel_review() {
    use daedalus_ui::agent_board::{Details, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Long task list");
    let id = ws.id;
    let tasks: Vec<_> = (1..=30)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "builder".into(),
            goal: format!("Review task {index}"),
            done_when: "Checks pass".into(),
            artifacts: vec![],
            claimed: false,
            claimed_at_ms: None,
            created_at_ms: 0,
        })
        .collect();
    let target = tasks.last().unwrap().id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            tasks,
            orchestrator: Some("lead".into()),
            ..Default::default()
        },
    );

    let frame = |w: &Workbench| layout(&w.app.state, Rect::new(0., 0., 1440., 620.), 1.);
    let task_visible = |w: &Workbench| {
        let view = frame(w);
        assert!(
            view.items
                .iter()
                .any(|item| item.action == Some(Action::TaskDetails(target))),
            "the last scrolled task stays visible"
        );
        view.work_scroll.unwrap().offset
    };
    let end = frame(&w).work_scroll.unwrap().max_offset;
    assert!(end > 0.);
    w.app.state.agent_board.work_offset = end;
    assert_eq!(task_visible(&w), end);
    w.app.activate_agent_board(Action::TaskDetails(target));
    assert!(task_visible(&w) > 0.);
    w.app.activate_agent_board(Action::ConfirmCancel {
        task: target,
        redispatch: false,
    });
    assert!(task_visible(&w) > 0.);
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(w.app.state.agent_board.details, Some(Details::Task(target)));
    assert!(task_visible(&w) > 0.);
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(task_visible(&w), end);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::TaskDetails(target))
    );
    w.app.activate_agent_board(Action::TaskDetails(target));
    let list = frame(&w).work_scroll.unwrap();
    w.app.scroll_agent_board(
        crate::agent_coordination::BoardScrollRegion::Work,
        &list,
        0.,
    );
    assert_eq!(frame(&w).work_scroll.unwrap().offset, 0.);
}

#[test]
fn offline_task_inspector_explains_reconnect_and_retires_stale_redispatch() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::layout;
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Offline review");
    let id = ws.id;
    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Verify the workspace".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: true,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    let mut snapshot = Board {
        orchestrator: Some("lead".into()),
        participants: vec![
            Participant {
                name: "lead".into(),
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
            },
            Participant {
                name: "builder".into(),
                pane: PaneId::new(),
                online: false,
                client: None,
                model: None,
                nudges: true,
                last_output_at: None,
                role: None,
                auto_approve: false,
                branch: None,
                agent_state: None,
                last_line: None,
            },
        ],
        tasks: vec![task.clone()],
        ..Default::default()
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, snapshot.clone());
    w.app.activate_agent_board(Action::TaskDetails(task.id));
    let render = |w: &Workbench| layout(&w.app.state, Rect::new(0., 0., 1200., 760.), 1.);
    assert!(
        render(&w)
            .items
            .iter()
            .any(|item| item.label.contains("recipient is offline"))
    );

    w.app.activate_agent_board(Action::ConfirmCancel {
        task: task.id,
        redispatch: true,
    });
    let confirm = Action::CancelTask {
        task: task.id,
        redispatch: true,
    };
    assert!(
        render(&w)
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&confirm))
    );
    w.app.activate_agent_board(Action::CheckBoard);
    let refresh = board_request(&w, id, Request::Board);
    snapshot.participants[1].online = true;
    board_reply(&mut w, id, refresh, Ok(snapshot.clone()));
    // A refresh reads the conversation too.
    answer_poll(&mut w, id, snapshot);
    let inspector = render(&w);
    assert!(
        inspector
            .items
            .iter()
            .any(|item| item.label.contains("participant reconnected"))
    );
    assert!(
        !inspector
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&confirm))
    );
    w.app.activate_agent_board(confirm);
    assert!(w.idle());
}

#[test]
fn agent_board_list_scrolls_and_keyboard_focus_reveals_offscreen_tasks() {
    use daedalus_ui::agent_board::is_visible;

    let mut w = Workbench::new();
    let ws = workspace("Board scrolling");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let proposals = (0..20)
        .map(|index| Task {
            id: uuid::Uuid::new_v4(),
            from: "lead".into(),
            to: "builder".into(),
            goal: format!("Review change {index}"),
            done_when: "Checks pass".into(),
            artifacts: vec![],
            claimed: false,
            claimed_at_ms: None,
            created_at_ms: 0,
        })
        .collect();
    show_board(
        &mut w,
        id,
        Board {
            proposals,
            ..Default::default()
        },
    );
    let metrics = ViewportMetrics {
        size: (820, 300).into(),
        scale_factor: 2.,
        cell: (16., 36.),
    };
    let first = w.app.layout_for(metrics).agent_board.unwrap();
    let scroll = first.work_scroll.as_ref().unwrap();
    assert!(scroll.max_offset > 32.);
    let last = scroll
        .actions
        .iter()
        .rev()
        .find(|action| matches!(action, Action::Attention(_)))
        .unwrap()
        .clone();
    assert!(
        !first
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&last))
    );
    w.app.focus_agent_board(last.clone());
    let focused = w.app.layout_for(metrics).agent_board.unwrap();
    assert!(
        focused
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(&last))
    );
    assert!(focused.work_scroll.as_ref().unwrap().offset > scroll.offset);

    use winit::event::MouseScrollDelta;
    w.app.pointer.position = (scroll.viewport.x + 10., scroll.viewport.y + 10.);
    for (delta, expected) in [(1000., 0.), (-1000., scroll.max_offset)] {
        w.app
            .scroll_at(Some(metrics), MouseScrollDelta::LineDelta(0., delta));
        let landed = w.app.layout_for(metrics).agent_board.unwrap();
        assert!(is_visible(&w.app.state));
        assert_eq!(landed.work_scroll.as_ref().unwrap().offset, expected);
        assert!(landed.work_scroll.as_ref().unwrap().scrollbar.is_some());
        assert!(
            !landed
                .items
                .iter()
                .any(|item| matches!(item.label.as_str(), "Previous" | "Next"))
        );
        assert!(landed.items.iter().any(|item| item.action.is_some() && item.action == w.app.state.agent_board.focused));
    }
}

#[test]
fn the_wide_board_uses_the_screen_with_even_margins_and_shared_edges() {
    use daedalus_ui::agent_board::{Appearance, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Margins");
    let id = ws.id;
    let proposal = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Review the readiness probe".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            proposals: vec![proposal],
            ..Default::default()
        },
    );

    // A 2560 px window at 1.5x leaves about 1400 logical px beside the sidebar.
    let bounds = Rect::new(300., 0., 1400., 900.);
    let board = layout(&w.app.state, bounds, 1.);
    let left = board
        .items
        .iter()
        .map(|item| item.rect.x)
        .fold(f32::MAX, f32::min);
    let right = board
        .items
        .iter()
        .map(|item| item.rect.right())
        .fold(0., f32::max);
    assert_eq!(left, bounds.x + 24., "a 24 px margin on the left");
    assert!(
        (bounds.right() - 24. - 4. - right).abs() < 0.5,
        "the board reaches the right margin instead of centring in a narrow column: {right}"
    );

    // Headings start at their region's edge, like the controls and cards below them.
    let starts_at_region = |appearance: Appearance| {
        board
            .items
            .iter()
            .filter(|item| item.appearance == appearance)
            .all(|item| {
                board
                    .regions
                    .rect(board.region_of(item))
                    .is_some_and(|region| item.rect.x == region.x)
            })
    };
    assert!(starts_at_region(Appearance::Section));
    assert!(starts_at_region(Appearance::AttentionSurface));
    assert_eq!(board.regions.team.x, left);
}

#[test]
fn the_board_spaces_sections_and_drops_empty_task_stages() {
    use daedalus_proto::agent_bus::Participant;
    use daedalus_ui::agent_board::{Appearance, layout};
    use daedalus_ui::layout::Rect;

    let mut w = Workbench::new();
    let ws = workspace("Board rhythm");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let queued = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "lead".into(),
        goal: "Check the release notes".into(),
        done_when: "Notes reviewed".into(),
        artifacts: vec![],
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![Participant {
                name: "lead".into(),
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
            orchestrator: Some("lead".into()),
            tasks: vec![queued.clone()],
            ..Default::default()
        },
    );
    let board = layout(&w.app.state, Rect::new(0., 0., 1400., 900.), 1.);
    let item = |label: &str| {
        board
            .items
            .iter()
            .find(|item| item.label == label)
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    // Only one stage has tasks: no empty "In progress" heading or column.
    assert!(
        !board
            .items
            .iter()
            .any(|item| item.label.starts_with("In progress"))
    );
    let heading = item("Queued · 1");
    let task = item(&queued.goal);
    assert_eq!(task.rect.x, heading.rect.x);
    assert!(
        task.rect.width > board.regions.work.width - 24.,
        "the only stage takes the full width: {}",
        task.rect.width
    );
    // The stage sits in the Work region, under its heading.
    let work = item("Work");
    assert!(heading.rect.y > work.rect.y);
    assert_eq!(
        board.region_of(heading),
        daedalus_ui::agent_board::Region::Work
    );

    // A heading after other rows gets extra space above it.
    let board = layout(&w.app.state, Rect::new(0., 0., 1400., 900.), 1.);
    let sections = board
        .items
        .iter()
        .filter(|item| item.appearance == Appearance::Section && item.label == "Participants")
        .collect::<Vec<_>>();
    let policy = board
        .items
        .iter()
        .find(|item| item.action == Some(Action::Mode(ApprovalMode::RequireApproval)))
        .unwrap();
    assert!(sections[0].rect.y - policy.rect.bottom() >= 10.);
}
