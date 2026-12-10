use super::{append_brief_lines, append_wrapped, append_wrapped_as, brief_fields};
use crate::agent_board::{
    Action, Appearance, Cell, Editor, EditorKind, Field, Rows, button, control, eligible_panes,
    label, pane_name,
};
use crate::state::AppState;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Outcome};

pub(in crate::agent_board) fn append_participant_choices(
    rows: &mut Rows,
    editor: &Editor,
    board: &Board,
    field: Field,
) {
    for member in editor.kind.participants(field, board) {
        rows.push(vec![control(
            member.name.clone(),
            Action::SelectParticipant(field, editor.session, member.name.clone()),
            if editor.value(field) == member.name {
                Appearance::Selected
            } else {
                Appearance::Button
            },
        )]);
    }
}

pub(in crate::agent_board) fn editor_rows(
    editor: &Editor,
    state: &AppState,
    board: &Board,
    width: usize,
    span: f32,
    scale: f32,
) -> (Rows, Vec<Cell>) {
    let title = match editor.kind {
        EditorKind::Dispatch => board.mode.submit_label(),
        EditorKind::Join(_) if editor.goal_parent.is_some() => "Add existing terminal",
        _ => editor.kind.title(),
    };
    let mut rows = vec![vec![label(title, Appearance::EditorTitle)]];
    let cancel_label = if editor.goal_parent.is_some()
        || matches!(
            editor.kind,
            EditorKind::Dispatch
                | EditorKind::Finish { .. }
                | EditorKind::Message
                | EditorKind::Reconnect(_)
                | EditorKind::Rebind { .. }
        ) {
        "Back"
    } else {
        "Cancel"
    };
    let feedback = state.agent_board.editor_feedback();
    if let Some((message, false)) = feedback {
        rows.push(vec![label(message, Appearance::EditorFeedback)]);
        return (rows, vec![button(cancel_label, Action::CancelEdit)]);
    }
    if editor.brief.is_some() || editor.context.is_some() {
        let brief = editor.brief.as_ref().into_iter().flat_map(brief_fields);
        let result = editor
            .context
            .iter()
            .map(|result| format!("Prior result · {result}"));
        append_brief_lines(&mut rows, brief.chain(result), None, span, scale);
    }
    if editor.kind == EditorKind::Dispatch && board.mode == ApprovalMode::AutoStart {
        append_wrapped(
            &mut rows,
            "Dispatch adds work to the queue. The recipient still claims it.",
            width,
        );
    }
    if let EditorKind::Reconnect(name) = &editor.kind {
        for pane in eligible_panes(state, board, Some(name)) {
            rows.push(vec![button(
                pane_name(state, pane),
                Action::Edit(editor.kind.rebind(pane)),
            )]);
        }
        if rows.len() == 1 {
            rows.push(vec![label(
                "Start an unregistered Agent terminal to reconnect.",
                Appearance::Muted,
            )]);
        }
    }
    if let EditorKind::Rebind { name, pane } = &editor.kind {
        append_wrapped(
            &mut rows,
            &format!("Reconnect {name} using {}", pane_name(state, *pane)),
            width,
        );
    }
    if editor.kind == EditorKind::Dispatch {
        append_wrapped(
            &mut rows,
            &format!("From · {}", editor.value(Field::From)),
            width,
        );
    }
    for &field in editor.fields() {
        let picker = editor.kind.has_participant_picker(field);
        if picker {
            let name = editor.value(field);
            let dispatch = editor.kind == EditorKind::Dispatch;
            let selection = if name.is_empty() {
                match (field, dispatch) {
                    (Field::From, _) => "Choose a sender",
                    (_, true) => "Choose an online recipient",
                    _ => "Choose a recipient",
                }
                .into()
            } else if editor
                .kind
                .participants(field, board)
                .any(|member| member.name == name)
            {
                name.to_owned()
            } else {
                format!("{name} · unavailable")
            };
            rows.push(vec![button(
                format!("{} · {selection}", field.picker_label()),
                Action::ParticipantPicker(field, editor.session),
            )]);
            if editor.open_participant_picker != Some(field) {
                continue;
            }
            if dispatch {
                append_participant_choices(&mut rows, editor, board, field);
            }
        }
        let value = editor.value(field);
        let text = if value.is_empty() {
            field.label().into()
        } else {
            format!("{} · {value}", field.label())
        };
        rows.push(vec![control(
            text,
            Action::Field(field, editor.session),
            Appearance::Input,
        )]);
        if picker && editor.kind == EditorKind::Message {
            append_participant_choices(&mut rows, editor, board, field);
        }
    }
    if matches!(editor.kind, EditorKind::Finish { .. }) {
        rows.push(
            [Outcome::Completed, Outcome::Blocked]
                .into_iter()
                .map(|outcome| {
                    control(
                        outcome.label(),
                        Action::SetOutcome(outcome),
                        if editor.outcome == outcome {
                            Appearance::Selected
                        } else {
                            Appearance::Button
                        },
                    )
                })
                .collect(),
        );
    }
    let mut actions = vec![button(cancel_label, Action::CancelEdit)];
    if !matches!(editor.kind, EditorKind::Reconnect(_))
        && !state.agent_board.needs_review
        && state.agent_board.pending.is_none()
    {
        let label = match editor.kind {
            EditorKind::Dispatch => board.mode.submit_label(),
            EditorKind::Finish { .. } => "Save task outcome",
            EditorKind::Message => "Send message",
            EditorKind::Join(_) => daedalus_proto::board_copy::ADD_TO_BOARD,
            EditorKind::Rebind { .. } => editor.kind.title(),
            _ => "Submit",
        };
        actions.push(control(label, Action::Submit, Appearance::Primary));
    }
    if let Some((message, true)) = feedback {
        append_wrapped_as(&mut rows, message, width, Appearance::EditorFeedback);
    }
    (rows, actions)
}
