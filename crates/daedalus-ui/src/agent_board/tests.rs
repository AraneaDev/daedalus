use super::*;
use daedalus_proto::agent_bus::{Event, Outcome};
use daedalus_proto::board_copy;

/// The conversation's pinned filters and its feed, as one list.
fn feed_rows(panel: &AgentBoard, board: &Board, span: f32, scale: f32) -> Rows {
    let (mut rows, feed) = conversation_feed_rows(panel, board, span, scale);
    rows.extend(feed);
    rows
}

#[test]
fn conversation_rows_use_the_shared_event_labels() {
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
        // Every run of routine events open, so each event shows its own line.
        folded_open: cases.iter().map(|case| case.event.sequence).collect(),
        utc_offset: Some(0),
        ..AgentBoard::default()
    };
    let rows = feed_rows(&panel, &Board::default(), 900., 1.);
    let cells = || rows.iter().flatten();
    for case in cases {
        let shown = match &case.event.kind {
            // A message reads as its header, then its text.
            EventKind::Message { from, to, text } => {
                let header = board_copy::message_header(case.event.at_ms, from, to, 0);
                assert_eq!(case.label, format!("{header} · {text}"));
                cells().any(|(label, appearance, _)| {
                    label == &header && *appearance == Appearance::MessageMeta
                }) && cells().any(|(label, _, _)| label == text)
            }
            // A result is a card named for its outcome, with Details on it.
            EventKind::TaskFinished { .. } => rows.iter().any(|row| {
                matches!(row.first(), Some((label, Appearance::ResultCard { .. }, None))
                        if label == &case.label)
                    && row.iter().any(|(_, _, action)| {
                        *action == Some(Action::ResultDetails(case.event.sequence))
                    })
            }),
            _ => cells().any(|(label, _, action)| label == &case.label && action.is_none()),
        };
        assert!(shown, "missing conversation entry: {}", case.label);
    }
    assert!(cells().any(|(label, _, _)| label == "Suite failed"));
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
        utc_offset: Some(0),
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
    let rows = feed_rows(&panel, &board, 900., 1.);
    for expected in ["All", "Results", "Messages", "Agent · Everyone"] {
        assert!(
            rows.iter()
                .flatten()
                .any(|(label, _, action)| label == expected && action.is_some()),
            "missing conversation control: {expected}"
        );
    }
    let has =
        |rows: &Rows, expected: &str| rows.iter().flatten().any(|(label, _, _)| label == expected);
    panel.conversation.kind = ActivityType::Messages;
    let rows = feed_rows(&panel, &board, 900., 1.);
    assert!(has(&rows, "reviewer → lead"));
    assert!(has(&rows, "Build log attached"));
    assert!(!has(&rows, "Suite failed"));

    panel.conversation.kind = ActivityType::Results;
    panel.conversation.agent = Some("reviewer".into());
    let rows = feed_rows(&panel, &board, 900., 1.);
    assert!(has(&rows, "Blocked · reviewer · Check release notes"));
    assert!(
        rows.iter()
            .flatten()
            .any(|(_, _, action)| *action == Some(Action::ResultDetails(12)))
    );
    assert!(!has(&rows, "Older blocked result"));

    panel.conversation.agent = Some("observer".into());
    let rows = feed_rows(&panel, &board, 900., 1.);
    assert!(has(&rows, &format!("Blocked · observer · Task {expired}")));
    assert!(!has(&rows, "Suite failed"));
    assert!(result_event(&panel, 13).is_some());
    assert!(retained_brief(&panel, expired).is_none());
}

#[test]
fn conversation_messages_wrap_at_word_boundaries_and_keep_authored_lines() {
    let panel = AgentBoard {
        timeline: vec![Event {
            sequence: 1,
            kind: EventKind::Message {
                from: "lead".into(),
                to: "worker".into(),
                text: "Verify this longer message.\r\n\nLast line\n".into(),
            },
            at_ms: 0,
        }],
        ..AgentBoard::default()
    };
    let rows = feed_rows(&panel, &Board::default(), 150., 1.);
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
        agent_picker_open: true,
        ..AgentBoard::default()
    };
    assert_eq!(panel.escape_action(true), Action::WorkspacePicker);
    panel.workspace_picker_return = None;
    assert_eq!(panel.escape_action(true), Action::ConversationAgentPicker);
    panel.agent_picker_open = false;
    assert_eq!(panel.escape_action(true), Action::Toggle);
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
    // The goal history closes its drawer, through the header's Close.
    assert_eq!(panel.escape_action(false), Action::CloseDrawer);
    panel.plans.view = None;
    assert_eq!(panel.escape_action(false), Action::CloseDetails);
    panel.details = None;
    // An agent's drawer closes after its menu and its removal question.
    panel.agent_drawer = Some("builder".into());
    panel.confirm_leave = Some("builder".into());
    assert_eq!(panel.escape_action(false), Action::ConfirmLeave(None));
    panel.confirm_leave = None;
    panel.more_actions_open = Some("builder".into());
    assert_eq!(
        panel.escape_action(false),
        Action::AgentMenu("builder".into())
    );
    panel.more_actions_open = None;
    assert_eq!(panel.escape_action(false), Action::CloseDrawer);
    panel.agent_drawer = None;
    assert_eq!(panel.escape_action(false), Action::Toggle);
}
