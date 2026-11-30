use super::client_local::{self, DocumentKind, Receipt};
use super::{BranchIntent, EventCursor, SettingsScope};
use crate::actions::{
    ActionDefinition, DefaultAgent, MAX_TERMINAL_COLS, MAX_TERMINAL_ROWS, MIN_TERMINAL_DIMENSION,
    PaneProvisionOptions,
};
use crate::{
    ActivityCursor, ActivityPage,
    agent_bus::{ApprovalMode, Outcome},
    workbench::{
        WidgetActionResult, WidgetLibrary, WidgetResult, WidgetSnapshot, WidgetTemplate,
        WorkbenchState, WorkspaceImportPreview,
    },
};
use crate::{Assignment, PaneId, PaneRole, ProjectSetupBaseline, WorkspaceId};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};
use uuid::Uuid;

pub(super) trait Shape {
    fn shape() -> Value;
    const OPTIONAL: bool = false;
}

pub(super) fn object(properties: Value, required: Vec<String>) -> Value {
    json!({"type": "object", "additionalProperties": false,
        "properties": properties, "required": required})
}

pub(super) fn terminal_cols() -> Value {
    json!({"type": "integer", "minimum": MIN_TERMINAL_DIMENSION, "maximum": MAX_TERMINAL_COLS})
}

pub(super) fn terminal_rows() -> Value {
    json!({"type": "integer", "minimum": MIN_TERMINAL_DIMENSION, "maximum": MAX_TERMINAL_ROWS})
}

fn fields(properties: Value) -> Value {
    let required = properties.as_object().unwrap().keys().cloned().collect();
    object(properties, required)
}

macro_rules! shape {
    ($ty:ty, $value:expr) => {
        impl Shape for $ty {
            fn shape() -> serde_json::Value {
                $value
            }
        }
    };
}

macro_rules! record {
    ($ty:ty { $($field:ident: $kind:ty),* $(,)? } $(optional { $($optional:ident: $optional_kind:ty),* $(,)? })?) => {
        shape!($ty, object(
            json!({
                $(stringify!($field): <$kind>::shape(),)*
                $($(stringify!($optional): <$optional_kind>::shape(),)*)?
            }),
            vec![$(stringify!($field).into()),*]
        ));
    };
}

mod agent_plan;
mod coordination;
mod workbench;
mod workspace;

shape!(bool, json!({"type": "boolean"}));
shape!(String, json!({"type": "string"}));
shape!(PathBuf, String::shape());
shape!(
    DocumentKind,
    json!({"enum": ["workspace", "widget_template"]})
);
shape!(Receipt, Uuid::shape());
shape!(Uuid, json!({"type": "string", "format": "uuid"}));
shape!(WorkspaceId, Uuid::shape());
shape!(PaneId, Uuid::shape());
shape!(u8, json!({"type": "integer", "minimum": 0, "maximum": 255}));
shape!(
    u16,
    json!({"type": "integer", "minimum": 0, "maximum": 65535})
);
shape!(
    u64,
    json!({"type": "integer", "minimum": 0, "maximum": u64::MAX})
);
shape!(usize, u64::shape());
shape!(
    i32,
    json!({"type": "integer", "minimum": i32::MIN, "maximum": i32::MAX})
);
shape!(PaneRole, json!({"enum": ["agent", "service", "runner"]}));
shape!(
    DefaultAgent,
    json!({"enum": ["agy", "claude", "codex", "shell"]})
);
shape!(BranchIntent, json!({"enum": ["create", "existing"]}));
shape!(
    Assignment,
    fields(json!({
        "id": String::shape(), "name": String::shape(), "role": PaneRole::shape(), "argv": Vec::<String>::shape()
    }))
);
shape!(
    ProjectSetupBaseline,
    object(
        json!({"assignments": Option::<Vec<Assignment>>::shape()}),
        vec![]
    )
);
shape!(
    SettingsScope,
    json!({"enum": ["layout", "pane_widgets", "widgets"]})
);
shape!(
    ApprovalMode,
    json!({"enum": ["require_approval", "auto_start"]})
);
shape!(Outcome, json!({"enum": ["completed", "blocked"]}));
record!(ActivityCursor {
    epoch: WorkspaceId,
    seq: u64
});
shape!(
    PaneProvisionOptions,
    fields(json!({
        "agent": DefaultAgent::shape(),
        "cols": terminal_cols(),
        "rows": terminal_rows(),
        "launch_project_commands": bool::shape()
    }))
);

