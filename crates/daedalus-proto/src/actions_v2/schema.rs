use super::client_local::{DocumentKind, Receipt};
use super::{ActionKind, BranchIntent, EventCursor, MAX_TERMINAL_GRID_CELLS, SettingsScope};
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
use crate::{Assignment, HistoryPageBounds, PaneId, PaneRole, ProjectSetupBaseline, WorkspaceId};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};
use uuid::Uuid;

pub(super) trait Shape {
    fn shape() -> Value;
    fn reply_shape() -> Value {
        Self::shape()
    }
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

fn history_fields(properties: Value) -> Value {
    let mut schema = fields(properties);
    schema["properties"]["page"] = HistoryPageBounds::shape();
    schema
}

macro_rules! shape {
    ($ty:ty, $value:expr, reply $reply:expr) => {
        impl Shape for $ty {
            fn shape() -> serde_json::Value {
                $value
            }
            fn reply_shape() -> serde_json::Value {
                $reply
            }
        }
    };
    ($ty:ty, $value:expr) => {
        impl Shape for $ty {
            fn shape() -> serde_json::Value {
                $value
            }
        }
    };
}

// Defaulted fields may be absent from requests and are always emitted in replies.
macro_rules! record {
    ($ty:ty { $($field:ident: $kind:ty),* $(,)? }
        $(defaulted { $($defaulted:ident: $defaulted_kind:ty),* $(,)? })?
        $(optional { $($optional:ident: $optional_kind:ty),* $(,)? })?) => {
        shape!($ty, object(
            json!({
                $(stringify!($field): <$kind>::shape(),)*
                $($(stringify!($defaulted): <$defaulted_kind>::shape(),)*)?
                $($(stringify!($optional): <$optional_kind>::shape(),)*)?
            }),
            vec![$(stringify!($field).into()),*]
        ), reply object(
            json!({
                $(stringify!($field): <$kind>::reply_shape(),)*
                $($(stringify!($defaulted): <$defaulted_kind>::reply_shape(),)*)?
                $($(stringify!($optional): <$optional_kind>::reply_shape(),)*)?
            }),
            vec![$(stringify!($field).into(),)* $($(stringify!($defaulted).into(),)*)?]
        ));
    };
}

mod agent_plan;
mod agent_team;
mod coordination;
mod workbench;
mod workspace;

record!(HistoryPageBounds {
    offset_from_bottom: usize,
    oldest_offset: usize,
    older_offset: usize,
    newer_offset: usize,
});

shape!(
    crate::task_tree::SplitNode,
    json!({
        "$anchor":"taskSplitNode",
        "description":"Up to 16 split levels. Leaves must match the tab panes in depth-first order.",
        "anyOf":[fields(json!({"leaf":PaneId::shape()})),fields(json!({"split":fields(json!({
            "axis":{"enum":["horizontal","vertical"]},
            "ratio":{"type":"integer","minimum":15,"maximum":85},
            "first":{"$ref":"#taskSplitNode"},
            "second":{"$ref":"#taskSplitNode"}
        }))}))]
    })
);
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
    json!({"enum": DefaultAgent::ALL.map(DefaultAgent::id)})
);
shape!(
    super::FileKind,
    json!({"enum": ["file", "directory", "symlink", "other"]})
);
record!(super::FileEntry {
    name: String,
    kind: super::FileKind,
    size: u64
});
record!(super::FilePage { relative: String, fallback: bool, entries: Vec<super::FileEntry>, next_offset: Option<usize> });
record!(super::FilePreview { text: Option<String>, truncated: bool, size: u64 });
shape!(
    super::DiffSection,
    json!({"enum":["staged","unstaged","untracked"]})
);
record!(super::LineCounts {
    added: u64,
    deleted: u64
});
record!(super::ChangedPath { conflicted:bool, path:String, old_path:Option<String>, index:String, worktree:String, staged:Option<super::LineCounts>, unstaged:Option<super::LineCounts> });
record!(super::ChangeSet { relative:String, branch:Option<String>, head:Option<String>, revision:String, entries:Vec<super::ChangedPath> });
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

    fn reply_shape() -> Value {
        json!({"type": "array", "items": T::reply_shape()})
    }
}

