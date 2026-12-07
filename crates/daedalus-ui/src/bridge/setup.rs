use super::rpc::{RpcConnection, RpcError};
use super::typed_actions;
use super::workspace::{emit_spawned_pane, finish_terminal_launch, load_workspace};
use super::{
    AssignmentLaunch, DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS, PaneSelection, SettingsPresetLaunch,
    UiEvent, UiEventSink,
};
use crate::agent_preset::AgentPreset;
use crate::assignments::{self, Assignment};
use daedalus_proto::actions_v2::{ActionRequest, ActionValue, SetupLaunch};
use daedalus_proto::{
    ClientMessage, PaneId, PaneRole, PaneSummary, ProjectSetupBaseline, ProtoError,
    ResponsePayload, WorkspaceId,
};
use std::sync::Arc;

async fn spawn(
    conn: &RpcConnection,
    workspace_id: WorkspaceId,
    role: PaneRole,
    command: Option<Vec<String>>,
    cols: u16,
    rows: u16,
) -> Result<PaneSummary, RpcError> {
    match conn
        .call(ClientMessage::SpawnPane {
            workspace_id,
            role,
            command,
            cols,
            rows,
            shell: None,
            env: Default::default(),
        })
        .await?
    {
        ResponsePayload::PaneSpawned(summary) => Ok(summary),
        _ => Err(RpcError::Proto(ProtoError::Internal(
            "Unexpected terminal launch response.".into(),
        ))),
    }
}

