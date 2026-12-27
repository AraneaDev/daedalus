//! Viewer-local, cross-workspace inbox. The visible Board has its own lifecycle.
//! A palette row gets a stable opaque handle while its exact target remains present.
mod alerts;
mod rail;
mod reads;
pub use alerts::AlertReceipts;
use daedalus_proto::rpc::InboxReceipt;
pub use rail::{AgentGroup, AgentRow};
pub use reads::{InboxConnection, ReadError, WindowReads};

use super::{AppState, ConnectionState, GlobalCommand, WorkspaceView};
use crate::agent_board::{AgentBoard, AttentionTarget};
use daedalus_proto::{
    AgentState, PaneId, PaneRole, PaneStatus, WorkspaceId,
    agent_bus::{Board, EventKind, Outcome},
    agent_plan,
    types::{ProgramState, ProgramStatus},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Instant,
};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InboxPane {
    pub generation: u64,
    pub workspace: WorkspaceId,
    pub pane: PaneId,
    pub role: PaneRole,
    pub status: InboxStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InboxStatus {
    Agent(AgentState),
    Report(ProgramStatus),
}

impl InboxStatus {
    pub fn from_summary(pane: &daedalus_proto::PaneSummary) -> Option<Self> {
        if let Some(report) = pane.program_status {
            if matches!(pane.status, PaneStatus::Exited { .. })
                && !matches!(report.state, ProgramState::Done | ProgramState::Error)
            {
                return None;
            }
            return Some(Self::Report(report));
        }
        (pane.role == PaneRole::Agent).then_some(Self::Agent(pane.agent_state?))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Report(report) => match report.state {
                ProgramState::Blocked => "Blocked",
                ProgramState::Working => "Working",
                ProgramState::Done => "Done",
                ProgramState::Idle => "Idle",
                ProgramState::Error => "Error",
            },
            Self::Agent(AgentState::Thinking) => "Working",
            Self::Agent(AgentState::WaitingForApproval) => "Waiting for approval",
            Self::Agent(other) => other.header_label(),
        }
    }

    pub fn header_label(self) -> &'static str {
        match self {
            Self::Agent(state) => state.header_label(),
            Self::Report(_) => self.label(),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Agent(state) => state.header_description(),
            Self::Report(_) => self.label(),
        }
    }

    pub fn waiting(self) -> bool {
        matches!(
            self,
            Self::Agent(AgentState::WaitingForApproval)
                | Self::Report(ProgramStatus {
                    state: ProgramState::Blocked,
                    ..
                })
        )
    }

    fn rank(self) -> u8 {
        match self {
            Self::Report(report) => match report.state {
                ProgramState::Blocked => 0,
                ProgramState::Error => 1,
                ProgramState::Done => 2,
                ProgramState::Working => 3,
                ProgramState::Idle => 4,
            },
            Self::Agent(AgentState::WaitingForApproval) => 0,
            Self::Agent(AgentState::Error) => 1,
            Self::Agent(AgentState::Thinking) => 3,
            Self::Agent(AgentState::Idle) => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentJump {
    Next,
    Previous,
    Index(usize),
}

pub type Receipt = (u64, Uuid);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Destination {
    Agent(InboxPane),
    Machine(crate::machines::HostTarget),
    Stale(Uuid),
    Decision(AttentionTarget),
    Completion(Receipt),
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub generation: u64,
    pub workspace: WorkspaceId,
    pub destination: Destination,
    pub pane: Option<PaneId>,
}

#[derive(Debug)]
struct Row {
    key: Uuid,
    target: Target,
    label: String,
    search: String,
    rank: u8,
    pinned: bool,
}

#[derive(Debug, Default)]
struct Snapshot {
    panel: AgentBoard,
    helpers: Vec<daedalus_proto::actions_v2::HelperLink>,
    board_ticket: Option<Uuid>,
    plan_ticket: Option<Uuid>,
    read: HashSet<Receipt>,
}

impl Snapshot {
    fn busy(&self) -> bool {
        self.board_ticket.is_some() || self.plan_ticket.is_some()
    }
}

#[derive(Debug)]
pub struct PendingAgent {
    pub ticket: Uuid,
    pub target: InboxPane,
    pub palette: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Inbox {
    pub pending_agent: Option<PendingAgent>,
    generation: u64,
    rows: Vec<Row>,
    pub machine_name: String,
    // Background names never verify membership or authorize terminal input.
    pub task_index: HashMap<WorkspaceId, daedalus_proto::actions_v2::TerminalTasks>,
    pub task_reads: HashSet<WorkspaceId>,
    pub task_cursor: usize,
    pub task_refresh: Option<Instant>,
    pub machines: Vec<crate::machines::HostRow>,
    pub rows_before_active_machine: usize,
    pub stale: Vec<(Uuid, String)>,
    pub reads: WindowReads,
    alerts: alerts::Alerts,
    snapshots: HashMap<WorkspaceId, Snapshot>,
    collapsed: HashSet<(WorkspaceId, PaneId)>,
    pub queue: VecDeque<WorkspaceId>,
    pub refresh_at: Option<Instant>,
    pub pins_supported: bool,
    pub query: String,
    pub notice: Option<&'static str>,
    pub selection: Option<Target>,
    pub opening: Option<Target>,
    pub return_from: Option<WorkspaceId>,
}

impl Inbox {
    /// Only the visible controller owns desktop activation handles and banners.
    pub fn leave_foreground(&mut self) {
        self.reads.sign_out();
        self.alerts = Default::default();
        self.machines.clear();
        self.stale.clear();
        self.opening = None;
    }

    pub fn disconnected(&mut self) {
        self.reads.disconnect();
        for snapshot in self.snapshots.values_mut() {
            snapshot.panel = AgentBoard::default();
            snapshot.helpers.clear();
            snapshot.board_ticket = None;
            snapshot.plan_ticket = None;
        }
        *self = Self {
            machines: std::mem::take(&mut self.machines),
            rows_before_active_machine: self.rows_before_active_machine,
            stale: std::mem::take(&mut self.stale),
            machine_name: std::mem::take(&mut self.machine_name),
            reads: std::mem::take(&mut self.reads),
            alerts: self.alerts.disconnected(),
            snapshots: std::mem::take(&mut self.snapshots),
            collapsed: std::mem::take(&mut self.collapsed),
            generation: self.generation.wrapping_add(1),
            query: std::mem::take(&mut self.query),
            ..Default::default()
        };
    }

    pub fn retain(&mut self, workspaces: &[WorkspaceView]) {
        let present = |id: &WorkspaceId| workspaces.iter().any(|ws| ws.id == *id);
        self.reads.retain(workspaces);
        self.snapshots.retain(|id, _| present(id));
        self.task_index.retain(|id, _| present(id));
        self.task_reads.retain(present);
        self.collapsed.retain(|(ws, pane)| {
            workspaces
                .iter()
                .any(|w| w.id == *ws && w.panes.contains(pane))
        });
        self.queue.retain(present);
        self.return_from = self.return_from.filter(present);
    }

    pub fn panel(&self, id: WorkspaceId) -> Option<&AgentBoard> {
        Some(&self.snapshots.get(&id)?.panel)
    }

    pub fn pending(&self, id: WorkspaceId, ticket: Uuid) -> bool {
        self.snapshots
            .get(&id)
            .is_some_and(|s| s.board_ticket == Some(ticket) || s.plan_ticket == Some(ticket))
    }

    pub fn busy(&self, id: WorkspaceId) -> bool {
        self.snapshots.get(&id).is_some_and(Snapshot::busy)
    }

    pub fn loading(&self) -> usize {
        self.snapshots.values().filter(|s| s.busy()).count()
    }

    pub fn begin(&mut self, id: WorkspaceId, plans: bool) -> Uuid {
        let ticket = Uuid::new_v4();
        let snapshot = self.snapshots.entry(id).or_default();
        snapshot.panel.workspace = Some(id);
        snapshot.panel.plans_supported = plans;
        snapshot.board_ticket = Some(ticket);
        snapshot.plan_ticket = plans.then_some(ticket);
        ticket
    }

    pub fn restore_dismissed_asks(&mut self, id: WorkspaceId, dismissed: Vec<u64>) {
        self.snapshots.entry(id).or_default().panel.dismissed_asks = dismissed;
    }

    pub fn mark_read(&mut self, id: WorkspaceId, receipt: Receipt) {
        if let Some(snapshot) = self.snapshots.get_mut(&id)
            && let Some(board) = &snapshot.panel.snapshot
            && completions(board).any(|(event, _, _)| event == receipt)
            && !self.reads.mark(
                id,
                InboxReceipt::Board {
                    sequence: receipt.0,
                    task_id: receipt.1,
                },
            )
        {
            snapshot.read.insert(receipt);
        }
    }

    pub fn receive_board(
        &mut self,
        id: WorkspaceId,
        ticket: Uuid,
        result: Result<Board, String>,
    ) -> bool {
        let Some(snapshot) = self
            .snapshots
            .get_mut(&id)
            .filter(|s| s.board_ticket == Some(ticket))
        else {
            return false;
        };
        snapshot.board_ticket = None;
        match result {
            Ok(mut board) => {
                // A late event must not evict newer completions. Place the
                // authoritative copy first when two reads overlap.
                if let Some(previous) = snapshot.panel.snapshot.take()
                    && !board.recent.is_empty()
                {
                    board.recent.extend(previous.recent);
                }
                board.recent.sort_by_key(|event| event.sequence);
                board.recent.dedup_by_key(|event| event.sequence);
                board.recent.drain(..board.recent.len().saturating_sub(512));
                let retained: HashSet<_> = completions(&board).map(|(key, _, _)| key).collect();
                self.reads.retain_board(id, &retained);
                snapshot.read.retain(|key| retained.contains(key));
                snapshot.panel.snapshot = Some(board);
                snapshot.panel.error = None;
            }
            Err(error) => {
                snapshot.panel.snapshot = None;
                snapshot.panel.error = Some(error);
            }
        }
        true
    }

    pub fn receive_plan(
        &mut self,
        id: WorkspaceId,
        ticket: Uuid,
        result: Result<agent_plan::Board, String>,
    ) -> bool {
        let Some(snapshot) = self
            .snapshots
            .get_mut(&id)
            .filter(|s| s.plan_ticket == Some(ticket))
        else {
            return false;
        };
        snapshot.plan_ticket = None;
        let plans = &mut snapshot.panel.plans;
        match result {
            Ok(board) => {
                plans.board = Some(board);
                plans.error = None;
            }
            Err(error) => {
                plans.board = None;
                plans.error = Some(error);
            }
        }
        true
    }

    pub fn target(&self, key: Uuid) -> Option<Target> {
        self.rows
            .iter()
            .find(|row| row.key == key)
            .map(|row| row.target.clone())
    }
    pub fn command(&self, target: &Target) -> Option<GlobalCommand> {
        self.rows
            .iter()
            .find(|row| row.target == *target)
            .map(|row| GlobalCommand::InboxRow(row.key))
    }
    pub fn machine_command(&self, target: crate::machines::HostTarget) -> Option<GlobalCommand> {
        self.rows
            .iter()
            .find(|r| r.target.destination == Destination::Machine(target))
            .map(|r| GlobalCommand::InboxRow(r.key))
    }
    pub fn commands(&self, query: &str) -> Vec<GlobalCommand> {
        let query = query.trim().to_lowercase();
        self.rows
            .iter()
            .filter(|row| row.search.contains(&query))
            .map(|row| GlobalCommand::InboxRow(row.key))
            .collect()
    }
    pub fn label(&self, command: GlobalCommand) -> String {
        if let GlobalCommand::InboxRow(key) = command
            && let Some(row) = self.rows.iter().find(|row| row.key == key)
        {
            return row.label.clone();
        }
        if let GlobalCommand::JumpAgent(AgentJump::Index(index)) = command {
            return format!("Agent {index}");
        }
        command.label().into()
    }
    pub fn heading(&self) -> &'static str {
        self.notice.unwrap_or(if self.opening.is_some() {
            "Checking the latest Board…"
        } else {
            self.reads.heading()
        })
    }
}

fn completions(board: &Board) -> impl Iterator<Item = (Receipt, &str, &str)> {
    board
        .recent
        .iter()
        .rev()
        .filter_map(|event| match &event.kind {
            EventKind::TaskFinished {
                name,
                task,
                outcome: Outcome::Completed,
                result,
            } => Some(((event.sequence, *task), name.as_str(), result.as_str())),
            _ => None,
        })
}

impl AppState {
    pub fn searchable_tasks(
        &self,
        workspace: WorkspaceId,
    ) -> Option<&daedalus_proto::actions_v2::TerminalTasks> {
        let shared = self
            .task_views
            .shared
            .get(&workspace)
            .filter(|_| self.task_membership_verified(workspace));
        self.inbox
            .task_index
            .get(&workspace)
            .filter(|tasks| shared.is_none_or(|current| current.revision < tasks.revision))
            .or(shared)
    }

    pub fn can_pin_inbox_pane(&self, pane: &InboxPane) -> bool {
        self.inbox.pins_supported
            && self.current_inbox_pane(pane)
            && !matches!(
                self.panes[&pane.pane].summary.status,
                PaneStatus::Exited { .. }
            )
    }

    pub fn inbox_hint(&self) -> &'static str {
        let palette = &self.action_palette;
        if let Some(GlobalCommand::InboxRow(key)) = palette.commands.get(palette.selected_index)
            && let Some(target) = self.inbox.target(*key)
        {
            match target.destination {
                Destination::Machine(_) => {
                    return "Enter to switch machines · Pin or mark read after switching";
                }
                Destination::Stale(_) => return "Stale machine · Waiting to reconnect",
                _ => {}
            }
        }
        if !palette.inbox_selection_removed
            && let Some(GlobalCommand::InboxRow(key)) = palette.commands.get(palette.selected_index)
            && let Some(Target {
                destination: Destination::Agent(pane),
                ..
            }) = self.inbox.target(*key)
            && self.can_pin_inbox_pane(&pane)
        {
            "Search agents · Ctrl+P pin · Ctrl+R mark read"
        } else {
            "Search agents · Ctrl+R mark read"
        }
    }

    fn agents<'a>(&'a self, ws: &'a WorkspaceView) -> impl Iterator<Item = InboxPane> + 'a {
        self.workspace_panes(ws).filter_map(|pane| {
            if self.connection != ConnectionState::Connected
                || pane.workspace_id != ws.id
                || !ws.panes.contains(&pane.id)
                || !self.panes.contains_key(&pane.id)
                || (matches!(pane.status, PaneStatus::Exited { .. })
                    && pane.program_status.is_none())
            {
                return None;
            }
            Some(InboxPane {
                generation: self.inbox.generation,
                workspace: ws.id,
                pane: pane.id,
                role: pane.role,
                status: InboxStatus::from_summary(pane)?,
            })
        })
    }

    pub fn urgent_agents(&self) -> Vec<InboxPane> {
        let mut rows: Vec<_> = self
            .workspaces_in_sidebar_order()
            .into_iter()
            .flat_map(|ws| self.agents(ws))
            .filter(|agent| agent.status.rank() < 2)
            .collect();
        rows.sort_by_key(|agent| (agent.status.rank(), !self.panes[&agent.pane].summary.pinned));
        rows
    }

    pub fn current_inbox_pane(&self, target: &InboxPane) -> bool {
        self.workspaces
            .iter()
            .find(|ws| ws.id == target.workspace)
            .is_some_and(|ws| self.agents(ws).any(|agent| agent == *target))
    }

    pub fn read_machine_result(
        &mut self,
        workspace: WorkspaceId,
        pane: PaneId,
        status: InboxStatus,
    ) {
        let target = InboxPane {
            generation: self.inbox.generation,
            workspace,
            pane,
            status,
            role: self.panes[&pane].summary.role,
        };
        self.read_inbox_pane(&target);
    }

    pub fn inbox_needs_tasks(&self, workspace: WorkspaceId) -> bool {
        self.task_views.supported
            && (!self.task_membership_verified(workspace)
                || self.task_views.shared.get(&workspace).is_none_or(|tasks| {
                    self.searchable_tasks(workspace)
                        .is_some_and(|index| index.revision > tasks.revision)
                }))
    }

    pub fn open_inbox_pane(&mut self, target: &InboxPane) -> bool {
        // select_workspace closes the palette and selects an available sibling.
        // Validate the destination before making either change.
        if !self.current_inbox_pane(target)
            || self.inbox_needs_tasks(target.workspace)
            || self
                .task_views
                .shared
                .get(&target.workspace)
                .is_some_and(|tasks| tasks.parked.contains(&target.pane))
        {
            return false;
        }
        self.clear_divider_focus();
        self.select_workspace(target.workspace);
        self.select_session(target.workspace, target.role, target.pane);
        if self.focused_pane_id() != Some(target.pane) || !self.current_inbox_pane(target) {
            return false;
        }
        self.read_inbox_pane(target);
        self.agent_board.visible = Some(false);
        self.image_preview.current = None;
        true
    }

    pub fn agent_jump_target(&self, jump: AgentJump) -> Option<Target> {
        let query = if self.action_palette.inbox {
            &self.action_palette.query
        } else {
            &self.inbox.query
        }
        .trim()
        .to_lowercase();
        let agents: Vec<_> = self
            .inbox
            .rows
            .iter()
            .filter(|row| row.search.contains(&query))
            .map(|row| &row.target)
            .filter(|target| match &target.destination {
                Destination::Agent(_) => true,
                Destination::Machine(remote) => remote.status.is_some(),
                _ => false,
            })
            .collect();
        let last = agents.len().checked_sub(1)?;
        // A remote pane may have the same IDs as the focused local one.
        let focused = self.focused_pane_id();
        let current = agents.iter().position(|target| {
            matches!(target.destination, Destination::Agent(_))
                && Some(target.workspace) == self.active_workspace_id
                && target.pane == focused
        });
        let index = match jump {
            AgentJump::Next => current.map_or(0, |i| (i + 1) % agents.len()),
            AgentJump::Previous => current.and_then(|i| i.checked_sub(1)).unwrap_or(last),
            AgentJump::Index(index) => index.checked_sub(1)?,
        };
        agents.get(index).copied().cloned()
    }

    pub fn rebuild_inbox(&mut self) {
        let keys: HashMap<_, _> = self
            .inbox
            .rows
            .iter()
            .map(|row| (&row.target, row.key))
            .collect();
        let mut rows = Vec::new();
        for ws in self.workspaces_in_sidebar_order() {
            let project = ws.project.repository.as_deref().unwrap_or(&ws.root_dir);
            let name = project
                .file_name()
                .unwrap_or(project.as_os_str())
                .to_string_lossy();
            let workspace = crate::workspace_labels::workspace_display_label(ws, &self.workspaces);
            let location = if name == workspace {
                workspace
            } else {
                format!("{name} · {workspace}")
            };
            let location = if self.inbox.machine_name.is_empty() {
                location
            } else {
                format!("{} / {location}", self.inbox.machine_name)
            };
            let mut add =
                |destination: Destination, rank: u8, title: String, pane: Option<PaneId>| {
                    let target = Target {
                        workspace: ws.id,
                        generation: self.inbox.generation,
                        destination,
                        pane,
                    };
                    let key = keys.get(&target).copied().unwrap_or_else(Uuid::new_v4);
                    let pinned = pane.and_then(|id| self.panes.get(&id)).is_some_and(|view| {
                        view.summary.workspace_id == ws.id && view.summary.pinned
                    });
                    let star = if pinned { "★ " } else { "" };
                    let task = pane
                        .map(|id| crate::machines::task_label(self.searchable_tasks(ws.id), id))
                        .unwrap_or_default();
                    let label = format!("{star}{location} · {title}{task}");
                    let search = format!(
                        "{} {} {}",
                        label,
                        project.display(),
                        pane.map(|p| p.to_string()).unwrap_or_default()
                    )
                    .to_lowercase();
                    rows.push(Row {
                        key,
                        target,
                        label,
                        search,
                        rank,
                        pinned,
                    });
                };
            let labels: HashMap<_, _> = self.terminal_tabs(ws).into_iter().collect();
            for agent in self.agents(ws) {
                let pane = agent.pane;
                if self.inbox.is_read(&agent) {
                    continue;
                }
                let reason = agent.status.label();
                let (name, goal, _) = self.inbox.agent_info(ws.id, pane);
                let mut title = format!("{} · {reason}", labels[&pane]);
                for detail in [name.filter(|name| *name != labels[&pane]), goal]
                    .into_iter()
                    .flatten()
                {
                    title.push_str(" · ");
                    title.push_str(detail);
                }
                let order = agent.status.rank();
                add(Destination::Agent(agent), order, title, Some(pane));
            }
            let Some(snapshot) = self.inbox.snapshots.get(&ws.id) else {
                continue;
            };
            let panel = &snapshot.panel;
            if panel.error.is_some() || panel.plans.error.is_some() {
                add(
                    Destination::Unavailable,
                    5,
                    "Board unavailable · Retry".into(),
                    None,
                );
            }
            if let Some(board) = &panel.snapshot {
                for (target, title, pane) in panel.inbox_decisions() {
                    add(Destination::Decision(target), 0, title, pane);
                }
                let mut seen = HashSet::new();
                for (key, agent, result) in completions(board) {
                    if seen.insert(key)
                        && !self.inbox.reads.contains(
                            ws.id,
                            InboxReceipt::Board {
                                sequence: key.0,
                                task_id: key.1,
                            },
                            snapshot.read.contains(&key),
                        )
                    {
                        add(
                            Destination::Completion(key),
                            2,
                            format!(
                                "{agent} · Completed · {}",
                                result.lines().next().unwrap_or("")
                            ),
                            None,
                        );
                    }
                }
            }
        }
        let local_count = rows.len();
        for remote in &self.inbox.machines {
            let item = remote.target;
            let target = Target {
                workspace: item.workspace,
                generation: self.inbox.generation,
                destination: Destination::Machine(item),
                pane: Some(item.pane),
            };
            rows.push(Row {
                key: keys.get(&target).copied().unwrap_or_else(Uuid::new_v4),
                target,
                label: remote.label.clone(),
                search: remote.search.clone(),
                rank: item.status.map_or(5, InboxStatus::rank),
                pinned: remote.pinned,
            });
        }
        // Preserve catalog order for tied agents. Always placing the active
        // machine first would bounce Next between the first two machines.
        let preceding = self
            .inbox
            .rows_before_active_machine
            .min(self.inbox.machines.len());
        rows[..local_count + preceding].rotate_right(preceding);
        for (machine, name) in &self.inbox.stale {
            let target = Target {
                workspace: WorkspaceId(Uuid::nil()),
                generation: self.inbox.generation,
                destination: Destination::Stale(*machine),
                pane: None,
            };
            let label = format!("{name} · Stale · Disconnected");
            rows.push(Row {
                key: keys.get(&target).copied().unwrap_or_else(Uuid::new_v4),
                target,
                search: label.to_lowercase(),
                label,
                rank: 6,
                pinned: false,
            });
        }
        rows.sort_by_key(|row| (row.rank, !row.pinned));
        self.inbox.rows = rows;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::{make_pane_summary, make_workspace_with_three_panes};
    fn fixture() -> AppState {
        let (mut first, ..) = make_workspace_with_three_panes();
        let (mut second, ..) = make_workspace_with_three_panes();
        first.panes[0].agent_state = Some(AgentState::Error);
        first.panes[2].agent_state = Some(AgentState::WaitingForApproval);
        second.panes[0].agent_state = Some(AgentState::WaitingForApproval);
        for ws in [&mut first, &mut second] {
            ws.panes[0].session_name = Some("Reviewer".into());
            let mut exited = make_pane_summary(ws.id, PaneRole::Agent);
            exited.status = PaneStatus::Exited { code: Some(1) };
            exited.agent_state = Some(AgentState::Error);
            ws.panes.push(exited);
        }
        let mut state = AppState::new();
        state.connection = ConnectionState::Connected;
        state.set_workspaces(vec![first, second]);
        state
    }
    #[test]
    fn inbox_does_not_infer_completion_from_idle_or_admit_a_foreign_summary() {
        let mut state = fixture();
        let ws = state.workspaces[0].id;
        let pane = state.workspaces[0].panes[0];
        for status in [AgentState::Thinking, AgentState::Idle] {
            state.apply_agent_state(ws, pane, status);
            state.rebuild_inbox();
            assert_eq!(state.inbox.rows.len(), 2);
            assert!(matches!(
                state.inbox.rows.last().unwrap().target.destination,
                Destination::Agent(_)
            ));
            assert_eq!(state.inbox.commands("Completed").len(), 0);
        }
        state.panes.get_mut(&pane).unwrap().summary.workspace_id = WorkspaceId::new();
        state.rebuild_inbox();
        assert_eq!(state.inbox.rows.len(), 1);
    }

    #[test]
    fn inbox_retains_the_history_before_the_board_tail_and_bounds_read_ids() {
        use daedalus_proto::agent_bus::Event;
        let mut state = fixture();
        let id = state.workspaces[0].id;
        let task = Uuid::new_v4();
        let event = |sequence| Event {
            sequence,
            at_ms: 0,
            kind: EventKind::TaskFinished {
                name: "reviewer".into(),
                task,
                outcome: Outcome::Completed,
                result: String::new(),
            },
        };
        let receive = |state: &mut AppState, range: std::ops::RangeInclusive<u64>| {
            let ticket = state.inbox.begin(id, false);
            let board = Board {
                recent: range.map(event).collect(),
                ..Default::default()
            };
            assert!(state.inbox.receive_board(id, ticket, Ok(board)));
        };
        receive(&mut state, 1..=512);
        state.inbox.mark_read(id, (1, task));
        state.inbox.mark_read(id, (2, task));
        receive(&mut state, 450..=513);
        assert_eq!(state.inbox.snapshots[&id].read, HashSet::from([(2, task)]));
        state.rebuild_inbox();
        assert_eq!(state.inbox.commands("Completed").len(), 511);
    }

    #[test]
    fn inbox_keeps_healthy_results_after_a_partial_refresh_failure() {
        let mut state = fixture();
        let other = state.workspaces[0].id;
        let failed = state.workspaces[1].id;
        let ticket = state.inbox.begin(failed, false);
        let fresh = state.inbox.begin(failed, false);
        assert!(
            state
                .inbox
                .receive_board(failed, fresh, Err("Offline".into()))
        );
        assert!(
            !state
                .inbox
                .receive_board(failed, ticket, Ok(Board::default()))
        );
        state.rebuild_inbox();
        assert_eq!(state.inbox.commands("Board unavailable").len(), 1);
        assert!(
            state
                .inbox
                .rows
                .iter()
                .any(|row| row.target.workspace == other
                    && matches!(row.target.destination, Destination::Agent(_)))
        );
    }

    #[test]
    fn inbox_labels_deduplicate_the_project_and_workspace_only_when_equal() {
        let mut state = fixture();
        state.workspaces[0].name = "repo".into();
        state.workspaces[1].name = "release".into();
        state.rebuild_inbox();
        assert!(state.inbox.commands("repo · repo").is_empty());
        assert_eq!(state.inbox.commands("repo · release").len(), 1);
    }

    #[test]
    fn inbox_lists_exact_live_targets() {
        let state = fixture();
        let rows = state.urgent_agents();
        assert_eq!(rows.len(), 2);
        for (row, ws) in rows.iter().zip(state.workspaces.iter().rev()) {
            assert_eq!((row.workspace, row.pane), (ws.id, ws.panes[0]));
        }
    }
    #[test]
    fn inbox_drops_removed_members() {
        let mut state = fixture();
        let pane = state.workspaces[0].panes.remove(0);
        assert!(state.panes.contains_key(&pane));
        assert_eq!(state.urgent_agents().len(), 1);
    }
}

#[cfg(test)]
mod rail_tests {
    use super::*;
    use crate::state::test_support::{make_pane_summary, make_workspace_with_three_panes};
    use daedalus_proto::actions_v2::HelperLink;

    fn team() -> AppState {
        let (mut ws, ..) = make_workspace_with_three_panes();
        ws.panes.truncate(1);
        for _ in 0..3 {
            ws.panes.push(make_pane_summary(ws.id, PaneRole::Agent));
        }
        for pane in &mut ws.panes {
            pane.agent_state = Some(AgentState::Thinking);
        }
        ws.panes[2].agent_state = Some(AgentState::WaitingForApproval);
        let mut state = AppState::new();
        state.connection = ConnectionState::Connected;
        state.set_workspaces(vec![ws]);
        state
    }

    fn link(parent: PaneId, helper: PaneId) -> HelperLink {
        HelperLink {
            parent,
            helper,
            parent_name: "lead".into(),
            name: "helper".into(),
            status: String::new(),
            stop_with_parent: false,
        }
    }

    #[test]
    fn phase_04_rail_blocked_child() {
        let mut state = team();
        let ws = &state.workspaces[0];
        let id = ws.id;
        let panes = ws.panes.clone();
        state.inbox.snapshots.entry(id).or_default().helpers =
            vec![link(panes[0], panes[1]), link(panes[1], panes[2])];
        state.inbox.toggle_team(id, panes[0]);
        let groups = state.agent_rail();
        let team = &groups[0];
        assert_eq!(team.root.target.pane, panes[0]);
        assert_eq!(team.unseen, 1);
        assert!(team.collapsed);
        assert_eq!(team.visible().count(), 1);
        let target = &team.visible().next().unwrap().target;
        assert_eq!(target.pane, panes[2]);
        assert!(state.open_inbox_pane(target));
        assert_eq!(state.focused_pane_id(), Some(panes[2]));
        state.workspaces[0].panes.remove(2);
        assert!(!state.open_inbox_pane(target));
    }

    #[test]
    fn phase_04_rail_orphan_cycle() {
        let mut state = team();
        let ws = &state.workspaces[0];
        let p = &ws.panes;
        state.inbox.snapshots.entry(ws.id).or_default().helpers = vec![
            link(PaneId::new(), p[0]),
            link(p[1], p[2]),
            link(p[2], p[1]),
            link(p[2], p[3]),
        ];
        let groups = state.agent_rail();
        assert_eq!(groups.len(), 2);
        let seen: Vec<_> = groups
            .iter()
            .flat_map(|group| group.visible().map(|row| row.target.pane))
            .collect();
        assert_eq!(seen.len(), p.len());
        assert!(p.iter().all(|id| seen.contains(id)));
    }
}
