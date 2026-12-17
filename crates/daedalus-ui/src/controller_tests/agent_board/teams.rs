//! The Start dialog (New goal, Start a team, Add an agent), Stop team, the palette's team
//! commands and the first-run panel.

use super::*;
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::agent_bus::Participant;
use daedalus_proto::agent_team::{
    self, AgentClient, AgentOutcome, AgentSpec, Permissions, Place, Reply, Team,
};
use daedalus_proto::board_copy;
use daedalus_ui::agent_board::Popover;
use daedalus_ui::agent_board::{
    DraftMode, EditorKind, Field, PlanAction, RowField, TeamAction, TeamField,
};
use daedalus_ui::state::GlobalCommand;
use winit::keyboard::{Key, NamedKey};

mod requests_and_worktrees;

fn member(name: &str, pane: daedalus_proto::PaneId, online: bool) -> Participant {
    Participant {
        name: name.into(),
        pane,
        online,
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

fn running_team(members: &[&str]) -> Team {
    Team {
        id: uuid::Uuid::new_v4(),
        name: "Lead + 2 builders".into(),
        members: members.iter().map(|name| name.to_string()).collect(),
        extra_agents: 2,
        extra_used: 0,
        started_at_ms: 0,
    }
}

fn team_board(w: &Workbench, members: &[&str]) -> Board {
    let lead = w.app.state.workspaces[0].panes[0];
    Board {
        orchestrator: Some(members[0].into()),
        participants: members
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let pane = if index == 0 {
                    lead
                } else {
                    daedalus_proto::PaneId::new()
                };
                member(name, pane, true)
            })
            .collect(),
        team: Some(running_team(members)),
        ..Board::default()
    }
}

/// The next team action sent, past board and plan reads.
fn team_command(w: &Workbench) -> (uuid::Uuid, ActionRequest) {
    for command in w.commands.try_iter() {
        match command {
            UiCommand::AgentTeam {
                request: ActionRequest::TeamWorktrees { .. },
                ..
            } => continue,
            UiCommand::AgentTeam {
                ticket, request, ..
            } => return (ticket, request),
            UiCommand::AgentBoard { .. }
            | UiCommand::AgentPlan { .. }
            | UiCommand::AgentTerminalTail { .. }
            | UiCommand::RefreshRecentProjects { .. } => continue,
            other => panic!("expected a team action, got {other:?}"),
        }
    }
    panic!("expected a team action");
}

fn no_team_command(w: &Workbench) {
    for command in w.commands.try_iter() {
        assert!(
            !matches!(command, UiCommand::AgentTeam { .. }) || background_read(&command),
            "unexpected {command:?}"
        );
    }
}

fn team_reply(w: &mut Workbench, id: WorkspaceId, ticket: uuid::Uuid, reply: Reply) {
    w.app.handle_daemon_event(UiEvent::AgentTeam {
        workspace_id: id,
        ticket,
        result: Box::new(Ok(reply)),
    });
}

/// Opens the Start dialog in `mode` and answers the shape read it starts.
fn open_dialog(w: &mut Workbench, id: WorkspaceId, mode: DraftMode) {
    w.app
        .activate_agent_board(Action::Team(TeamAction::Open(mode)));
    let (ticket, request) = team_command(w);
    assert_eq!(request, ActionRequest::TeamShapes {});
    team_reply(
        w,
        id,
        ticket,
        Reply::Shapes {
            builtin: agent_team::builtin_shapes(),
            saved: Vec::new(),
        },
    );
}

fn labels(w: &Workbench) -> Vec<String> {
    rendered_board(w)
        .items
        .into_iter()
        .map(|item| item.label)
        .collect()
}

fn shown(w: &Workbench, label: &str) -> bool {
    labels(w).iter().any(|item| item == label)
}

fn item(w: &Workbench, label: &str) -> daedalus_ui::agent_board::Item {
    rendered_board(w)
        .items
        .into_iter()
        .find(|item| item.label == label)
        .unwrap_or_else(|| panic!("no {label:?} on the board"))
}

fn draft_names(w: &Workbench) -> Vec<String> {
    w.app
        .state
        .agent_board
        .team_draft
        .as_ref()
        .expect("the Start dialog is open")
        .names
        .clone()
}

fn empty_board(name: &str) -> (Workbench, WorkspaceId) {
    let mut w = Workbench::new();
    let ws = workspace(name);
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(&mut w, id, Board::default());
    (w, id)
}

fn spec(name: &str, role: &str, orchestrator: bool) -> AgentSpec {
    AgentSpec {
        name: name.into(),
        role: role.into(),
        client: AgentClient::Claude,
        model: None,
        place: Place::Shared,
        permissions: Permissions::ClientDefault,
        orchestrator,
    }
}

