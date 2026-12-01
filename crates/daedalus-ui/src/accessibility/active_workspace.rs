use super::{
    OPEN_COMMANDS, OPEN_SESSIONS, OPEN_SETTINGS, TOGGLE_LAYOUT, TOGGLE_THEME, TerminalControls,
    WORKSPACE, WORKSPACE_TITLE, bounds, named,
};
use accesskit::{Action, Node, NodeId, Role};
use daedalus_proto::{AgentState, PaneRole, PaneStatus};
use daedalus_ui::layout::{WorkspaceControl, WorkspaceLayout};
use daedalus_ui::state::{AppState, ConnectionState, WorkspaceView};

pub(super) fn append_active_workspace(
    state: &AppState,
    ws: &WorkspaceView,
    controls: &mut TerminalControls,
    nodes: &mut Vec<(NodeId, Node)>,
    layout: Option<&WorkspaceLayout>,
    scale: f32,
) -> NodeId {
    let mut workspace = named(Role::Group, format!("Workspace {}", ws.name));
    let mut description = Vec::new();
    if let Some(repo) = &ws.project.repository {
        description.push(format!("Repository {}", repo.display()));
    }
    for row in daedalus_ui::sidebar_content::workspace_details(ws) {
        use daedalus_ui::sidebar_content::SidebarRow;
        match row {
            SidebarRow::Repository(text)
            | SidebarRow::Heading(text)
            | SidebarRow::Detail(text, None) => description.push(text),
            SidebarRow::Detail(text, Some(level)) => description.push(format!("{text}, {level:?}")),
            SidebarRow::Workspace(_) => {}
        }
    }
    description.extend(state.recap_rows(ws).into_iter().map(|row| row.label));
    workspace.set_description(description.join(". "));
    let toolbar = layout.and_then(|layout| layout.workspace_toolbar(scale));
    if let Some(toolbar) = &toolbar {
        let mut title = named(Role::Heading, &ws.name);
        title.set_bounds(bounds(toolbar.title));
        if let Some(branch) = &ws.git_branch {
            title.set_description(format!("Git branch {branch}"));
        }
        workspace.push_child(WORKSPACE_TITLE);
        nodes.push((WORKSPACE_TITLE, title));
        let primary = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        for (control, rect) in toolbar.controls {
            let (id, shortcut) = match control {
                WorkspaceControl::SearchCommands => (OPEN_COMMANDS, Some(format!("{primary}+K"))),
                WorkspaceControl::TerminalLayout => {
                    (TOGGLE_LAYOUT, Some(format!("{primary}+Shift+Z")))
                }
                WorkspaceControl::Settings => (OPEN_SETTINGS, Some(format!("{primary}+Shift+S"))),
                WorkspaceControl::Theme => (TOGGLE_THEME, None),
                WorkspaceControl::AgentBoard => continue,
            };
            let mut button = named(Role::Button, control.label(state));
            if let Some(shortcut) = shortcut {
                button.set_keyboard_shortcut(shortcut);
            }
            button.set_bounds(bounds(rect));
            button.add_action(Action::Click);
            workspace.push_child(id);
            nodes.push((id, button));
        }
    } else {
        for (id, control, rect) in [
            (
                TOGGLE_LAYOUT,
                WorkspaceControl::TerminalLayout,
                layout.and_then(|layout| layout.layout_button),
            ),
            (
                OPEN_SETTINGS,
                WorkspaceControl::Settings,
                layout.and_then(|layout| {
                    let arrows = layout
                        .sidebar_content
                        .as_ref()
                        .and_then(|content| content.arrows);
                    Some(daedalus_ui::layout::settings_button(
                        layout.sidebar_toggle?,
                        arrows,
                        scale,
                    ))
                }),
            ),
        ] {
            let mut button = named(Role::Button, control.label(state));
            button.add_action(Action::Click);
            if let Some(rect) = rect {
                button.set_bounds(bounds(rect));
            }
            workspace.push_child(id);
            nodes.push((id, button));
        }
    }
    controls.append_cargo(state, &mut workspace, nodes);
    if state.connection == ConnectionState::Connected {
        let mut launch = named(Role::Button, "Launch or stop a session");
        launch.add_action(Action::Click);
        if let Some(rect) = layout.and_then(|layout| layout.launch_button) {
            launch.set_bounds(bounds(rect));
        }
        workspace.push_child(OPEN_SESSIONS);
        nodes.push((OPEN_SESSIONS, launch));
    }
    let mut focus = OPEN_SETTINGS;
    if let Some((id, tab_label)) = controls.append(state, ws, &mut workspace, nodes, layout)
        && let Some(pane) = state.pane_for_role(state.focused_role)
    {
        let label = match state.focused_role {
            PaneRole::Agent => "Agent pane",
            PaneRole::Service => "Service pane",
            PaneRole::Runner => "Runner pane",
        };
        let status = match pane.summary.status {
            PaneStatus::Starting => "Starting".to_owned(),
            PaneStatus::Idle => "Idle".to_owned(),
            PaneStatus::Busy => "Busy".to_owned(),
            PaneStatus::Exited { code: Some(code) } => format!("Exited with code {code}"),
            PaneStatus::Exited { code: None } => "Exited".to_owned(),
        };
        let label = if state.session_names.contains_key(&pane.summary.id)
            || state
                .workspace_panes(ws)
                .filter(|p| p.role == pane.summary.role)
                .count()
                > 1
        {
            format!("{tab_label}, {label} in {}", ws.name)
        } else {
            format!("{label} in {}", ws.name)
        };
        let mut terminal = named(Role::Terminal, label);
        let description = match pane.summary.agent_state {
            Some(AgentState::WaitingForApproval) => {
                format!("{status}. Agent waiting for approval")
            }
            Some(agent) => format!("{status}. Agent {agent}"),
            None => status,
        };
        terminal.set_description(description);
        if let Some(pane) = layout.and_then(|layout| layout.pane(state.focused_role)) {
            terminal.set_bounds(bounds(pane.viewport));
        }
        workspace.push_child(id);
        nodes.push((id, terminal));
        focus = id;
    }
    let focus = controls
        .recap
        .append(state, &mut workspace, nodes)
        .unwrap_or(focus);
    nodes.push((WORKSPACE, workspace));
    focus
}
