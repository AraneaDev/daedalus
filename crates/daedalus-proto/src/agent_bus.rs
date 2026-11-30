use crate::PaneId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    Join {
        name: String,
        pane: PaneId,
    },
    Leave {
        name: String,
    },
    SelectOrchestrator {
        name: String,
    },
    List,
    Board,
    SetApprovalMode {
        mode: ApprovalMode,
    },
    Dispatch {
        from: String,
        to: String,
        goal: String,
        done_when: String,
        artifacts: Vec<String>,
    },
    Approve {
        task: Uuid,
    },
    Reject {
        task: Uuid,
    },
    Claim {
        name: String,
    },
    Finish {
        name: String,
        task: Uuid,
        outcome: Outcome,
        result: String,
    },
    Cancel {
        from: String,
        task: Uuid,
    },
    Send {
        from: String,
        to: String,
        text: String,
    },
    Inbox {
        name: String,
        after: u64,
    },
    Timeline {
        after: u64,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    #[default]
    RequireApproval,
    AutoStart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participant {
    pub name: String,
    pub pane: PaneId,
    pub online: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: Uuid,
    pub from: String,
    pub to: String,
    pub goal: String,
    pub done_when: String,
    pub artifacts: Vec<String>,
    pub claimed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Board {
    pub orchestrator: Option<String>,
    pub participants: Vec<Participant>,
    pub mode: ApprovalMode,
    pub proposals: Vec<Task>,
    pub tasks: Vec<Task>,
    /// Participants whose persisted managed attempt prevents a standalone claim.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub managed_busy: Vec<String>,
    /// Recent workspace events in chronological order.
    pub recent: Vec<Event>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub sequence: u64,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    Joined {
        name: String,
        pane: PaneId,
    },
    ParticipantLeft {
        name: String,
    },
    OrchestratorSelected {
        name: String,
    },
    ApprovalModeChanged {
        mode: ApprovalMode,
    },
    TaskProposed {
        task: Task,
    },
    TaskRejected {
        task: Uuid,
        to: String,
    },
    TaskDispatched {
        task: Task,
    },
    TaskClaimed {
        name: String,
        task: Uuid,
    },
    TaskFinished {
        name: String,
        task: Uuid,
        outcome: Outcome,
        result: String,
    },
    TaskCancelled {
        by: String,
        task: Uuid,
        to: String,
    },
    Message {
        from: String,
        to: String,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventPage {
    pub cursor: u64,
    pub gap: bool,
    pub events: Vec<Event>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Updated {
        sequence: u64,
    },
    Members {
        orchestrator: Option<String>,
        participants: Vec<Participant>,
    },
    Board(Board),
    Proposed {
        task: Task,
    },
    Dispatched {
        task: Task,
    },
    Claimed {
        task: Option<Task>,
    },
    Inbox {
        tasks: Vec<Task>,
        messages: EventPage,
    },
    Timeline {
        page: EventPage,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_agent_board_payload_defaults_to_no_managed_occupancy() {
        let payload = serde_json::json!({
            "kind": "board",
            "orchestrator": null,
            "participants": [],
            "mode": "require_approval",
            "proposals": [],
            "tasks": [],
            "recent": []
        });
        let reply = Reply::Board(Board::default());
        assert_eq!(
            serde_json::from_value::<Reply>(payload.clone()).unwrap(),
            reply
        );
        let encoded = rmp_serde::to_vec_named(&payload).unwrap();
        assert_eq!(rmp_serde::from_slice::<Reply>(&encoded).unwrap(), reply);
        assert_eq!(serde_json::to_value(reply).unwrap(), payload);
    }
}
