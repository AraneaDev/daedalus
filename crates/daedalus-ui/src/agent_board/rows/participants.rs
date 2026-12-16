//! The Team column's refresh status, and the agent drawer: an agent's state, identity and
//! terminal, its "More actions" menu, its tasks and its thread with the person.

use super::{append_wrapped_as, board_events};
use crate::agent_board::{
    Action, AgentBoard, Appearance, Cell, EditorKind, Rows, button, control, label, result_event,
    retained_brief,
};
use crate::state::AppState;
use daedalus_proto::agent_bus::{Board, Event, EventKind, Participant, Request};
use daedalus_proto::board_copy::{self, TaskPill};

/// How many finished tasks and messages the agent drawer lists.
const DRAWER_HISTORY: usize = 20;

/// The Team column's refresh status: progress while the roster is read, then the outcome.
pub(in crate::agent_board) fn team_feedback_rows(panel: &AgentBoard) -> Rows {
    let feedback = if panel.participant_refresh_pending() {
        Some((board_copy::TEAM_REFRESHING, false))
    } else {
        panel
            .participant_notice
            .as_ref()
            .map(|(text, failed)| (text.as_str(), *failed))
    };
    feedback
        .map(|(text, failed)| vec![label(text, Appearance::SectionStatus { failed })])
        .into_iter()
        .collect()
}

/// What the agent drawer shows: its header, its rows and the message box in its footer.
pub(in crate::agent_board) struct AgentDrawer {
    pub header: Vec<Cell>,
    pub rows: Rows,
    pub footer: Vec<Cell>,
}

pub(in crate::agent_board) fn agent_drawer(
    state: &AppState,
    board: &Board,
    name: &str,
    width: usize,
) -> AgentDrawer {
    let panel = &state.agent_board;
    let close = button(board_copy::CLOSE, Action::CloseDrawer);
    let Some(member) = board.participants.iter().find(|member| member.name == name) else {
        return AgentDrawer {
            header: vec![label(name, Appearance::DrawerTitle), close],
            rows: vec![vec![label(board_copy::NO_AGENTS, Appearance::Muted)]],
            footer: Vec::new(),
        };
    };
    let events = board_events(panel, board);
    let state_pill = board_copy::card_state(member, board, events);
    let header = vec![
        label(state_pill.label, Appearance::StatePill(state_pill.tone)),
        label(name, Appearance::DrawerTitle),
        close,
    ];
    let mut rows = vec![
        vec![label(
            board_copy::agent_drawer_identity(member, panel.now_ms()),
            Appearance::Muted,
        )],
        vec![
            label("", Appearance::LabelSized),
            if member.online {
                button(board_copy::OPEN_TERMINAL, Action::Focus(member.pane))
            } else {
                button(
                    board_copy::RECONNECT,
                    Action::Edit(EditorKind::Reconnect(name.to_string())),
                )
            },
            control(
                board_copy::MORE_ACTIONS,
                Action::AgentMenu(name.to_string()),
                if panel.more_actions_open.as_deref() == Some(name) {
                    Appearance::Selected
                } else {
                    Appearance::Button
                },
            ),
        ],
    ];
    menu_rows(&mut rows, panel, board, events, member, width);
    rows.push(vec![label(
        board_copy::SECTION_TERMINAL,
        Appearance::Section,
    )]);
    tail_rows(&mut rows, panel, member, width);
    rows.push(vec![label(board_copy::SECTION_TASKS, Appearance::Section)]);
    task_rows(&mut rows, panel, board, events, member);
    rows.push(vec![label(board_copy::SECTION_THREAD, Appearance::Section)]);
    thread_rows(&mut rows, panel, events, name, width);
    if let Some(error) = &panel.thread_error {
        rows.push(vec![label(
            error.clone(),
            Appearance::SectionStatus { failed: true },
        )]);
    }
    AgentDrawer {
        header,
        rows,
        footer: vec![
            control(
                board_copy::thread_placeholder(name),
                Action::ThreadField,
                Appearance::Input,
            ),
            button(board_copy::SEND_MESSAGE, Action::SendThread),
        ],
    }
}

