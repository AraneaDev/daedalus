mod dividers;
mod ordering;
mod overlays;
mod painted;
mod scrollbars;
mod selection;
mod terminal_mouse;
mod wheel;

use super::agent_coordination::BoardScrollRegion;
use super::{DaedalusApp, ViewportMetrics};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use daedalus_ui::agent_board::Action;
use daedalus_ui::input::UiAction;
use daedalus_ui::layout::overlays::{search_control_rect, search_query_rect};
use daedalus_ui::layout::{
    Divider, HitTarget, PaneSplits, WorkspaceControl, WorkspaceLayout, hit_test,
};
use daedalus_ui::selection::CellPos;
use daedalus_ui::state::{ActiveOverlay, AppState, SearchControl, TerminalTabScope};
use std::time::Instant;

use dividers::{DividerDrag, divider_at};
use overlays::search_click;
use painted::{
    PaintedSettingsControls, PaintedSetupControls, PaintedTerminalTabs, PaintedWidgetFooter,
};
use terminal_mouse::TerminalPress;
pub(super) use wheel::WheelScroll;

pub(super) fn preview_at(layout: &WorkspaceLayout, state: &AppState, (x, y): (f32, f32)) -> bool {
    layout
        .preview_panel(state)
        .is_some_and(|rect| rect.contains(x, y))
}

#[derive(Default)]
pub(super) struct PointerState {
    pub(super) position: (f32, f32),
    inside_window: bool,
    pub(super) splits: PaneSplits,
    pub(super) hovered_url: Option<String>,
    order_drag: Option<ordering::OrderDrag>,
    divider_drag: Option<DividerDrag>,
    board_scroll_drag: Option<(BoardScrollRegion, f32)>,
    settings_scroll_drag: Option<(u64, f32)>,
    setup_scroll_drag: Option<(u64, f32)>,
    recent_scroll_drag: Option<(u64, f32)>,
    worktree_scroll_drag: Option<(u64, f32)>,
    sidebar_scroll_drag: Option<(Option<WorkspaceId>, f32)>,
    terminal_tab_scroll_drag: Option<(TerminalTabScope, f32)>,
    drag_anchor: Option<(SelectionSurface, CellPos)>,
    last_click: Option<(Instant, SelectionSurface, u16, u16)>,
    terminal_press: Option<TerminalPress>,
    /// A terminal press that may become a selection claims the terminal size only
    /// on release, and only when it selected nothing: a claim resizes the terminal,
    /// and a resize clears the selection the press was making.
    size_claim_on_release: Option<PaneId>,
    terminal_hover: Option<(PaneId, u16, u16)>,
    painted_widget_footer: Option<PaintedWidgetFooter>,
    painted_terminal_tabs: Option<PaintedTerminalTabs>,
    painted_settings_controls: Option<PaintedSettingsControls>,
    painted_setup_controls: Option<PaintedSetupControls>,
    pub(super) painted_alert: Option<(
        daedalus_ui::layout::Rect,
        daedalus_ui::state::inbox::InboxPane,
    )>,
    pub(super) painted_machines:
        Vec<(daedalus_ui::layout::Rect, daedalus_ui::machines::RailTarget)>,
    pub(super) awaiting_paint: bool,
    pub(super) painted_rail: Vec<(
        daedalus_ui::layout::Rect,
        daedalus_ui::state::inbox::InboxPane,
        bool,
    )>,
    pub(super) painted_inbox: Vec<(daedalus_ui::layout::Rect, uuid::Uuid)>,
    pub(super) painted_agent_board: Option<(WorkspaceId, daedalus_ui::agent_board::BoardLayout)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SelectionSurface {
    role: PaneRole,
    pane_id: PaneId,
    history_generation: u64,
}

struct PointerHit {
    divider: Option<Divider>,
    target: HitTarget,
    board_hover: Option<Action>,
    over_board_action: bool,
    over_alert: bool,
    find_control: Option<SearchControl>,
    workspace_control: Option<WorkspaceControl>,
    viewport_available: bool,
}

impl PointerState {
    pub(super) fn dragging_divider(&self) -> bool {
        self.divider_drag.is_some()
    }

    pub(super) fn cancel_order_drag(&mut self) -> bool {
        self.order_drag.take().is_some()
    }

