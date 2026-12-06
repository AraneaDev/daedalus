use super::lane_failure::{LaneFailure, reply, settle_one};
use super::{DiagnosticReport, UiCommand, UiEvent, background_rpc, rpc::RpcConnection};
use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ActivityPage, ClientMessage, ResponsePayload, SetupInspection, WorkspaceId};
use std::path::Path;
use std::time::Duration;
use tokio::task::JoinHandle;
use uuid::Uuid;

const INSPECTION_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Lane {
    setup: Option<Inspection>,
    diagnostics: Option<Inspection>,
    activity: Option<Inspection>,
    workspace_activity: Option<Inspection>,
    failure: Option<Inspection>,
}

/// A running read, with the reply data to answer it if the task panics.
struct Inspection {
    task: JoinHandle<UiEvent>,
    failure: Option<LaneFailure>,
}

impl Inspection {
    fn new(task: JoinHandle<UiEvent>, failure: LaneFailure) -> Self {
        Self {
            task,
            failure: Some(failure),
        }
    }
}

impl Drop for Inspection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Lane {
    pub(super) fn has_jobs(&self) -> bool {
        self.setup.is_some()
            || self.diagnostics.is_some()
            || self.activity.is_some()
            || self.workspace_activity.is_some()
            || self.failure.is_some()
    }

    pub(super) async fn complete(&mut self) -> Option<UiEvent> {
        /// A panicked read answers with its kind's error reply; a cancelled one stays silent.
        async fn receive(lane: &'static str, slot: &mut Option<Inspection>) -> Option<UiEvent> {
            let inspection = slot.as_mut()?;
            let result = (&mut inspection.task).await;
            let failure = inspection.failure.take();
            *slot = None;
            reply(settle_one(lane, result, failure))
        }
        tokio::select! {
            event = receive("setup inspection", &mut self.setup), if self.setup.is_some() => event,
            event = receive("diagnostics", &mut self.diagnostics), if self.diagnostics.is_some() => event,
            event = receive("activity", &mut self.activity), if self.activity.is_some() => event,
            event = receive("workspace activity", &mut self.workspace_activity), if self.workspace_activity.is_some() => event,
            event = receive("runner failure details", &mut self.failure), if self.failure.is_some() => event,
            else => None,
        }
    }

