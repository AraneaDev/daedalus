//! A lead's agent requests in Needs you, and the Worktrees section under the Team column.

use super::*;
use daedalus_proto::agent_team::{AgentRequest, KeptWorktree, WorktreeStatus};
use daedalus_ui::agent_board::{RequestAction, WorktreeAction};
use std::path::PathBuf;

// The daemon's words show as the detail under the proto heading (re-pinned: heading added).
const DETAIL_SHOWN: &str = "Could not read the worktrees. The worktrees could not be read.";

fn request(role: &str, reason: &str) -> AgentRequest {
    AgentRequest {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        role: role.into(),
        client: AgentClient::Claude,
        model: Some("haiku".into()),
        reason: reason.into(),
        requested_at_ms: 0,
    }
}

fn status(agent: &str, on_board: bool, changes: &[&str], ahead: u32) -> WorktreeStatus {
    WorktreeStatus {
        registration_id: None,
        created_at_ms: 0,
        path: PathBuf::from(format!("/w/{agent}")),
        branch: format!("team/{agent}"),
        base_branch: "master".into(),
        agent: agent.into(),
        agent_on_board: on_board,
        agent_pane: None,
        uncommitted: changes.len() as u32,
        changes: changes.iter().map(|path| path.to_string()).collect(),
        ahead,
        merged: ahead == 0,
        error: None,
    }
}

/// The team worktrees read a board refresh sent, answered with `worktrees`.
fn answer_worktrees(w: &mut Workbench, id: WorkspaceId, worktrees: Vec<WorktreeStatus>) {
    let ticket = w
        .commands
        .try_iter()
        .find_map(|command| match command {
            UiCommand::AgentTeam {
                workspace_id,
                ticket,
                request: ActionRequest::TeamWorktrees { workspace_id: read },
                ..
            } if workspace_id == id && read == id => Some(ticket),
            _ => None,
        })
        .expect("a board refresh reads the team worktrees");
    team_reply(w, id, ticket, Reply::Worktrees { worktrees });
}

/// A running team with `requests` waiting, on the board.
fn board_with_requests(requests: &[AgentRequest]) -> (Workbench, WorkspaceId, Board) {
    let mut w = Workbench::new();
    let ws = workspace("Requests");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let mut board = team_board(&w, &["lead", "builder-1"]);
    board.agent_requests = requests.to_vec();
    show_board(&mut w, id, board.clone());
    answer_worktrees(&mut w, id, Vec::new());
    (w, id, board)
}

/// A running team whose worktrees are `worktrees`.
fn board_with_worktrees(worktrees: Vec<WorktreeStatus>) -> (Workbench, WorkspaceId) {
    let mut w = Workbench::new();
    let ws = workspace("Worktrees");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = team_board(&w, &["lead", "builder-1"]);
    show_board(&mut w, id, board);
    answer_worktrees(&mut w, id, worktrees);
    (w, id)
}

/// The control whose action is `action`.
fn control_for(w: &Workbench, action: &Action) -> daedalus_ui::agent_board::Item {
    rendered_board(w)
        .items
        .into_iter()
        .find(|item| item.action.as_ref() == Some(action))
        .unwrap_or_else(|| panic!("no control for {action:?}: {:?}", labels(w)))
}

/// The next board refresh, answered with `board`.
fn refresh(w: &mut Workbench, id: WorkspaceId, board: Board) {
    w.app
        .poll_agent_board(w.app.agent_board_deadline().unwrap());
    answer_poll(w, id, board);
}

fn started(team: Option<Team>) -> Reply {
    Reply::Started {
        team,
        outcomes: Vec::new(),
        goal_error: None,
        team_error: None,
    }
}

