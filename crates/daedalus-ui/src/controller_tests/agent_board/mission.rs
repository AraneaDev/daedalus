//! The Agent Board as one mission-control screen: a header over Needs you, Team, Work and
//! Conversation, with a drawer for details.

use super::*;
use daedalus_proto::agent_bus::Participant;
use daedalus_ui::agent_board::{BoardLayout, Drawer, FrameMode, GoalView, Item, Region};
use daedalus_ui::layout::Rect;

fn fixture() -> serde_json::Value {
    let scenarios: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
    ))
    .unwrap();
    scenarios["board_mission_regions"].clone()
}

fn viewport(name: &str) -> (f32, f32) {
    let size = &fixture()["viewport"][name];
    (
        size["width"].as_f64().unwrap() as f32,
        size["height"].as_f64().unwrap() as f32,
    )
}

fn member(name: &str, pane: PaneId) -> Participant {
    Participant {
        name: name.into(),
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
    }
}

fn task(goal: &str) -> Task {
    Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "worker".into(),
        goal: goal.into(),
        done_when: "The notes are reviewed".into(),
        artifacts: Vec::new(),
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    }
}

/// A board with a lead and a worker, one proposal waiting on the person and one queued
/// task.
fn mission_board() -> (Workbench, WorkspaceId, Task) {
    let mut w = Workbench::new();
    let ws = workspace("Mission control");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let queued = task("Collect release evidence");
    show_board(
        &mut w,
        id,
        Board {
            orchestrator: Some("lead".into()),
            participants: vec![member("lead", pane), member("worker", PaneId::new())],
            proposals: vec![task("Review release notes")],
            tasks: vec![queued.clone()],
            ..Board::default()
        },
    );
    (w, id, queued)
}

/// The board in a window of this size; the workspace sidebar takes its share on desktops.
fn board_at(w: &Workbench, (width, height): (f32, f32)) -> BoardLayout {
    w.app
        .layout_for(ViewportMetrics {
            size: (width as u32, height as u32).into(),
            scale_factor: 1.,
            cell: (8., 18.),
        })
        .agent_board
        .unwrap()
}

fn heading(board: &BoardLayout, name: &str) -> Rect {
    board
        .items
        .iter()
        .find(|item| {
            item.action.is_none()
                && (item.label == name
                    || item.label.starts_with(&format!("{name} · "))
                    || name == "Team" && item.label.starts_with("Agents · "))
        })
        .unwrap_or_else(|| panic!("{name} heading"))
        .rect
}

#[test]
fn a_wide_board_shows_team_work_and_conversation_side_by_side() {
    let (w, _, _) = mission_board();
    let (window, _) = viewport("wide");
    let board = board_at(&w, viewport("wide"));
    let bounds = board.bounds;
    assert_eq!(
        bounds.width,
        window - 300.,
        "the sidebar sits beside the board"
    );
    let frame = board.regions;
    let conversation = frame.conversation.unwrap();
    assert_eq!(frame.mode, FrameMode::Wide);
    assert_eq!(frame.team.x, bounds.x + 24.);
    assert_eq!(frame.team.width, 260.);
    assert_eq!(conversation.width, 340.);
    assert_eq!(conversation.right(), bounds.right() - 24.);
    // Work lays its three stages side by side; the queued card fills the first column.
    assert!(frame.work.width >= 440., "{:?}", frame.work);
    let card = board
        .items
        .iter()
        .find(|item| item.label == "Collect release evidence")
        .unwrap();
    assert_eq!(card.rect.x, frame.work.x);
    let column = (frame.work.width + 4.) / 3.;
    assert!(
        card.rect.width >= column - 8. && card.rect.width <= column,
        "{:?}",
        card.rect
    );
    // A title of two lines at most, over its agent and age.
    assert!(card.rect.height <= 80., "{:?}", card.rect);
    assert_eq!(frame.work.x, frame.team.right() + 16.);
    assert_eq!(conversation.x, frame.work.right() + 16.);
    assert_eq!(frame.team.y, frame.needs_you.y);
    assert_eq!(frame.needs_you.x, frame.work.x);
    assert!(frame.needs_you.bottom() <= frame.work.y);
    for name in fixture()["regions"].as_array().unwrap() {
        heading(&board, name.as_str().unwrap());
    }
    for tab in ["Tasks", "Participants", "Inbox", "Activity"] {
        assert!(
            !board
                .items
                .iter()
                .any(|item| item.label == tab && item.action.is_some()),
            "{tab} is no longer a tab"
        );
    }
}

