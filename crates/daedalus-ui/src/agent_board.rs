use crate::{layout::Rect, state::AppState};
use daedalus_proto::agent_bus::{ApprovalMode, Board, Event, EventKind, Outcome, Request, Task};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use std::time::Instant;
use uuid::Uuid;
mod editor;
pub mod plans;
pub use editor::{Editor, EditorKind, Field};
pub use plans::{PlanAction, PlanView};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    #[default]
    Tasks,
    Agents,
    Activity,
    Inbox,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Toggle,
    Tab(Tab),
    Focus(PaneId),
    Join(PaneId),
    Lead(String),
    Approve(Uuid),
    Reject(Uuid),
    Mode(ApprovalMode),
    Page(isize),
    Request(Request),
    Edit(EditorKind),
    Field(Field, Uuid),
    SetField(Field, Uuid, String),
    SetOutcome(Outcome),
    Submit,
    CancelEdit,
    Inbox(String),
    Plan(PlanAction),
}

#[derive(Debug, Default)]
pub struct AgentBoard {
    pub supported: bool,
    pub plans_supported: bool,
    pub plans: plans::Plans,
    pub workspace: Option<WorkspaceId>,
    pub visible: Option<bool>,
    pub tab: Tab,
    pub first: usize,
    pub focused: Option<Action>,
    pub snapshot: Option<Board>,
    pub pending: Option<Uuid>,
    pub deferred: Option<daedalus_proto::agent_bus::Request>,
    pub refresh_at: Option<Instant>,
    pub error: Option<String>,
    pub editor: Option<Editor>,
    pub inbox_member: Option<String>,
    pub inbox_tasks: Vec<Task>,
    pub inbox_events: Vec<Event>,
    pub inbox_cursor: u64,
    pub timeline: Vec<Event>,
    pub timeline_cursor: u64,
    pub timeline_gap: bool,
    pub inbox_gap: bool,
    pub active_request: Option<Request>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Title,
    Muted,
    Section,
    Card,
    Button,
    Selected,
    Primary,
    Input,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub rect: Rect,
    pub label: String,
    pub appearance: Appearance,
    pub action: Option<Action>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardLayout {
    pub bounds: Rect,
    pub editor_session: Option<Uuid>,
    pub items: Vec<Item>,
    pub max_first: usize,
}

pub fn agent_panes(state: &AppState) -> impl Iterator<Item = PaneId> + '_ {
    state.active_workspace().into_iter().flat_map(|workspace| {
        workspace.panes.iter().copied().filter(|id| {
            state.panes.get(id).is_some_and(|pane| {
                pane.summary.role == PaneRole::Agent
                    && !matches!(
                        pane.summary.status,
                        daedalus_proto::PaneStatus::Exited { .. }
                    )
            })
        })
    })
}

pub fn is_visible(state: &AppState) -> bool {
    state.active_workspace_id.is_some()
        && state.agent_board.visible.unwrap_or_else(|| {
            (state.agent_board.supported || state.agent_board.plans_supported)
                && agent_panes(state).nth(1).is_some()
        })
}

fn button(rect: Rect, label: impl Into<String>, action: Action, appearance: Appearance) -> Item {
    Item {
        rect,
        label: label.into(),
        appearance,
        action: Some(action),
    }
}

pub fn header_button(header: Rect, scale: f32, open: bool) -> Item {
    let width = (108. * scale).min(header.width * 0.42);
    button(
        Rect::new(
            header.right() - width - 10. * scale,
            header.y + 6. * scale,
            width,
            header.height - 12. * scale,
        ),
        "Agents",
        Action::Toggle,
        if open {
            Appearance::Selected
        } else {
            Appearance::Button
        },
    )
}

struct Card {
    label: String,
    detail: String,
    buttons: Vec<(String, Action, Appearance)>,
}

