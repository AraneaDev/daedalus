use super::{Shape, fields, json, object};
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
});
record!(Task {
    id: Uuid, from: String, to: String, goal: String, done_when: String,
    artifacts: Vec<String>, claimed: bool,
});
record!(EventPage { cursor: u64, gap: bool, events: Vec<Event> });
record!(ActivityPage { workspace_id: WorkspaceId, cursor: ActivityCursor, gap: bool, entries: Vec<ActivityEntry> });
record!(ActivityEntry {
    seq: u64,
    at_ms: u64,
    kind: ActivityKind
});

fn tagged(kind: &str, fields: Value) -> Value {
    let mut fields = fields.as_object().unwrap().clone();
    fields.insert("kind".into(), json!({"const": kind}));
    let required = fields.keys().cloned().collect();
    object(fields.into(), required)
}

shape!(Event, {
    let event = |kind, mut properties: Value| {
        properties["sequence"] = u64::shape();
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
        event("message", json!({"from": String::shape(), "to": String::shape(), "text": String::shape()}))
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

pub(super) fn reply(id: &str) -> Value {
    let updated = || tagged("updated", json!({"sequence": u64::shape()}));
    let dispatched = || tagged("dispatched", json!({"task": Task::shape()}));
    match id {
        "agent.list" => tagged(
            "members",
            json!({
                "orchestrator": Option::<String>::shape(), "participants": Vec::<Participant>::shape()
            }),
        ),
        "agent.board" => {
            let mut schema = tagged(
                "board",
                json!({
                    "orchestrator": Option::<String>::shape(), "participants": Vec::<Participant>::shape(),
                    "mode": ApprovalMode::shape(), "proposals": Vec::<Task>::shape(), "tasks": Vec::<Task>::shape(),
                    "recent": Vec::<Event>::shape()
                }),
            );
            schema["properties"]["managed_busy"] = Vec::<String>::shape();
            schema
        }
        "agent.dispatch" | "agent.dispatch_checked" => json!({"anyOf": [
            tagged("proposed", json!({"task": Task::shape()})), dispatched()
        ]}),
        "agent.approve" => dispatched(),
        "agent.claim" => tagged("claimed", json!({"task": Option::<Task>::shape()})),
        "agent.inbox" => tagged(
            "inbox",
            json!({
                "tasks": Vec::<Task>::shape(), "messages": EventPage::shape()
            }),
        ),
        "agent.timeline" => tagged("timeline", json!({"page": EventPage::shape()})),
        "agent.join"
        | "agent.leave"
        | "agent.select_orchestrator"
        | "agent.set_approval_mode"
        | "agent.reject"
        | "agent.finish"
        | "agent.cancel"
        | "agent.send" => updated(),
        _ => panic!("No published coordination reply schema for {id}"),
    }
}
