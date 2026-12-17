use super::*;
use daedalus_proto::agent_bus::{Event, EventKind, Outcome, PERSON, Participant};
use daedalus_proto::agent_plan::{
    self, Attempt, PlanStatus, TaskAccess, TaskSpec, TaskStatus as PlanTaskStatus,
};
use daedalus_proto::board_copy::{self, Tone};
use daedalus_proto::{AgentState, PaneId};
use daedalus_ui::agent_board::{Appearance, BoardLayout, Item, Region, layout};
use daedalus_ui::layout::Rect;

/// The board's clock in these tests, so ages never drift across a minute boundary.
const NOW: u64 = 1_765_000_000_000;

fn minutes_ago(minutes: u64) -> u64 {
    NOW - minutes * 60_000
}

/// A workbench whose board reads the fixed clock.
fn board_workbench() -> Workbench {
    let mut w = Workbench::new();
    w.app.state.agent_board.clock = Some(NOW);
    w
}

fn ux_expected(scenario: &str, key: &str) -> String {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
    ))
    .unwrap();
    fixture[scenario]["expected"][key]
        .as_str()
        .unwrap()
        .to_string()
}

fn agent(name: &str, pane: PaneId, online: bool) -> Participant {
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

fn task(goal: &str, to: &str, claimed: bool, at: u64) -> Task {
    Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: to.into(),
        goal: goal.into(),
        done_when: "checks pass".into(),
        artifacts: Vec::new(),
        claimed,
        created_at_ms: at,
        claimed_at_ms: claimed.then_some(at),
    }
}

fn event(sequence: u64, at_ms: u64, kind: EventKind) -> Event {
    Event {
        sequence,
        at_ms,
        kind,
    }
}

fn tall(w: &Workbench) -> BoardLayout {
    layout(&w.app.state, Rect::new(0., 0., 1440., 2400.), 1.)
}

fn in_region(board: &BoardLayout, region: Region) -> Vec<Item> {
    board
        .items
        .iter()
        .filter(|item| board.region_of(item) == region)
        .cloned()
        .collect()
}

fn labels(items: &[Item]) -> Vec<String> {
    items.iter().map(|item| item.label.clone()).collect()
}

fn titles(board: &BoardLayout) -> Vec<String> {
    in_region(board, Region::NeedsYou)
        .into_iter()
        .filter(|item| item.appearance == Appearance::AttentionTitle)
        .map(|item| item.label)
        .collect()
}

fn card<'a>(board: &'a BoardLayout, name: &str) -> &'a Item {
    board
        .items
        .iter()
        .find(|item| {
            matches!(item.appearance, Appearance::AgentCard { .. })
                && item.action == Some(Action::FilterWork(Some(name.into())))
        })
        .unwrap_or_else(|| panic!("no card for {name}"))
}

/// The texts drawn inside an agent's card, top to bottom.
fn card_texts(board: &BoardLayout, name: &str) -> Vec<String> {
    let card = card(board, name).rect;
    let mut items: Vec<&Item> = board
        .items
        .iter()
        .filter(|item| {
            !matches!(item.appearance, Appearance::AgentCard { .. })
                && card.contains(item.rect.x + 1., item.rect.y + 1.)
        })
        .collect();
    // By line, then left to right: a line's items share their middle.
    let line = |item: &Item| ((item.rect.y + item.rect.height / 2.) / 6.).round();
    items.sort_by(|a, b| {
        line(a)
            .total_cmp(&line(b))
            .then(a.rect.x.total_cmp(&b.rect.x))
    });
    items.into_iter().map(|item| item.label.clone()).collect()
}

fn find<'a>(board: &'a BoardLayout, label: &str) -> Option<&'a Item> {
    board.items.iter().find(|item| item.label == label)
}

