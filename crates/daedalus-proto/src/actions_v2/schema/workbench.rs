use super::{Shape, fields, json, object};
use crate::{Assignment, PaneId, PaneRole, PaneSummary, StatusLevel, WidgetConfig, workbench::*};
use std::collections::BTreeMap;

shape!(
    WorkbenchState,
    object(
        json!({
            "revision": u64::shape(), "document": workspace_document_reply(),
            "repo_baseline": workspace_document_reply(),
        }),
        vec!["revision".into(), "document".into()]
    )
);

record!(WidgetLibrary {
    revision: u64,
    templates: Vec<WidgetTemplate>,
});

record!(MergeConflict {
    path: String,
} optional {
    base: Option<String>,
    local: Option<String>,
    incoming: Option<String>,
});

shape!(
    WorkspaceImportPreview,
    fields(json!({
        "workspace_id": crate::WorkspaceId::shape(), "revision": u64::shape(),
        "incoming": workspace_document_reply(), "current": workspace_document_reply(),
        "proposed": workspace_document_reply(), "linked": bool::shape(),
        "conflicts": Vec::<MergeConflict>::shape(),
    }))
);

record!(WorkspaceCreationPreview {
    root_dir: std::path::PathBuf,
    incoming: WorkspaceDocument,
    linked: bool,
});

pub(super) fn creation_preview_reply() -> serde_json::Value {
    let mut shape = WorkspaceCreationPreview::shape();
    shape["properties"]["incoming"] = workspace_document_reply();
    shape
}

record!(WorkspaceDocument {
    version: u32,
    name: String,
} optional {
    assignments: Vec<Assignment>,
    layout: WorkbenchLayout,
    pane_widgets: Option<PaneWidgets>,
    templates: Vec<WidgetTemplate>,
    widgets: Vec<WidgetInstance>,
});

fn workspace_document_reply() -> serde_json::Value {
    let mut shape = WorkspaceDocument::shape();
    shape["required"] = json!([
        "version",
        "name",
        "assignments",
        "layout",
        "templates",
        "widgets"
    ]);
    shape["properties"]["layout"]["required"] = json!(["split_view", "splits"]);
    shape
}

record!(PaneWidgets {

} optional {
    service: WidgetConfig,
    runner: WidgetConfig,
    service_enabled: Option<bool>,
    runner_enabled: Option<bool>,
    hide_cargo_test: bool,
    hide_cargo_check: bool,
});

record!(WorkbenchLayout {

} optional {
    split_view: bool,
    splits: BTreeMap<String, u16>,
});

record!(WidgetTemplate {
    id: String,
    name: String,
    definition: WidgetDefinition,
});

record!(WidgetInstance {
    id: String,
    name: String,
    pinned: bool,
} optional {
    template: Option<String>,
    definition: Option<WidgetDefinition>,
});

record!(WidgetDefinition {

} optional {
    sources: Vec<NamedSource>,
    display: WidgetDisplay,
    rules: Vec<WidgetRule>,
    actions: Vec<NamedAction>,
});

record!(WorkspaceCommand {
    argv: Vec<String>,
} optional {
    env: Vec<String>,
    timeout_seconds: Option<u32>,
});

record!(RefreshPolicy {

} optional {
    interval_seconds: Option<u32>,
    on_runner_completion: bool,
});

record!(WidgetDisplay {

} optional {
    icon: Option<String>,
    style: WidgetStyle,
    primary_action: Option<String>,
    summary: Vec<WidgetField>,
    details: Vec<WidgetField>,
    elements: Vec<WidgetElement>,
    appearance: WidgetAppearance,
});

record!(WidgetAppearance {

} optional {
    accent: Option<String>,
    width: Option<u16>,
    density: WidgetDensity,
    surface: WidgetSurface,
    status: WidgetStatusPresentation,
});

record!(WidgetField {
    source: String,
    field: String,
} optional {
    label: Option<String>,
});

record!(WidgetRule {
    field: WidgetField,
    condition: WidgetCondition,
    level: StatusLevel,
});