#[test]
fn an_agent_request_waits_in_needs_you_with_start_change_and_decline() {
    let first = request("docs", "Docs lag");
    let second = request("reviewer", "Needs a second pair of eyes");
    let (mut w, id, _) = board_with_requests(&[first.clone(), second.clone()]);
    assert!(
        shown(
            &w,
            "lead wants another agent: Claude · haiku as docs (1 of 2 extra)"
        ),
        "{:?}",
        labels(&w)
    );
    assert!(shown(&w, "Reason: Docs lag"));
    assert!(shown(
        &w,
        "lead wants another agent: Claude · haiku as reviewer (2 of 2 extra)"
    ));
    // Requests lead the band, each with its decisions on the row.
    let band = daedalus_ui::agent_board::needs_you_controls(&w.app.state);
    assert_eq!(band.len(), 2);
    for label in [
        agent_team::CHANGE_REQUEST,
        agent_team::DECLINE,
        agent_team::START_IT,
    ] {
        assert!(shown(&w, label), "{label}: {:?}", labels(&w));
    }
    assert!(!labels(&w).iter().any(|label| label == "Review request"));

    // Start it starts the agent the lead asked for.
    let start = Action::AgentRequest(RequestAction::Start(first.id));
    w.app
        .activate_agent_board(control_for(&w, &start).action.unwrap());
    let (ticket, sent) = team_command(&w);
    assert_eq!(
        sent,
        ActionRequest::AgentRequestStart {
            workspace_id: id,
            request: first.id,
            agent: None,
            cols: 80,
            rows: 24,
        }
    );
    team_reply(&mut w, id, ticket, started(None));
    assert!(
        !shown(&w, "Reason: Docs lag"),
        "the answered request leaves"
    );

    // Decline asks for an optional reason on the row, then sends it.
    let decline = Action::AgentRequest(RequestAction::Decline(second.id));
    w.app
        .activate_agent_board(control_for(&w, &decline).action.unwrap());
    no_team_command(&w);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::AgentRequest(RequestAction::ReasonField))
    );
    assert!(shown(&w, agent_team::DECLINE_REASON), "{:?}", labels(&w));
    assert!(shown(&w, agent_team::CANCEL));
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::SetReason(
            "Not now".into(),
        )));
    let send = Action::AgentRequest(RequestAction::SendDecline);
    assert_eq!(control_for(&w, &send).label, agent_team::DECLINE);
    w.app.activate_agent_board(send);
    let (ticket, sent) = team_command(&w);
    assert_eq!(
        sent,
        ActionRequest::AgentRequestDecline {
            workspace_id: id,
            request: second.id,
            reason: Some("Not now".into()),
        }
    );
    team_reply(&mut w, id, ticket, Reply::Declined);
    assert_eq!(w.app.state.agent_board.decline_draft, None);
    assert!(!shown(&w, agent_team::DECLINE_REASON));

    // Change… opens Add an agent with what the lead asked for.
    let third = request("docs", "Docs lag");
    let (mut w, id, _) = board_with_requests(std::slice::from_ref(&third));
    let change = item(&w, agent_team::CHANGE_REQUEST).action.unwrap();
    w.app.activate_agent_board(change);
    let (ticket, sent) = team_command(&w);
    assert_eq!(sent, ActionRequest::TeamShapes {});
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
    assert_eq!(draft.request, Some(third.id));
    assert_eq!(draft.rows[0].client, AgentClient::Claude);
    assert_eq!(draft.rows[0].model.as_deref(), Some("haiku"));
    assert_eq!(draft.rows[0].role, "docs");
}

