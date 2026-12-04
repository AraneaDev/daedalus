use std::collections::HashMap;
use std::path::{Path, PathBuf};
use unicode_segmentation::UnicodeSegmentation;

use super::choice_dialogs::{ChoiceControls, FailureRecipientControls};
use super::{
    active_workspace::agent_state_description, bounds, named, overlay,
    workspace_controls::WorkspaceControls,
};
use accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId};
use daedalus_proto::{PaneId, PaneRole, PaneStatus, WorkspaceId};
use daedalus_ui::assignments::CargoPreset;
use daedalus_ui::layout::footer::WidgetFooterCellKind;
use daedalus_ui::layout::{HitTarget, Rect, TabKind, TerminalTool, WorkspaceLayout};
use daedalus_ui::state::{AppState, ConnectionState, TerminalTabScope, WorkspaceView};

const TAB_LIST: NodeId = NodeId(18);

#[derive(Debug, Eq, Hash, PartialEq)]
struct WidgetCellId {
    workspace: WorkspaceId,
    revision: u64,
    widget: String,
    index: usize,
}

/// Platform requests can arrive after a pane closes. Allocate IDs once and never recycle them.
#[derive(Default)]
pub(crate) struct TerminalControls {
    serial: u64,
    run_tests: Option<(WorkspaceId, NodeId)>,
    cargo: Option<(WorkspaceId, NodeId, [bool; 2])>,
    close_modal: Option<(u64, NodeId)>,
    close_terminal: Option<(u64, NodeId)>,
    local_prompt: Option<(uuid::Uuid, NodeId)>,
    search: Option<(u64, NodeId)>,
    dividers: Option<(WorkspaceId, NodeId)>,
    worktree_session: u64,
    worktree_rows: HashMap<PathBuf, NodeId>,
    sidebar: WorkspaceControls,
    add_agent: Option<(WorkspaceId, Option<PaneId>, NodeId)>,
    terminal_tools: Option<(WorkspaceId, PaneId, NodeId)>,
    tab_scroll_controls: Option<(TerminalTabScope, NodeId)>,
    image_tab: Option<(uuid::Uuid, NodeId)>,
    panes: HashMap<PaneId, u64>,
    terminal_text_runs: Option<(NodeId, Vec<NodeId>)>,
    widgets: HashMap<(WorkspaceId, String), NodeId>,
    widget_cells: HashMap<WidgetCellId, NodeId>,
    more_widgets: Option<(WorkspaceId, NodeId)>,
    choices: ChoiceControls,
    failure_recipients: FailureRecipientControls,
    pub(super) recap: super::recap::RecapControls,
}

pub(super) fn next_control_group(serial: &mut u64) -> NodeId {
    *serial += 1;
    NodeId((1 << 61) + *serial * 8)
}

fn append_text_line(line: &str, mut append: impl FnMut(Node)) {
    let lengths = super::text_character_lengths(line);
    if lengths.is_empty() {
        append(super::text_run(""));
        return;
    }
    let mut words = line
        .unicode_word_indices()
        .map(|(start, _)| start)
        .peekable();
    let mut byte_offset = 0;
    // AccessKit stores word starts as u8 indices within a run.
    for lengths in lengths.chunks(usize::from(u8::MAX)) {
        let start = byte_offset;
        let mut word_starts = Vec::new();
        for (index, &length) in lengths.iter().enumerate() {
            let end = byte_offset + usize::from(length);
            while let Some(word) = words.next_if(|&word| word < end) {
                if word == byte_offset {
                    word_starts.push(index as u8);
                }
            }
            byte_offset = end;
        }
        let mut run = Node::new(Role::TextRun);
        run.set_value(&line[start..byte_offset]);
        run.set_character_lengths(lengths.to_vec());
        run.set_word_starts(word_starts);
        append(run);
    }
}

impl TerminalControls {
    pub(super) fn append_terminal_text(
        &mut self,
        terminal_id: NodeId,
        terminal: &mut Node,
        text: &str,
        nodes: &mut Vec<(NodeId, Node)>,
    ) {
        let (owner, ids) = self
            .terminal_text_runs
            .get_or_insert_with(|| (terminal_id, Vec::new()));
        if *owner != terminal_id {
            *owner = terminal_id;
            ids.clear();
        }
        let lines = text
            .split_inclusive('\n')
            .chain(text.is_empty().then_some(""));
        let mut index = 0;
        for line in lines {
            let first_run = nodes.len();
            append_text_line(line, |mut run| {
                if index == ids.len() {
                    ids.push(next_control_group(&mut self.serial));
                }
                let id = ids[index];
                index += 1;
                if nodes.len() > first_run {
                    let (previous_id, previous) = nodes.last_mut().expect("previous text run");
                    previous.set_next_on_line(id);
                    run.set_previous_on_line(*previous_id);
                }
                terminal.push_child(id);
                nodes.push((id, run));
            });
        }
    }