#[test]
fn start_a_team_offers_the_builtin_shapes_and_states_what_will_happen() {
    let (mut w, id) = empty_board("Builtin shapes");
    open_dialog(&mut w, id, DraftMode::Team);
    assert!(shown(&w, agent_team::START_A_TEAM));
    let shape = format!("{} · Lead + 2 builders", agent_team::FIELD_SHAPE);
    assert!(shown(&w, &shape), "{:?}", labels(&w));
    let picker = item(&w, &shape).action.unwrap();
    w.app.activate_agent_board(picker);
    for name in ["Solo", "Lead + 2 builders", "Build + review"] {
        assert!(shown(&w, name), "{name} is offered: {:?}", labels(&w));
    }
    assert_eq!(draft_names(&w), ["lead", "builder-1", "builder-2"]);
    assert!(shown(&w, "Opens 3 agent terminals in this workspace"));
    for label in [
        agent_team::FIELD_ROLE,
        agent_team::FIELD_CLIENT,
        agent_team::FIELD_MODEL,
        agent_team::FIELD_COUNT,
        agent_team::FIELD_WHERE,
        agent_team::FIELD_PERMISSIONS,
        agent_team::FIELD_LEAD,
        agent_team::FIELD_NAME,
        agent_team::FIELD_GOAL,
        agent_team::FIELD_EXTRA_AGENTS,
    ] {
        assert!(
            labels(&w).iter().any(|item| item.starts_with(label)),
            "{label} is a field: {:?}",
            labels(&w)
        );
    }
    for label in [
        agent_team::ADD_ROLE,
        agent_team::REMOVE_ROLE,
        agent_team::SAVE_AS_SHAPE,
        agent_team::START,
    ] {
        assert!(shown(&w, label), "{label}: {:?}", labels(&w));
    }

    // Choosing "Solo" re-derives the names and the footer.
    w.app
        .activate_agent_board(Action::Team(TeamAction::Shape("Solo".into())));
    assert_eq!(draft_names(&w), ["lead"]);
    assert!(shown(&w, "Opens 1 agent terminal in this workspace"));
}

#[test]
fn editing_rows_and_names_changes_the_request_sent() {
    let (mut w, id) = empty_board("Edit rows");
    open_dialog(&mut w, id, DraftMode::Team);
    w.app.activate_agent_board(Action::Team(TeamAction::SetRow(
        1,
        RowField::Where,
        "worktree".into(),
    )));
    assert!(shown(
        &w,
        "Opens 3 agent terminals in this workspace, 2 in their own worktrees"
    ));
    // A typed name replaces the derived one.
    w.app
        .activate_agent_board(Action::Team(TeamAction::Field(TeamField::Name(2))));
    w.app.commit_text("x".into());
    assert_eq!(draft_names(&w)[2], "builder-2x");
    w.app
        .activate_agent_board(Action::Team(TeamAction::SetName(2, "builder-b".into())));
    // A reserved name is refused beside the field and never sent.
    w.app
        .activate_agent_board(Action::Team(TeamAction::SetName(1, "person".into())));
    assert!(shown(&w, "person is reserved. Choose another name."));
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    no_team_command(&w);
    w.app
        .activate_agent_board(Action::Team(TeamAction::SetName(1, "builder-1".into())));
    assert!(!shown(&w, "person is reserved. Choose another name."));
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    let (_, request) = team_command(&w);
    let ActionRequest::TeamStart {
        workspace_id,
        name,
        agents,
        goal,
        extra_agents,
        ..
    } = request
    else {
        panic!("expected team.start, got {request:?}");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(name, "Lead + 2 builders");
    assert_eq!(goal, None);
    assert_eq!(extra_agents, agent_team::DEFAULT_EXTRA_AGENTS);
    let worktree = |name: &str| AgentSpec {
        place: Place::Worktree,
        ..spec(name, "Builder", false)
    };
    assert_eq!(
        agents,
        [
            spec("lead", "Lead", true),
            worktree("builder-1"),
            worktree("builder-b"),
        ]
    );
}

#[test]
fn outcomes_are_listed_and_retry_failed_resends_only_the_failed_agents() {
    let (mut w, id) = empty_board("Outcomes");
    open_dialog(&mut w, id, DraftMode::Team);
    w.app
        .activate_agent_board(Action::Team(TeamAction::SetGoal("Ship it".into())));
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    // A second Submit while the first is on its way sends nothing.
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    let (ticket, request) = team_command(&w);
    assert!(matches!(
        &request,
        ActionRequest::TeamStart { goal: Some(goal), .. } if goal == "Ship it"
    ));
    no_team_command(&w);
    let not_lead = "lead started but is not the lead: the board refused";
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Started {
            team: Some(running_team(&["lead", "builder-1"])),
            outcomes: vec![
                AgentOutcome {
                    spec: spec("lead", "Lead", true),
                    error: Some(not_lead.into()),
                    pane: None,
                },
                AgentOutcome {
                    spec: spec("builder-1", "Builder", false),
                    error: None,
                    pane: None,
                },
                AgentOutcome {
                    spec: spec("builder-2", "Builder", false),
                    error: Some("the terminal did not open".into()),
                    pane: None,
                },
            ],
            goal_error: Some("the lead is offline".into()),
            team_error: None,
        },
    );
    assert!(shown(&w, &format!("lead · Started · {not_lead}")));
    assert!(shown(&w, "builder-1 · Started"));
    assert!(shown(&w, "builder-2 · Failed · the terminal did not open"));
    assert!(shown(&w, "The goal was not sent · the lead is offline"));
    assert!(shown(&w, agent_team::CLOSE));
    w.app
        .activate_agent_board(Action::Team(TeamAction::RetryFailed));
    let (ticket, request) = team_command(&w);
    let ActionRequest::AgentStart {
        workspace_id,
        agents,
        ..
    } = request
    else {
        panic!("expected agent.start, got {request:?}");
    };
    assert_eq!(workspace_id, id);
    assert_eq!(agents, [spec("builder-2", "Builder", false)]);
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Started {
            team: Some(running_team(&["lead", "builder-1", "builder-2"])),
            outcomes: vec![AgentOutcome {
                spec: spec("builder-2", "Builder", false),
                error: None,
                pane: None,
            }],
            goal_error: None,
            team_error: Some("The team record could not be saved.".into()),
        },
    );
    assert!(shown(&w, "builder-2 · Started"));
    assert!(shown(&w, "The team record could not be saved."));
    assert!(!shown(&w, agent_team::RETRY_FAILED));
}