fn task_cards(board: &Board) -> Vec<Card> {
    let mut cards = Vec::new();
    let lead = board
        .orchestrator
        .as_ref()
        .filter(|name| online(board, name));
    for task in &board.proposals {
        let mut buttons = vec![
            (
                "Approve".into(),
                Action::Approve(task.id),
                Appearance::Primary,
            ),
            ("Reject".into(), Action::Reject(task.id), Appearance::Button),
        ];
        if let Some(from) = lead {
            buttons.push((
                "Cancel task".into(),
                Action::Request(Request::Cancel {
                    from: from.clone(),
                    task: task.id,
                }),
                Appearance::Button,
            ));
        }
        cards.push(Card {
            label: format!("Needs approval · {}", task.goal),
            detail: format!("{} → {} · Done when {}", task.from, task.to, task.done_when),
            buttons,
        });
    }
    for task in board
        .tasks
        .iter()
        .filter(|task| !task.claimed)
        .chain(board.tasks.iter().filter(|task| task.claimed))
    {
        let phase = if task.claimed {
            "In progress"
        } else {
            "Queued"
        };
        let mut buttons = board
            .participants
            .iter()
            .find(|member| member.name == task.to && member.online)
            .map(|member| {
                vec![(
                    "Open terminal".into(),
                    Action::Focus(member.pane),
                    Appearance::Button,
                )]
            })
            .unwrap_or_default();
        if board
            .participants
            .iter()
            .any(|member| member.name == task.to && member.online)
        {
            if task.claimed {
                buttons.push((
                    "Finish".into(),
                    Action::Edit(EditorKind::Finish {
                        name: task.to.clone(),
                        task: task.id,
                    }),
                    Appearance::Primary,
                ));
            } else {
                buttons.push((
                    "Claim next".into(),
                    Action::Request(Request::Claim {
                        name: task.to.clone(),
                    }),
                    Appearance::Primary,
                ));
            }
        }
        if let Some(from) = lead {
            buttons.push((
                "Cancel task".into(),
                Action::Request(Request::Cancel {
                    from: from.clone(),
                    task: task.id,
                }),
                Appearance::Button,
            ));
        }
        cards.push(Card {
            label: format!("{phase} · {}", task.goal),
            detail: format!("{} · Done when {}", task.to, task.done_when),
            buttons,
        });
    }
    for event in board
        .recent
        .iter()
        .rev()
        .filter(|event| {
            matches!(
                event.kind,
                EventKind::TaskFinished {
                    outcome: Outcome::Blocked,
                    ..
                }
            )
        })
        .chain(board.recent.iter().rev().filter(|event| {
            matches!(
                event.kind,
                EventKind::TaskFinished {
                    outcome: Outcome::Completed,
                    ..
                }
            )
        }))
    {
        if let EventKind::TaskFinished {
            name,
            task,
            outcome,
            result,
        } = &event.kind
        {
            let phase = match outcome {
                Outcome::Completed => "Done",
                Outcome::Blocked => "Blocked",
            };
            let title = board
                .recent
                .iter()
                .find_map(|event| match &event.kind {
                    EventKind::TaskDispatched { task: detail } if detail.id == *task => {
                        Some(detail.goal.as_str())
                    }
                    _ => None,
                })
                .unwrap_or(name);
            cards.push(Card {
                label: format!("{phase} · {title}"),
                detail: format!("{name} · {result}"),
                buttons: Vec::new(),
            });
        }
    }
    cards
}

fn participant_cards(state: &AppState, board: &Board) -> Vec<Card> {
    let mut cards = Vec::new();
    for pane in agent_panes(state) {
        let mut buttons = vec![(
            "Open terminal".into(),
            Action::Focus(pane),
            Appearance::Button,
        )];
        let label;
        let detail;
        if let Some(member) = board.participants.iter().find(|member| member.pane == pane) {
            label = member.name.clone();
            if board.orchestrator.as_deref() == Some(member.name.as_str()) {
                detail = "Orchestrator";
            } else {
                detail = "Participant · pane open";
                buttons.push((
                    "Set orchestrator".into(),
                    Action::Lead(member.name.clone()),
                    Appearance::Button,
                ));
            }
            buttons.push((
                "Inbox".into(),
                Action::Inbox(member.name.clone()),
                Appearance::Button,
            ));
            buttons.push((
                "Leave".into(),
                Action::Request(Request::Leave {
                    name: member.name.clone(),
                }),
                Appearance::Button,
            ));
        } else {
            label = format!("Agent · {}", &pane.0.simple().to_string()[..8]);
            detail = "Open pane · registration available";
            buttons.push(("Join board".into(), Action::Join(pane), Appearance::Primary));
            buttons.push((
                "Join as".into(),
                Action::Edit(EditorKind::Join(pane)),
                Appearance::Button,
            ));
        }
        cards.push(Card {
            label,
            detail: detail.into(),
            buttons,
        });
    }
    cards.extend(
        board
            .participants
            .iter()
            .filter(|member| !member.online)
            .map(|member| Card {
                label: member.name.clone(),
                detail: "Pane closed".into(),
                buttons: vec![(
                    "Leave".into(),
                    Action::Request(Request::Leave {
                        name: member.name.clone(),
                    }),
                    Appearance::Button,
                )],
            }),
    );
    cards
}