async fn snapshot(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    pane_id: PaneId,
) -> Result<(), RpcError> {
    if let ResponsePayload::Snapshot(snapshot) =
        conn.call(ClientMessage::GetSnapshot { pane_id }).await?
    {
        sink.emit(UiEvent::Snapshot(snapshot));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn launch_assignment(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    assignment: Assignment,
    launch: AssignmentLaunch,
    size: (u16, u16),
    navigation: u64,
    ticket: Option<uuid::Uuid>,
) -> Result<(), RpcError> {
    let result = start_assignment(conn, workspace_id, &assignment, launch, size).await;
    finish_terminal_launch(conn, sink, ticket, result, |summary| {
        publish_assignment_started(conn, sink, workspace_id, assignment, summary, navigation)
    })
    .await
}

async fn start_assignment(
    conn: &RpcConnection,
    workspace_id: WorkspaceId,
    assignment: &Assignment,
    launch: AssignmentLaunch,
    (cols, rows): (u16, u16),
) -> Result<PaneSummary, RpcError> {
    let use_saved_runner = match launch {
        AssignmentLaunch::Direct | AssignmentLaunch::ReviewedAssignment => false,
        AssignmentLaunch::SavedRunner => conn.capabilities.runner_assignment_supported,
        AssignmentLaunch::ReviewedRunner => conn.capabilities.guarded_runner_assignment_supported,
    };
    let typed = match launch {
        AssignmentLaunch::ReviewedAssignment if conn.supports("setup.launch_assignment") => {
            Some(ActionRequest::LaunchAssignment {
                workspace_id,
                expected: assignment.clone(),
                cols,
                rows,
            })
        }
        AssignmentLaunch::SavedRunner | AssignmentLaunch::ReviewedRunner
            if conn.supports("setup.launch_runner") =>
        {
            Some(ActionRequest::LaunchRunner {
                workspace_id,
                expected: assignment.clone(),
                cols,
                rows,
            })
        }
        _ => None,
    };
    let summary = if let Some(action) = typed {
        let action_id = action.id();
        match conn
            .action(action)
            .await
            .and_then(typed_actions::rpc_value)?
        {
            ResponsePayload::PaneSpawned(summary) => summary,
            _ => return Err(typed_actions::unexpected(action_id)),
        }
    } else if use_saved_runner {
        match conn
            .call(ClientMessage::LaunchRunnerAssignment {
                workspace_id,
                assignment_id: assignment.id.clone(),
                expected: (launch == AssignmentLaunch::ReviewedRunner).then(|| assignment.clone()),
                cols,
                rows,
            })
            .await?
        {
            ResponsePayload::PaneSpawned(summary) => summary,
            _ => {
                return Err(RpcError::Proto(ProtoError::Internal(
                    "Unexpected runner launch response.".into(),
                )));
            }
        }
    } else {
        let command = (!assignment.argv.is_empty() && !assignment.uses_default_shell())
            .then(|| assignment.argv.clone());
        spawn(conn, workspace_id, assignment.role, command, cols, rows).await?
    };
    Ok(summary)
}

fn publish_assignment_started(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    assignment: Assignment,
    summary: PaneSummary,
    navigation: u64,
) -> PaneId {
    let agent_preset = if assignment.role == PaneRole::Agent {
        assignment
            .argv
            .first()
            .and_then(|program| AgentPreset::from_executable(program))
    } else {
        None
    };
    let pane_id = summary.id;
    emit_spawned_pane(conn, sink, summary, agent_preset, PaneSelection::Preserve);
    sink.emit(UiEvent::AssignmentStarted {
        workspace_id,
        pane_id,
        assignment,
        navigation,
    });
    pane_id
}

const CHANGED: &str = "Launch presets changed. Reopen Settings to review the saved presets.";
const UNKNOWN: &str =
    "Could not confirm all launches. Check which terminals started before trying again.";

/// What a preset launch started, which assignments failed and why, and
/// whether every launch was confirmed.
struct Launched {
    started: Vec<PaneId>,
    failures: Vec<(Assignment, String)>,
    confirmed: bool,
}

/// A preset launch that ended before reporting per-assignment results.
enum LaunchFailure {
    /// Report this message; the connection is fine.
    Rejected(String),
    /// Report that launches are unconfirmed and propagate the error.
    Lost(RpcError),
}

impl From<RpcError> for LaunchFailure {
    fn from(error: RpcError) -> Self {
        match error {
            RpcError::Proto(error) => Self::Rejected(error.to_string()),
            error => Self::Lost(error),
        }
    }
}

pub(super) async fn launch_settings_presets(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    request: SettingsPresetLaunch,
) -> Result<(), RpcError> {
    let SettingsPresetLaunch {
        workspace_id,
        request_id,
        assignments,
        retry,
        size,
        navigation,
    } = request;
    let launch = Launch {
        conn,
        sink,
        workspace_id,
        size,
        navigation,
    };
    let launched = match retry {
        Some(expected) if conn.supports("setup.launch_reviewed") => {
            launch.reviewed(expected, assignments).await
        }
        retry => launch.individually(retry, assignments).await,
    };
    let (result, outcome) = match launched {
        Ok(Launched {
            started,
            failures,
            confirmed,
        }) => (
            if confirmed {
                Ok(failures)
            } else {
                Err(UNKNOWN.into())
            },
            Ok(started),
        ),
        Err(LaunchFailure::Rejected(message)) => (Err(message), Ok(Vec::new())),
        Err(LaunchFailure::Lost(error)) => (Err(UNKNOWN.into()), Err(error)),
    };
    sink.emit(UiEvent::SettingsPresetsLaunched {
        workspace_id,
        request_id,
        result,
    });
    // Once a pane starts, a later snapshot error stays separate from its launch result.
    let mut snapshot_error = None;
    for pane in outcome? {
        match snapshot(conn, sink, pane).await {
            Ok(()) | Err(RpcError::Proto(ProtoError::PaneNotFound(_))) => {}
            Err(error @ RpcError::Proto(_)) => snapshot_error = Some(error),
            Err(error) => return Err(error),
        }
    }
    snapshot_error.map_or(Ok(()), Err)
}

struct Launch<'a> {
    conn: &'a RpcConnection,
    sink: &'a Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    size: (u16, u16),
    navigation: u64,
}

impl Launch<'_> {
    fn publish(&self, assignment: Assignment, pane: PaneSummary) -> PaneId {
        publish_assignment_started(
            self.conn,
            self.sink,
            self.workspace_id,
            assignment,
            pane,
            self.navigation,
        )
    }

    /// One `setup.launch_reviewed` call that checks the saved presets and
    /// launches them all.
    async fn reviewed(
        &self,
        expected: ProjectSetupBaseline,
        assignments: Vec<Assignment>,
    ) -> Result<Launched, LaunchFailure> {
        let action = ActionRequest::LaunchReviewed {
            workspace_id: self.workspace_id,
            expected,
            launch: assignments
                .iter()
                .map(|assignment| assignment.id.clone())
                .collect(),
            cols: self.size.0,
            rows: self.size.1,
        };
        let result = match self.conn.action(action).await? {
            ActionValue::Setup(result) => result,
            _ => return Err(LaunchFailure::Rejected(UNKNOWN.into())),
        };
        if !result.committed {
            return Err(LaunchFailure::Rejected(CHANGED.into()));
        }
        if result.outcomes.len() != assignments.len() {
            return Err(LaunchFailure::Rejected(UNKNOWN.into()));
        }
        let mut outcomes: std::collections::HashMap<_, _> = result
            .outcomes
            .into_iter()
            .map(|outcome| (outcome.assignment_id.clone(), outcome))
            .collect();
        if outcomes.len() != assignments.len()
            || assignments.iter().any(|assignment| {
                outcomes
                    .get(&assignment.id)
                    .is_none_or(|outcome| outcome.role != assignment.role)
            })
        {
            return Err(LaunchFailure::Rejected(UNKNOWN.into()));
        }
        let mut launched = Launched {
            started: Vec::new(),
            failures: Vec::new(),
            confirmed: true,
        };
        for assignment in assignments {
            let outcome = outcomes.remove(&assignment.id).unwrap();
            if let Some(pane) = outcome.pane {
                launched.started.push(self.publish(assignment, pane));
            } else {
                let reason = reviewed_error_reason(outcome.error_code.as_deref());
                launched.failures.push((assignment, reason.into()));
            }
        }
        Ok(launched)
    }

    /// Checks the saved presets when retrying, then launches each assignment
    /// with its own call.
    async fn individually(
        &self,
        retry: Option<ProjectSetupBaseline>,
        assignments: Vec<Assignment>,
    ) -> Result<Launched, LaunchFailure> {
        if let Some(expected) = retry
            && self.conn.capabilities.project_setup_supported
            && load_workspace(self.conn, self.workspace_id).await?.setup != expected.assignments
        {
            return Err(LaunchFailure::Rejected(CHANGED.into()));
        }
        let mut launched = Launched {
            started: Vec::new(),
            failures: Vec::new(),
            confirmed: true,
        };
        for assignment in assignments {
            let launch = if assignment.role == PaneRole::Runner {
                AssignmentLaunch::ReviewedRunner
            } else {
                AssignmentLaunch::Direct
            };
            match start_assignment(self.conn, self.workspace_id, &assignment, launch, self.size)
                .await
            {
                Ok(pane) => launched.started.push(self.publish(assignment, pane)),
                Err(RpcError::Proto(ProtoError::Internal(_))) => {
                    launched.confirmed = false;
                    break;
                }
                Err(RpcError::Proto(error)) => {
                    launched.failures.push((assignment, error.to_string()))
                }
                Err(error) => return Err(LaunchFailure::Lost(error)),
            }
        }
        Ok(launched)
    }
}

