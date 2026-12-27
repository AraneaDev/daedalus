use super::background_rpc::BackgroundRpc;
use super::lane_failure::{LaneFailure, reply, settle};
use super::{
    BridgeConfig, DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS, UiCommand, UiEvent, UiEventSink,
    rpc::{RpcConnection, RpcError},
    workspace::{create_and_populate_workspace, workspace_name_from_dir},
};
use daedalus_proto::{ClientMessage, PaneId, ProtoError, ResponsePayload, WorkspaceInfo};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

pub(super) fn trusted_inbox_endpoint(path: &Path) -> bool {
    if let Some(uri) = path.to_str().filter(|uri| uri.starts_with("ssh://")) {
        return daedalus_proto::remote::SshTarget::parse(uri)
            .is_ok_and(|target| target.forwards_to_ssh_host());
    }
    matches!(
        daedalus_proto::transport::parse_endpoint(path),
        daedalus_proto::transport::IpcEndpoint::Local(_)
    )
}

pub(super) async fn initialize_session(
    conn: &mut RpcConnection,
    config: &BridgeConfig,
    sink: &Arc<dyn UiEventSink>,
    bootstrapped: &mut bool,
    session: &watch::Sender<Option<mpsc::UnboundedSender<UiCommand>>>,
    cmd_tx: mpsc::UnboundedSender<UiCommand>,
) -> Result<Vec<PaneId>, RpcError> {
    let capabilities = negotiate(conn, config.auth_token.as_deref()).await?;

    // Accept commands while terminal state loads, but publish readiness only once
    // the connection can drain its queue.
    sink.bind_commands(cmd_tx.clone());
    session.send_replace(Some(cmd_tx));
    sink.emit(UiEvent::AutomationCapability(
        super::automation::supported(conn).then_some(conn.session_id),
    ));
    sink.emit(UiEvent::RecoveryCapability(super::recovery::supported(
        conn,
    )));
    sink.emit(UiEvent::PasteImageCapability(
        conn.supports("terminal.paste_image")
            .then_some(conn.session_id),
    ));
    sink.emit(UiEvent::RecordsCapability(
        conn.supports("terminal.records") && conn.supports("terminal.save_records"),
    ));
    sink.emit(UiEvent::TasksCapability(
        [
            "terminal.tasks",
            "terminal.save_tasks",
            "terminal.new_shell",
        ]
        .iter()
        .all(|id| conn.supports(id)),
    ));
    sink.emit(UiEvent::PlacePaneCapability(
        conn.supports("terminal.place_pane"),
    ));
    sink.emit(UiEvent::MovePaneCapability(
        conn.supports("terminal.move_pane"),
    ));
    sink.emit(UiEvent::TaskTreesCapability(super::tasks::trees_supported(
        conn,
    )));
    capabilities.emit(sink.as_ref());
    sink.emit(UiEvent::TerminalResizeOwnershipCapability(
        conn.supports("terminal.take_resize_ownership"),
    ));
    sink.emit(UiEvent::AnchoredScrollbackCapability(
        conn.supports("terminal.scrollback_at"),
    ));
    sink.emit(UiEvent::WorktreePreviewCapability(
        (conn.capabilities.worktree_target_supported
            || (cfg!(unix) && conn.capabilities.worktree_preview_supported))
            && !config.socket_path.to_string_lossy().contains("://"),
    ));
    sink.emit(UiEvent::CloseGroupCapability(
        conn.capabilities.close_group_supported,
    ));
    sink.emit(UiEvent::WorktreeTargetCapability(
        conn.capabilities.worktree_target_supported,
    ));
    sink.emit(UiEvent::WorktreeDiscoveryCapability(
        conn.supports("worktree.list"),
    ));
    let deferred = hydrate_initial_workspaces(conn, config, sink, bootstrapped).await?;
    sink.emit(UiEvent::FilesCapability(
        conn.supports("files.list") && conn.supports("files.preview"),
    ));
    sink.emit(UiEvent::ChangesCapability(
        conn.supports("changes.list") && conn.supports("changes.diff"),
    ));
    sink.emit(UiEvent::CommitCapability(
        conn.supports("changes.commit_all")
            && cfg!(unix)
            && !config.socket_path.to_string_lossy().contains("://"),
    ));
    if config.socket_path.to_string_lossy().starts_with("ssh://") {
        let machine = conn.capabilities.machine_commit.clone().filter(|_| {
            trusted_inbox_endpoint(&config.socket_path)
                && conn.capabilities.daemon_epoch.is_some()
                && config
                    .auth_token
                    .as_ref()
                    .is_some_and(|token| !token.is_empty())
        });
        sink.emit(UiEvent::MachineCommitCapability(
            machine.map(|id| (conn.session_id, id)),
        ));
    }
    // Only the configured local socket or SSH tunnel is suitable for a
    // personal credential. Never send it over a direct TCP connection.
    let trusted = conn
        .capabilities
        .daemon_epoch
        .filter(|_| {
            conn.capabilities.inbox_reads_supported && trusted_inbox_endpoint(&config.socket_path)
        })
        .map(|epoch| crate::state::inbox::InboxConnection {
            bridge: conn.session_id,
            epoch,
            connection: uuid::Uuid::new_v4(),
        });
    conn.inbox_connection = trusted.map(|t| t.connection);
    sink.emit(UiEvent::InboxCapability(trusted));
    sink.emit(UiEvent::PinCapability(conn.supports("terminal.set_pinned")));
    sink.emit(UiEvent::AgentPlanCapability(
        conn.supports("agent.plan.get") && conn.supports("agent.plan.apply"),
    ));
    sink.emit(UiEvent::Connected);
    sink.emit(UiEvent::ActionFeedCapability(
        !conn.capabilities.action_v2_ids.is_empty(),
        conn.capabilities.daemon_epoch,
    ));
    Ok(deferred)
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
            .await
            .map_err(|error| match error {
                RpcError::Proto(_) => {
                    RpcError::Proto(ProtoError::Unauthorized("Authentication rejected".into()))
                }
                other => other,
            })?;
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
    daedalus_proto::hosts::check_protocol(&info)
        .map_err(|error| RpcError::Proto(ProtoError::InvalidRequest(error.to_string())))?;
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
) -> Result<Vec<PaneId>, RpcError> {
    let mut workspaces = list_workspaces(conn).await?;

    if workspaces.is_empty() && !*bootstrapped && config.bootstrap_explicit_dir {
        let name = workspace_name_from_dir(&config.initial_dir);
        create_and_populate_workspace(
            conn,
            sink,
            name,
            config.initial_dir.clone(),
            sink.default_agent_hint().unwrap_or(config.default_agent),
            DEFAULT_PANE_COLS,
            DEFAULT_PANE_ROWS,
        )
        .await?;
        *bootstrapped = true;
        return Ok(Vec::new());
    }

    *bootstrapped = true;
    let preferred = sink.active_workspace_hint();
    sink.emit(UiEvent::WorkspacesLoaded(workspaces.clone()));
    let mut hydrated = HashSet::new();
    let active = active_workspace(&workspaces, preferred);
    if !hydrate_panes(conn, sink, active, &mut hydrated)
        .await?
        .is_empty()
    {
        workspaces = list_workspaces(conn).await?;
        sink.emit(UiEvent::WorkspaceMembershipLoaded(workspaces.clone()));
        let active = active_workspace(&workspaces, preferred);
        let closed = hydrate_panes(conn, sink, active, &mut hydrated).await?;
        if !closed.is_empty() {
            // Churn can continue during refresh. Prune these panes locally;
            // the connected session then resumes ordinary membership updates.
            for workspace in &mut workspaces {
                workspace.panes.retain(|pane| !closed.contains(&pane.id));
            }
            sink.emit(UiEvent::WorkspaceMembershipLoaded(workspaces.clone()));
        }
    }
    Ok(workspaces
        .iter()
        .flat_map(|ws| &ws.panes)
        .filter_map(|pane| (!hydrated.contains(&pane.id)).then_some(pane.id))
        .collect())
}