    pub(crate) fn register_recap(
        &mut self,
        state: &AppState,
        painted: &[(Rect, daedalus_ui::recap::RecapEntry)],
    ) {
        self.recap.register(state, painted, &mut self.serial);
    }

    pub(crate) fn recap_action(
        &self,
        state: &AppState,
        request: &ActionRequest,
    ) -> Option<daedalus_ui::recap::RecapEntry> {
        self.recap.action(state, request)
    }

    pub(super) fn append_choices(
        &mut self,
        state: &AppState,
        id: NodeId,
        dialog: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        viewport: (f32, f32, f32),
    ) -> NodeId {
        if id == super::FAILURE_RECIPIENTS {
            self.failure_recipients
                .append(state, id, dialog, nodes, viewport, &mut self.serial)
        } else {
            self.choices
                .append(state, id, dialog, nodes, viewport, &mut self.serial)
        }
    }

    pub(crate) fn choice_action(
        &self,
        state: &mut AppState,
        request: &ActionRequest,
    ) -> Option<daedalus_ui::input::UiAction> {
        if state.active_overlay() == Some(daedalus_ui::state::ActiveOverlay::FailureRecipients) {
            self.failure_recipients.action(state, request)
        } else {
            self.choices.action(state, request)
        }
    }

    pub(super) fn append_sidebar(
        &mut self,
        state: &AppState,
        root: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        geometry: Option<(&WorkspaceLayout, f32)>,
    ) {
        self.sidebar
            .append(state, root, nodes, &mut self.serial, geometry);
    }

    pub(super) fn sidebar_action(
        &self,
        state: &AppState,
        target: NodeId,
    ) -> Option<daedalus_ui::input::UiAction> {
        self.sidebar.action(state, target)
    }

    pub(super) fn append_cargo(
        &mut self,
        state: &AppState,
        workspace: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        geometry: Option<(&WorkspaceLayout, f32)>,
    ) {
        let Some(id) = state.active_workspace_id else {
            self.cargo = None;
            return;
        };
        let base = self
            .cargo
            .filter(|(current, ..)| *current == id)
            .map_or_else(|| next_control_group(&mut self.serial), |(_, base, _)| base);
        let mut visible = [false; 2];
        for (index, preset) in CargoPreset::ALL.into_iter().enumerate() {
            let rect = geometry.and_then(|(layout, scale)| {
                layout
                    .cargo_buttons(scale)
                    .find_map(|(kind, rect)| (preset == kind).then_some(rect))
            });
            if !state.cargo_preset_visible(preset) || (geometry.is_some() && rect.is_none()) {
                continue;
            }
            visible[index] = true;
            let node = NodeId(base.0 + index as u64);
            let mut button = named(Role::Button, preset.label());
            button.add_action(Action::Click);
            if let Some(rect) = rect {
                button.set_bounds(bounds(rect));
            }
            workspace.push_child(node);
            nodes.push((node, button));
        }
        self.cargo = Some((id, base, visible));
    }

    pub(super) fn cargo_preset(&self, state: &AppState, target: NodeId) -> Option<CargoPreset> {
        let (id, base, visible) = self.cargo?;
        if state.active_workspace_id != Some(id) {
            return None;
        }
        CargoPreset::ALL
            .into_iter()
            .enumerate()
            .find_map(|(index, preset)| {
                (visible[index]
                    && target == NodeId(base.0 + index as u64)
                    && state.cargo_preset_visible(preset))
                .then_some(preset)
            })
    }

    pub(super) fn register_local_prompt(&mut self, approval: uuid::Uuid) -> NodeId {
        if let Some(base) = self.local_prompt_base(approval) {
            return base;
        }
        let base = next_control_group(&mut self.serial);
        self.local_prompt = Some((approval, base));
        base
    }

    pub(super) fn local_prompt_base(&self, approval: uuid::Uuid) -> Option<NodeId> {
        self.local_prompt
            .filter(|(current, _)| *current == approval)
            .map(|(_, base)| base)
    }

    pub(super) fn register_close_modal(&mut self, session: u64) -> NodeId {
        if let Some(base) = self.close_modal_base(session) {
            return base;
        }
        let base = next_control_group(&mut self.serial);
        self.close_modal = Some((session, base));
        base
    }

    pub(super) fn close_modal_base(&self, session: u64) -> Option<NodeId> {
        self.close_modal
            .filter(|(opened, _)| *opened == session)
            .map(|(_, base)| base)
    }