#[test]
fn a_2560_board_fills_the_window_and_widens_the_conversation() {
    let (w, _, _) = mission_board();
    let (width, height) = viewport("large");
    let board = board_at(&w, (width, height));
    let bounds = board.bounds;
    assert_eq!(bounds.width, width - 300.);
    let frame = board.regions;
    let conversation = frame.conversation.unwrap();
    assert_eq!(frame.team.x, bounds.x + 24.);
    assert_eq!(frame.team.width, 300.);
    assert_eq!(conversation.width, 440.);
    assert_eq!(conversation.right(), bounds.right() - 24.);
    assert_eq!(frame.header.width, bounds.width - 48.);
    assert!(
        frame.work.width > 1400.,
        "the work column takes what is left"
    );
}

#[test]
fn a_medium_board_stacks_the_conversation_under_the_work() {
    let (w, _, queued) = mission_board();
    // A 1300 px window gives a 1000 px board beside the sidebar.
    let board = board_at(&w, (1300., 900.));
    let bounds = board.bounds;
    let frame = board.regions;
    assert_eq!(frame.mode, FrameMode::Medium);
    assert_eq!(frame.team.width, 260.);
    assert!(board.conversation_scroll.is_none(), "one scroll holds both");
    assert_eq!(frame.work.right(), bounds.right() - 24.);
    let task = board
        .items
        .iter()
        .find(|item| item.label == queued.goal)
        .unwrap()
        .rect;
    let conversation = heading(&board, "Conversation");
    assert!(conversation.y > task.y);
    assert_eq!(conversation.x, frame.work.x);
    let region = frame.conversation.unwrap();
    assert_eq!(region.y, conversation.y);
    assert_eq!(frame.work.bottom(), region.y);
    // The conversation box stays pinned at the foot of the column, Send message under it.
    let control = |action: Action| {
        board
            .items
            .iter()
            .find(|item| item.action == Some(action.clone()))
            .unwrap()
            .rect
    };
    let compose = control(Action::ComposeField);
    let send = control(Action::SendConversation);
    let foot = bounds.bottom() - 24.;
    assert!(send.y >= foot - 32. && send.bottom() <= foot);
    assert!(compose.bottom() <= send.y && compose.y >= send.y - 40.);
    assert_eq!(
        send.right(),
        compose.right(),
        "Send message ends with the field"
    );
}