    pub(super) fn dispatch(
        &mut self,
        command: &UiCommand,
        conn: &RpcConnection,
        endpoint: &Path,
        auth_token: Option<&str>,
    ) -> bool {
        match command {
            UiCommand::InspectSetup {
                session,
                root_dir,
                executables,
            } => {
                let session = *session;
                let request = (conn.capabilities.inspect_setup_supported
                    || conn.supports("setup.inspect"))
                .then(|| {
                    conn.prepare_background(ClientMessage::InspectSetup {
                        root_dir: root_dir.clone(),
                        executables: executables.clone(),
                    })
                });
                let endpoint = endpoint.to_owned();
                let auth_token = auth_token.map(str::to_owned);
                // A new inspection supersedes the earlier read of the same kind.
                let task = tokio::spawn(async move {
                    let result = inspect_setup(request, &endpoint, auth_token.as_deref()).await;
                    UiEvent::SetupInspected { session, result }
                });
                self.setup = Some(Inspection::new(
                    task,
                    LaneFailure::SetupInspection { session },
                ));
            }
            UiCommand::InspectDiagnostics {
                workspace_id,
                ticket,
            } => {
                let (workspace_id, ticket) = (*workspace_id, *ticket);
                let request = DiagnosticsRequest::new(workspace_id, conn);
                let endpoint = endpoint.to_owned();
                let auth_token = auth_token.map(str::to_owned);
                let task = tokio::spawn(async move {
                    let result = tokio::time::timeout(
                        INSPECTION_TIMEOUT,
                        request.read(&endpoint, auth_token.as_deref()),
                    )
                    .await
                    .unwrap_or_else(|_| Err("Diagnostics timed out.".into()));
                    UiEvent::Diagnostics {
                        workspace_id,
                        ticket,
                        result: Box::new(result),
                    }
                });
                self.diagnostics = Some(Inspection::new(
                    task,
                    LaneFailure::Diagnostics {
                        workspace_id,
                        ticket,
                    },
                ));
            }
            UiCommand::ReadActivity {
                workspace_id,
                cursor,
                token,
            } => {
                let (workspace_id, token) = (*workspace_id, *token);
                let request = conn.prepare_background(ClientMessage::ReadActivity {
                    workspace_id,
                    cursor: *cursor,
                });
                let endpoint = endpoint.to_owned();
                let auth_token = auth_token.map(str::to_owned);
                let task = tokio::spawn(async move {
                    match read_activity(&endpoint, auth_token.as_deref(), request, workspace_id)
                        .await
                    {
                        Ok(page) => UiEvent::ActivityRead { token, page },
                        Err(_) => UiEvent::ActivityReadFailed(token),
                    }
                });
                self.activity = Some(Inspection::new(task, LaneFailure::Activity { token }));
            }
            UiCommand::ReadWorkspaceActivity {
                workspace_id,
                cursor,
                ticket,
            } => {
                let (workspace_id, ticket) = (*workspace_id, *ticket);
                let request = conn.prepare_background(ClientMessage::ReadActivity {
                    workspace_id,
                    cursor: *cursor,
                });
                let endpoint = endpoint.to_owned();
                let auth_token = auth_token.map(str::to_owned);
                let task = tokio::spawn(async move {
                    let result =
                        read_activity(&endpoint, auth_token.as_deref(), request, workspace_id)
                            .await;
                    UiEvent::WorkspaceActivityRead {
                        workspace_id,
                        ticket,
                        result,
                    }
                });
                self.workspace_activity = Some(Inspection::new(
                    task,
                    LaneFailure::WorkspaceActivity {
                        workspace_id,
                        ticket,
                    },
                ));
            }
            UiCommand::InspectFailureTrace { pane_id, ticket } => {
                let (pane_id, ticket) = (*pane_id, *ticket);
                let request = conn.prepare_background(ClientMessage::GetFailureTrace { pane_id });
                let endpoint = endpoint.to_owned();
                let auth_token = auth_token.map(str::to_owned);
                let task = tokio::spawn(async move {
                    let read = background_rpc::request(
                        &endpoint,
                        auth_token.as_deref(),
                        "Runner failure details",
                        request,
                    );
                    let result = match tokio::time::timeout(INSPECTION_TIMEOUT, read).await {
                        Ok(Ok(ResponsePayload::FailureTrace(trace)))
                            if trace.as_ref().is_none_or(|trace| trace.pane_id == pane_id) =>
                        {
                            Ok(trace)
                        }
                        Ok(Ok(_)) => Err("Unexpected reply to Runner failure details.".into()),
                        Ok(Err(error)) => Err(error),
                        Err(_) => Err("Runner failure details timed out.".into()),
                    };
                    UiEvent::RunnerFailureTrace {
                        pane_id,
                        ticket,
                        result: Box::new(result),
                    }
                });
                self.failure = Some(Inspection::new(
                    task,
                    LaneFailure::FailureTrace { pane_id, ticket },
                ));
            }
            _ => return false,
        }
        true
    }
}

async fn read_activity(
    endpoint: &Path,
    auth_token: Option<&str>,
    request: ClientMessage,
    workspace: WorkspaceId,
) -> Result<ActivityPage, String> {
    let read = background_rpc::request(endpoint, auth_token, "activity", request);
    match tokio::time::timeout(INSPECTION_TIMEOUT, read).await {
        Ok(Ok(ResponsePayload::Activity(page))) if page.workspace_id == workspace => Ok(page),
        Ok(Ok(_)) => Err("Unexpected workspace activity response. Try again.".into()),
        Ok(Err(message)) => Err(message),
        Err(_) => Err("Workspace activity timed out.".into()),
    }
}

async fn inspect_setup(
    request: Option<ClientMessage>,
    endpoint: &Path,
    auth_token: Option<&str>,
) -> Result<SetupInspection, String> {
    let Some(request) = request else {
        return Err("Update the daemon on the workspace host to use guided setup.".into());
    };
    let read = background_rpc::request(endpoint, auth_token, "setup inspection", request);
    match tokio::time::timeout(INSPECTION_TIMEOUT, read).await {
        Ok(Ok(ResponsePayload::SetupInspection(inspection))) => Ok(inspection),
        Ok(Ok(_)) => Err("Unexpected reply to project inspection.".into()),
        Ok(Err(message)) => Err(message),
        Err(_) => Err("Setup inspection timed out.".into()),
    }
}

