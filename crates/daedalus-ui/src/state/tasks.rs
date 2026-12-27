//! Shared task membership and local panel selection. Task order never changes on focus.
use super::{AppState, WorkspaceView};
use daedalus_proto::{
    PaneId, PaneRole, WorkspaceId,
    actions_v2::{TerminalTask, TerminalTasks},
};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};
use uuid::Uuid;

/// Move by stable ID. A stale source or anchor cancels the entire operation.
pub fn move_before(order: &[Uuid], item: Uuid, before: Option<Uuid>) -> Vec<Uuid> {
    let mut result = order.to_vec();
    let Some(from) = order.iter().position(|id| *id == item) else {
        return result;
    };
    let to = match before {
        Some(id) => {
            let Some(index) = order.iter().position(|candidate| *candidate == id) else {
                return result;
            };
            index
        }
        None => order.len(),
    };
    result.remove(from);
    result.insert(to - usize::from(from < to), item);
    result
}

const POSITIONS: [PaneRole; 3] = [PaneRole::Agent, PaneRole::Service, PaneRole::Runner];

#[derive(Default, Debug)]
pub struct TaskViews {
    pub(super) local: super::temporary::TemporaryViews,
    pub supported: bool,
    pub records_supported: bool,
    pub trees_supported: bool,
    pub move_supported: bool,
    pub place_supported: bool,
    pub trees: HashMap<WorkspaceId, daedalus_proto::task_tree::Trees>,
    pub refresh_at: Option<Instant>,
    pub pending: Option<WorkspaceId>,
    pub shared: HashMap<WorkspaceId, TerminalTasks>,
    // A cached layout may predate a reconnect. Only a reply on this connection
    // verifies which terminals can receive input.
    pub(super) verified: HashSet<WorkspaceId>,
    pub(super) paused: HashSet<WorkspaceId>,
    selected: HashMap<WorkspaceId, Uuid>,
    views: HashMap<(WorkspaceId, Uuid), LocalView>,
    default_focus: HashMap<WorkspaceId, PaneId>,
}

#[derive(Default, Debug)]
struct LocalView {
    zoomed: bool,
    // Move the three-position window when a tab outside it is selected.
    start: usize,
    focus: Option<PaneId>,
}

impl AppState {
    pub fn task_membership_verified(&self, workspace: WorkspaceId) -> bool {
        self.task_views.verified.contains(&workspace)
    }

