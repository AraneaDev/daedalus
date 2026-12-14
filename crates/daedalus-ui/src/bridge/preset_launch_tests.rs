//! Pins what `launch_settings_presets` reports for the reviewed and the
//! per-assignment launch paths.

use super::rpc::{RpcConnection, RpcError};
use super::setup::launch_settings_presets;
use super::test_support::{action_reply, ipc_pair};
use super::{SettingsPresetLaunch, UiEvent, UiEventSink};
use crate::assignments::Assignment;
use crate::workbench_operation::PresetLaunchResult;
use daedalus_proto::actions_v2::{ActionRequest, ActionValue, AssignmentOutcome, SetupLaunch};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    ClientMessage, PaneId, PaneRole, PaneSummary, ProjectSetupBaseline, ProtoError, Request,
    ResponsePayload, ServerMessage, WorkspaceId, WorkspaceInfo, read_frame, write_frame,
};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CHANGED: &str = "Launch presets changed. Reopen Settings to review the saved presets.";
const UNKNOWN: &str =
    "Could not confirm all launches. Check which terminals started before trying again.";

#[derive(Default)]
struct Events(Mutex<Vec<UiEvent>>);

impl UiEventSink for Events {
    fn emit(&self, event: UiEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Events {
    fn launched(&self) -> Vec<PresetLaunchResult> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                UiEvent::SettingsPresetsLaunched { result, .. } => Some(result.clone()),
                _ => None,
            })
            .collect()
    }

    fn started(&self) -> Vec<PaneId> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                UiEvent::AssignmentStarted { pane_id, .. } => Some(*pane_id),
                _ => None,
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
enum Path {
    Reviewed,
    Individual,
    IndividualChecked,
}

fn preset(id: &str) -> Assignment {
    Assignment {
        id: id.into(),
        name: id.into(),
        role: PaneRole::Service,
        argv: vec![id.into()],
    }
}

fn summary(workspace_id: WorkspaceId) -> PaneSummary {
    PaneSummary {
        assignment_id: None,
        id: PaneId::new(),
        workspace_id,
        role: PaneRole::Service,
        status: daedalus_proto::PaneStatus::Idle,
        cols: 80,
        rows: 24,
        cwd: None,
        last_exit_code: None,
        has_failure_trace: false,
        pinned: false,
        program_status: None,
        agent_state: None,
        tab_activity: None,
        launch_preset: None,
        session_name: None,
        default_shell_fallback: None,
    }
}

fn workspace(id: WorkspaceId, setup: Option<Vec<Assignment>>) -> WorkspaceInfo {
    WorkspaceInfo {
        id,
        name: "w".into(),
        root_dir: "/w".into(),
        slot_index: 0,
        injected_env: Default::default(),
        panes: vec![],
        default_panes_pending: None,
        stopped: false,
        port_offset: 0,
        compose_project_name: None,
        compose_teardown_available: None,
        git_branch: None,
        git_status: None,
        project: Default::default(),
        setup,
        bound_ports: vec![],
        containers: vec![],
        external_statuses: vec![],
        manifest: None,
    }
}

async fn reply(peer: &mut IpcStream, id: u64, result: Result<ResponsePayload, ProtoError>) {
    write_frame(peer, &ServerMessage::Response { id, result })
        .await
        .unwrap();
}

async fn next(peer: &mut IpcStream) -> Request {
    read_frame(peer).await.unwrap().unwrap()
}

/// Runs one preset launch against a scripted peer. Returns the launch result
/// and the events it emitted.
async fn run<F, Fut>(
    path: Path,
    workspace_id: WorkspaceId,
    assignments: Vec<Assignment>,
    serve: F,
) -> (Result<(), RpcError>, Arc<Events>)
where
    F: FnOnce(IpcStream) -> Fut,
    Fut: Future<Output = ()>,
{
    let (stream, peer) = ipc_pair().await;
    let events = Arc::new(Events::default());
    let sink: Arc<dyn UiEventSink> = events.clone();
    let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
    match path {
        Path::Reviewed => {
            conn.capabilities.action_v2_ids = vec!["setup.launch_reviewed".into()];
        }
        Path::Individual => {}
        Path::IndividualChecked => conn.capabilities.project_setup_supported = true,
    }
    let retry = match path {
        Path::Individual => None,
        Path::Reviewed | Path::IndividualChecked => Some(ProjectSetupBaseline {
            assignments: Some(assignments.clone()),
        }),
    };
    let request = SettingsPresetLaunch {
        workspace_id,
        request_id: 3,
        assignments,
        retry,
        size: (80, 24),
        navigation: 5,
    };
    let launch = launch_settings_presets(&conn, &sink, request);
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(launch, serve(peer))
    })
    .await
    .unwrap();
    conn.close().await;
    (result, events)
}

fn outcome(
    assignment: &Assignment,
    pane: Option<PaneSummary>,
    code: Option<&str>,
) -> AssignmentOutcome {
    AssignmentOutcome {
        assignment_id: assignment.id.clone(),
        role: assignment.role,
        pane,
        error_code: code.map(Into::into),
    }
}