struct DiagnosticsRequest {
    workspace_id: WorkspaceId,
    session_id: Uuid,
    workspace: Option<ClientMessage>,
    session: Option<ClientMessage>,
    report: DiagnosticReport,
}

impl DiagnosticsRequest {
    fn new(workspace_id: WorkspaceId, conn: &RpcConnection) -> Self {
        Self {
            workspace_id,
            session_id: conn.session_id,
            workspace: conn
                .supports("workspace.inspect")
                .then(|| conn.action_message(ActionRequest::InspectWorkspace { workspace_id })),
            session: conn
                .supports("session.inspect")
                .then(|| conn.action_message(ActionRequest::InspectSession {})),
            report: DiagnosticReport {
                daemon: conn.capabilities.version.clone(),
                terminal: conn.capabilities.vt_backend.clone(),
                isolation: conn.capabilities.isolation_mode.clone(),
                workspace: None,
                session: None,
            },
        }
    }

    async fn read(
        mut self,
        endpoint: &Path,
        auth_token: Option<&str>,
    ) -> Result<DiagnosticReport, String> {
        if self.workspace.is_none() && self.session.is_none() {
            return Ok(self.report);
        }
        let mut stream = background_rpc::connect(endpoint, auth_token, "diagnostics").await?;
        if let Some(request) = self.workspace {
            match diagnostic_action(&mut stream, 2, request).await? {
                ActionValue::Workspace(inspection)
                    if inspection.workspace.id == self.workspace_id =>
                {
                    self.report.workspace = Some(inspection);
                }
                _ => return Err("Unexpected reply to workspace inspection.".into()),
            }
        }
        if let Some(request) = self.session {
            match diagnostic_action(&mut stream, 3, request).await? {
                ActionValue::Session(inspection) if inspection.session_id == self.session_id => {
                    self.report.session = Some(inspection);
                }
                _ => return Err("Unexpected reply to session inspection.".into()),
            }
        }
        Ok(self.report)
    }
}

async fn diagnostic_action(
    stream: &mut IpcStream,
    id: u64,
    request: ClientMessage,
) -> Result<ActionValue, String> {
    match background_rpc::call(stream, "diagnostics", id, request).await? {
        ResponsePayload::ActionV2(reply) => Ok(reply.result),
        _ => Err("Unexpected reply on the diagnostics connection.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::PaneId;

    fn panicking() -> JoinHandle<UiEvent> {
        tokio::spawn(async { panic!("inspection fixture panic") })
    }

    #[tokio::test]
    async fn a_panicked_inspection_sends_its_kind_error_reply() {
        let mut lane = Lane {
            setup: Some(Inspection::new(
                panicking(),
                LaneFailure::SetupInspection { session: 4 },
            )),
            ..Lane::default()
        };
        assert!(matches!(
            lane.complete().await,
            Some(UiEvent::SetupInspected {
                session: 4,
                result: Err(_)
            })
        ));
        assert!(!lane.has_jobs());

        let pane_id = PaneId::new();
        let ticket = Uuid::new_v4();
        lane.failure = Some(Inspection::new(
            panicking(),
            LaneFailure::FailureTrace { pane_id, ticket },
        ));
        assert!(matches!(
            lane.complete().await,
            Some(UiEvent::RunnerFailureTrace { pane_id: p, ticket: t, result })
                if p == pane_id && t == ticket && result.is_err()
        ));

        lane.activity = Some(Inspection::new(
            panicking(),
            LaneFailure::Activity { token: 9 },
        ));
        assert!(matches!(
            lane.complete().await,
            Some(UiEvent::ActivityReadFailed(9))
        ));
        assert!(!lane.has_jobs());
    }

    #[tokio::test]
    async fn a_cancelled_inspection_stays_silent() {
        let task = tokio::spawn(std::future::pending::<UiEvent>());
        task.abort();
        let mut lane = Lane {
            activity: Some(Inspection::new(task, LaneFailure::Activity { token: 1 })),
            ..Lane::default()
        };
        assert!(lane.complete().await.is_none());
        assert!(!lane.has_jobs());
    }
}