fn reviewed_error_reason(code: Option<&str>) -> &'static str {
    match code {
        Some("spawn_failed") => "Could not start the executable.",
        Some("workspace_not_found") => "Workspace is no longer open.",
        Some("unauthorized") => "Launch was not authorized.",
        Some("invalid_request") => "The saved command is invalid.",
        _ => "Could not start the terminal.",
    }
}

enum SetupSaveError {
    Conflict,
    Other(String),
}

impl SetupSaveError {
    fn message(self) -> String {
        match self {
            Self::Conflict => "Pane setup changed on another client. Your draft is still open. Reopen Settings to review the saved setup.".into(),
            Self::Other(message) => message,
        }
    }
}

async fn store_on_daemon(
    conn: &RpcConnection,
    workspace_id: WorkspaceId,
    entries: &[Assignment],
    expected: ProjectSetupBaseline,
) -> Result<Result<(), SetupSaveError>, RpcError> {
    if let Err(message) = daedalus_proto::validate_assignments(entries) {
        return Ok(Err(SetupSaveError::Other(message)));
    }
    if conn.supports("setup.save_and_launch") {
        let action = ActionRequest::SaveAndLaunch {
            workspace_id,
            expected,
            assignments: entries.to_vec(),
            launch: Vec::new(),
            cols: DEFAULT_PANE_COLS,
            rows: DEFAULT_PANE_ROWS,
        };
        return match conn.action(action).await {
            Ok(ActionValue::Setup(result)) if result.committed && result.outcomes.is_empty() => {
                Ok(Ok(()))
            }
            Ok(ActionValue::Setup(result)) if !result.committed => {
                Ok(Err(SetupSaveError::Conflict))
            }
            Ok(_) => Ok(Err(SetupSaveError::Other(
                "Unexpected reply while saving launch presets. Check the workspace settings."
                    .into(),
            ))),
            Err(RpcError::Proto(error)) => Ok(Err(SetupSaveError::Other(error.to_string()))),
            Err(error) => Err(error),
        };
    }
    match conn
        .call(ClientMessage::SetProjectSetup {
            workspace_id,
            assignments: entries.to_vec(),
            expected: Some(expected),
        })
        .await
    {
        Ok(ResponsePayload::Ok) => Ok(Ok(())),
        Ok(ResponsePayload::ProjectSetupConflict(_)) => Ok(Err(SetupSaveError::Conflict)),
        Ok(other) => Ok(Err(SetupSaveError::Other(format!(
            "Unexpected reply while saving settings: {other:?}"
        )))),
        Err(RpcError::Proto(err)) => Ok(Err(SetupSaveError::Other(err.to_string()))),
        Err(err) => Err(err),
    }
}

