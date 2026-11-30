use super::{
    OPEN_COMMANDS, OPEN_SESSIONS, OPEN_SETTINGS, TOGGLE_LAYOUT, TerminalControls, WORKSPACE,
    WORKSPACE_TITLE, bounds, named,
};
use accesskit::{Action, Node, NodeId, Role};
use daedalus_proto::{AgentState, PaneRole, PaneStatus};
use daedalus_ui::layout::WorkspaceLayout;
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
            SidebarRow::Heading(text) | SidebarRow::Detail(text, None) => description.push(text),
            SidebarRow::Detail(text, Some(level)) => description.push(format!("{text}, {level:?}")),
            SidebarRow::Workspace(_) => {}
        }
    }
    description.extend(state.recap_rows(ws).into_iter().map(|row| row.label));
    workspace.set_description(description.join(". "));
    if let Some(layout) = layout
        && let Some(header) = layout.workspace_header
    {
        let command = layout.command_palette_button(scale);
        let agents =
            daedalus_ui::agent_board::header_button(header, scale, layout.agent_board.is_some());
        let edge = command.map_or(agents.rect.x, |rect| rect.x);
        let title_bounds = daedalus_ui::layout::Rect::new(
            header.x,
            header.y,
            (edge - header.x).max(0.),
            header.height,
        );
        let mut title = named(Role::Heading, &ws.name);
        title.set_bounds(bounds(title_bounds));
        if let Some(branch) = &ws.git_branch {
            title.set_description(format!("Git branch {branch}"));
        }
        workspace.push_child(WORKSPACE_TITLE);
        nodes.push((WORKSPACE_TITLE, title));
        if let Some(rect) = command {
            let mut open = named(Role::Button, "Search commands");
            open.set_keyboard_shortcut(if cfg!(target_os = "macos") {
                "Cmd+K"
            } else {
                "Ctrl+K"
            });
            open.set_bounds(bounds(rect));
            open.add_action(Action::Click);
            workspace.push_child(OPEN_COMMANDS);
            nodes.push((OPEN_COMMANDS, open));
        }
    }
    let mut open_settings = named(Role::Button, "Workspace settings");
    open_settings.add_action(Action::Click);
    if let Some(layout) = layout
        && let Some(toggle) = layout.sidebar_toggle
    {
        let arrows = layout
            .sidebar_content
            .as_ref()
            .and_then(|content| content.arrows);
        open_settings.set_bounds(bounds(daedalus_ui::layout::settings_button(
            toggle, arrows, scale,
        )));
    }
    let mut toggle_layout = named(
        Role::Button,
        if state.zoomed {
            "Split view"
        } else {
            "Focus view"
        },
    );
    toggle_layout.add_action(Action::Click);
    if let Some(rect) = layout.and_then(|layout| layout.layout_button) {
        toggle_layout.set_bounds(bounds(rect));
    }
    workspace.push_child(TOGGLE_LAYOUT);
    nodes.push((TOGGLE_LAYOUT, toggle_layout));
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
    workspace.push_child(OPEN_SETTINGS);
    nodes.push((OPEN_SETTINGS, open_settings));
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