fn activity_cards(events: &[Event]) -> Vec<Card> {
    events
        .iter()
        .rev()
        .map(|event| {
            let (label, detail) = match &event.kind {
                EventKind::Message { from, to, text } => (format!("{from} → {to}"), text.clone()),
                EventKind::TaskDispatched { task } => {
                    (format!("Queued · {}", task.goal), task.to.clone())
                }
                EventKind::TaskFinished {
                    name,
                    outcome,
                    result,
                    ..
                } => (
                    format!(
                        "{} · {name}",
                        if *outcome == Outcome::Blocked {
                            "Blocked"
                        } else {
                            "Done"
                        }
                    ),
                    result.clone(),
                ),
                EventKind::TaskProposed { task } => {
                    (format!("Proposed · {}", task.goal), task.to.clone())
                }
                EventKind::TaskRejected { to, .. } => ("Proposal rejected".into(), to.clone()),
                EventKind::Joined { name, .. } => ("Participant joined".into(), name.clone()),
                EventKind::ParticipantLeft { name } => ("Participant left".into(), name.clone()),
                EventKind::OrchestratorSelected { name } => {
                    ("Orchestrator selected".into(), name.clone())
                }
                EventKind::ApprovalModeChanged { mode } => {
                    ("Approval mode changed".into(), format!("{mode:?}"))
                }
                EventKind::TaskClaimed { name, .. } => ("Task claimed".into(), name.clone()),
                EventKind::TaskCancelled { by, to, .. } => {
                    ("Task cancelled".into(), format!("{by} · {to}"))
                }
            };
            Card {
                label,
                detail,
                buttons: Vec::new(),
            }
        })
        .collect()
}

