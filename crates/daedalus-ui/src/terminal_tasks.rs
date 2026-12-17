use super::DaedalusApp;
use daedalus_proto::{
    PaneId, PaneStatus, WorkspaceId,
    actions_v2::{ActionRequest, TerminalTask, TerminalTasks},
    task_tree::{Axis, Direction, PaneDestination, SplitNode, TaskLayout, Trees, from_flat},
};
use daedalus_ui::{
    bridge::{TaskSelection, UiCommand},
    layout::{Divider, DividerChange, HitTarget},
    state::{
        ConnectionState, SessionAction,
        tasks::{TaskChoice, TaskPicker, TaskPrompt},
    },
};
use std::time::{Duration, Instant};
use uuid::Uuid;

// Background metadata replies must never complete an interactive task read.
const INDEX_READ: u64 = u64::MAX;

type Selection = Option<TaskSelection>;

impl DaedalusApp {
    pub(super) fn refresh_tasks(&mut self) {
        self.state.task_views.refresh_at = None;
        let Some(workspace_id) = self.state.active_workspace_id else {
            return;
        };
        if !self.state.task_views.supported || self.state.connection != ConnectionState::Connected {
            return;
        }
        self.state.task_views.refresh_at = Some(Instant::now() + Duration::from_secs(5));
        let request = if self.state.task_views.trees_supported {
            ActionRequest::TerminalTaskTrees { workspace_id }
        } else {
            ActionRequest::TerminalTasks { workspace_id }
        };
        if self.state.task_views.pending != Some(workspace_id) && self.task_request(request, None) {
            self.state.task_views.pending = Some(workspace_id);
        }
        self.refresh_task_index(workspace_id);
    }

    fn refresh_task_index(&mut self, active: WorkspaceId) {
        let now = Instant::now();
        if self.state.inbox.task_refresh.is_some_and(|due| due > now) {
            return;
        }
        self.state.inbox.task_refresh = Some(now + Duration::from_secs(5));
        for _ in 0..self.state.workspaces.len() {
            if self.state.inbox.task_reads.len() >= 2 {
                break;
            }
            let cursor = self.state.inbox.task_cursor % self.state.workspaces.len();
            self.state.inbox.task_cursor = cursor + 1;
            let workspace_id = self.state.workspaces[cursor].id;
            if workspace_id != active
                && !self.state.inbox.task_reads.contains(&workspace_id)
                && self.send_command(UiCommand::TerminalTasks {
                    request: Box::new(ActionRequest::TerminalTasks { workspace_id }),
                    navigation: INDEX_READ,
                    select: None,
                })
            {
                self.state.inbox.task_reads.insert(workspace_id);
            }
        }
    }

    fn task_request(&mut self, request: ActionRequest, select: Selection) -> bool {
        self.send_command(UiCommand::TerminalTasks {
            request: Box::new(request),
            navigation: self.state.terminal_navigation(),
            select,
        })
    }

    fn save_tasks(
        &mut self,
        workspace_id: WorkspaceId,
        tasks: TerminalTasks,
        trees: Option<Trees>,
        select: Selection,
    ) {
        if !self.state.task_membership_verified(workspace_id) {
            self.show_toast("Refresh terminal tasks before editing.", true);
            return;
        }
        let request = if self.state.task_views.trees_supported {
            let Some(trees) = trees else {
                self.show_toast("Refresh terminal tasks before editing.", true);
                return;
            };
            ActionRequest::TerminalSaveTaskTrees {
                workspace_id,
                layout: TaskLayout { tasks, trees },
            }
        } else {
            ActionRequest::TerminalSaveTasks {
                workspace_id,
                tasks,
            }
        };
        if !self.task_request(request, select) {
            self.show_toast("Reconnect to save terminal tasks.", true);
        }
    }

    pub(super) fn receive_tasks(
        &mut self,
        workspace: WorkspaceId,
        navigation: u64,
        select: Selection,
        result: Result<TerminalTasks, String>,
    ) {
        if navigation == INDEX_READ {
            if self.state.inbox.task_reads.remove(&workspace) {
                if let Ok(tasks) = result {
                    self.state.inbox.task_index.insert(workspace, tasks);
                } else {
                    self.state.inbox.task_index.remove(&workspace);
                }
            }
            return;
        }
        self.receive_layout(
            workspace,
            navigation,
            select,
            result.map(|tasks| TaskLayout {
                tasks,
                trees: Trees::new(),
            }),
        );
    }