#[test]
fn a_running_team_turns_start_into_add_agents_to_the_team() {
    let mut w = Workbench::new();
    let ws = workspace("Running team");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let lone = Board {
        participants: vec![member("solo", w.app.state.workspaces[0].panes[0], true)],
        ..Board::default()
    };
    show_board(&mut w, id, lone);
    let header = |w: &Workbench| {
        rendered_board(w)
            .items
            .into_iter()
            .filter(|item| matches!(item.action, Some(Action::Team(_))))
            .map(|item| item.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        header(&w),
        [agent_team::START_A_TEAM, agent_team::ADD_AN_AGENT]
    );

    w.app.state.agent_board.snapshot = Some(team_board(&w, &["lead", "builder-1"]));
    assert_eq!(
        header(&w),
        [agent_team::ADD_AGENTS_TO_THE_TEAM, agent_team::STOP_TEAM]
    );
    let add = item(&w, agent_team::ADD_AGENTS_TO_THE_TEAM).action.unwrap();
    w.app.activate_agent_board(add);
    let (ticket, request) = team_command(&w);
    assert_eq!(request, ActionRequest::TeamShapes {});
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Shapes {
            builtin: agent_team::builtin_shapes(),
            saved: Vec::new(),
        },
    );
    let draft = w.app.state.agent_board.team_draft.as_ref().unwrap();
    assert_eq!(draft.mode, DraftMode::AddToTeam);
    // The new agent's name keeps clear of the ones on the board.
    assert_eq!(draft_names(&w), ["builder"]);
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    let (_, request) = team_command(&w);
    assert!(
        matches!(&request, ActionRequest::AgentStart { agents, .. } if agents.len() == 1),
        "{request:?}"
    );
}

#[test]
fn stop_team_confirms_naming_the_agents_then_sends_team_stop() {
    let mut w = Workbench::new();
    let ws = workspace("Stop team");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = team_board(&w, &["lead", "builder-1"]);
    show_board(&mut w, id, board);
    let stop = item(&w, agent_team::STOP_TEAM).action.unwrap();
    w.app.activate_agent_board(stop);
    no_team_command(&w);
    assert!(shown(&w, agent_team::STOP_TEAM_TITLE));
    assert!(shown(
        &w,
        "Closes the terminals of lead and builder-1 and removes them from the board. Worktrees are kept."
    ));
    // Assistive tech hears the confirmation as the dialog its opener announces.
    let nodes = access_nodes(&w);
    assert!(
        nodes.contains(&(accesskit::Role::Dialog, agent_team::STOP_TEAM_TITLE.into())),
        "{nodes:?}"
    );
    assert!(!nodes.contains(&(accesskit::Role::Menu, board_copy::MORE_ACTIONS.into())));
    assert!(shown(&w, agent_team::CANCEL));
    // Cancel keeps the team.
    w.app
        .activate_agent_board(Action::Team(TeamAction::ConfirmStop(false)));
    assert!(!shown(&w, agent_team::STOP_TEAM_TITLE));
    no_team_command(&w);

    w.app.activate_agent_board(stop_action(&w));
    w.app.activate_agent_board(Action::Team(TeamAction::Stop));
    // A second click while the stop is on its way sends nothing more.
    w.app.activate_agent_board(Action::Team(TeamAction::Stop));
    let (ticket, request) = team_command(&w);
    assert_eq!(request, ActionRequest::TeamStop { workspace_id: id });
    no_team_command(&w);
    assert!(!shown(&w, agent_team::STOP_TEAM_TITLE));
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Stopped {
            outcomes: Vec::new(),
        },
    );
    // The board is read again, so the cards go.
    assert!(w.commands.try_iter().any(|command| matches!(
        command,
        UiCommand::AgentBoard {
            request: Request::Board | Request::Timeline { .. },
            ..
        }
    )));
}

