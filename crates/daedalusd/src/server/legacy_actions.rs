//! Attribution for unversioned product RPCs. Shared services do the state changes.

use crate::registry::Registry;
use daedalus_proto::actions_v2::ActionKind;
use daedalus_proto::agent_bus::Request as BusRequest;
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId};

pub(super) struct LegacyMutation {
    action: ActionKind,
    workspace: Option<WorkspaceId>,
    expected_revision: Option<u64>,
}

impl LegacyMutation {
    pub(super) async fn identify(registry: &Registry, msg: &ClientMessage) -> Option<Self> {
        use ClientMessage::*;
        let (action, workspace) = match msg {
            CreateManualWorkspace { .. } => (ActionKind::CreateManualWorkspace, None),
            CreateWorkspace { .. } => (ActionKind::CreateWorkspaceOnly, None),
            CreateWorktreeWorkspace { .. } => (ActionKind::CreateWorktree, None),
            SpawnLabeledPane { workspace_id, .. } | SpawnPane { workspace_id, .. } => {
                (ActionKind::SpawnPane, Some(*workspace_id))
            }
            EnsureDefaultPane { workspace_id, .. } => {
                (ActionKind::ProvisionWorkspace, Some(*workspace_id))
            }
            ReplaceAgentPane { workspace_id, .. } => {
                (ActionKind::ReplaceAgent, Some(*workspace_id))
            }
            LaunchRunnerAssignment { workspace_id, .. } => {
                (ActionKind::LaunchRunner, Some(*workspace_id))
            }
            SendInput { data, .. } | Paste { data, .. } if data.is_empty() => return None,
            ClosePane { pane_id }
            | GuardedInput { pane_id, .. }
            | StartShellAgent { pane_id, .. }
            | SendObserved { pane_id, .. }
            | SendInput { pane_id, .. }
            | Paste { pane_id, .. } => {
                let action = match msg {
                    ClosePane { .. } => ActionKind::ClosePane,
                    SendInput { .. } => ActionKind::TerminalBytes,
                    StartShellAgent { .. } => ActionKind::TerminalBytes,
                    SendObserved { .. } | GuardedInput { .. } | Paste { .. } => {
                        ActionKind::TerminalPaste
                    }
                    _ => unreachable!("matched terminal mutations"),
                };
                (
                    action,
                    Some(registry.get_pane(*pane_id).await.ok()?.workspace_id()),
                )
            }
            RunWorkspaceAction { workspace_id, .. } => {
                (ActionKind::RunWorkspaceAction, Some(*workspace_id))
            }
            UpdateWorkbench { workspace_id, .. } | SeedLegacyWorkbench { workspace_id, .. } => {
                (ActionKind::UpdateSettings, Some(*workspace_id))
            }
            UpdateWidgetTemplates { .. } => (ActionKind::UpdateTemplates, None),
            ApplyWorkspaceImport { workspace_id, .. } => {
                (ActionKind::ApplyImport, Some(*workspace_id))
            }
            ApplyWorkspaceCreation { .. } => (ActionKind::ApplyCreation, None),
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

pub(super) fn bus_mutation_kind(request: &BusRequest) -> Option<ActionKind> {
    let action = match request {
        BusRequest::Join { .. } => ActionKind::AgentJoin,
        BusRequest::Leave { .. } => ActionKind::AgentLeave,
        BusRequest::SelectOrchestrator { .. } => ActionKind::AgentSelectOrchestrator,
        BusRequest::SetApprovalMode { .. } => ActionKind::AgentSetApprovalMode,
        BusRequest::Dispatch { .. } => ActionKind::AgentDispatch,
        BusRequest::Approve { .. } => ActionKind::AgentApprove,
        BusRequest::Reject { .. } => ActionKind::AgentReject,
        BusRequest::Claim { .. } => ActionKind::AgentClaim,
        BusRequest::Finish { .. } => ActionKind::AgentFinish,
        BusRequest::Cancel { .. } => ActionKind::AgentCancel,
        BusRequest::Send { .. } => ActionKind::AgentSend,
        BusRequest::SetNudges { .. } => ActionKind::AgentSetNudges,
        BusRequest::RequestAgent { .. } => ActionKind::AgentRequest,
        _ => return None,
    };
    Some(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_request_is_logged_as_the_agent_request_action() {
        let request = BusRequest::RequestAgent {
            from: "lead".into(),
            role: "docs".into(),
            client: daedalus_proto::agent_team::AgentClient::Claude,
            model: None,
            reason: "Docs need their own agent.".into(),
        };
        assert_eq!(bus_mutation_kind(&request), Some(ActionKind::AgentRequest));
        assert_eq!(bus_mutation_kind(&BusRequest::Board), None);
    }
}