impl<T: Shape> Shape for Vec<T> {
    fn shape() -> Value {
        json!({"type": "array", "items": T::shape()})
    }
}

impl<T: Shape> Shape for Option<T> {
    const OPTIONAL: bool = true;

    fn shape() -> Value {
        json!({"anyOf": [T::shape(), {"type":"null"}]})
    }
}

impl<T: Shape> Shape for HashMap<String, T> {
    fn shape() -> Value {
        json!({"type": "object", "additionalProperties": T::shape()})
    }
}

impl<T: Shape> Shape for BTreeMap<String, T> {
    fn shape() -> Value {
        HashMap::<String, T>::shape()
    }
}

shape!(
    EventCursor,
    fields(json!({"epoch": Uuid::shape(), "sequence": u64::shape()}))
);

pub(super) fn definition(id: &str, mutates: bool, mut request: Value) -> ActionDefinition {
    if id == "widget.move" {
        request["properties"]["position"]["minimum"] = json!(1);
    }
    let mut required = vec!["request".into()];
    if mutates {
        required.push("request_id".into());
    }
    let session_required = client_local::is_operation(id)
        || matches!(id, "session.inspect" | "terminal.take_resize_ownership");
    if matches!(id, "clipboard.write_text" | "file.pick_save") {
        request["properties"]["text"]["description"] = json!("UTF-8 text, at most 256 KiB.");
    }
    if id == "app.open_editor" {
        for field in ["line", "column"] {
            request["properties"][field]["anyOf"][0]["minimum"] = json!(1);
        }
    }
    if session_required {
        required.push("session_id".into());
    }
    let input_schema = object(
        json!({
            "request": request,
            "request_id": if mutates { Uuid::shape() } else { Option::<Uuid>::shape() },
            "session_id": if session_required { Uuid::shape() } else { Option::<Uuid>::shape() }
        }),
        required,
    );
    ActionDefinition {
        id: id.into(),
        description: description(id).into(),
        mutates,
        input_schema,
        output_schema: fields(json!({"result": output(id), "cursor": EventCursor::shape()})),
    }
}

