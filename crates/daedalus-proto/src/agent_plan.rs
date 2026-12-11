//! Workspace-scoped, reviewable goals and task handoffs.

use crate::PaneId;
use crate::actions::ActionOrigin;
use crate::agent_bus::{Outcome, Participant};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Create {
        plan_id: Uuid,
        goal: String,
        lead: String,
        team: Vec<String>,
    },
    Propose {
        plan_id: Uuid,
        base_revision: u64,
        lead: String,
        tasks: Vec<TaskSpec>,
    },
    Approve {
        plan_id: Uuid,
        revision: u64,
    },
    SendBack {
        plan_id: Uuid,
        revision: u64,
        note: String,
    },
    Claim {
        plan_id: Uuid,
        assignee: String,
    },
    Report {
        plan_id: Uuid,
        task_id: String,
        attempt_id: Uuid,
        assignee: String,
        outcome: Outcome,
        result: TaskResult,
    },
    Recover {
        plan_id: Uuid,
        task_id: String,
        attempt_id: Uuid,
        assignee: Option<String>,
        confirm_stopped: bool,
    },
    Cancel {
        plan_id: Uuid,
        revision: u64,
        reason: String,
    },
    ConfirmStopped {
        pane: PaneId,
    },
}

impl Command {
    pub fn requires_operator(&self) -> bool {
        !matches!(
            self,
            Self::Propose { .. } | Self::Claim { .. } | Self::Report { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSpec {
    pub id: String,
    pub assignee: String,
    pub goal: String,
    pub done_when: String,
    pub dependencies: Vec<String>,
    pub access: TaskAccess,
    pub expected_outputs: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskAccess {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    GitCommit,
    WorkspacePath,
    TestSummary,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub kind: ArtifactKind,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskResult {
    pub summary: String,
    pub artifacts: Vec<Artifact>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    WaitingForPlan,
    AwaitingApproval,
    Running,
    Completed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    WaitingOnPrerequisites,
    WaitingForAssignee,
    WaitingForWriter,
    Ready,
    Running,
    Blocked,
    Interrupted,
    Done,
    Cancelled,
}

impl PlanStatus {
    /// The wording every client shows for this status. The browser keeps a copy
    /// in `workbench-agent-plans.js`, checked by a daemon test.
    pub const fn label(self) -> &'static str {
        match self {
            Self::WaitingForPlan => "Waiting for plan",
            Self::AwaitingApproval => "Awaiting approval",
            Self::Running => "In progress",
            Self::Completed => "Completed",
            Self::Cancelled => "Cancelled",
        }
    }
}

impl TaskStatus {
    /// The wording every client shows for this status. The browser keeps a copy
    /// in `workbench-agent-plans.js`, checked by a daemon test.
    pub const fn label(self) -> &'static str {
        match self {
            Self::WaitingOnPrerequisites => "Waiting on prerequisites",
            Self::WaitingForAssignee => "Waiting for assignee",
            Self::WaitingForWriter => "Waiting for writer",
            Self::Ready => "Ready",
            Self::Running => "In progress",
            Self::Blocked => "Blocked",
            Self::Interrupted => "Interrupted",
            Self::Done => "Done",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub revision: u64,
    pub origin: ActionOrigin,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub id: Uuid,
    pub assignee: String,
    pub pane: PaneId,
    pub outcome: Option<Outcome>,
    pub result: Option<TaskResult>,
    /// Unix milliseconds when the attempt was claimed; 0 when unrecorded.
    #[serde(default)]
    pub started_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recovery {
    pub attempt_id: Uuid,
    pub assignee: String,
    pub origin: ActionOrigin,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub spec: TaskSpec,
    pub status: TaskStatus,
    pub attempts: Vec<Attempt>,
    pub recoveries: Vec<Recovery>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: Uuid,
    pub goal: String,
    pub lead: String,
    pub team: Vec<String>,
    pub revision: u64,
    pub status: PlanStatus,
    pub approval: Option<Approval>,
    pub feedback: Option<String>,
    pub cancellation_reason: Option<String>,
    pub tasks: Vec<Task>,
    /// The specs of the revision before this one, for the "changed since" summary.
    #[serde(default)]
    pub previous_tasks: Vec<TaskSpec>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Board {
    pub lead: Option<String>,
    pub participants: Vec<Participant>,
    pub active: Option<Plan>,
    pub history: Vec<Plan>,
    pub write_holds: Vec<WriteHold>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteHold {
    pub pane: PaneId,
    pub can_confirm: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub task_id: String,
    pub result: TaskResult,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub plan_id: Uuid,
    pub task: TaskSpec,
    pub attempt_id: Uuid,
    pub pane: PaneId,
    pub prerequisites: Vec<Handoff>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub board: Board,
    pub claim: Option<Claim>,
    pub revision: Option<u64>,
}
