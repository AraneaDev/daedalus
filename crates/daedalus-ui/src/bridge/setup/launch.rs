use super::super::rpc::{RpcConnection, RpcError};
use super::super::typed_actions;
use super::super::workspace::{emit_spawned_pane, finish_terminal_launch, load_workspace};
use super::super::{
    AssignmentLaunch, DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS, PaneSelection, SettingsPresetLaunch,
    UiEvent, UiEventSink,
};
use crate::agent_preset::AgentPreset;
use crate::assignments::Assignment;
use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
use daedalus_proto::{
    ClientMessage, PaneId, PaneRole, PaneSummary, ProjectSetupBaseline, ProtoError,
    ResponsePayload, WorkspaceId,
};
use std::sync::Arc;

pub(super) async fn spawn(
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

pub(super) async fn snapshot(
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
pub(in crate::bridge) async fn launch_assignment(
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

pub(in crate::bridge) async fn launch_settings_presets(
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

pub(super) async fn launch_entries(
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
