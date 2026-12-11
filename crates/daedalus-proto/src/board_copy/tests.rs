use super::*;
use crate::agent_bus::{Board, Event, EventKind, Outcome, Participant, Task, TaskStage};
use crate::agent_plan::{Plan, TaskSpec};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../scripts/tests/fixtures/agent-board-copy.json"
    ))
    .unwrap()
}

fn get<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

fn text(case: &Value) -> &str {
    case["text"].as_str().unwrap()
}

fn optional_text(case: &Value, key: &str) -> Option<String> {
    case[key].as_str().map(str::to_string)
}

fn plan_from(value: &Value) -> Option<Plan> {
    if value.is_null() {
        return None;
    }
    let mut plan = value.clone();
    let fields = plan.as_object_mut().unwrap();
    for (key, default) in [
        ("id", json!("00000000-0000-0000-0000-0000000000c1")),
        ("team", json!([])),
        ("approval", Value::Null),
        ("feedback", Value::Null),
        ("cancellation_reason", Value::Null),
    ] {
        fields.entry(key).or_insert(default);
    }
    Some(get(&plan))
}

fn column(id: &str) -> StageColumn {
    match id {
        "queued" => StageColumn::Queued,
        "in_progress" => StageColumn::InProgress,
        "done" => StageColumn::Done,
        other => panic!("unknown column {other}"),
    }
}

fn tone(id: &str) -> Tone {
    match id {
        "working" => Tone::Working,
        "waiting" => Tone::Waiting,
        "bad" => Tone::Bad,
        "muted" => Tone::Muted,
        "accent" => Tone::Accent,
        other => panic!("unknown tone {other}"),
    }
}

fn mark(id: &str) -> Mark {
    match id {
        "none" => Mark::None,
        "new" => Mark::New,
        "changed" => Mark::Changed,
        other => panic!("unknown mark {other}"),
    }
}

fn stage(id: &str) -> TaskStage {
    match id {
        "proposal" => TaskStage::Proposal,
        "queued" => TaskStage::Queued,
        "claimed" => TaskStage::Claimed,
        other => panic!("unknown stage {other}"),
    }
}

#[test]
fn region_names_match_the_mission_fixture() {
    let scenarios: Value = serde_json::from_str(include_str!(
        "../../../../scripts/tests/fixtures/workbench-ux-scenarios.json"
    ))
    .unwrap();
    assert_eq!(
        scenarios["board_mission_regions"]["regions"],
        json!([
            REGION_NEEDS_YOU,
            REGION_TEAM,
            REGION_WORK,
            REGION_CONVERSATION
        ])
    );
}