#[test]
fn an_answered_or_vanished_request_is_not_sent_twice() {
    let asked = request("docs", "Docs lag");
    let other = request("reviewer", "Reviews");
    let (mut w, id, board) = board_with_requests(&[asked.clone(), other.clone()]);
    let start = Action::AgentRequest(RequestAction::Start(asked.id));
    w.app.focus_agent_board(start.clone());
    w.app.activate_agent_board(start.clone());
    let (ticket, _) = team_command(&w);
    // A second click, or another answer, while the first is on its way does nothing.
    w.app.activate_agent_board(start.clone());
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::Start(other.id)));
    no_team_command(&w);

    // Answered: the row leaves, focus moves to the next request, and the board refreshes.
    team_reply(&mut w, id, ticket, started(None));
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(daedalus_ui::agent_board::needs_you_controls(&w.app.state)[0].clone())
    );
    assert!(!shown(&w, "Reason: Docs lag"));
    assert!(matches!(w.command(), UiCommand::AgentBoard { .. }));
    w.app.activate_agent_board(start);
    no_team_command(&w);

    // A request the board no longer lists is not sent.
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::Start(
            uuid::Uuid::new_v4(),
        )));
    no_team_command(&w);

    // A refusal keeps the request and says why.
    let mut refused = board.clone();
    refused.agent_requests = vec![other.clone()];
    w.app.state.agent_board.snapshot = Some(refused);
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::Start(other.id)));
    let (ticket, _) = team_command(&w);
    w.app.handle_daemon_event(UiEvent::AgentTeam {
        workspace_id: id,
        ticket,
        result: Box::new(Err("No extra agents are left.".into())),
    });
    assert!(shown(&w, "Reason: Reviews"));
    assert_eq!(
        w.app.state.agent_board.notice,
        Some(("No extra agents are left.".into(), true))
    );
}

/// Opens Add an agent from `asked`'s "Change…", answering the shapes read it sends.
fn change_request(w: &mut Workbench, id: WorkspaceId, asked: &AgentRequest) {
    w.app
        .activate_agent_board(Action::Team(TeamAction::OpenFromRequest(asked.id)));
    let (ticket, sent) = team_command(w);
    assert_eq!(sent, ActionRequest::TeamShapes {});
    team_reply(
        w,
        id,
        ticket,
        Reply::Shapes {
            builtin: agent_team::builtin_shapes(),
            saved: Vec::new(),
        },
    );
    assert_eq!(
        w.app.state.agent_board.team_draft.as_ref().unwrap().request,
        Some(asked.id)
    );
}

#[test]
fn a_request_answered_from_the_dialog_cannot_be_answered_from_its_row() {
    let asked = request("docs", "Docs lag");
    let (mut w, id, _) = board_with_requests(std::slice::from_ref(&asked));
    change_request(&mut w, id, &asked);
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    let (ticket, sent) = team_command(&w);
    assert!(
        matches!(sent, ActionRequest::AgentRequestStart { request, .. } if request == asked.id)
    );

    // While the dialog's start is on its way, the row answers nothing.
    let start = Action::AgentRequest(RequestAction::Start(asked.id));
    w.app.activate_agent_board(start.clone());
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::Decline(asked.id)));
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::SendDecline));
    no_team_command(&w);
    assert_eq!(w.app.state.agent_board.decline_draft, None);

    // Started: the request leaves the board at once, and the row answers nothing.
    team_reply(&mut w, id, ticket, started(None));
    assert!(!shown(&w, "Reason: Docs lag"), "{:?}", labels(&w));
    w.app.activate_agent_board(start);
    no_team_command(&w);
}

#[test]
fn a_request_answered_from_its_row_cannot_be_answered_from_the_dialog() {
    let asked = request("docs", "Docs lag");
    let (mut w, id, _) = board_with_requests(std::slice::from_ref(&asked));
    // The dialog is open on the request when the row's Start it goes.
    change_request(&mut w, id, &asked);
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::Start(asked.id)));
    let (ticket, _) = team_command(&w);
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    no_team_command(&w);

    // Change… on a request being answered opens nothing.
    w.app.activate_agent_board(Action::Team(TeamAction::Close));
    w.app
        .activate_agent_board(Action::Team(TeamAction::OpenFromRequest(asked.id)));
    no_team_command(&w);

    // Answered: neither path sends it again.
    team_reply(&mut w, id, ticket, started(None));
    w.app
        .activate_agent_board(Action::Team(TeamAction::OpenFromRequest(asked.id)));
    w.app.activate_agent_board(Action::Team(TeamAction::Submit));
    no_team_command(&w);
}

