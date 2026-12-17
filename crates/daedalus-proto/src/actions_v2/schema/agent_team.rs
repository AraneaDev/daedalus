use super::coordination::tagged;
use super::{Shape, json, object};
use crate::agent_team::{
    AgentClient, AgentOutcome, AgentRequest, AgentSpec, KeptWorktree, Permissions, Place, Reply,
    RoleRow, StopOutcome, Team, TeamShape, WorktreeStatus,
};
use serde_json::Value;
use uuid::Uuid;

shape!(
    AgentClient,
    json!({"enum": AgentClient::ALL.map(AgentClient::id)})
);
shape!(Place, json!({"enum": ["shared", "worktree"]}));
shape!(
    Permissions,
    json!({"enum": ["client_default", "auto_approve"]})
);
record!(RoleRow { role: String, client: AgentClient, count: u8 }
    defaulted { place: Place, permissions: Permissions, orchestrator: bool }
    optional { model: Option<String> });
record!(TeamShape { name: String, rows: Vec<RoleRow> });
record!(AgentSpec { name: String, role: String, client: AgentClient }
    defaulted { place: Place, permissions: Permissions, orchestrator: bool }
    optional { model: Option<String> });
record!(Team {
    id: Uuid, name: String, members: Vec<String>, extra_agents: u8, extra_used: u8,
    started_at_ms: u64
});
record!(AgentRequest { id: Uuid, from: String, role: String, client: AgentClient,
    reason: String, requested_at_ms: u64 } optional { model: Option<String> });
record!(crate::agent_team::ReviewedWorktree {
    created_at_ms: u64,
    path: std::path::PathBuf,
    branch: String,
    base_branch: String,
    agent: String
} optional { registration_id: Option<Uuid>, agent_pane: Option<crate::PaneId> });
record!(WorktreeStatus {
    path: std::path::PathBuf, branch: String, base_branch: String, agent: String,
    agent_on_board: bool, uncommitted: u32, changes: Vec<String>, ahead: u32, merged: bool
} defaulted { created_at_ms: u64 } optional { registration_id: Option<Uuid>, agent_pane: Option<crate::PaneId>, error: Option<String> });
record!(AgentOutcome { spec: AgentSpec } optional { error: Option<String>, pane: Option<crate::PaneId> });
record!(StopOutcome { name: String } optional { kept_on_board: Option<String> });
record!(KeptWorktree {
    path: std::path::PathBuf,
    reason: String
});

shape!(Reply, {
    let variants: [Value; 6] = [
        tagged(
            "started",
            json!({
                "team": Option::<Team>::shape(), "outcomes": Vec::<AgentOutcome>::shape(),
                "goal_error": Option::<String>::shape(),
                "team_error": Option::<String>::shape()
            }),
        ),
        tagged("stopped", json!({"outcomes": Vec::<StopOutcome>::shape()})),
        tagged(
            "worktrees",
            json!({"worktrees": Vec::<WorktreeStatus>::shape()}),
        ),
        tagged(
            "removed",
            json!({
                "removed": Vec::<std::path::PathBuf>::shape(), "kept": Vec::<KeptWorktree>::shape()
            }),
        ),
        tagged(
            "shapes",
            json!({
                "builtin": Vec::<TeamShape>::shape(), "saved": Vec::<TeamShape>::shape()
            }),
        ),
        object(json!({"kind": {"const": "declined"}}), vec!["kind".into()]),
    ];
    json!({"anyOf": variants})
});