fn description(id: &str) -> &str {
    match id {
        "workspace.list" => "List workspaces and their terminals",
        "workspace.state" => "Inspect a workspace and its terminals",
        "workspace.inspect" => "Inspect workspace membership, settings revision and board summary",
        "workspace.create" => "Create a workspace for later terminal provisioning",
        "client.sessions.list" => {
            "List connected desktop windows and browser tabs with their capabilities"
        }
        "client.request.status" => "Read a client-local request outcome using its private receipt",
        "clipboard.read_text" => "Request approval to read clipboard text on the selected client",
        "clipboard.write_text" => "Request approval to write clipboard text on the selected client",
        "file.pick_open" => "Request approval to choose and read a local TOML file",
        "file.pick_save" => "Request approval to save TOML through the selected client",
        "app.open_url" => "Request approval to open an HTTP or HTTPS URL",
        "app.open_editor" => "Request approval to open a regular local file in the desktop editor",
        "session.inspect" => "Identify the calling UI session and its attribution",
        "setup.launch_runner" => "Start a reviewed saved Runner assignment",
        "workspace.create_and_provision" => "Create a workspace and start default terminals",
        "workspace.create_manual" => "Create a workspace for reviewed setup",
        "workspace.provision" => "Provision missing default terminals",
        "workspace.recent" => "List recent daemon-host projects",
        "workspace.close" => "Close a workspace with explicit teardown options",
        "worktree.list" => "Discover worktrees on the daemon host",
        "worktree.create" => "Open a workspace in a new or existing branch",
        "setup.inspect" => "Inspect suggested commands and available executables",
        "setup.save_and_launch" => "Commit a reviewed setup and launch selected assignments",
        "setup.launch_reviewed" => "Start pending assignments from a reviewed setup",
        "setup.install" => "Run an installer selected during setup",
        "terminal.spawn" => "Start a terminal with explicit launch options",
        "terminal.replace_agent" => "Replace the reviewed Agent terminal",
        "terminal.close" => "Close a terminal and stop its process",
        "terminal.input" => "Send text and optionally Enter to the terminal",
        "terminal.send_bytes" => "Send encoded key or mouse input to the terminal",
        "terminal.paste" => "Paste text using the PTY's terminal mode",
        "terminal.resize" => "Resize a terminal controlled by this client session",
        "terminal.take_resize_ownership" => "Make this session responsible for terminal size",
        "terminal.snapshot" => "Read the current terminal grid",
        "terminal.updates" => "Resume grid deltas or recover a fresh snapshot",
        "terminal.scrollback" => "Read a page of terminal history",
        "terminal.scrollback_at" => "Read terminal history around a retained row",
        "terminal.search" => "Find text in viewport and scrollback",
        "terminal.failure_trace" => "Read a saved runner failure trace",
        "terminal.forward_failure" => "Paste a runner failure into the selected Agent terminal",
        "terminal.preview_image" => "Read a preview of a daemon workspace image",
        "workspace.run_manifest_action" => "Run an action declared in the workspace manifest",
        "settings.get" => "Read the workbench configuration and current revision",
        "settings.update" => "Apply a revision-checked settings change",
        "widget.create" => "Create a widget or instantiate an existing template",
        "widget.update" => "Update the selected widget",
        "widget.duplicate" => "Duplicate a widget under a new ID",
        "widget.remove" => "Remove the selected widget",
        "widget.move" => "Move a widget to a one-based final position",
        "widget.pin" => "Pin or unpin the selected widget",
        "widget.preview" => "Preview the current widget draft",
        "widget.results" => "Read the workspace's widget results",
        "widget.refresh" => "Refresh the selected widget",
        "widget.activate" => "Activate a displayed widget control from a reviewed revision",
        "widget.invoke" => "Invoke a declared widget action from a reviewed revision",
        "widget.template.list" => "List the shared widget template library",
        "widget.template.update" => "Update the template library at the expected revision",
        "widget.template.decode" => "Validate and decode a portable widget template",
        "widget.template.encode" => "Encode a portable widget template",
        "sharing.preview_import" => "Review a workspace import from a document or repository",
        "sharing.resolve_import" => "Preview conflict resolutions on the reviewed revision",
        "sharing.apply_import" => "Apply the reviewed workspace import",
        "sharing.export" => "Export the workspace as a portable document",
        "sharing.preview_creation" => "Review a new workspace from portable configuration",
        "sharing.apply_creation" => "Create the workspace from the reviewed configuration",
        "sharing.repo_status" => "Check the daemon-host repository for a workspace document",
        "agent.join" => "Register an eligible Agent terminal on the board",
        "agent.leave" => "Remove a board participant",
        "agent.select_orchestrator" => "Choose the workspace orchestrator",
        "agent.list" => "List board participants",
        "agent.board" => "Read the workspace board",
        "agent.set_approval_mode" => "Set the dispatch approval policy",
        "agent.dispatch" => "Propose or dispatch a task",
        "agent.dispatch_checked" => "Propose or dispatch a task under the reviewed approval policy",
        "agent.approve" => "Approve a pending proposal",
        "agent.reject" => "Reject a pending proposal",
        "agent.claim" => "Claim a pending assigned task",
        "agent.finish" => "Report an outcome for a claimed task",
        "agent.cancel" => "Cancel a task",
        "agent.send" => "Send a message to a participant",
        "agent.inbox" => "Read a participant's tasks and messages",
        "agent.timeline" => "Read board events from a sequence cursor",
        "status.publish" => "Publish a workspace status",
        "status.clear" => "Clear a workspace status",
        "status.set_agent" => "Set an Agent terminal's status",
        "workspace.activity" => "Read the workspace's recent activity",
        _ => id,
    }
}

