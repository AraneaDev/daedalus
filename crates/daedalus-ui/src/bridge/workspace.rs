use super::rpc::{RpcConnection, RpcError};
use super::typed_actions;
use super::{DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS, PaneSelection, UiEvent, UiEventSink};
use crate::agent_preset::AgentPreset;
use crate::ui_commands::AgentReplacement;
use daedalus_proto::actions::{
    ActionRequest, ActionResult, ClientActionSource, PaneProvisionOptions, PaneProvisionOutcome,
    ProvisionState, VERSION,
};
use daedalus_proto::actions_v2::{
    ActionRequest as ActionV2, ActionValue, BranchIntent, ProvisionedWorkspace,
};
use daedalus_proto::{
    ClientMessage, PaneId, PaneRole, ProtoError, ResponsePayload, WorkspaceId, WorkspaceInfo,
    WorkspaceManifest,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::warn;

pub(super) async fn create_manual_workspace(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    session: u64,
    name: String,
    root_dir: PathBuf,
) -> Result<(), RpcError> {
    let event = match conn
        .call(ClientMessage::CreateManualWorkspace { name, root_dir })
        .await
    {
        Ok(ResponsePayload::WorkspaceCreated(workspace)) => {
            UiEvent::ManualWorkspaceCreated { session, workspace }
        }
        Ok(_) => UiEvent::ManualWorkspaceFailed {
            session,
            message: "Unexpected reply to workspace creation.".into(),
        },
        Err(RpcError::Proto(error)) => UiEvent::ManualWorkspaceFailed {
            session,
            message: error.to_string(),
        },
        Err(err @ (RpcError::Disconnected | RpcError::TimedOut)) => return Err(err),
    };
    sink.emit(event);
    Ok(())
}

pub(super) async fn close_workspace(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    id: WorkspaceId,
    compose_down: bool,
    remove_worktree: bool,
    force_remove_worktree: bool,
    reviewed_team_worktrees: Vec<daedalus_proto::agent_team::ReviewedWorktree>,
) -> Result<(), RpcError> {
    let close = if reviewed_team_worktrees.is_empty() {
        conn.call(ClientMessage::CloseWorkspace {
            id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
            remove_clean_team_worktrees: false,
        })
        .await
    } else if conn.supports("workspace.close") {
        // Legacy close cannot carry a review. Never retry a rejected scoped cleanup without it.
        conn.action(ActionV2::CloseWorkspace {
            workspace_id: id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
            remove_clean_team_worktrees: true,
            reviewed_team_worktrees: Some(reviewed_team_worktrees),
        })
        .await
        .and_then(typed_actions::rpc_value)
    } else {
        Err(RpcError::Proto(ProtoError::InvalidRequest(
            "Upgrade the daemon or clear the team worktree checkbox.".into(),
        )))
    };
    if matches!(close, Err(RpcError::Disconnected | RpcError::TimedOut)) {
        return close.map(|_| ());
    }
    if let ResponsePayload::Workspaces(ws) = conn.call(ClientMessage::ListWorkspaces).await? {
        if close.is_ok() {
            sink.emit(UiEvent::WorkspacesLoaded(ws));
        } else {
            sink.emit(UiEvent::WorkspaceCloseFailed(ws));
        }
    }
    close.map(|_| ())
}

/// Stops the workspace's terminals and Compose containers. The daemon announces the
/// membership change, so every window reloads the stopped workspace.
pub(super) async fn stop_workspace(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    session: u64,
) -> Result<(), RpcError> {
    let fail = |message: String| {
        sink.emit(UiEvent::WorkspaceStopFailed {
            workspace_id,
            session,
            message,
        });
    };
    if !conn.supports("workspace.stop") {
        fail("Upgrade the daemon to stop workspaces.".into());
        return Ok(());
    }
    let stop = async {
        let value = conn
            .action(ActionV2::StopWorkspace { workspace_id })
            .await?;
        match typed_actions::rpc_value(value)? {
            ResponsePayload::Ok => Ok(()),
            _ => Err(typed_actions::unexpected("workspace stop")),
        }
    };
    match stop.await {
        Err(RpcError::Proto(error)) => {
            fail(error.to_string());
            Ok(())
        }
        result => result,
    }
}

/// Starts a stopped workspace's Compose containers, then publishes the terminals the
/// daemon started for it.
pub(super) async fn start_workspace(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    default_agent: AgentPreset,
) -> Result<(), RpcError> {
    let result = async {
        if !conn.supports("workspace.start") {
            sink.emit(UiEvent::Toast {
                message: "Upgrade the daemon to start workspaces.".into(),
                is_error: true,
            });
            return Err(None);
        }
        let action = ActionV2::StartWorkspace {
            workspace_id,
            options: provision_options(default_agent, DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS),
        };
        let provisioned = provision_result(conn, action).await.map_err(Some)?;
        let workspace = load_workspace(conn, workspace_id).await.map_err(Some)?;
        publish_provisioned(conn, sink, workspace, provisioned.outcomes)
            .await
            .map_err(Some)
    }
    .await;
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            // Let the client offer Start again instead of waiting on terminals.
            sink.emit(UiEvent::WorkspacePanesEnsured {
                workspace_id,
                complete: false,
            });
            error.map_or(Ok(()), Err)
        }
    }
}