fn stop_action(w: &Workbench) -> Action {
    item(w, agent_team::STOP_TEAM).action.unwrap()
}

#[test]
fn the_palette_offers_start_a_team_add_an_agent_and_stop_team() {
    let (mut w, id) = empty_board("Palette");
    let commands = w.app.state.global_palette_commands();
    assert!(commands.contains(&GlobalCommand::StartTeam(false)));
    assert!(commands.contains(&GlobalCommand::AddAgent));
    assert!(!commands.contains(&GlobalCommand::StopTeam));
    assert_eq!(
        GlobalCommand::StartTeam(false).label(),
        agent_team::START_A_TEAM
    );
    assert_eq!(
        GlobalCommand::StartTeam(true).label(),
        agent_team::ADD_AGENTS_TO_THE_TEAM
    );
    assert_eq!(GlobalCommand::AddAgent.label(), agent_team::ADD_AN_AGENT);
    assert_eq!(GlobalCommand::StopTeam.label(), agent_team::STOP_TEAM);

    w.app.handle_ui_action(GlobalCommand::AddAgent.ui_action());
    let (ticket, request) = team_command(&w);
    assert_eq!(request, ActionRequest::TeamShapes {});
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Shapes {
            builtin: agent_team::builtin_shapes(),
            saved: Vec::new(),
        },
    );
    assert_eq!(
        w.app.state.agent_board.team_draft.as_ref().unwrap().mode,
        DraftMode::AddAgent
    );
    assert!(shown(&w, agent_team::ADD_AN_AGENT));

    w.app.state.agent_board.snapshot = Some(team_board(&w, &["lead"]));
    let commands = w.app.state.global_palette_commands();
    assert!(commands.contains(&GlobalCommand::StartTeam(true)));
    assert!(commands.contains(&GlobalCommand::StopTeam));
    assert!(!commands.contains(&GlobalCommand::AddAgent));
    w.app.handle_ui_action(GlobalCommand::StopTeam.ui_action());
    assert!(shown(&w, agent_team::STOP_TEAM_TITLE));
}

#[test]
fn auto_approve_agents_are_marked_on_the_board() {
    let mut w = Workbench::new();
    let ws = workspace("Auto-approve");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let mut board = team_board(&w, &["lead", "builder-1"]);
    board.participants[1].auto_approve = true;
    show_board(&mut w, id, board);
    let pills: Vec<_> = rendered_board(&w)
        .items
        .into_iter()
        .filter(|item| item.label == agent_team::Permissions::AutoApprove.label())
        .collect();
    assert_eq!(pills.len(), 1, "only builder-1 is marked");
}

#[test]
fn the_start_dialog_switches_between_new_goal_and_team_modes_keeping_each_draft() {
    let mut w = Workbench::new();
    let ws = workspace("Switch modes");
    let lead = ws.panes[0].id;
    let id = start_managed_board(
        &mut w,
        ws,
        daedalus_proto::agent_plan::Board {
            participants: vec![member("lead", lead, true)],
            ..Default::default()
        },
    );
    let panel = &mut w.app.state.agent_board;
    panel.supported = true;
    panel.snapshot = Some(Board {
        orchestrator: Some("lead".into()),
        participants: vec![member("lead", lead, true)],
        ..Default::default()
    });
    w.app
        .activate_agent_board(Action::Plan(PlanAction::NewGoal));
    w.app.commit_text("Ship the release".into());
    // The mode switch sits at the top of the dialog.
    for label in [
        agent_team::NEW_GOAL,
        agent_team::START_A_TEAM,
        agent_team::ADD_AN_AGENT,
    ] {
        assert!(
            rendered_board(&w)
                .items
                .iter()
                .any(|item| item.label == label
                    && matches!(item.action, Some(Action::Team(TeamAction::Mode(_))))),
            "{label} switches modes: {:?}",
            labels(&w)
        );
    }
    w.app
        .activate_agent_board(Action::Team(TeamAction::Mode(DraftMode::Team)));
    let (ticket, _) = team_command(&w);
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Shapes {
            builtin: agent_team::builtin_shapes(),
            saved: Vec::new(),
        },
    );
    assert!(w.app.state.agent_board.editor.is_none());
    w.app
        .activate_agent_board(Action::Team(TeamAction::SetGoal("Grow the team".into())));
    w.app
        .activate_agent_board(Action::Team(TeamAction::Shape("Solo".into())));

    w.app
        .activate_agent_board(Action::Team(TeamAction::Mode(DraftMode::NewGoal)));
    let editor = w.app.state.agent_board.editor.as_ref().unwrap();
    assert_eq!(editor.kind, EditorKind::NewGoal);
    assert_eq!(editor.value(Field::Goal), "Ship the release");

    w.app
        .activate_agent_board(Action::Team(TeamAction::Mode(DraftMode::Team)));
    no_team_command(&w);
    let draft = w.app.state.agent_board.team_draft.as_ref().unwrap();
    assert_eq!(draft.goal, "Grow the team");
    assert_eq!(draft.shape, "Solo");

    // Closing the dialog drops both drafts.
    w.app.activate_agent_board(Action::Team(TeamAction::Close));
    assert!(w.app.state.agent_board.team_draft.is_none());
    assert!(w.app.state.agent_board.editor.is_none());
}