    pub(super) fn register_terminal_close(&mut self, session: u64) -> NodeId {
        if let Some(base) = self.terminal_close_base(session) {
            return base;
        }
        let base = next_control_group(&mut self.serial);
        self.close_terminal = Some((session, base));
        base
    }

    pub(super) fn terminal_close_base(&self, session: u64) -> Option<NodeId> {
        self.close_terminal
            .filter(|(opened, _)| *opened == session)
            .map(|(_, base)| base)
    }

    pub(super) fn register_dividers(&mut self, workspace: WorkspaceId) -> NodeId {
        if let Some(base) = self.divider_base(workspace) {
            return base;
        }
        let base = next_control_group(&mut self.serial);
        self.dividers = Some((workspace, base));
        base
    }

    pub(super) fn divider_base(&self, workspace: WorkspaceId) -> Option<NodeId> {
        self.dividers
            .filter(|(owner, _)| *owner == workspace)
            .map(|(_, base)| base)
    }

    pub(super) fn register_worktree(&mut self, session: u64, path: &Path) -> NodeId {
        if self.worktree_session != session {
            self.worktree_rows.clear();
            self.worktree_session = session;
        }
        if let Some(id) = self.worktree_rows.get(path) {
            return *id;
        }
        let id = next_control_group(&mut self.serial);
        self.worktree_rows.insert(path.to_owned(), id);
        id
    }

    pub(super) fn worktree_open_path(&self, session: u64, id: NodeId) -> Option<&Path> {
        if self.worktree_session != session {
            return None;
        }
        self.worktree_rows
            .iter()
            .find_map(|(path, node)| (*node == id).then_some(path.as_path()))
    }

    pub(super) fn register_search(&mut self, session: u64) -> NodeId {
        if let Some(base) = self.search_base(session) {
            return base;
        }
        let base = next_control_group(&mut self.serial);
        self.search = Some((session, base));
        base
    }

    pub(super) fn search_base(&self, session: u64) -> Option<NodeId> {
        self.search
            .filter(|(opened, _)| *opened == session)
            .map(|(_, base)| base)
    }

    pub(super) fn append_widgets(
        &mut self,
        state: &AppState,
        root: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        layout: Option<&WorkspaceLayout>,
    ) {
        let mut old_cells = std::mem::take(&mut self.widget_cells);
        let old_more = self.more_widgets.take();
        let Some((workspace, stored)) = &state.workbench else {
            return;
        };
        if state.active_workspace_id != Some(*workspace) || stored.revision == 0 {
            return;
        }
        self.widgets.retain(|(id, widget), _| {
            *id == *workspace
                && stored
                    .document
                    .widgets
                    .iter()
                    .any(|candidate| &candidate.id == widget)
        });
        for (index, widget) in stored.document.widgets.iter().enumerate() {
            let slot = layout.and_then(|layout| {
                layout
                    .widget_buttons
                    .iter()
                    .find_map(|(slot, rect)| (*slot == Some(index)).then_some(*rect))
            });
            if !widget.pinned || (layout.is_some() && slot.is_none()) {
                continue;
            }
            let node = *self
                .widgets
                .entry((*workspace, widget.id.clone()))
                .or_insert_with(|| next_control_group(&mut self.serial));
            let definition = stored.document.widget_definition(widget);
            let action = definition
                .filter(|definition| definition.display.elements.is_empty())
                .and_then(|definition| definition.primary_action());
            let label = action.map_or_else(
                || format!("Open {} widget", widget.name),
                |action| action.label.clone(),
            );
            let mut control = named(Role::Button, label);
            if layout
                .and_then(|layout| layout.widget_row(Some(index)))
                .is_none()
            {
                let description = state
                    .widget_results
                    .iter()
                    .find(|snapshot| snapshot.id == widget.id)
                    .map_or_else(
                        || "No status".into(),
                        |snapshot| snapshot.result.status_text(),
                    );
                control.set_description(description);
            }
            if action.is_some() && state.widget_actions_pending() {
                control.set_disabled();
            } else {
                control.add_action(Action::Click);
            }
            if let Some((layout, rect)) = layout.zip(slot) {
                let mut control_rect = rect;
                let details = layout.widget_details_rect(index).map(|details| {
                    let id = NodeId(node.0 + 2);
                    let mut button = named(Role::Button, format!("Details for {}", widget.name));
                    button.set_bounds(bounds(details));
                    button.add_action(Action::Click);
                    nodes.push((id, button));
                    control_rect.width = details.x - rect.x;
                    id
                });
                control.set_bounds(bounds(control_rect));
                if let Some(row) = layout.widget_row(Some(index)) {
                    let mut group = named(Role::Group, &widget.name);
                    group.set_bounds(bounds(rect));
                    group.push_child(node);
                    nodes.push((node, control));
                    for (index, cell) in row.cells_in_reading_order() {
                        let key = WidgetCellId {
                            workspace: *workspace,
                            revision: stored.revision,
                            widget: widget.id.clone(),
                            index,
                        };
                        let cell_id = old_cells
                            .remove(&key)
                            .unwrap_or_else(|| next_control_group(&mut self.serial));
                        self.widget_cells.insert(key, cell_id);
                        group.push_child(cell_id);
                        let mut cell_node = widget_cell_node(cell.bounds, &cell.text, cell.kind);
                        if cell.kind == WidgetFooterCellKind::Button
                            && state.widget_actions_pending()
                        {
                            cell_node.clear_actions();
                            cell_node.set_disabled();
                        }
                        nodes.push((cell_id, cell_node));
                    }
                    if let Some(details) = details {
                        group.push_child(details);
                    }
                    let group_id = NodeId(node.0 + 1);
                    root.push_child(group_id);
                    nodes.push((group_id, group));
                    continue;
                }
                if let Some(details) = details {
                    root.push_child(node);
                    nodes.push((node, control));
                    root.push_child(details);
                    continue;
                }
            }
            root.push_child(node);
            nodes.push((node, control));
        }
        if let Some((_, rect)) = layout.and_then(|layout| {
            layout
                .widget_buttons
                .iter()
                .find(|(index, _)| index.is_none())
        }) {
            let id = old_more
                .filter(|(id, _)| id == workspace)
                .map_or_else(|| next_control_group(&mut self.serial), |(_, id)| id);
            self.more_widgets = Some((*workspace, id));
            let mut button = named(Role::Button, "More widgets");
            button.set_bounds(bounds(*rect));
            button.add_action(Action::Click);
            root.push_child(id);
            nodes.push((id, button));
        }
    }