pub fn layout(state: &AppState, bounds: Rect, s: f32) -> BoardLayout {
    let board = &state.agent_board;
    let snapshot = board
        .snapshot
        .as_ref()
        .filter(|_| board.workspace == state.active_workspace_id);
    let mut items = Vec::new();
    let pad = 14. * s;
    let x = bounds.x + pad;
    let w = (bounds.width - pad * 2.).max(0.);
    let row = |y: f32, height: f32| Rect::new(x, bounds.y + y * s, w, height * s);
    let text = |rect, label: String, appearance| Item {
        rect,
        label,
        appearance,
        action: None,
    };
    if board.workspace == state.active_workspace_id
        && let Some(editor) = &board.editor
    {
        if editor.kind.is_plan() {
            return plans::editor_layout(board, editor, bounds, s);
        }
        return editor_layout(editor, state, bounds, s);
    }
    if board.plans_supported && board.workspace == state.active_workspace_id {
        if let Some(view) = &board.plans.view {
            return plans::layout(board, view, bounds, s);
        }
        if snapshot.is_none() {
            let mut layout = plans::layout(board, &PlanView::Overview, bounds, s);
            layout
                .items
                .retain(|item| item.action != Some(Action::Plan(PlanAction::Close)));
            return layout;
        }
    }
    let plan_height = if board.plans_supported { 64. } else { 0. };
    items.push(text(
        row(12., 29.),
        "Agent coordination".into(),
        Appearance::Title,
    ));
    let Some(snapshot) = snapshot else {
        let message = if !board.supported {
            "Update the daemon to use the agent board."
        } else {
            board
                .error
                .as_deref()
                .unwrap_or("Loading workspace agents…")
        };
        items.push(text(row(47., 30.), message.into(), Appearance::Muted));
        return BoardLayout {
            bounds,
            editor_session: None,
            items,
            max_first: 0,
        };
    };
    let lead = snapshot
        .orchestrator
        .as_deref()
        .unwrap_or("Choose an orchestrator in Agents");
    items.push(text(
        row(44., 25.),
        format!("Orchestrator · {lead}"),
        Appearance::Section,
    ));

    let modes = [
        (ApprovalMode::RequireApproval, "Require approval"),
        (ApprovalMode::AutoStart, "Auto-start"),
    ];
    items.push(text(
        row(76., 19.),
        "DISPATCH SETTINGS".into(),
        Appearance::Muted,
    ));
    let mode_w = ((w - 6. * s) * 0.5).max(0.);
    for (index, (mode, label)) in modes.into_iter().enumerate() {
        items.push(button(
            Rect::new(
                x + index as f32 * (mode_w + 6. * s),
                bounds.y + 99. * s,
                mode_w,
                28. * s,
            ),
            label,
            Action::Mode(mode),
            if snapshot.mode == mode {
                Appearance::Selected
            } else {
                Appearance::Button
            },
        ));
    }
    if board.plans_supported {
        plans::compact(board, row(138., 54.), s, &mut items);
    }
    let tab_w = ((w - 18. * s) / 4.).max(0.);
    for (index, (tab, label)) in [
        (Tab::Tasks, "Tasks"),
        (Tab::Agents, "Agents"),
        (Tab::Activity, "Timeline"),
        (Tab::Inbox, "Inbox"),
    ]
    .into_iter()
    .enumerate()
    {
        let label = if tab == Tab::Tasks && !snapshot.proposals.is_empty() {
            format!("{label} · {}", snapshot.proposals.len())
        } else {
            label.into()
        };
        items.push(button(
            Rect::new(
                x + index as f32 * (tab_w + 6. * s),
                bounds.y + (144. + plan_height) * s,
                tab_w,
                30. * s,
            ),
            label,
            Action::Tab(tab),
            if board.tab == tab {
                Appearance::Selected
            } else {
                Appearance::Button
            },
        ));
    }

    let tools = match board.tab {
        Tab::Tasks => {
            let mut tools = Vec::new();
            if snapshot
                .orchestrator
                .as_ref()
                .is_some_and(|name| online(snapshot, name))
                && snapshot
                    .participants
                    .iter()
                    .filter(|member| member.online)
                    .count()
                    > 1
            {
                tools.push(("Dispatch task", Action::Edit(EditorKind::Dispatch)));
            }
            tools
        }
        Tab::Agents => vec![("Refresh participants", Action::Request(Request::List))],
        Tab::Activity => vec![(
            "Refresh timeline",
            Action::Request(Request::Timeline {
                after: board.timeline_cursor,
            }),
        )],
        Tab::Inbox => board
            .inbox_member
            .as_ref()
            .map(|name| {
                vec![(
                    "Refresh inbox",
                    Action::Request(Request::Inbox {
                        name: name.clone(),
                        after: board.inbox_cursor,
                    }),
                )]
            })
            .unwrap_or_default(),
    };
    let mut tools = tools;
    if matches!(board.tab, Tab::Tasks | Tab::Inbox)
        && snapshot.participants.len() > 1
        && snapshot.participants.iter().any(|member| member.online)
    {
        tools.push(("Send message", Action::Edit(EditorKind::Message)));
    }
    for (index, (label, action)) in tools.into_iter().enumerate() {
        items.push(button(
            Rect::new(
                x + index as f32 * (mode_w + 6. * s),
                bounds.y + (182. + plan_height) * s,
                mode_w,
                28. * s,
            ),
            label,
            action,
            Appearance::Button,
        ));
    }
    let cards = match board.tab {
        Tab::Tasks => task_cards(snapshot),
        Tab::Agents => participant_cards(state, snapshot),
        Tab::Activity => activity_cards(if board.timeline.is_empty() {
            &snapshot.recent
        } else {
            &board.timeline
        }),
        Tab::Inbox if board.inbox_member.is_none() => snapshot
            .participants
            .iter()
            .map(|member| Card {
                label: member.name.clone(),
                detail: String::new(),
                buttons: vec![(
                    "Open inbox".into(),
                    Action::Inbox(member.name.clone()),
                    Appearance::Button,
                )],
            })
            .collect(),
        Tab::Inbox => {
            let mut cards = activity_cards(&board.inbox_events);
            cards.extend(board.inbox_tasks.iter().map(|task| Card {
                label: task.goal.clone(),
                detail: format!("Done when {}", task.done_when),
                buttons: Vec::new(),
            }));
            cards
        }
    };
    if cards.is_empty() {
        let empty = match board.tab {
            Tab::Tasks => "No tasks yet. Send a goal to the orchestrator.",
            Tab::Agents => "Open an agent pane to get started.",
            Tab::Activity if board.timeline_gap => "Older timeline entries are unavailable.",
            Tab::Activity => "Messages and task results will appear here.",
            Tab::Inbox if board.inbox_gap => "Older inbox entries are unavailable.",
            Tab::Inbox => "No messages or tasks in this inbox.",
        };
        items.push(text(
            row(224. + plan_height, 30.),
            empty.into(),
            Appearance::Muted,
        ));
    }
    let visible = ((bounds.height / s - 265. - plan_height) / 92.)
        .floor()
        .max(1.) as usize;
    let max_first = cards.len().saturating_sub(visible);
    let first = board.first.min(max_first);
    for (i, card) in cards.iter().skip(first).take(visible).enumerate() {
        let y = 221. + plan_height + 92. * i as f32;
        if row(y, 83.).bottom() > bounds.bottom() {
            break;
        }
        items.push(text(row(y, 83.), String::new(), Appearance::Card));
        items.push(text(
            row(y + 4., 23.),
            card.label.clone(),
            Appearance::Section,
        ));
        items.push(text(
            row(y + 26., 20.),
            card.detail.clone(),
            Appearance::Muted,
        ));
        let count = card.buttons.len().max(2) as f32;
        let bw = ((w - 12. * s) / count).max(0.);
        for (i, (label, action, appearance)) in card.buttons.iter().enumerate() {
            items.push(button(
                Rect::new(
                    x + 5. * s + i as f32 * (bw + 2. * s),
                    bounds.y + (y + 49.) * s,
                    bw,
                    26. * s,
                ),
                label.clone(),
                action.clone(),
                *appearance,
            ));
        }
    }
    if cards.len() > visible && bounds.height >= (315. + plan_height) * s {
        let y = bounds.bottom() - 42. * s;
        if first > 0 {
            items.push(button(
                Rect::new(x, y, mode_w, 28. * s),
                "Previous",
                Action::Page(-(visible as isize)),
                Appearance::Button,
            ));
        }
        if first + visible < cards.len() {
            items.push(button(
                Rect::new(x + mode_w + 6. * s, y, mode_w, 28. * s),
                "Next",
                Action::Page(visible as isize),
                Appearance::Button,
            ));
        }
    }
    if (board.tab == Tab::Activity && board.timeline_gap)
        || (board.tab == Tab::Inbox && board.inbox_gap)
    {
        items.push(text(
            row(77., 19.),
            "Older events are unavailable".into(),
            Appearance::Muted,
        ));
    }
    if let Some(error) = &board.error {
        items.push(text(row(12., 29.), error.clone(), Appearance::Title));
        items[0].label.clear();
    }
    BoardLayout {
        bounds,
        editor_session: None,
        items,
        max_first,
    }
}