#[test]
fn cards_show_client_mark_identity_role_state_and_last_line() {
    let mut w = board_workbench();
    let ws = workspace("Cards");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let mut lead = agent("lead", PaneId::new(), true);
    lead.client = Some("claude".into());
    lead.model = Some("Opus 5.5".into());
    let mut builder = agent("builder-1", pane, true);
    builder.client = Some("claude".into());
    builder.model = Some("sonnet".into());
    builder.role = Some("Builder".into());
    builder.agent_state = Some(AgentState::Thinking);
    builder.last_line = Some("cargo test pointer".into());
    builder.last_output_at = Some(minutes_ago(1));
    let mut waiting = agent("builder-2", PaneId::new(), true);
    waiting.client = Some("codex".into());
    waiting.role = Some("Builder".into());
    waiting.agent_state = Some(AgentState::WaitingForApproval);
    waiting.nudges = false;
    let mut reviewer = agent("reviewer", PaneId::new(), false);
    reviewer.client = Some("agy".into());
    reviewer.last_line = Some("hidden while offline".into());
    show_board(
        &mut w,
        id,
        Board {
            // The orchestrator comes first, whatever the board order.
            participants: vec![builder, waiting, reviewer, lead],
            orchestrator: Some("lead".into()),
            tasks: vec![task(
                "Fix selection on resize",
                "builder-1",
                true,
                minutes_ago(14),
            )],
            ..Board::default()
        },
    );
    let board = rendered_board(&w);
    let cards: Vec<_> = board
        .items
        .iter()
        .filter(|item| matches!(item.appearance, Appearance::AgentCard { .. }))
        .collect();
    assert_eq!(
        labels(&cards.iter().map(|item| (*item).clone()).collect::<Vec<_>>()),
        [
            "Show tasks for lead",
            "Show tasks for builder-1",
            "Show tasks for builder-2",
            "Show tasks for reviewer"
        ]
    );
    assert!(
        cards
            .iter()
            .all(|item| board.region_of(item) == Region::Team)
    );
    assert_eq!(
        card(&board, "builder-1").description.as_deref(),
        Some("builder-1, Thinking, Claude · sonnet")
    );

    let lead = card_texts(&board, "lead");
    assert_eq!(lead[..4], ["Claude", "lead", "Idle", "Claude · Opus 5.5"]);
    assert!(lead.contains(&"Lead".into()));
    let builder = card_texts(&board, "builder-1");
    assert_eq!(
        builder[..5],
        [
            "Claude",
            "builder-1",
            "Thinking",
            "Claude · sonnet",
            "Builder · Fix selection on resize · 14m"
        ]
    );
    assert!(builder.contains(&"› cargo test pointer".into()));
    assert!(builder.contains(&"active 1m ago".into()));
    let waiting = card_texts(&board, "builder-2");
    assert_eq!(
        waiting[..5],
        [
            "Codex",
            "builder-2",
            "Needs approval",
            "Nudges off",
            "Codex · default model"
        ]
    );
    let reviewer = card_texts(&board, "reviewer");
    assert_eq!(
        reviewer[..4],
        ["Agy", "reviewer", "Offline", "Agy · model unknown"]
    );
    assert!(!reviewer.iter().any(|text| text.starts_with('›')));
    // The card's first button comes from the shared scenario.
    let primary = |key| ux_expected("board_participants_and_inbox", key);
    assert!(reviewer.contains(&primary("primaryOffline")));
    assert!(builder.contains(&primary("primaryOnline")));

    let mark = |letter| {
        board
            .items
            .iter()
            .filter(|item| item.appearance == Appearance::ClientMark(letter))
            .count()
    };
    assert_eq!((mark('C'), mark('X'), mark('A')), (2, 1, 1));
    let pill = |label: &str| {
        board
            .items
            .iter()
            .find(|item| item.label == label && matches!(item.appearance, Appearance::StatePill(_)))
            .map(|item| item.appearance)
    };
    assert_eq!(pill("Thinking"), Some(Appearance::StatePill(Tone::Working)));
    assert_eq!(
        pill("Needs approval"),
        Some(Appearance::StatePill(Tone::Waiting))
    );
    assert_eq!(pill("Offline"), Some(Appearance::StatePill(Tone::Muted)));
    assert!(
        board
            .items
            .iter()
            .any(|item| item.label == "Nudges off" && item.appearance == Appearance::Pill)
    );
    assert!(board.items.iter().any(
        |item| item.label == "› cargo test pointer" && item.appearance == Appearance::LastLine
    ));
}

#[test]
fn the_team_heading_names_the_running_team_and_its_extra_allowance() {
    use daedalus_proto::agent_team::Team;

    let mut w = board_workbench();
    let ws = workspace("Team heading");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let mut board = Board {
        participants: vec![
            agent("lead", pane, true),
            agent("builder", PaneId::new(), true),
        ],
        orchestrator: Some("lead".into()),
        ..Board::default()
    };
    show_board(&mut w, id, board.clone());
    let team = in_region(&rendered_board(&w), Region::Team);
    assert!(labels(&team).contains(&"Agents · 2".into()));

    board.team = Some(Team {
        id: uuid::Uuid::new_v4(),
        name: "Release".into(),
        members: vec!["lead".into(), "builder".into()],
        extra_agents: 2,
        extra_used: 1,
        started_at_ms: 0,
    });
    w.app.activate_agent_board(Action::CheckBoard);
    let ticket = poll_read(&mut w, id);
    board_reply(&mut w, id, ticket, Ok(board));
    let team = in_region(&rendered_board(&w), Region::Team);
    assert!(labels(&team).contains(&"Team · Release · 2 agents · 1 of 2 extra used".into()));
}