    pub(crate) fn retire_widget_cells(&mut self) {
        self.widget_cells.clear();
        self.more_widgets = None;
    }

    pub(super) fn output_opener_focus_node(
        &self,
        state: &AppState,
        layout: &WorkspaceLayout,
    ) -> Option<NodeId> {
        let (target, _) = state.output_focus_target(layout)?;
        if let HitTarget::SidebarFailedRun(_) = target {
            let pane = state.sidebar_failed_runner(state.active_workspace()?)?;
            return self.panes.get(&pane).map(|base| NodeId(base + 3));
        }
        let (workspace, stored) = state.workbench.as_ref()?;
        match target {
            HitTarget::CustomWidget(None) => self
                .more_widgets
                .filter(|(id, _)| id == workspace)
                .map(|(_, node)| node),
            HitTarget::CustomWidget(Some(index)) => {
                let widget = stored.document.widgets.get(index)?;
                self.widgets.get(&(*workspace, widget.id.clone())).copied()
            }
            HitTarget::WidgetDetails(index) => {
                let widget = stored.document.widgets.get(index)?;
                let node = self.widgets.get(&(*workspace, widget.id.clone()))?;
                Some(NodeId(node.0 + 2))
            }
            HitTarget::WidgetElementAction { widget, element } => {
                let instance = stored.document.widgets.get(widget)?;
                self.widget_cells
                    .get(&WidgetCellId {
                        workspace: *workspace,
                        revision: stored.revision,
                        widget: instance.id.clone(),
                        index: element,
                    })
                    .copied()
            }
            _ => None,
        }
    }

    fn widget_element_action(&self, state: &AppState, target: NodeId) -> Option<HitTarget> {
        if state.widget_actions_pending() {
            return None;
        }
        let (workspace, stored) = state.workbench.as_ref()?;
        let (key, _) = self.widget_cells.iter().find(|(_, id)| **id == target)?;
        if Some(*workspace) != state.active_workspace_id
            || key.workspace != *workspace
            || key.revision != stored.revision
        {
            return None;
        }
        let (widget, instance) = stored
            .document
            .widgets
            .iter()
            .enumerate()
            .find(|(_, widget)| widget.pinned && widget.id == key.widget)?;
        stored
            .document
            .widget_definition(instance)?
            .element_action(key.index)?;
        Some(HitTarget::WidgetElementAction {
            widget,
            element: key.index,
        })
    }
    fn pane_base(&mut self, pane: PaneId) -> u64 {
        *self
            .panes
            .entry(pane)
            .or_insert_with(|| next_control_group(&mut self.serial).0)
    }

    pub(super) fn append_run_tests(
        &mut self,
        state: &AppState,
        root: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
    ) {
        let Some(workspace) = state.active_test_workspace() else {
            self.run_tests = None;
            return;
        };
        if self.run_tests.is_none_or(|(id, _)| id != workspace) {
            self.run_tests = Some((workspace, next_control_group(&mut self.serial)));
        }
        if let Some((_, node_id)) = self.run_tests {
            let mut button = named(Role::Button, "Run tests");
            button.add_action(Action::Click);
            root.push_child(node_id);
            nodes.push((node_id, button));
        }
    }

