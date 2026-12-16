use super::*;
use daedalus_proto::actions::DefaultAgent;
use daedalus_proto::workbench::{
    ConflictChoice, MergeConflict, PaneWidgets, WorkbenchState, WorkspaceImportPreview,
};
use daedalus_proto::{ClientMessage, ResponsePayload};
use daedalus_ui::settings::{Control, SettingsAction};
use daedalus_ui::workspace_widgets::{self, WorkspaceWidgets};

mod agent_status;

mod layout_saves;
mod settings_diagnostics;

mod settings_pages;
mod sharing_import;
mod side_panels;

mod templates;
mod widget_actions;

mod widget_settings;

fn workbench_snapshot(revision: u64) -> daedalus_proto::workbench::WorkbenchState {
    daedalus_proto::workbench::WorkbenchState {
        revision,
        document: daedalus_proto::workbench::WorkspaceDocument::new("Workbench".into()),
        repo_baseline: None,
    }
}

fn modern_client(ws: WorkspaceInfo) -> Workbench {
    let mut w = Workbench::new();
    daemon_capabilities(&mut w, true);
    w.app.state.set_workspaces(vec![ws]);
    w.app
        .handle_daemon_event(UiEvent::WorkbenchCapability(true));
    w.app.open_workspace_settings();
    w
}

fn daemon_workbench_reply(
    w: &mut Workbench,
    id: WorkspaceId,
    operation: WorkbenchOperation,
    result: Result<ResponsePayload, String>,
) {
    w.app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: id,
        operation,
        response: Box::new(result),
    });
}

fn daemon_widget_readings(w: &mut Workbench, id: WorkspaceId, response: ResponsePayload) {
    let revision = w.app.state.workbench.as_ref().unwrap().1.revision;
    let navigation = w.app.state.terminal_navigation();
    daemon_workbench_reply(
        w,
        id,
        WorkbenchOperation::WidgetRead {
            revision,
            navigation,
        },
        Ok(response),
    );
}

fn snapshot_with_runner_label(revision: u64, label: &str) -> WorkbenchState {
    let mut state = workbench_snapshot(revision);
    let mut pane_widgets = PaneWidgets::default();
    pane_widgets.runner.label = Some(label.into());
    state.document.pane_widgets = Some(pane_widgets);
    state
}

fn apply_control(w: &mut Workbench, control: Control) {
    let action = w.app.state.settings.activate(control);
    w.app.handle_settings_action(action);
}

fn timed_widget(name: &str) -> daedalus_proto::workbench::WidgetInstance {
    use daedalus_proto::workbench::{
        CommandOutput, NamedSource, RefreshPolicy, WidgetDefinition, WidgetInstance, WidgetSource,
        WorkspaceCommand,
    };
    WidgetInstance {
        id: "timer".into(),
        name: name.into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition {
            sources: vec![NamedSource {
                id: "heartbeat".into(),
                source: WidgetSource::Command {
                    command: WorkspaceCommand {
                        argv: vec!["cargo".into(), "--argument with spaces".into()],
                        env: vec!["TEST_OPTIONS".into()],
                        timeout_seconds: Some(20),
                    },
                    refresh: RefreshPolicy {
                        interval_seconds: Some(30),
                        on_runner_completion: true,
                    },
                    output: CommandOutput::ExitStatus,
                },
            }],
            ..Default::default()
        }),
    }
}

fn next_layout_save(w: &Workbench, id: WorkspaceId) -> (WorkbenchOperation, u64, WorkbenchState) {
    w.commands
        .try_iter()
        .find_map(|command| {
            let UiCommand::Workbench {
                operation, request, ..
            } = command
            else {
                return None;
            };
            let ClientMessage::UpdateWorkbench {
                workspace_id,
                revision,
                document,
                layout_only: true,
                edit: None,
            } = *request
            else {
                return None;
            };
            assert_eq!(workspace_id, id);
            Some((
                operation,
                revision,
                WorkbenchState {
                    revision: revision + 1,
                    document,
                    repo_baseline: None,
                },
            ))
        })
        .expect("expected layout save")
}

fn status_client(workspace: WorkspaceInfo) -> Workbench {
    let mut w = modern_client(workspace);
    w.app.state.connection = ConnectionState::Connected;
    w
}