#[test]
fn clicking_a_card_filters_the_work_and_clicking_again_clears_it() {
    let mut w = board_workbench();
    let ws = workspace("Filter");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![
                agent("lead", pane, true),
                agent("builder", PaneId::new(), true),
            ],
            orchestrator: Some("lead".into()),
            tasks: vec![
                task("Write the patch", "builder", false, minutes_ago(3)),
                task("Plan the release", "lead", false, minutes_ago(2)),
            ],
            ..Board::default()
        },
    );
    let work = |w: &Workbench| labels(&in_region(&rendered_board(w), Region::Work));
    assert!(work(&w).contains(&"Write the patch".into()));
    assert!(work(&w).contains(&"Plan the release".into()));

    let builder = card(&rendered_board(&w), "builder").action.clone().unwrap();
    w.app.activate_agent_board(builder.clone());
    assert_eq!(
        w.app.state.agent_board.work_filter.as_deref(),
        Some("builder")
    );
    let board = rendered_board(&w);
    assert_eq!(
        card(&board, "builder").appearance,
        Appearance::AgentCard { selected: true }
    );
    assert!(work(&w).contains(&"Write the patch".into()));
    assert!(!work(&w).contains(&"Plan the release".into()));
    assert!(work(&w).contains(&"Showing tasks for builder".into()));
    let show_all = find(&board, "Show all").unwrap();
    assert_eq!(show_all.action, Some(Action::FilterWork(None)));

    // The same card clears it.
    w.app.activate_agent_board(builder.clone());
    assert_eq!(w.app.state.agent_board.work_filter, None);
    assert!(work(&w).contains(&"Plan the release".into()));
    assert!(!work(&w).contains(&"Showing tasks for builder".into()));

    // So does Show all, which hands focus back to the card.
    w.app.activate_agent_board(builder.clone());
    w.app.activate_agent_board(Action::FilterWork(None));
    assert_eq!(w.app.state.agent_board.work_filter, None);
    assert_eq!(w.app.state.agent_board.focused, Some(builder));
}

/// A board with one item of every kind Needs you lists, in scrambled board order.
fn every_kind_of_decision(w: &mut Workbench) -> (WorkspaceId, Task) {
    let ws = workspace("Needs you order");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let mut waiting = agent("builder-2", PaneId::new(), true);
    waiting.agent_state = Some(AgentState::WaitingForApproval);
    waiting.last_line = Some("Allow this command? (y/n)".into());
    let proposal = task("Review release notes", "reviewer", false, minutes_ago(2));
    let board = Board {
        participants: vec![
            agent("lead", pane, true),
            agent("reviewer", PaneId::new(), true),
            waiting,
            agent("blocked-one", PaneId::new(), true),
            agent("away", PaneId::new(), false),
            agent("docs", PaneId::new(), true),
        ],
        orchestrator: Some("lead".into()),
        proposals: vec![proposal.clone()],
        tasks: vec![task("Collect evidence", "away", false, minutes_ago(9))],
        ..Board::default()
    };
    show_board(w, id, board);
    let panel = &mut w.app.state.agent_board;
    panel.timeline = vec![
        event(
            1,
            minutes_ago(4),
            EventKind::Message {
                from: "docs".into(),
                to: PERSON.into(),
                text: "Ship it tonight?".into(),
            },
        ),
        event(
            2,
            minutes_ago(31),
            EventKind::TaskFinished {
                name: "blocked-one".into(),
                task: uuid::Uuid::new_v4(),
                outcome: Outcome::Blocked,
                result: "Waiting for the API key".into(),
            },
        ),
    ];
    panel.plans_supported = true;
    let mut plan = managed_plan(PlanStatus::AwaitingApproval, PlanTaskStatus::Ready);
    plan.revision = 2;
    panel.plans.board = Some(agent_plan::Board {
        lead: Some("lead".into()),
        active: Some(plan),
        ..Default::default()
    });
    (id, proposal)
}

#[test]
fn needs_you_orders_requests_revisions_proposals_waiting_blocked_then_asks() {
    // Agent requests take the first place in Task 12; every other kind is here.
    let mut w = board_workbench();
    every_kind_of_decision(&mut w);
    w.app.activate_agent_board(Action::ExpandNeedsYou);
    let board = tall(&w);
    assert_eq!(
        titles(&board),
        [
            "Plan revision 2 · 1 task from lead",
            "Review release notes",
            "builder-2 is waiting for approval in its terminal",
            "blocked-one is blocked",
            "away",
            "docs asks",
        ]
    );
    let needs = labels(&in_region(&board, Region::NeedsYou));
    assert!(needs.contains(&"Needs you · 6".into()));
    for text in [
        "From lead → reviewer · proposed 2m ago",
        "Allow this command? (y/n)",
        "31m · Waiting for the API key",
        "Ship it tonight? · 4m ago",
        "Review",
        "Approve revision 2",
        "Review task",
        "Approve task",
        "Open terminal",
        "Follow-up task",
        // The reconnect row keeps its copy; the offline card says Reconnect.
        "Reconnect participant",
        "Dismiss",
        "Reply",
    ] {
        assert!(
            needs.iter().any(|label| label.contains(text)),
            "{text} in {needs:?}"
        );
    }
    // Each row keeps its decisions on the row.
    let row_of = |label: &str| {
        in_region(&board, Region::NeedsYou)
            .into_iter()
            .find(|item| item.label == label)
            .unwrap()
            .rect
    };
    let title = row_of("Plan revision 2 · 1 task from lead");
    let approve = row_of("Approve revision 2");
    assert!(approve.y < title.bottom() + 40. && approve.x > title.x);
}