impl<T: Shape> Shape for Option<T> {
    const OPTIONAL: bool = true;

    fn shape() -> Value {
        json!({"anyOf": [T::shape(), {"type":"null"}]})
    }

    fn reply_shape() -> Value {
        json!({"anyOf": [T::reply_shape(), {"type":"null"}]})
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
    crate::task_tree::PaneDestination,
    json!({"anyOf": [
        fields(json!({"kind": {"const": "split"}, "workspace_id": WorkspaceId::shape(),
            "revision": u64::shape(), "neighbor": PaneId::shape(),
            "direction": {"enum": ["left", "right", "up", "down"]},
            "ratio": {"type":"integer","minimum":15,"maximum":85,
                "description":"Percentage of the left or top child."}})),
        fields(json!({"kind": {"const": "new_tab"}, "workspace_id": WorkspaceId::shape(),
            "revision": u64::shape(), "name": {"type":"string","minLength":1,"maxLength":120}})),
        fields(json!({"kind": {"const": "new_workspace"},
            "name": {"type":"string","minLength":1,"maxLength":120}}))
    ]})
);

shape!(
    EventCursor,
    fields(json!({"epoch": Uuid::shape(), "sequence": u64::shape()}))
);

record!(super::ActionEvent {
    cursor: EventCursor, workspace_id: Option<WorkspaceId>, action: String, origin: crate::actions::ActionOrigin
});

pub(super) fn definition(kind: ActionKind, mut request: Value) -> ActionDefinition {
    let id = kind.id();
    let mutates = kind.mutates();
    if matches!(
        kind,
        ActionKind::LaunchAssignment | ActionKind::LaunchRunner
    ) {
        request["description"] = json!(format!(
            "Each zero terminal dimension is treated as 1. The resulting cols × rows may occupy at most {MAX_TERMINAL_GRID_CELLS} visible cells. Windows daemons reject either dimension above 32767."
        ));
    }
    if kind == ActionKind::TerminalPasteImage {
        request["properties"]["png"] = json!({
            "type":"string", "contentEncoding":"base64", "contentMediaType":"image/png",
            "maxLength": 1_048_576_usize.div_ceil(3) * 4,
            "description":"Base64 PNG, at most 1 MiB before encoding."
        });
    }
    if matches!(
        kind,
        ActionKind::TerminalSaveTasks | ActionKind::TerminalSaveTaskTrees
    ) {
        let properties = if kind == ActionKind::TerminalSaveTaskTrees {
            &mut request["properties"]["layout"]["properties"]
        } else {
            &mut request["properties"]
        };
        let tabs = &mut properties["tasks"]["properties"]["tabs"];
        tabs["maxItems"] = json!(128);
        let ratio = &mut tabs["items"]["properties"]["ratio"];
        ratio["minimum"] = json!(15);
        ratio["maximum"] = json!(85);
    }
    if kind == ActionKind::WidgetMove {
        request["properties"]["position"]["minimum"] = json!(1);
    }
    let mut required = vec!["request".into()];
    if mutates {
        required.push("request_id".into());
    }
    let session_required = kind.is_client_local()
        || matches!(
            kind,
            ActionKind::InspectSession | ActionKind::TakeResizeOwnership
        );
    if matches!(kind, ActionKind::ClipboardWriteText | ActionKind::PickSave) {
        request["properties"]["text"]["description"] = json!("UTF-8 text, at most 256 KiB.");
    }
    if kind == ActionKind::OpenEditor {
        for field in ["line", "column"] {
            request["properties"][field]["anyOf"][0]["minimum"] = json!(1);
        }
    }
    if session_required {
        required.push("session_id".into());
    }
    let non_nil_id = || json!({"type":"string","format":"uuid","not":{"const":Uuid::nil()}});
    let input_schema = object(
        json!({
            "request": request,
            "request_id": if mutates { non_nil_id() } else { Option::<Uuid>::shape() },
            "session_id": if kind.is_client_local() { non_nil_id() } else if session_required { Uuid::shape() } else { Option::<Uuid>::shape() }
        }),
        required,
    );
    ActionDefinition {
        id: id.into(),
        description: description(kind).into(),
        mutates,
        input_schema,
        output_schema: fields(json!({"result": output(kind), "cursor": EventCursor::shape()})),
    }
}

fn description(kind: ActionKind) -> &'static str {
    use ActionKind::*;
    match kind {
        WorkspaceList => "List workspaces and their terminals",
        WorkspaceState => "Inspect a workspace and its terminals",
        InspectWorkspace => "Inspect workspace membership, settings revision and board summary",
        CreateWorkspaceOnly => "Create a workspace for later terminal provisioning",
        ListClientSessions => {
            "List connected desktop windows and browser tabs with their capabilities"
        }
        ClientRequestStatus => "Read a client-local request outcome using its private receipt",
        ClipboardReadText => "Request approval to read clipboard text on the selected client",
        ClipboardWriteText => "Request approval to write clipboard text on the selected client",
        PickOpen => "Request approval to choose and read a local TOML file",
        PickSave => "Request approval to save TOML through the selected client",
        OpenUrl => "Request approval to open an HTTP or HTTPS URL",
        NotificationShow => "Show a bounded custom notification on the selected viewer",
        FeedbackDraft => "Prepare editable feedback for review on the selected viewer",
        PaneView => "Focus a live task pane in one viewer, optionally setting zoom",
        OpenEditor => "Request approval to open a regular local file in the desktop editor",
        InspectSession => "Identify the calling UI session and its attribution",
        LaunchAssignment => "Start a new terminal from a reviewed saved assignment",
        LaunchRunner => "Start a reviewed saved Runner assignment",
        CreateWorkspace => "Create a workspace and start default terminals",
        CreateManualWorkspace => "Create a workspace for reviewed setup",
        ProvisionWorkspace => "Provision missing default terminals",
        RecentProjects => "List recent daemon-host projects",
        CloseWorkspace => "Close a workspace with explicit teardown options",
        StopWorkspace => "Stop a workspace's terminals and Compose containers and keep it listed",
        StartWorkspace => "Start a stopped workspace's Compose containers and default terminals",
        SetProjectOrder => "Set the order of project repositories in workspace lists",
        DiscoverWorktrees => "Discover worktrees on the daemon host",
        CreateWorktree => "Open a workspace in a new or existing branch",
        InspectSetup => "Inspect suggested commands and available executables",
        SaveAndLaunch => "Commit a reviewed setup and launch selected assignments",
        LaunchReviewed => "Start pending assignments from a reviewed setup",
        Install => "Run an installer selected during setup",
        SpawnPane => "Start a terminal with explicit launch options",
        ReplaceAgent => "Replace the reviewed Agent terminal",
        ClosePane => "Close a terminal and stop its process",
        RecoveryList => "Inspect dormant terminals and saved history (person only)",
        RecoveryGroup => "Open fresh shells for selected saved terminals (person only)",
        RecoveryOpen => "Open a fresh shell or resume a specific saved agent session (person only)",
        RecoveryDiscard => "Forget a dormant terminal and its history (person only)",
        RecoveryHistory => "Enable or disable workspace history recording (person only)",
        RecoveryClear => "Clear saved terminal history for the workspace (person only)",
        AutomationSaved => "Preview saved and live workspace rules, outcomes and helpers",
        AutomationStatus => "Read live workspace rules, outcomes and approved helpers",
        AutomationRule => "Set or disable a built-in automation rule for specific terminals",
        AutomationLifetime => "Choose whether an approved helper stops when its parent exits",
        TerminalPlacePane => {
            "Move a running shell to a split, new tab or new workspace on this daemon"
        }
        TerminalMovePane => "Move a running shell to another workspace on this daemon",
        TerminalRecords => "Read terminal labels and finished records",
        TerminalSaveRecords => {
            "Set labels, keep or release a finished record, or remove it against its revision"
        }
        TerminalTaskTrees => "Read shared terminal tasks and nested splits",
        TerminalSaveTaskTrees => {
            "Save terminal tasks and nested splits against the current revision"
        }
        TerminalTasks => "Read shared terminal task tabs and parked terminals",
        TerminalSaveTasks => "Save terminal task tabs against the current revision",
        TerminalNewShell => "Open a fresh shell beside a live terminal or in a selected directory",
        TerminalPasteImage => "Save a PNG on this host and paste its path into a selected terminal",
        TerminalSetPinned => "Pin or unpin a live terminal for all viewers (person only)",
        TerminalInput => "Send text and optionally Enter to the terminal",
        TerminalBytes => "Send encoded key or mouse input to the terminal",
        TerminalPaste => "Paste text using the PTY's terminal mode",
        TerminalResize => "Resize a terminal controlled by this client session",
        TakeResizeOwnership => "Make this session responsible for terminal size",
        TerminalSnapshot => "Read the current terminal grid",
        TerminalUpdates => "Resume grid deltas or recover a fresh snapshot",
        TerminalScrollback => "Read a page of terminal history",
        TerminalScrollbackAt => "Read terminal history around a retained row",
        SearchPane => "Find text in viewport and scrollback",
        FailureTrace => "Read a saved runner failure trace",
        ForwardFailure => "Paste a runner failure into the selected Agent terminal",
        ListFiles => "List a workspace directory or follow the selected terminal directory",
        PreviewFile => "Read up to 256 KiB of a workspace text file",
        ListChanges => "List Git changes for the selected terminal",
        CommitAll => {
            "Commit all reviewed changes in the selected terminal after explicit confirmation"
        }
        PreviewDiff => "Read up to 256 KiB of a Git diff or untracked file",
        PreviewImage => "Read a preview of a daemon workspace image",
        RunWorkspaceAction => "Run an action declared in the workspace manifest",
        GetSettings => "Read the workbench configuration and current revision",
        UpdateSettings => "Apply a revision-checked settings change",
        WidgetCreate => "Create a widget or instantiate an existing template",
        WidgetUpdate => "Update the selected widget",
        WidgetDuplicate => "Duplicate a widget under a new ID",
        WidgetRemove => "Remove the selected widget",
        WidgetMove => "Move a widget to a one-based final position",
        WidgetPin => "Pin or unpin the selected widget",
        WidgetPreview => "Preview the current widget draft",
        WidgetResults => "Read the workspace's widget results",
        WidgetRefresh => "Refresh the selected widget",
        WidgetActivate => "Activate a displayed widget control from a reviewed revision",
        WidgetInvoke => "Invoke a declared widget action from a reviewed revision",
        ListTemplates => "List the shared widget template library",
        UpdateTemplates => "Update the template library at the expected revision",
        DecodeTemplate => "Validate and decode a portable widget template",
        EncodeTemplate => "Encode a portable widget template",
        PreviewImport => "Review a workspace import from a document or repository",
        ResolveImport => "Preview conflict resolutions on the reviewed revision",
        ApplyImport => "Apply the reviewed workspace import",
        ExportWorkspace => "Export the workspace as a portable document",
        PreviewCreation => "Review a new workspace from portable configuration",
        ApplyCreation => "Create the workspace from the reviewed configuration",
        RepoStatus => "Check the daemon-host repository for a workspace document",
        AgentJoin => "Register an eligible Agent terminal on the board",
        AgentLeave => "Remove a board participant",
        AgentSelectOrchestrator => "Choose the workspace orchestrator",
        AgentList => "List board participants",
        AgentBoard => "Read the workspace board",
        AgentSetApprovalMode => "Set the dispatch approval policy",
        AgentDispatch => "Propose or dispatch a task",
        AgentDispatchChecked => "Propose or dispatch a task under the reviewed approval policy",
        AgentApprove => "Approve a pending proposal",
        AgentReject => "Reject a pending proposal",
        AgentClaim => "Claim a pending assigned task",
        AgentFinish => "Report an outcome for a claimed task",
        AgentCancel => "Cancel a task",
        AgentSend => "Send a message to a participant",
        AgentPeekInbox => "Preview unread messages for an online participant",
        AgentInbox => "Read a participant's tasks and messages",
        AgentTimeline => "Read board events from a sequence cursor",
        AgentSetNudges => "Turn idle nudges on or off for a participant",
        AgentReadInbox => "Read and clear a participant's unread messages",
        PublishStatus => "Publish a workspace status",
        ClearStatus => "Clear a workspace status",
        SetAgentStatus => "Set an Agent terminal's status",
        ReadActivity => "Read the workspace's recent activity",
        AgentPlanGet => "Read the workspace managed plan",
        AgentPlanApply => "Apply a managed plan command",
        TeamStart => "Start a team of agents",
        TeamStop => "Stop the team",
        AgentStart => "Start agents without a request",
        AgentRequest => "Ask the person for another agent",
        AgentRequestStart => "Start a requested agent",
        AgentRequestDecline => "Decline a requested agent",
        TeamWorktrees => "List team worktrees",
        TeamWorktreeRemove => "Remove a team worktree",
        TeamWorktreeRemoveClean => "Remove clean team worktrees",
        TeamShapes => "List team shapes",
        TeamShapeSave => "Save a team shape",
        TeamShapeDelete => "Delete a saved team shape",
    }
}