    pub(super) fn receive_layout(
        &mut self,
        workspace: WorkspaceId,
        navigation: u64,
        select: Selection,
        result: Result<TaskLayout, String>,
    ) {
        if self.state.task_views.pending == Some(workspace) {
            self.state.task_views.pending = None;
        }
        if !self.state.workspaces.iter().any(|ws| ws.id == workspace) {
            return;
        }
        let TaskLayout { tasks, trees } = match result {
            Ok(tasks) => tasks,
            Err(error) => {
                if let Some(TaskSelection::Inbox(ticket)) = select {
                    self.finish_inbox_jump(ticket, navigation, workspace, false);
                    return;
                }
                if self.state.active_workspace_id == Some(workspace) {
                    self.show_toast(error, true);
                    self.state.task_views.refresh_at =
                        Some(Instant::now() + Duration::from_secs(1));
                }
                return;
            }
        };
        let current = self
            .state
            .launch_selection_is_current(workspace, navigation);
        if self
            .state
            .task_views
            .shared
            .get(&workspace)
            .is_some_and(|old| {
                self.state.task_membership_verified(workspace)
                    && (old.revision > tasks.revision || (old == &tasks && select.is_none()))
            })
        {
            return;
        }
        if self.state.active_workspace_id == Some(workspace) {
            self.cancel_divider_drag();
        }
        // Retire automatic choices only after a rename or removal is confirmed.
        let current_name = |id: &Uuid, name: &String| {
            tasks
                .tabs
                .iter()
                .any(|tab| tab.id == *id && tab.name == *name)
        };
        if self.state.titles.get(&workspace).is_some_and(|titles| {
            titles
                .automatic_tasks
                .iter()
                .any(|(id, name)| !current_name(id, name))
        }) {
            self.save_titles(workspace, |titles| {
                titles
                    .automatic_tasks
                    .retain(|id, name| current_name(id, name));
            });
        }
        self.state.task_views.trees.insert(workspace, trees);
        self.state.update_tasks(workspace, tasks);
        match select.filter(|choice| current || matches!(choice, TaskSelection::Inbox(_))) {
            Some(TaskSelection::Inbox(ticket)) => {
                self.finish_inbox_jump(ticket, navigation, workspace, true);
            }
            Some(TaskSelection::Focus(task, pane)) => {
                self.state.switch_task(task);
                if let Some(id) =
                    pane.filter(|id| self.state.can_close_terminal(*id) && !self.state.parked(*id))
                {
                    self.activate_session(HitTarget::SelectSession(id));
                }
            }
            Some(TaskSelection::RevealSplit { task, focus, other }) => {
                self.state.reveal_saved_split(task, focus, other)
            }
            None => {}
        }
        self.sync_divider_layout();
        self.schedule_resize_flush();
    }

    pub(super) fn receive_task_shell(
        &mut self,
        workspace: WorkspaceId,
        navigation: u64,
        task: Option<Uuid>,
        result: Result<PaneId, String>,
    ) {
        let id = match result {
            Ok(id) => id,
            Err(error) => {
                self.show_toast(error, true);
                return;
            }
        };
        let current = self
            .state
            .launch_selection_is_current(workspace, navigation);
        if let Some(task) = task
            && let Some(mut tasks) = self.state.task_views.shared.get(&workspace).cloned()
            && let Some(tab) = tasks.tabs.iter_mut().find(|t| t.id == task)
        {
            let mut trees = self.state.task_views.trees.get(&workspace).cloned();
            append_pane(tab, id, &mut trees);
            self.save_tasks(
                workspace,
                tasks,
                trees,
                current.then_some(TaskSelection::Focus(Some(task), Some(id))),
            );
        } else if current && self.state.can_close_terminal(id) {
            self.activate_session(HitTarget::SelectSession(id));
        }
    }

    pub(super) fn resize_task(&mut self, divider: Divider, change: DividerChange) {
        let Divider::Task { task, axis, path } = divider else {
            return;
        };
        if !self.state.task_views.trees_supported
            || self.state.task().map(|t| t.id) != Some(task)
            || self.state.zoomed()
        {
            return;
        }
        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        let mut tasks = self.state.tasks().unwrap().clone();
        let tab = tasks.tabs.iter_mut().find(|t| t.id == task).unwrap();
        let Some(mut trees) = self.state.task_views.trees.get(&workspace).cloned() else {
            return;
        };
        let key = task.to_string();
        let Some(mut root) = trees.get(&key).cloned().or_else(|| from_flat(tab)) else {
            return;
        };
        let mut node = &root;
        for &right in path.steps() {
            let SplitNode::Split { first, second, .. } = node else {
                return;
            };
            node = if right { second } else { first };
        }
        let SplitNode::Split {
            axis: current,
            ratio,
            ..
        } = node
        else {
            return;
        };
        if *current != axis {
            return;
        }
        let percent = match change {
            DividerChange::Increase => *ratio + 5,
            DividerChange::Decrease => *ratio - 5,
            DividerChange::Minimum => 15,
            DividerChange::Maximum => 85,
            DividerChange::Percent(v) => u16::from(v),
        }
        .clamp(15, 85);
        if percent == *ratio || !root.resize(path.steps(), i32::from(percent)) {
            return;
        }
        if !path.steps().is_empty() || trees.contains_key(&key) {
            root.project(tab);
            trees.insert(key, root);
        } else {
            tab.ratio = percent;
        }
        self.save_tasks(workspace, tasks, Some(trees), None);
    }