#[tokio::test]
async fn reviewed_launch_maps_each_error_code_and_snapshots_started_panes() {
    let workspace_id = WorkspaceId::new();
    let presets: Vec<_> = ["ok", "spawn", "gone", "denied", "invalid", "other"]
        .into_iter()
        .map(preset)
        .collect();
    let pane = summary(workspace_id);
    let pane_id = pane.id;
    let reply_presets = presets.clone();
    let (result, events) = run(Path::Reviewed, workspace_id, presets.clone(), |mut peer| async move {
        let request = next(&mut peer).await;
        let ClientMessage::ExecuteActionV2(call) = request.payload else {
            panic!("expected a reviewed launch");
        };
        let ActionRequest::LaunchReviewed { launch, .. } = call.request else {
            panic!("expected setup.launch_reviewed");
        };
        assert_eq!(launch, ["ok", "spawn", "gone", "denied", "invalid", "other"]);
        let codes = [
            None,
            Some("spawn_failed"),
            Some("workspace_not_found"),
            Some("unauthorized"),
            Some("invalid_request"),
            Some("mystery"),
        ];
        let outcomes = reply_presets
            .iter()
            .zip(codes)
            .enumerate()
            .map(|(index, (assignment, code))| {
                outcome(assignment, (index == 0).then(|| pane.clone()), code)
            })
            .collect();
        action_reply(
            &mut peer,
            request.id,
            ActionValue::Setup(SetupLaunch {
                committed: true,
                baseline: ProjectSetupBaseline::default(),
                outcomes,
            }),
        )
        .await;
        let snapshot = next(&mut peer).await;
        assert!(
            matches!(snapshot.payload, ClientMessage::GetSnapshot { pane_id: id } if id == pane_id)
        );
        reply(&mut peer, snapshot.id, Err(ProtoError::PaneNotFound(pane_id))).await;
    })
    .await;
    assert!(result.is_ok());
    assert_eq!(events.started(), [pane_id]);
    let reasons = [
        "Could not start the executable.",
        "Workspace is no longer open.",
        "Launch was not authorized.",
        "The saved command is invalid.",
        "Could not start the terminal.",
    ];
    let failures = presets[1..]
        .iter()
        .cloned()
        .zip(reasons.map(String::from))
        .collect();
    assert_eq!(events.launched(), [Ok(failures)]);
}

#[tokio::test]
async fn reviewed_launch_rejections_report_without_launching() {
    let workspace_id = WorkspaceId::new();
    let a = preset("a");
    let mismatched = AssignmentOutcome {
        role: PaneRole::Agent,
        ..outcome(&a, None, None)
    };
    let setup = |committed, outcomes| -> Result<ActionValue, ProtoError> {
        Ok(ActionValue::Setup(SetupLaunch {
            committed,
            baseline: ProjectSetupBaseline::default(),
            outcomes,
        }))
    };
    let denied = ProtoError::Unauthorized("no".into());
    let cases: Vec<(Result<ActionValue, ProtoError>, String)> = vec![
        (setup(false, vec![outcome(&a, None, None)]), CHANGED.into()),
        (setup(true, Vec::new()), UNKNOWN.into()),
        (setup(true, vec![mismatched]), UNKNOWN.into()),
        (
            Ok(ResponsePayload::Workspaces(Vec::new()).into()),
            UNKNOWN.into(),
        ),
        (Err(denied.clone()), denied.to_string()),
    ];
    for (answer, message) in cases {
        let (result, events) = run(
            Path::Reviewed,
            workspace_id,
            vec![a.clone()],
            |mut peer| async move {
                let request = next(&mut peer).await;
                match answer {
                    Ok(value) => action_reply(&mut peer, request.id, value).await,
                    Err(error) => reply(&mut peer, request.id, Err(error)).await,
                }
            },
        )
        .await;
        assert!(result.is_ok(), "{message}");
        assert!(events.started().is_empty());
        assert_eq!(events.launched(), [Err(message)]);
    }
}

#[tokio::test]
async fn reviewed_launch_that_loses_the_daemon_reports_unknown_and_propagates() {
    let (result, events) = run(
        Path::Reviewed,
        WorkspaceId::new(),
        vec![preset("a")],
        |mut peer| async move {
            next(&mut peer).await;
            drop(peer);
        },
    )
    .await;
    assert!(matches!(result, Err(RpcError::Disconnected)));
    assert_eq!(events.launched(), [Err(UNKNOWN.into())]);
}