pub(super) async fn save_project_setup(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    entries: Vec<Assignment>,
    request_id: u64,
) -> Result<(), RpcError> {
    let result =
        if conn.capabilities.project_setup_supported || conn.supports("setup.save_and_launch") {
            store_on_daemon(
                conn,
                workspace_id,
                &entries,
                ProjectSetupBaseline::default(),
            )
            .await?
            .map_err(|error| match error {
                SetupSaveError::Conflict => {
                    "Using the project setup already saved on the daemon.".into()
                }
                SetupSaveError::Other(message) => message,
            })
        } else {
            Err("This daemon does not support saving project settings.".into())
        };
    sink.emit(UiEvent::ProjectSetupMigrationFinished {
        workspace_id,
        request_id,
        result,
    });
    Ok(())
}

pub(super) async fn save_workspace_settings(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    entries: Vec<Assignment>,
    expected: ProjectSetupBaseline,
    request_id: u64,
) -> Result<(), RpcError> {
    let result =
        if conn.capabilities.project_setup_supported || conn.supports("setup.save_and_launch") {
            store_on_daemon(conn, workspace_id, &entries, expected).await?
        } else {
            Err(SetupSaveError::Other(
                "This daemon does not support saving project settings.".into(),
            ))
        };
    let conflict = matches!(result, Err(SetupSaveError::Conflict));
    sink.emit(UiEvent::WorkspaceSettingsSaved {
        workspace_id,
        request_id,
        result: result.map_err(SetupSaveError::message),
    });
    if conflict {
        super::reconcile_membership(conn, sink).await?;
    }
    Ok(())
}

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
    let result = match load_workspace(conn, workspace_id).await {
        Ok(workspace) => workspace
            .setup
            .ok_or_else(|| {
                "This workspace has no saved pane setup. Open Settings to configure it.".to_owned()
            })
            .and_then(|entries| {
                daedalus_proto::validate_assignments(&entries)?;
                Ok(entries)
            }),
        Err(RpcError::Proto(error)) => Err(error.to_string()),
        Err(error) => return Err(error),
    };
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