#[test]
fn needs_you_shows_three_rows_then_show_all_and_an_empty_line_when_clear() {
    let mut w = board_workbench();
    let ws = workspace("Show all");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let proposals = (1..=5)
        .map(|n| task(&format!("Proposal {n}"), "lead", false, minutes_ago(n)))
        .collect::<Vec<_>>();
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![agent("lead", pane, true)],
            orchestrator: Some("lead".into()),
            proposals,
            ..Board::default()
        },
    );
    let board = tall(&w);
    assert_eq!(titles(&board).len(), 3);
    assert!(find(&board, "Needs you · 5").is_some());
    let show_all = find(&board, "Show all 5").unwrap();
    assert_eq!(show_all.action, Some(Action::ExpandNeedsYou));
    assert_eq!(board.region_of(show_all), Region::NeedsYou);

    w.app.activate_agent_board(Action::ExpandNeedsYou);
    let board = tall(&w);
    assert_eq!(titles(&board).len(), 5);
    assert!(find(&board, "Show all 5").is_none());

    w.app.activate_agent_board(Action::CheckBoard);
    let ticket = poll_read(&mut w, id);
    board_reply(
        &mut w,
        id,
        ticket,
        Ok(Board {
            participants: vec![agent("lead", pane, true)],
            orchestrator: Some("lead".into()),
            ..Board::default()
        }),
    );
    let board = rendered_board(&w);
    let needs = in_region(&board, Region::NeedsYou);
    assert!(labels(&needs).contains(&board_copy::NOTHING_NEEDS_YOU.into()));
    assert!(titles(&board).is_empty());
}

#[test]
fn a_stale_proposal_on_a_needs_you_row_is_refused_like_a_stale_approval() {
    let mut w = board_workbench();
    let (id, proposal) = every_kind_of_decision(&mut w);
    let board = rendered_board(&w);
    let approve = in_region(&board, Region::NeedsYou)
        .into_iter()
        .find(|item| item.label == "Approve task")
        .unwrap();
    // The row approves the proposal it was drawn for, through the same request the task
    // drawer sends, so the board's stale check applies.
    assert_eq!(approve.action, Some(Action::Approve(proposal.id)));
    w.app.activate_agent_board(approve.action.unwrap());
    let ticket = board_request(&w, id, Request::Approve { task: proposal.id });
    board_reply(
        &mut w,
        id,
        ticket,
        Err("The task changed. Check the latest board before taking another action.".into()),
    );
    assert_eq!(
        daedalus_ui::agent_board::feedback(&w.app.state),
        Some((
            "The task changed. Check the latest board before taking another action.",
            true
        ))
    );
    // A revision approval carries the revision it was drawn for.
    let board = rendered_board(&w);
    let revision = find(&board, "Approve revision 2").unwrap();
    assert!(matches!(
        revision.action,
        Some(Action::Plan(
            daedalus_ui::agent_board::PlanAction::Approve { revision: 2, .. }
        ))
    ));
}

fn plan_task(id: &str, assignee: &str, goal: &str, status: PlanTaskStatus) -> agent_plan::Task {
    agent_plan::Task {
        spec: TaskSpec {
            id: id.into(),
            assignee: assignee.into(),
            goal: goal.into(),
            done_when: "done".into(),
            dependencies: Vec::new(),
            access: TaskAccess::Read,
            expected_outputs: Vec::new(),
        },
        status,
        attempts: Vec::new(),
        recoveries: Vec::new(),
    }
}