    pub(super) fn is_run_tests(&self, state: &AppState, node: NodeId) -> bool {
        self.run_tests
            .is_some_and(|(id, target)| target == node && state.active_test_workspace() == Some(id))
    }

    pub(super) fn append_failed_runs(
        &mut self,
        state: &AppState,
        root: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        layout: Option<&WorkspaceLayout>,
    ) {
        self.panes.retain(|id, _| state.panes.contains_key(id));
        for ws in &state.workspaces {
            if let Some(pane) = state.sidebar_failed_runner(ws) {
                let id = NodeId(self.pane_base(pane) + 3);
                let mut button = named(
                    Role::Button,
                    format!(
                        "Inspect runner failure in {}",
                        daedalus_ui::sidebar_content::workspace_display_label(
                            ws,
                            &state.workspaces
                        )
                    ),
                );
                if let Some((_, rect)) = layout.and_then(|layout| {
                    layout
                        .failed_run_buttons
                        .iter()
                        .find(|(workspace, _)| *workspace == ws.id)
                }) {
                    button.set_bounds(bounds(*rect));
                }
                button.add_action(Action::Click);
                root.push_child(id);
                nodes.push((id, button));
            }
        }
    }

    pub(super) fn failed_run_workspace(
        &self,
        state: &AppState,
        node: NodeId,
    ) -> Option<WorkspaceId> {
        state.workspaces.iter().find_map(|ws| {
            let pane = state.sidebar_failed_runner(ws)?;
            let base = self.panes.get(&pane)?;
            (node == NodeId(base + 3)).then_some(ws.id)
        })
    }