#[test]
fn a_refresh_that_drops_a_request_being_declined_closes_its_reason_field() {
    let first = request("docs", "Docs lag");
    let second = request("reviewer", "Reviews");
    let (mut w, id, board) = board_with_requests(&[first.clone(), second.clone()]);
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::Decline(first.id)));
    assert!(w.app.state.agent_board.decline_draft.is_some());

    // The lead's first request went elsewhere: focus moves to the next row.
    let mut later = board.clone();
    later.agent_requests = vec![second.clone()];
    refresh(&mut w, id, later.clone());
    assert_eq!(w.app.state.agent_board.decline_draft, None);
    assert!(!shown(&w, agent_team::DECLINE_REASON));
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(daedalus_ui::agent_board::needs_you_controls(&w.app.state)[0].clone())
    );

    // The last one goes too: focus returns to the region.
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::Decline(second.id)));
    let mut empty = later;
    empty.agent_requests.clear();
    refresh(&mut w, id, empty);
    assert_eq!(w.app.state.agent_board.decline_draft, None);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(w.app.state.agent_board.region_focus())
    );
}

#[test]
fn a_failed_worktrees_read_is_shown_until_a_read_succeeds() {
    let mut w = Workbench::new();
    let ws = workspace("Worktrees");
    let id = ws.id;
    w.app.state.set_workspaces(vec![ws]);
    let board = team_board(&w, &["lead", "builder-1"]);
    show_board(&mut w, id, board.clone());
    let failed = |w: &mut Workbench| {
        let ticket = w
            .commands
            .try_iter()
            .find_map(|command| match command {
                UiCommand::AgentTeam {
                    ticket,
                    request: ActionRequest::TeamWorktrees { .. },
                    ..
                } => Some(ticket),
                _ => None,
            })
            .expect("a worktrees read");
        w.app.handle_daemon_event(UiEvent::AgentTeam {
            workspace_id: id,
            ticket,
            result: Box::new(Err("The worktrees could not be read.".into())),
        });
    };
    failed(&mut w);
    assert!(shown(&w, agent_team::WORKTREES), "{:?}", labels(&w));
    assert!(shown(&w, DETAIL_SHOWN), "{:?}", labels(&w));

    // A list read later replaces it; a failure after that says so above the list.
    refresh(&mut w, id, board.clone());
    answer_worktrees(&mut w, id, vec![status("builder-1", true, &["a.rs"], 0)]);
    assert!(!shown(&w, DETAIL_SHOWN));
    assert!(shown(&w, "/w/builder-1"));
    refresh(&mut w, id, board.clone());
    failed(&mut w);
    assert!(shown(&w, "/w/builder-1"));
    assert!(shown(&w, DETAIL_SHOWN));
    // The same failure again changes nothing.
    let before = labels(&w);
    refresh(&mut w, id, board);
    failed(&mut w);
    assert_eq!(labels(&w), before);
}

#[test]
fn the_worktrees_section_lists_branch_agent_changes_and_commits_ahead() {
    let (w, _) = board_with_worktrees(vec![
        status("builder-1", true, &["src/a.rs", "b.rs", "c.rs"], 1),
        status("builder-2", false, &[], 0),
    ]);
    assert!(shown(&w, "Worktrees · 2"), "{:?}", labels(&w));
    assert!(shown(
        &w,
        "team/builder-1 · builder-1 (on the board) · 3 uncommitted changes · 1 commit ahead of master"
    ));
    assert!(shown(
        &w,
        "team/builder-2 · builder-2 · no uncommitted changes · 0 commits ahead of master"
    ));
    assert!(shown(&w, "/w/builder-1"));
    let copy = control_for(
        &w,
        &Action::Worktree(WorktreeAction::CopyPath("/w/builder-1".into())),
    );
    assert_eq!(copy.label, agent_team::COPY_PATH);
    let remove = control_for(
        &w,
        &Action::Worktree(WorktreeAction::Remove("/w/builder-1".into())),
    );
    assert_eq!(remove.label, agent_team::REMOVE);
    assert!(shown(&w, agent_team::REMOVE_ALL_CLEAN));

    // The section sits at the bottom of the Team column, under the agents.
    let layout = rendered_board(&w);
    let heading = control_for(&w, &Action::Worktree(WorktreeAction::Toggle));
    let last_card = layout
        .items
        .iter()
        .rfind(|item| item.label == board_copy::DETAILS)
        .unwrap();
    assert!(heading.rect.y > last_card.rect.y);
    assert_eq!(
        layout.region_of(&heading),
        daedalus_ui::agent_board::Region::Team
    );
}

