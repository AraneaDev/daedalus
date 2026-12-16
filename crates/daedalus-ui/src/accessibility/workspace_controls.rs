use super::{bounds, named, next_control_group};
use accesskit::{Action, Node, NodeId, Role};
use daedalus_proto::WorkspaceId;
use daedalus_ui::input::UiAction;
use daedalus_ui::layout::{Rect, WorkspaceLayout, sidebar_workspace_close_rect};
use daedalus_ui::presentation::{
    docker_health_counts, workspace_branch_label, workspace_rail_status,
};
use daedalus_ui::sidebar_content::{
    SidebarPanel, SidebarRow, workspace_display_label, workspace_publisher_detail,
    workspace_publisher_statuses,
};
use daedalus_ui::state::AppState;
use std::collections::HashMap;

pub(super) const OPEN_NEW_WORKSPACE: NodeId = NodeId(4);
const OPEN_NEW_WORKTREE: NodeId = NodeId(24);
const WORKSPACE_LIST: NodeId = NodeId(23);
const TOGGLE_WORKSPACES: NodeId = NodeId(31);

#[derive(Default)]
pub(super) struct WorkspaceControls {
    rows: HashMap<WorkspaceId, NodeId>,
    sharing_workspace: Option<WorkspaceId>,
    activity_workspace: Option<WorkspaceId>,
    panels: [Option<(WorkspaceId, NodeId)>; 2],
}

impl WorkspaceControls {
    pub(super) fn append(
        &mut self,
        state: &AppState,
        root: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        serial: &mut u64,
        geometry: Option<(&WorkspaceLayout, f32)>,
    ) {
        self.rows
            .retain(|id, _| state.workspaces.iter().any(|workspace| workspace.id == *id));
        let sidebar = geometry
            .and_then(|(layout, scale)| layout.sidebar_content.as_ref().map(|list| (list, scale)));
        if let Some((layout, scale)) = geometry
            && let Some(rect) = layout.workspace_disclosure(scale)
        {
            let mut toggle = named(Role::Button, "Workspaces");
            toggle.set_bounds(bounds(rect));
            toggle.set_expanded(layout.sidebar.is_some());
            if !state.workspaces.is_empty() {
                toggle.push_controlled(WORKSPACE_LIST);
            }
            toggle.add_action(Action::Click);
            root.push_child(TOGGLE_WORKSPACES);
            nodes.push((TOGGLE_WORKSPACES, toggle));
        }
        if state.active_workspace_id.is_none() {
            append_button(
                root,
                nodes,
                super::OPEN_SETTINGS,
                "Workspace settings",
                geometry.and_then(|(layout, scale)| {
                    let header = layout.sidebar_toggle?;
                    let arrows = layout.sidebar_content.as_ref().and_then(|list| list.arrows);
                    Some(daedalus_ui::layout::settings_button(header, arrows, scale))
                }),
            );
        }
        if !state.workspaces.is_empty() {
            let mut list = named(Role::ListBox, "Workspaces");
            if let Some(rect) = geometry.and_then(|(layout, _)| layout.sidebar) {
                list.set_bounds(bounds(rect));
            }
            root.push_child(WORKSPACE_LIST);
            for workspace in state.workspaces_in_sidebar_order() {
                let id = *self
                    .rows
                    .entry(workspace.id)
                    .or_insert_with(|| next_control_group(serial));
                let mut label = workspace_display_label(workspace, &state.workspaces);
                let title = state.workspace_title(workspace);
                if title != workspace.name {
                    label = format!("{title} · {label}");
                }
                let mut option = named(Role::ListBoxOption, &label);
                option.set_selected(state.active_workspace_id == Some(workspace.id));
                let mut description = workspace_branch_label(workspace)
                    .into_iter()
                    .collect::<Vec<_>>();
                description.push(workspace_rail_status(state, workspace).label);
                if let Some((up, total)) = docker_health_counts(&workspace.containers) {
                    description.push(format!("Docker: {up} of {total} containers up"));
                }
                if state.sidebar_runner_passed(workspace) {
                    description.push("Passed".into());
                }
                for status in workspace_publisher_statuses(workspace) {
                    description.push(format!(
                        "{}{} · {} · {}",
                        daedalus_ui::sidebar_content::status_scope_prefix(status),
                        status.source,
                        status.level.label(),
                        status.label
                    ));
                }
                if state.active_workspace_id == Some(workspace.id)
                    && let Some((status, detail)) = workspace_publisher_detail(workspace)
                {
                    description.push(format!(
                        "{}{} · {detail}",
                        daedalus_ui::sidebar_content::status_scope_prefix(status),
                        status.source
                    ));
                }
                option.set_description(description.join(" · "));
                option.add_action(Action::Click);
                let close_bounds = sidebar.and_then(|(list, scale)| {
                    let rect = list
                        .visible
                        .clone()
                        .zip(list.rects.iter().copied())
                        .find_map(|(index, rect)| match list.rows.get(index) {
                            Some(SidebarRow::Workspace(i))
                                if state.workspaces.get(*i).map(|ws| ws.id)
                                    == Some(workspace.id) =>
                            {
                                Some(rect)
                            }
                            _ => None,
                        })?;
                    option.set_bounds(bounds(rect.intersection(list.viewport)?));
                    sidebar_workspace_close_rect(rect, scale).intersection(list.viewport)
                });
                list.push_child(id);
                nodes.push((id, option));
                append_button(
                    root,
                    nodes,
                    close_node(id),
                    format!("Close {label}"),
                    close_bounds,
                );
            }
            nodes.push((WORKSPACE_LIST, list));
        }
        append_button(
            root,
            nodes,
            OPEN_NEW_WORKSPACE,
            "New workspace",
            sidebar.map(|(list, _)| list.new_workspace),
        );
        append_button(
            root,
            nodes,
            OPEN_NEW_WORKTREE,
            "New Git worktree",
            sidebar.map(|(list, _)| list.new_worktree),
        );
        self.sharing_workspace = geometry
            .and_then(|(layout, _)| layout.sidebar_sharing)
            .and_then(|(workspace, rect)| {
                let base = *self.rows.get(&workspace)?;
                append_button(root, nodes, sharing_node(base), "Sharing", Some(rect));
                Some(workspace)
            });
        self.activity_workspace = geometry
            .and_then(|(layout, _)| layout.sidebar_activity)
            .and_then(|(workspace, rect)| {
                let base = *self.rows.get(&workspace)?;
                append_button(
                    root,
                    nodes,
                    activity_node(base),
                    "Workspace activity",
                    Some(rect),
                );
                Some(workspace)
            });
        self.append_panels(state, root, nodes, serial, sidebar.map(|(list, _)| list));
    }