#[test]
fn the_dialog_reopens_on_the_last_shape_used() {
    let (mut w, id) = empty_board("Last shape");
    open_dialog(&mut w, id, DraftMode::Team);
    assert_eq!(
        w.app.state.agent_board.team_draft.as_ref().unwrap().shape,
        "Lead + 2 builders",
        "the first time the dialog opens"
    );
    w.app
        .activate_agent_board(Action::Team(TeamAction::Shape("Build + review".into())));
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    let (ticket, _) = team_command(&w);
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Started {
            team: Some(running_team(&["lead", "builder", "reviewer"])),
            outcomes: Vec::new(),
            goal_error: None,
            team_error: None,
        },
    );
    w.app.activate_agent_board(Action::Team(TeamAction::Close));
    assert_eq!(
        w.app.preferences.last_team_shape().as_deref(),
        Some("Build + review"),
        "the shape is kept on this device"
    );
    w.app.state.agent_board.snapshot = Some(Board::default());
    w.app
        .activate_agent_board(Action::Team(TeamAction::Open(DraftMode::Team)));
    assert_eq!(
        w.app.state.agent_board.team_draft.as_ref().unwrap().shape,
        "Build + review"
    );
}

#[test]
fn an_empty_workspace_shows_the_first_run_panel_with_start_a_team_highlighted() {
    let (w, _) = empty_board("First run");
    let board = rendered_board(&w);
    let panel = board
        .items
        .iter()
        .find(|item| item.appearance == Appearance::Card)
        .unwrap()
        .rect;
    assert!((panel.x - (board.bounds.right() - panel.right())).abs() < 1.);
    assert!(panel.height < board.bounds.height);
    let view = board.work_scroll.as_ref().unwrap();
    assert_eq!(view.max_offset, 0.);
    assert!(panel.contains(view.viewport.x, view.viewport.y));
    assert!(panel.contains(view.viewport.right(), view.viewport.bottom()));
    for label in [
        board_copy::FIRST_RUN_TITLE.to_string(),
        board_copy::FIRST_RUN_BODY.to_string(),
        board_copy::first_run_step(1),
        board_copy::first_run_step(2),
        board_copy::first_run_step(3),
        board_copy::FIRST_RUN_ALREADY.to_string(),
    ] {
        assert!(shown(&w, &label), "{label}: {:?}", labels(&w));
    }
    let start: Vec<_> = board
        .items
        .iter()
        .filter(|item| item.action == Some(Action::Team(TeamAction::Open(DraftMode::Team))))
        .collect();
    assert!(
        start
            .iter()
            .any(|item| item.label == agent_team::START_A_TEAM
                && item.appearance == Appearance::Primary),
        "step 1's Start a team is the highlighted action"
    );
    assert!(
        board
            .items
            .iter()
            .any(|item| item.label == board_copy::ADD_AN_OPEN_TERMINAL
                && matches!(item.action, Some(Action::Edit(EditorKind::Join(_))))),
        "an open Agent terminal can be added from the panel"
    );
    // The panel stands in for the regions.
    assert!(board.team_scroll.is_none());
    assert!(board.conversation_scroll.is_none());
    for region in [
        board_copy::REGION_NEEDS_YOU,
        board_copy::REGION_CONVERSATION,
    ] {
        assert!(!shown(&w, region), "{region} waits for an agent");
    }
}

#[test]
fn the_first_run_panel_goes_once_an_agent_is_on_the_board() {
    let (mut w, _) = empty_board("First agent");
    assert!(shown(&w, board_copy::FIRST_RUN_TITLE));
    let pane = w.app.state.workspaces[0].panes[0];
    w.app
        .state
        .agent_board
        .snapshot
        .as_mut()
        .unwrap()
        .participants
        .push(member("lead", pane, true));
    assert!(!shown(&w, board_copy::FIRST_RUN_TITLE));
    assert!(rendered_board(&w).team_scroll.is_some());

    // A running team keeps the regions too, even with no one on the board yet.
    let snapshot = w.app.state.agent_board.snapshot.as_mut().unwrap();
    snapshot.participants.clear();
    snapshot.team = Some(running_team(&[]));
    assert!(!shown(&w, board_copy::FIRST_RUN_TITLE));
}