#[test]
fn work_columns_split_standalone_and_plan_tasks_by_stage_with_ages() {
    let scenario: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
    ))
    .unwrap();
    let columns: Vec<String> =
        serde_json::from_value(scenario["board_decision_queue"]["expected"]["workColumns"].clone())
            .unwrap();
    let mut w = board_workbench();
    let ws = workspace("Columns");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let mut builder = agent("builder", PaneId::new(), true);
    builder.last_line = Some("cargo build".into());
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![agent("lead", pane, true), builder],
            orchestrator: Some("lead".into()),
            tasks: vec![
                task("Collect evidence", "builder", false, minutes_ago(5)),
                task("Write the patch", "builder", true, minutes_ago(14)),
            ],
            ..Board::default()
        },
    );
    let mut running = plan_task(
        "review",
        "reviewer",
        "Review the patch",
        PlanTaskStatus::Running,
    );
    running.attempts.push(Attempt {
        id: uuid::Uuid::new_v4(),
        assignee: "reviewer".into(),
        pane: PaneId::new(),
        outcome: None,
        result: None,
        started_at_ms: minutes_ago(2),
    });
    let mut after = plan_task(
        "notes",
        "builder",
        "Write release notes",
        PlanTaskStatus::WaitingOnPrerequisites,
    );
    let patch = plan_task("patch", "builder", "Prepare patch", PlanTaskStatus::Done);
    after.spec.dependencies = vec!["patch".into(), "review".into()];
    let mut publish = plan_task(
        "publish",
        "lead",
        "Publish release",
        PlanTaskStatus::WaitingOnPrerequisites,
    );
    publish.spec.dependencies = vec!["review".into(), "patch".into()];
    let writer = plan_task(
        "tag",
        "lead",
        "Tag the release",
        PlanTaskStatus::WaitingForWriter,
    );
    let mut plan = managed_plan(PlanStatus::Running, PlanTaskStatus::Done);
    plan.tasks = vec![patch, running, after, publish, writer];
    let panel = &mut w.app.state.agent_board;
    panel.plans_supported = true;
    panel.plans.board = Some(agent_plan::Board {
        lead: Some("lead".into()),
        active: Some(plan),
        ..Default::default()
    });

    let board = rendered_board(&w);
    let headings: Vec<Item> = board
        .items
        .iter()
        .filter(|item| item.appearance == Appearance::ColumnHeading)
        .cloned()
        .collect();
    assert_eq!(
        labels(&headings),
        [
            format!("{} · 4", columns[0]),
            format!("{} · 2", columns[1]),
            format!("{} · 0", columns[2]),
        ]
    );
    // Side by side at a desktop width, sharing the work equally.
    assert!(
        headings
            .iter()
            .all(|item| item.rect.y == headings[0].rect.y)
    );
    assert!(headings[0].rect.x < headings[1].rect.x && headings[1].rect.x < headings[2].rect.x);
    assert!((headings[0].rect.width - headings[2].rect.width).abs() < 1.);
    assert!(
        headings
            .iter()
            .all(|item| board.region_of(item) == Region::Work)
    );

    let column_of = |label: &str| {
        let item = board
            .items
            .iter()
            .find(|item| item.label == label && board.region_of(item) == Region::Work)
            .unwrap_or_else(|| panic!("no {label}"));
        headings
            .iter()
            .rposition(|heading| heading.rect.x <= item.rect.x + 1.)
            .unwrap()
    };
    assert_eq!(column_of("Collect evidence"), 0);
    assert_eq!(column_of("builder · 5m"), 0);
    assert_eq!(column_of("Write release notes"), 0);
    assert_eq!(column_of("Publish release"), 0);
    assert_eq!(column_of("after task 2"), 0);
    assert_eq!(
        board
            .items
            .iter()
            .filter(|item| item.label == "after task 2" && board.region_of(item) == Region::Work)
            .count(),
        2
    );
    assert_eq!(column_of("Tag the release"), 0);
    assert_eq!(column_of("waits for a writer"), 0);
    assert_eq!(column_of("Write the patch"), 1);
    assert_eq!(column_of("builder · 14m"), 1);
    assert_eq!(column_of("› cargo build"), 1);
    assert_eq!(column_of("Review the patch"), 1);
    assert_eq!(column_of("reviewer · 2m"), 1);
    assert!(
        board
            .items
            .iter()
            .filter(|item| item.label == "Goal" && item.appearance == Appearance::Pill)
            .count()
            == 4
    );
    // Each card opens the task drawer.
    let card = find(&board, "Collect evidence").unwrap();
    assert!(matches!(card.action, Some(Action::TaskDetails(_))));
    assert!(matches!(card.appearance, Appearance::Task { .. }));
    let plan_card = find(&board, "Review the patch").unwrap();
    assert!(matches!(
        plan_card.action,
        Some(Action::Plan(daedalus_ui::agent_board::PlanAction::Open(_)))
    ));
}

#[test]
fn done_shows_the_newest_twenty_results_with_outcomes() {
    let mut w = board_workbench();
    let ws = workspace("Done");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![agent("lead", pane, true)],
            orchestrator: Some("lead".into()),
            ..Board::default()
        },
    );
    w.app.state.agent_board.timeline = (1..=25)
        .map(|n| {
            event(
                n,
                minutes_ago(30 - n),
                EventKind::TaskFinished {
                    name: "builder".into(),
                    task: uuid::Uuid::new_v4(),
                    outcome: if n == 25 {
                        Outcome::Blocked
                    } else {
                        Outcome::Completed
                    },
                    result: format!("Result {n}\nmore"),
                },
            )
        })
        .collect();
    let board = tall(&w);
    assert!(find(&board, "Done · 20").is_some());
    let results: Vec<_> = board
        .items
        .iter()
        .filter(|item| {
            board.region_of(item) == Region::Work
                && matches!(item.action, Some(Action::ResultDetails(_)))
        })
        .collect();
    assert_eq!(results.len(), 20);
    assert_eq!(results[0].action, Some(Action::ResultDetails(25)));
    assert_eq!(results[19].action, Some(Action::ResultDetails(6)));
    assert_eq!(results[0].label, "Result 25");
    assert!(find(&board, "builder · 5m ago").is_some());
    assert!(
        board
            .items
            .iter()
            .any(|item| item.label == "Blocked"
                && item.appearance == Appearance::StatePill(Tone::Bad))
    );
    assert!(board.items.iter().any(
        |item| item.label == "Completed" && matches!(item.appearance, Appearance::StatePill(_))
    ));
    let more = find(&board, "Show all in Conversation").unwrap();
    assert!(matches!(more.action, Some(Action::Conversation(_))));
}