async fn launch_entries(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    entries: impl IntoIterator<Item = Assignment>,
    navigation: u64,
) -> Result<(), RpcError> {
    let mut failures = Vec::new();
    for entry in entries {
        let name = entry.name.clone();
        let launch = if conn.capabilities.project_setup_supported && entry.role == PaneRole::Runner
        {
            AssignmentLaunch::ReviewedRunner
        } else {
            AssignmentLaunch::Direct
        };
        match launch_assignment(
            conn,
            sink,
            workspace_id,
            entry,
            launch,
            (DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS),
            navigation,
            None,
        )
        .await
        {
            Ok(()) => {}
            Err(RpcError::Proto(err)) => failures.push(format!("{name}: {err}")),
            Err(err) => return Err(err),
        }
    }
    sink.emit(UiEvent::SetupApplied {
        workspace_id,
        error: None,
    });
    if !failures.is_empty() {
        sink.emit(UiEvent::Toast {
            message: format!("Open Settings to edit or retry {}.", failures.join(" · ")),
            is_error: true,
        });
    }
    Ok(())
}

pub(super) async fn install(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    workspace_id: WorkspaceId,
    argv: Vec<String>,
) -> Result<(), RpcError> {
    if argv.first().is_none_or(|value| value.trim().is_empty())
        || argv.iter().any(|value| value.contains('\0'))
    {
        sink.emit(UiEvent::SetupInstallerFailed {
            workspace_id,
            message: "Choose a valid installer command.".into(),
        });
        return Ok(());
    }
    let result = if conn.supports("setup.install") {
        let action = ActionRequest::Install {
            workspace_id,
            argv,
            cols: DEFAULT_PANE_COLS,
            rows: DEFAULT_PANE_ROWS,
        };
        match conn.action(action).await.and_then(typed_actions::rpc_value) {
            Ok(ResponsePayload::PaneSpawned(summary)) => Ok(summary),
            Ok(_) => Err(typed_actions::unexpected("setup.install")),
            Err(error) => Err(error),
        }
    } else {
        spawn(
            conn,
            workspace_id,
            PaneRole::Runner,
            Some(argv),
            DEFAULT_PANE_COLS,
            DEFAULT_PANE_ROWS,
        )
        .await
    };
    match result {
        Ok(summary) => {
            let pane_id = summary.id;
            emit_spawned_pane(conn, sink, summary, None, PaneSelection::Unspecified);
            sink.emit(UiEvent::SetupInstallerStarted {
                workspace_id,
                pane_id,
            });
            snapshot(conn, sink, pane_id).await?;
            // A fast installer can exit before SpawnPane registers the terminal in the UI.
            // Reconcile once after registration. Subsequent exits arrive via the subscription.
            if let ResponsePayload::Workspaces(workspaces) =
                conn.call(ClientMessage::ListWorkspaces).await?
                && let Some(pane) = workspaces
                    .iter()
                    .find(|ws| ws.id == workspace_id)
                    .and_then(|ws| ws.panes.iter().find(|pane| pane.id == pane_id))
                && let daedalus_proto::PaneStatus::Exited { code } = pane.status
            {
                sink.emit(UiEvent::SetupInstallerFinished(pane_id, code));
            }
        }
        Err(RpcError::Proto(err)) => sink.emit(UiEvent::SetupInstallerFailed {
            workspace_id,
            message: err.to_string(),
        }),
        Err(err) => return Err(err),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{action_reply, ipc_pair};
    use super::*;
    use daedalus_proto::{Request, read_frame};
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
                    id: pane_id,
                    workspace_id,
                    role: PaneRole::Service,
                    status: daedalus_proto::PaneStatus::Idle,
                    cols: 80,
                    rows: 24,
                    cwd: None,
                    last_exit_code: None,
                    has_failure_trace: false,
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
