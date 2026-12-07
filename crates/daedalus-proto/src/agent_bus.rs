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

impl Request {
    /// Whether this request changes bus state, as opposed to reading it.
    pub fn is_write(&self) -> bool {
        !matches!(
            self,
            Self::List | Self::Board | Self::Inbox { .. } | Self::Timeline { .. }
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    #[default]
    RequireApproval,
    AutoStart,
}

impl ApprovalMode {
    /// Every mode, in declaration order.
    pub const ALL: [Self; 2] = [Self::RequireApproval, Self::AutoStart];

    /// The name of the approval policy this mode sets.
    pub const fn label(self) -> &'static str {
        match self {
            Self::RequireApproval => "Require approval",
            Self::AutoStart => "Direct dispatch",
        }
    }

    /// The text of the button that sends a task under this mode.
    pub const fn submit_label(self) -> &'static str {
        match self {
            Self::RequireApproval => "Propose task",
            Self::AutoStart => "Dispatch task",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Blocked,
}

impl Outcome {
    /// Every outcome, in declaration order.
    pub const ALL: [Self; 2] = [Self::Completed, Self::Blocked];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Completed => "Completed",
            Self::Blocked => "Blocked",
        }
    }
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

/// Where a task sits on the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskStage {
    Proposal,
    Queued,
    Claimed,
}

impl Board {
    pub fn participant_online(&self, name: &str) -> bool {
        self.participants
            .iter()
            .any(|member| member.name == name && member.online)
    }

    /// Finds a proposal or a queued task by ID.
    pub fn task(&self, id: Uuid) -> Option<&Task> {
        self.proposals
            .iter()
            .chain(&self.tasks)
            .find(|task| task.id == id)
    }

    pub fn stage(&self, id: Uuid) -> Option<TaskStage> {
        if self.proposals.iter().any(|proposal| proposal.id == id) {
            Some(TaskStage::Proposal)
        } else {
            self.tasks.iter().find(|task| task.id == id).map(|task| {
                if task.claimed {
                    TaskStage::Claimed
                } else {
                    TaskStage::Queued
                }
            })
        }
    }

    /// A pane can be bound unless a participant holds it, except an offline
    /// `returning_owner` reclaiming its own pane.
    pub fn can_bind_pane(&self, pane: PaneId, returning_owner: Option<&str>) -> bool {
        self.participants.iter().all(|member| {
            member.pane != pane || !member.online && returning_owner == Some(member.name.as_str())
        })
    }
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

impl EventKind {
    /// The one-line activity text for this event.
    pub fn describe(&self) -> String {
        match self {
            Self::Message { from, to, text } => format!("{from} → {to} · {text}"),
            Self::TaskProposed { task } => format!("Task proposed · {} → {}", task.goal, task.to),
            Self::TaskDispatched { task } => format!("Task queued · {} → {}", task.goal, task.to),
            Self::TaskRejected { to, .. } => format!("Proposal rejected · {to}"),
            Self::TaskClaimed { name, task } => {
                format!("Task claimed · {name} · {}", &task.to_string()[..8])
            }
            Self::TaskCancelled { by, to, .. } => format!("Task cancelled · {by} → {to}"),
            Self::Joined { name, .. } => format!("Participant joined · {name}"),
            Self::ParticipantLeft { name } => format!("Participant left · {name}"),
            Self::OrchestratorSelected { name } => format!("Orchestrator selected · {name}"),
            Self::ApprovalModeChanged { mode } => format!("Approval policy · {}", mode.label()),
            Self::TaskFinished {
                name,
                outcome,
                result,
                ..
            } => format!("{} · {name} · {result}", outcome.label()),
        }
    }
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