#[test]
fn new_goal_keeps_create_goal_directly_under_its_fields() {
    let mut w = Workbench::new();
    let ws = workspace("Create goal");
    let lead = ws.panes[0].id;
    start_managed_board(
        &mut w,
        ws,
        daedalus_proto::agent_plan::Board {
            participants: vec![member("lead", lead, true)],
            ..Default::default()
        },
    );
    let panel = &mut w.app.state.agent_board;
    panel.supported = true;
    panel.snapshot = Some(Board {
        orchestrator: Some("lead".into()),
        participants: vec![member("lead", lead, true)],
        ..Default::default()
    });
    w.app
        .activate_agent_board(Action::Plan(PlanAction::NewGoal));
    w.app.commit_text("Ship the release".into());
    let session = w.app.state.agent_board.editor.as_ref().unwrap().session;
    w.app
        .activate_agent_board(Action::Plan(PlanAction::GoalLeadPicker(session)));
    w.app
        .activate_agent_board(Action::Plan(PlanAction::SelectLead(session, "lead".into())));
    let board = rendered_board(&w);
    let create = board
        .items
        .iter()
        .find(|item| item.label == "Create goal")
        .expect("Create goal shows");
    assert!(
        board
            .editor_footer
            .is_none_or(|footer| !footer.contains(create.rect.x + 1., create.rect.y + 1.)),
        "Create goal is not pinned to the drawer's foot"
    );
    // It follows the last field: nothing sits between them.
    let last_field = board
        .items
        .iter()
        .filter(|item| item.rect.y < create.rect.y)
        .filter(|item| board.region_of(item) == daedalus_ui::agent_board::Region::Drawer)
        .map(|item| item.rect.bottom())
        .fold(0., f32::max);
    assert!(
        create.rect.y - last_field < 12.,
        "Create goal sits under the fields ({} vs {last_field})",
        create.rect.y
    );
}

// Fix round 1.

/// A finished start: every agent but `failed` started.
fn started_reply(failed: Option<&str>) -> Reply {
    let members: Vec<&str> = ["lead", "builder-1", "builder-2"]
        .into_iter()
        .filter(|name| Some(*name) != failed)
        .collect();
    Reply::Started {
        team: Some(running_team(&members)),
        outcomes: ["lead", "builder-1", "builder-2"]
            .into_iter()
            .map(|name| AgentOutcome {
                spec: spec(name, "Builder", name == "lead"),
                error: (Some(name) == failed).then(|| "the terminal did not open".into()),
                pane: None,
            })
            .collect(),
        goal_error: None,
        team_error: None,
    }
}

fn narrow(w: &Workbench) -> daedalus_ui::agent_board::BoardLayout {
    daedalus_ui::agent_board::layout(
        &w.app.state,
        daedalus_ui::layout::Rect::new(0., 0., 1100., 700.),
        1.,
    )
}

#[test]
fn the_first_run_panel_returns_after_stop_team_leaves_no_agents() {
    let mut w = Workbench::new();
    let ws = workspace("Stop to empty");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = team_board(&w, &["lead", "builder-1"]);
    show_board(&mut w, id, board);
    assert!(!shown(&w, board_copy::FIRST_RUN_TITLE));
    w.app.activate_agent_board(stop_action(&w));
    w.app.activate_agent_board(Action::Team(TeamAction::Stop));
    let (ticket, _) = team_command(&w);
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Stopped {
            outcomes: Vec::new(),
        },
    );
    // History does not keep the regions: with no agents, no team and no live work the
    // panel is back, though the board remembers who left.
    let left = Board {
        recent: vec![daedalus_proto::agent_bus::Event {
            sequence: 1,
            at_ms: 0,
            kind: daedalus_proto::agent_bus::EventKind::ParticipantLeft {
                name: "builder-1".into(),
            },
        }],
        ..Board::default()
    };
    w.app
        .state
        .agent_board
        .timeline
        .extend(left.recent.iter().cloned());
    answer_poll(&mut w, id, left);
    assert!(
        !w.app
            .state
            .agent_board
            .snapshot
            .as_ref()
            .unwrap()
            .recent
            .is_empty()
    );
    assert!(!w.app.state.agent_board.timeline.is_empty());
    assert!(shown(&w, board_copy::FIRST_RUN_TITLE));
}

#[test]
fn live_work_without_agents_keeps_the_regions() {
    let task = |goal: &str| daedalus_proto::agent_bus::Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder-1".into(),
        goal: goal.into(),
        done_when: String::new(),
        artifacts: Vec::new(),
        claimed: false,
        claimed_at_ms: None,
        created_at_ms: 0,
    };
    for board in [
        Board {
            proposals: vec![task("Waiting for approval")],
            ..Board::default()
        },
        Board {
            tasks: vec![task("Left behind")],
            ..Board::default()
        },
    ] {
        let mut w = Workbench::new();
        let ws = workspace("Live work");
        let id = ws.id;
        w.app.state.set_workspaces(vec![ws]);
        show_board(&mut w, id, board);
        assert!(!shown(&w, board_copy::FIRST_RUN_TITLE));
        assert!(rendered_board(&w).work_scroll.is_some());
    }
}

