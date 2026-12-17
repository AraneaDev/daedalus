use super::{Shape, fields, json, object};
use crate::agent_team::{AgentRequest, Team};
use crate::{
    ActivityCursor, ActivityEntry, ActivityKind, ActivityPage, AgentState, PaneId, PaneRole,
    StatusLevel, WorkspaceId,
    agent_bus::{ApprovalMode, Event, EventPage, Outcome, Participant, Task},
};
use serde_json::Value;
use uuid::Uuid;

record!(Participant {
    name: String,
    pane: PaneId,
    online: bool
} optional {
    client: Option<String>,
    model: Option<String>,
    nudges: bool,
    last_output_at: Option<u64>,
    role: Option<String>,
    auto_approve: bool,
    branch: Option<String>,
    agent_state: Option<AgentState>,
    last_line: Option<String>
});
record!(Task {
    id: Uuid, from: String, to: String, goal: String, done_when: String,
    artifacts: Vec<String>, claimed: bool,
} defaulted {
    created_at_ms: u64,
    claimed_at_ms: Option<u64>
});
record!(EventPage { cursor: u64, gap: bool, events: Vec<Event> });
record!(ActivityPage { workspace_id: WorkspaceId, cursor: ActivityCursor, gap: bool, entries: Vec<ActivityEntry> });
record!(ActivityEntry {
    seq: u64,
    at_ms: u64,
    kind: ActivityKind
});

pub(super) fn tagged(kind: &str, fields: Value) -> Value {
    let mut fields = fields.as_object().unwrap().clone();
    fields.insert("kind".into(), json!({"const": kind}));
    let required = fields.keys().cloned().collect();
    object(fields.into(), required)
}

shape!(Event, {
    let event = |kind, mut properties: Value| {
        properties["sequence"] = u64::shape();
        properties["at_ms"] = u64::shape();
        tagged(kind, properties)
    };
    json!({"anyOf": [
        event("joined", json!({"name": String::shape(), "pane": PaneId::shape()})),
        event("participant_left", json!({"name": String::shape()})),
        event("orchestrator_selected", json!({"name": String::shape()})),
        event("approval_mode_changed", json!({"mode": ApprovalMode::shape()})),
        event("task_proposed", json!({"task": Task::shape()})),
        event("task_rejected", json!({"task": Uuid::shape(), "to": String::shape()})),
        event("task_dispatched", json!({"task": Task::shape()})),
        event("task_claimed", json!({"name": String::shape(), "task": Uuid::shape()})),
        event("task_finished", json!({"name": String::shape(), "task": Uuid::shape(), "outcome": Outcome::shape(), "result": String::shape()})),
        event("task_cancelled", json!({"by": String::shape(), "task": Uuid::shape(), "to": String::shape()})),
        event("message", json!({"from": String::shape(), "to": String::shape(), "text": String::shape()})),
        event("plan_task_ready", json!({"plan": Uuid::shape(), "task_id": String::shape(), "assignee": String::shape()})),
        event("plan_sent_back", json!({"plan": Uuid::shape(), "lead": String::shape()})),
        event("plan_task_reported", json!({"plan": Uuid::shape(), "task_id": String::shape(),
            "assignee": String::shape(), "lead": String::shape(), "outcome": Outcome::shape()})),
        event("brief_undelivered", json!({"name": String::shape(), "brief": String::shape()})),
        event("agent_requested", json!({"request": AgentRequest::shape()})),
        event("agent_request_started", json!({"request": Uuid::shape(), "name": String::shape()})),
        event("agent_request_declined", json!({"request": Uuid::shape(), "role": String::shape()})),
        event("unknown", json!({}))
    ]})
});

shape!(
    ActivityKind,
    json!({"anyOf": [
        {"enum": ["Git", "ExternalCleared"]},
        fields(json!({"AgentOutput": fields(json!({
            "pane_id": PaneId::shape(), "abs_row": u64::shape(), "pane_seq": u64::shape(), "history_generation": u64::shape()
        }))})),
        fields(json!({"Agent": fields(json!({"pane_id": PaneId::shape(), "state": AgentState::shape()}))})),
        fields(json!({"Command": fields(json!({"pane_id": PaneId::shape(), "role": PaneRole::shape(), "exit_code": i32::shape()}))})),
        fields(json!({"Exit": fields(json!({"pane_id": PaneId::shape(), "role": PaneRole::shape(), "exit_code": Option::<i32>::shape()}))})),
        fields(json!({"Ports": fields(json!({"bound": usize::shape()}))})),
        fields(json!({"Containers": fields(json!({"total": usize::shape(), "unhealthy": usize::shape()}))})),
        fields(json!({"External": fields(json!({"level": StatusLevel::shape()}))}))
    ]})
);

pub(super) enum ReplyShape {
    Members,
    Board,
    DispatchDecision,
    Dispatched,
    Claimed,
    Inbox,
    Timeline,
    Updated,
}

pub(super) fn reply(kind: ReplyShape) -> Value {
    use ReplyShape::*;
    let dispatched = || tagged("dispatched", json!({"task": Task::shape()}));
    match kind {
        Members => tagged(
            "members",
            json!({
                "orchestrator": Option::<String>::shape(), "participants": Vec::<Participant>::shape()
            }),
        ),
        Board => {
            let mut schema = tagged(
                "board",
                json!({
                    "orchestrator": Option::<String>::shape(), "participants": Vec::<Participant>::shape(),
                    "mode": ApprovalMode::shape(), "proposals": Vec::<Task>::shape(), "tasks": Vec::<Task>::shape(),
                    "recent": Vec::<Event>::shape()
                }),
            );
            // `tagged` builds `required` from the keys above, so these three, added after it, are
            // properties but not required.
            schema["properties"]["managed_busy"] = Vec::<String>::shape();
            schema["properties"]["team"] = Team::shape();
            schema["properties"]["agent_requests"] = Vec::<AgentRequest>::shape();
            schema
        }
        DispatchDecision => json!({"anyOf": [
            tagged("proposed", json!({"task": Task::shape()})), dispatched()
        ]}),
        Dispatched => dispatched(),
        Claimed => tagged("claimed", json!({"task": Option::<Task>::shape()})),
        Inbox => {
            let mut schema = tagged(
                "inbox",
                json!({"tasks": Vec::<Task>::shape(), "messages": EventPage::shape()}),
            );
            schema["properties"]["unread"] = u64::shape();
            schema
        }
        Timeline => tagged("timeline", json!({"page": EventPage::shape()})),
        Updated => {
            let mut schema = tagged("updated", json!({"sequence": u64::shape()}));
            schema["properties"]["joined_as"] = String::shape();
            schema["properties"]["brief"] = String::shape();
            schema
        }
    }
}
