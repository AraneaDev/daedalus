use super::{
    BridgeConfig, DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS, UiCommand, UiEvent, UiEventSink,
    rpc::{RpcConnection, RpcError},
    workspace::{create_and_populate_workspace, workspace_name_from_dir},
};
use daedalus_proto::{ClientMessage, PaneId, ProtoError, ResponsePayload, WorkspaceInfo};
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

pub(super) async fn initialize_session(
    conn: &mut RpcConnection,
    config: &BridgeConfig,
    sink: &Arc<dyn UiEventSink>,
    bootstrapped: &mut bool,
    session: &watch::Sender<Option<mpsc::UnboundedSender<UiCommand>>>,
    cmd_tx: mpsc::UnboundedSender<UiCommand>,
) -> Result<(), RpcError> {
    let capabilities = negotiate(conn, config.auth_token.as_deref()).await?;

    // Accept commands while terminal state loads, but publish readiness only once
    // the connection can drain its queue.
    session.send_replace(Some(cmd_tx));
    capabilities.emit(sink.as_ref());
    sink.emit(UiEvent::TerminalResizeOwnershipCapability(
        conn.supports("terminal.take_resize_ownership"),
    ));
    sink.emit(UiEvent::WorktreeDiscoveryCapability(
        conn.supports("worktree.list"),
    ));
    hydrate_initial_workspaces(conn, config, sink, bootstrapped).await?;
    sink.emit(UiEvent::AgentPlanCapability(
        conn.supports("agent.plan.get") && conn.supports("agent.plan.apply"),
    ));
    sink.emit(UiEvent::Connected);
    sink.emit(UiEvent::ActionFeedCapability(
        !conn.capabilities.action_v2_ids.is_empty(),
    ));
    Ok(())
}

struct Capabilities {
    persistence_health: Option<daedalus_proto::PersistenceHealth>,
    workbench: bool,
    journal: bool,
    project_setups: bool,
    recent_projects: bool,
    agent_board: bool,
    home_dir: Option<std::path::PathBuf>,
}

impl Capabilities {
    fn emit(self, sink: &dyn UiEventSink) {
        sink.emit(UiEvent::WorkbenchCapability(self.workbench));
        sink.emit(UiEvent::JournalCapability(self.journal));
        sink.emit(UiEvent::DaemonCapabilities {
            persistence_health: self.persistence_health,
            home_dir: self.home_dir,
            project_setups: self.project_setups,
            recent_projects: self.recent_projects,
            agent_board: self.agent_board,
        });
    }
}

async fn negotiate(
    conn: &mut RpcConnection,
    auth_token: Option<&str>,
) -> Result<Capabilities, RpcError> {
    if let Some(token) = auth_token.filter(|token| !token.is_empty()) {
        let response = conn
            .call(ClientMessage::Authenticate {
                token: token.to_owned(),
            })
            .await?;
        if !matches!(response, ResponsePayload::Ok) {
            return Err(RpcError::Proto(ProtoError::InvalidRequest(
                "unexpected authentication response".into(),
            )));
        }
    }
    let ResponsePayload::Pong(info) = conn.call(ClientMessage::Ping).await? else {
        return Err(RpcError::Proto(ProtoError::InvalidRequest(
            "Unexpected response to daemon handshake.".into(),
        )));
    };
    let _ = conn
        .call(ClientMessage::Subscribe {
            pane_ids: None,
            project_setup_events: info.project_setup_supported,
        })
        .await?;
    if info.workspace_membership_supported {
        conn.call(ClientMessage::WatchWorkspaceMembership).await?;
    }
    let capabilities = Capabilities {
        persistence_health: info.persistence_health,
        workbench: info.workbench_supported
            || info.action_v2_ids.iter().any(|id| id == "settings.get"),
        journal: info.journal_supported,
        project_setups: info.project_setup_supported,
        recent_projects: info.recent_projects_supported,
        agent_board: info.agent_board_supported
            || info.action_v2_ids.iter().any(|id| id == "agent.board"),
        home_dir: info.home_dir.clone(),
    };
    conn.capabilities = info;
    Ok(capabilities)
}

async fn hydrate_initial_workspaces(
    conn: &RpcConnection,
    config: &BridgeConfig,
    sink: &Arc<dyn UiEventSink>,
    bootstrapped: &mut bool,
) -> Result<(), RpcError> {
    let workspaces = list_workspaces(conn).await?;

    if workspaces.is_empty() && !*bootstrapped && config.bootstrap_explicit_dir {
        let name = workspace_name_from_dir(&config.initial_dir);
        create_and_populate_workspace(
            conn,
            sink,
            name,
            config.initial_dir.clone(),
            config.default_agent,
            DEFAULT_PANE_COLS,
            DEFAULT_PANE_ROWS,
        )
        .await?;
        *bootstrapped = true;
    } else {
        *bootstrapped = true;
        sink.emit(UiEvent::WorkspacesLoaded(workspaces.clone()));
        let mut hydrated = HashSet::new();
        if !hydrate_panes(conn, sink, &workspaces, &mut hydrated)
            .await?
            .is_empty()
        {
            let mut current = list_workspaces(conn).await?;
            sink.emit(UiEvent::WorkspaceMembershipLoaded(current.clone()));
            let closed = hydrate_panes(conn, sink, &current, &mut hydrated).await?;
            if !closed.is_empty() {
                // Churn can continue during the refresh. Prune those panes locally
                // and leave ongoing membership updates to the connected session.
                for workspace in &mut current {
                    workspace.panes.retain(|pane| !closed.contains(&pane.id));
                }
                sink.emit(UiEvent::WorkspaceMembershipLoaded(current));
            }
        }
    }

    Ok(())
}

async fn list_workspaces(conn: &RpcConnection) -> Result<Vec<WorkspaceInfo>, RpcError> {
    match conn.call(ClientMessage::ListWorkspaces).await? {
        ResponsePayload::Workspaces(workspaces) => Ok(workspaces),
        _ => Err(RpcError::Proto(ProtoError::Internal(
            "Unexpected workspace list response.".into(),
        ))),
    }
}

async fn hydrate_panes(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspaces: &[WorkspaceInfo],
    hydrated: &mut HashSet<PaneId>,
) -> Result<HashSet<PaneId>, RpcError> {
    let mut closed = HashSet::new();
    for pane in workspaces.iter().flat_map(|workspace| &workspace.panes) {
        if hydrated.contains(&pane.id) {
            continue;
        }
        match conn
            .call(ClientMessage::GetSnapshot { pane_id: pane.id })
            .await
        {
            Ok(ResponsePayload::Snapshot(snapshot)) => {
                tracing::debug!(
                    workspace_id = %pane.workspace_id,
                    pane_id = %snapshot.pane_id,
                    "terminal snapshot hydrated"
                );
                hydrated.insert(pane.id);
                sink.emit(UiEvent::Snapshot(snapshot));
            }
            Err(RpcError::Proto(ProtoError::PaneNotFound(id))) if id == pane.id => {
                closed.insert(id);
            }
            Err(error) => return Err(error),
            Ok(_) => {}
        }
    }
    Ok(closed)
}