/// Stores the project order on the daemon, which then announces a membership change so
/// every window reloads its list in the new order.
pub(super) async fn set_project_order(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    repositories: Vec<PathBuf>,
) -> Result<(), RpcError> {
    if !conn.supports("workspace.set_project_order") {
        sink.emit(UiEvent::Toast {
            message: "Upgrade the daemon to reorder projects.".into(),
            is_error: true,
        });
        return Ok(());
    }
    let value = conn
        .action(ActionV2::SetProjectOrder { repositories })
        .await?;
    match typed_actions::rpc_value(value)? {
        ResponsePayload::Ok => Ok(()),
        _ => Err(typed_actions::unexpected("project order")),
    }
}

pub(super) async fn add_agent(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    preset: AgentPreset,
    cols: u16,
    rows: u16,
    navigation: u64,
) -> Result<(), RpcError> {
    let response = conn
        .call(ClientMessage::SpawnPane {
            workspace_id,
            role: PaneRole::Agent,
            command: preset.command(),
            shell: None,
            env: Default::default(),
            cols,
            rows,
        })
        .await?;
    match response {
        ResponsePayload::PaneSpawned(summary) => {
            publish_pane(
                conn,
                sink,
                summary,
                Some(preset),
                PaneSelection::IfCurrent(navigation),
            )
            .await
        }
        _ => Err(typed_actions::unexpected("agent launch")),
    }
}

pub(super) async fn launch_custom_terminal(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    request: ClientMessage,
    old_pane_id: Option<PaneId>,
    navigation: u64,
    ticket: uuid::Uuid,
) -> Result<(), RpcError> {
    let result = conn
        .call(request)
        .await
        .and_then(|response| match response {
            ResponsePayload::PaneSpawned(summary) => Ok(summary),
            _ => Err(typed_actions::unexpected("terminal launch")),
        });
    finish_terminal_launch(conn, sink, Some(ticket), result, |summary| {
        let pane_id = summary.id;
        emit_spawned_pane(
            conn,
            sink,
            summary,
            None,
            PaneSelection::IfCurrent(navigation),
        );
        if let Some(pane_id) = old_pane_id {
            sink.emit(UiEvent::PaneClosed { pane_id });
        }
        pane_id
    })
    .await
}

pub(super) async fn finish_terminal_launch(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    ticket: Option<uuid::Uuid>,
    result: Result<daedalus_proto::PaneSummary, RpcError>,
    publish: impl FnOnce(daedalus_proto::PaneSummary) -> PaneId,
) -> Result<(), RpcError> {
    let result = result.map(publish);
    if let Some(ticket) = ticket {
        sink.emit(UiEvent::CustomTerminalLaunchFinished {
            ticket,
            result: result.as_ref().map(|_| ()).map_err(|error| match error {
                RpcError::Proto(error) => error.to_string(),
                RpcError::Disconnected => {
                    "Connection lost. Check the terminals before trying again.".into()
                }
                RpcError::TimedOut => {
                    "No launch response. Check the terminals before trying again.".into()
                }
            }),
        });
    }
    let pane_id = result?;
    if let ResponsePayload::Snapshot(snapshot) =
        conn.call(ClientMessage::GetSnapshot { pane_id }).await?
    {
        sink.emit(UiEvent::Snapshot(snapshot));
    }
    Ok(())
}

pub(super) async fn replace_agent(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    old_pane_id: Option<PaneId>,
    replacement: AgentReplacement,
    (cols, rows): (u16, u16),
    navigation: u64,
) -> Result<(), RpcError> {
    let (command, preset, name) = match replacement {
        AgentReplacement::Preset(preset) => {
            (preset.command(), Some(preset), preset.short_name().into())
        }
        AgentReplacement::Program(assignment) | AgentReplacement::Saved(assignment) => {
            let use_shell = assignment.argv.is_empty() || assignment.uses_default_shell();
            (
                (!use_shell).then_some(assignment.argv),
                None,
                assignment.name,
            )
        }
    };
    let summary = match conn
        .call(ClientMessage::ReplaceAgentPane {
            workspace_id,
            old_pane_id,
            command,
            cols: cols.max(1),
            rows: rows.max(1),
        })
        .await?
    {
        ResponsePayload::PaneSpawned(summary) => summary,
        other => {
            warn!(response = ?other, "unexpected response to ReplaceAgentPane");
            return Err(typed_actions::unexpected("terminal replacement"));
        }
    };

    let pane_id = summary.id;
    emit_spawned_pane(
        conn,
        sink,
        summary,
        preset,
        PaneSelection::IfCurrent(navigation),
    );

    if let Some(pane_id) = old_pane_id {
        sink.emit(UiEvent::PaneClosed { pane_id });
    }

    if let ResponsePayload::Snapshot(snapshot) =
        conn.call(ClientMessage::GetSnapshot { pane_id }).await?
    {
        sink.emit(UiEvent::Snapshot(snapshot));
    }

    sink.emit(UiEvent::Toast {
        message: format!("Switched Agent pane to {name}"),
        is_error: false,
    });
    Ok(())
}