    pub(super) fn append(
        &mut self,
        state: &AppState,
        ws: &WorkspaceView,
        workspace: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        layout: Option<&WorkspaceLayout>,
    ) -> Option<(NodeId, String)> {
        self.append_terminal_tools(state, ws, workspace, nodes, layout);
        if let Some(rect) = layout.and_then(agent_header_bounds) {
            let agent = state.pane_id_for_role(PaneRole::Agent);
            let id = self
                .add_agent
                .filter(|(workspace, previous, _)| *workspace == ws.id && *previous == agent)
                .map_or_else(|| next_control_group(&mut self.serial), |(_, _, id)| id);
            self.add_agent = Some((ws.id, agent, id));
            let mut button = named(Role::Button, "Add agent");
            button.set_bounds(bounds(rect));
            button.add_action(Action::Click);
            workspace.push_child(id);
            nodes.push((id, button));
        } else {
            self.add_agent = None;
        }
        if ws.panes.is_empty() {
            return None;
        }
        if state.zoomed
            && state.focused_role == daedalus_proto::PaneRole::Agent
            && state.widget_diagnostic().is_some()
            && let Some(runner) = state.pane_id_for_role(daedalus_proto::PaneRole::Runner)
        {
            let widget = NodeId(self.pane_base(runner) + 4);
            let mut button = named(
                Role::Button,
                state
                    .focused_widget_label(daedalus_proto::PaneRole::Runner)
                    .unwrap_or_default(),
            );
            button.add_action(Action::Click);
            workspace.push_child(widget);
            nodes.push((widget, button));
        }
        let mut tabs = named(Role::TabList, "Terminal sessions");
        if let Some(scroll) = layout.and_then(|layout| layout.terminal_tab_scroll) {
            tabs.set_bounds(bounds(scroll.viewport));
            tabs.set_scroll_x(f64::from(scroll.offset));
            tabs.set_scroll_x_min(0.);
            tabs.set_scroll_x_max(f64::from(scroll.max_offset));
            if scroll.offset > 0. {
                tabs.add_action(Action::ScrollLeft);
            }
            if scroll.offset < scroll.max_offset {
                tabs.add_action(Action::ScrollRight);
            }
        }
        let mut close = None;
        let mut terminal = None;
        let focused = state
            .focused_pane_id()
            .filter(|_| !state.image_preview_selected());
        for (id, label) in state.terminal_tabs(ws) {
            let base = self.pane_base(id);
            let selected = Some(id) == focused;
            let mut tab = named(Role::Tab, &label);
            if let Some(pane) = state.panes.get(&id)
                && state.pane_id_for_role(pane.summary.role) == Some(id)
                && let Some(insight) = state.widget_label(pane.summary.role)
            {
                tab.set_description(insight);
            }
            if selected && let Some(context) = daedalus_ui::agent_board::terminal_context(state, id)
            {
                let description = tab
                    .description()
                    .map_or_else(|| context.clone(), |text| format!("{text}. {context}"));
                tab.set_description(description);
            }
            if let Some(pane) = state.panes.get(&id)
                && pane.summary.role != PaneRole::Agent
                && let Some(status) = match pane.summary.status {
                    PaneStatus::Starting => Some("Starting"),
                    PaneStatus::Idle => Some("Idle"),
                    PaneStatus::Busy => Some("Busy"),
                    PaneStatus::Exited { .. } => None,
                }
            {
                let description = tab
                    .description()
                    .map_or_else(|| status.to_owned(), |text| format!("{text}. {status}"));
                tab.set_description(description);
            }
            if let Some(pane) = state.panes.get(&id)
                && let Some(indicator) = pane.tab_indicator(true)
            {
                let status = if indicator == '●' {
                    "Unread notification"
                } else {
                    "Working"
                };
                let description = tab
                    .description()
                    .map_or_else(|| status.to_owned(), |text| format!("{text}. {status}"));
                tab.set_description(description);
            }
            if let Some(agent) = state
                .panes
                .get(&id)
                .and_then(|pane| pane.summary.agent_state)
            {
                let status = agent_state_description(agent);
                let description = match tab.description() {
                    Some(text) => format!("{text}. {status}"),
                    None => status,
                };
                tab.set_description(description);
            }
            if let Some(rect) = layout.and_then(|layout| {
                layout
                    .named_tabs
                    .iter()
                    .find(|tab| tab.kind.session() == Some(id))
                    .and_then(|tab| layout.visible_terminal_tab(tab))
            }) {
                tab.set_bounds(bounds(rect));
            }
            tab.set_selected(selected);
            tab.add_action(Action::Click);
            tab.add_action(Action::Focus);
            tabs.push_child(NodeId(base));
            nodes.push((NodeId(base), tab));
            if selected {
                let mut button = named(Role::Button, format!("Close {label} terminal"));
                if state.connection == ConnectionState::Connected {
                    button.add_action(Action::Click);
                } else {
                    button.set_disabled();
                }
                if let Some((target, rect)) = layout.and_then(|layout| layout.close_tab)
                    && target == id
                {
                    button.set_bounds(bounds(rect));
                }
                close = Some((NodeId(base + 1), button));
                terminal = Some((NodeId(base + 2), label));
            }
        }
        if let Some(image) = state.image_preview_tab() {
            let base = self
                .image_tab
                .filter(|(id, _)| *id == image.id)
                .map_or_else(|| next_control_group(&mut self.serial), |(_, node)| node);
            self.image_tab = Some((image.id, base));
            let mut tab = named(Role::Tab, image.name());
            tab.set_selected(image.selected);
            tab.set_description("Image preview");
            tab.add_action(Action::Click);
            tab.add_action(Action::Focus);
            let close = NodeId(base.0 + 1);
            let mut button = named(Role::Button, "Close image preview");
            button.add_action(Action::Click);
            if let Some(rect) = layout.and_then(|layout| layout.preview_tab) {
                tab.set_bounds(bounds(rect.rect));
                button.set_bounds(bounds(rect.close));
            }
            tabs.push_child(base);
            nodes.push((base, tab));
            workspace.push_child(close);
            nodes.push((close, button));
            if image.selected {
                let content = NodeId(base.0 + 2);
                let mut node = named(Role::Image, image.name());
                if let Some(rect) = layout.and_then(|layout| layout.preview_panel(state)) {
                    node.set_bounds(bounds(rect));
                }
                workspace.push_child(content);
                nodes.push((content, node));
            }
        } else {
            self.image_tab = None;
        }
        workspace.push_child(TAB_LIST);
        nodes.push((TAB_LIST, tabs));
        if let Some(layout) = layout
            && let Some(scroll) = layout.terminal_tab_scroll
            && let Some(scope) = state.terminal_tab_scope()
        {
            let base = self
                .tab_scroll_controls
                .filter(|(previous, _)| *previous == scope)
                .map_or_else(|| next_control_group(&mut self.serial), |(_, node)| node);
            self.tab_scroll_controls = Some((scope, base));
            for (id, kind, name, enabled) in [
                (
                    base,
                    TabKind::ScrollLeft,
                    "Scroll terminal tabs left",
                    scroll.offset > 0.,
                ),
                (
                    NodeId(base.0 + 1),
                    TabKind::ScrollRight,
                    "Scroll terminal tabs right",
                    scroll.offset < scroll.max_offset,
                ),
            ] {
                let mut button = named(Role::Button, name);
                if let Some(tab) = layout.named_tabs.iter().find(|tab| tab.kind == kind) {
                    button.set_bounds(bounds(tab.rect));
                }
                if enabled {
                    button.add_action(Action::Click);
                } else {
                    button.set_disabled();
                }
                workspace.push_child(id);
                nodes.push((id, button));
            }
        } else {
            self.tab_scroll_controls = None;
        }
        if let Some((id, button)) = close {
            workspace.push_child(id);
            nodes.push((id, button));
        }
        terminal
    }

