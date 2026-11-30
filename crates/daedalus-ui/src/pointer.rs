mod dividers;
mod overlays;
mod selection;
mod terminal_mouse;

use super::{DaedalusApp, ViewportMetrics};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use daedalus_ui::agent_board::{Action, Appearance};
use daedalus_ui::input::UiAction;
use daedalus_ui::layout::footer::WidgetFooterCellKind;
use daedalus_ui::layout::{
    Divider, HitTarget, PaneSplits, Rect, WorkspaceControl, WorkspaceLayout, hit_test,
};
use daedalus_ui::selection::CellPos;
use daedalus_ui::state::{ActiveOverlay, AppState};
use std::time::Instant;

use dividers::{DividerDrag, divider_at};
use overlays::search_click;
use terminal_mouse::TerminalPress;

#[derive(Clone, Copy)]
pub(super) enum PreviewTarget {
    Button,
    Panel,
}

pub(super) fn preview_at(
    layout: &WorkspaceLayout,
    state: &AppState,
    scale: f32,
    (x, y): (f32, f32),
) -> Option<PreviewTarget> {
    if layout
        .preview_panel(state, scale)
        .is_some_and(|rect| rect.contains(x, y))
    {
        return Some(PreviewTarget::Panel);
    }
    layout
        .preview_button(state, scale)
        .filter(|rect| rect.contains(x, y))
        .map(|_| PreviewTarget::Button)
}

#[derive(Default)]
pub(super) struct PointerState {
    pub(super) position: (f32, f32),
    inside_window: bool,
    pub(super) splits: PaneSplits,
    pub(super) hovered_url: Option<String>,
    divider_drag: Option<DividerDrag>,
    drag_anchor: Option<(SelectionSurface, CellPos)>,
    last_click: Option<(Instant, SelectionSurface, u16, u16)>,
    terminal_press: Option<TerminalPress>,
    terminal_hover: Option<(PaneId, u16, u16)>,
    painted_widget_footer: Option<PaintedWidgetFooter>,
    pub(super) painted_agent_board: Option<(WorkspaceId, daedalus_ui::agent_board::BoardLayout)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SelectionSurface {
    role: PaneRole,
    pane_id: PaneId,
    history_generation: u64,
}

struct PaintedWidgetFooter {
    workspace: WorkspaceId,
    revision: u64,
    buttons: Vec<(HitTarget, Rect)>,
}

struct PointerHit {
    divider: Option<Divider>,
    target: HitTarget,
    approval: Option<Action>,
    over_board_action: bool,
    workspace_control: Option<WorkspaceControl>,
    viewport_available: bool,
}

impl PointerState {
    pub(super) fn dragging_divider(&self) -> bool {
        self.divider_drag.is_some()
    }

    pub(super) fn end_drag(&mut self) {
        self.divider_drag = None;
        self.drag_anchor = None;
    }

    pub(super) fn cancel_gestures(&mut self) {
        self.end_drag();
        self.last_click = None;
        self.terminal_press = None;
        self.terminal_hover = None;
    }
}

impl DaedalusApp {
    pub(super) fn record_painted_widget_footer(&mut self, layout: &WorkspaceLayout) {
        self.pointer.painted_widget_footer =
            self.state
                .workbench
                .as_ref()
                .and_then(|(workspace, state)| {
                    if self.state.active_workspace_id != Some(*workspace)
                    || matches!(self.state.active_overlay(), Some(overlay) if overlay != ActiveOverlay::Search)
                    {
                        return None;
                    }
                    let buttons = layout
                        .widget_rows
                        .iter()
                        .flat_map(|row| {
                            row.cells
                                .iter()
                                .enumerate()
                                .filter(|(_, cell)| cell.kind == WidgetFooterCellKind::Button)
                                .map(|(element, cell)| {
                                    (
                                        HitTarget::WidgetElementAction {
                                            widget: row.widget,
                                            element,
                                        },
                                        cell.bounds,
                                    )
                                })
                        })
                        .collect();
                    Some(PaintedWidgetFooter {
                        workspace: *workspace,
                        revision: state.revision,
                        buttons,
                    })
                });
    }

