use super::*;
use daedalus_proto::agent_bus::{Event, Outcome, Participant};

#[test]
fn activity_rows_use_the_shared_event_labels() {
    #[derive(serde::Deserialize)]
    struct Case {
        event: Event,
        label: String,
    }

    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../../../scripts/tests/fixtures/agent-board-activity.json"
    ))
    .unwrap();
    let panel = AgentBoard {
        timeline: cases.iter().map(|case| case.event.clone()).collect(),
        ..AgentBoard::default()
    };
    let rows = activity_rows(&panel, &Board::default(), 900., 1.);
    for case in cases {
        assert!(
            rows.iter().flatten().any(|(label, _, action)| {
                label == &case.label
                    && if matches!(case.event.kind, EventKind::TaskFinished { .. }) {
                        *action == Some(Action::ResultDetails(case.event.sequence))
                    } else {
                        action.is_none()
                    }
            }),
            "missing Activity row: {}",
            case.label
        );
    }
    assert!(
        rows.iter()
            .flatten()
            .any(|(label, _, _)| label == "Suite failed")
    );
}

#[test]
fn board_activity_filters_keep_retained_results_and_resolve_captured_task_titles() {
    let events: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../../../../scripts/tests/fixtures/agent-board-activity.json"
    ))
    .unwrap();
    let mut panel = AgentBoard {
        timeline: events
            .iter()
            .map(|case| serde_json::from_value(case["event"].clone()).unwrap())
            .collect(),
        ..AgentBoard::default()
    };
    let expired = Uuid::parse_str("abcdef12-0000-4000-8000-000000000002").unwrap();
    panel.timeline.push(Event {
        sequence: 13,
        kind: EventKind::TaskFinished {
            name: "observer".into(),
            task: expired,
            outcome: Outcome::Blocked,
            result: "Older blocked result".into(),
        },
        at_ms: 0,
    });
    let board = Board::default();
    let rows = activity_rows(&panel, &board, 900., 1.);
    for expected in [
        "All",
        "Results",
        "Messages",
        "Activity participant · Everyone",
    ] {
        assert!(
            rows.iter()
                .flatten()
                .any(|(label, _, action)| label == expected && action.is_some()),
            "missing Activity control: {expected}"
        );
    }
    let has =
        |rows: &Rows, expected: &str| rows.iter().flatten().any(|(label, _, _)| label == expected);
    panel.conversation.kind = ActivityType::Messages;
    let rows = activity_rows(&panel, &board, 900., 1.);
    assert!(has(&rows, "reviewer → lead · Build log attached"));
    assert!(!has(&rows, "Suite failed"));

    panel.conversation.kind = ActivityType::Results;
    panel.conversation.agent = Some("reviewer".into());
    let rows = activity_rows(&panel, &board, 900., 1.);
    assert!(rows.iter().flatten().any(|(label, _, action)| {
        label == "Blocked · reviewer · Check release notes"
            && *action == Some(Action::ResultDetails(12))
    }));
    assert!(!has(&rows, "Older blocked result"));

    panel.conversation.agent = Some("observer".into());
    let rows = activity_rows(&panel, &board, 900., 1.);
    assert!(has(&rows, &format!("Blocked · observer · Task {expired}")));
    assert!(!has(&rows, "Suite failed"));
    assert!(result_event(&panel, 13).is_some());
    assert!(retained_brief(&panel, expired).is_none());
}