pub fn plans_expanded(state: &AppState) -> bool {
    let board = &state.agent_board;
    board.workspace == state.active_workspace_id
        && (matches!(
            board.plans.view,
            Some(PlanView::Plan(_) | PlanView::Task(_, _))
        ) || board
            .editor
            .as_ref()
            .is_some_and(|editor| editor.kind.is_plan()))
}

fn online(board: &Board, name: &str) -> bool {
    board
        .participants
        .iter()
        .any(|member| member.name == name && member.online)
}

fn editor_layout(editor: &Editor, state: &AppState, bounds: Rect, s: f32) -> BoardLayout {
    let mut items = Vec::new();
    let pad = 14. * s;
    let x = bounds.x + pad;
    let w = (bounds.width - pad * 2.).max(0.);
    let row = |y: f32, h: f32| Rect::new(x, bounds.y + y * s, w, h * s);
    items.push(Item {
        rect: row(12., 29.),
        label: editor.kind.title().into(),
        appearance: Appearance::Title,
        action: None,
    });
    for (index, field) in editor.fields().iter().enumerate() {
        let y = 47. + index as f32 * 44.;
        let value = editor.value(*field);
        let label = if value.is_empty() {
            field.label().into()
        } else {
            format!("{} · {value}", field.label())
        };
        items.push(button(
            row(y, 36.),
            label,
            Action::Field(*field, editor.session),
            Appearance::Input,
        ));
    }
    let mut y = 56. + editor.fields().len() as f32 * 44.;
    let left = row(y, 32.);
    let w2 = ((w - 6. * s) / 2.).max(0.);
    let pair =
        |rect: Rect, index: f32| Rect::new(x + (w2 + 6. * s) * index, rect.y, w2, rect.height);
    if matches!(editor.kind, EditorKind::Finish { .. }) {
        for (index, (outcome, label)) in [
            (Outcome::Completed, "Completed"),
            (Outcome::Blocked, "Blocked"),
        ]
        .into_iter()
        .enumerate()
        {
            items.push(button(
                pair(left, index as f32),
                label,
                Action::SetOutcome(outcome),
                if editor.outcome == outcome {
                    Appearance::Selected
                } else {
                    Appearance::Button
                },
            ));
        }
        y += 40.;
    }
    items.push(button(
        pair(row(y, 32.), 0.),
        "Cancel",
        Action::CancelEdit,
        Appearance::Button,
    ));
    items.push(button(
        pair(row(y, 32.), 1.),
        "Submit",
        Action::Submit,
        Appearance::Primary,
    ));
    if let Some(error) = editor.error.as_ref().or(state.agent_board.error.as_ref()) {
        items.push(Item {
            rect: row(y + 39., 34.),
            label: error.clone(),
            appearance: Appearance::Muted,
            action: None,
        });
    }
    BoardLayout {
        bounds,
        editor_session: Some(editor.session),
        items,
        max_first: 0,
    }
}