#[test]
fn the_worktrees_section_is_collapsed_when_every_worktree_is_clean() {
    let clean = vec![
        status("builder-1", true, &[], 0),
        status("builder-2", false, &[], 0),
    ];
    let (mut w, id) = board_with_worktrees(clean.clone());
    let board = w.app.state.agent_board.snapshot.clone().unwrap();
    assert!(shown(&w, "Worktrees · 2"));
    assert!(!shown(&w, "/w/builder-1"), "collapsed: {:?}", labels(&w));
    assert!(!shown(&w, agent_team::REMOVE_ALL_CLEAN));

    let toggle = Action::Worktree(WorktreeAction::Toggle);
    w.app.activate_agent_board(toggle.clone());
    assert!(shown(&w, "/w/builder-1"));
    assert_eq!(w.app.state.agent_board.focused, Some(toggle));

    // The same list on the next refresh keeps the section as the person left it.
    refresh(&mut w, id, board.clone());
    answer_worktrees(&mut w, id, clean);
    assert!(shown(&w, "/w/builder-1"));

    // A worktree with changes opens the section again.
    refresh(&mut w, id, board.clone());
    answer_worktrees(
        &mut w,
        id,
        vec![
            status("builder-1", true, &["a.rs"], 0),
            status("builder-2", false, &[], 0),
        ],
    );
    assert!(shown(&w, "/w/builder-1"));
    // No worktrees: no section.
    refresh(&mut w, id, board.clone());
    answer_worktrees(&mut w, id, Vec::new());
    assert!(
        !labels(&w)
            .iter()
            .any(|label| label.starts_with("Worktrees"))
    );
}

#[test]
fn replacing_a_worktree_at_the_same_path_closes_its_removal_dialog() {
    let mut row = status("builder-1", true, &["notes.md"], 0);
    row.registration_id = Some(uuid::Uuid::new_v4());
    let (mut w, id) = board_with_worktrees(vec![row.clone()]);
    let board = w.app.state.agent_board.snapshot.clone().unwrap();
    w.app
        .activate_agent_board(Action::Worktree(WorktreeAction::Remove(row.path.clone())));
    assert!(w.app.state.agent_board.worktree_removal.is_some());
    row.registration_id = Some(uuid::Uuid::new_v4());
    refresh(&mut w, id, board);
    answer_worktrees(&mut w, id, vec![row]);
    assert_eq!(w.app.state.agent_board.popover, None);
    assert_eq!(w.app.state.agent_board.worktree_removal, None);
    no_team_command(&w);
}