#[test]
fn inbox_messages_wrap_at_word_boundaries_and_keep_authored_lines() {
    let board = Board {
        participants: vec![Participant {
            name: "worker".into(),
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
        ..Board::default()
    };
    let mut panel = AgentBoard {
        inbox_member: Some("worker".into()),
        ..AgentBoard::default()
    };
    panel.inboxes.insert(
        "worker".into(),
        Inbox {
            events: vec![Event {
                sequence: 1,
                kind: EventKind::Message {
                    from: "lead".into(),
                    to: "worker".into(),
                    text: "Verify this longer message.\r\n\nLast line\n".into(),
                },
                at_ms: 0,
            }],
            ..Inbox::default()
        },
    );
    let rows = inbox_rows(&panel, &board, 150., 1.);
    let body: Vec<_> = rows
        .iter()
        .flatten()
        .filter_map(|(text, appearance, _)| {
            (*appearance == Appearance::MessageBody).then_some(text.as_str())
        })
        .collect();
    assert!(body.len() >= 5, "expected wrapped text and authored lines");
    let (wrapped, end) = body.split_at(body.len() - 3);
    assert_eq!(end, ["", "Last line", ""]);
    assert_eq!(wrapped.concat(), "Verify this longer message.");
    assert!(
        wrapped[..wrapped.len() - 1]
            .iter()
            .all(|line| line.ends_with(' '))
    );
}

#[test]
fn escape_closes_the_workspace_picker_only_with_several_workspaces() {
    let panel = AgentBoard {
        workspace_picker_return: Some(0.),
        ..AgentBoard::default()
    };
    assert_eq!(panel.escape_action(true), Action::WorkspacePicker);
    assert_eq!(panel.escape_action(false), Action::Toggle);
}

#[test]
fn escape_closes_open_pickers_innermost_first() {
    let mut panel = AgentBoard {
        workspace_picker_return: Some(0.),
        activity_participant_open: true,
        inbox_picker_open: true,
        task_filter_open: true,
        ..AgentBoard::default()
    };
    assert_eq!(panel.escape_action(true), Action::WorkspacePicker);
    panel.workspace_picker_return = None;
    assert_eq!(panel.escape_action(true), Action::ActivityParticipantPicker);
    panel.activity_participant_open = false;
    assert_eq!(panel.escape_action(true), Action::InboxPicker);
    panel.inbox_picker_open = false;
    assert_eq!(panel.escape_action(true), Action::TaskFilter);
}

#[test]
fn escape_in_an_editor_closes_its_picker_before_cancelling() {
    let mut editor = Editor::new(EditorKind::Dispatch, &Board::default());
    let session = editor.session;
    editor.plan_lead_open = true;
    editor.open_participant_picker = Some(Field::To);
    let mut panel = AgentBoard {
        editor: Some(editor),
        details: Some(Details::Result(1)),
        ..AgentBoard::default()
    };
    panel.plans.view = Some(PlanView::Overview);
    assert_eq!(
        panel.escape_action(false),
        Action::Plan(PlanAction::GoalLeadPicker(session))
    );
    panel.editor.as_mut().unwrap().plan_lead_open = false;
    assert_eq!(
        panel.escape_action(false),
        Action::ParticipantPicker(Field::To, session)
    );
    panel.pending = Some(Uuid::from_u128(1));
    panel.submitted_editor = Some(session);
    assert_eq!(panel.escape_action(false), Action::CancelEdit);
    panel.pending = None;
    panel.editor.as_mut().unwrap().open_participant_picker = None;
    assert_eq!(panel.escape_action(false), Action::CancelEdit);
}

#[test]
fn escape_without_an_editor_backs_out_of_plans_then_details_then_the_board() {
    let mut panel = AgentBoard {
        details: Some(Details::Result(1)),
        ..AgentBoard::default()
    };
    panel.plans.view = Some(PlanView::Overview);
    assert_eq!(panel.escape_action(false), Action::Plan(PlanAction::Close));
    panel.plans.view = None;
    assert_eq!(panel.escape_action(false), Action::CloseDetails);
    panel.details = None;
    assert_eq!(panel.escape_action(false), Action::Toggle);
}

#[test]
fn last_activity_reads_seconds_minutes_then_hours() {
    use rows::last_activity_label as label;
    let now = 10_000_000;
    assert_eq!(label(None, now), None);
    for (ago, text) in [
        (12_000, "active 12s ago"),
        (59_999, "active 59s ago"),
        (60_000, "active 1m ago"),
        (3_599_000, "active 59m ago"),
        (3_600_000, "active 1h ago"),
    ] {
        assert_eq!(label(Some(now - ago), now).as_deref(), Some(text));
    }
    assert_eq!(
        label(Some(now + 5_000), now).as_deref(),
        Some("active 0s ago")
    );
}