fn result(kind: &str, value: Value) -> Value {
    fields(json!({"type": {"const": kind}, "value": value}))
}

fn rpc(kind: &str, value: Value) -> Value {
    result("rpc", fields(json!({kind: value})))
}

fn output(kind: ActionKind) -> Value {
    use crate::terminal_grid::{GridDelta, GridRow, GridSnapshot, SearchMatch};
    use crate::types::{FailureTrace, GitWorktreeInfo, PaneSummary, WorkspaceInfo};
    use ActionKind::*;
    use coordination::ReplyShape;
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
    let agent_bus = |shape| rpc("AgentBus", coordination::reply(shape));
    match kind {
        ListClientSessions => result(
            "client_sessions",
            json!({
                "type": "array", "items": fields(json!({
                    "session_id": Uuid::shape(), "client_type": {"enum": ["desktop", "browser"]},
                    "capabilities": Vec::<String>::shape()
                }))
            }),
        ),
        ClientRequestStatus => result(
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
        ClipboardReadText | ClipboardWriteText | PickOpen | PickSave | OpenUrl | OpenEditor
        | PaneView | NotificationShow | FeedbackDraft => result("client_receipt", Uuid::shape()),
        WorkspaceList => rpc("Workspaces", Vec::<WorkspaceInfo>::shape()),
        RecentProjects => rpc("RecentProjects", Vec::<crate::RecentProject>::shape()),
        WorkspaceState => rpc("WorkspaceResolved", WorkspaceInfo::shape()),
        CreateWorkspaceOnly | CreateManualWorkspace => {
            rpc("WorkspaceCreated", WorkspaceInfo::shape())
        }
        InspectWorkspace => result(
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
        InspectSession => result(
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
        CreateWorkspace | ProvisionWorkspace | StartWorkspace | CreateWorktree => {
            result("provisioned", provision())
        }
        DiscoverWorktrees => rpc("Worktrees", Vec::<GitWorktreeInfo>::shape()),
        InspectSetup => rpc("SetupInspection", crate::SetupInspection::shape()),
        SaveAndLaunch | LaunchReviewed => result(
            "setup",
            fields(json!({
                "committed": bool::shape(), "baseline": ProjectSetupBaseline::shape(),
                "outcomes": {"type":"array", "items": fields(json!({
                    "assignment_id": String::shape(), "role": PaneRole::shape(),
                    "pane": Option::<PaneSummary>::shape(), "error_code": Option::<String>::shape()
                }))}
            })),
        ),
        TerminalSnapshot => rpc("Snapshot", GridSnapshot::shape()),
        TerminalUpdates => result(
            "terminal",
            fields(json!({
                "snapshot": Option::<GridSnapshot>::shape(), "deltas": Vec::<GridDelta>::shape(), "resize_owner": Option::<Uuid>::shape()
            })),
        ),
        TakeResizeOwnership => result("resize_owner", fields(json!({"owner": Uuid::shape()}))),
        TerminalScrollback => rpc(
            "ScrollbackRows",
            history_fields(json!({
                "pane_id": PaneId::shape(), "total_scrollback": usize::shape(), "rows": Vec::<GridRow>::shape()
            })),
        ),
        TerminalScrollbackAt => rpc(
            "ScrollbackAt",
            history_fields(json!({
                "pane_id": PaneId::shape(), "history_generation": u64::shape(),
                "total_scrollback": usize::shape(), "offset_from_bottom": Option::<usize>::shape(),
                "rows": Vec::<GridRow>::shape()
            })),
        ),
        SearchPane => rpc(
            "SearchMatches",
            fields(json!({
                "pane_id": PaneId::shape(), "total_scrollback": usize::shape(),
                "matches": Vec::<SearchMatch>::shape()
            })),
        ),
        FailureTrace => rpc("FailureTrace", Option::<FailureTrace>::shape()),
        ForwardFailure => result("forwarded", fields(json!({"exit_code": i32::shape()}))),
        ListFiles => result("files", super::FilePage::reply_shape()),
        ListChanges => result("changes", super::ChangeSet::reply_shape()),
        CommitAll => result("committed", String::shape()),
        PreviewFile | PreviewDiff => result("file_preview", super::FilePreview::reply_shape()),
        PreviewImage => rpc(
            "ImagePreview",
            fields(json!({
                "width": {"type": "integer", "minimum": 1, "maximum": crate::rpc::ImagePreview::MAX_EDGE},
                "height": {"type": "integer", "minimum": 1, "maximum": crate::rpc::ImagePreview::MAX_EDGE},
                "rgba": {"type": "array", "items": u8::shape(), "minItems": 4,
                    "maxItems": crate::rpc::ImagePreview::MAX_EDGE.pow(2) * 4,
                    "description": "RGBA bytes in row order, four bytes per pixel."}
            })),
        ),
        AutomationSaved | AutomationStatus | AutomationRule | AutomationLifetime => {
            result("automation", super::AutomationState::reply_shape())
        }
        TerminalRecords | TerminalSaveRecords => {
            result("records", super::TerminalRecords::reply_shape())
        }
        TerminalPlacePane => result(
            "pane_placed",
            fields(json!({"workspace_id": WorkspaceId::shape()})),
        ),
        TerminalMovePane | TerminalTaskTrees | TerminalSaveTaskTrees => {
            result("task_trees", crate::task_tree::TaskLayout::reply_shape())
        }
        TerminalTasks | TerminalSaveTasks => result("tasks", super::TerminalTasks::reply_shape()),
        RecoveryGroup => result("recovered", Vec::<super::RecoveryOutcome>::reply_shape()),
        RecoveryList => result("recovery", super::RecoveryState::reply_shape()),
        TerminalNewShell | RecoveryOpen | Install | LaunchAssignment | LaunchRunner | SpawnPane
        | ReplaceAgent => rpc("PaneSpawned", PaneSummary::shape()),
        GetSettings => rpc("Workbench", WorkbenchState::reply_shape()),
        UpdateSettings | WidgetCreate | WidgetUpdate | WidgetDuplicate | WidgetRemove
        | WidgetMove | WidgetPin | ApplyImport => {
            let state = WorkbenchState::reply_shape();
            result(
                "rpc",
                json!({"anyOf": [
                    fields(json!({"Workbench": state})),
                    fields(json!({"WorkbenchConflict": state}))
                ]}),
            )
        }
        WidgetPreview => rpc("WidgetResult", WidgetResult::reply_shape()),
        WidgetResults | WidgetRefresh => rpc("WidgetResults", Vec::<WidgetSnapshot>::reply_shape()),
        WidgetActivate | WidgetInvoke => rpc("WidgetAction", WidgetActionResult::reply_shape()),
        ListTemplates => rpc("WidgetLibrary", WidgetLibrary::reply_shape()),
        UpdateTemplates => {
            let library = WidgetLibrary::reply_shape();
            result(
                "rpc",
                json!({"anyOf": [
                    fields(json!({"WidgetLibrary": library})),
                    fields(json!({"WidgetLibraryConflict": library}))
                ]}),
            )
        }
        DecodeTemplate => rpc("WidgetTemplate", WidgetTemplate::reply_shape()),
        EncodeTemplate | ExportWorkspace => rpc("WorkbenchToml", String::shape()),
        PreviewImport | ResolveImport => rpc(
            "WorkspaceImportPreview",
            WorkspaceImportPreview::reply_shape(),
        ),
        PreviewCreation => rpc(
            "WorkspaceCreationPreview",
            crate::workbench::WorkspaceCreationPreview::reply_shape(),
        ),
        ApplyCreation => rpc("WorkbenchCreated", WorkspaceInfo::shape()),
        RepoStatus => rpc("WorkspaceRepoStatus", Option::<bool>::shape()),
        ReadActivity => rpc("Activity", ActivityPage::shape()),
        AgentPlanGet | AgentPlanApply => rpc("AgentPlan", crate::agent_plan::Reply::shape()),
        TeamStart
        | TeamStop
        | AgentStart
        | AgentRequestStart
        | AgentRequestDecline
        | TeamWorktrees
        | TeamWorktreeRemove
        | TeamWorktreeRemoveClean
        | TeamShapes
        | TeamShapeSave
        | TeamShapeDelete => rpc("AgentTeam", crate::agent_team::Reply::shape()),
        AgentRequest => agent_bus(ReplyShape::Updated),
        AgentList => agent_bus(ReplyShape::Members),
        AgentBoard => agent_bus(ReplyShape::Board),
        AgentDispatch | AgentDispatchChecked => agent_bus(ReplyShape::DispatchDecision),
        AgentApprove => agent_bus(ReplyShape::Dispatched),
        AgentClaim => agent_bus(ReplyShape::Claimed),
        AgentPeekInbox | AgentInbox | AgentReadInbox => agent_bus(ReplyShape::Inbox),
        AgentTimeline => agent_bus(ReplyShape::Timeline),
        AgentJoin
        | AgentLeave
        | AgentSelectOrchestrator
        | AgentSetApprovalMode
        | AgentReject
        | AgentFinish
        | AgentCancel
        | AgentSend
        | AgentSetNudges => agent_bus(ReplyShape::Updated),
        CloseWorkspace | StopWorkspace | SetProjectOrder | RunWorkspaceAction | ClosePane
        | RecoveryDiscard | RecoveryHistory | RecoveryClear | TerminalPasteImage
        | TerminalSetPinned | TerminalInput | TerminalBytes | TerminalPaste | TerminalResize
        | PublishStatus | ClearStatus | SetAgentStatus => result("rpc", json!({"const": "Ok"})),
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
    if shape["$ref"] == "#taskSplitNode" {
        static NODE: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
        return matches_value(
            NODE.get_or_init(crate::task_tree::SplitNode::shape),
            value,
            check_formats,
        );
    }
    if shape["not"].get("const") == Some(value) {
        return false;
    }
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
            shape["maxLength"]
                .as_u64()
                .is_none_or(|max| text.chars().count() as u64 <= max)
                && (!check_formats
                    || shape["format"] != "uuid"
                    || (text.len() == 36 && Uuid::parse_str(text).is_ok()))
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