fn result(kind: &str, value: Value) -> Value {
    fields(json!({"type": {"const": kind}, "value": value}))
}

fn rpc(kind: &str, value: Value) -> Value {
    result("rpc", fields(json!({kind: value})))
}

fn output(id: &str) -> Value {
    use crate::types::{
        FailureTrace, GitWorktreeInfo, GridDelta, GridRow, GridSnapshot, PaneSummary, SearchMatch,
        WorkspaceInfo,
    };
    let provision = || {
        fields(json!({
            "workspace_id": WorkspaceId::shape(),
            "outcomes": {"type": "array", "items": fields(json!({
                "role": PaneRole::shape(),
                "pane_id": Option::<PaneId>::shape(),
                "state": {"enum": ["started", "started_fallback_shell", "existing", "skipped", "failed"]}
            }))}
        }))
    };
    match id {
        "client.sessions.list" => result(
            "client_sessions",
            json!({
                "type": "array", "items": fields(json!({
                    "session_id": Uuid::shape(), "client_type": {"enum": ["desktop", "browser"]},
                    "capabilities": Vec::<String>::shape()
                }))
            }),
        ),
        "client.request.status" => result(
            "client_status",
            json!({"anyOf": [
                fields(json!({"state": {"enum": ["pending", "running", "declined", "cancelled", "expired", "indeterminate"]}})),
                fields(json!({"state": {"const": "failed"}, "result": {"enum": ["permission_denied", "unavailable", "invalid_file", "invalid_text", "too_large", "io"]}})),
                fields(json!({"state": {"const": "completed"}, "result": {"anyOf": [
                    fields(json!({"type": {"enum": ["done", "download_started"]}})),
                    fields(json!({"type": {"const": "clipboard_text"}, "text": String::shape()})),
                    fields(json!({"type": {"const": "selected_file"}, "basename": String::shape(), "text": String::shape()}))
                ]}}))
            ]}),
        ),
        id if client_local::is_operation(id) => result("client_receipt", Uuid::shape()),
        "workspace.list" => rpc("Workspaces", Vec::<WorkspaceInfo>::shape()),
        "workspace.recent" => rpc("RecentProjects", Vec::<crate::RecentProject>::shape()),
        "workspace.state" => rpc("WorkspaceResolved", WorkspaceInfo::shape()),
        "workspace.create" | "workspace.create_manual" => {
            rpc("WorkspaceCreated", WorkspaceInfo::shape())
        }
        "workspace.inspect" => result(
            "workspace",
            fields(json!({
                "workspace": WorkspaceInfo::shape(), "workbench_revision": u64::shape(),
                "board": fields(json!({
                    "orchestrator": Option::<String>::shape(),
                    "approval_mode": {"enum": ["require_approval", "auto_start"]},
                    "participants": usize::shape(), "proposals": usize::shape(), "tasks": usize::shape()
                }))
            })),
        ),
        "session.inspect" => result(
            "session",
            object(
                json!({
                    "session_id": Uuid::shape(),
                    "origin": {"enum": ["daemon_rpc", "desktop_declared", "cli_declared", "http", "human_authenticated", "automation_authenticated", "daemon_background", "local_hook"]},
                    "persistence_health": {"enum": ["Durable", "TemporarySnapshotRejected", "NotConfigured"]}
                }),
                vec!["session_id".into(), "origin".into()],
            ),
        ),
        "workspace.create_and_provision" | "workspace.provision" | "worktree.create" => {
            result("provisioned", provision())
        }
        "worktree.list" => rpc("Worktrees", Vec::<GitWorktreeInfo>::shape()),
        "setup.inspect" => rpc("SetupInspection", crate::SetupInspection::shape()),
        "setup.save_and_launch" | "setup.launch_reviewed" => result(
            "setup",
            fields(json!({
                "committed": bool::shape(), "baseline": ProjectSetupBaseline::shape(),
                "outcomes": {"type":"array", "items": fields(json!({
                    "assignment_id": String::shape(), "role": PaneRole::shape(),
                    "pane": Option::<PaneSummary>::shape(), "error_code": Option::<String>::shape()
                }))}
            })),
        ),
        "terminal.snapshot" => rpc("Snapshot", GridSnapshot::shape()),
        "terminal.updates" => result(
            "terminal",
            fields(json!({
                "snapshot": Option::<GridSnapshot>::shape(), "deltas": Vec::<GridDelta>::shape(), "resize_owner": Option::<Uuid>::shape()
            })),
        ),
        "terminal.take_resize_ownership" => {
            result("resize_owner", fields(json!({"owner": Uuid::shape()})))
        }
        "terminal.scrollback" => rpc(
            "ScrollbackRows",
            fields(json!({
                "pane_id": PaneId::shape(), "total_scrollback": usize::shape(), "rows": Vec::<GridRow>::shape()
            })),
        ),
        "terminal.scrollback_at" => rpc(
            "ScrollbackAt",
            fields(json!({
                "pane_id": PaneId::shape(), "history_generation": u64::shape(),
                "total_scrollback": usize::shape(), "offset_from_bottom": Option::<usize>::shape(),
                "rows": Vec::<GridRow>::shape()
            })),
        ),
        "terminal.search" => rpc(
            "SearchMatches",
            fields(json!({
                "pane_id": PaneId::shape(), "total_scrollback": usize::shape(),
                "matches": Vec::<SearchMatch>::shape()
            })),
        ),
        "terminal.failure_trace" => rpc("FailureTrace", Option::<FailureTrace>::shape()),
        "terminal.forward_failure" => {
            result("forwarded", fields(json!({"exit_code": i32::shape()})))
        }
        "terminal.preview_image" => rpc(
            "ImagePreview",
            fields(json!({
                "width": {"type": "integer", "minimum": 1, "maximum": crate::rpc::ImagePreview::MAX_EDGE},
                "height": {"type": "integer", "minimum": 1, "maximum": crate::rpc::ImagePreview::MAX_EDGE},
                "rgba": {"type": "array", "items": u8::shape(), "minItems": 4,
                    "maxItems": crate::rpc::ImagePreview::MAX_EDGE.pow(2) * 4,
                    "description": "RGBA bytes in row order, four bytes per pixel."}
            })),
        ),
        "setup.install" | "setup.launch_runner" | "terminal.spawn" | "terminal.replace_agent" => {
            rpc("PaneSpawned", PaneSummary::shape())
        }
        "settings.get" => rpc("Workbench", WorkbenchState::shape()),
        "settings.update"
        | "widget.create"
        | "widget.update"
        | "widget.duplicate"
        | "widget.remove"
        | "widget.move"
        | "widget.pin"
        | "sharing.apply_import" => {
            let state = WorkbenchState::shape();
            result(
                "rpc",
                json!({"anyOf": [
                    fields(json!({"Workbench": state})),
                    fields(json!({"WorkbenchConflict": state}))
                ]}),
            )
        }
        "widget.preview" => rpc("WidgetResult", WidgetResult::shape()),
        "widget.results" | "widget.refresh" => rpc("WidgetResults", Vec::<WidgetSnapshot>::shape()),
        "widget.activate" | "widget.invoke" => rpc("WidgetAction", WidgetActionResult::shape()),
        "widget.template.list" => rpc("WidgetLibrary", WidgetLibrary::shape()),
        "widget.template.update" => {
            let library = WidgetLibrary::shape();
            result(
                "rpc",
                json!({"anyOf": [
                    fields(json!({"WidgetLibrary": library})),
                    fields(json!({"WidgetLibraryConflict": library}))
                ]}),
            )
        }
        "widget.template.decode" => rpc("WidgetTemplate", WidgetTemplate::shape()),
        "widget.template.encode" | "sharing.export" => rpc("WorkbenchToml", String::shape()),
        "sharing.preview_import" | "sharing.resolve_import" => {
            rpc("WorkspaceImportPreview", WorkspaceImportPreview::shape())
        }
        "sharing.preview_creation" => rpc(
            "WorkspaceCreationPreview",
            workbench::creation_preview_reply(),
        ),
        "sharing.apply_creation" => rpc("WorkbenchCreated", WorkspaceInfo::shape()),
        "sharing.repo_status" => rpc("WorkspaceRepoStatus", Option::<bool>::shape()),
        "workspace.activity" => rpc("Activity", ActivityPage::shape()),
        "agent.plan.get" | "agent.plan.apply" => {
            rpc("AgentPlan", crate::agent_plan::Reply::shape())
        }
        agent if agent.starts_with("agent.") => rpc("AgentBus", coordination::reply(agent)),
        "workspace.close"
        | "workspace.run_manifest_action"
        | "terminal.close"
        | "terminal.input"
        | "terminal.send_bytes"
        | "terminal.paste"
        | "terminal.resize"
        | "status.publish"
        | "status.clear"
        | "status.set_agent" => result("rpc", json!({"const": "Ok"})),
        _ => panic!("No published reply schema for {id}"),
    }
}

