use super::{
    PaneRect, TerminalTool, WorkspaceLayout, footer, session_tabs, settings_button,
    sidebar_workspace_close_rect,
};
use crate::sidebar_content::{SidebarContent, SidebarRow};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};

/// Result of hit-testing a physical pixel coordinate against a `WorkspaceLayout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    TaskMenu,
    TaskTab(Option<uuid::Uuid>),
    ToggleSidebar,
    ToggleLayout,
    RunCargo(crate::assignments::CargoPreset),
    WorkspaceSettings,
    SidebarPageUp,
    SidebarPageDown,
    SidebarPanel(crate::sidebar_content::SidebarPanel),
    SidebarWorkspace(usize),
    SidebarWorkspaceClose(usize),
    SidebarFailedRun(WorkspaceId),
    SidebarNewWorkspace,
    SidebarNewWorktree,
    SidebarSharing(WorkspaceId),
    SidebarActivity(WorkspaceId),
    RunTests,
    OpenWorkspaceActions,
    OpenCommands,
    OpenTerminals,
    OpenAgentBoard,
    ToggleTheme,
    Widget(PaneRole),
    CustomWidget(Option<usize>),
    WidgetDetails(usize),
    WidgetElementAction { widget: usize, element: usize },
    SessionTab(PaneRole),
    SelectSession(PaneId),
    ScrollTerminalTabsLeft,
    ScrollTerminalTabsRight,
    CloseSession(PaneId),
    SelectImageTab,
    CloseImageTab,
    PaneHeaderAction(PaneRole),
    TerminalTool(TerminalTool),
    PaneViewport { role: PaneRole, col: u16, row: u16 },
    PaneHeader(PaneRole),
    None,
}

/// Hit-tests a physical pixel coordinate `(x, y)` against the current `WorkspaceLayout`.
pub fn hit_test(
    layout: &WorkspaceLayout,
    workspace_count: usize,
    scale_factor: f32,
    cell_w: f32,
    cell_h: f32,
    x: f32,
    y: f32,
) -> HitTarget {
    let point = (x, y);
    if let Some(tab) = layout.task_tabs.iter().find(|t| t.rect.contains(x, y)) {
        return tab.target;
    }
    if let Some(tab) = layout.preview_tab {
        if tab.close.contains(x, y) {
            return HitTarget::CloseImageTab;
        }
        if tab.rect.contains(x, y) {
            return HitTarget::SelectImageTab;
        }
    }
    if let Some(target) = footer_target(layout, scale_factor, point) {
        return target;
    }
    if let Some(toolbar) = layout.workspace_toolbar(scale_factor)
        && let Some((control, _)) = toolbar
            .controls
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
    {
        return control.hit_target();
    }
    let fallback = layout
        .sidebar
        .filter(|_| layout.sidebar_content.is_none())
        .map(|rect| {
            SidebarContent::plain(workspace_count, rect, layout.sidebar_first, scale_factor)
        });
    let list = layout.sidebar_content.as_deref().or(fallback.as_ref());
    if let Some(target) = workbench_controls_target(layout, list, scale_factor, point) {
        return target;
    }
    if layout.sidebar.is_some_and(|sidebar| sidebar.contains(x, y)) {
        return sidebar_target(
            layout,
            list.expect("visible sidebar has content"),
            scale_factor,
            point,
        );
    }

    layout
        .panes
        .iter()
        .find_map(|pane| {
            pane_target(
                layout,
                pane,
                workspace_count > 0,
                scale_factor,
                (cell_w, cell_h),
                point,
            )
        })
        .unwrap_or(HitTarget::None)
}

fn footer_target(
    layout: &WorkspaceLayout,
    scale_factor: f32,
    (x, y): (f32, f32),
) -> Option<HitTarget> {
    for row in &layout.widget_rows {
        if let Some(element) = row.cells.iter().position(|cell| {
            matches!(cell.kind, footer::WidgetFooterCellKind::Button) && cell.bounds.contains(x, y)
        }) {
            return Some(HitTarget::WidgetElementAction {
                widget: row.widget,
                element,
            });
        }
    }
    if let Some((widget, _)) = layout
        .widget_details
        .iter()
        .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::WidgetDetails(*widget));
    }
    if let Some((index, _)) = layout
        .widget_buttons
        .iter()
        .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::CustomWidget(*index));
    }
    if let Some((preset, _)) = layout
        .cargo_buttons(scale_factor)
        .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::RunCargo(preset));
    }
    if let Some((role, _)) = layout.insight_rows.iter().find(|(_, r)| r.contains(x, y)) {
        return Some(HitTarget::Widget(*role));
    }
    None
}

