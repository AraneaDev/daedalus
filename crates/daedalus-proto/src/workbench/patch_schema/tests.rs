use super::validate_definition;
use crate::workbench::{
    CommandOutput, NamedAction, NamedSource, RefreshPolicy, WidgetAction, WidgetAppearance,
    WidgetCondition, WidgetDefinition, WidgetDensity, WidgetDisplay, WidgetElement, WidgetField,
    WidgetRule, WidgetSource, WidgetStatusPresentation, WidgetStyle, WidgetSurface,
    WorkspaceCommand,
};
use crate::{PaneRole, StatusLevel, WidgetConfig};
use serde_json::{Value, json, to_value};

fn definition() -> WidgetDefinition {
    let command = WorkspaceCommand {
        argv: vec!["check".into()],
        env: vec!["MODE=test".into()],
        timeout_seconds: Some(10),
    };
    let field = WidgetField {
        source: "source-0".into(),
        field: "value".into(),
        label: Some("Value".into()),
    };
    let sources = [
        WidgetSource::Git,
        WidgetSource::Port {
            port: Some(8080),
            service: Some("web".into()),
        },
        WidgetSource::Container {
            name: Some("web".into()),
        },
        WidgetSource::Runner {
            assignment: Some("check".into()),
        },
        WidgetSource::Published {
            key: "build".into(),
        },
        WidgetSource::Pane {
            role: PaneRole::Runner,
            config: WidgetConfig {
                preset: Some("test".into()),
                label: Some("Tests".into()),
                show_duration: Some(true),
                show_warnings: Some(true),
            },
        },
    ]
    .into_iter()
    .chain(
        [
            CommandOutput::ExitStatus,
            CommandOutput::Text {
                contains: Some("pass".into()),
            },
            CommandOutput::Json,
            CommandOutput::WidgetResult,
        ]
        .into_iter()
        .map(|output| WidgetSource::Command {
            command: command.clone(),
            refresh: RefreshPolicy {
                interval_seconds: Some(30),
                on_runner_completion: true,
            },
            output,
        }),
    )
    .enumerate()
    .map(|(index, source)| NamedSource {
        id: format!("source-{index}"),
        source,
    })
    .collect();
    let rules = [
        WidgetCondition::Equals { value: "ok".into() },
        WidgetCondition::Contains {
            value: "warning".into(),
        },
        WidgetCondition::GreaterThan { value: 1 },
        WidgetCondition::Missing,
    ]
    .into_iter()
    .map(|condition| WidgetRule {
        field: field.clone(),
        condition,
        level: StatusLevel::Warn,
    })
    .collect();
    let actions = [
        WidgetAction::Diff,
        WidgetAction::Terminal {
            role: PaneRole::Runner,
        },
        WidgetAction::Logs {
            role: PaneRole::Service,
        },
        WidgetAction::OpenUrl {
            url: "https://example.com".into(),
        },
        WidgetAction::Command {
            command,
            run_in_runner: true,
        },
    ]
    .into_iter()
    .enumerate()
    .map(|(index, action)| NamedAction {
        id: format!("action-{index}"),
        label: format!("Action {index}"),
        action,
    })
    .collect();
    WidgetDefinition {
        sources,
        display: WidgetDisplay {
            icon: Some("git".into()),
            style: WidgetStyle::Button,
            primary_action: Some("action-0".into()),
            summary: vec![field.clone()],
            details: vec![field.clone()],
            elements: vec![
                WidgetElement::Label { text: "Git".into() },
                WidgetElement::Status,
                WidgetElement::Counter {
                    field: field.clone(),
                },
                WidgetElement::Progress { field, max: 100 },
                WidgetElement::Button {
                    action: "action-0".into(),
                },
            ],
            appearance: WidgetAppearance {
                accent: Some("#537FA2".into()),
                width: Some(200),
                density: WidgetDensity::Compact,
                surface: WidgetSurface::Outline,
                status: WidgetStatusPresentation::Light,
            },
        },
        rules,
        actions,
    }
}

#[test]
fn strict_patch_accepts_all_serialized_widget_shapes_and_variants() {
    let widget = definition();
    let value = to_value(&widget).unwrap();

    validate_definition(&value).unwrap();
    assert_eq!(
        serde_json::from_value::<WidgetDefinition>(value).unwrap(),
        widget,
    );
}

#[test]
fn strict_patch_rejects_unknown_null_removals_in_each_widget_shape_and_variant() {
    let value = to_value(definition()).unwrap();
    let mut paths = Vec::new();
    object_paths(&value, "", "definition", &mut paths);
    for (pointer, path) in paths {
        let mut patch = value.clone();
        patch
            .pointer_mut(&pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown_test_key".into(), Value::Null);

        let error = validate_definition(&patch).unwrap_err().to_string();

        assert!(
            error.contains(&format!("{path}.unknown_test_key")),
            "{error}"
        );
    }
}

#[test]
fn strict_patch_rejects_known_fields_on_other_variants() {
    let alternatives = [
        (
            json!({"sources": [{"kind": "git", "output": null}]}),
            "definition.sources[0].output",
        ),
        (
            json!({"sources": [{"kind": "command", "output": {"kind": "json", "contains": null}}]}),
            "definition.sources[0].output.contains",
        ),
        (
            json!({"actions": [{"kind": "diff", "role": null}]}),
            "definition.actions[0].role",
        ),
        (
            json!({"display": {"elements": [{"kind": "status", "text": null}]}}),
            "definition.display.elements[0].text",
        ),
        (
            json!({"rules": [{"condition": {"kind": "missing", "value": null}}]}),
            "definition.rules[0].condition.value",
        ),
    ];
    for (patch, path) in alternatives {
        let error = validate_definition(&patch).unwrap_err();

        assert_eq!(
            error.to_string(),
            format!("Unknown widget patch field '{path}'.")
        );
    }
}

fn object_paths(value: &Value, pointer: &str, path: &str, paths: &mut Vec<(String, String)>) {
    match value {
        Value::Object(object) => {
            paths.push((pointer.into(), path.into()));
            for (key, child) in object {
                object_paths(
                    child,
                    &format!("{pointer}/{key}"),
                    &format!("{path}.{key}"),
                    paths,
                );
            }
        }
        Value::Array(array) => {
            for (index, child) in array.iter().enumerate() {
                object_paths(
                    child,
                    &format!("{pointer}/{index}"),
                    &format!("{path}[{index}]"),
                    paths,
                );
            }
        }
        _ => {}
    }
}