pub(super) async fn create_and_populate_workspace(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    name: String,
    root_dir: PathBuf,
    requested_agent: AgentPreset,
    cols: u16,
    rows: u16,
) -> Result<(), RpcError> {
    let options = provision_options(requested_agent, cols, rows);
    if conn.supports("workspace.create_and_provision") {
        let action = ActionV2::CreateWorkspace {
            env: None,
            name,
            root_dir,
            options,
        };
        let provisioned = provision_result(conn, action).await?;
        let workspace = load_workspace(conn, provisioned.workspace_id).await?;
        sink.emit(UiEvent::WorkspaceCreated(workspace.clone()));
        return publish_provisioned(conn, sink, workspace, provisioned.outcomes).await;
    }
    if conn.capabilities.action_api_version == Some(VERSION) {
        let response = conn
            .call(ClientMessage::ExecuteActionFrom {
                request: ActionRequest::CreateWorkspace {
                    name,
                    root_dir,
                    options,
                },
                source: ClientActionSource::Desktop,
            })
            .await?;
        let ResponsePayload::Action(ActionResult::WorkspaceCreated {
            workspace_id,
            outcomes,
        }) = response
        else {
            return Err(typed_actions::unexpected("workspace creation"));
        };
        let workspace = load_workspace(conn, workspace_id).await?;
        sink.emit(UiEvent::WorkspaceCreated(workspace.clone()));
        return publish_provisioned(conn, sink, workspace, outcomes).await;
    }
    let ws = match conn
        .call(ClientMessage::CreateWorkspace {
            name,
            root_dir,
            env: HashMap::new(),
        })
        .await?
    {
        ResponsePayload::WorkspaceCreated(ws) => ws,
        other => {
            warn!(response = ?other, "unexpected response to CreateWorkspace");
            return Ok(());
        }
    };

    sink.emit(UiEvent::WorkspaceCreated(ws.clone()));
    publish_legacy_workspace_panes(conn, sink, ws, requested_agent, cols, rows).await
}

fn provision_options(agent: AgentPreset, cols: u16, rows: u16) -> PaneProvisionOptions {
    PaneProvisionOptions {
        agent: agent.into(),
        cols,
        rows,
        launch_project_commands: true,
    }
}

async fn provision_result(
    conn: &RpcConnection,
    action: ActionV2,
) -> Result<ProvisionedWorkspace, RpcError> {
    let id = action.id();
    match conn.action(action).await? {
        ActionValue::Provisioned(provisioned) => Ok(provisioned),
        _ => Err(typed_actions::unexpected(id)),
    }
}