    pub(super) fn end_drag(&mut self) {
        self.order_drag = None;
        self.divider_drag = None;
        self.drag_anchor = None;
        self.settings_scroll_drag = None;
        self.setup_scroll_drag = None;
        self.recent_scroll_drag = None;
        self.worktree_scroll_drag = None;
        self.sidebar_scroll_drag = None;
        self.terminal_tab_scroll_drag = None;
    }

    pub(super) fn cancel_gestures(&mut self) {
        self.end_drag();
        self.last_click = None;
        self.terminal_press = None;
        self.terminal_hover = None;
    }
}

impl DaedalusApp {
    pub(super) fn handle_left_mouse_down(&mut self) {
        if let Some(metrics) = self.viewport_metrics() {
            self.click_at(metrics);
        }
    }

    pub(super) fn click_at(&mut self, metrics: ViewportMetrics) {
        if self.pointer.awaiting_paint || self.pointer.terminal_press.is_some() {
            return;
        }
        self.pointer.retire_selection_gestures(&self.state);
        if self.drag_settings_scrollbar(metrics, None)
            || self.drag_setup_scrollbar(metrics, None)
            || self.drag_recent_scrollbar(metrics, None)
            || self.drag_worktree_scrollbar(metrics, None)
            || self.dispatch_overlay_click(metrics)
        {
            return;
        }
        let (x, y) = self.pointer.position;
        if let Some((rect, target)) = &self.pointer.painted_alert
            && rect.contains(x, y)
        {
            let target = target.clone();
            if self.state.toast.inbox_target.as_ref() == Some(&target)
                && self.layout_for(metrics).banner == Some(*rect)
            {
                self.open_inbox_terminal(&target);
            }
            return;
        }
        // Resolve the row that was visible, even if an inactive session has
        // since replaced or reordered its workspaces.
        if let Some(&(_, target)) = self
            .pointer
            .painted_machines
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
        {
            self.choose_machine(
                target.machine,
                Some(target.connection),
                target.workspace,
                None,
            );
            return;
        }
        if let Some((_, target, toggle)) = self
            .pointer
            .painted_rail
            .iter()
            .find(|(rect, ..)| rect.contains(x, y))
            .cloned()
        {
            if toggle {
                if self.state.current_inbox_pane(&target) {
                    self.state.inbox.toggle_team(target.workspace, target.pane);
                    self.request_redraw();
                }
            } else if !self.open_inbox_terminal(&target) {
                self.show_toast("Agent is no longer available.", true);
            }
            return;
        }
        if self.state.focused_output_opener.take().is_some() {
            self.request_redraw();
        }
        if self.drag_board_scrollbar(metrics, None) {
            return;
        }
        if let Some(action) = self.agent_board_action_at(metrics) {
            if !matches!(action, daedalus_ui::agent_board::Action::Field(..)) {
                self.focus_agent_board(action.clone());
            }
            self.activate_agent_board(action);
        } else {
            if !daedalus_ui::agent_board::is_visible(&self.state) {
                self.state.agent_board.focused = None;
            }
            self.handle_viewport_click(metrics);
        }
    }

    fn handle_viewport_click(&mut self, metrics: ViewportMetrics) {
        let ViewportMetrics {
            scale_factor,
            cell: (cell_w, cell_h),
            ..
        } = metrics;
        let (x, y) = self.pointer.position;
        let layout = self.layout_for(metrics);
        if self.drag_terminal_tab_scrollbar(&layout, None)
            || self.drag_sidebar_scrollbar(&layout, scale_factor, None)
            || self.handle_viewport_controls(&layout, scale_factor)
        {
            return;
        }
        let target = hit_test(
            &layout,
            self.state.workspaces.len(),
            scale_factor,
            cell_w,
            cell_h,
            x,
            y,
        );

        if !self.confirm_painted_widget_target(target, (x, y))
            || !self.confirm_painted_terminal_tab(&layout, target, (x, y))
        {
            self.request_redraw();
            return;
        }

        if !self.begin_order_drag(target, metrics) {
            self.activate_hit_target(&layout, target);
        }
    }

