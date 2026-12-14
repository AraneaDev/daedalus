mod install;
mod launch;
mod store;

pub(super) use install::install;
pub(super) use launch::{launch_assignment, launch_settings_presets};
pub(super) use store::{save_project_setup, save_workspace_settings};

use super::rpc::{RpcConnection, RpcError};
use super::rpc_error::split_rpc_error;
use super::typed_actions;
use super::workspace::{emit_spawned_pane, load_workspace};
use super::{DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS, PaneSelection, UiEvent, UiEventSink};
use crate::assignments::{self, Assignment};
use daedalus_proto::WorkspaceId;
use daedalus_proto::actions_v2::{ActionRequest, ActionValue, SetupLaunch};
use daedalus_proto::{PaneRole, ProjectSetupBaseline};
use launch::{launch_entries, snapshot};
use std::sync::Arc;
use store::{SetupSaveError, store_on_daemon};

pub(super) async fn apply(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    entries: Vec<Assignment>,
    launch: Vec<String>,
    expected: ProjectSetupBaseline,
    navigation: u64,
) -> Result<(), RpcError> {
    if conn.supports("setup.save_and_launch") {
        let action = ActionRequest::SaveAndLaunch {
            workspace_id,
            expected,
            assignments: entries.clone(),
            launch,
            cols: DEFAULT_PANE_COLS,
            rows: DEFAULT_PANE_ROWS,
        };
        return apply_action(conn, sink, workspace_id, entries, action, navigation).await;
    }
    let stored = if conn.capabilities.project_setup_supported {
        store_on_daemon(conn, workspace_id, &entries, expected).await?
    } else {
        match assignments::save_if_current(workspace_id, &entries, &expected) {
            Ok(true) => Ok(()),
            Ok(false) => Err(SetupSaveError::Conflict),
            Err(message) => Err(SetupSaveError::Other(message)),
        }
    };
    if let Err(error) = stored {
        let conflict = matches!(error, SetupSaveError::Conflict);
        sink.emit(UiEvent::SetupApplied {
            workspace_id,
            error: Some(match error {
                SetupSaveError::Conflict => "Pane setup changed on another client. Close the review and open Settings to review the saved setup.".into(),
                SetupSaveError::Other(message) => message,
            }),
        });
        if conflict && conn.capabilities.project_setup_supported {
            super::reconcile_membership(conn, sink).await?;
        }
        return Ok(());
    }
    launch_entries(
        conn,
        sink,
        workspace_id,
        entries
            .into_iter()
            .filter(|entry| launch.contains(&entry.id)),
        navigation,
    )
    .await
}

pub(super) async fn launch_stored(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    navigation: u64,
) -> Result<(), RpcError> {
    // Read the reviewed baseline immediately before launch, in case settings changed.
    let result = split_rpc_error(load_workspace(conn, workspace_id).await)?.and_then(|workspace| {
        workspace
            .setup
            .ok_or_else(|| {
                "This workspace has no saved pane setup. Open Settings to configure it.".to_owned()
            })
            .and_then(|entries| {
                daedalus_proto::validate_assignments(&entries)?;
                Ok(entries)
            })
    });
    match result {
        Ok(entries) if conn.supports("setup.launch_reviewed") => {
            let action = ActionRequest::LaunchReviewed {
                workspace_id,
                expected: ProjectSetupBaseline {
                    assignments: Some(entries.clone()),
                },
                launch: entries
                    .iter()
                    .filter(|entry| entry.role == PaneRole::Agent)
                    .map(|entry| entry.id.clone())
                    .collect(),
                cols: DEFAULT_PANE_COLS,
                rows: DEFAULT_PANE_ROWS,
            };
            apply_action(conn, sink, workspace_id, entries, action, navigation).await
        }
        Ok(entries) => {
            launch_entries(
                conn,
                sink,
                workspace_id,
                entries
                    .into_iter()
                    .filter(|entry| entry.role == PaneRole::Agent),
                navigation,
            )
            .await
        }
        Err(message) => {
            sink.emit(UiEvent::SetupApplied {
                workspace_id,
                error: Some(message),
            });
            Ok(())
        }
    }
}

