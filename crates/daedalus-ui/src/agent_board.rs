use crate::{layout::Rect, state::AppState};
use daedalus_proto::agent_bus::{ApprovalMode, Board, EventKind, Outcome};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use std::time::Instant;
use uuid::Uuid;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Tasks,
    Agents,
    Activity,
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
}

#[derive(Debug, Default)]
pub struct AgentBoard {
    pub supported: bool,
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
        && state
            .agent_board
            .visible
            .unwrap_or_else(|| state.agent_board.supported && agent_panes(state).nth(1).is_some())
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
    for task in &board.proposals {
        cards.push(Card {
            label: format!("Needs approval · {}", task.goal),
            detail: format!("{} → {} · Done when {}", task.from, task.to, task.done_when),
            buttons: vec![
                (
                    "Approve".into(),
                    Action::Approve(task.id),
                    Appearance::Primary,
                ),
                ("Reject".into(), Action::Reject(task.id), Appearance::Button),
            ],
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
        let buttons = board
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
        } else {
            label = format!("Agent · {}", &pane.0.simple().to_string()[..8]);
            detail = "Open pane · registration available";
            buttons.push(("Join board".into(), Action::Join(pane), Appearance::Primary));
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
                buttons: Vec::new(),
            }),
    );
    cards
}

fn activity_cards(board: &Board) -> Vec<Card> {
    board
        .recent
        .iter()
        .rev()
        .filter_map(|event| {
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
                _ => return None,
            };
            Some(Card {
                label,
                detail,
                buttons: Vec::new(),
            })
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
    let tab_w = ((w - 12. * s) / 3.).max(0.);
    for (index, (tab, label)) in [
        (Tab::Tasks, "Tasks"),
        (Tab::Agents, "Agents"),
        (Tab::Activity, "Activity"),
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
                bounds.y + 144. * s,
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

    let cards = match board.tab {
        Tab::Tasks => task_cards(snapshot),
        Tab::Agents => participant_cards(state, snapshot),
        Tab::Activity => activity_cards(snapshot),
    };
    if cards.is_empty() {
        let empty = match board.tab {
            Tab::Tasks => "No tasks yet. Send a goal to the orchestrator.",
            Tab::Agents => "Open an agent pane to get started.",
            Tab::Activity => "Messages and task results will appear here.",
        };
        items.push(text(row(190., 30.), empty.into(), Appearance::Muted));
    }
    let visible = ((bounds.height / s - 232.) / 92.).floor().max(1.) as usize;
    let max_first = cards.len().saturating_sub(visible);
    let first = board.first.min(max_first);
    for (i, card) in cards.iter().skip(first).take(visible).enumerate() {
        let y = 187. + 92. * i as f32;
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
    if cards.len() > visible && bounds.height >= 315. * s {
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
    if let Some(error) = &board.error {
        items.push(text(row(12., 29.), error.clone(), Appearance::Title));
        items[0].label.clear();
    }
    BoardLayout {
        bounds,
        items,
        max_first,
    }
}
