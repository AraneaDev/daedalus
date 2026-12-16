use std::collections::HashMap;
use std::path::Path;
use unicode_segmentation::UnicodeSegmentation;

use super::cargo_controls::CargoControls;
use super::choice_dialogs::{ChoiceControls, FailureRecipientControls};
use super::modal_ids::ModalIds;
use super::widget_footer::WidgetFooterControls;
use super::{bounds, named, next_control_group, workspace_controls::WorkspaceControls};
use accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use daedalus_ui::layout::footer::WidgetFooterCellKind;
use daedalus_ui::layout::{HitTarget, Rect, TabKind, TerminalTool, WorkspaceLayout};
use daedalus_ui::state::{AppState, ConnectionState, TerminalTabScope, WorkspaceView};

const TAB_LIST: NodeId = NodeId(18);

/// Platform requests can arrive after a pane closes. Allocate IDs once and never recycle them.
#[derive(Default)]
pub(crate) struct TerminalControls {
    serial: u64,
    pub(super) cargo_controls: CargoControls,
    pub(super) modal_ids: ModalIds,
    sidebar: WorkspaceControls,
    add_agent: Option<(WorkspaceId, Option<PaneId>, NodeId)>,
    terminal_tools: Option<(WorkspaceId, PaneId, NodeId)>,
    tab_scroll_controls: Option<(TerminalTabScope, NodeId)>,
    image_tab: Option<(uuid::Uuid, NodeId)>,
    panes: HashMap<PaneId, u64>,
    terminal_text_runs: Option<(NodeId, Vec<NodeId>)>,
    widget_footer: WidgetFooterControls,
    choices: ChoiceControls,
    failure_recipients: FailureRecipientControls,
    pub(super) recap: super::recap::RecapControls,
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
    /// Retire the painted controls but never recycle their platform IDs
    /// while this window is alive.
    pub(crate) fn retire_for_switch(&mut self) -> Self {
        let serial = std::mem::take(self).serial;
        Self {
            serial,
            ..Default::default()
        }
    }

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
        self.cargo_controls
            .append_cargo(state, workspace, nodes, geometry, &mut self.serial);
    }

    pub(super) fn register_release_notes(&mut self, session: uuid::Uuid) -> NodeId {
        self.modal_ids
            .register_release_notes(session, &mut self.serial)
    }

    pub(super) fn register_local_prompt(&mut self, approval: uuid::Uuid) -> NodeId {
        self.modal_ids
            .register_local_prompt(approval, &mut self.serial)
    }

    pub(super) fn register_close_modal(&mut self, session: u64) -> NodeId {
        self.modal_ids
            .register_close_modal(session, &mut self.serial)
    }

    pub(super) fn register_terminal_close(&mut self, session: u64) -> NodeId {
        self.modal_ids
            .register_terminal_close(session, &mut self.serial)
    }

    pub(super) fn register_stop_workspace(&mut self, session: u64) -> NodeId {
        self.modal_ids
            .register_stop_workspace(session, &mut self.serial)
    }

    pub(super) fn register_dividers(
        &mut self,
        workspace: WorkspaceId,
        keys: Vec<daedalus_ui::layout::Divider>,
    ) -> NodeId {
        self.modal_ids
            .register_dividers(workspace, keys, &mut self.serial)
    }

    pub(super) fn register_worktree(&mut self, session: u64, path: &Path) -> NodeId {
        self.modal_ids
            .register_worktree(session, path, &mut self.serial)
    }

    pub(super) fn register_search(&mut self, session: u64) -> NodeId {
        self.modal_ids.register_search(session, &mut self.serial)
    }

    pub(super) fn append_widgets(
        &mut self,
        state: &AppState,
        root: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        layout: Option<&WorkspaceLayout>,
    ) {
        self.widget_footer
            .append_widgets(state, root, nodes, layout, &mut self.serial);
    }

    pub(crate) fn retire_widget_cells(&mut self) {
        self.widget_footer.retire_widget_cells();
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
        self.widget_footer.output_opener_focus_node(state, target)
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
        self.cargo_controls
            .append_run_tests(state, root, nodes, &mut self.serial);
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
        if state.zoomed()
            && state.focused_process_role() == daedalus_proto::PaneRole::Agent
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
        for (id, label) in state.visible_terminal_tabs(ws) {
            let base = self.pane_base(id);
            let selected = Some(id) == focused;
            let mut tab = named(Role::Tab, &label);
            if let Some(pane) = state.panes.get(&id)
                && let Some(insight) = state.widget_label_for(pane.summary.role, Some(pane))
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
                && let Some(status) = pane.summary.status.process_label()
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
            if let Some(agent) = state.panes.get(&id).and_then(|pane| {
                daedalus_ui::state::inbox::InboxStatus::from_summary(&pane.summary)
            }) {
                let status = agent.description();
                let description = match tab.description() {
                    Some(text) => format!("{text}. {status}"),
                    None => status.to_owned(),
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
            && !state.has_input_overlay()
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
        if request.target_tree != TreeId::ROOT || state.has_input_overlay() {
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
            && self
                .widget_footer
                .is_more_widgets(state, request.target_node)
        {
            return Some(HitTarget::CustomWidget(None));
        }
        if request.action == Action::Click
            && let Some(target) = self
                .widget_footer
                .widget_element_action(state, request.target_node)
        {
            return Some(target);
        }
        if request.action == Action::Click
            && let Some((workspace, stored)) = &state.workbench
            && Some(*workspace) == state.active_workspace_id
        {
            for (index, widget) in stored.document.widgets.iter().enumerate() {
                if widget.pinned
                    && let Some(node) = self.widget_footer.widget_node(*workspace, &widget.id)
                {
                    if node == request.target_node {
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
            && state.zoomed()
            && state.focused_process_role() == daedalus_proto::PaneRole::Agent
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
    layout
        .pane(PaneRole::Agent)
        .filter(|p| p.process_role == PaneRole::Agent)?
        .action_pill
}