#[test]
fn closing_stop_team_or_the_start_dialog_from_more_actions_returns_focus_to_the_menu() {
    let mut w = Workbench::new();
    let ws = workspace("Narrow focus");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    // Propose task, then the team actions: under 1200 px Stop team waits in the menu.
    w.app.state.agent_board.plans_supported = false;
    let board = team_board(&w, &["lead", "builder-1"]);
    show_board(&mut w, id, board);
    let menu = Action::Popover(Some(Popover::MoreActions));
    let stop = Action::Team(TeamAction::ConfirmStop(true));
    assert!(
        narrow(&w)
            .items
            .iter()
            .all(|item| item.action.as_ref() != Some(&stop))
    );
    w.app.activate_agent_board(menu.clone());
    w.app.activate_agent_board(stop.clone());
    w.app
        .activate_agent_board(Action::Team(TeamAction::ConfirmStop(false)));
    let focused = w.app.state.agent_board.focused.clone();
    assert_eq!(
        narrow(&w).header_focus(focused.as_ref()),
        Some(menu.clone()),
        "Cancel lands on More actions, which holds Stop team"
    );

    // Add an agent sits in the menu beside Propose task and Start a team.
    let lone = Board {
        orchestrator: Some("lead".into()),
        participants: vec![member("lead", w.app.state.workspaces[0].panes[0], true)],
        ..Board::default()
    };
    w.app.state.agent_board.snapshot = Some(lone);
    w.app.state.agent_board.focused = Some(menu.clone());
    w.app.activate_agent_board(menu.clone());
    w.app
        .activate_agent_board(Action::Team(TeamAction::Open(DraftMode::AddAgent)));
    let (ticket, _) = team_command(&w);
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Shapes {
            builtin: agent_team::builtin_shapes(),
            saved: Vec::new(),
        },
    );
    w.app.activate_agent_board(Action::Team(TeamAction::Close));
    let focused = w.app.state.agent_board.focused.clone();
    assert_eq!(narrow(&w).header_focus(focused.as_ref()), Some(menu));
}

#[test]
fn a_start_in_flight_survives_closing_the_dialog() {
    let (mut w, id) = empty_board("In flight");
    open_dialog(&mut w, id, DraftMode::Team);
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    let (ticket, request) = team_command(&w);
    assert!(matches!(request, ActionRequest::TeamStart { .. }));
    w.app.activate_agent_board(Action::Team(TeamAction::Close));
    // Reopened while the start runs, Start sends nothing more.
    w.app
        .activate_agent_board(Action::Team(TeamAction::Open(DraftMode::Team)));
    let (_, read) = team_command(&w);
    assert_eq!(read, ActionRequest::TeamShapes {});
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    no_team_command(&w);
    w.app.activate_agent_board(Action::Team(TeamAction::Close));
    // The reply after Close still reads the board, and its outcomes show on reopening.
    team_reply(&mut w, id, ticket, started_reply(Some("builder-2")));
    assert!(w.commands.try_iter().any(|command| matches!(
        command,
        UiCommand::AgentBoard {
            request: Request::Board | Request::Timeline { .. },
            ..
        }
    )));
    w.app
        .activate_agent_board(Action::Team(TeamAction::Open(DraftMode::Team)));
    assert!(shown(&w, "builder-2 · Failed · the terminal did not open"));
    assert!(shown(&w, agent_team::RETRY_FAILED));
}

#[test]
fn enter_in_shape_name_saves_the_shape_and_never_starts_agents() {
    let (mut w, id) = empty_board("Enter");
    open_dialog(&mut w, id, DraftMode::Team);
    let enter = |w: &mut Workbench| {
        w.app
            .agent_board_key(&Key::Named(NamedKey::Enter), None, false);
    };
    w.app
        .activate_agent_board(Action::Team(TeamAction::Field(TeamField::ShapeName)));
    w.app.commit_text("Pair".into());
    enter(&mut w);
    let (_, request) = team_command(&w);
    assert!(
        matches!(&request, ActionRequest::TeamShapeSave { shape } if shape.name == "Pair"),
        "{request:?}"
    );
    for field in [
        TeamField::Name(0),
        TeamField::Role(0),
        TeamField::Model(0),
        TeamField::Goal,
    ] {
        w.app
            .activate_agent_board(Action::Team(TeamAction::Field(field)));
        enter(&mut w);
        no_team_command(&w);
    }
}

