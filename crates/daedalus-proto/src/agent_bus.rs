use crate::agent_team::{AgentClient, AgentRequest, Team};
use crate::{AgentState, PaneId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The name events and messages use for the person.
pub const PERSON: &str = "the person";
/// The name messages use for everyone on the team.
pub const TEAM: &str = "the team";
/// Names an agent may not join under, so they never read as the person or the team.
/// "you" is how the board labels the person in the conversation.
pub const RESERVED_NAMES: [&str; 3] = ["person", "team", "you"];

/// Whether `name` is one of `RESERVED_NAMES`, in any case.
pub fn is_reserved_name(name: &str) -> bool {
    RESERVED_NAMES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(name))
}

/// The refusal for a reserved name, wherever one is given.
pub fn reserved_name_error(name: &str) -> String {
    format!("{name} is reserved. Choose another name.")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Request {
    /// An empty `name` asks the daemon to name the participant after its client.
    Join {
        name: String,
        pane: PaneId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        deliver_brief: bool,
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
    /// Preview unread messages for an online participant without changing the cursor.
    PeekInbox {
        pane: PaneId,
    },
    Inbox {
        name: String,
        after: u64,
    },
    Timeline {
        after: u64,
    },
    SetNudges {
        name: String,
        enabled: bool,
    },
    /// Returns the unread messages and advances the cursor, so it is a write.
    ReadInbox {
        name: String,
    },
    /// An agent asks the person for another agent. A write.
    RequestAgent {
        from: String,
        role: String,
        client: AgentClient,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        reason: String,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// The display name of an agent client, for clients the bus knows about.
pub fn agent_client_label(client: &str) -> &'static str {
    match client {
        "claude" => "Claude",
        "codex" => "Codex",
        "agy" => "Agy",
        _ => "Agent",
    }
}

impl Request {
    /// Whether this request changes bus state, as opposed to reading it.
    pub fn is_write(&self) -> bool {
        !matches!(
            self,
            Self::List
                | Self::Board
                | Self::PeekInbox { .. }
                | Self::Inbox { .. }
                | Self::Timeline { .. }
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
    /// The agent client running in the pane, when it said so on joining.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// Free-text model name, at most 64 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Whether the daemon may nudge this participant when it sits idle with work.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub nudges: bool,
    /// Unix milliseconds of the pane's last output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_output_at: Option<u64>,
    /// The role the team gave this agent, when it was started as part of one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Whether the agent was started with its client's approval prompts off.
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto_approve: bool,
    /// The `team/<name>` branch of the agent's own worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// What the agent's terminal shows it doing, when the daemon can tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_state: Option<AgentState>,
    /// The last non-empty line of the agent's terminal output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_line: Option<String>,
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
    /// Unix milliseconds when the task was proposed or queued; 0 when unrecorded.
    #[serde(default)]
    pub created_at_ms: u64,
    /// Unix milliseconds when an agent claimed the task.
    #[serde(default)]
    pub claimed_at_ms: Option<u64>,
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
    /// The team the person started in this workspace, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<Team>,
    /// Requests for more agents that wait for the person.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_requests: Vec<AgentRequest>,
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
    /// Unix milliseconds when the event happened; 0 when unrecorded.
    #[serde(default)]
    pub at_ms: u64,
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
    PlanTaskReady {
        plan: Uuid,
        task_id: String,
        assignee: String,
    },
    PlanSentBack {
        plan: Uuid,
        lead: String,
    },
    PlanTaskReported {
        plan: Uuid,
        task_id: String,
        assignee: String,
        lead: String,
        outcome: Outcome,
    },
    BriefUndelivered {
        name: String,
        brief: String,
    },
    AgentRequested {
        request: AgentRequest,
    },
    AgentRequestStarted {
        request: Uuid,
        name: String,
    },
    AgentRequestDeclined {
        request: Uuid,
        role: String,
    },
    /// An event kind from a newer version, so an older client can still read the page.
    #[serde(other)]
    Unknown,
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
            Self::Joined { name, .. } => format!("Agent joined · {name}"),
            Self::ParticipantLeft { name } => format!("Agent left · {name}"),
            Self::OrchestratorSelected { name } => format!("Orchestrator selected · {name}"),
            Self::ApprovalModeChanged { mode } => format!("Approval policy · {}", mode.label()),
            Self::TaskFinished {
                name,
                outcome,
                result,
                ..
            } => format!("{} · {name} · {result}", outcome.label()),
            Self::PlanTaskReady {
                task_id, assignee, ..
            } => format!("Plan task ready · {task_id} → {assignee}"),
            Self::PlanSentBack { lead, .. } => format!("Plan sent back · {lead}"),
            Self::PlanTaskReported {
                task_id,
                assignee,
                outcome,
                ..
            } => format!("Plan task {} · {assignee} · {task_id}", outcome.label()),
            Self::BriefUndelivered { name, .. } => format!("Brief not delivered · {name}"),
            Self::AgentRequested { request } => format!(
                "Agent requested · {} · {} as {}",
                request.from,
                request.client.label(),
                request.role
            ),
            Self::AgentRequestStarted { name, .. } => format!("Agent request started · {name}"),
            Self::AgentRequestDeclined { role, .. } => format!("Agent request declined · {role}"),
            Self::Unknown => "Unknown event".to_string(),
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
        /// The name the participant got, when the join asked the daemon to pick one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        joined_as: Option<String>,
        /// The orientation text to paste into the pane, when the join asked for it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brief: Option<String>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unread: Option<u64>,
    },
    Timeline {
        page: EventPage,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PANE: &str = "00000000-0000-0000-0000-000000000001";

    #[test]
    fn old_participant_and_join_payloads_still_parse() {
        let participant: Participant =
            serde_json::from_value(json!({"name":"lead","pane":PANE,"online":true})).unwrap();
        assert_eq!(
            (
                participant.client.clone(),
                participant.model.clone(),
                participant.nudges,
                participant.last_output_at
            ),
            (None, None, true, None)
        );
        let join: Request =
            serde_json::from_value(json!({"kind":"join","name":"lead","pane":PANE})).unwrap();
        assert!(matches!(
            join,
            Request::Join {
                model: None,
                client: None,
                deliver_brief: false,
                ..
            }
        ));
        // A participant with defaults serialises exactly as before.
        assert_eq!(
            serde_json::to_value(&participant).unwrap(),
            json!({"name":"lead","pane":PANE,"online":true})
        );
    }

    #[test]
    fn a_page_with_unknown_event_kinds_still_parses() {
        let page: EventPage = serde_json::from_value(json!({"cursor":3,"gap":false,"events":[
            {"sequence":2,"kind":"from_the_future","x":1},
            {"sequence":3,"kind":"participant_left","name":"docs"}]}))
        .unwrap();
        assert_eq!(page.events[0].kind, EventKind::Unknown);
        assert_eq!(
            page.events[1].kind,
            EventKind::ParticipantLeft {
                name: "docs".into()
            }
        );
    }

    #[test]
    fn a_board_with_every_new_participant_field_survives_msgpack() {
        let reply = Reply::Board(Board {
            participants: vec![Participant {
                name: "lead".into(),
                pane: serde_json::from_value(json!(PANE)).unwrap(),
                online: true,
                client: Some("claude".into()),
                model: Some("opus".into()),
                nudges: false,
                last_output_at: Some(1_700_000_000_000),
                role: Some("Lead".into()),
                auto_approve: true,
                branch: Some("team/lead".into()),
                agent_state: Some(AgentState::Thinking),
                last_line: Some("Running tests".into()),
            }],
            ..Board::default()
        });
        let encoded = rmp_serde::to_vec_named(&reply).unwrap();
        assert_eq!(rmp_serde::from_slice::<Reply>(&encoded).unwrap(), reply);
        let json = serde_json::to_value(&reply).unwrap();
        assert_eq!(serde_json::from_value::<Reply>(json).unwrap(), reply);
    }

    #[test]
    fn client_labels_fall_back_to_agent() {
        assert_eq!(agent_client_label("claude"), "Claude");
        assert_eq!(agent_client_label("codex"), "Codex");
        assert_eq!(agent_client_label("agy"), "Agy");
        assert_eq!(agent_client_label("other"), "Agent");
    }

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