fn status_request(w: &mut Workbench) -> (WorkbenchOperation, ClientMessage) {
    let UiCommand::Workbench {
        operation: operation @ WorkbenchOperation::StatusEdit(_),
        request,
        ..
    } = w.command()
    else {
        panic!("expected a workspace status update");
    };
    (operation, *request)
}

#[test]
fn stale_painted_assignment_picker_option_does_not_activate_the_field_beneath_it() {
    use daedalus_ui::settings::PresetExecutable;
    let metrics = ViewportMetrics {
        size: (1200, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    for (picker, option, below) in [
        (
            Control::Role,
            Control::ChooseRole(daedalus_proto::PaneRole::Agent),
            Control::Executable,
        ),
        (
            Control::ExecutablePreset,
            Control::ChooseExecutablePreset(PresetExecutable::Custom),
            Control::Argument(0),
        ),
    ] {
        let mut w = modern_client(workspace("Launch presets"));
        apply_control(&mut w, Control::AddAgent(DefaultAgent::Claude));
        apply_control(&mut w, picker);
        let settings = &w.app.state.settings;
        let layout = settings.layout(settings.modal_rect(1200., 900., 1.), 1.);
        let rect = layout
            .controls
            .iter()
            .find(|(control, _)| *control == option)
            .unwrap()
            .1;
        w.app.pointer.position = (rect.x + 5., rect.y + 5.);
        w.app.record_painted_settings_controls(metrics);
        apply_control(&mut w, picker);

        w.app.click_at(metrics);
        assert_eq!(w.app.state.settings.focus, picker);
        w.app.record_painted_settings_controls(metrics);
        w.app.click_at(metrics);
        assert_eq!(w.app.state.settings.focus, below);
    }
}

#[test]
fn keyboard_scrolling_cannot_retarget_a_queued_remove_argument_click() {
    let mut w = modern_client(workspace("Launch presets"));
    apply_control(&mut w, Control::AddAgent(DefaultAgent::Claude));
    for (index, value) in [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth",
    ]
    .into_iter()
    .enumerate()
    {
        apply_control(&mut w, Control::AddArgument);
        w.app
            .state
            .settings
            .set_value(Control::Argument(index), value);
    }
    w.app.state.settings.set_focus(Control::Argument(0));
    let metrics = ViewportMetrics {
        size: (1200, 700).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let settings = &w.app.state.settings;
    let modal = settings.modal_rect(1200., 700., 1.);
    let painted = settings.layout(modal, 1.);
    let first = painted
        .controls
        .iter()
        .find(|(control, _)| *control == Control::DropArgument(0))
        .unwrap()
        .1;
    assert_eq!(first.height, 29. * painted.unit);
    let argument = painted
        .controls
        .iter()
        .find(|(control, _)| *control == Control::Argument(0))
        .unwrap()
        .1;
    assert!(first.y >= argument.y && first.bottom() <= argument.bottom());
    assert!(argument.right() < first.x);
    let (x, y) = (first.x + 5., first.y + 5.);
    w.app.pointer.position = (x, y);
    w.app.record_painted_settings_controls(metrics);
    let retargeted = |settings: &daedalus_ui::settings::SettingsDialog| {
        settings
            .layout(modal, 1.)
            .controls
            .iter()
            .any(|(control, rect)| {
                matches!(control, Control::DropArgument(index) if *index > 0) && rect.contains(x, y)
            })
    };
    for _ in 0..16 {
        w.app.settings_key(&Key::Named(NamedKey::Tab));
        if retargeted(&w.app.state.settings) {
            break;
        }
    }
    assert!(retargeted(&w.app.state.settings));

    w.app.click_at(metrics);
    for (index, expected) in [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            w.app.state.settings.value(Control::Argument(index)),
            Some(expected)
        );
    }
}

#[test]
fn stale_painted_status_list_does_not_clear_a_replacement_row() {
    use daedalus_proto::{ExternalStatus, ServerEvent, StatusLevel};
    let listing = workspace("Published status sources");
    let workspace_id = listing.id;
    let mut w = status_client(listing);
    w.commands.try_iter().for_each(drop);
    apply_control(&mut w, Control::DiagnosticsPage);
    assert!(matches!(w.command(), UiCommand::InspectDiagnostics { .. }));
    apply_control(&mut w, Control::StatusPage);
    let update = |source: &str, label: &str| {
        UiEvent::ServerEvent(ServerEvent::ExternalStatusUpdated {
            workspace_id,
            status: ExternalStatus {
                pane_id: None,
                sequence: None,
                source: source.into(),
                label: label.into(),
                level: StatusLevel::Ok,
                detail: None,
                updated_at_ms: 0,
            },
        })
    };
    w.app.handle_daemon_event(update("first", "First check"));
    w.app.handle_daemon_event(update("second", "Second check"));
    let metrics = ViewportMetrics {
        size: (1200, 900).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let settings = &w.app.state.settings;
    let layout = settings.layout(settings.modal_rect(1200., 900., 1.), 1.);
    let rect = layout
        .controls
        .iter()
        .find(|(control, _)| *control == Control::ClearListedStatus(0))
        .unwrap()
        .1;
    w.app.pointer.position = (rect.x + 5., rect.y + 5.);
    w.app.record_painted_settings_controls(metrics);
    let old = w.app.state.settings.activate(Control::ClearListedStatus(0));
    w.app.handle_daemon_event(update("first", ""));
    w.app.handle_settings_action(old);
    w.app.click_at(metrics);
    assert!(w.idle());
    w.app.record_painted_settings_controls(metrics);
    w.app.click_at(metrics);
    let (operation, request) = status_request(&mut w);
    assert!(
        matches!(request, ClientMessage::ClearExternalStatus { workspace_id: Some(id), source, .. }
            if id == workspace_id && source == "second")
    );
    daemon_workbench_reply(&mut w, workspace_id, operation, Ok(ResponsePayload::Ok));

    apply_control(&mut w, Control::ClearAllStatusSources);
    let UiCommand::ClearAllPublishedStatuses {
        workspace_id: id,
        token,
    } = w.command()
    else {
        panic!("expected the bulk status clear");
    };
    assert_eq!(id, workspace_id);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::StatusEdit(token),
        Ok(ResponsePayload::Ok),
    );
    assert_eq!(
        w.app.state.settings.status_feedback(),
        Some(("Status cleared.", false))
    );
}

#[test]
fn settings_scrollbar_drags_to_the_end_and_clicks_back_to_the_start() {
    use daedalus_ui::settings::DiagnosticSection;

    let metrics = ViewportMetrics {
        size: (900, 420).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    for runner in [false, true] {
        let workspace = workspace("Scrollable settings");
        let workspace_id = workspace.id;
        let mut w = modern_client(workspace);
        let lines: Vec<_> = (0..100).map(|row| format!("Reading {row}")).collect();
        let settings = &mut w.app.state.settings;
        if runner {
            settings.open_runner_failure(
                workspace_id,
                daedalus_proto::FailureTrace {
                    pane_id: PaneId::new(),
                    command: None,
                    exit_code: 9,
                    cwd: None,
                    output: lines.join("\n"),
                    captured_at_ms: 0,
                    git_branch: None,
                    git_diff_stat: None,
                    runner_assignment: None,
                },
            );
        } else {
            settings.activate(Control::DiagnosticsPage);
            settings.set_diagnostics([(DiagnosticSection::Workspace, lines)]);
        }
        let scroll = |app: &DaedalusApp| {
            let settings = &app.state.settings;
            settings
                .layout(settings.modal_rect(900., 420., 1.), 1.)
                .scrollbar
                .unwrap()
        };
        let (track, thumb) = scroll(&w.app);
        let x = track.x + track.width / 2.;
        w.app.pointer.position = (x, thumb.y + thumb.height / 2.);
        w.app.click_at(metrics);
        assert_eq!(scroll(&w.app).1, thumb);

        w.app
            .move_pointer(x - 100., track.bottom() + 10., Some(metrics));
        assert!((scroll(&w.app).1.bottom() - track.bottom()).abs() < 0.01);
        w.app.handle_left_mouse_up();
        w.app.move_pointer(x, track.y + 1., Some(metrics));
        assert!((scroll(&w.app).1.bottom() - track.bottom()).abs() < 0.01);

        w.app.click_at(metrics);
        assert_eq!(scroll(&w.app).1, thumb);
        w.app.state.settings.scroll_at(-3, 900., 420., 1.);
        let after_wheel = scroll(&w.app).1;
        assert_ne!(after_wheel, thumb);
        w.app.move_pointer(x, track.bottom(), Some(metrics));
        assert_eq!(scroll(&w.app).1, after_wheel);
        w.app.handle_left_mouse_up();
    }
}