    fn append_panels(
        &mut self,
        state: &AppState,
        root: &mut Node,
        nodes: &mut Vec<(NodeId, Node)>,
        serial: &mut u64,
        list: Option<&std::sync::Arc<daedalus_ui::sidebar_content::SidebarContent>>,
    ) {
        let Some((workspace, list)) = state.active_workspace_id.zip(list) else {
            self.panels = [None; 2];
            return;
        };
        for panel in SidebarPanel::ALL {
            let slot = &mut self.panels[panel.index()];
            let visible = &list.rows[list.visible.clone()];
            let header = visible.iter().zip(&list.rects).find_map(|(row, rect)| {
                matches!(row, SidebarRow::Disclosure(kind, _) if *kind == panel)
                    .then(|| rect.intersection(list.viewport))
                    .flatten()
            });
            let visible_lines = visible
                .iter()
                .any(|row| matches!(row, SidebarRow::PanelLine(kind, ..) if *kind == panel));
            if header.is_none() && !visible_lines {
                *slot = None;
                continue;
            }
            let id = slot
                .filter(|(owner, _)| *owner == workspace)
                .map_or_else(|| next_control_group(serial), |(_, id)| id);
            *slot = Some((workspace, id));
            let group_id = NodeId(id.0 + 1);
            let open = state.sidebar.panels[panel.index()];
            if let Some(rect) = header {
                let mut button = named(Role::Button, panel.title());
                button.set_bounds(bounds(rect));
                button.set_expanded(open);
                button.add_action(Action::Click);
                if open {
                    button.push_controlled(group_id);
                }
                root.push_child(id);
                nodes.push((id, button));
            }
            if open {
                let description = list
                    .rows
                    .iter()
                    .filter_map(|row| match row {
                        SidebarRow::PanelLine(kind, text, level) if *kind == panel => Some(
                            level
                                .map_or_else(|| text.clone(), |level| format!("{text}, {level:?}")),
                        ),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(". ");
                let mut group = named(Role::Group, panel.title());
                group.set_description(description);
                root.push_child(group_id);
                nodes.push((group_id, group));
            }
            if header.is_none() {
                *slot = None;
            }
        }
    }

    pub(super) fn action(&self, state: &AppState, target: NodeId) -> Option<UiAction> {
        if let Some(panel) = SidebarPanel::ALL.into_iter().find(|panel| {
            self.panels[panel.index()]
                .is_some_and(|(owner, id)| Some(owner) == state.active_workspace_id && id == target)
        }) {
            return Some(UiAction::ToggleSidebarPanel(panel));
        }
        match target {
            TOGGLE_WORKSPACES => Some(UiAction::ToggleSidebar),
            OPEN_NEW_WORKSPACE => Some(UiAction::NewWorkspace),
            OPEN_NEW_WORKTREE => Some(UiAction::ToggleWorktreeModal),
            _ => state.workspaces.iter().find_map(|workspace| {
                let id = *self.rows.get(&workspace.id)?;
                if target == id {
                    Some(UiAction::SelectWorkspace(workspace.id))
                } else if target == close_node(id) {
                    Some(UiAction::CloseWorkspaceFromSidebar(workspace.id))
                } else if self.sharing_workspace == Some(workspace.id) && target == sharing_node(id)
                {
                    Some(UiAction::OpenWorkspaceSharing(workspace.id))
                } else if self.activity_workspace == Some(workspace.id)
                    && state.active_workspace_id == Some(workspace.id)
                    && target == activity_node(id)
                {
                    Some(UiAction::OpenWorkspaceActivity)
                } else {
                    None
                }
            }),
        }
    }
}

fn close_node(base: NodeId) -> NodeId {
    NodeId(base.0 + 1)
}
fn sharing_node(base: NodeId) -> NodeId {
    NodeId(base.0 + 2)
}
fn activity_node(base: NodeId) -> NodeId {
    NodeId(base.0 + 3)
}

fn append_button(
    root: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    id: NodeId,
    label: impl Into<String>,
    rect: Option<Rect>,
) {
    let mut button = named(Role::Button, label);
    button.add_action(Action::Click);
    if let Some(rect) = rect {
        button.set_bounds(bounds(rect));
    }
    root.push_child(id);
    nodes.push((id, button));
}