async fn publish_provisioned(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace: WorkspaceInfo,
    outcomes: Vec<PaneProvisionOutcome>,
) -> Result<(), RpcError> {
    let workspace_id = workspace.id;
    let mut complete = true;
    for outcome in outcomes {
        if outcome.state == ProvisionState::Failed {
            complete = false;
            sink.emit(UiEvent::Toast {
                message: format!(
                    "Could not start the {} terminal. Choose Launch → Start default terminals to retry.",
                    outcome.role
                ),
                is_error: true,
            });
        } else if outcome.state == ProvisionState::StartedFallbackShell {
            sink.emit(UiEvent::Toast {
                message: format!("Failed to start {} command. Started a shell.", outcome.role),
                is_error: true,
            });
        }
        if let Some(pane) = workspace
            .panes
            .iter()
            .find(|pane| Some(pane.id) == outcome.pane_id)
        {
            let select_tab = if outcome.role == PaneRole::Agent
                && matches!(
                    outcome.state,
                    ProvisionState::Started | ProvisionState::StartedFallbackShell
                ) {
                PaneSelection::Select
            } else {
                PaneSelection::Unspecified
            };
            publish_pane(conn, sink, pane.clone(), None, select_tab).await?;
        }
    }
    sink.emit(UiEvent::WorkspacePanesEnsured {
        workspace_id,
        complete,
    });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn create_worktree_and_populate_workspace(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    session: u64,
    preview: Option<super::WorktreeReview>,
    repo_dir: PathBuf,
    branch: String,
    intent: Option<BranchIntent>,
    requested_agent: AgentPreset,
) -> Result<(), RpcError> {
    let (cols, rows) = (DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS);
    let options = provision_options(requested_agent, cols, rows);
    let (workspace, outcomes) =
        match create_worktree_workspace(conn, repo_dir, branch, intent, options, preview).await {
            Ok(result) => result,
            Err(RpcError::Proto(error)) => {
                sink.emit(UiEvent::WorktreeSubmission {
                    session,
                    result: Err(worktree_error_message(&error)),
                });
                return Ok(());
            }
            Err(error) => return Err(error),
        };
    sink.emit(UiEvent::WorktreeSubmission {
        session,
        result: Ok(workspace.clone()),
    });
    if let Some(outcomes) = outcomes {
        publish_provisioned(conn, sink, workspace, outcomes).await
    } else {
        publish_legacy_workspace_panes(conn, sink, workspace, requested_agent, cols, rows).await
    }
}

async fn create_worktree_workspace(
    conn: &RpcConnection,
    repo_dir: PathBuf,
    branch: String,
    intent: Option<BranchIntent>,
    options: PaneProvisionOptions,
    preview: Option<super::WorktreeReview>,
) -> Result<(WorkspaceInfo, Option<Vec<PaneProvisionOutcome>>), RpcError> {
    let (intent, retry_existing) = (intent.unwrap_or(BranchIntent::Create), intent.is_none());
    if let Some(super::WorktreeReview::Target { target, preview }) = preview {
        if !conn.capabilities.worktree_target_supported {
            return Err(typed_actions::unexpected("worktree target preview"));
        }
        let response = conn
            .call(ClientMessage::CreatePreviewedWorktreeV2 {
                repo_dir,
                branch,
                target,
                preview,
                options: Some(options),
                env: HashMap::new(),
            })
            .await?;
        let ResponsePayload::WorktreeProvisioned(provisioned) = response else {
            return Err(typed_actions::unexpected("worktree creation"));
        };
        let workspace = load_workspace(conn, provisioned.workspace_id).await?;
        return Ok((workspace, Some(provisioned.outcomes)));
    }
    if let Some(super::WorktreeReview::Destination(destination)) = preview {
        if !conn.capabilities.worktree_preview_supported {
            return Err(typed_actions::unexpected("worktree preview"));
        }
        let create = |create_branch| {
            conn.call(ClientMessage::CreatePreviewedWorktree {
                repo_dir: repo_dir.clone(),
                branch: branch.clone(),
                create_branch,
                destination: destination.clone(),
                options: options.clone(),
            })
        };
        let result = match create(intent == BranchIntent::Create).await {
            Err(ref error) if retry_existing && branch_already_exists(error, &branch) => {
                create(false).await?
            }
            result => result?,
        };
        let ResponsePayload::WorktreeProvisioned(provisioned) = result else {
            return Err(typed_actions::unexpected("worktree creation"));
        };
        let workspace = load_workspace(conn, provisioned.workspace_id).await?;
        return Ok((workspace, Some(provisioned.outcomes)));
    }
    if conn.supports("worktree.create") {
        let result = provision_result(
            conn,
            ActionV2::CreateWorktree {
                repo_dir: repo_dir.clone(),
                branch: branch.clone(),
                intent,
                options: options.clone(),
            },
        )
        .await;
        let provisioned = match result {
            Err(ref error) if retry_existing && branch_already_exists(error, &branch) => {
                provision_result(
                    conn,
                    ActionV2::CreateWorktree {
                        repo_dir,
                        branch,
                        intent: BranchIntent::Existing,
                        options,
                    },
                )
                .await?
            }
            result => result?,
        };
        let workspace = load_workspace(conn, provisioned.workspace_id).await?;
        return Ok((workspace, Some(provisioned.outcomes)));
    }
    let first_attempt = conn
        .call(ClientMessage::CreateWorktreeWorkspace {
            repo_dir: repo_dir.clone(),
            branch: branch.clone(),
            create_branch: intent == BranchIntent::Create,
            env: HashMap::new(),
        })
        .await;

    let response = match first_attempt {
        Err(ref error) if retry_existing && branch_already_exists(error, &branch) => {
            conn.call(ClientMessage::CreateWorktreeWorkspace {
                repo_dir,
                branch,
                create_branch: false,
                env: HashMap::new(),
            })
            .await?
        }
        other => other?,
    };

    match response {
        ResponsePayload::WorkspaceCreated(workspace) => Ok((workspace, None)),
        _ => Err(typed_actions::unexpected("worktree creation")),
    }
}

fn worktree_git_failure(error: &ProtoError) -> Option<&str> {
    let ProtoError::InvalidRequest(message) = error else {
        return None;
    };
    let (_, stderr) = message
        .strip_prefix("git worktree add failed (")?
        .split_once("): ")?;
    // Skip Git's progress output but keep the recovery instructions following the fatal line.
    stderr
        .strip_prefix("fatal: ")
        .or_else(|| stderr.split_once("\nfatal: ").map(|(_, detail)| detail))
}

fn worktree_error_message(error: &ProtoError) -> String {
    worktree_git_failure(error).map_or_else(|| error.to_string(), str::to_owned)
}

fn branch_already_exists(error: &RpcError, branch: &str) -> bool {
    let RpcError::Proto(error) = error else {
        return false;
    };
    worktree_git_failure(error)
        .and_then(|detail| detail.lines().next())
        .is_some_and(|line| line == format!("a branch named '{branch}' already exists"))
}

async fn publish_legacy_workspace_panes(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    ws: WorkspaceInfo,
    requested_agent: AgentPreset,
    cols: u16,
    rows: u16,
) -> Result<(), RpcError> {
    let workspace_id = ws.id;
    let result = spawn_workspace_panes(conn, sink, &ws, requested_agent, cols, rows).await;
    sink.emit(UiEvent::WorkspacePanesEnsured {
        workspace_id,
        complete: result.is_ok(),
    });
    result
}

pub(super) async fn load_workspace(
    conn: &RpcConnection,
    workspace_id: WorkspaceId,
) -> Result<WorkspaceInfo, RpcError> {
    if conn.supports("workspace.state") {
        let response = typed_actions::rpc_value(
            conn.action(ActionV2::WorkspaceState { workspace_id })
                .await?,
        )?;
        return match response {
            ResponsePayload::WorkspaceResolved(workspace) if workspace.id == workspace_id => {
                Ok(workspace)
            }
            _ => Err(typed_actions::unexpected("workspace.state")),
        };
    }
    let ResponsePayload::Workspaces(workspaces) = conn.call(ClientMessage::ListWorkspaces).await?
    else {
        return Err(RpcError::Proto(ProtoError::Internal(
            "unexpected ListWorkspaces response".into(),
        )));
    };
    workspaces
        .into_iter()
        .find(|workspace| workspace.id == workspace_id)
        .ok_or(RpcError::Proto(ProtoError::WorkspaceNotFound(workspace_id)))
}

pub(super) async fn ensure_workspace_panes(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    default_agent: AgentPreset,
    manifest: Option<WorkspaceManifest>,
    cols: u16,
    rows: u16,
) -> Result<(), RpcError> {
    if conn.supports("workspace.provision") {
        let action = ActionV2::ProvisionWorkspace {
            workspace_id,
            options: provision_options(default_agent, cols, rows),
        };
        let result = async {
            let provisioned = provision_result(conn, action).await?;
            let workspace = load_workspace(conn, workspace_id).await?;
            publish_provisioned(conn, sink, workspace, provisioned.outcomes).await
        }
        .await;
        if result.is_err() {
            sink.emit(UiEvent::WorkspacePanesEnsured {
                workspace_id,
                complete: false,
            });
        }
        return result;
    }
    let result = async {
        let mut ws = load_workspace(conn, workspace_id).await?;
        ws.manifest = ws.manifest.or(manifest);
        spawn_workspace_panes(conn, sink, &ws, default_agent, cols, rows).await
    }
    .await;
    sink.emit(UiEvent::WorkspacePanesEnsured {
        workspace_id,
        complete: result.is_ok(),
    });
    result
}

pub(super) fn emit_spawned_pane(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    mut summary: daedalus_proto::PaneSummary,
    legacy_preset: Option<AgentPreset>,
    select_tab: PaneSelection,
) {
    // A new daemon's missing preset represents an unrecognized executable. Older
    // daemons can omit the tag even when the launch command has a known preset.
    if !conn.capabilities.agent_launch_metadata_supported && summary.launch_preset.is_none() {
        summary.launch_preset = legacy_preset.map(|preset| preset.short_name().to_owned());
    }
    sink.emit(UiEvent::PaneSpawned {
        summary,
        select_tab,
    });
}

pub(super) async fn publish_pane(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    summary: daedalus_proto::PaneSummary,
    legacy_preset: Option<AgentPreset>,
    select_tab: PaneSelection,
) -> Result<(), RpcError> {
    let pane_id = summary.id;
    emit_spawned_pane(conn, sink, summary, legacy_preset, select_tab);
    if let ResponsePayload::Snapshot(snapshot) =
        conn.call(ClientMessage::GetSnapshot { pane_id }).await?
    {
        sink.emit(UiEvent::Snapshot(snapshot));
    }
    Ok(())
}

async fn spawn_workspace_panes(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    ws: &WorkspaceInfo,
    requested_agent: AgentPreset,
    cols: u16,
    rows: u16,
) -> Result<(), RpcError> {
    // Older daemons expose only the empty/nonempty distinction and the SpawnPane RPC.
    if !ws.needs_default_panes() {
        for pane in &ws.panes {
            publish_pane(conn, sink, pane.clone(), None, PaneSelection::Unspecified).await?;
        }
        return Ok(());
    }
    let uses_ensure = ws.default_panes_pending.is_some();
    let client_retries_fallback =
        !uses_ensure || !conn.capabilities.default_pane_fallback_supported;
    for (role, command, mut agent_preset) in
        resolve_pane_launch_specs(requested_agent, ws.manifest.as_ref())
    {
        let ensure = |command| {
            conn.call(if uses_ensure {
                ClientMessage::EnsureDefaultPane {
                    workspace_id: ws.id,
                    role,
                    command,
                    cols,
                    rows,
                }
            } else {
                ClientMessage::SpawnPane {
                    workspace_id: ws.id,
                    role,
                    command,
                    shell: None,
                    cols,
                    rows,
                    env: HashMap::new(),
                }
            })
        };
        let mut retried_error = None;
        let response = match ensure(command.clone()).await {
            Err(RpcError::Proto(ProtoError::SpawnFailed(err)))
                if client_retries_fallback && command.is_some() =>
            {
                // Older daemons still rely on the client to retry without a requested command.
                retried_error = Some(err);
                ensure(None).await?
            }
            other => other?,
        };
        let (summary, select_tab) = match response {
            ResponsePayload::PaneSpawned(mut summary) => {
                let daemon_fallback = summary.default_shell_fallback.take();
                if let Some(err) = daemon_fallback.as_ref().or(retried_error.as_ref()) {
                    let started_shell = daemon_fallback.is_some()
                        || !uses_ensure
                        || summary.launch_preset.as_deref() == Some("shell");
                    let outcome = if started_shell {
                        "started a shell"
                    } else {
                        "started the pane after retry"
                    };
                    sink.emit(UiEvent::Toast {
                        message: format!("Failed to start {role} command ({err}); {outcome}"),
                        is_error: true,
                    });
                    if role == PaneRole::Agent {
                        agent_preset = started_shell.then_some(AgentPreset::Shell);
                    }
                }
                let select_tab = if role == PaneRole::Agent {
                    PaneSelection::Select
                } else {
                    PaneSelection::Unspecified
                };
                (summary, select_tab)
            }
            ResponsePayload::DefaultPaneExisting(Some(summary)) => {
                // Another client may have chosen a different preset.
                agent_preset = None;
                (summary, PaneSelection::Unspecified)
            }
            ResponsePayload::DefaultPaneExisting(None) => continue,
            _ => {
                return Err(RpcError::Proto(ProtoError::Internal(
                    "unexpected EnsureDefaultPane response".into(),
                )));
            }
        };
        publish_pane(conn, sink, summary, agent_preset, select_tab).await?;
    }

    Ok(())
}

type PaneLaunchSpec = (PaneRole, Option<Vec<String>>, Option<AgentPreset>);

fn resolve_pane_launch_specs(
    requested_agent: AgentPreset,
    manifest: Option<&WorkspaceManifest>,
) -> [PaneLaunchSpec; 3] {
    let targets = daedalus_proto::project::manifest_launch_targets(
        manifest,
        Some(requested_agent.short_name()),
    );
    let agent = targets.launch_preset.and_then(AgentPreset::from_cli_name);
    targets.roles.map(|(role, target)| {
        (
            role,
            target.into_command(),
            if role == PaneRole::Agent { agent } else { None },
        )
    })
}

pub(super) fn workspace_name_from_dir(dir: &Path) -> String {
    dir.file_name()
        .and_then(|name| name.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("workspace")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::super::{
        UiCommand, handle_command,
        test_support::{NoopSink, ipc_pair},
    };
    use super::*;
    use daedalus_proto::{Request, ServerMessage, read_frame, write_frame};
    use std::time::Duration;
    #[test]
    fn workspace_name_extracts_basename_or_fallback() {
        assert_eq!(
            workspace_name_from_dir(Path::new("/home/tim/daedalus")),
            "daedalus"
        );
        assert_eq!(workspace_name_from_dir(Path::new("/")), "workspace");
        assert_eq!(workspace_name_from_dir(Path::new("")), "workspace");
    }

    fn pending_workspace(default_panes_pending: Option<bool>, argv: Vec<String>) -> WorkspaceInfo {
        WorkspaceInfo {
            id: WorkspaceId::new(),
            name: "test".into(),
            root_dir: PathBuf::new(),
            slot_index: 0,
            injected_env: HashMap::new(),
            panes: vec![],
            port_offset: 0,
            compose_project_name: None,
            compose_teardown_available: None,
            git_branch: None,
            git_status: None,
            bound_ports: vec![],
            containers: vec![],
            external_statuses: vec![],
            manifest: Some(WorkspaceManifest {
                agent_command: Some(argv),
                ..Default::default()
            }),
            project: Default::default(),
            setup: None,
            default_panes_pending,
            stopped: false,
        }
    }

    async fn check_provisioning_request(default_panes_pending: Option<bool>) {
        let (client, mut server) = ipc_pair().await;
        let sink: Arc<dyn UiEventSink> = Arc::new(NoopSink);
        let conn = RpcConnection::new(client, sink.clone());
        let command = vec!["agent-only-installed-on-daemon-82f52".to_owned()];
        let ws = pending_workspace(default_panes_pending, command.clone());
        let request = async {
            let req = read_frame::<_, Request>(&mut server)
                .await
                .unwrap()
                .unwrap();
            match req.payload {
                ClientMessage::EnsureDefaultPane {
                    role: PaneRole::Agent,
                    command: Some(argv),
                    ..
                } if default_panes_pending.is_some() => assert_eq!(argv, command),
                ClientMessage::SpawnPane {
                    role: PaneRole::Agent,
                    command: Some(argv),
                    ..
                } if default_panes_pending.is_none() => assert_eq!(argv, command),
                other => panic!("unexpected provisioning request {other:?}"),
            }
            drop(server);
        };
        let spawn = spawn_workspace_panes(&conn, &sink, &ws, AgentPreset::Shell, 80, 24);
        let (result, ()) = tokio::join!(spawn, request);
        assert!(matches!(result, Err(RpcError::Disconnected)));
        conn.close().await;
    }

    #[tokio::test]
    async fn provisioning_sends_daemon_only_executable() {
        check_provisioning_request(Some(true)).await;
    }

    #[tokio::test]
    async fn provisioning_uses_spawn_with_a_legacy_daemon() {
        check_provisioning_request(None).await;
    }

    #[tokio::test]
    async fn provisioning_retries_in_client_only_when_daemon_does_not_own_fallback() {
        for (pending, supported) in [(Some(true), true), (Some(true), false), (None, false)] {
            let (client, mut server) = ipc_pair().await;
            let sink: Arc<dyn UiEventSink> = Arc::new(NoopSink);
            let mut conn = RpcConnection::new(client, sink.clone());
            conn.capabilities.default_pane_fallback_supported = supported;
            let ws = pending_workspace(pending, vec!["missing-agent".to_owned()]);
            let spawn = async {
                let result =
                    spawn_workspace_panes(&conn, &sink, &ws, AgentPreset::Shell, 80, 24).await;
                assert!(matches!(
                    result,
                    Err(RpcError::Proto(ProtoError::SpawnFailed(_)))
                ));
                conn.close().await;
            };
            let peer = async {
                let expected_commands = if supported {
                    &[Some("missing-agent")][..]
                } else {
                    &[Some("missing-agent"), None]
                };
                for expected_command in expected_commands {
                    let req = read_frame::<_, Request>(&mut server)
                        .await
                        .unwrap()
                        .unwrap();
                    let command = match req.payload {
                        ClientMessage::EnsureDefaultPane { command, .. } if pending.is_some() => {
                            command
                        }
                        ClientMessage::SpawnPane { command, .. } if pending.is_none() => command,
                        other => panic!("unexpected request {other:?}"),
                    };
                    match expected_command {
                        Some(program) => assert_eq!(command.unwrap(), [*program]),
                        None => assert!(command.is_none()),
                    }
                    write_frame(
                        &mut server,
                        &ServerMessage::Response {
                            id: req.id,
                            result: Err(ProtoError::SpawnFailed("missing command or shell".into())),
                        },
                    )
                    .await
                    .unwrap();
                }
                assert!(
                    read_frame::<_, Request>(&mut server)
                        .await
                        .unwrap()
                        .is_none()
                );
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(spawn, peer);
            })
            .await
            .expect("waiting for default provisioning requests");
        }
    }

    #[tokio::test]
    async fn failed_replacement_sends_the_reviewed_command_and_preserves_old_pane() {
        let workspace_id = WorkspaceId::new();
        let old_pane_id = PaneId::new();
        let saved_argv = vec!["codex".into(), "--profile".into(), "safe defaults".into()];
        let preset = UiCommand::ReplaceAgentPreset {
            workspace_id,
            old_pane_id: Some(old_pane_id),
            preset: AgentPreset::Agy,
            cols: 80,
            rows: 24,
            navigation: 0,
        };
        let saved = UiCommand::ReplaceSavedAgent {
            workspace_id,
            old_pane_id: Some(old_pane_id),
            assignment: daedalus_proto::Assignment {
                id: "review".into(),
                name: "Code reviewer".into(),
                role: PaneRole::Agent,
                argv: saved_argv.clone(),
            },
            cols: 80,
            rows: 24,
            navigation: 0,
        };
        for (command, expected_argv) in [(preset, vec!["agy".into()]), (saved, saved_argv)] {
            let (client, mut server) = ipc_pair().await;
            let sink: Arc<dyn UiEventSink> = Arc::new(NoopSink);
            let conn = RpcConnection::new(client, sink.clone());
            let peer = async {
                let req = tokio::time::timeout(
                    Duration::from_secs(2),
                    read_frame::<_, Request>(&mut server),
                )
                .await
                .expect("replacement not sent to daemon")
                .unwrap()
                .unwrap();
                assert!(matches!(req.payload, ClientMessage::ReplaceAgentPane {
                    workspace_id: workspace, old_pane_id: Some(old), command: Some(argv), cols: 80, rows: 24,
                } if workspace == workspace_id && old == old_pane_id && argv == expected_argv));
                write_frame(
                    &mut server,
                    &ServerMessage::Response {
                        id: req.id,
                        result: Err(ProtoError::SpawnFailed("missing on daemon".into())),
                    },
                )
                .await
                .unwrap();
                assert!(
                    read_frame::<_, Request>(&mut server)
                        .await
                        .unwrap()
                        .is_none()
                );
            };
            let replace = async {
                assert!(matches!(
                    handle_command(&conn, &sink, command).await,
                    Err(RpcError::Proto(ProtoError::SpawnFailed(_)))
                ));
                conn.close().await;
            };
            tokio::join!(replace, peer);
        }
    }

    #[tokio::test]
    async fn custom_terminal_completes_after_spawn_even_when_the_snapshot_is_unavailable() {
        struct Events(std::sync::mpsc::Sender<UiEvent>);
        impl UiEventSink for Events {
            fn emit(&self, event: UiEvent) {
                self.0.send(event).unwrap();
            }
        }

        let (client, mut server) = ipc_pair().await;
        let (tx, rx) = std::sync::mpsc::channel();
        let sink: Arc<dyn UiEventSink> = Arc::new(Events(tx));
        let conn = RpcConnection::new(client, sink.clone());
        let workspace_id = WorkspaceId::new();
        let pane_id = PaneId::new();
        let ticket = uuid::Uuid::new_v4();
        let summary = daedalus_proto::PaneSummary {
            assignment_id: None,
            id: pane_id,
            workspace_id,
            role: PaneRole::Runner,
            status: daedalus_proto::PaneStatus::Idle,
            cols: 80,
            rows: 24,
            cwd: None,
            last_exit_code: None,
            has_failure_trace: false,
            pinned: false,
            program_status: None,
            agent_state: None,
            tab_activity: None,
            launch_preset: None,
            session_name: None,
            default_shell_fallback: None,
        };
        let command = UiCommand::CustomTerminalLaunch {
            workspace_id,
            old_pane_id: None,
            role: PaneRole::Runner,
            options: crate::ui_commands::TerminalLaunchOptions {
                command: Some(vec!["local-check".into(), "with spaces".into(), "".into()]),
                shell: Some("/bin/sh".into()),
                env: HashMap::from([("MODE".into(), "local review".into())]),
            },
            ticket,
            cols: 80,
            rows: 24,
            navigation: 17,
        };
        let peer = async {
            let req = read_frame::<_, Request>(&mut server)
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(req.payload, ClientMessage::SpawnPane {
                workspace_id: workspace, role: PaneRole::Runner, command: Some(argv),
                shell: Some(shell), env, cols: 80, rows: 24,
            } if workspace == workspace_id && argv == ["local-check", "with spaces", ""]
                && shell == "/bin/sh" && env == HashMap::from([("MODE".into(), "local review".into())])));
            write_frame(
                &mut server,
                &ServerMessage::Response {
                    id: req.id,
                    result: Ok(ResponsePayload::PaneSpawned(summary)),
                },
            )
            .await
            .unwrap();
            let req = read_frame::<_, Request>(&mut server)
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(req.payload, ClientMessage::GetSnapshot { pane_id: id } if id == pane_id)
            );
            write_frame(
                &mut server,
                &ServerMessage::Response {
                    id: req.id,
                    result: Err(ProtoError::PaneNotFound(pane_id)),
                },
            )
            .await
            .unwrap();
        };
        let launch = handle_command(&conn, &sink, command);
        let (result, ()) =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(launch, peer) })
                .await
                .unwrap();
        assert!(matches!(
            result,
            Err(RpcError::Proto(ProtoError::PaneNotFound(_)))
        ));
        assert!(matches!(rx.try_recv().unwrap(), UiEvent::PaneSpawned {
            summary, select_tab: PaneSelection::IfCurrent(17),
        } if summary.id == pane_id));
        assert!(
            matches!(rx.try_recv().unwrap(), UiEvent::CustomTerminalLaunchFinished {
            ticket: id, result: Ok(()),
        } if id == ticket)
        );
        assert!(rx.try_recv().is_err());
        conn.close().await;
    }

    #[test]
    fn worktree_retry_requires_the_requested_branch_conflict() {
        let failure = |stderr: &str| {
            RpcError::Proto(ProtoError::InvalidRequest(format!(
                "git worktree add failed (exit status: 128): {stderr}"
            )))
        };
        let conflict = failure(
            "Preparing worktree (new branch 'topic')\nfatal: a branch named 'topic' already exists",
        );
        assert!(branch_already_exists(&conflict, "topic"));
        assert!(!branch_already_exists(&conflict, "other"));
        assert!(!branch_already_exists(
            &failure("fatal: '/tmp/topic' already exists"),
            "topic"
        ));
        assert!(!branch_already_exists(
            &failure("fatal: cannot lock ref\nhint: a branch named 'topic' already exists"),
            "topic"
        ));
    }

    #[test]
    fn worktree_errors_keep_recovery_instructions() {
        let detail = "branch is already checked out\nhint: inspect worktrees\nthen retry";
        let error = ProtoError::InvalidRequest(format!(
            "git worktree add failed (exit status: 128): Preparing worktree\nfatal: {detail}"
        ));
        assert_eq!(worktree_error_message(&error), detail);
        let other = ProtoError::InvalidRequest("invalid path\nfatal: unrelated".into());
        assert_eq!(worktree_error_message(&other), other.to_string());
    }

    #[test]
    fn resolve_pane_launch_specs_honors_manifest_commands() {
        let manifest = WorkspaceManifest {
            agent_preset: Some("claude".to_string()),
            agent_command: Some(vec!["claude".to_string(), "--fast".to_string()]),
            service_command: Some(vec![
                "docker".to_string(),
                "compose".to_string(),
                "up".to_string(),
            ]),
            runner_command: Some(vec!["cargo".to_string(), "test".to_string()]),
            actions: Vec::new(),
            ..Default::default()
        };

        let specs = resolve_pane_launch_specs(AgentPreset::Shell, Some(&manifest));
        assert_eq!(
            specs[0],
            (
                PaneRole::Agent,
                Some(vec!["claude".to_string(), "--fast".to_string()]),
                Some(AgentPreset::Claude),
            )
        );
        assert_eq!(
            specs[1],
            (
                PaneRole::Service,
                Some(vec![
                    "docker".to_string(),
                    "compose".to_string(),
                    "up".to_string()
                ]),
                None,
            )
        );
        assert_eq!(
            specs[2],
            (
                PaneRole::Runner,
                Some(vec!["cargo".to_string(), "test".to_string()]),
                None,
            )
        );
    }
}
