use super::{Shape, fields, json, object};
use crate::PaneId;
use crate::actions::ActionOrigin;
use crate::agent_bus::{Outcome, Participant};
use crate::agent_plan::{
    Approval, Artifact, ArtifactKind, Attempt, Board, Claim, Command, Handoff, Plan, PlanStatus,
    Recovery, Reply, Task, TaskAccess, TaskResult, TaskSpec, TaskStatus, WriteHold,
};
use serde_json::Value;
use uuid::Uuid;

shape!(TaskAccess, json!({"enum": ["read", "write"]}));
shape!(
    ArtifactKind,
    json!({"enum": ["git_commit", "workspace_path", "test_summary"]})
);
shape!(
    PlanStatus,
    json!({"enum": [
        "waiting_for_plan", "awaiting_approval", "running", "completed", "cancelled"
    ]})
);
shape!(
    TaskStatus,
    json!({"enum": [
        "waiting_on_prerequisites", "waiting_for_assignee", "waiting_for_writer", "ready", "running",
    "blocked", "interrupted", "done", "cancelled"
    ]})
);
shape!(
    ActionOrigin,
    json!({"enum": [
        "daemon_rpc", "desktop_declared", "cli_declared", "http", "human_authenticated",
        "automation_authenticated", "daemon_background", "local_hook"
    ]})
);

record!(Artifact {
    kind: ArtifactKind,
    value: String
});
record!(TaskResult { summary: String, artifacts: Vec<Artifact> });
record!(TaskSpec {
    id: String, assignee: String, goal: String, done_when: String, dependencies: Vec<String>,
    access: TaskAccess, expected_outputs: Vec<String>
});
record!(Approval {
    revision: u64,
    origin: ActionOrigin
});
record!(Attempt {
    id: Uuid, assignee: String, pane: PaneId, outcome: Option<Outcome>, result: Option<TaskResult>
} defaulted {
    started_at_ms: u64
});
record!(Recovery {
    attempt_id: Uuid,
    assignee: String,
    origin: ActionOrigin
});
record!(Task { spec: TaskSpec, status: TaskStatus, attempts: Vec<Attempt>, recoveries: Vec<Recovery> });
record!(Plan {
    id: Uuid, goal: String, lead: String, team: Vec<String>, revision: u64, status: PlanStatus,
    approval: Option<Approval>, feedback: Option<String>, cancellation_reason: Option<String>, tasks: Vec<Task>
} defaulted {
    previous_tasks: Vec<TaskSpec>
});
record!(WriteHold {
    pane: PaneId,
    can_confirm: bool
});
record!(Board {
    lead: Option<String>, participants: Vec<Participant>, active: Option<Plan>, history: Vec<Plan>,
    write_holds: Vec<WriteHold>
});
record!(Handoff {
    task_id: String,
    result: TaskResult
});
record!(Claim {
    plan_id: Uuid, task: TaskSpec, attempt_id: Uuid, pane: PaneId, prerequisites: Vec<Handoff>
});
record!(Reply { board: Board, claim: Option<Claim>, revision: Option<u64> });

fn tagged(kind: &str, mut properties: Value) -> Value {
    properties["kind"] = json!({"const": kind});
    fields(properties)
}

shape!(Command, {
    let id = Uuid::shape();
    let revision = u64::shape();
    let text = String::shape();
    json!({"anyOf": [
        tagged("create", json!({"plan_id": id, "goal": text, "lead": text, "team": Vec::<String>::shape()})),
        tagged("propose", json!({"plan_id": id, "base_revision": revision, "lead": text, "tasks": Vec::<TaskSpec>::shape()})),
        tagged("approve", json!({"plan_id": id, "revision": revision})),
        tagged("send_back", json!({"plan_id": id, "revision": revision, "note": text})),
        tagged("claim", json!({"plan_id": id, "assignee": text})),
        tagged("report", json!({"plan_id": id, "task_id": text, "attempt_id": id, "assignee": text,
            "outcome": Outcome::shape(), "result": TaskResult::shape()})),
        object(json!({"kind": {"const":"recover"}, "plan_id": id, "task_id": text, "attempt_id": id,
            "assignee": Option::<String>::shape(), "confirm_stopped": bool::shape()}),
            ["kind", "plan_id", "task_id", "attempt_id", "confirm_stopped"].map(str::to_owned).to_vec()),
        tagged("cancel", json!({"plan_id": id, "revision": revision, "reason": text})),
        tagged("confirm_stopped", json!({"pane": PaneId::shape()}))
    ]})
});