record!(WidgetResult {
    label: String,
    level: StatusLevel,
    details: Vec<(String, String)>,
} optional {
    element_values: BTreeMap<String, BTreeMap<String, String>>,
});

record!(WidgetSnapshot {
    id: String,
    result: WidgetResult,
});

shape!(ConflictChoice, json!({"enum": ["local", "incoming"]}));
shape!(WidgetStyle, json!({"enum": ["badge", "button", "led"]}));
shape!(
    WidgetDensity,
    json!({"enum": ["compact", "standard", "spacious"]})
);
shape!(
    WidgetSurface,
    json!({"enum": ["automatic", "flat", "outline"]})
);
shape!(
    WidgetStatusPresentation,
    json!({"enum": ["light_and_text", "light", "text"]})
);
shape!(
    WorkspaceImportSource,
    json!({"anyOf": [
        {"const": "Repo"}, fields(json!({"Text": String::shape()}))
    ]})
);
shape!(
    WidgetActionResult,
    json!({"anyOf": [
        fields(json!({"Pane": PaneId::shape()})),
        fields(json!({"OpenUrl": String::shape()})),
        fields(json!({"Output": WidgetResult::shape()})),
        fields(json!({"RunnerStarted": PaneSummary::shape()}))
    ]})
);

fn kind(id: &str, required: serde_json::Value, optional: serde_json::Value) -> serde_json::Value {
    let mut properties = required.as_object().unwrap().clone();
    properties.insert("kind".into(), json!({"const": id}));
    let required = properties.keys().cloned().collect();
    properties.extend(optional.as_object().unwrap().clone());
    object(properties.into(), required)
}

shape!(
    CommandOutput,
    json!({"anyOf": [
        kind("exit_status", json!({}), json!({})),
        kind("text", json!({}), json!({"contains": Option::<String>::shape()})),
        kind("json", json!({}), json!({})),
        kind("widget_result", json!({}), json!({}))
    ]})
);
shape!(
    WidgetCondition,
    json!({"anyOf": [
        kind("equals", json!({"value": String::shape()}), json!({})),
        kind("contains", json!({"value": String::shape()}), json!({})),
        kind("greater_than", json!({"value": {"type":"integer"}}), json!({})),
        kind("missing", json!({}), json!({}))
    ]})
);
shape!(
    WidgetElement,
    json!({"anyOf": [
        kind("label", json!({"text": String::shape()}), json!({})),
        kind("status", json!({}), json!({})),
        kind("counter", json!({"source": String::shape(), "field": String::shape()}), json!({"label": Option::<String>::shape()})),
        kind("progress", json!({"source": String::shape(), "field": String::shape(), "max": u64::shape()}), json!({"label": Option::<String>::shape()})),
        kind("button", json!({"action": String::shape()}), json!({}))
    ]})
);
shape!(NamedSource, {
    let id = || json!({"id": String::shape()});
    json!({"anyOf": [
        kind("git", id(), json!({})),
        kind("port", id(), json!({"port": Option::<u16>::shape(), "service": Option::<String>::shape()})),
        kind("container", id(), json!({"name": Option::<String>::shape()})),
        kind("runner", id(), json!({"assignment": Option::<String>::shape()})),
        kind("published", json!({"id": String::shape(), "key": String::shape()}), json!({})),
        kind("command", json!({"id": String::shape(), "command": WorkspaceCommand::shape()}), json!({
            "refresh": RefreshPolicy::shape(), "output": CommandOutput::shape()
        })),
        kind("pane", json!({"id": String::shape(), "role": PaneRole::shape(), "config": WidgetConfig::shape()}), json!({}))
    ]})
});
shape!(NamedAction, {
    let common = || json!({"id": String::shape(), "label": String::shape()});
    let mut role = common();
    role["role"] = PaneRole::shape();
    let mut url = common();
    url["url"] = String::shape();
    let mut command = common();
    command["command"] = WorkspaceCommand::shape();
    json!({"anyOf": [
        kind("diff", common(), json!({})),
        kind("terminal", role.clone(), json!({})),
        kind("logs", role, json!({})),
        kind("open_url", url, json!({})),
        kind("command", command, json!({"run_in_runner": bool::shape()}))
    ]})
});
