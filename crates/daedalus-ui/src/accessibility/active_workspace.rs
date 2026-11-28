use super::{OPEN_SESSIONS, OPEN_SETTINGS, TOGGLE_LAYOUT, TerminalControls, WORKSPACE, named};
use accesskit::{Action, Node, NodeId, Role};
use daedalus_proto::{AgentState, PaneRole, PaneStatus};
use daedalus_ui::state::{AppState, ConnectionState, WorkspaceView};

pub(super) fn append_active_workspace(
    state: &AppState,
    ws: &WorkspaceView,
    controls: &mut TerminalControls,
    nodes: &mut Vec<(NodeId, Node)>,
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
    let mut open_settings = named(Role::Button, "Workspace settings");
    open_settings.add_action(Action::Click);
    let mut toggle_layout = named(
        Role::Button,
        if state.zoomed {
            "Split view"
        } else {
            "Focus view"
        },
    );
    toggle_layout.add_action(Action::Click);
    workspace.push_child(TOGGLE_LAYOUT);
    nodes.push((TOGGLE_LAYOUT, toggle_layout));
    controls.append_cargo(state, &mut workspace, nodes);
    if state.connection == ConnectionState::Connected {
        let mut launch = named(Role::Button, "Launch or stop a session");
        launch.add_action(Action::Click);
        workspace.push_child(OPEN_SESSIONS);
        nodes.push((OPEN_SESSIONS, launch));
    }
    workspace.push_child(OPEN_SETTINGS);
    nodes.push((OPEN_SETTINGS, open_settings));
    let mut focus = OPEN_SETTINGS;
    if let Some((id, tab_label)) = controls.append(state, ws, &mut workspace, nodes)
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
        workspace.push_child(id);
        nodes.push((id, terminal));
        focus = id;
    }
    nodes.push((WORKSPACE, workspace));
    focus
}
