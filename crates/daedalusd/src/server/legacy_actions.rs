//! Attribution for unversioned product RPCs. Shared services do the state changes.

use crate::registry::Registry;
use daedalus_proto::agent_bus::Request as BusRequest;
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId};

pub(super) struct LegacyMutation {
    action: &'static str,
    workspace: Option<WorkspaceId>,
    expected_revision: Option<u64>,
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
            SendInput { data, .. } | Paste { data, .. } if data.is_empty() => return None,
            ClosePane { pane_id } | SendInput { pane_id, .. } | Paste { pane_id, .. } => {
                let action = match msg {
                    ClosePane { .. } => "terminal.close",
                    SendInput { .. } => "terminal.send_bytes",
                    Paste { .. } => "terminal.paste",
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
            _ => return None,
        };
        let expected_revision = match msg {
            UpdateWorkbench { revision, .. }
            | UpdateWidgetTemplates { revision, .. }
            | ApplyWorkspaceImport { revision, .. } => Some(*revision),
            _ => None,
        };
        Some(Self {
            action,
            workspace,
            expected_revision,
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
            | WidgetLibraryConflict(_) => return,
            Workbench(state) if Some(state.revision) == self.expected_revision => return,
            WidgetLibrary(library) if Some(library.revision) == self.expected_revision => return,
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