    fn handle_viewport_controls(&mut self, layout: &WorkspaceLayout, scale: f32) -> bool {
        let (x, y) = self.pointer.position;
        if preview_at(layout, &self.state, (x, y)) {
            return true;
        }
        if let Some(bar) = layout.terminal_search_bar(&self.state, scale) {
            let query = search_query_rect(bar);
            if query.contains(x, y) {
                if let Some(search) = self.state.search.as_mut() {
                    if let Some(index) = self
                        .renderer
                        .as_ref()
                        .and_then(|renderer| renderer.find_query_index_at(query, search, x))
                    {
                        search.place_cursor(index, self.modifiers.shift_key());
                    }
                    search.focus_control(SearchControl::Query);
                    self.request_redraw();
                }
                return true;
            }
            if let Some(action) = search_click(bar, x, y) {
                self.handle_ui_action(action);
                return true;
            }
        }
        if self.state.active_overlay().is_none()
            && let Some(workspace) = self.state.active_workspace_id
            && let Some(handle) = divider_at(layout, x, y, scale)
        {
            self.focus_divider(Some(handle.divider));
            self.begin_divider(handle, workspace, x, y);
            return true;
        }
        self.focus_recap(None);
        if let Some(row) = self
            .renderer
            .as_ref()
            .into_iter()
            .flat_map(|r| r.recap_targets(self.state.active_workspace_id))
            .find_map(|(rect, row)| rect.contains(x, y).then(|| row.clone()))
            && self.activate_recap(row)
        {
            return true;
        }
        false
    }

    fn activate_hit_target(&mut self, layout: &WorkspaceLayout, target: HitTarget) {
        match target {
            HitTarget::ScrollTerminalTabsLeft | HitTarget::ScrollTerminalTabsRight => {
                if let Some(scroll) = layout.terminal_tab_scroll {
                    self.step_terminal_tabs(scroll, target == HitTarget::ScrollTerminalTabsRight);
                }
            }
            HitTarget::SidebarPageUp | HitTarget::SidebarPageDown => {
                if let Some(list) = &layout.sidebar_content {
                    let direction = if target == HitTarget::SidebarPageUp {
                        -1.
                    } else {
                        1.
                    };
                    self.scroll_sidebar(list, list.scroll_offset + direction * list.page_height());
                }
            }
            HitTarget::TaskMenu => self.open_tasks(),
            HitTarget::TaskTab(task) => self.choose_task(task),
            HitTarget::ToggleLayout => self.handle_ui_action(UiAction::ToggleZoom),
            HitTarget::ToggleSidebar => self.handle_ui_action(UiAction::ToggleSidebar),
            HitTarget::SidebarPanel(panel) => {
                self.handle_ui_action(UiAction::ToggleSidebarPanel(panel))
            }
            HitTarget::SidebarFailedRun(workspace) => {
                self.handle_ui_action(UiAction::OpenFailedRun(workspace));
            }
            HitTarget::SidebarWorkspace(idx) => {
                if let Some(id) = self.state.workspaces.get(idx).map(|workspace| workspace.id) {
                    self.activate_workspace(id);
                }
            }
            HitTarget::SidebarWorkspaceClose(idx) => {
                if let Some(ws_id) = self.state.workspaces.get(idx).map(|ws| ws.id) {
                    self.handle_ui_action(UiAction::CloseWorkspaceFromSidebar(ws_id));
                }
            }
            HitTarget::Widget(_)
            | HitTarget::CloseSession(_)
            | HitTarget::SelectSession(_)
            | HitTarget::SelectImageTab
            | HitTarget::CloseImageTab => self.activate_session(target),
            HitTarget::SessionTab(role) => self.handle_ui_action(UiAction::FocusRole(role)),
            HitTarget::RunCargo(preset) => self.handle_ui_action(UiAction::RunCargo(preset)),
            HitTarget::RunTests => self.handle_ui_action(UiAction::RunTests),
            HitTarget::OpenWorkspaceActions => {
                self.handle_ui_action(UiAction::OpenWorkspaceActions)
            }
            HitTarget::OpenCommands => self.handle_ui_action(UiAction::ToggleCommandPalette),
            HitTarget::OpenTerminals if layout.agent_board.is_some() => {
                self.activate_agent_board(Action::Toggle);
            }
            HitTarget::OpenAgentBoard if layout.agent_board.is_none() => {
                self.activate_agent_board(Action::Toggle);
            }
            HitTarget::OpenTerminals | HitTarget::OpenAgentBoard => {}
            HitTarget::ToggleTheme => self.handle_ui_action(UiAction::ToggleStandardTheme),
            HitTarget::CustomWidget(index) => self.activate_widget(index),
            HitTarget::WidgetDetails(widget) => self.open_widget_details(Some(widget)),
            HitTarget::WidgetElementAction { widget, element } => {
                self.activate_widget_element(widget, element)
            }
            HitTarget::WorkspaceSettings => self.open_workspace_settings(),
            HitTarget::SidebarNewWorkspace => self.create_new_workspace(),
            HitTarget::SidebarNewWorktree => self.open_worktree_modal(),
            HitTarget::SidebarSharing(workspace) => self.open_workspace_sharing(workspace),
            HitTarget::SidebarActivity(workspace) => self.open_workspace_activity(workspace),
            HitTarget::TerminalTool(_) => self.activate_session(target),
            HitTarget::PaneHeaderAction(position)
                if layout
                    .pane(position)
                    .is_some_and(|rect| rect.process_role == PaneRole::Runner) =>
            {
                self.state.focus_clicked_pane(position);
                self.forward_runner_failure_to_agent();
            }
            HitTarget::PaneHeaderAction(PaneRole::Agent) => self.activate_session(target),
            HitTarget::PaneHeaderAction(role) | HitTarget::PaneHeader(role) => {
                self.state.focus_clicked_pane(role);
                self.claim_focused_terminal_size();
                self.request_redraw();
            }
            HitTarget::PaneViewport { role, col, row } => {
                if let Some(rect) = layout.pane(role) {
                    self.handle_terminal_press(role, col, row, rect.rows);
                }
            }
            HitTarget::None => {}
        }
    }