#[test]
fn the_board_copy_fixture_matches() {
    let fixture = fixture();
    let now = fixture["now_ms"].as_u64().unwrap();
    let cases = |section: &str| fixture[section].as_array().unwrap().clone();

    for case in cases("age") {
        let at = case["at_ms"].as_u64().unwrap();
        assert_eq!(age(now, at), optional_text(&case, "text"), "age {at}");
    }
    for case in cases("active_ago") {
        let last = case["last_output_at"].as_u64();
        assert_eq!(active_ago(now, last), optional_text(&case, "text"));
    }
    for case in cases("clock") {
        let at = case["at_ms"].as_u64().unwrap();
        let offset = case["utc_offset_minutes"].as_i64().unwrap() as i32;
        assert_eq!(
            clock(at, offset),
            optional_text(&case, "text"),
            "clock {at}"
        );
    }
    for case in cases("client_mark") {
        let (letter, label) = client_mark(case["client"].as_str());
        assert_eq!(letter.to_string(), case["mark"].as_str().unwrap());
        assert_eq!(label, case["label"].as_str().unwrap());
    }
    for case in cases("identity") {
        let participant: Participant = get(&case["participant"]);
        assert_eq!(identity(&participant), text(&case));
    }
    for case in cases("pills") {
        let participant: Participant = get(&case["participant"]);
        let expected: Vec<String> = get(&case["pills"]);
        assert_eq!(pills(&participant), expected);
    }
    for case in cases("party") {
        assert_eq!(party(case["name"].as_str().unwrap()), text(&case));
    }
    for case in cases("message_header") {
        let header = message_header(
            case["at_ms"].as_u64().unwrap(),
            case["from"].as_str().unwrap(),
            case["to"].as_str().unwrap(),
            case["utc_offset_minutes"].as_i64().unwrap() as i32,
        );
        assert_eq!(header, text(&case));
    }
    for case in cases("column_heading") {
        let heading = column_heading(
            column(case["column"].as_str().unwrap()),
            case["count"].as_u64().unwrap() as usize,
        );
        assert_eq!(heading, text(&case));
    }
    for case in cases("column_empty") {
        let empty = column_empty(
            column(case["column"].as_str().unwrap()),
            case["dispatch_label"].as_str().unwrap(),
        );
        assert_eq!(empty, text(&case));
    }
    for case in cases("revision_changes") {
        let previous: Vec<TaskSpec> = get(&case["previous"]);
        let current: Vec<TaskSpec> = get(&case["current"]);
        let (marks, summary) = revision_changes(
            &previous,
            &current,
            case["previous_revision"].as_u64().unwrap(),
        );
        let expected: Vec<Mark> = case["marks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| mark(id.as_str().unwrap()))
            .collect();
        assert_eq!(marks, expected);
        assert_eq!(summary, optional_text(&case, "summary"));
    }
    for case in cases("revision_title") {
        let title = revision_title(
            case["revision"].as_u64().unwrap(),
            case["tasks"].as_u64().unwrap() as usize,
            case["lead"].as_str().unwrap(),
        );
        assert_eq!(title, text(&case));
    }
    for case in cases("proposal_detail") {
        let task: Task = get(&case["task"]);
        assert_eq!(proposal_detail(&task, now), text(&case));
    }
    for case in cases("waiting_title") {
        assert_eq!(waiting_title(case["name"].as_str().unwrap()), text(&case));
    }
    for case in cases("blocked_title") {
        assert_eq!(blocked_title(case["name"].as_str().unwrap()), text(&case));
    }
    for case in cases("asks_title") {
        assert_eq!(asks_title(case["name"].as_str().unwrap()), text(&case));
    }
    for case in cases("needs_heading") {
        let count = case["count"].as_u64().unwrap() as usize;
        assert_eq!(needs_heading(count), text(&case));
    }
    assert_eq!(
        NOTHING_NEEDS_YOU,
        fixture["nothing_needs_you"].as_str().unwrap()
    );
    for case in cases("you_review_revision") {
        assert_eq!(
            you_review_revision(case["revision"].as_u64().unwrap()),
            text(&case)
        );
    }
    assert_eq!(
        YOU_REVIEW_RECOVERY,
        fixture["you_review_recovery"].as_str().unwrap()
    );
    for case in cases("request_reason") {
        assert_eq!(
            request_reason(case["reason"].as_str().unwrap()),
            text(&case)
        );
    }
    for case in cases("goal_line") {
        assert_eq!(goal_line(plan_from(&case["plan"]).as_ref()), text(&case));
    }
    for case in cases("team_heading") {
        let board: Board = get(&case["board"]);
        assert_eq!(team_heading(&board), text(&case));
    }
    for case in cases("task_meta") {
        let task: Task = get(&case["task"]);
        let stage = stage(case["stage"].as_str().unwrap());
        assert_eq!(task_meta(&task, stage, now), text(&case));
    }
    for case in cases("fold_line") {
        let first: Event = get(&case["first"]);
        let line = fold_line(
            case["at_ms"].as_u64().unwrap(),
            &first.kind,
            case["more"].as_u64().unwrap() as usize,
            case["utc_offset_minutes"].as_i64().unwrap() as i32,
        );
        assert_eq!(line, text(&case));
    }
    for case in cases("is_routine") {
        let event: Event = get(&case["event"]);
        assert_eq!(
            is_routine(&event.kind),
            case["routine"].as_bool().unwrap(),
            "{:?}",
            event.kind
        );
    }
    for case in cases("role_line") {
        let participant: Participant = get(&case["participant"]);
        let board: Board = get(&case["board"]);
        let plan = plan_from(&case["plan"]);
        assert_eq!(
            role_line(&participant, &board, plan.as_ref(), now),
            text(&case)
        );
    }
    for case in cases("card_state") {
        let participant: Participant = get(&case["participant"]);
        let board: Board = get(&case["board"]);
        let timeline: Vec<Event> = get(&case["timeline"]);
        let state = card_state(&participant, &board, &timeline);
        assert_eq!(state.label, case["label"].as_str().unwrap());
        assert_eq!(state.tone, tone(case["tone"].as_str().unwrap()));
    }
}

#[test]
fn the_team_and_work_copy_fixture_matches() {
    let fixture = fixture();
    let now = fixture["now_ms"].as_u64().unwrap();
    let cases = |section: &str| fixture[section].as_array().unwrap().clone();
    let name = |case: &Value| case["name"].as_str().unwrap().to_string();
    let at = |case: &Value| case["at_ms"].as_u64().unwrap();

    for case in cases("setup_step") {
        let step = [
            SetupStep::Choose,
            SetupStep::Register,
            SetupStep::Reconnect,
            SetupStep::Open,
        ]
        .into_iter()
        .find(|step| step.id() == case["step"].as_str().unwrap())
        .unwrap();
        assert_eq!(step.label(), case["label"].as_str().unwrap());
        assert_eq!(step.detail(), case["detail"].as_str().unwrap());
    }
    let labels = &fixture["team_and_work_labels"];
    for (key, value) in [
        ("add_an_open_terminal", ADD_AN_OPEN_TERMINAL),
        ("add_to_board", ADD_TO_BOARD),
        ("no_agents", NO_AGENTS),
        ("start_an_agent_terminal", START_AN_AGENT_TERMINAL),
        ("show_all", SHOW_ALL),
        ("show_all_in_conversation", SHOW_ALL_IN_CONVERSATION),
        ("goal_pill", GOAL_PILL),
        ("waits_for_writer", WAITS_FOR_WRITER),
        ("dismiss", DISMISS),
        ("reply", REPLY),
        ("review", REVIEW),
        ("review_task", REVIEW_TASK),
        ("approve_task", APPROVE_TASK),
        ("follow_up_task", FOLLOW_UP_TASK),
        ("reconnect_participant", RECONNECT_PARTICIPANT),
        ("open_terminal", OPEN_TERMINAL),
        ("reconnect", RECONNECT),
        ("blocked_pill", BLOCKED_PILL),
        ("interrupted_pill", INTERRUPTED_PILL),
        ("review_recovery", REVIEW_RECOVERY),
        ("confirm_terminal_stopped", CONFIRM_TERMINAL_STOPPED),
        ("claim_next", CLAIM_NEXT),
        ("team_refreshing", TEAM_REFRESHING),
        ("team_refreshed", TEAM_REFRESHED),
        ("agent_reconnected", AGENT_RECONNECTED),
        ("agent_changed", AGENT_CHANGED),
        ("claim_gone", CLAIM_GONE),
        ("redispatch_reconnected", REDISPATCH_RECONNECTED),
        ("goal_agents_changed", GOAL_AGENTS_CHANGED),
        ("claim_offline", CLAIM_OFFLINE),
        ("claim_managed_busy", CLAIM_MANAGED_BUSY),
        ("availability_changed", AVAILABILITY_CHANGED),
        ("unexpected_agent_list", UNEXPECTED_AGENT_LIST),
        ("loading_agents", LOADING_AGENTS),
        ("dispatch_description", DISPATCH_DESCRIPTION),
    ] {
        assert_eq!(labels[key].as_str(), Some(value), "{key}");
    }
    for case in cases("show_tasks_for") {
        assert_eq!(show_tasks_for(&name(&case)), text(&case));
    }
    for case in cases("showing_tasks_for") {
        assert_eq!(showing_tasks_for(&name(&case)), text(&case));
    }
    for case in cases("show_all_needs") {
        let count = case["count"].as_u64().unwrap() as usize;
        assert_eq!(show_all_needs(count), text(&case));
    }
    for case in cases("card_label") {
        let label = card_label(
            &name(&case),
            case["state"].as_str().unwrap(),
            case["identity"].as_str().unwrap(),
        );
        assert_eq!(label, text(&case));
    }
    for case in cases("after_task") {
        let number = case["number"].as_u64().unwrap() as usize;
        assert_eq!(after_task(number), text(&case));
    }
    for case in cases("work_meta") {
        assert_eq!(work_meta(&name(&case), at(&case), now), text(&case));
    }
    for case in cases("done_meta") {
        assert_eq!(done_meta(&name(&case), at(&case), now), text(&case));
    }
    for case in cases("blocked_detail") {
        let result = case["result"].as_str().unwrap();
        assert_eq!(blocked_detail(at(&case), now, result), text(&case));
    }
    for case in cases("asks_detail") {
        let message = case["message"].as_str().unwrap();
        assert_eq!(asks_detail(message, at(&case), now), text(&case));
    }
    for case in cases("live_line") {
        assert_eq!(
            live_line(case["last_line"].as_str()),
            optional_text(&case, "text"),
            "{case}"
        );
    }
    for case in cases("screen_line") {
        assert_eq!(
            screen_line(case["last_line"].as_str()),
            optional_text(&case, "text"),
            "{case}"
        );
    }
    for case in cases("approve_revision") {
        assert_eq!(
            approve_revision(case["revision"].as_u64().unwrap()),
            text(&case)
        );
    }
    assert_eq!(
        ANOTHER_WORKSPACE_USES_IT,
        fixture["another_workspace_uses_it"].as_str().unwrap()
    );
    for case in cases("worktrees_kept") {
        let kept: Vec<crate::agent_team::KeptWorktree> = get(&case["kept"]);
        assert_eq!(worktrees_kept(&kept), optional_text(&case, "text"));
    }
    for case in cases("message_sent") {
        assert_eq!(message_sent(case["to"].as_str().unwrap()), text(&case));
    }
    for case in cases("board_refresh_failed") {
        assert_eq!(
            board_refresh_failed(case["error"].as_str().unwrap()),
            text(&case)
        );
    }
    for case in cases("worktrees_read_failed") {
        assert_eq!(
            worktrees_read_failed(case["error"].as_str().unwrap()),
            text(&case)
        );
    }
    for case in cases("team_refresh_failed") {
        let error = case["error"].as_str().unwrap();
        assert_eq!(team_refresh_failed(error), text(&case));
    }
    for case in cases("recovery_detail") {
        let detail = recovery_detail(
            case["interrupted"].as_bool().unwrap(),
            case["goal"].as_str().unwrap(),
            case["writer_hold"].as_bool().unwrap(),
        );
        assert_eq!(detail, text(&case));
    }
    for case in cases("reconnect_detail") {
        let count = case["assignments"].as_u64().unwrap() as usize;
        assert_eq!(reconnect_detail(count), text(&case));
    }
}

#[test]
fn the_conversation_copy_fixture_matches() {
    let fixture = fixture();
    let cases = |section: &str| fixture[section].as_array().unwrap().clone();
    let labels = &fixture["conversation_labels"];
    for (key, value) in [
        ("filter_all", FILTER_ALL),
        ("filter_messages", FILTER_MESSAGES),
        ("filter_results", FILTER_RESULTS),
        ("agent_picker", AGENT_PICKER),
        ("everyone", EVERYONE),
        ("compose_placeholder", COMPOSE_PLACEHOLDER),
        ("send_message", SEND_MESSAGE),
        ("details", DETAILS),
        ("follow_up_task", FOLLOW_UP_TASK),
        ("copy_brief", COPY_BRIEF),
        ("check_for_new_events", CHECK_FOR_NEW_EVENTS),
        ("empty", CONVERSATION_EMPTY),
        ("loading", CONVERSATION_LOADING),
        ("gap", CONVERSATION_GAP),
        ("no_match", CONVERSATION_NO_MATCH),
        ("show_everything", CONVERSATION_SHOW_EVERYTHING),
        ("compose_label", COMPOSE_LABEL),
    ] {
        assert_eq!(labels[key].as_str(), Some(value), "{key}");
    }
    for case in cases("event_line") {
        let line = event_line(
            case["at_ms"].as_u64().unwrap(),
            case["text_in"].as_str().unwrap(),
            case["utc_offset_minutes"].as_i64().unwrap() as i32,
        );
        assert_eq!(line, text(&case));
    }
    for case in cases("message_text") {
        let message = case["message"].as_str().unwrap();
        assert_eq!(message_text(message), text(&case));
    }
    for case in cases("fold_toggle") {
        let more = case["more"].as_u64().unwrap() as usize;
        let open = case["open"].as_bool().unwrap();
        assert_eq!(fold_toggle(more, open), text(&case));
    }
    for case in cases("compose_address") {
        let expected = case["to"]
            .as_str()
            .map(|to| (to, case["text"].as_str().unwrap()));
        assert_eq!(
            compose_address(case["draft"].as_str().unwrap()),
            expected,
            "{case}"
        );
    }
    for case in cases("bare_mention") {
        assert_eq!(
            bare_mention(case["draft"].as_str().unwrap()),
            optional_text(&case, "text"),
            "{case}"
        );
    }
    assert_eq!(
        START_IN_PROGRESS,
        fixture["start_in_progress"].as_str().unwrap()
    );
    for case in cases("unknown_agent") {
        let name = case["name"].as_str().unwrap();
        assert_eq!(unknown_agent(name), text(&case));
    }
    for case in cases("agent_picker_label") {
        assert_eq!(agent_picker_label(case["agent"].as_str()), text(&case));
    }
    for case in cases("result_card") {
        let outcome: Outcome = serde_json::from_value(case["outcome"].clone()).unwrap();
        let name = case["name"].as_str().unwrap();
        let goal = case["goal"].as_str().unwrap();
        assert_eq!(result_card_label(outcome, name, goal), case["label"]);
        assert_eq!(result_owner(outcome, name), case["owner"]);
    }
}

#[test]
fn the_drawer_copy_fixture_matches() {
    use crate::agent_bus::ApprovalMode;
    let fixture = fixture();
    let now = fixture["now_ms"].as_u64().unwrap();
    let cases = |section: &str| fixture[section].as_array().unwrap().clone();
    let name = |case: &Value| case["name"].as_str().unwrap().to_string();
    let labels = &fixture["drawer_labels"];
    for (key, value) in [
        ("close", CLOSE),
        ("done_when", DONE_WHEN),
        ("artifacts", ARTIFACTS),
        ("no_artifacts", NO_ARTIFACTS),
        ("cancel_task", CANCEL_TASK),
        ("redispatch", REDISPATCH),
        ("reject_task", REJECT_TASK),
        ("approve_task", APPROVE_TASK),
        ("claim_next", CLAIM_NEXT),
        ("report_result", REPORT_RESULT),
        ("follow_up_task", FOLLOW_UP_TASK),
        ("confirm_cancellation", CONFIRM_CANCELLATION),
        ("offline_assignment", OFFLINE_ASSIGNMENT),
        ("history", HISTORY),
        ("back_to_plan", BACK_TO_PLAN),
        ("send_back", SEND_BACK),
        ("open_terminal", OPEN_TERMINAL),
        ("reconnect", RECONNECT),
        ("more_actions", MORE_ACTIONS),
        ("make_orchestrator", MAKE_ORCHESTRATOR),
        ("pause_nudges", PAUSE_NUDGES),
        ("resume_nudges", RESUME_NUDGES),
        ("copy_brief", COPY_BRIEF),
        ("remove_from_board", REMOVE_FROM_BOARD),
        ("keep", KEEP),
        ("remove_blocked_by_goal", REMOVE_BLOCKED_BY_GOAL),
        ("remove_blocked_by_tasks", REMOVE_BLOCKED_BY_TASKS),
        ("agent_no_tasks", AGENT_NO_TASKS),
        ("section_terminal", SECTION_TERMINAL),
        ("section_tasks", SECTION_TASKS),
        ("section_thread", SECTION_THREAD),
        ("tail_empty", TAIL_EMPTY),
        ("tail_loading", TAIL_LOADING),
        ("send_message", SEND_MESSAGE),
        ("policy_title", POLICY_TITLE),
        ("cancel", CANCEL),
        ("save_approval_mode", SAVE_APPROVAL_MODE),
        ("refresh_board", REFRESH_BOARD),
        ("back_to_terminals", BACK_TO_TERMINALS),
    ] {
        assert_eq!(labels[key].as_str(), Some(value), "{key}");
    }
    let table: Vec<String> = get(&labels["goal_table"]);
    assert_eq!(table, GOAL_TABLE);
    assert_eq!(
        GOAL_MARK_COLUMN,
        fixture["goal_mark_column"].as_str().unwrap()
    );
    for case in cases("task_pill") {
        let pill = if let Some(stage_id) = case["stage"].as_str() {
            TaskPill::for_stage(stage(stage_id))
        } else if let Some(outcome) = case.get("outcome") {
            TaskPill::for_outcome(get(outcome))
        } else {
            TaskPill::Cancelled
        };
        assert_eq!(pill.label(), text(&case), "{case}");
        assert_eq!(pill.tone(), tone(case["tone"].as_str().unwrap()), "{case}");
    }
    for case in cases("task_drawer_meta") {
        let task: Task = get(&case["task"]);
        assert_eq!(task_drawer_meta(&task, now), text(&case));
    }
    for case in cases("offline_note") {
        assert_eq!(offline_note(&name(&case)), text(&case));
    }
    for case in cases("goal_pill") {
        let plan = plan_from(&case["plan"]).unwrap();
        assert_eq!(goal_pill(&plan), text(&case));
    }
    for case in cases("mark_label") {
        assert_eq!(mark(case["mark"].as_str().unwrap()).label(), text(&case));
    }
    for case in cases("remove_agent") {
        assert_eq!(remove_agent(&name(&case)), text(&case));
    }
    for case in cases("remove_question") {
        assert_eq!(remove_question(&name(&case)), text(&case));
    }
    for case in cases("tail_failed") {
        assert_eq!(tail_failed(case["error"].as_str().unwrap()), text(&case));
    }
    for case in cases("tail_offline") {
        assert_eq!(tail_offline(&name(&case)), text(&case));
    }
    for case in cases("drawer_task_line") {
        let pill = [TaskPill::InProgress, TaskPill::Queued, TaskPill::Done]
            .into_iter()
            .find(|pill| pill.label() == case["pill"].as_str().unwrap())
            .unwrap();
        let goal = case["goal"].as_str().unwrap();
        assert_eq!(drawer_task_line(pill, goal), text(&case));
    }
    for case in cases("thread_empty") {
        assert_eq!(thread_empty(&name(&case)), text(&case));
    }
    for case in cases("thread_placeholder") {
        assert_eq!(thread_placeholder(&name(&case)), text(&case));
    }
    for case in cases("agent_drawer_identity") {
        let participant: Participant = get(&case["participant"]);
        assert_eq!(agent_drawer_identity(&participant, now), text(&case));
    }
    for case in cases("terminal_tail") {
        let rows: Vec<String> = get(&case["rows"]);
        let expected: Vec<String> = get(&case["tail"]);
        assert_eq!(terminal_tail(&rows), expected, "{case}");
    }
    for case in cases("policy_chip") {
        let mode: ApprovalMode = get(&case["mode"]);
        assert_eq!(policy_chip(mode), text(&case));
    }
    for case in cases("policy_description") {
        let mode: ApprovalMode = get(&case["mode"]);
        assert_eq!(policy_description(mode), text(&case));
    }
}

fn participant(name: &str) -> Participant {
    serde_json::from_value(json!({
        "name": name,
        "pane": "00000000-0000-0000-0000-000000000001",
        "online": true
    }))
    .unwrap()
}

fn finished(sequence: u64, name: &str, outcome: Outcome) -> Event {
    Event {
        sequence,
        at_ms: 0,
        kind: EventKind::TaskFinished {
            name: name.into(),
            task: uuid::Uuid::nil(),
            outcome,
            result: String::new(),
        },
    }
}

#[test]
fn the_first_run_copy_fixture_matches() {
    let fixture = fixture();
    let first_run = &fixture["first_run"];
    assert_eq!(first_run["title"].as_str(), Some(FIRST_RUN_TITLE));
    assert_eq!(first_run["body"].as_str(), Some(FIRST_RUN_BODY));
    let steps: Vec<String> = get(&first_run["steps"]);
    assert_eq!(
        (1..=FIRST_RUN_STEPS.len())
            .map(first_run_step)
            .collect::<Vec<_>>(),
        steps
    );
    assert_eq!(
        first_run["start"].as_str(),
        Some(crate::agent_team::START_A_TEAM)
    );
    assert_eq!(first_run["already"].as_str(), Some(FIRST_RUN_ALREADY));
    assert_eq!(
        first_run["add_terminal"].as_str(),
        Some(ADD_AN_OPEN_TERMINAL)
    );
}

#[test]
fn card_state_prefers_offline_then_approval_error_blocked_thinking_idle() {
    use crate::AgentState::{Error, Thinking, WaitingForApproval};
    let board = Board::default();
    let blocked = [finished(1, "a", Outcome::Blocked)];
    let mut p = participant("a");
    p.online = false;
    p.agent_state = Some(Error);
    assert_eq!(card_state(&p, &board, &blocked).label, "Offline");
    p.online = true;
    p.agent_state = Some(WaitingForApproval);
    let state = card_state(&p, &board, &blocked);
    assert_eq!((state.label, state.tone), ("Needs approval", Tone::Waiting));
    p.agent_state = Some(Error);
    let state = card_state(&p, &board, &blocked);
    assert_eq!((state.label, state.tone), ("Error", Tone::Bad));
    p.agent_state = Some(Thinking);
    let state = card_state(&p, &board, &blocked);
    assert_eq!((state.label, state.tone), ("Blocked", Tone::Bad));
    let state = card_state(&p, &board, &[]);
    assert_eq!((state.label, state.tone), ("Thinking", Tone::Working));
    p.agent_state = None;
    let state = card_state(&p, &board, &[]);
    assert_eq!((state.label, state.tone), ("Idle", Tone::Muted));
}

#[test]
fn blocked_clears_once_the_agent_claims_again() {
    let board = Board::default();
    let p = participant("a");
    let claim = Event {
        sequence: 2,
        at_ms: 0,
        kind: EventKind::TaskClaimed {
            name: "a".into(),
            task: uuid::Uuid::nil(),
        },
    };
    let timeline = [finished(1, "a", Outcome::Blocked)];
    assert_eq!(card_state(&p, &board, &timeline).label, "Blocked");
    let timeline = [finished(1, "a", Outcome::Blocked), claim];
    assert_eq!(card_state(&p, &board, &timeline).label, "Idle");
    // Another agent's block is not this agent's.
    let timeline = [finished(1, "b", Outcome::Blocked)];
    assert_eq!(card_state(&p, &board, &timeline).label, "Idle");
    // A claimed task on the board also clears a block the timeline lost track of.
    let mut board = Board::default();
    board.tasks.push(
        serde_json::from_value(json!({
            "id": "00000000-0000-0000-0000-000000000002",
            "from": "lead", "to": "a", "goal": "g", "done_when": "d",
            "artifacts": [], "claimed": true
        }))
        .unwrap(),
    );
    let timeline = [finished(1, "a", Outcome::Blocked)];
    assert_eq!(card_state(&p, &board, &timeline).label, "Idle");
}

#[test]
fn routine_events_fold_and_results_messages_and_briefs_never_do() {
    let never: [EventKind; 4] = [
        EventKind::TaskFinished {
            name: "a".into(),
            task: uuid::Uuid::nil(),
            outcome: Outcome::Completed,
            result: String::new(),
        },
        EventKind::Message {
            from: "a".into(),
            to: "b".into(),
            text: "hi".into(),
        },
        EventKind::BriefUndelivered {
            name: "a".into(),
            brief: String::new(),
        },
        EventKind::AgentRequestDeclined {
            request: uuid::Uuid::nil(),
            role: "Reviewer".into(),
        },
    ];
    for kind in never {
        assert!(!is_routine(&kind), "{kind:?}");
    }
    assert!(!is_routine(&EventKind::Unknown));
    assert!(is_routine(&EventKind::ParticipantLeft { name: "a".into() }));
}

#[test]
fn old_boards_without_times_load_with_zero_and_none() {
    let board: Board = serde_json::from_value(json!({
        "orchestrator": "lead",
        "participants": [{
            "name": "lead",
            "pane": "00000000-0000-0000-0000-000000000001",
            "online": true
        }],
        "mode": "require_approval",
        "proposals": [],
        "tasks": [{
            "id": "00000000-0000-0000-0000-000000000002",
            "from": "lead", "to": "lead", "goal": "g", "done_when": "d",
            "artifacts": [], "claimed": false
        }],
        "recent": [{"sequence": 1, "kind": "participant_left", "name": "lead"}]
    }))
    .unwrap();
    assert_eq!(board.recent[0].at_ms, 0);
    assert_eq!(board.tasks[0].created_at_ms, 0);
    assert_eq!(board.tasks[0].claimed_at_ms, None);
    assert_eq!(board.participants[0].agent_state, None);
    assert_eq!(board.participants[0].last_line, None);
}