/// Serde checks request types and required fields. This preserves the strict
/// boundaries inside reused legacy structs whose decoders allow extra keys.
pub(super) fn accepts(shape: &Value, value: &Value) -> bool {
    matches_value(shape, value, false)
}

pub(super) fn accepts_reply(shape: &Value, value: &Value) -> bool {
    matches_value(shape, value, true)
}

fn matches_value(shape: &Value, value: &Value, check_formats: bool) -> bool {
    if let Some(alternatives) = shape["anyOf"].as_array() {
        return alternatives
            .iter()
            .any(|alternative| matches_value(alternative, value, check_formats));
    }
    if let Some(expected) = shape.get("const") {
        return expected == value;
    }
    if let Some(values) = shape["enum"].as_array() {
        return values.contains(value);
    }
    match shape["type"].as_str() {
        Some("object") => value.as_object().is_some_and(|fields| {
            shape["required"].as_array().is_none_or(|required| {
                required.iter().all(|field| {
                    field
                        .as_str()
                        .is_some_and(|field| fields.contains_key(field))
                })
            }) && fields
                .iter()
                .all(|(key, field)| match shape["properties"].get(key) {
                    Some(property) => matches_value(property, field, check_formats),
                    None => match &shape["additionalProperties"] {
                        Value::Bool(false) => false,
                        property => matches_value(property, field, check_formats),
                    },
                })
        }),
        Some("array") => value.as_array().is_some_and(|items| {
            let count = items.len() as u64;
            shape["minItems"]
                .as_u64()
                .is_none_or(|minimum| count >= minimum)
                && shape["maxItems"]
                    .as_u64()
                    .is_none_or(|maximum| count <= maximum)
                && items.iter().enumerate().all(|(index, item)| {
                    let item_shape = shape["prefixItems"].get(index).unwrap_or(&shape["items"]);
                    matches_value(item_shape, item, check_formats)
                })
        }),
        Some("null") => value.is_null(),
        Some("boolean") => value.is_boolean(),
        Some("string") => value.as_str().is_some_and(|text| {
            !check_formats
                || shape["format"] != "uuid"
                || (text.len() == 36 && Uuid::parse_str(text).is_ok())
        }),
        Some("integer") => {
            (value.is_i64() || value.is_u64())
                && value.as_f64().is_some_and(|number| {
                    shape["minimum"]
                        .as_f64()
                        .is_none_or(|minimum| number >= minimum)
                        && shape["maximum"]
                            .as_f64()
                            .is_none_or(|maximum| number <= maximum)
                })
        }
        Some("number") => value.is_number(),
        _ => true,
    }
}