    pub(super) fn swap_direction(&mut self, dir: daedalus_proto::task_tree::Direction) {
        if self.state.return_target().is_some() {
            self.show_toast(
                "Return to the original terminal before swapping panes.",
                true,
            );
            return;
        }
        let (Some(a), Some(b)) = (self.state.focused_pane_id(), self.state.task_neighbor(dir))
        else {
            return;
        };
        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        let mut tasks = self.state.tasks().unwrap().clone();
        let mut trees = self.state.task_views.trees.get(&workspace).cloned();
        let tab = tasks
            .tabs
            .iter_mut()
            .find(|t| t.panes.contains(&a))
            .unwrap();
        let tree = trees
            .as_mut()
            .and_then(|map| map.get_mut(&tab.id.to_string()));
        if swap(tab, tree, a, b) {
            self.save_tasks(workspace, tasks, trees, None);
        }
    }

    pub(super) fn task_order(&self) -> Vec<Uuid> {
        self.state
            .tasks()
            .into_iter()
            .flat_map(|tasks| tasks.tabs.iter().map(|tab| tab.id))
            .collect()
    }

    pub(super) fn move_task_before(&mut self, item: Uuid, before: Option<Uuid>) {
        let Some(workspace) = self.state.active_workspace_id else {
            return;
        };
        let order = self.task_order();
        let moved = daedalus_ui::state::tasks::move_before(&order, item, before);
        if moved == order {
            return;
        }
        let mut tasks = self.state.tasks().unwrap().clone();
        let from = order.iter().position(|id| *id == item).unwrap();
        let to = moved.iter().position(|id| *id == item).unwrap();
        let tab = tasks.tabs.remove(from);
        tasks.tabs.insert(to, tab);
        let trees = self.state.task_views.trees.get(&workspace).cloned();
        self.save_tasks(workspace, tasks, trees, None);
    }

    pub(super) fn choose_task(&mut self, task: Option<Uuid>) {
        if task.is_some_and(|id| {
            self.state
                .tasks()
                .is_none_or(|tasks| !tasks.tabs.iter().any(|t| t.id == id))
        }) {
            return;
        }
        self.cancel_divider_drag();
        self.state.switch_task(task);
        self.state.confirm_terminal_focus();
        self.pointer.retire_selection_gestures(&self.state);
        self.claim_focused_terminal_size();
        self.schedule_resize_flush();
        self.refresh_tasks();
        self.request_redraw();
    }

    fn task_picker(
        &mut self,
        choices: Vec<(TaskChoice, String)>,
        prompt: Option<TaskPrompt>,
        preview: bool,
    ) {
        let Some(revision) = self.state.tasks().map(|tasks| tasks.revision) else {
            return;
        };
        let choices = choices
            .into_iter()
            .map(|(choice, label)| SessionAction::Task { choice, label })
            .collect::<Vec<_>>();
        let picker = TaskPicker {
            revision,
            navigation: self.state.terminal_navigation(),
            choices: choices.clone(),
            prompt,
            preview,
        };
        let focus = self.state.focused_pane_id();
        self.open_session_choices(choices);
        self.state.action_palette.context.1 = focus;
        self.state.action_palette.task_picker = Some(picker);
    }

    fn save_titles(
        &mut self,
        workspace: WorkspaceId,
        edit: impl FnOnce(&mut daedalus_ui::view_preferences::DisplayTitles),
    ) {
        let mut view = self.preferences.workspace(workspace);
        edit(&mut view.titles);
        if let Err(error) = self.preferences.save_workspace(workspace, &view) {
            self.show_toast(format!("Could not save title: {error}"), true);
            return;
        }
        self.state.titles.insert(workspace, view.titles);
        self.request_redraw();
    }