    pub(super) fn handle_left_mouse_down(&mut self) {
        if let Some(metrics) = self.viewport_metrics() {
            self.click_at(metrics);
        }
    }

    pub(super) fn click_at(&mut self, metrics: ViewportMetrics) {
        self.pointer.retire_selection_gestures(&self.state);
        if self.dispatch_overlay_click(metrics) {
            return;
        }
        if let Some(action) = self.agent_board_action_at(metrics) {
            if !matches!(action, daedalus_ui::agent_board::Action::Field(..)) {
                self.focus_agent_board(action.clone());
            }
            self.activate_agent_board(action);
        } else if !daedalus_ui::agent_board::is_visible(&self.state) {
            self.state.agent_board.focused = None;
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
        if self.handle_viewport_controls(&layout, scale_factor) {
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

        if !self.confirm_painted_widget_target(target, (x, y)) {
            self.request_redraw();
            return;
        }

        self.activate_hit_target(&layout, target);
    }

    fn confirm_painted_widget_target(&self, target: HitTarget, (x, y): (f32, f32)) -> bool {
        let painted = self
            .pointer
            .painted_widget_footer
            .as_ref()
            .and_then(|footer| {
                let (hit, _) = footer
                    .buttons
                    .iter()
                    .find(|(_, bounds)| bounds.contains(x, y))?;
                Some((footer.workspace, footer.revision, *hit))
            });
        match (painted, target) {
            (Some((id, revision, hit)), HitTarget::WidgetElementAction { .. }) => {
                hit == target
                    && self
                        .state
                        .workbench
                        .as_ref()
                        .is_some_and(|(current_id, current)| {
                            id == *current_id && revision == current.revision
                        })
            }
            (None, HitTarget::WidgetElementAction { .. }) | (Some(_), _) => false,
            _ => true,
        }
    }

    fn handle_viewport_controls(&mut self, layout: &WorkspaceLayout, scale: f32) -> bool {
        let (x, y) = self.pointer.position;
        if let Some(target) = preview_at(layout, &self.state, scale, (x, y)) {
            match target {
                PreviewTarget::Panel => {
                    self.state.image_preview = None;
                    self.state.pending_image_preview = None;
                    self.request_redraw();
                }
                PreviewTarget::Button => self.handle_ui_action(UiAction::PreviewImage),
            }
            return true;
        }
        if let Some(bar) = layout.terminal_search_bar(&self.state, scale)
            && let Some(action) = search_click(bar, x, y)
        {
            self.handle_ui_action(action);
            return true;
        }
        if self.state.active_overlay().is_none()
            && self.state.active_workspace_id.is_some()
            && let Some(drag) = divider_at(layout, x, y, scale)
        {
            self.focus_divider(Some(drag.divider));
            self.claim_visible_terminal_sizes();
            self.pointer.divider_drag = Some(drag);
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
            HitTarget::SidebarPageUp | HitTarget::SidebarPageDown => {
                if let Some(list) = &layout.sidebar_content {
                    let page = list.visible.len() as isize;
                    self.scroll_sidebar(
                        list,
                        if target == HitTarget::SidebarPageUp {
                            -page
                        } else {
                            page
                        },
                    );
                }
            }
            HitTarget::ToggleLayout => self.handle_ui_action(UiAction::ToggleZoom),
            HitTarget::ToggleSidebar => self.handle_ui_action(UiAction::ToggleSidebar),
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
            HitTarget::Widget(_) | HitTarget::CloseSession(_) | HitTarget::SelectSession(_) => {
                self.activate_session(target)
            }
            HitTarget::SessionTab(role) => self.handle_ui_action(UiAction::FocusRole(role)),
            HitTarget::RunCargo(preset) => self.handle_ui_action(UiAction::RunCargo(preset)),
            HitTarget::RunTests => self.handle_ui_action(UiAction::RunTests),
            HitTarget::OpenSessions => self.handle_ui_action(UiAction::OpenSessions),
            HitTarget::OpenCommands => self.handle_ui_action(UiAction::ToggleCommandPalette),
            HitTarget::OpenAgentBoard => self.activate_agent_board(Action::Toggle),
            HitTarget::ToggleTheme => self.handle_ui_action(UiAction::ToggleStandardTheme),
            HitTarget::CustomWidget(index) => self.activate_widget(index),
            HitTarget::WidgetElementAction { widget, element } => {
                self.activate_widget_element(widget, element)
            }
            HitTarget::WorkspaceSettings => self.open_workspace_settings(),
            HitTarget::SidebarNewWorkspace => self.create_new_workspace(),
            HitTarget::SidebarNewWorktree => self.open_worktree_modal(),
            HitTarget::PaneHeaderAction(PaneRole::Agent) => {
                self.state.focus_clicked_pane(PaneRole::Agent);
                self.open_agent_picker();
            }
            HitTarget::PaneHeaderAction(PaneRole::Runner) => {
                self.forward_runner_failure_to_agent();
            }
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
        let resized = self.pointer.divider_drag.is_some();
        let selected = self.pointer.drag_anchor.is_some();
        self.pointer.end_drag();
        if resized {
            self.save_workbench_layout();
        }
        self.release_terminal_mouse();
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
                window.set_title(title.as_deref().unwrap_or("Daedalus Workbench"));
            }
            self.pointer.hovered_url = url;
        }
    }

    pub(super) fn handle_cursor_moved(&mut self, x: f32, y: f32) {
        self.move_pointer(x, y, self.viewport_metrics());
    }

    pub(super) fn leave_pointer(&mut self) {
        self.pointer.inside_window = false;
        self.update_link_hover(None);
        self.update_approval_hover(None);
        self.update_workspace_control_hover(None);
    }

    fn update_workspace_control_hover(&mut self, control: Option<WorkspaceControl>) {
        if self.state.hovered_workspace_control != control {
            self.state.hovered_workspace_control = control;
            self.request_redraw();
        }
    }

    fn update_approval_hover(&mut self, action: Option<Action>) {
        if self.state.agent_board.hovered_approval != action {
            self.state.agent_board.hovered_approval = action;
            self.request_redraw();
        }
    }

    fn pointer_hit(&self, layout: &WorkspaceLayout, metrics: ViewportMetrics) -> PointerHit {
        let (x, y) = self.pointer.position;
        let overlay = self.state.has_input_overlay();
        let divider = (!self.state.zoomed && !overlay)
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
            && preview_at(layout, &self.state, metrics.scale_factor, (x, y)).is_none();
        let board_action = layout
            .agent_board
            .as_ref()
            .filter(|_| viewport_available)
            .and_then(|board| {
                board
                    .items
                    .iter()
                    .find(|item| item.action.is_some() && item.rect.contains(x, y))
            });
        let approval = board_action
            .filter(|item| item.appearance == Appearance::Approval)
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
        PointerHit {
            divider,
            target,
            approval,
            over_board_action: board_action.is_some(),
            workspace_control,
            viewport_available,
        }
    }

    fn apply_pointer_feedback(&mut self, hit: PointerHit) {
        let url = if hit.viewport_available
            && let HitTarget::PaneViewport { role, col, row } = hit.target
            && let Some(pane) = self.state.pane_for_role(role)
            && let Some(daedalus_ui::links::DetectedLink::Url(url)) =
                daedalus_ui::links::browser_link_at(pane.visible_rows(), row as usize, col as usize)
        {
            Some(url)
        } else {
            None
        };
        self.update_link_hover(url);
        self.update_approval_hover(hit.approval);
        self.update_workspace_control_hover(hit.workspace_control);
        if let Some(window) = &self.window {
            use winit::window::CursorIcon;
            window.set_cursor(match hit.divider {
                Some(Divider::Column) => CursorIcon::ColResize,
                Some(_) => CursorIcon::RowResize,
                None if self.pointer.hovered_url.is_some()
                    || hit.over_board_action
                    || hit.workspace_control.is_some() =>
                {
                    CursorIcon::Pointer
                }
                None if hit.viewport_available
                    && matches!(
                        hit.target,
                        HitTarget::CustomWidget(_) | HitTarget::WidgetElementAction { .. }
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