#[test]
fn a_phone_width_board_stacks_every_region_in_one_column() {
    let (mut w, _, _) = mission_board();
    let size = viewport("compact");
    let board = board_at(&w, size);
    let bounds = board.bounds;
    assert_eq!(bounds.width, size.0, "a phone hides the sidebar");
    let frame = board.regions;
    assert_eq!(frame.mode, FrameMode::Compact);
    let conversation = frame.conversation.unwrap();
    let column = [frame.needs_you, frame.team, frame.work, conversation];
    assert!(
        column
            .iter()
            .all(|rect| rect.x == bounds.x + 8. && rect.width == bounds.width - 16.)
    );
    assert!(
        column.windows(2).all(|pair| pair[0].bottom() <= pair[1].y),
        "{column:?}"
    );
    // The column scrolls as one: Needs you and Team lead, the rest follow further down.
    let scroll = board.work_scroll.as_ref().unwrap();
    assert!(board.team_scroll.is_none() && board.conversation_scroll.is_none());
    assert!(scroll.max_offset > 0.);
    assert!(heading(&board, "Needs you").y < heading(&board, "Team").y);
    w.app.state.agent_board.work_offset = scroll.max_offset;
    let end = board_at(&w, size);
    let conversation = heading(&end, "Conversation");
    assert!(
        end.regions
            .conversation
            .unwrap()
            .contains(conversation.x, conversation.y)
    );
    let regions = fixture()["regions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let order = end
        .items
        .iter()
        .filter(|item| item.action.is_none() && regions.contains(&item.label))
        .map(|item| item.label.clone())
        .collect::<Vec<_>>();
    assert!(order.windows(2).all(|pair| {
        regions.iter().position(|name| *name == pair[0])
            < regions.iter().position(|name| *name == pair[1])
    }));
}

#[test]
fn a_phone_header_keeps_its_labels_whole_and_stacks_its_actions_under_the_picker() {
    let mut w = Workbench::new();
    let ws = workspace("Mission control");
    let id = ws.id;
    let pane = ws.panes[0].id;
    // A second workspace brings the picker.
    w.app.state.set_workspaces(vec![ws, workspace("Release")]);
    show_board(
        &mut w,
        id,
        Board {
            orchestrator: Some("lead".into()),
            participants: vec![member("lead", pane)],
            ..Board::default()
        },
    );
    // 390 px at 1.5, as the showcase captures the phone board.
    let scale = 1.5;
    let board =
        daedalus_ui::agent_board::layout(&w.app.state, Rect::new(0., 0., 390., 780.), scale);
    assert_eq!(board.regions.mode, FrameMode::Compact);
    let header = board.regions.header;
    let in_header = |item: &&Item| item.rect.y < header.bottom();
    let find = |test: &dyn Fn(&Item) -> bool| {
        board
            .items
            .iter()
            .filter(in_header)
            .find(|item| test(item))
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "{:?}",
                    board.items.iter().filter(in_header).collect::<Vec<_>>()
                )
            })
    };
    // More actions takes only what its label needs, which leaves the title room for
    // "Agent Board" at its 18 px size.
    let title = find(&|item| item.label == "Agent Board");
    assert!(title.rect.width >= 120. * scale, "{title:?}");
    let more = find(&|item| item.label == daedalus_proto::board_copy::MORE_ACTIONS);
    assert!(title.rect.right() <= more.rect.x);
    // The policy chip keeps its label.
    let policy = find(&|item| item.action == Some(Action::Popover(Some(Popover::Policy))));
    assert!(policy.rect.right() <= header.right());
    // The picker has the action row to itself; the actions sit on a row of their own below.
    let picker = find(&|item| item.action == Some(Action::WorkspacePicker));
    assert!(picker.rect.width >= header.width - 8. * scale, "{picker:?}");
    let actions: Vec<Item> = board
        .items
        .iter()
        .filter(in_header)
        .filter(|item| {
            item.action.as_ref().is_some_and(|action| {
                daedalus_ui::agent_board::is_header_action(action) && *action != Action::Toggle
            })
        })
        .cloned()
        .collect();
    assert!(!actions.is_empty());
    for action in &actions {
        assert!(action.rect.y >= picker.rect.bottom(), "{action:?}");
        assert!(action.rect.x >= header.x && action.rect.right() <= header.right() + 0.5);
    }
}

#[test]
fn the_goal_line_opens_the_goal_drawer_and_escape_returns_focus_to_it() {
    use winit::keyboard::{Key, NamedKey};

    let (mut w, _, _) = mission_board();
    w.app.state.agent_board.plans_supported = true;
    w.app.state.agent_board.plans.board = Some(daedalus_proto::agent_plan::Board::default());
    let empty = fixture()["goalLineEmpty"].as_str().unwrap().to_owned();
    let board = board_at(&w, viewport("wide"));
    let goal_line = board
        .items
        .iter()
        .find(|item| item.label == empty)
        .expect("the header shows the goal line");
    let open = Action::OpenDrawer(Drawer::Goal(GoalView::History));
    assert_eq!(goal_line.action, Some(open.clone()));
    assert_eq!(board.region_of(goal_line), Region::Header);

    w.app.focus_agent_board(open.clone());
    w.app.activate_agent_board(open.clone());
    assert_eq!(
        w.app.state.agent_board.drawer(),
        Some(Drawer::Goal(GoalView::History))
    );
    assert!(board_at(&w, viewport("wide")).regions.drawer.is_some());

    w.app
        .agent_board_key(&Key::Named(NamedKey::Escape), None, false);
    assert_eq!(w.app.state.agent_board.drawer(), None);
    assert!(board_at(&w, viewport("wide")).regions.drawer.is_none());
    assert_eq!(w.app.state.agent_board.focused, Some(open));
}

