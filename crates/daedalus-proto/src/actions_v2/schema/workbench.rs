use super::{Shape, fields, json, object};
use crate::{Assignment, PaneId, PaneRole, PaneSummary, StatusLevel, WidgetConfig, workbench::*};
use std::collections::BTreeMap;

record!(WorkbenchState {
    revision: u64,
    document: WorkspaceDocument,
} optional {
    repo_baseline: WorkspaceDocument,
});

record!(WidgetLibrary {
    revision: u64,
    templates: Vec<WidgetTemplate>,
});

record!(MergeConflict {
    path: String,
} defaulted {
    base: Option<String>,
    local: Option<String>,
    incoming: Option<String>,
});

record!(WorkspaceImportPreview {
    workspace_id: crate::WorkspaceId,
    revision: u64,
    incoming: WorkspaceDocument,
    current: WorkspaceDocument,
    proposed: WorkspaceDocument,
    linked: bool,
    conflicts: Vec<MergeConflict>,
});

record!(WorkspaceCreationPreview {
    root_dir: std::path::PathBuf,
    incoming: WorkspaceDocument,
    linked: bool,
});

record!(WorkspaceDocument {
    version: u32,
    name: String,
} defaulted {
    assignments: Vec<Assignment>,
    layout: WorkbenchLayout,
    templates: Vec<WidgetTemplate>,
    widgets: Vec<WidgetInstance>,
} optional {
    pane_widgets: Option<PaneWidgets>,
});

record!(PaneWidgets {} defaulted {
    service: WidgetConfig,
    runner: WidgetConfig,
    service_enabled: Option<bool>,
    runner_enabled: Option<bool>,
    hide_cargo_test: bool,
    hide_cargo_check: bool,
});

record!(WorkbenchLayout {} defaulted {
    split_view: bool,
    splits: BTreeMap<String, u16>,
} optional {
    upper_preset: String,
    lower_preset: String,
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

record!(WidgetDefinition {} defaulted {
    sources: Vec<NamedSource>,
    display: WidgetDisplay,
    rules: Vec<WidgetRule>,
    actions: Vec<NamedAction>,
});

record!(WorkspaceCommand {
    argv: Vec<String>,
} defaulted {
    env: Vec<String>,
} optional {
    timeout_seconds: Option<u32>,
});

record!(RefreshPolicy {} defaulted {
    interval_seconds: Option<u32>,
    on_runner_completion: bool,
});

record!(WidgetDisplay {} defaulted {
    icon: Option<String>,
    summary: Vec<WidgetField>,
    details: Vec<WidgetField>,
} optional {
    style: WidgetStyle,
    primary_action: Option<String>,
    elements: Vec<WidgetElement>,
    appearance: WidgetAppearance,
});

record!(WidgetAppearance {} defaulted {
    density: WidgetDensity,
    surface: WidgetSurface,
    status: WidgetStatusPresentation,
} optional {
    accent: Option<String>,
    width: Option<u16>,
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
    observed_keys: BTreeMap<String, Vec<String>>,
});

record!(WidgetSnapshot {
    id: String,
    result: WidgetResult,
} optional {
    workbench_revision: u64,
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
    widget_action_result(WidgetResult::shape()),
    reply widget_action_result(WidgetResult::reply_shape())
);

fn widget_action_result(output: serde_json::Value) -> serde_json::Value {
    json!({"anyOf": [
        fields(json!({"Pane": PaneId::shape()})),
        fields(json!({"OpenUrl": String::shape()})),
        fields(json!({"Output": output})),
        fields(json!({"RunnerStarted": PaneSummary::shape()}))
    ]})
}

fn kind(id: &str, required: serde_json::Value, optional: serde_json::Value) -> serde_json::Value {
    let mut properties = required.as_object().unwrap().clone();
    properties.insert("kind".into(), json!({"const": id}));
    let required = properties.keys().cloned().collect();
    properties.extend(optional.as_object().unwrap().clone());
    object(properties.into(), required)
}

shape!(
    CommandOutput,
    command_output(false),
    reply command_output(true)
);

fn command_output(reply: bool) -> serde_json::Value {
    let text = json!({"contains": Option::<String>::shape()});
    json!({"anyOf": [
        kind("exit_status", json!({}), json!({})),
        if reply { kind("text", text, json!({})) } else { kind("text", json!({}), text) },
        kind("json", json!({}), json!({})),
        kind("widget_result", json!({}), json!({}))
    ]})
}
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
shape!(NamedSource, named_source(false), reply named_source(true));

fn named_source(reply: bool) -> serde_json::Value {
    let id = || json!({"id": String::shape()});
    let with_defaults = |variant, mut required: serde_json::Value, defaults: serde_json::Value| {
        if reply {
            required
                .as_object_mut()
                .unwrap()
                .extend(defaults.as_object().unwrap().clone());
            kind(variant, required, json!({}))
        } else {
            kind(variant, required, defaults)
        }
    };
    let (command, refresh, output, config) = if reply {
        (
            WorkspaceCommand::reply_shape(),
            RefreshPolicy::reply_shape(),
            CommandOutput::reply_shape(),
            WidgetConfig::reply_shape(),
        )
    } else {
        (
            WorkspaceCommand::shape(),
            RefreshPolicy::shape(),
            CommandOutput::shape(),
            WidgetConfig::shape(),
        )
    };
    json!({"anyOf": [
        kind("git", id(), json!({})),
        with_defaults("port", id(), json!({"port": Option::<u16>::shape(), "service": Option::<String>::shape()})),
        with_defaults("container", id(), json!({"name": Option::<String>::shape()})),
        with_defaults("runner", id(), json!({"assignment": Option::<String>::shape()})),
        kind("published", json!({"id": String::shape(), "key": String::shape()}), json!({})),
        with_defaults("command", json!({"id": String::shape(), "command": command}), json!({
            "refresh": refresh, "output": output
        })),
        kind("pane", json!({"id": String::shape(), "role": PaneRole::shape(), "config": config}), json!({}))
    ]})
}

shape!(
    NamedAction,
    named_action(WorkspaceCommand::shape()),
    reply named_action(WorkspaceCommand::reply_shape())
);

fn named_action(command_shape: serde_json::Value) -> serde_json::Value {
    let common = || json!({"id": String::shape(), "label": String::shape()});
    let mut role = common();
    role["role"] = PaneRole::shape();
    let mut url = common();
    url["url"] = String::shape();
    let mut command = common();
    command["command"] = command_shape;
    json!({"anyOf": [
        kind("diff", common(), json!({})),
        kind("terminal", role.clone(), json!({})),
        kind("logs", role, json!({})),
        kind("open_url", url, json!({})),
        kind("command", command, json!({"run_in_runner": bool::shape()}))
    ]})
}