    pub(super) fn handle_left_mouse_up(&mut self) {
        self.pointer.board_scroll_drag = None;
        self.finish_order_drag();
        self.finish_task_drag();
        let resized = self
            .pointer
            .divider_drag
            .is_some_and(|drag| self.state.active_workspace_id == Some(drag.workspace));
        if !resized {
            self.cancel_divider_drag();
        }
        let selected = self.pointer.drag_anchor.is_some();
        self.pointer.end_drag();
        if let Some(pane_id) = self.pointer.size_claim_on_release.take()
            && self.state.focused_pane_id() == Some(pane_id)
            && self
                .state
                .panes
                .get(&pane_id)
                .is_some_and(|pane| pane.selection.is_none())
        {
            self.claim_focused_terminal_size();
        }
        if resized {
            self.save_workbench_layout();
        }
        self.release_terminal_mouse(terminal_mouse::TerminalButton::Left);
        if resized || selected {
            self.request_redraw();
        }
    }

    pub(super) fn update_link_hover(&mut self, url: Option<String>) {
        if self.pointer.hovered_url != url {
            if let Some(window) = &self.window {
                let title = url
                    .as_ref()
                    .map(|url| format!("Daedalus Workbench — {url}"));
                self.displayed_title.clear();
                window.set_title(&title.unwrap_or_else(|| self.state.window_title()));
            }
            self.pointer.hovered_url = url;
        }
    }

    pub(super) fn handle_cursor_moved(&mut self, x: f32, y: f32) {
        self.move_pointer(x, y, self.viewport_metrics());
    }

    pub(super) fn leave_pointer(&mut self) {
        self.pointer.order_drag = None;
        self.pointer.inside_window = false;
        self.update_link_hover(None);
        self.update_board_action_hover(None);
        self.update_workspace_control_hover(None);
        self.update_sidebar_action_hover(HitTarget::None);
        self.update_terminal_tool_hover(None);
        self.update_diagnostic_action_hover(None);
    }

    fn update_diagnostic_action_hover(&mut self, metrics: Option<ViewportMetrics>) {
        use daedalus_ui::settings::Control;
        let action = metrics.and_then(|metrics| {
            let dialog = &self.state.settings;
            if self.state.active_overlay() != Some(ActiveOverlay::Settings)
                || !dialog.is_diagnostics_page()
            {
                return None;
            }
            let scale = metrics.scale_factor;
            let modal =
                dialog.modal_rect(metrics.size.width as f32, metrics.size.height as f32, scale);
            let (x, y) = self.pointer.position;
            dialog
                .layout(modal, scale)
                .controls
                .into_iter()
                .find_map(|(control, rect)| {
                    (matches!(
                        control,
                        Control::DiagnosticRefresh | Control::DiagnosticCopy
                    ) && rect.contains(x, y))
                    .then_some(control)
                })
        });
        if self.state.hover.diagnostic_action != action {
            self.state.hover.diagnostic_action = action;
            self.request_redraw();
        }
    }

    fn update_terminal_tool_hover(&mut self, tool: Option<daedalus_ui::layout::TerminalTool>) {
        if self.state.hover.terminal_tool != tool {
            self.state.hover.terminal_tool = tool;
            self.request_redraw();
        }
    }