#[test]
fn delete_shape_asks_first_then_clears_the_shape() {
    let (mut w, id) = empty_board("Delete shape");
    open_dialog(&mut w, id, DraftMode::Team);
    let saved = agent_team::TeamShape {
        name: "Pair".into(),
        rows: agent_team::builtin_shapes()[0].rows.clone(),
    };
    w.app.state.agent_board.team_shapes = Some(daedalus_ui::agent_board::TeamShapes {
        builtin: agent_team::builtin_shapes(),
        saved: vec![saved],
    });
    w.app
        .activate_agent_board(Action::Team(TeamAction::Shape("Pair".into())));
    w.app
        .activate_agent_board(item(&w, agent_team::DELETE_SHAPE).action.unwrap());
    no_team_command(&w);
    let confirm = agent_team::delete_shape_confirm("Pair");
    assert!(shown(&w, &confirm));
    assert!(shown(&w, board_copy::KEEP));
    // Keep steps back without deleting.
    w.app
        .activate_agent_board(item(&w, board_copy::KEEP).action.unwrap());
    no_team_command(&w);
    assert!(!shown(&w, &confirm));
    w.app
        .activate_agent_board(item(&w, agent_team::DELETE_SHAPE).action.unwrap());
    w.app
        .activate_agent_board(item(&w, &confirm).action.unwrap());
    let (ticket, request) = team_command(&w);
    assert_eq!(
        request,
        ActionRequest::TeamShapeDelete {
            name: "Pair".into()
        }
    );
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Shapes {
            builtin: agent_team::builtin_shapes(),
            saved: Vec::new(),
        },
    );
    assert_eq!(
        w.app.state.agent_board.team_draft.as_ref().unwrap().shape,
        ""
    );
}

#[test]
fn names_the_person_typed_survive_role_and_count_changes() {
    let (mut w, id) = empty_board("Typed names");
    open_dialog(&mut w, id, DraftMode::Team);
    assert_eq!(draft_names(&w), ["lead", "builder-1", "builder-2"]);
    w.app
        .activate_agent_board(Action::Team(TeamAction::SetName(1, "ada".into())));
    w.app.activate_agent_board(Action::Team(TeamAction::SetRow(
        1,
        RowField::Count,
        "3".into(),
    )));
    let names = draft_names(&w);
    assert_eq!(names.len(), 4);
    assert_eq!(names[1], "ada");
    assert!(names[2].starts_with("builder"), "{names:?}");
    w.app.activate_agent_board(Action::Team(TeamAction::SetRow(
        1,
        RowField::Role,
        "Tester".into(),
    )));
    let names = draft_names(&w);
    assert_eq!(names[1], "ada");
    assert!(names[2].starts_with("tester"), "{names:?}");
    // A name typed in the field counts as typed too.
    w.app.activate_agent_board(Action::Team(TeamAction::SetText(
        TeamField::Name(0),
        "boss".into(),
    )));
    w.app.activate_agent_board(Action::Team(TeamAction::SetRow(
        0,
        RowField::Role,
        "Chief".into(),
    )));
    assert_eq!(draft_names(&w)[0], "boss");
}

#[test]
fn switching_mode_after_a_start_offers_start_again() {
    let (mut w, id) = empty_board("Mode after start");
    open_dialog(&mut w, id, DraftMode::Team);
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    let (ticket, _) = team_command(&w);
    team_reply(&mut w, id, ticket, started_reply(None));
    assert!(!shown(&w, agent_team::START));
    w.app
        .activate_agent_board(Action::Team(TeamAction::Mode(DraftMode::AddAgent)));
    assert!(shown(&w, agent_team::START));
}

#[test]
fn retry_from_an_agent_request_answers_the_request() {
    let mut w = Workbench::new();
    let ws = workspace("Request retry");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let request = uuid::Uuid::new_v4();
    let mut board = team_board(&w, &["lead"]);
    board.agent_requests = vec![agent_team::AgentRequest {
        id: request,
        from: "lead".into(),
        role: "Reviewer".into(),
        client: AgentClient::Claude,
        model: None,
        reason: "a second pair of eyes".into(),
        requested_at_ms: 0,
    }];
    show_board(&mut w, id, board);
    w.app
        .activate_agent_board(Action::Team(TeamAction::OpenFromRequest(request)));
    let (ticket, _) = team_command(&w);
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Shapes {
            builtin: agent_team::builtin_shapes(),
            saved: Vec::new(),
        },
    );
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    let (ticket, sent) = team_command(&w);
    assert!(
        matches!(sent, ActionRequest::AgentRequestStart { .. }),
        "{sent:?}"
    );
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Started {
            team: None,
            outcomes: vec![AgentOutcome {
                spec: spec("reviewer", "Reviewer", false),
                error: Some("the terminal did not open".into()),
                pane: None,
            }],
            goal_error: None,
            team_error: None,
        },
    );
    w.app
        .activate_agent_board(Action::Team(TeamAction::RetryFailed));
    let (_, retry) = team_command(&w);
    assert!(
        matches!(&retry, ActionRequest::AgentRequestStart { request: asked, .. } if *asked == request),
        "{retry:?}"
    );
}

#[test]
fn new_goal_that_cannot_open_keeps_add_agents_to_the_team() {
    let mut w = Workbench::new();
    let ws = workspace("No goals here");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = team_board(&w, &["lead", "builder-1"]);
    show_board(&mut w, id, board);
    open_dialog(&mut w, id, DraftMode::AddToTeam);
    w.app
        .activate_agent_board(Action::Team(TeamAction::Mode(DraftMode::NewGoal)));
    assert_eq!(
        w.app.state.agent_board.team_draft.as_ref().unwrap().mode,
        DraftMode::AddToTeam
    );
}