#[tokio::test]
async fn individual_launch_collects_failures_and_stops_at_an_unconfirmed_spawn() {
    let workspace_id = WorkspaceId::new();
    let gone = ProtoError::WorkspaceNotFound(workspace_id);
    // A rejected spawn is a per-assignment failure.
    let pane = summary(workspace_id);
    let pane_id = pane.id;
    let reported = gone.clone();
    let (result, events) = run(
        Path::Individual,
        workspace_id,
        vec![preset("a"), preset("b")],
        |mut peer| async move {
            let first = next(&mut peer).await;
            assert!(matches!(first.payload, ClientMessage::SpawnPane { .. }));
            reply(&mut peer, first.id, Ok(ResponsePayload::PaneSpawned(pane))).await;
            let second = next(&mut peer).await;
            reply(&mut peer, second.id, Err(reported)).await;
            let snapshot = next(&mut peer).await;
            assert!(matches!(snapshot.payload, ClientMessage::GetSnapshot { pane_id: id } if id == pane_id));
            reply(&mut peer, snapshot.id, Err(ProtoError::PaneNotFound(pane_id))).await;
        },
    )
    .await;
    assert!(result.is_ok());
    assert_eq!(events.started(), [pane_id]);
    assert_eq!(
        events.launched(),
        [Ok(vec![(preset("b"), gone.to_string())])]
    );

    // An internal error leaves the launch unconfirmed, skips the rest and still
    // snapshots what started.
    let pane = summary(workspace_id);
    let pane_id = pane.id;
    let (result, events) = run(
        Path::Individual,
        workspace_id,
        vec![preset("a"), preset("b"), preset("c")],
        |mut peer| async move {
            let first = next(&mut peer).await;
            reply(&mut peer, first.id, Ok(ResponsePayload::PaneSpawned(pane))).await;
            let second = next(&mut peer).await;
            reply(&mut peer, second.id, Err(ProtoError::Internal("lost".into()))).await;
            let snapshot = next(&mut peer).await;
            assert!(matches!(snapshot.payload, ClientMessage::GetSnapshot { pane_id: id } if id == pane_id));
            reply(&mut peer, snapshot.id, Err(ProtoError::PaneNotFound(pane_id))).await;
        },
    )
    .await;
    assert!(result.is_ok());
    assert_eq!(events.started(), [pane_id]);
    assert_eq!(events.launched(), [Err(UNKNOWN.into())]);
}

#[tokio::test]
async fn individual_launch_that_loses_the_daemon_reports_unknown_and_propagates() {
    let (result, events) = run(
        Path::Individual,
        WorkspaceId::new(),
        vec![preset("a")],
        |mut peer| async move {
            next(&mut peer).await;
            drop(peer);
        },
    )
    .await;
    assert!(matches!(result, Err(RpcError::Disconnected)));
    assert_eq!(events.launched(), [Err(UNKNOWN.into())]);
}

#[tokio::test]
async fn individual_retry_checks_the_saved_setup_first() {
    let workspace_id = WorkspaceId::new();
    let changed = vec![preset("other")];
    let denied = ProtoError::Unauthorized("no".into());
    let cases: Vec<(Result<ResponsePayload, ProtoError>, String)> = vec![
        (
            Ok(ResponsePayload::Workspaces(vec![workspace(
                workspace_id,
                Some(changed),
            )])),
            CHANGED.into(),
        ),
        (Err(denied.clone()), denied.to_string()),
    ];
    for (answer, message) in cases {
        let (result, events) = run(
            Path::IndividualChecked,
            workspace_id,
            vec![preset("a")],
            |mut peer| async move {
                let request = next(&mut peer).await;
                assert!(matches!(request.payload, ClientMessage::ListWorkspaces));
                reply(&mut peer, request.id, answer).await;
            },
        )
        .await;
        assert!(result.is_ok(), "{message}");
        assert!(events.started().is_empty());
        assert_eq!(events.launched(), [Err(message)]);
    }

    let (result, events) = run(
        Path::IndividualChecked,
        workspace_id,
        vec![preset("a")],
        |mut peer| async move {
            next(&mut peer).await;
            drop(peer);
        },
    )
    .await;
    assert!(matches!(result, Err(RpcError::Disconnected)));
    assert_eq!(events.launched(), [Err(UNKNOWN.into())]);

    // A matching setup goes on to launch each assignment.
    let pane = summary(workspace_id);
    let pane_id = pane.id;
    let (result, events) = run(
        Path::IndividualChecked,
        workspace_id,
        vec![preset("a")],
        |mut peer| async move {
            let request = next(&mut peer).await;
            let saved =
                ResponsePayload::Workspaces(vec![workspace(workspace_id, Some(vec![preset("a")]))]);
            reply(&mut peer, request.id, Ok(saved)).await;
            let spawn = next(&mut peer).await;
            reply(&mut peer, spawn.id, Ok(ResponsePayload::PaneSpawned(pane))).await;
            let snapshot = next(&mut peer).await;
            reply(
                &mut peer,
                snapshot.id,
                Err(ProtoError::PaneNotFound(pane_id)),
            )
            .await;
        },
    )
    .await;
    assert!(result.is_ok());
    assert_eq!(events.started(), [pane_id]);
    assert_eq!(events.launched(), [Ok(Vec::new())]);
}