#[test]
fn removing_a_dirty_worktree_names_its_changes_and_sends_them_as_confirmed() {
    let path = PathBuf::from("/w/builder-2");
    let unmerged_branch = WorktreeStatus {
        merged: false,
        ..status("builder-2", false, &["src/a.rs", "notes.md"], 0)
    };
    let reviewed = (&unmerged_branch).into();
    let (mut w, id) = board_with_worktrees(vec![unmerged_branch]);
    let remove = Action::Worktree(WorktreeAction::Remove(path.clone()));
    w.app.focus_agent_board(remove.clone());
    w.app.activate_agent_board(remove.clone());
    no_team_command(&w);
    assert_eq!(
        w.app.state.agent_board.popover,
        Some(Popover::RemoveWorktree)
    );
    for line in [
        "Remove the worktree for builder-2?",
        "It has 2 uncommitted changes: src/a.rs, notes.md. They will be lost.",
        "Ignored files in it are deleted too.",
        agent_team::ALSO_DELETE_BRANCH,
    ] {
        assert!(shown(&w, line), "{line}: {:?}", labels(&w));
    }
    assert!(!shown(
        &w,
        "team/builder-2 is not merged into master. Delete it anyway?"
    ));
    // Assistive tech hears the confirmation as the dialog its opener announces.
    let nodes = access_nodes(&w);
    assert!(
        nodes.contains(&(
            accesskit::Role::Dialog,
            "Remove the worktree for builder-2?".into()
        )),
        "{nodes:?}"
    );
    assert!(!nodes.contains(&(accesskit::Role::Menu, board_copy::MORE_ACTIONS.into())));

    // Escape closes the confirmation and returns focus to the row's Remove.
    assert!(
        w.app
            .agent_board_key(&Key::Named(NamedKey::Escape), None, false)
    );
    assert_eq!(w.app.state.agent_board.popover, None);
    assert_eq!(w.app.state.agent_board.focused, Some(remove.clone()));

    // Deleting an unmerged branch asks once more before Remove goes.
    w.app.activate_agent_board(remove);
    w.app
        .activate_agent_board(Action::Worktree(WorktreeAction::DeleteBranch));
    let unmerged = "team/builder-2 is not merged into master. Delete it anyway?";
    assert!(shown(&w, unmerged), "{:?}", labels(&w));
    let confirm = |delete_branch, confirm_unmerged| {
        Action::Worktree(WorktreeAction::ConfirmRemove {
            path: path.clone(),
            confirmed_changes: vec!["src/a.rs".into(), "notes.md".into()],
            close_agent: false,
            delete_branch,
            confirm_unmerged,
        })
    };
    w.app
        .activate_agent_board(control_for(&w, &confirm(true, false)).action.unwrap());
    no_team_command(&w);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Worktree(WorktreeAction::ConfirmUnmerged))
    );
    w.app
        .activate_agent_board(Action::Worktree(WorktreeAction::ConfirmUnmerged));
    w.app
        .activate_agent_board(control_for(&w, &confirm(true, true)).action.unwrap());
    let (ticket, sent) = team_command(&w);
    assert_eq!(
        sent,
        ActionRequest::TeamWorktreeRemove {
            workspace_id: id,
            reviewed_worktree: Some(reviewed),
            path: path.clone(),
            confirmed_changes: vec!["src/a.rs".into(), "notes.md".into()],
            close_agent: false,
            delete_branch: true,
            confirm_unmerged: true,
        }
    );
    assert_eq!(w.app.state.agent_board.popover, None);
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Removed {
            removed: vec![path],
            kept: Vec::new(),
        },
    );
    // The section reads again once the removal is done.
    answer_worktrees(&mut w, id, Vec::new());
    assert!(!shown(&w, "Worktrees · 1"));
}

#[test]
fn removing_the_worktree_of_an_agent_on_the_board_says_its_terminal_closes() {
    let path = PathBuf::from("/w/builder-1");
    let mut row = status("builder-1", true, &[], 2);
    row.agent_pane = Some(daedalus_proto::PaneId::new());
    let (mut w, id) = board_with_worktrees(vec![row.clone()]);
    let board = w.app.state.agent_board.snapshot.clone().unwrap();
    w.app
        .activate_agent_board(Action::Worktree(WorktreeAction::Remove(path.clone())));
    assert!(w.app.state.agent_board.worktree_removal.is_some());
    row.agent_pane = Some(daedalus_proto::PaneId::new());
    refresh(&mut w, id, board);
    answer_worktrees(&mut w, id, vec![row.clone()]);
    assert_eq!(w.app.state.agent_board.worktree_removal, None);
    no_team_command(&w);
    w.app
        .activate_agent_board(Action::Worktree(WorktreeAction::Remove(path.clone())));
    assert!(
        shown(
            &w,
            "builder-1 is still on the board. Its terminal will be closed first."
        ),
        "{:?}",
        labels(&w)
    );
    let confirm = Action::Worktree(WorktreeAction::ConfirmRemove {
        path: path.clone(),
        confirmed_changes: Vec::new(),
        close_agent: true,
        delete_branch: false,
        confirm_unmerged: false,
    });
    assert_eq!(control_for(&w, &confirm).label, agent_team::REMOVE);
    w.app.activate_agent_board(confirm);
    let (_, sent) = team_command(&w);
    assert_eq!(
        sent,
        ActionRequest::TeamWorktreeRemove {
            workspace_id: id,
            reviewed_worktree: Some((&row).into()),
            path,
            confirmed_changes: Vec::new(),
            close_agent: true,
            delete_branch: false,
            confirm_unmerged: false,
        }
    );
}