fn active_workspace(
    workspaces: &[WorkspaceInfo],
    preferred: Option<daedalus_proto::WorkspaceId>,
) -> Option<&WorkspaceInfo> {
    workspaces
        .iter()
        .find(|ws| Some(ws.id) == preferred)
        .or_else(|| workspaces.first())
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
    workspace: Option<&WorkspaceInfo>,
    hydrated: &mut HashSet<PaneId>,
) -> Result<HashSet<PaneId>, RpcError> {
    let mut closed = HashSet::new();
    for pane in workspace.into_iter().flat_map(|workspace| &workspace.panes) {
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

pub(super) fn start_deferred_hydration(
    conn: &RpcConnection,
    events: mpsc::Sender<UiEvent>,
    endpoint: &Path,
    auth_token: Option<&str>,
    panes: Vec<PaneId>,
) -> JoinSet<()> {
    let mut session = JoinSet::new();
    if panes.is_empty() {
        return session;
    }
    let endpoint = endpoint.to_owned();
    let auth_token = auth_token.map(str::to_owned);
    let mut requests = panes
        .into_iter()
        .map(|pane_id| {
            (
                pane_id,
                conn.prepare_background(ClientMessage::GetSnapshot { pane_id }),
            )
        })
        .collect::<Vec<_>>()
        .into_iter();
    session.spawn(async move {
        let mut reads = JoinSet::new();
        let mut pending = HashMap::new();
        loop {
            while reads.len() < 3 {
                let Some((pane_id, request)) = requests.next() else {
                    break;
                };
                let rpc = BackgroundRpc::new(&endpoint, auth_token.as_deref());
                let task = reads.spawn(async move {
                    let snapshot = rpc
                        .read(
                            "background terminal snapshot",
                            request,
                            Duration::from_secs(10),
                            move |response| match response {
                                ResponsePayload::Snapshot(snapshot)
                                    if snapshot.pane_id == pane_id =>
                                {
                                    Some(snapshot)
                                }
                                _ => None,
                            },
                            "Unexpected terminal snapshot response.",
                            "Terminal snapshot timed out.",
                        )
                        .await
                        .ok();
                    UiEvent::DeferredSnapshot {
                        pane_id,
                        snapshot,
                        retry_on_visible: true,
                    }
                });
                pending.insert(task.id(), LaneFailure::Hydration { pane_id });
            }
            let Some(result) = reads.join_next_with_id().await else {
                break;
            };
            // A panicked read answers like a failed one, so the pane retries when visible.
            if let Some(event) = reply(settle("deferred hydration", result, &mut pending))
                && events.send(event).await.is_err()
            {
                break;
            }
        }
    });
    session
}