#[test]
fn closing_a_result_drawer_skips_a_row_the_done_column_does_not_show() {
    let mut w = board_workbench();
    let ws = workspace("Done focus");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![agent("lead", pane, true)],
            orchestrator: Some("lead".into()),
            ..Board::default()
        },
    );
    w.app.state.agent_board.timeline = (1..=25)
        .map(|n| {
            event(
                n,
                minutes_ago(30 - n),
                EventKind::TaskFinished {
                    name: "builder".into(),
                    task: uuid::Uuid::new_v4(),
                    outcome: Outcome::Completed,
                    result: format!("Result {n}"),
                },
            )
        })
        .collect();
    // A row in the Done column gets focus back.
    w.app.activate_agent_board(Action::ResultDetails(25));
    w.app.activate_agent_board(Action::CloseDetails);
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(Action::ResultDetails(25))
    );
    // The oldest result is past the twenty shown, so there is no row to return to.
    w.app.activate_agent_board(Action::ResultDetails(1));
    w.app.activate_agent_board(Action::CloseDetails);
    let panel = &w.app.state.agent_board;
    assert_eq!(panel.focused, Some(panel.region_focus()));
    // Nor is there one while the work filter hides the agent's results.
    w.app.state.agent_board.work_filter = Some("someone else".into());
    w.app.activate_agent_board(Action::ResultDetails(25));
    w.app.activate_agent_board(Action::CloseDetails);
    let panel = &w.app.state.agent_board;
    assert_eq!(panel.focused, Some(panel.region_focus()));
}

#[test]
fn empty_columns_name_the_next_step() {
    let mut w = board_workbench();
    let ws = workspace("Empty");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![agent("lead", pane, true)],
            orchestrator: Some("lead".into()),
            ..Board::default()
        },
    );
    let work = labels(&in_region(&rendered_board(&w), Region::Work));
    for text in [
        "Nothing queued. Use Propose task to add work.",
        "Nothing in progress. Queued tasks start when an agent takes them.",
        "Nothing done yet.",
    ] {
        assert!(work.contains(&text.into()), "{text} in {work:?}");
    }
}

#[test]
fn asks_clear_after_a_reply_and_dismiss_hides_them_on_this_device() {
    let mut w = board_workbench();
    let ws = workspace("Asks");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![
                agent("lead", pane, true),
                agent("docs", PaneId::new(), true),
            ],
            orchestrator: Some("lead".into()),
            ..Board::default()
        },
    );
    let ask = |sequence, from: &str, text: &str| {
        event(
            sequence,
            minutes_ago(3),
            EventKind::Message {
                from: from.into(),
                to: PERSON.into(),
                text: text.into(),
            },
        )
    };
    w.app.state.agent_board.timeline = vec![ask(1, "docs", "Ship it?"), ask(2, "lead", "Merge?")];
    assert_eq!(titles(&rendered_board(&w)), ["docs asks", "lead asks"]);

    // The person's message to docs answers its question.
    w.app.state.agent_board.timeline.push(event(
        3,
        minutes_ago(1),
        EventKind::Message {
            from: PERSON.into(),
            to: "docs".into(),
            text: "Yes".into(),
        },
    ));
    assert_eq!(titles(&rendered_board(&w)), ["lead asks"]);

    // Reply addresses the agent in the conversation box, which takes focus.
    let board = rendered_board(&w);
    let reply = find(&board, "Reply").unwrap().action.clone().unwrap();
    assert_eq!(reply, Action::ReplyTo("lead".into()));
    w.app.activate_agent_board(reply);
    assert!(w.app.state.agent_board.editor.is_none());
    assert_eq!(w.app.state.agent_board.conversation_draft, "@lead ");
    assert_eq!(w.app.state.agent_board.focused, Some(Action::ComposeField));
    w.app.state.agent_board.set_compose(String::new());

    // Dismiss hides it here and remembers that for this workspace.
    let board = rendered_board(&w);
    let dismiss = find(&board, "Dismiss").unwrap().action.clone().unwrap();
    assert_eq!(dismiss, Action::DismissAsk(2));
    w.app.activate_agent_board(dismiss);
    assert!(titles(&rendered_board(&w)).is_empty());
    assert_eq!(w.app.preferences.workspace(id).dismissed_asks, vec![2]);
}