    pub fn terminal_input_notice(&self) -> Option<&'static str> {
        let ws = self.active_workspace_id?;
        if self.task_views.supported && !self.task_views.verified.contains(&ws) {
            return Some("Waiting for terminal tasks before accepting input.");
        }
        self.task_views
            .paused
            .contains(&ws)
            .then_some("Terminal changed. Select a terminal to resume input.")
    }

    /// Only a deliberate user selection can authorize the new input destination.
    pub fn confirm_terminal_focus(&mut self) {
        if let Some(ws) = self.active_workspace_id
            && self.task_views.paused.contains(&ws)
            && self.focused_pane_id().is_some()
        {
            self.task_views.paused.remove(&ws);
        }
    }

    pub fn tasks(&self) -> Option<&TerminalTasks> {
        self.task_views.shared.get(&self.active_workspace_id?)
    }

    pub fn task(&self) -> Option<&TerminalTask> {
        let id = self.task_views.selected.get(&self.active_workspace_id?)?;
        self.tasks()?.tabs.iter().find(|tab| tab.id == *id)
    }

    pub fn task_tree(&self) -> Option<&daedalus_proto::task_tree::SplitNode> {
        self.task_views
            .trees
            .get(&self.active_workspace_id?)?
            .get(&self.task()?.id.to_string())
    }

    pub fn task_neighbor(&self, dir: super::FocusDirection) -> Option<PaneId> {
        use daedalus_proto::task_tree::{from_flat, neighbor};
        if self.zoomed() {
            return None;
        }
        let visible = self.task_positions();
        let tree = match self.task_tree() {
            Some(root) => root.map_leaves(&|id| visible.contains(&id).then_some(id))?,
            None => {
                from_flat(self.task()?)?.map_leaves(&|id| visible.contains(&id).then_some(id))?
            }
        };
        neighbor(&tree, self.project_terminal(self.focused_pane_id()?), dir)
            .map(|id| self.project_terminal(id))
    }

    pub fn task_zoomed(&self) -> Option<bool> {
        Some(
            self.task_views
                .views
                .get(&(self.active_workspace_id?, self.task()?.id))
                .is_some_and(|view| view.zoomed),
        )
    }

    pub(super) fn toggle_task_zoom(&mut self, id: Uuid) {
        let Some(ws) = self.active_workspace_id else {
            return;
        };
        let view = self.task_views.views.entry((ws, id)).or_default();
        view.zoomed = !view.zoomed;
    }

    pub fn parked(&self, id: PaneId) -> bool {
        self.tasks().is_some_and(|tasks| tasks.parked.contains(&id))
    }

    pub fn task_of(&self, id: PaneId) -> Option<Uuid> {
        self.tasks()?
            .tabs
            .iter()
            .find(|tab| tab.panes.contains(&id))
            .map(|tab| tab.id)
    }

    pub(super) fn available_in_default(&self, ws: &WorkspaceView, id: PaneId) -> bool {
        self.task_views
            .shared
            .get(&ws.id)
            .map_or(!self.task_views.supported, |tasks| {
                !self.hidden_terminal(id)
                    && !tasks.parked.contains(&id)
                    && !tasks.tabs.iter().any(|tab| tab.panes.contains(&id))
            })
    }

    pub(super) fn task_members(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.task()
            .into_iter()
            .flat_map(|tab| tab.panes.iter().copied())
            .filter(|id| {
                !self.parked(*id)
                    && self.panes.get(id).is_some_and(|pane| {
                        Some(pane.summary.workspace_id) == self.active_workspace_id
                    })
            })
    }

    pub fn task_positions_after_append(&self, shell: PaneId) -> Vec<PaneId> {
        self.task_members()
            .skip(self.task_members().count().saturating_sub(2))
            .chain(std::iter::once(shell))
            .collect()
    }

    pub fn task_positions(&self) -> Vec<PaneId> {
        let Some(tab) = self.task() else {
            return Vec::new();
        };
        let start = self
            .task_views
            .views
            .get(&(self.active_workspace_id.expect("task workspace"), tab.id))
            .map_or(0, |view| view.start)
            .min(self.task_members().count().saturating_sub(3));
        self.task_members().skip(start).take(3).collect()
    }

    pub(super) fn task_position_id(&self, position: PaneRole) -> Option<PaneId> {
        self.task_positions()
            .get(POSITIONS.iter().position(|p| *p == position)?)
            .copied()
    }

    pub fn visible_terminal_tabs(&self, ws: &WorkspaceView) -> Vec<(PaneId, String)> {
        let mut tabs = if self.labels.tab.is_empty() {
            self.terminal_tabs(ws)
        } else {
            self.terminal_names(ws)
                .into_iter()
                .map(|(id, name)| {
                    let pane = &self.panes[&id].summary;
                    let label = self
                        .format_label(&self.labels.tab, ws, Some(pane), &name)
                        .unwrap_or(name);
                    (id, super::terminal_title(label, pane.status))
                })
                .collect()
        };
        if self.return_target().is_some() {
            let labels: HashMap<_, _> = tabs.iter().cloned().collect();
            let ids: Vec<_> = if self.task().is_some() {
                self.task_members().collect()
            } else {
                tabs.iter()
                    .map(|(id, _)| *id)
                    .filter(|id| self.available_in_default(ws, *id))
                    .collect()
            };
            return ids
                .into_iter()
                .map(|id| self.project_terminal(id))
                .filter_map(|id| Some((id, labels.get(&id)?.clone())))
                .collect();
        }
        if self.task().is_some() {
            let mut labels: HashMap<_, _> = tabs.into_iter().collect();
            self.task_members()
                .filter_map(|id| Some((id, labels.remove(&id)?)))
                .collect()
        } else {
            tabs.retain(|(id, _)| self.available_in_default(ws, *id));
            tabs
        }
    }

    pub(super) fn remember_task_focus(&mut self) {
        let Some(ws) = self.active_workspace_id else {
            return;
        };
        let focus = self.focused_pane_id();
        if let Some(task) = self.task().map(|tab| tab.id) {
            self.task_views.views.entry((ws, task)).or_default().focus = focus;
        } else if let Some(id) = focus
            && self.tasks().is_some()
        {
            self.task_views.default_focus.insert(ws, id);
        }
    }

    pub(super) fn reveal_task_pane(&mut self, pane: PaneId) -> bool {
        let Some(ws) = self.active_workspace_id else {
            return false;
        };
        let Some(id) = self.task_of(pane) else {
            self.task_views.selected.remove(&ws);
            return false;
        };
        self.task_views.selected.insert(ws, id);
        let Some(index) = self.task_members().position(|p| p == pane) else {
            return true;
        };
        let count = self.task_members().count();
        let view = self.task_views.views.entry((ws, id)).or_default();
        view.start = view
            .start
            .min(count.saturating_sub(3))
            .clamp(index.saturating_sub(2), index);
        view.focus = Some(pane);
        self.focused_role = POSITIONS[index - view.start];
        true
    }

    pub fn reveal_saved_split(&mut self, task: Uuid, focus: Option<PaneId>, other: Option<PaneId>) {
        if self.task().map(|tab| tab.id) != Some(task) || self.focused_pane_id() != focus {
            return;
        }
        if let (Some(focus), Some(other)) = (focus, other) {
            // A nested split always places its new sibling immediately after
            // the focused leaf. Slide the window only as far as necessary.
            let index = {
                let mut members = self.task_members();
                let Some(index) = members.position(|id| id == focus) else {
                    return;
                };
                if members.next() != Some(other) {
                    return;
                }
                index
            };
            let ws = self.active_workspace_id.expect("selected task");
            let view = self.task_views.views.entry((ws, task)).or_default();
            view.start = view.start.clamp(index.saturating_sub(1), index);
            self.focused_role = POSITIONS[index - view.start];
        }
        if self.zoomed() {
            self.toggle_zoom();
        }
    }

    pub fn switch_task(&mut self, target: Option<Uuid>) {
        let Some(ws) = self.active_workspace_id else {
            return;
        };
        self.clear_substitution();
        self.remember_task_focus();
        self.advance_terminal_navigation();
        self.close_search();
        self.clear_divider_focus();
        self.terminal_tab_scroll = None;
        self.task_views.selected.remove(&ws);
        if let Some(id) = target.filter(|id| {
            self.tasks()
                .is_some_and(|tasks| tasks.tabs.iter().any(|tab| tab.id == *id))
        }) {
            self.reveal_tab(ws, id);
            self.task_views.selected.insert(ws, id);
        }
        self.restore_task_focus();
    }

    pub(super) fn restore_task_focus(&mut self) {
        if let Some(tab) = self.task() {
            let focus = self
                .task_views
                .views
                .get(&(self.active_workspace_id.expect("task workspace"), tab.id))
                .and_then(|view| view.focus)
                .filter(|id| self.task_members().any(|pane| pane == *id))
                .or_else(|| self.task_members().next());
            self.focused_role = PaneRole::Agent;
            if let Some(id) = focus {
                self.reveal_task_pane(id);
            }
        } else if let Some(ws) = self.active_workspace()
            && let Some(&id) = self.task_views.default_focus.get(&ws.id)
            && ws.panes.contains(&id)
            && self.available_in_default(ws, id)
            && let Some(pane) = self.panes.get(&id)
        {
            self.select_position(pane.summary.role, id);
        } else {
            self.focus_available_session();
        }
    }

    pub fn update_tasks(&mut self, workspace: WorkspaceId, tasks: TerminalTasks) {
        let focus = self.focused_pane_id();
        self.task_views
            .views
            .retain(|(ws, id), _| *ws != workspace || tasks.tabs.iter().any(|tab| tab.id == *id));
        self.task_views.shared.insert(workspace, tasks);
        self.wake_tabs();
        self.task_views.verified.insert(workspace);
        if Some(workspace) != self.active_workspace_id {
            return;
        }
        // Layout can precede membership on a cross-workspace move. Keep
        // a surviving sibling until an explicit selection changes tasks.
        let lost_leaf = self.task().is_some()
            && self.return_target().is_none()
            && focus.is_some_and(|id| self.task_of(id).is_none())
            && self.task_members().next().is_some();
        if let Some(id) = focus.filter(|id| !lost_leaf && !self.parked(*id)) {
            self.select_position(self.panes[&id].summary.role, id);
        } else {
            self.restore_task_focus();
        }
        self.reconcile_shared_focus(focus);
    }

    /// Membership and layout replies arrive independently. The first one to
    /// replace a focused terminal must block input to its automatic successor.
    pub(super) fn reconcile_shared_focus(&mut self, previous: Option<PaneId>) {
        if previous != self.focused_pane_id() {
            if previous.is_some()
                && let Some(workspace) = self.active_workspace_id
            {
                self.task_views.paused.insert(workspace);
                if let Some(message) = self.terminal_input_notice() {
                    self.show_toast(message, true);
                }
            }
            self.advance_terminal_navigation();
            self.close_search();
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskChoice {
    Records,
    Retention(PaneId, Option<bool>, u64),
    Show(Option<Uuid>),
    Prompt(TaskPrompt),
    Apply(TaskPrompt),
    Split(bool),
    Nest(PaneId, PaneId, daedalus_proto::task_tree::Axis),
    Flatten,
    Swap(PaneId, PaneId),
    Move(PaneId, Option<Uuid>),
    Transfer(PaneId, WorkspaceId, u64),
    Park(PaneId),
    Substitute(PaneId),
    Return,
    HideTab,
    Peek(PaneId),
    CopyAddress(PaneId),
    Keep(PaneId),
    Shell,
    Output,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskPrompt {
    Create,
    PlaceWorkspace,
    PlaceTab(WorkspaceId, u64),
    PlaceSplit(
        WorkspaceId,
        u64,
        PaneId,
        daedalus_proto::task_tree::Direction,
    ),
    WorkspaceTitle,
    Rename,
    Labels(PaneId, u64),
    Name(PaneId),
    Directory,
    Ratio,
}

#[derive(Clone, Debug)]
pub struct TaskPicker {
    pub revision: u64,
    pub navigation: u64,
    pub choices: Vec<super::SessionAction>,
    pub prompt: Option<TaskPrompt>,
    pub preview: bool,
}

// Eight full labels with a comma and space between each pair.
pub const LABEL_INPUT_LIMIT: usize = 8 * 40 + 7 * 2;

impl TaskPicker {
    pub fn labels(&self) -> (&'static str, &'static str) {
        use TaskPrompt::*;
        match self.prompt {
            Some(PlaceWorkspace) => ("Move shell to new workspace", "Workspace name"),
            Some(PlaceTab(..)) => ("Move shell to new task", "Task name"),
            Some(PlaceSplit(..)) => ("Move shell into split", "First pane’s share (15–85%)"),
            Some(Create) => ("New task", "Task name"),
            Some(WorkspaceTitle) => ("Set workspace title", "Leave blank for automatic title"),
            Some(Rename) => ("Rename task", "Leave blank for automatic title"),
            Some(Name(_)) => ("Rename terminal", "Leave blank to clear name"),
            Some(Labels(..)) => (
                "Replace labels",
                "Comma-separated labels · leave blank to clear",
            ),
            Some(Directory) => ("New shell", "Absolute directory on daemon host"),
            Some(Ratio) => ("Resize split", "First pane’s share (15–85%)"),
            None if self.preview => ("Read-only preview", "Filter output or actions"),
            None => ("Terminal tasks", "Search tasks, terminals, IDs or actions"),
        }
    }
}