    pub(super) fn image_tab_focus(&self, state: &AppState) -> Option<NodeId> {
        self.image_tab
            .filter(|_| state.image_preview_selected())
            .map(|(_, node)| node)
    }

    fn append_terminal_tools(
        &mut self,
        state: &AppState,
        ws: &WorkspaceView,
        parent: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        layout: Option<&WorkspaceLayout>,
    ) {
        let Some((pane, layout)) = state
            .focused_pane_id()
            .zip(layout)
            .filter(|(_, layout)| !layout.terminal_tools.is_empty())
        else {
            self.terminal_tools = None;
            return;
        };
        let base = self
            .terminal_tools
            .filter(|(workspace, previous, _)| *workspace == ws.id && *previous == pane)
            .map_or_else(|| next_control_group(&mut self.serial), |(_, _, id)| id);
        self.terminal_tools = Some((ws.id, pane, base));
        for &(tool, rect) in &layout.terminal_tools {
            let id = NodeId(base.0 + tool as u64);
            let mut button = named(Role::Button, tool.label());
            button.set_bounds(bounds(rect));
            if state.terminal_tool_enabled(tool) {
                button.add_action(Action::Click);
            } else {
                button.set_disabled();
            }
            parent.push_child(id);
            nodes.push((id, button));
        }
    }

    pub(crate) fn action_with_layout(
        &self,
        state: &AppState,
        request: &ActionRequest,
        live_layout: impl FnOnce() -> Option<WorkspaceLayout>,
    ) -> Option<HitTarget> {
        if request.target_tree == TreeId::ROOT
            && request.target_node == TAB_LIST
            && overlay(state).is_none()
        {
            let scroll = live_layout()?.terminal_tab_scroll?;
            return match request.action {
                Action::ScrollLeft if scroll.offset > 0. => Some(HitTarget::ScrollTerminalTabsLeft),
                Action::ScrollRight if scroll.offset < scroll.max_offset => {
                    Some(HitTarget::ScrollTerminalTabsRight)
                }
                _ => None,
            };
        }
        let target = self.action(state, request)?;
        let visible = match target {
            HitTarget::ScrollTerminalTabsLeft | HitTarget::ScrollTerminalTabsRight => live_layout()
                .and_then(|layout| layout.terminal_tab_scroll)
                .is_some_and(|scroll| {
                    if target == HitTarget::ScrollTerminalTabsLeft {
                        scroll.offset > 0.
                    } else {
                        scroll.offset < scroll.max_offset
                    }
                }),
            HitTarget::WidgetElementAction { widget, element } => {
                live_layout().is_some_and(|layout| {
                    layout
                        .widget_row(Some(widget))
                        .and_then(|row| row.cells.get(element))
                        .is_some_and(|cell| cell.kind == WidgetFooterCellKind::Button)
                })
            }
            HitTarget::WidgetDetails(widget) => live_layout()
                .and_then(|layout| layout.widget_details_rect(widget))
                .is_some(),
            HitTarget::CustomWidget(widget) => live_layout().is_some_and(|layout| {
                layout
                    .widget_buttons
                    .iter()
                    .any(|(index, _)| *index == widget)
            }),
            HitTarget::PaneHeaderAction(PaneRole::Agent) => live_layout()
                .as_ref()
                .and_then(agent_header_bounds)
                .is_some(),
            HitTarget::TerminalTool(tool) => live_layout().is_some_and(|layout| {
                layout
                    .terminal_tools
                    .iter()
                    .any(|(visible, _)| *visible == tool)
            }),
            _ => true,
        };
        visible.then_some(target)
    }