#[test]
fn each_card_reads_as_a_group_named_for_its_agent() {
    use accesskit::Role;

    let mut w = board_workbench();
    let ws = workspace("Card groups");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let mut lead = agent("lead", pane, true);
    lead.client = Some("claude".into());
    lead.model = Some("Opus 5.5".into());
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![lead.clone()],
            orchestrator: Some("lead".into()),
            ..Board::default()
        },
    );
    let metrics = ViewportMetrics {
        size: (1440, 900).into(),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1440.,
        900.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    let board = Board {
        participants: vec![lead.clone()],
        orchestrator: Some("lead".into()),
        ..Board::default()
    };
    let state = board_copy::card_state(&lead, &board, &[]);
    let name = board_copy::card_label("lead", state.label, &board_copy::identity(&lead));
    let (_, group) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Group && node.label() == Some(name.as_str()))
        .unwrap_or_else(|| panic!("no group named {name}"));
    let children: Vec<_> = group
        .children()
        .iter()
        .filter_map(|child| tree.nodes.iter().find(|(id, _)| id == child))
        .filter_map(|(_, node)| node.label().map(str::to_string))
        .collect();
    assert_eq!(children[0], board_copy::show_tasks_for("lead"));
    assert!(
        children.contains(&"Open terminal".to_string()),
        "{children:?}"
    );

    // Filtering by the card reads as its selected state.
    w.app
        .activate_agent_board(Action::FilterWork(Some("lead".into())));
    let layout = w.app.layout_for(metrics);
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1440.,
        900.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    let label = board_copy::show_tasks_for("lead");
    let (_, body) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label.as_str()))
        .unwrap();
    assert_eq!(body.is_selected(), Some(true));
}

#[test]
fn an_open_drawer_keeps_covered_regions_out_of_the_tab_order() {
    use winit::keyboard::{Key, NamedKey};

    let mut w = board_workbench();
    let ws = workspace("Drawer focus");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let queued = task("Collect evidence", "builder", false, minutes_ago(5));
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![
                agent("lead", pane, true),
                agent("builder", PaneId::new(), true),
            ],
            orchestrator: Some("lead".into()),
            tasks: vec![queued.clone()],
            recent: vec![event(
                1,
                minutes_ago(1),
                EventKind::Message {
                    from: "lead".into(),
                    to: "builder".into(),
                    text: "Start with the logs".into(),
                },
            )],
            ..Board::default()
        },
    );
    let open = rendered_board(&w);
    let compose = Action::ComposeField;
    assert!(
        open.items
            .iter()
            .any(|item| item.action.as_ref() == Some(&compose)),
        "Conversation is reachable before the drawer opens"
    );
    w.app.activate_agent_board(Action::TaskDetails(queued.id));
    let board = rendered_board(&w);
    let drawer = board.regions.drawer.expect("the task drawer is open");
    let mut seen = Vec::new();
    for _ in 0..120 {
        assert!(
            w.app
                .agent_board_key(&Key::Named(NamedKey::Tab), None, false)
        );
        let focused = w.app.state.agent_board.focused.clone().unwrap();
        if seen.contains(&focused) {
            continue;
        }
        let board = rendered_board(&w);
        if let Some(item) = board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&focused))
        {
            let region = board.region_of(item);
            assert_ne!(region, Region::Conversation, "{focused:?}");
            assert!(
                region == Region::Drawer || item.visible_rect().intersection(drawer).is_none(),
                "{focused:?} sits under the drawer"
            );
        }
        seen.push(focused);
    }
    assert!(!seen.contains(&compose));
    assert!(seen.contains(&Action::CloseDetails));
}

#[test]
fn a_card_button_wins_over_the_card_under_it() {
    let mut w = board_workbench();
    let ws = workspace("Card buttons");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![
                agent("lead", pane, true),
                agent("builder", PaneId::new(), true),
            ],
            ..Board::default()
        },
    );
    let board = rendered_board(&w);
    for action in [
        Action::Focus(pane),
        Action::OpenDrawer(daedalus_ui::agent_board::Drawer::Agent("lead".into())),
    ] {
        let button = board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action))
            .unwrap();
        let (x, y) = (button.rect.x + 4., button.rect.y + 4.);
        assert_eq!(board.action_at(x, y).unwrap().action, Some(action));
    }
}

#[test]
fn the_waiting_row_hides_a_frame_border_from_its_detail() {
    let mut w = board_workbench();
    let ws = workspace("Waiting frame");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let mut waiting = agent("builder", pane, true);
    waiting.agent_state = Some(AgentState::WaitingForApproval);
    // Claude Code's last row is usually its input box border.
    waiting.last_line = Some("╰──────────────────────╯".into());
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![waiting],
            ..Board::default()
        },
    );
    let needs = labels(&in_region(&rendered_board(&w), Region::NeedsYou));
    assert!(needs.contains(&"builder is waiting for approval in its terminal".into()));
    assert!(!needs.iter().any(|label| label.contains('─')), "{needs:?}");
}