    fn update_workspace_control_hover(&mut self, control: Option<WorkspaceControl>) {
        if self.state.hover.workspace_control != control {
            self.state.hover.workspace_control = control;
            self.request_redraw();
        }
    }

    fn update_sidebar_action_hover(&mut self, target: HitTarget) {
        let sharing = matches!(target, HitTarget::SidebarSharing(_));
        let activity = matches!(target, HitTarget::SidebarActivity(_));
        if self.state.hover.sidebar_sharing != sharing
            || self.state.hover.sidebar_activity != activity
        {
            self.state.hover.sidebar_sharing = sharing;
            self.state.hover.sidebar_activity = activity;
            self.request_redraw();
        }
    }

    fn update_board_action_hover(&mut self, action: Option<Action>) {
        if self.state.agent_board.hovered_action != action {
            self.state.agent_board.hovered_action = action;
            self.request_redraw();
        }
    }

    fn pointer_hit(&self, layout: &WorkspaceLayout, metrics: ViewportMetrics) -> PointerHit {
        let (x, y) = self.pointer.position;
        let overlay = self.state.has_input_overlay();
        let over_alert = self.state.toast.inbox_target.is_some()
            && layout.banner.is_some_and(|rect| rect.contains(x, y));
        let divider = (!self.state.zoomed() && !overlay && !over_alert)
            .then(|| divider_at(layout, x, y, metrics.scale_factor))
            .flatten()
            .map(|handle| handle.divider);
        let target = hit_test(
            layout,
            self.state.workspaces.len(),
            metrics.scale_factor,
            metrics.cell.0,
            metrics.cell.1,
            x,
            y,
        );
        let viewport_available = divider.is_none()
            && !overlay
            && !over_alert
            && !preview_at(layout, &self.state, (x, y));
        let board_action = layout
            .agent_board
            .as_ref()
            .filter(|_| viewport_available)
            .and_then(|board| board.action_at(x, y));
        let board_hover = board_action
            .filter(|item| item.refresh_icon_only(metrics.scale_factor))
            .and_then(|item| item.action.clone());
        let workspace_control = layout
            .workspace_toolbar(metrics.scale_factor)
            .filter(|_| !overlay)
            .and_then(|toolbar| {
                toolbar
                    .controls
                    .into_iter()
                    .find(|(_, rect)| rect.contains(x, y))
            })
            .map(|(control, _)| control);
        let find_control = self
            .state
            .search
            .as_ref()
            .filter(|_| self.state.active_overlay() == Some(ActiveOverlay::Search))
            .and_then(|search| {
                let bar = layout.terminal_search_bar(&self.state, metrics.scale_factor)?;
                SearchControl::ORDER.into_iter().find(|&control| {
                    search.control_enabled(control)
                        && search_control_rect(bar, control).contains(x, y)
                })
            });
        PointerHit {
            divider,
            target,
            board_hover,
            over_board_action: board_action.is_some(),
            over_alert,
            find_control,
            workspace_control,
            viewport_available,
        }
    }

    fn apply_pointer_feedback(&mut self, hit: PointerHit) {
        let url = if hit.viewport_available
            && let HitTarget::PaneViewport { role, col, row } = hit.target
            && let Some(pane) = self.state.pane_at(role)
        {
            let rows = pane.visible_rows();
            match daedalus_ui::links::browser_link_at(rows, row as usize, col as usize) {
                Some(daedalus_ui::links::DetectedLink::Url(url)) => Some(url),
                _ => daedalus_ui::links::terminal_address_at(rows, row as usize, col as usize)
                    .or_else(|| {
                        daedalus_ui::links::workspace_png_at(rows, row as usize, col as usize)
                    }),
            }
        } else {
            None
        };
        self.update_link_hover(url);
        self.update_board_action_hover(hit.board_hover);
        self.update_workspace_control_hover(hit.workspace_control);
        self.update_sidebar_action_hover(if hit.viewport_available {
            hit.target
        } else {
            HitTarget::None
        });
        let terminal_tool = match hit.target {
            HitTarget::TerminalTool(tool) if hit.viewport_available => Some(tool),
            _ => None,
        };
        self.update_terminal_tool_hover(terminal_tool);
        let widget_action_pending = match hit.target {
            HitTarget::CustomWidget(Some(widget)) => {
                self.state.widget_footer_action_pending(widget, None)
            }
            HitTarget::WidgetElementAction { widget, element } => self
                .state
                .widget_footer_action_pending(widget, Some(element)),
            _ => false,
        };
        if let Some(window) = &self.window {
            use winit::window::CursorIcon;
            window.set_cursor(match hit.divider {
                Some(Divider::Column) => CursorIcon::ColResize,
                Some(_) => CursorIcon::RowResize,
                None if hit.find_control == Some(SearchControl::Query) => CursorIcon::Text,
                None if hit.find_control.is_some() => CursorIcon::Pointer,
                None if self.pointer.hovered_url.is_some()
                    || hit.over_alert
                    || hit.over_board_action
                    || hit.workspace_control.is_some()
                    || terminal_tool.is_some_and(|tool| self.state.terminal_tool_enabled(tool)) =>
                {
                    CursorIcon::Pointer
                }
                None if hit.viewport_available
                    && !widget_action_pending
                    && matches!(
                        hit.target,
                        HitTarget::CustomWidget(_)
                            | HitTarget::WidgetDetails(_)
                            | HitTarget::WidgetElementAction { .. }
                            | HitTarget::ScrollTerminalTabsLeft
                            | HitTarget::ScrollTerminalTabsRight
                            | HitTarget::SidebarFailedRun(_)
                    ) =>
                {
                    CursorIcon::Pointer
                }
                None => CursorIcon::Default,
            });
        }
    }