#[test]
fn a_task_row_opens_the_task_drawer_over_work_and_conversation() {
    let (mut w, _, queued) = mission_board();
    let before = board_at(&w, viewport("wide")).regions;
    w.app.activate_agent_board(Action::TaskDetails(queued.id));
    assert_eq!(
        w.app.state.agent_board.drawer(),
        Some(Drawer::Task(queued.id))
    );
    let board = board_at(&w, viewport("wide"));
    let drawer = board.regions.drawer.unwrap();
    let conversation = before.conversation.unwrap();
    assert_eq!(drawer.right(), conversation.right());
    assert!(drawer.x < conversation.x && drawer.x > before.team.right());
    assert!((drawer.width - 0.58 * (board.bounds.width - 48.)).abs() < 1.);
    // The team stays in view beside the drawer.
    assert_eq!(board.regions.team, before.team);
    let close = board
        .items
        .iter()
        .find(|item| item.action == Some(Action::CloseDetails))
        .unwrap();
    assert_eq!(board.region_of(close), Region::Drawer);
}

#[test]
fn regions_are_named_groups_for_assistive_tech() {
    let (w, _, _) = mission_board();
    let (width, height) = viewport("wide");
    let layout = w.app.layout_for(ViewportMetrics {
        size: (width as u32, height as u32).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    });
    let board = layout.agent_board.as_ref().unwrap();
    assert_eq!(board.regions.mode, FrameMode::Wide, "{:?}", board.bounds);
    let tree = crate::accessibility::workbench_tree_with_layout(
        &w.app.state,
        width,
        height,
        1.,
        &mut Default::default(),
        None,
        Some(&layout),
    );
    // An agent's Details shows in Team and its filter in Conversation; each copy is its own node.
    let mut ids = tree.nodes.iter().map(|(id, _)| *id).collect::<Vec<_>>();
    let count = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), count, "every node id is unique");
    for name in fixture()["regions"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        let (_, group) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == accesskit::Role::Group && node.label() == Some(name))
            .unwrap_or_else(|| panic!("{name} group"));
        assert!(!group.children().is_empty(), "{name} holds its controls");
    }
}

#[test]
fn each_region_scrolls_on_its_own() {
    use winit::event::MouseScrollDelta;

    let mut w = Workbench::new();
    let ws = workspace("Busy board");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            orchestrator: Some("member-1".into()),
            participants: (1..=25)
                .map(|index| member(&format!("member-{index}"), PaneId::new()))
                .collect(),
            tasks: (1..=40)
                .map(|index| task(&format!("Task {index}")))
                .collect(),
            ..Board::default()
        },
    );
    let metrics = ViewportMetrics {
        size: (1440, 700).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let board = w.app.layout_for(metrics).agent_board.unwrap();
    let team = board.team_scroll.clone().unwrap();
    let work = board.work_scroll.clone().unwrap();
    assert!(team.max_offset > 0. && work.max_offset > 0.);

    w.app.pointer.position = (team.viewport.x + 10., team.viewport.y + 10.);
    w.app.scroll_at(
        Some(metrics),
        MouseScrollDelta::PixelDelta((0., -40.).into()),
    );
    let board = w.app.layout_for(metrics).agent_board.unwrap();
    assert_eq!(board.team_scroll.as_ref().unwrap().offset, 40.);
    assert_eq!(board.work_scroll.as_ref().unwrap().offset, 0.);

    w.app.pointer.position = (work.viewport.x + 10., work.viewport.y + 10.);
    w.app.scroll_at(
        Some(metrics),
        MouseScrollDelta::PixelDelta((0., -60.).into()),
    );
    let board = w.app.layout_for(metrics).agent_board.unwrap();
    assert_eq!(board.team_scroll.as_ref().unwrap().offset, 40.);
    assert_eq!(board.work_scroll.as_ref().unwrap().offset, 60.);
}