/// The open "More actions" menu, or the removal question it leads to.
fn menu_rows(
    rows: &mut Rows,
    panel: &AgentBoard,
    board: &Board,
    events: &[Event],
    member: &Participant,
    width: usize,
) {
    let name = &member.name;
    let blocker = panel.participant_removal_blocker(name);
    if blocker.is_none() && panel.confirm_leave.as_ref() == Some(name) {
        // Removing is the one action that cannot be undone from the board, so it asks
        // first, with the choice to keep the agent focused second.
        append_wrapped_as(
            rows,
            &board_copy::remove_question(name),
            width,
            Appearance::Explanation,
        );
        rows.push(vec![
            label("", Appearance::LabelSized),
            control(
                board_copy::remove_agent(name),
                Action::Request(Request::Leave { name: name.clone() }),
                Appearance::Danger,
            ),
            button(board_copy::KEEP, Action::ConfirmLeave(None)),
        ]);
        return;
    }
    if panel.more_actions_open.as_ref() != Some(name) {
        return;
    }
    if member.online && board.orchestrator.as_ref() != Some(name) {
        rows.push(vec![control(
            board_copy::MAKE_ORCHESTRATOR,
            Action::Lead(name.clone()),
            Appearance::Menu,
        )]);
    }
    rows.push(vec![control(
        if member.nudges {
            board_copy::PAUSE_NUDGES
        } else {
            board_copy::RESUME_NUDGES
        },
        Action::SetNudges {
            name: name.clone(),
            enabled: !member.nudges,
        },
        Appearance::Menu,
    )]);
    if let Some(brief) = undelivered_brief(events, name) {
        rows.push(vec![control(
            board_copy::COPY_BRIEF,
            Action::CopyBrief(brief.to_string()),
            Appearance::Menu,
        )]);
        rows.push(vec![control(
            "Edit brief",
            Action::Edit(EditorKind::Brief(brief.to_string())),
            Appearance::Menu,
        )]);
    }
    match blocker {
        Some(blocker) => {
            rows.push(vec![label(
                board_copy::REMOVE_FROM_BOARD,
                Appearance::DisabledRemove(blocker),
            )]);
            append_wrapped_as(rows, blocker.message(), width, Appearance::Explanation);
        }
        None => rows.push(vec![control(
            board_copy::REMOVE_FROM_BOARD,
            Action::ConfirmLeave(Some(name.clone())),
            Appearance::Danger,
        )]),
    }
}

/// The brief the daemon last failed to type into the agent's pane, if it has not joined
/// again since.
fn undelivered_brief<'a>(events: &'a [Event], name: &str) -> Option<&'a str> {
    events.iter().rev().find_map(|event| match &event.kind {
        EventKind::BriefUndelivered { name: agent, brief } if agent == name => {
            Some(Some(brief.as_str()))
        }
        EventKind::Joined { name: agent, .. } if agent == name => Some(None),
        _ => None,
    })?
}

/// The last rows of the agent's terminal, in the terminal font.
fn tail_rows(rows: &mut Rows, panel: &AgentBoard, member: &Participant, width: usize) {
    if !member.online {
        append_wrapped_as(
            rows,
            &board_copy::tail_offline(&member.name),
            width,
            Appearance::Muted,
        );
        return;
    }
    match panel.tail.as_ref().filter(|(name, _)| *name == member.name) {
        None => rows.push(vec![label(board_copy::TAIL_LOADING, Appearance::Muted)]),
        Some((_, Err(error))) => append_wrapped_as(
            rows,
            &board_copy::tail_failed(error),
            width,
            Appearance::SectionStatus { failed: true },
        ),
        Some((_, Ok(lines))) if lines.is_empty() => {
            rows.push(vec![label(board_copy::TAIL_EMPTY, Appearance::Muted)]);
        }
        Some((_, Ok(lines))) => {
            rows.extend(
                lines
                    .iter()
                    .map(|line| vec![label(line.clone(), Appearance::Mono)]),
            );
        }
    }
}