#[test]
fn show_all_moves_focus_to_the_first_revealed_row() {
    let mut w = board_workbench();
    let ws = workspace("Show all focus");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let proposals: Vec<_> = (1..=5)
        .map(|n| task(&format!("Proposal {n}"), "lead", false, minutes_ago(n)))
        .collect();
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![agent("lead", pane, true)],
            orchestrator: Some("lead".into()),
            proposals: proposals.clone(),
            ..Board::default()
        },
    );
    w.app.focus_agent_board(Action::ExpandNeedsYou);
    w.app.activate_agent_board(Action::ExpandNeedsYou);
    let focused = w.app.state.agent_board.focused.clone().unwrap();
    let board = rendered_board(&w);
    let item = board
        .items
        .iter()
        .find(|item| item.action.as_ref() == Some(&focused))
        .expect("the focused row is on screen");
    assert_eq!(item.label, board_copy::REVIEW_TASK);
    assert!(
        item.description
            .as_deref()
            .is_some_and(|text| text.starts_with(&format!("{}. ", proposals[3].goal))),
        "{:?}",
        item.description
    );
}

#[test]
fn dismissing_a_question_moves_focus_to_the_next_row_and_keeps_two_hundred() {
    let mut w = board_workbench();
    let ws = workspace("Dismiss focus");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    let ask = |sequence, from: &str| {
        event(
            sequence,
            minutes_ago(2),
            EventKind::Message {
                from: from.into(),
                to: PERSON.into(),
                text: format!("Question {sequence}?"),
            },
        )
    };
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![
                agent("lead", pane, true),
                agent("docs", PaneId::new(), true),
            ],
            orchestrator: Some("lead".into()),
            recent: vec![ask(5, "lead"), ask(6, "docs")],
            ..Board::default()
        },
    );
    w.app.focus_agent_board(Action::DismissAsk(5));
    w.app.activate_agent_board(Action::DismissAsk(5));
    assert_eq!(w.app.state.agent_board.focused, Some(Action::DismissAsk(6)));
    // The last row: nothing after it, so focus goes back to the board.
    w.app.activate_agent_board(Action::DismissAsk(6));
    assert_eq!(
        w.app.state.agent_board.focused,
        Some(w.app.state.agent_board.region_focus())
    );

    // The device keeps the newest 200 dismissals.
    w.app.state.agent_board.dismissed_asks = (1000..1200).collect();
    w.app.activate_agent_board(Action::DismissAsk(9999));
    let kept = &w.app.state.agent_board.dismissed_asks;
    assert_eq!(kept.len(), 200);
    assert_eq!(kept.first(), Some(&1001));
    assert_eq!(kept.last(), Some(&9999));
    assert_eq!(w.app.preferences.workspace(id).dismissed_asks, *kept);
}

#[test]
fn the_team_column_has_no_refresh_of_its_own() {
    let mut w = board_workbench();
    let ws = workspace("Team refresh");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![agent("lead", pane, true)],
            ..Board::default()
        },
    );
    let board = rendered_board(&w);
    let refreshes: Vec<_> = board
        .items
        .iter()
        .filter(|item| item.label == "Refresh board")
        .map(|item| (board.region_of(item), item.action.clone()))
        .collect();
    assert_eq!(refreshes, [(Region::Header, Some(Action::CheckBoard))]);
}

#[test]
fn a_1440_window_lays_the_work_stages_side_by_side() {
    let mut w = board_workbench();
    let ws = workspace("Wide columns");
    let id = ws.id;
    let pane = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    show_board(
        &mut w,
        id,
        Board {
            participants: vec![agent("lead", pane, true)],
            tasks: vec![task("Collect evidence", "lead", false, minutes_ago(5))],
            ..Board::default()
        },
    );
    // rendered_board is a 1440 x 900 window: the board beside the sidebar is 1140 wide.
    let board = rendered_board(&w);
    assert_eq!(
        board.regions.mode,
        daedalus_ui::agent_board::FrameMode::Wide
    );
    let headings: Vec<_> = board
        .items
        .iter()
        .filter(|item| item.appearance == Appearance::ColumnHeading)
        .collect();
    assert_eq!(headings.len(), 3);
    assert!(
        headings
            .iter()
            .all(|item| item.rect.y == headings[0].rect.y)
    );
    assert!(headings[0].rect.right() <= headings[1].rect.x);
    assert!(headings[1].rect.right() <= headings[2].rect.x);
    // The narrowest Wide board, 1100, keeps the columns too.
    let narrow = layout(&w.app.state, Rect::new(0., 0., 1100., 900.), 1.);
    assert_eq!(
        narrow.regions.mode,
        daedalus_ui::agent_board::FrameMode::Wide
    );
    let headings: Vec<_> = narrow
        .items
        .iter()
        .filter(|item| item.appearance == Appearance::ColumnHeading)
        .collect();
    assert!(
        headings
            .iter()
            .all(|item| item.rect.y == headings[0].rect.y)
    );
}