    pub(super) fn refresh_pointer_feedback(
        &mut self,
        layout: &WorkspaceLayout,
        metrics: ViewportMetrics,
    ) {
        if self.pointer.inside_window
            && self.pointer.drag_anchor.is_none()
            && self.pointer.divider_drag.is_none()
        {
            self.apply_pointer_feedback(self.pointer_hit(layout, metrics));
        }
    }

    pub(super) fn move_pointer(&mut self, x: f32, y: f32, metrics: Option<ViewportMetrics>) {
        self.pointer.position = (x, y);
        self.pointer.inside_window = true;
        if let Some(drag) = self.pointer.settings_scroll_drag
            && let Some(metrics) = metrics
            && self.drag_settings_scrollbar(metrics, Some(drag))
        {
            return;
        }
        self.pointer.settings_scroll_drag = None;
        if let Some(drag) = self.pointer.setup_scroll_drag
            && let Some(metrics) = metrics
            && self.drag_setup_scrollbar(metrics, Some(drag))
        {
            return;
        }
        self.pointer.setup_scroll_drag = None;
        if let Some(drag) = self.pointer.recent_scroll_drag
            && let Some(metrics) = metrics
            && self.drag_recent_scrollbar(metrics, Some(drag))
        {
            return;
        }
        self.pointer.recent_scroll_drag = None;
        if let Some(drag) = self.pointer.worktree_scroll_drag
            && let Some(metrics) = metrics
            && self.drag_worktree_scrollbar(metrics, Some(drag))
        {
            return;
        }
        self.pointer.worktree_scroll_drag = None;
        if let Some(grab) = self.pointer.board_scroll_drag
            && let Some(metrics) = metrics
            && self.drag_board_scrollbar(metrics, Some(grab))
        {
            return;
        }
        self.pointer.board_scroll_drag = None;
        if let Some((workspace, grab)) = self.pointer.sidebar_scroll_drag
            && workspace == self.state.active_workspace_id
            && let Some(metrics) = metrics
            && self.drag_sidebar_scrollbar(
                &self.layout_for(metrics),
                metrics.scale_factor,
                Some(grab),
            )
        {
            return;
        }
        self.pointer.sidebar_scroll_drag = None;
        if let Some((scope, grab)) = self.pointer.terminal_tab_scroll_drag
            && self.state.terminal_tab_scope() == Some(scope)
            && let Some(metrics) = metrics
            && self.drag_terminal_tab_scrollbar(&self.layout_for(metrics), Some(grab))
        {
            return;
        }
        self.pointer.terminal_tab_scroll_drag = None;
        self.update_diagnostic_action_hover(metrics);
        self.pointer.retire_selection_gestures(&self.state);
        if self.drag_divider(x, y) {
            return;
        }
        if self.pointer.drag_anchor.is_none()
            && let Some(metrics) = metrics
        {
            let layout = self.layout_for(metrics);
            let hit = self.pointer_hit(&layout, metrics);
            self.report_terminal_motion(hit.viewport_available.then_some(hit.target));
            self.apply_pointer_feedback(hit);
        }

        if self.pointer.drag_anchor.is_some()
            && let Some(metrics) = metrics
        {
            self.drag_selection(metrics);
        }
    }
}