#[test]
fn an_old_preferences_file_with_a_board_tab_still_loads() {
    use daedalus_ui::view_preferences::WorkspaceViewPreferences;

    let w = Workbench::new();
    let id = WorkspaceId::new();
    w.app
        .preferences
        .save_workspace(id, &WorkspaceViewPreferences::default())
        .unwrap();
    let name = format!("{id}.json");
    let mut pending = vec![w.root.path().to_owned()];
    let mut file = None;
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().is_some_and(|file| file == name.as_str()) {
                file = Some(path);
            }
        }
    }
    std::fs::write(
        file.expect("saved preferences file"),
        r#"{"sidebar":true,"board":true,"board_tab":"activity","board_inbox":"reviewer","search_case":false}"#,
    )
    .unwrap();
    assert_eq!(
        w.app.preferences.workspace(id),
        WorkspaceViewPreferences {
            sidebar: Some(true),
            board: Some(true),
            search_case: false,
            dismissed_asks: Vec::new(),
            ..Default::default()
        }
    );
}

#[test]
fn opening_the_board_loads_the_conversation_without_a_refresh() {
    let mut w = Workbench::new();
    let ws = workspace("Mission control");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.agent_board.supported = true;
    w.app.open_agent_board();
    w.app.poll_agent_board(Instant::now());
    let ticket = board_request(&w, id, Request::Board);
    board_reply(&mut w, id, ticket, Ok(Board::default()));
    // The conversation is on screen from the start, so its events load with the board.
    board_request(&w, id, Request::Timeline { after: 0 });
}

#[test]
fn the_needs_you_band_is_as_tall_as_its_items() {
    // Setup guidance alone is one line, not a decision card: an agent without a lead.
    let mut w = Workbench::new();
    let ws = workspace("Guidance only");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![member("builder", pane)],
            ..Board::default()
        },
    );
    let board = board_at(&w, viewport("wide"));
    assert!(
        heading(&board, "Needs you").y >= board.regions.needs_you.y,
        "the band shows the guidance"
    );
    let band = board.regions.needs_you;
    let last = board
        .items
        .iter()
        .filter(|item| board.region_of(item) == Region::NeedsYou)
        .map(|item| item.rect.bottom())
        .fold(0., f32::max);
    assert!(
        board
            .needs_you_scroll
            .as_ref()
            .is_none_or(|scroll| scroll.max_offset == 0.),
        "the guidance shows whole"
    );
    assert!(
        band.bottom() - last < 4.,
        "no room for a card that is not there: {band:?}"
    );

    // Five decisions: the band shows three, then Show all 5.
    let (mut w, id, _) = mission_board();
    let mut snapshot = w.app.state.agent_board.snapshot.clone().unwrap();
    snapshot.proposals = (1..=5)
        .map(|index| task(&format!("Proposal {index}")))
        .collect();
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    answer_poll(&mut w, id, snapshot);
    let board = board_at(&w, viewport("wide"));
    let band = board.regions.needs_you;
    let show_all = board
        .items
        .iter()
        .find(|item| item.action == Some(Action::ExpandNeedsYou))
        .expect("Show all under the first three");
    assert_eq!(show_all.label, "Show all 5");
    assert!(band.contains(show_all.rect.x, show_all.rect.y));
    let shown = board
        .items
        .iter()
        .filter(|item| {
            item.label.starts_with("Proposal") && band.contains(item.rect.x, item.rect.y)
        })
        .count();
    assert_eq!(shown, 3, "{band:?}");
}
