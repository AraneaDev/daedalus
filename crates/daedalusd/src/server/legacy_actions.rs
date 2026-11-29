//! Attribution for unversioned product RPCs. Shared services do the state changes.

use crate::registry::Registry;
use daedalus_proto::agent_bus::{Reply as BusReply, Request as BusRequest};
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId};

pub(super) struct LegacyMutation {
    action: &'static str,
    workspace: Option<WorkspaceId>,
    previous_agent_sequence: Option<u64>,
}

impl LegacyMutation {
    pub(super) async fn identify(registry: &Registry, msg: &ClientMessage) -> Option<Self> {
        use ClientMessage::*;
        let (action, workspace) = match msg {
            CreateManualWorkspace { .. } => ("workspace.create_manual", None),
            CreateWorkspace { .. } => ("workspace.create", None),
            CreateWorktreeWorkspace { .. } => ("worktree.create", None),
            CloseWorkspace { id, .. } => ("workspace.close", Some(*id)),
            SetProjectSetup { workspace_id, .. } => ("setup.save_and_launch", Some(*workspace_id)),
            SpawnPane { workspace_id, .. } => ("terminal.spawn", Some(*workspace_id)),
            EnsureDefaultPane { workspace_id, .. } => ("workspace.provision", Some(*workspace_id)),
            ReplaceAgentPane { workspace_id, .. } => {
                ("terminal.replace_agent", Some(*workspace_id))
            }
            LaunchRunnerAssignment { workspace_id, .. } => {
                ("setup.launch_runner", Some(*workspace_id))
            }
            ClosePane { pane_id }
            | SendInput { pane_id, .. }
            | Paste { pane_id, .. }
            | ResizePane { pane_id, .. } => {
                let action = match msg {
                    ClosePane { .. } => "terminal.close",
                    SendInput { .. } => "terminal.send_bytes",
                    Paste { .. } => "terminal.paste",
                    ResizePane { .. } => "terminal.resize",
                    _ => unreachable!("matched terminal mutations"),
                };
                (
                    action,
                    Some(registry.get_pane(*pane_id).await.ok()?.workspace_id()),
                )
            }
            RunWorkspaceAction { workspace_id, .. } => {
                ("workspace.run_manifest_action", Some(*workspace_id))
            }
            UpdateWorkbench { workspace_id, .. } | SeedLegacyWorkbench { workspace_id, .. } => {
                ("settings.update", Some(*workspace_id))
            }
            UpdateWidgetTemplates { .. } => ("widget.template.update", None),
            ApplyWorkspaceImport { workspace_id, .. } => {
                ("sharing.apply_import", Some(*workspace_id))
            }
            ApplyWorkspaceCreation { .. } => ("sharing.apply_creation", None),
            InvokeWidgetAction { workspace_id, .. } | ActivateWidget { workspace_id, .. } => {
                ("widget.activate", Some(*workspace_id))
            }
            GetWidgetResults {
                workspace_id,
                refresh: Some(_),
            } => ("widget.refresh", Some(*workspace_id)),
            AgentBus {
                workspace_id,
                request,
            } => (bus_mutation_id(request)?, Some(*workspace_id)),
            SetAgentState {
                pane_id,
                workspace_id,
                root_dir,
                ..
            } => {
                let id = match pane_id {
                    Some(pane_id) => Some(registry.get_pane(*pane_id).await.ok()?.workspace_id()),
                    None => resolve_workspace(registry, *workspace_id, root_dir.as_ref()).await,
                };
                ("status.set_agent", id)
            }
            PublishExternalStatus {
                workspace_id,
                root_dir,
                ..
            } => (
                "status.publish",
                resolve_workspace(registry, *workspace_id, root_dir.as_ref()).await,
            ),
            ClearExternalStatus {
                workspace_id,
                root_dir,
                ..
            } => (
                "status.clear",
                resolve_workspace(registry, *workspace_id, root_dir.as_ref()).await,
            ),
            _ => return None,
        };
        // Idempotent requests have a stable sequence on the board. Read it only
        // for the two legacy setters that can return the previous sequence.
        let previous_agent_sequence = if let AgentBus {
            workspace_id,
            request: BusRequest::SetApprovalMode { .. } | BusRequest::SelectOrchestrator { .. },
        } = msg
        {
            match registry
                .agent_bus(*workspace_id, BusRequest::Timeline { after: u64::MAX })
                .await
                .ok()
            {
                Some(BusReply::Timeline { page }) => Some(page.cursor),
                _ => None,
            }
        } else {
            None
        };
        Some(Self {
            action,
            workspace,
            previous_agent_sequence,
        })
    }

    pub(super) async fn record(
        self,
        registry: &Registry,
        reply: &ResponsePayload,
        origin: daedalus_proto::actions::ActionOrigin,
    ) {
        use ResponsePayload::*;
        let workspace = match reply {
            DefaultPaneExisting(_)
            | ProjectSetupConflict(_)
            | WorkbenchConflict(_)
            | WidgetLibraryConflict(_)
            | AgentBus(BusReply::Claimed { task: None }) => return,
            AgentBus(BusReply::Updated { sequence })
                if Some(*sequence) == self.previous_agent_sequence =>
            {
                return;
            }
            WorkspaceCreated(info) | WorkbenchCreated(info) => Some(info.id),
            _ => self.workspace,
        };
        registry.record_action(workspace, self.action, origin).await;
    }
}

pub(super) fn bus_mutation_id(request: &BusRequest) -> Option<&'static str> {
    Some(match request {
        BusRequest::Join { .. } => "agent.join",
        BusRequest::Leave { .. } => "agent.leave",
        BusRequest::SelectOrchestrator { .. } => "agent.select_orchestrator",
        BusRequest::SetApprovalMode { .. } => "agent.set_approval_mode",
        BusRequest::Dispatch { .. } => "agent.dispatch",
        BusRequest::Approve { .. } => "agent.approve",
        BusRequest::Reject { .. } => "agent.reject",
        BusRequest::Claim { .. } => "agent.claim",
        BusRequest::Finish { .. } => "agent.finish",
        BusRequest::Cancel { .. } => "agent.cancel",
        BusRequest::Send { .. } => "agent.send",
        _ => return None,
    })
}

async fn resolve_workspace(
    registry: &Registry,
    workspace: Option<WorkspaceId>,
    dir: Option<&std::path::PathBuf>,
) -> Option<WorkspaceId> {
    match (workspace, dir) {
        (Some(id), _) => Some(id),
        (None, Some(dir)) => registry
            .workspace_for_directory(dir.clone())
            .await
            .ok()
            .map(|info| info.id),
        (None, None) => None,
    }
}