    pub(super) fn open_tasks(&mut self) {
        use TaskChoice::*;
        use TaskPrompt::*;
        self.refresh_tasks();
        let Some(tasks) = self.state.tasks() else {
            return;
        };
        let Some(ws) = self.state.active_workspace() else {
            return;
        };
        let mut rows = vec![
            (Prompt(Create), "New task".into()),
            (Prompt(WorkspaceTitle), "Set workspace title".into()),
            (Shell, "New shell · inherit directory".into()),
            (Prompt(Directory), "New shell in directory…".into()),
            (Show(None), "Workspace · unassigned terminals".into()),
        ];
        if self.state.task_views.records_supported {
            rows.push((Records, "Labels and finished terminals".into()));
        }
        for tab in &tasks.tabs {
            let label = if self.state.hidden_task(tab.id) {
                "Show hidden task"
            } else {
                "Task"
            };
            rows.push((
                Show(Some(tab.id)),
                format!("{label} · {}", self.state.task_title(tab)),
            ));
        }
        if self.state.task().is_some() {
            if self.state.task_tree().is_some() {
                rows.push((Flatten, "Flatten task splits".into()));
            }
            rows.extend([
                (Prompt(Rename), "Rename task".into()),
                (Split(false), "Split horizontally · side by side".into()),
                (Split(true), "Split vertically · stacked".into()),
                (Prompt(Ratio), "Resize split…".into()),
            ]);
        }
        if let Some(id) = self.state.focused_pane_id() {
            let name = self.state.terminal_label(id).unwrap_or_default();
            rows.push((Prompt(Name(id)), format!("Rename terminal · {name}")));
            rows.push((Park(id), format!("Park · {name}")));
            let pane = &self.state.panes[&id].summary;
            if (self.state.task_views.move_supported || self.state.task_views.place_supported)
                && pane.role == daedalus_proto::PaneRole::Agent
                && pane.assignment_id.is_none()
                && !matches!(pane.status, PaneStatus::Exited { .. })
            {
                let place =
                    self.state.task_views.place_supported && self.state.return_target().is_none();
                if place {
                    rows.push((
                        Prompt(PlaceWorkspace),
                        "Move shell to new workspace…".into(),
                    ));
                }
                for destination in &self.state.workspaces {
                    if destination.stopped {
                        continue;
                    }
                    let Some(target) = self.state.searchable_tasks(destination.id) else {
                        continue;
                    };
                    let label = format!("{} ({})", destination.name, destination.id.short());
                    if destination.id != ws.id && self.state.task_views.move_supported {
                        rows.push((
                            Transfer(id, destination.id, target.revision),
                            format!("Move shell to workspace · {label}"),
                        ));
                    }
                    if !place {
                        continue;
                    }
                    rows.push((
                        Prompt(PlaceTab(destination.id, target.revision)),
                        format!("Move shell to new task · {label}"),
                    ));
                    for tab in &target.tabs {
                        for &neighbor in &tab.panes {
                            if neighbor == id || target.parked.contains(&neighbor) {
                                continue;
                            }
                            let title = target
                                .names
                                .get(&neighbor.to_string())
                                .map_or("", String::as_str);
                            for (direction, side) in [
                                (Direction::Left, "left of"),
                                (Direction::Right, "right of"),
                                (Direction::Up, "above"),
                                (Direction::Down, "below"),
                            ] {
                                rows.push((
                                    Prompt(PlaceSplit(
                                        destination.id,
                                        target.revision,
                                        neighbor,
                                        direction,
                                    )),
                                    format!(
                                        "Move shell {side} {title} ({}) · {} · {label}",
                                        neighbor.short(),
                                        tab.name
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
            for tab in &tasks.tabs {
                if !tab.panes.contains(&id) {
                    rows.push((
                        Move(id, Some(tab.id)),
                        format!("Move {name} to {}", self.state.task_title(tab)),
                    ));
                }
            }
            if self.state.task().is_some() {
                rows.push((Move(id, None), format!("Move {name} to Workspace")));
                for (other, title) in self.state.visible_terminal_tabs(ws) {
                    if other != id && self.state.return_target().is_none() {
                        if self.state.task_views.trees_supported {
                            rows.push((
                                Nest(id, other, Axis::Horizontal),
                                format!("Split right · {title} · {}", other.short()),
                            ));
                            rows.push((
                                Nest(id, other, Axis::Vertical),
                                format!("Split below · {title} · {}", other.short()),
                            ));
                        }
                        rows.push((
                            Swap(id, other),
                            format!("Swap {name} with {title} · {}", other.short()),
                        ));
                    }
                }
            }
        }
        if let Some(id) = self.state.return_target() {
            rows.insert(
                0,
                (
                    Return,
                    format!("Return to original terminal · {}", id.short()),
                ),
            );
        } else if self.state.can_hide_tab() {
            rows.push((
                HideTab,
                "Hide current tab until agent attention · this viewer".into(),
            ));
        }
        for (id, title) in self.state.terminal_tabs(ws) {
            if self.state.can_substitute(id) {
                rows.push((
                    Substitute(id),
                    format!(
                        "Show temporarily in focused pane · {title} · {}",
                        id.short()
                    ),
                ));
            }
            if self.state.hidden_terminal(id) {
                rows.push((Keep(id), format!("Show hidden terminal · {title}")));
            }
            let group = tasks
                .tabs
                .iter()
                .find(|t| t.panes.contains(&id))
                .map_or_else(|| "Workspace".into(), |tab| self.state.task_title(tab));
            let status = if self.state.parked(id) {
                "Parked · "
            } else {
                ""
            };
            rows.push((Peek(id), format!("Peek · {status}{title} · {group} · {id}")));
        }
        self.task_picker(rows, None, false);
    }

    pub(super) fn open_records(&mut self, records: daedalus_proto::actions_v2::TerminalRecords) {
        use TaskChoice::*;
        let Some(ws) = self.state.active_workspace() else {
            return;
        };
        let mut rows = vec![];
        let revision = records.revision;
        for (id, title) in self.state.terminal_tabs(ws) {
            let labels = records
                .labels
                .get(&id.to_string())
                .map(|v| v.join(", "))
                .unwrap_or_default();
            let text = format!("{title} · {labels} · {}", id.short());
            rows.push((Peek(id), format!("Peek · {text}")));
            rows.push((
                Prompt(TaskPrompt::Labels(id, revision)),
                format!("Replace labels · {text}"),
            ));
        }
        for row in records.finished.iter().rev() {
            let id = row.pane_id;
            let name = row.alias.as_deref().unwrap_or(row.role.label());
            let code = row
                .code
                .map_or_else(|| "unknown".into(), |code| code.to_string());
            let text = format!(
                "Finished · {name} · exit {code} · {} · {}",
                row.labels.join(", "),
                id.short()
            );
            let action = if row.kept { "Release" } else { "Keep" };
            rows.push((
                Retention(id, Some(!row.kept), revision),
                format!("{action} · {text}"),
            ));
            rows.push((
                Retention(id, None, revision),
                format!("Remove record · {text}"),
            ));
            if !self.state.panes.contains_key(&id) {
                rows.push((
                    Prompt(TaskPrompt::Labels(id, revision)),
                    format!("Replace labels · {text}"),
                ));
            }
        }
        if rows.is_empty() {
            self.show_toast("No terminals or finished records.", false);
            return;
        }
        self.task_picker(rows, None, false);
        self.request_redraw();
    }
    fn terminal_address(&self, id: PaneId) -> Option<String> {
        let ws = self.state.active_workspace()?;
        let pane = &self.state.panes.get(&id)?.summary;
        if self.state.connection != ConnectionState::Connected
            || !ws.panes.contains(&id)
            || pane.workspace_id != ws.id
            || matches!(pane.status, PaneStatus::Exited { .. })
        {
            return None;
        }
        let epoch = self.action_feed.live_epoch()?;
        Some(format!("daedalus://peek/{epoch}/{}/{id}", ws.id))
    }

    pub(super) fn peek_address(&mut self, address: &str) {
        // Compare the entire canonical address, including the live daemon epoch.
        if self.state.tasks().is_some()
            && let Some((_, suffix)) = address.rsplit_once('/')
            && let Ok(uuid) = Uuid::parse_str(suffix)
            && self.terminal_address(PaneId(uuid)).as_deref() == Some(address)
        {
            self.peek_task(PaneId(uuid));
        } else {
            self.show_toast("Terminal unavailable in this workspace.", true);
        }
    }

    fn peek_task(&mut self, id: PaneId) {
        use TaskChoice::*;
        let Some(pane) = self.state.panes.get(&id) else {
            return;
        };
        let title = self.state.terminal_label(id).unwrap_or_default();
        let mut rows = vec![(
            Keep(id),
            format!(
                "{} · {title} · {}",
                if self.state.parked(id) {
                    "Restore terminal"
                } else {
                    "Keep in tab"
                },
                id.short()
            ),
        )];
        if !self.state.parked(id) {
            rows.push((Park(id), format!("Park · {title}")));
        }
        if self.terminal_address(id).is_some() {
            rows.push((CopyAddress(id), "Copy terminal address".into()));
        }
        let mut lines = pane
            .viewport_rows
            .iter()
            .rev()
            .map(|row| {
                row.cells
                    .iter()
                    .filter(|cell| cell.width > 0)
                    .map(|cell| cell.text.as_str())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .filter(|s| !s.is_empty())
            .take(24)
            .collect::<Vec<_>>();
        if lines.is_empty() {
            lines.push("No output available".into());
        }
        rows.extend(lines.into_iter().rev().map(|line| (Output, line)));
        self.task_picker(rows, None, true);
    }

    pub(super) fn confirm_task(&mut self, selected: usize) {
        use Submission::Direct;
        use TaskChoice::*;
        let palette = &self.state.action_palette;
        let Some(SessionAction::Task { choice, .. }) = palette
            .session_actions
            .as_ref()
            .and_then(|actions| actions.get(selected))
        else {
            return;
        };
        let choice = *choice;
        if choice == Output {
            return;
        }
        let Some(picker) = &palette.task_picker else {
            return;
        };
        let current = palette.context
            == (self.state.active_workspace_id, self.state.focused_pane_id())
            && self.state.connection == ConnectionState::Connected
            && picker.navigation == self.state.terminal_navigation()
            && self
                .state
                .tasks()
                .is_some_and(|tasks| tasks.revision == picker.revision);

        if !current {
            self.state.action_palette.close();
            self.request_redraw();
            self.show_toast("Tasks changed. Open Tasks again.", true);
            return;
        }
        let submission = match choice {
            Apply(prompt) => match validate_task_prompt(prompt, &palette.query) {
                Ok(value) => value,
                Err(label) => {
                    self.state.action_palette.session_actions = Some(vec![SessionAction::Task {
                        choice,
                        label: label.into(),
                    }]);
                    self.request_redraw();
                    return;
                }
            },
            Split(vertical) => Submission::Edit(SplitEdit::Orientation(vertical)),
            Swap(a, b) => Submission::Edit(SplitEdit::Swap(a, b)),
            Shell => Submission::Shell(None),
            _ => Direct(choice),
        };
        self.state.action_palette.close();
        self.request_redraw();
        let Some(workspace_id) = self.state.active_workspace_id else {
            return;
        };
        let Some(mut tasks) = self.state.tasks().cloned() else {
            return;
        };
        let active = self.state.task().map(|tab| tab.id);
        let mut trees = self.state.task_views.trees.get(&workspace_id).cloned();
        let mut select = None;
        if self.state.return_target().is_some() && matches!(choice, Swap(..) | Nest(..)) {
            return;
        }

        match submission {
            Submission::Place(destination) => {
                return self.request_pane_placement(workspace_id, tasks.revision, destination);
            }
            Direct(Transfer(pane_id, destination, destination_revision)) => {
                return self.request_pane_transfer(
                    workspace_id,
                    tasks.revision,
                    pane_id,
                    destination,
                    destination_revision,
                );
            }
            Submission::Labels(pane_id, revision, labels) => {
                return self.request_task_records(ActionRequest::TerminalSaveRecords {
                    workspace_id,
                    revision,
                    pane_id,
                    labels: Some(labels),
                    kept: None,
                    remove: false,
                });
            }
            Direct(Retention(pane_id, kept, revision)) => {
                return self.request_task_records(ActionRequest::TerminalSaveRecords {
                    workspace_id,
                    revision,
                    pane_id,
                    labels: None,
                    kept,
                    remove: kept.is_none(),
                });
            }
            Direct(Records) => {
                return self.request_task_records(ActionRequest::TerminalRecords { workspace_id });
            }
            Direct(Show(id)) => return self.choose_task(id),
            Direct(Peek(id)) => return self.peek_task(id),
            Direct(Substitute(id)) => {
                self.state.substitute_terminal(id);
                self.pointer.retire_selection_gestures(&self.state);
                self.claim_focused_terminal_size();
                self.schedule_resize_flush();
                return;
            }
            Direct(Return) => {
                if let Some(id) = self.state.return_terminal() {
                    self.activate_session(HitTarget::SelectSession(id));
                } else {
                    self.show_toast("The original terminal is no longer available.", true);
                }
                return;
            }
            Direct(HideTab) => {
                self.state.hide_tab();
                self.pointer.retire_selection_gestures(&self.state);
                self.claim_focused_terminal_size();
                self.schedule_resize_flush();
                return;
            }
            Direct(CopyAddress(id)) => {
                let Some(address) = self.terminal_address(id) else {
                    self.show_toast("Terminal unavailable in this workspace.", true);
                    return;
                };
                match self.write_clipboard_text(address) {
                    Ok(()) => self.show_toast("Copied terminal address", false),
                    Err(error) => self.show_toast(error, true),
                }
                return;
            }
            Direct(Prompt(prompt)) => {
                return self.task_picker(
                    vec![(
                        Apply(prompt),
                        if prompt == TaskPrompt::Directory {
                            "Open shell".into()
                        } else {
                            "Save".into()
                        },
                    )],
                    Some(prompt),
                    false,
                );
            }
            Submission::Shell(cwd) => return self.request_task_shell(workspace_id, active, cwd),
            Submission::Create(query) => {
                let id = Uuid::new_v4();
                tasks.tabs.push(TerminalTask {
                    id,
                    name: query,
                    panes: vec![],
                    vertical: false,
                    ratio: 50,
                });
                select = Some(TaskSelection::Focus(Some(id), None));
            }
            Submission::WorkspaceTitle(query) => {
                self.save_titles(workspace_id, |titles| titles.workspace = Some(query));
                return;
            }
            Submission::Edit(SplitEdit::Rename(query)) if query.is_empty() => {
                if let Some(tab) = self.state.task().cloned() {
                    self.save_titles(workspace_id, |titles| {
                        titles.automatic_tasks.insert(tab.id, tab.name);
                    });
                }
                return;
            }
            Submission::Name(id, query) => {
                if query.is_empty() {
                    tasks.names.remove(&id.to_string());
                } else {
                    tasks.names.insert(id.to_string(), query);
                }
            }
            Direct(Nest(focus, other, axis)) => {
                let Some(tab) = tasks.tabs.iter_mut().find(|t| Some(t.id) == active) else {
                    return;
                };
                let Some(map) = trees.as_mut() else { return };
                let Some(reveal) = nest_task_pane(tab, map, focus, other, axis) else {
                    return;
                };
                select = Some(reveal);
            }
            Direct(Flatten) => {
                let Some(task) = active else { return };
                if let Some(map) = trees.as_mut() {
                    map.remove(&task.to_string());
                }
            }
            Submission::Edit(edit) => {
                let Some(tab) = tasks.tabs.iter_mut().find(|tab| Some(tab.id) == active) else {
                    return;
                };
                if let SplitEdit::Rename(name) = &edit
                    && tab.name == *name
                {
                    self.save_titles(workspace_id, |titles| {
                        titles.automatic_tasks.remove(&tab.id);
                    });
                    return;
                }
                let tree = trees
                    .as_mut()
                    .and_then(|map| map.get_mut(&tab.id.to_string()));
                if !edit_task_split(tab, tree, edit, self.state.focused_pane_id(), &mut select) {
                    return;
                }
            }
            Direct(Move(id, target)) => {
                move_task_pane(&mut tasks, &mut trees, id, target);
                select = Some(TaskSelection::Focus(target, Some(id)));
            }
            Direct(Keep(id)) if !tasks.parked.contains(&id) => {
                return self.activate_session(HitTarget::SelectSession(id));
            }
            Direct(Keep(id)) => {
                tasks.parked.retain(|p| *p != id);
                select = Some(TaskSelection::Focus(self.state.task_of(id), Some(id)));
            }
            Direct(Park(id)) => tasks.parked.push(id),
            Direct(Output | Apply(_) | Split(_) | Swap(..) | Shell) => return,
        }
        self.save_tasks(workspace_id, tasks, trees, select);
    }

    fn request_pane_placement(
        &mut self,
        workspace_id: WorkspaceId,
        revision: u64,
        destination: PaneDestination,
    ) {
        let Some(pane_id) = self.state.focused_pane_id() else {
            return;
        };
        if !self.state.task_views.place_supported
            || self.state.return_target().is_some()
            || !self.state.task_membership_verified(workspace_id)
            || !self.task_request(
                ActionRequest::TerminalPlacePane {
                    workspace_id,
                    pane_id,
                    revision,
                    destination,
                },
                None,
            )
        {
            self.show_toast("Refresh workspaces before moving a shell.", true);
        }
    }

    fn request_pane_transfer(
        &mut self,
        workspace_id: WorkspaceId,
        revision: u64,
        pane_id: PaneId,
        destination: WorkspaceId,
        destination_revision: u64,
    ) {
        if !self.state.task_membership_verified(workspace_id)
            || self.state.focused_pane_id() != Some(pane_id)
            || !self
                .state
                .workspaces
                .iter()
                .any(|ws| ws.id == destination && !ws.stopped)
            || !self.task_request(
                ActionRequest::TerminalMovePane {
                    workspace_id,
                    pane_id,
                    revision,
                    destination,
                    destination_revision,
                },
                None,
            )
        {
            self.show_toast("Refresh workspaces before moving a shell.", true);
        }
    }

    fn request_task_records(&mut self, request: ActionRequest) {
        if !self.task_request(request, None) {
            self.show_toast("Reconnect to access terminal records.", true);
        }
    }

    fn request_task_shell(
        &mut self,
        workspace_id: WorkspaceId,
        active: Option<Uuid>,
        cwd: Option<String>,
    ) {
        let sibling = self.state.focused_pane_id();
        if sibling.is_some_and(|id| {
            matches!(
                self.state.panes[&id].summary.status,
                PaneStatus::Exited { .. }
            )
        }) {
            self.show_toast("Select a running terminal before opening a sibling.", true);
            return;
        }

        let (cols, rows) = self.terminal_pane_size(self.state.focused_role);
        self.state.advance_terminal_navigation();
        if !self.task_request(
            ActionRequest::TerminalNewShell {
                workspace_id,
                sibling,
                cwd,
                cols,
                rows,
            },
            Some(TaskSelection::Focus(active, None)),
        ) {
            self.show_toast("Reconnect to open a shell.", true);
        }
    }
}

enum Submission {
    Direct(TaskChoice),
    Place(PaneDestination),
    Shell(Option<String>),
    Labels(PaneId, u64, Vec<String>),
    Create(String),
    WorkspaceTitle(String),
    Name(PaneId, String),
    Edit(SplitEdit),
}

enum SplitEdit {
    Rename(String),
    Ratio(u16),
    Orientation(bool),
    Swap(PaneId, PaneId),
}

fn validate_task_prompt(prompt: TaskPrompt, raw: &str) -> Result<Submission, &'static str> {
    use TaskPrompt::*;
    let query = raw.trim();
    let ratio = || {
        query
            .parse::<u16>()
            .ok()
            .filter(|v| (15..=85).contains(v))
            .ok_or("Enter a number between 15 and 85")
    };
    let invalid_name = "Enter a name of 1–120 characters";
    match prompt {
        Directory if raw.is_empty() || raw.chars().count() >= 240 => {
            Err("Enter a directory shorter than 240 characters")
        }
        Directory => Ok(Submission::Shell(Some(raw.to_owned()))),
        Labels(..) if raw.chars().count() > daedalus_ui::state::tasks::LABEL_INPUT_LIMIT => {
            Err("Enter up to eight labels in 334 characters")
        }
        Labels(id, revision) => Ok(Submission::Labels(
            id,
            revision,
            query
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        )),
        Ratio => Ok(Submission::Edit(SplitEdit::Ratio(ratio()?))),
        PlaceSplit(workspace_id, revision, neighbor, direction) => {
            Ok(Submission::Place(PaneDestination::Split {
                workspace_id,
                revision,
                neighbor,
                direction,
                ratio: ratio()?,
            }))
        }
        WorkspaceTitle | Rename | Name(_)
            if query.chars().count() > 120 || query.chars().any(char::is_control) =>
        {
            Err(invalid_name)
        }
        WorkspaceTitle => Ok(Submission::WorkspaceTitle(query.to_owned())),
        Rename => Ok(Submission::Edit(SplitEdit::Rename(query.to_owned()))),
        Name(id) => Ok(Submission::Name(id, query.to_owned())),
        PlaceWorkspace | PlaceTab(..) | Create
            if query.is_empty() || query.chars().count() > 120 =>
        {
            Err(invalid_name)
        }
        PlaceWorkspace => Ok(Submission::Place(PaneDestination::NewWorkspace {
            name: query.to_owned(),
        })),
        PlaceTab(workspace_id, revision) => Ok(Submission::Place(PaneDestination::NewTab {
            workspace_id,
            revision,
            name: query.to_owned(),
        })),
        Create => Ok(Submission::Create(query.to_owned())),
    }
}

fn nest_task_pane(
    tab: &mut TerminalTask,
    map: &mut Trees,
    focus: PaneId,
    other: PaneId,
    axis: Axis,
) -> Selection {
    let key = tab.id.to_string();
    if !tab.panes.contains(&other) || focus == other {
        return None;
    }
    let mut tree = map
        .get(&key)
        .cloned()
        .or_else(|| from_flat(tab))
        .and_then(|tree| tree.map_leaves(&|id| (id != other).then_some(id)))?;
    if !tree.split_after(focus, other, axis) {
        return None;
    }
    tree.project(tab);
    map.insert(key, tree);
    Some(TaskSelection::RevealSplit {
        task: tab.id,
        focus: Some(focus),
        other: Some(other),
    })
}

fn edit_task_split(
    tab: &mut TerminalTask,
    mut tree: Option<&mut SplitNode>,
    edit: SplitEdit,
    focus: Option<PaneId>,
    select: &mut Selection,
) -> bool {
    match edit {
        SplitEdit::Rename(name) => tab.name = name,
        SplitEdit::Ratio(ratio) => tab.ratio = ratio,
        SplitEdit::Orientation(vertical) => {
            tab.vertical = vertical;
            *select = Some(TaskSelection::RevealSplit {
                task: tab.id,
                focus,
                other: None,
            });
        }
        SplitEdit::Swap(a, b) => {
            if !swap(tab, tree.as_deref_mut(), a, b) {
                return false;
            }
        }
    }
    if let Some(SplitNode::Split { axis, ratio, .. }) = tree {
        *axis = if tab.vertical {
            Axis::Vertical
        } else {
            Axis::Horizontal
        };
        *ratio = tab.ratio;
    }
    true
}

fn move_task_pane(
    tasks: &mut TerminalTasks,
    trees: &mut Option<Trees>,
    id: PaneId,
    target: Option<Uuid>,
) {
    for tab in &mut tasks.tabs {
        if Some(tab.id) == target {
            append_pane(tab, id, trees);
        } else if tab.panes.contains(&id) {
            tab.panes.retain(|p| *p != id);
            let key = tab.id.to_string();
            if let Some(map) = trees.as_mut()
                && let Some(tree) = map.remove(&key)
                && let Some(tree) = tree.map_leaves(&|p| (p != id).then_some(p))
            {
                tree.project(tab);
                if matches!(tree, SplitNode::Split { .. }) {
                    map.insert(key, tree);
                }
            }
        }
    }
}

fn append_pane(tab: &mut TerminalTask, id: PaneId, trees: &mut Option<Trees>) {
    let key = tab.id.to_string();
    if let Some(map) = trees.as_mut()
        && let Some(root) = map.remove(&key)
    {
        let tree = SplitNode::Split {
            axis: Axis::Horizontal,
            ratio: 50,
            first: Box::new(root),
            second: Box::new(SplitNode::Leaf(id)),
        };
        tree.project(tab);
        map.insert(key, tree);
    } else {
        tab.panes.push(id);
    }
}

fn swap(tab: &mut TerminalTask, tree: Option<&mut SplitNode>, a: PaneId, b: PaneId) -> bool {
    let index = |id| tab.panes.iter().position(|p| *p == id);
    let (Some(i), Some(j)) = (index(a), index(b)) else {
        return false;
    };
    tab.panes.swap(i, j);
    if let Some(t) = tree {
        *t = t
            .map_leaves(&|id| {
                Some(if id == a {
                    b
                } else if id == b {
                    a
                } else {
                    id
                })
            })
            .expect("swap preserves leaves");
    }
    true
}