async fn apply_action(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    entries: Vec<Assignment>,
    action: ActionRequest,
    navigation: u64,
) -> Result<(), RpcError> {
    let id = action.id();
    let result = match conn.action(action).await {
        Ok(ActionValue::Setup(result)) => result,
        Ok(_) => {
            sink.emit(UiEvent::SetupApplied {
                workspace_id,
                error: Some(format!(
                    "Unexpected reply to {id}. Check the workspace before retrying."
                )),
            });
            return Ok(());
        }
        Err(RpcError::Proto(error)) => {
            sink.emit(UiEvent::SetupApplied {
                workspace_id,
                error: Some(error.to_string()),
            });
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    publish_setup_result(conn, sink, workspace_id, entries, result, navigation).await
}

async fn publish_setup_result(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    entries: Vec<Assignment>,
    result: SetupLaunch,
    navigation: u64,
) -> Result<(), RpcError> {
    if !result.committed {
        sink.emit(UiEvent::SetupApplied {
            workspace_id,
            error: Some("Pane setup changed on another client. Close the review and open Settings to review the saved setup.".into()),
        });
        return super::reconcile_membership(conn, sink).await;
    }
    let mut failures = Vec::new();
    for outcome in result.outcomes {
        let Some(assignment) = entries
            .iter()
            .find(|entry| entry.id == outcome.assignment_id)
        else {
            return Err(typed_actions::unexpected("setup assignment"));
        };
        match outcome.pane {
            Some(summary) => {
                let pane_id = summary.id;
                emit_spawned_pane(conn, sink, summary, None, PaneSelection::Preserve);
                sink.emit(UiEvent::AssignmentStarted {
                    workspace_id,
                    pane_id,
                    assignment: assignment.clone(),
                    navigation,
                });
                snapshot(conn, sink, pane_id).await?;
            }
            None => failures.push(assignment.name.clone()),
        }
    }
    sink.emit(UiEvent::SetupApplied {
        workspace_id,
        error: None,
    });
    if !failures.is_empty() {
        sink.emit(UiEvent::Toast {
            message: format!(
                "Could not start {}. Open Settings to edit or retry.",
                failures.join(" · ")
            ),
            is_error: true,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::AssignmentLaunch;
    use super::super::test_support::{action_reply, ipc_pair};
    use super::*;
    use daedalus_proto::{
        ClientMessage, PaneId, PaneSummary, ProtoError, Request, ResponsePayload, read_frame,
    };
    use std::sync::Mutex;

    #[derive(Default)]
    struct Events(Mutex<Vec<UiEvent>>);

    impl UiEventSink for Events {
        fn emit(&self, event: UiEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    #[tokio::test]
    async fn ticketed_saved_terminal_confirms_launch_before_snapshot() {
        let (stream, mut peer) = ipc_pair().await;
        let events = Arc::new(Events::default());
        let sink: Arc<dyn UiEventSink> = events.clone();
        let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
        conn.capabilities.action_v2_ids = vec!["setup.launch_assignment".into()];
        let workspace_id = WorkspaceId::new();
        let pane_id = PaneId::new();
        let assignment = Assignment {
            id: "local-server".into(),
            name: "Local server".into(),
            role: PaneRole::Service,
            argv: vec!["local-server".into(), "with spaces".into(), "".into()],
        };
        let ticket = uuid::Uuid::new_v4();
        let command = super::super::UiCommand::LaunchAssignment {
            workspace_id,
            assignment: assignment.clone(),
            launch: AssignmentLaunch::ReviewedAssignment,
            cols: 80,
            rows: 24,
            navigation: 17,
            ticket: Some(ticket),
        };
        let serve = async {
            let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(call) = request.payload else {
                panic!("expected a guarded assignment launch");
            };
            assert_eq!(
                call.request,
                ActionRequest::LaunchAssignment {
                    workspace_id,
                    expected: assignment.clone(),
                    cols: 80,
                    rows: 24,
                }
            );
            action_reply(
                &mut peer,
                request.id,
                ResponsePayload::PaneSpawned(PaneSummary {
                    assignment_id: None,
                    id: pane_id,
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
                })
                .into(),
            )
            .await;

            let snapshot: Request = read_frame(&mut peer).await.unwrap().unwrap();
            assert!(
                matches!(snapshot.payload, ClientMessage::GetSnapshot { pane_id: id } if id == pane_id)
            );
            assert!(matches!(events.0.lock().unwrap().as_slice(), [
                UiEvent::PaneSpawned {
                    summary,
                    select_tab: PaneSelection::Preserve,
                },
                UiEvent::AssignmentStarted { pane_id: started, assignment: launched, navigation: 17, .. },
                UiEvent::CustomTerminalLaunchFinished { ticket: finished, result: Ok(()) },
            ] if summary.id == pane_id && *started == pane_id && *launched == assignment && *finished == ticket));
            daedalus_proto::write_frame(
                &mut peer,
                &daedalus_proto::ServerMessage::Response {
                    id: snapshot.id,
                    result: Err(ProtoError::PaneNotFound(pane_id)),
                },
            )
            .await
            .unwrap();
        };
        let launch = super::super::handle_command(&conn, &sink, command);
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(launch, serve)
        })
        .await
        .unwrap();
        assert!(matches!(
            result,
            Err(RpcError::Proto(ProtoError::PaneNotFound(_)))
        ));
        assert_eq!(events.0.lock().unwrap().len(), 3);
        conn.close().await;
    }

    #[tokio::test]
    async fn saves_launch_presets_without_launching_on_a_typed_peer() {
        let (stream, mut peer) = ipc_pair().await;
        let events = Arc::new(Events::default());
        let sink: Arc<dyn UiEventSink> = events.clone();
        let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
        conn.capabilities.action_v2_ids = vec!["setup.save_and_launch".into()];
        let workspace_id = WorkspaceId::new();
        let expected = ProjectSetupBaseline::default();
        let send =
            save_workspace_settings(&conn, &sink, workspace_id, Vec::new(), expected.clone(), 8);
        let serve = async {
            let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(call) = request.payload else {
                panic!("expected typed setup");
            };
            assert!(call.request_id.is_some());
            assert!(
                matches!(call.request, ActionRequest::SaveAndLaunch { workspace_id: id, expected: baseline, assignments, launch, .. }
                if id == workspace_id && baseline == expected && assignments.is_empty() && launch.is_empty())
            );
            action_reply(
                &mut peer,
                request.id,
                ActionValue::Setup(SetupLaunch {
                    committed: true,
                    baseline: ProjectSetupBaseline {
                        assignments: Some(Vec::new()),
                    },
                    outcomes: Vec::new(),
                }),
            )
            .await;
        };
        let (result, ()) = tokio::join!(send, serve);
        result.unwrap();
        assert!(
            matches!(events.0.lock().unwrap().as_slice(), [UiEvent::WorkspaceSettingsSaved { workspace_id: id, request_id: 8, result: Ok(()) }] if *id == workspace_id)
        );
        conn.close().await;
    }

    #[tokio::test]
    async fn stale_setup_reply_keeps_review_open_and_reconciles_without_launching() {
        let (stream, mut peer) = ipc_pair().await;
        let events = Arc::new(Events::default());
        let sink: Arc<dyn UiEventSink> = events.clone();
        let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
        conn.capabilities.action_v2_ids =
            vec!["setup.save_and_launch".into(), "workspace.list".into()];
        let workspace_id = WorkspaceId::new();
        let expected = ProjectSetupBaseline::default();
        let send = apply(
            &conn,
            &sink,
            workspace_id,
            Vec::new(),
            Vec::new(),
            expected.clone(),
            0,
        );
        let check = async {
            let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(call) = request.payload else {
                panic!("expected v2");
            };
            assert!(
                matches!(call.request, ActionRequest::SaveAndLaunch { workspace_id: id, expected: baseline, .. } if id == workspace_id && baseline == expected)
            );
            assert!(call.request_id.is_some());
            action_reply(
                &mut peer,
                request.id,
                ActionValue::Setup(SetupLaunch {
                    committed: false,
                    baseline: ProjectSetupBaseline {
                        assignments: Some(Vec::new()),
                    },
                    outcomes: Vec::new(),
                }),
            )
            .await;
            let reconcile: Request = read_frame(&mut peer).await.unwrap().unwrap();
            let ClientMessage::ExecuteActionV2(call) = reconcile.payload else {
                panic!("expected v2");
            };
            assert_eq!(call.request.id(), "workspace.list");
            assert!(call.request_id.is_none());
            action_reply(
                &mut peer,
                reconcile.id,
                ResponsePayload::Workspaces(Vec::new()).into(),
            )
            .await;
        };
        let (result, ()) = tokio::join!(send, check);
        result.unwrap();
        let events = events.0.lock().unwrap();
        assert!(matches!(&events[..], [
            UiEvent::SetupApplied { workspace_id: id, error: Some(message) },
            UiEvent::WorkspaceMembershipLoaded(_)
        ] if *id == workspace_id && message.contains("changed on another client")));
    }
}