/// The agent's work: in progress, then queued, then its newest results; "Claim next" when
/// it has a task it can take.
fn task_rows(
    rows: &mut Rows,
    panel: &AgentBoard,
    board: &Board,
    events: &[Event],
    member: &Participant,
) {
    let name = &member.name;
    let mine = |claimed: bool| {
        board
            .tasks
            .iter()
            .filter(move |task| task.to == *name && task.claimed == claimed)
    };
    let mut any = false;
    for (claimed, pill) in [(true, TaskPill::InProgress), (false, TaskPill::Queued)] {
        for task in mine(claimed) {
            any = true;
            rows.push(vec![
                label("", Appearance::LabelSized),
                button(
                    board_copy::drawer_task_line(pill, &task.goal),
                    Action::TaskDetails(task.id),
                ),
            ]);
        }
    }
    for event in events
        .iter()
        .rev()
        .filter(|event| {
            matches!(&event.kind, EventKind::TaskFinished { name: agent, .. } if agent == name)
        })
        .take(DRAWER_HISTORY)
    {
        if let Some(EventKind::TaskFinished {
            task,
            outcome,
            result,
            ..
        }) = result_event(panel, event.sequence)
        {
            any = true;
            let goal = retained_brief(panel, *task).map_or_else(
                || result.lines().next().unwrap_or_default().to_string(),
                |brief| brief.goal.clone(),
            );
            rows.push(vec![
                label("", Appearance::LabelSized),
                button(
                    board_copy::drawer_task_line(TaskPill::for_outcome(*outcome), &goal),
                    Action::ResultDetails(event.sequence),
                ),
            ]);
        }
    }
    if !any {
        rows.push(vec![label(board_copy::AGENT_NO_TASKS, Appearance::Muted)]);
    }
    if member.online && mine(false).next().is_some() {
        if board.managed_busy.contains(name) {
            rows.push(vec![label(
                format!("{name} has a managed task to finish or recover."),
                Appearance::Muted,
            )]);
        } else {
            rows.push(vec![
                label("", Appearance::LabelSized),
                button(
                    board_copy::CLAIM_NEXT,
                    Action::Request(Request::Claim { name: name.clone() }),
                ),
            ]);
        }
    }
}

/// Messages between the agent and anyone, oldest first: the conversation's, with what its
/// inbox read added.
fn thread_rows(rows: &mut Rows, panel: &AgentBoard, events: &[Event], name: &str, width: usize) {
    let inbox = panel
        .agent_inbox
        .as_ref()
        .filter(|(agent, _)| agent == name)
        .map_or(&[][..], |(_, messages)| messages.as_slice());
    let mut thread: Vec<&Event> = events
        .iter()
        .chain(inbox)
        .filter(|event| {
            matches!(&event.kind, EventKind::Message { from, to, .. } if from == name || to == name)
        })
        .collect();
    thread.sort_by_key(|event| event.sequence);
    thread.dedup_by_key(|event| event.sequence);
    if thread.is_empty() {
        rows.push(vec![label(
            board_copy::thread_empty(name),
            Appearance::Muted,
        )]);
        return;
    }
    let skip = thread.len().saturating_sub(DRAWER_HISTORY);
    for event in &thread[skip..] {
        if let EventKind::Message { from, to, text } = &event.kind {
            let offset = panel.utc_offset_at(event.at_ms);
            rows.push(vec![label(
                board_copy::message_header(event.at_ms, from, to, offset),
                Appearance::MessageMeta,
            )]);
            let text = board_copy::message_text(text);
            append_wrapped_as(rows, &text, width, Appearance::MessageBody);
        }
    }
}
