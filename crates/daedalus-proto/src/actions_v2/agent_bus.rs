use super::ActionRequest;
use crate::WorkspaceId;
use crate::agent_bus::Request;
use std::ops::ControlFlow;

// Each pair carries the same fields. Keep their names and both conversion
// directions in one table so a request change cannot update just one side.
macro_rules! agent_bus_actions {
    ($($request:ident $({ $($field:ident),+ })? => $action:ident),+ $(,)?) => {
        impl ActionRequest {
            /// Upgrade a standalone AgentBus request to its typed equivalent.
            pub fn from_agent_bus(workspace_id: WorkspaceId, request: Request) -> Self {
                match request {
                    $(Request::$request $({ $($field),+ })? => Self::$action {
                        workspace_id, $($($field),+)?
                    },)+
                }
            }

            /// Recover a standalone AgentBus request, or return the original typed action.
            pub fn into_agent_bus(self) -> ControlFlow<Self, (WorkspaceId, Request)> {
                match self {
                    $(Self::$action { workspace_id, $($($field),+)? } => {
                        ControlFlow::Continue((workspace_id, Request::$request $({ $($field),+ })?))
                    },)+
                    other => ControlFlow::Break(other),
                }
            }
        }
    };
}

agent_bus_actions! {
    Join { name, pane, model, client, deliver_brief } => AgentJoin,
    Leave { name } => AgentLeave,
    SelectOrchestrator { name } => AgentSelectOrchestrator,
    List => AgentList,
    Board => AgentBoard,
    SetApprovalMode { mode } => AgentSetApprovalMode,
    Dispatch { from, to, goal, done_when, artifacts } => AgentDispatch,
    Approve { task } => AgentApprove,
    Reject { task } => AgentReject,
    Claim { name } => AgentClaim,
    Finish { name, task, outcome, result } => AgentFinish,
    Cancel { from, task } => AgentCancel,
    Send { from, to, text } => AgentSend,
    Inbox { name, after } => AgentInbox,
    Timeline { after } => AgentTimeline,
    SetNudges { name, enabled } => AgentSetNudges,
    ReadInbox { name } => AgentReadInbox,
}