#[test]
fn remove_all_clean_sends_one_request() {
    let (mut w, id) = board_with_worktrees(vec![
        status("builder-2", false, &[], 0),
        status("builder-3", false, &[], 0),
        status("builder-1", true, &[], 0),
        status("reviewer", false, &["a.rs"], 0),
    ]);
    // Danger takes two steps: the first click asks, naming what goes.
    let ask = Action::Worktree(WorktreeAction::RemoveAllClean);
    w.app.activate_agent_board(ask.clone());
    no_team_command(&w);
    assert!(
        shown(&w, "Ignored files in them are deleted too."),
        "{:?}",
        labels(&w)
    );
    let confirm = Action::Worktree(WorktreeAction::ConfirmRemoveAllClean);
    // builder-1 is on the board and reviewer has changes: two go.
    assert_eq!(control_for(&w, &confirm).label, "Remove 2 clean worktrees");
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::Worktree(WorktreeAction::Cancel))
    );
    w.app
        .activate_agent_board(Action::Worktree(WorktreeAction::Cancel));
    assert_eq!(w.app.state.agent_board.focused, Some(ask.clone()));
    assert!(!shown(&w, "Remove 2 clean worktrees"));

    w.app.activate_agent_board(ask);
    w.app.activate_agent_board(confirm.clone());
    let (ticket, sent) = team_command(&w);
    assert_eq!(
        sent,
        ActionRequest::TeamWorktreeRemoveClean { workspace_id: id }
    );
    w.app
        .activate_agent_board(Action::Worktree(WorktreeAction::RemoveAllClean));
    w.app.activate_agent_board(confirm);
    no_team_command(&w);
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Removed {
            removed: vec!["/w/builder-2".into(), "/w/builder-3".into()],
            kept: vec![KeptWorktree {
                path: "/w/reviewer".into(),
                reason: "The worktree for reviewer has uncommitted changes.".into(),
            }],
        },
    );
    // What was kept, and why, is said rather than dropped.
    assert_eq!(
        w.app.state.agent_board.notice,
        Some((
            "Kept 1 worktree. reviewer: The worktree for reviewer has uncommitted changes.".into(),
            false
        ))
    );
    answer_worktrees(
        &mut w,
        id,
        vec![
            status("builder-1", true, &[], 0),
            status("reviewer", false, &["a.rs"], 0),
        ],
    );
    assert!(shown(&w, "Worktrees · 2"));
}

#[test]
fn a_started_request_that_could_not_be_recorded_says_so() {
    let asked = request("docs", "Docs lag");
    let (mut w, id, _) = board_with_requests(std::slice::from_ref(&asked));
    w.app
        .activate_agent_board(Action::AgentRequest(RequestAction::Start(asked.id)));
    let (ticket, _) = team_command(&w);
    team_reply(
        &mut w,
        id,
        ticket,
        Reply::Started {
            team: None,
            outcomes: Vec::new(),
            goal_error: None,
            team_error: Some("The agents started, but the team was not recorded.".into()),
        },
    );
    // The agent runs, so the request leaves, but the team error is not dropped.
    assert!(!shown(&w, "Reason: Docs lag"));
    assert_eq!(
        w.app.state.agent_board.notice,
        Some((
            "The agents started, but the team was not recorded.".into(),
            true
        ))
    );
}