    pub(crate) fn action(&self, state: &AppState, request: &ActionRequest) -> Option<HitTarget> {
        if request.target_tree != TreeId::ROOT || overlay(state).is_some() {
            return None;
        }
        if request.action == Action::Click
            && let Some((scope, base)) = self.tab_scroll_controls
            && state.terminal_tab_scope() == Some(scope)
        {
            if request.target_node == base {
                return Some(HitTarget::ScrollTerminalTabsLeft);
            }
            if request.target_node == NodeId(base.0 + 1) {
                return Some(HitTarget::ScrollTerminalTabsRight);
            }
        }
        if let Some((id, base)) = self.image_tab
            && state.image_preview_tab().is_some_and(|tab| tab.id == id)
            && !daedalus_ui::agent_board::is_visible(state)
        {
            if request.target_node == base
                && matches!(request.action, Action::Click | Action::Focus)
            {
                return Some(HitTarget::SelectImageTab);
            }
            if request.target_node == NodeId(base.0 + 1) && request.action == Action::Click {
                return Some(HitTarget::CloseImageTab);
            }
        }
        if request.action == Action::Click
            && let Some((workspace, pane, base)) = self.terminal_tools
            && state.active_workspace_id == Some(workspace)
            && state.focused_pane_id() == Some(pane)
            && !daedalus_ui::agent_board::is_visible(state)
            && let Some(tool) = [
                TerminalTool::Find,
                TerminalTool::Older,
                TerminalTool::Live,
                TerminalTool::Actions,
                TerminalTool::TakeSize,
            ]
            .into_iter()
            .find(|&tool| {
                request.target_node == NodeId(base.0 + tool as u64)
                    && state.terminal_tool_enabled(tool)
            })
        {
            return Some(HitTarget::TerminalTool(tool));
        }
        if request.action == Action::Click
            && self.add_agent.is_some_and(|(workspace, agent, node)| {
                state.active_workspace_id == Some(workspace)
                    && state.pane_id_for_role(PaneRole::Agent) == agent
                    && request.target_node == node
            })
            && !daedalus_ui::agent_board::is_visible(state)
        {
            return Some(HitTarget::PaneHeaderAction(PaneRole::Agent));
        }
        if request.action == Action::Click
            && self.more_widgets.is_some_and(|(workspace, node)| {
                state.active_workspace_id == Some(workspace) && request.target_node == node
            })
        {
            return Some(HitTarget::CustomWidget(None));
        }
        if request.action == Action::Click
            && let Some(target) = self.widget_element_action(state, request.target_node)
        {
            return Some(target);
        }
        if request.action == Action::Click
            && let Some((workspace, stored)) = &state.workbench
            && Some(*workspace) == state.active_workspace_id
        {
            for (index, widget) in stored.document.widgets.iter().enumerate() {
                if widget.pinned
                    && let Some(node) = self.widgets.get(&(*workspace, widget.id.clone()))
                {
                    if *node == request.target_node {
                        let blocked = state.widget_footer_action_pending(index, None);
                        return (!blocked).then_some(HitTarget::CustomWidget(Some(index)));
                    }
                    if NodeId(node.0 + 2) == request.target_node {
                        return Some(HitTarget::WidgetDetails(index));
                    }
                }
            }
        }
        if state
            .pane_id_for_role(daedalus_proto::PaneRole::Runner)
            .and_then(|id| self.panes.get(&id))
            .is_some_and(|base| request.target_node == NodeId(base + 4))
            && request.action == Action::Click
            && state.zoomed
            && state.focused_role == daedalus_proto::PaneRole::Agent
            && state.widget_diagnostic().is_some()
        {
            return Some(HitTarget::Widget(daedalus_proto::PaneRole::Runner));
        }
        let ws = state.active_workspace()?;
        ws.panes.iter().copied().find_map(|pane| {
            let base = *self.panes.get(&pane)?;
            if request.target_node == NodeId(base)
                && matches!(request.action, Action::Click | Action::Focus)
            {
                Some(HitTarget::SelectSession(pane))
            } else if request.target_node == NodeId(base + 1)
                && request.action == Action::Click
                && state.connection == ConnectionState::Connected
                && !state.image_preview_selected()
                && state.focused_pane_id() == Some(pane)
            {
                Some(HitTarget::CloseSession(pane))
            } else {
                None
            }
        })
    }
}

fn agent_header_bounds(layout: &WorkspaceLayout) -> Option<Rect> {
    layout.pane(PaneRole::Agent)?.action_pill
}

pub(super) fn widget_cell_node(rect: Rect, text: &str, kind: WidgetFooterCellKind) -> Node {
    let mut node = match kind {
        WidgetFooterCellKind::Text
        | WidgetFooterCellKind::Counter
        | WidgetFooterCellKind::Progress { value: None, .. } => {
            let mut label = Node::new(Role::Label);
            label.set_value(text);
            label
        }
        WidgetFooterCellKind::Status(_) => named(Role::Status, text),
        WidgetFooterCellKind::Progress {
            value: Some(value),
            max,
        } => {
            let mut progress = named(Role::ProgressIndicator, text);
            let max = max as f64;
            progress.set_numeric_value(value.clamp(0., max));
            progress.set_min_numeric_value(0.);
            progress.set_max_numeric_value(max);
            progress
        }
        WidgetFooterCellKind::Button => {
            let mut button = named(Role::Button, text);
            button.add_action(Action::Click);
            button
        }
    };
    node.set_bounds(bounds(rect));
    node
}