fn workbench_controls_target(
    layout: &WorkspaceLayout,
    list: Option<&SidebarContent>,
    scale_factor: f32,
    (x, y): (f32, f32),
) -> Option<HitTarget> {
    if let Some((up, down)) = list.and_then(|list| list.arrows) {
        if up.contains(x, y) {
            return Some(HitTarget::SidebarPageUp);
        }
        if down.contains(x, y) {
            return Some(HitTarget::SidebarPageDown);
        }
    }
    if layout
        .layout_button
        .is_some_and(|button| button.contains(x, y))
    {
        return Some(HitTarget::ToggleLayout);
    }
    if layout
        .launch_button
        .is_some_and(|button| button.contains(x, y))
    {
        return Some(HitTarget::OpenWorkspaceActions);
    }
    if layout
        .run_tests_button
        .is_some_and(|button| button.contains(x, y))
    {
        return Some(HitTarget::RunTests);
    }
    if layout.workspace_toolbar(scale_factor).is_none()
        && layout.sidebar_toggle.is_some_and(|rect| {
            settings_button(rect, list.and_then(|l| l.arrows), scale_factor).contains(x, y)
        })
    {
        return Some(HitTarget::WorkspaceSettings);
    }
    if layout
        .sidebar_toggle
        .is_some_and(|rect| rect.contains(x, y))
    {
        return Some(HitTarget::ToggleSidebar);
    }
    None
}

fn sidebar_target(
    layout: &WorkspaceLayout,
    list: &SidebarContent,
    scale_factor: f32,
    (x, y): (f32, f32),
) -> HitTarget {
    if let Some(&(workspace, _)) = layout
        .failed_run_buttons
        .iter()
        .find(|(_, rect)| rect.contains(x, y))
    {
        return HitTarget::SidebarFailedRun(workspace);
    }
    for (row, rect) in list.rows[list.visible.clone()].iter().zip(&list.rects) {
        if !list.viewport.contains(x, y) {
            break;
        }
        if let SidebarRow::Disclosure(panel, _) = row
            && rect.contains(x, y)
        {
            return HitTarget::SidebarPanel(*panel);
        }
        if let SidebarRow::Workspace(i) = row
            && rect.contains(x, y)
        {
            if sidebar_workspace_close_rect(*rect, scale_factor).contains(x, y) {
                return HitTarget::SidebarWorkspaceClose(*i);
            }
            return HitTarget::SidebarWorkspace(*i);
        }
    }
    if list.new_workspace.contains(x, y) {
        return HitTarget::SidebarNewWorkspace;
    }
    if list.new_worktree.contains(x, y) {
        return HitTarget::SidebarNewWorktree;
    }
    if let Some((workspace, rect)) = layout.sidebar_sharing
        && rect.contains(x, y)
    {
        return HitTarget::SidebarSharing(workspace);
    }
    if let Some((workspace, rect)) = layout.sidebar_activity
        && rect.contains(x, y)
    {
        return HitTarget::SidebarActivity(workspace);
    }
    HitTarget::None
}

fn pane_target(
    layout: &WorkspaceLayout,
    pane: &PaneRect,
    has_workspace: bool,
    scale_factor: f32,
    (cell_w, cell_h): (f32, f32),
    (x, y): (f32, f32),
) -> Option<HitTarget> {
    if !has_workspace && pane.header.contains(x, y) {
        return Some(HitTarget::None);
    }
    if let Some(pill) = pane.action_pill
        && pill.contains(x, y)
    {
        return Some(HitTarget::PaneHeaderAction(pane.role));
    }
    if let Some((tool, _)) = layout
        .terminal_tools
        .iter()
        .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::TerminalTool(*tool));
    }
    if let Some(target) = layout.terminal_tab_target(x, y) {
        return Some(target);
    }
    if layout.named_tabs.is_empty()
        && layout.panes.len() == 1
        && let Some((role, _)) = session_tabs(pane, scale_factor)
            .into_iter()
            .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::SessionTab(role));
    }
    if pane.header.contains(x, y) {
        return Some(HitTarget::PaneHeader(pane.role));
    }
    pane.viewport
        .contains(x, y)
        .then(|| HitTarget::PaneViewport {
            role: pane.role,
            col: viewport_cell(x - pane.viewport.x, cell_w, pane.cols),
            row: viewport_cell(y - pane.viewport.y, cell_h, pane.rows),
        })
}

fn viewport_cell(offset: f32, size: f32, count: u16) -> u16 {
    if size > 0.0 {
        ((offset / size).floor().max(0.0) as u16).min(count.saturating_sub(1))
    } else {
        0
    }
}
