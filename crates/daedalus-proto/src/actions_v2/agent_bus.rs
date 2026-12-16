use super::ActionRequest;
use crate::WorkspaceId;
use crate::agent_bus::Request;
use std::ops::ControlFlow;

// Each pair carries the same fields. Keep their names and both conversion
// directions in one table so a request change cannot update just one side.
// Join is spelled out inside the macro: its typed `deliver_brief` is optional so
// older callers that send only a name and a pane keep working.
macro_rules! agent_bus_actions {
    ($($request:ident $({ $($field:ident),+ })? => $action:ident),+ $(,)?) => {
        impl ActionRequest {
            /// Upgrade a standalone AgentBus request to its typed equivalent.
            pub fn from_agent_bus(workspace_id: WorkspaceId, request: Request) -> Self {
                match request {
                    Request::Join { name, pane, model, client, deliver_brief } => Self::AgentJoin {
                        workspace_id, name, pane, model, client, deliver_brief: Some(deliver_brief),
                    },
                    $(Request::$request $({ $($field),+ })? => Self::$action {
                        workspace_id, $($($field),+)?
                    },)+
                }
            }

            /// Recover a standalone AgentBus request, or return the original typed action.
            pub fn into_agent_bus(self) -> ControlFlow<Self, (WorkspaceId, Request)> {
                match self {
                    Self::AgentJoin { workspace_id, name, pane, model, client, deliver_brief } => {
                        ControlFlow::Continue((workspace_id, Request::Join {
                            name, pane, model, client, deliver_brief: deliver_brief.unwrap_or(false),
                        }))
                    },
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
    PeekInbox { pane } => AgentPeekInbox,
    Inbox { name, after } => AgentInbox,
    Timeline { after } => AgentTimeline,
    SetNudges { name, enabled } => AgentSetNudges,
    ReadInbox { name } => AgentReadInbox,
    RequestAgent { from, role, client, model, reason } => AgentRequest,
}
