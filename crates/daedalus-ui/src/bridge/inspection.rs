use super::background_rpc::{self, BackgroundRpc};
use super::lane_failure::{LaneFailure, reply, settle_one};
use super::{DiagnosticReport, UiCommand, UiEvent, rpc::RpcConnection};
use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{
    ActivityCursor, ActivityPage, ClientMessage, ResponsePayload, SetupInspection, WorkspaceId,
};
use std::future::Future;
use std::path::Path;
use std::time::Duration;
use tokio::task::JoinHandle;
use uuid::Uuid;

const INSPECTION_TIMEOUT: Duration = Duration::from_secs(30);

type PendingApproval = tokio::sync::oneshot::Receiver<(IpcStream, Uuid)>;

#[derive(Default)]
pub(super) struct Lane {
    setup: Option<Inspection>,
    diagnostics: Option<Inspection>,
    activity: Option<Inspection>,
    files: Option<Inspection>,
    // The challenge stays with its original authenticated stream, even after
    // the UI has consumed the review reply.
    approval: Option<(Uuid, PendingApproval)>,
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
            || self.files.is_some()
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
            event = receive("files", &mut self.files), if self.files.is_some() => event,
            event = receive("workspace activity", &mut self.workspace_activity), if self.workspace_activity.is_some() => event,
            event = receive("runner failure details", &mut self.failure), if self.failure.is_some() => event,
            else => None,
        }
    }

    fn start_commit(
        &mut self,
        ticket: Uuid,
        operation: impl Future<Output = Result<super::FileReply, String>> + Send + 'static,
    ) {
        let task = tokio::spawn(async move {
            let result = tokio::time::timeout(INSPECTION_TIMEOUT, operation)
                .await
                .unwrap_or_else(|_| Err("Machine commit request timed out.".into()));
            UiEvent::FilesRead { ticket, result }
        });
        self.files = Some(Inspection::new(task, LaneFailure::Files { ticket }));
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
                let read = inspect_setup(request, BackgroundRpc::new(endpoint, auth_token));
                // A new inspection supersedes the earlier read of the same kind.
                let task = tokio::spawn(async move {
                    let result = read.await;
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
                let token = *token;
                let read = read_activity(conn, endpoint, auth_token, *workspace_id, *cursor);
                let task = tokio::spawn(async move {
                    match read.await {
                        Ok(page) => UiEvent::ActivityRead { token, page },
                        Err(_) => UiEvent::ActivityReadFailed(token),
                    }
                });
                self.activity = Some(Inspection::new(task, LaneFailure::Activity { token }));
            }
            UiCommand::CancelMachineCommit { ticket } => {
                if self
                    .approval
                    .as_ref()
                    .is_some_and(|(pending, _)| pending == ticket)
                {
                    self.approval = None;
                    self.files = None;
                }
            }
            UiCommand::ReviewMachineCommit {
                ticket,
                session,
                machine,
                workspace,
                pane,
                revision,
                message,
            } => {
                let ticket = *ticket;
                let epoch = conn.capabilities.daemon_epoch.filter(|_| {
                    *session == conn.session_id
                        && conn.capabilities.machine_commit.as_ref() == Some(machine)
                });
                let request = ClientMessage::ReviewMachineCommit {
                    machine: machine.clone(),
                    workspace: *workspace,
                    pane: *pane,
                    revision: revision.clone(),
                    message: message.clone(),
                };
                let machine = machine.clone();
                let endpoint = endpoint.to_owned();
                let token = auth_token.map(str::to_owned);
                let (send, receive) = tokio::sync::oneshot::channel();
                self.approval = Some((ticket, receive));
                self.start_commit(ticket, async move {
                    let changed = "Machine changed. Refresh Changes.";
                    let epoch = epoch.ok_or(changed)?;
                    let mut stream =
                        background_rpc::connect(&endpoint, token.as_deref(), "commit review")
                            .await?;
                    match background_rpc::call(&mut stream, "commit review", 2, ClientMessage::Ping)
                        .await?
                    {
                        ResponsePayload::Pong(info)
                            if info.daemon_epoch == Some(epoch)
                                && info.machine_commit.as_ref() == Some(&machine) => {}
                        _ => return Err(changed.into()),
                    }
                    match background_rpc::call(&mut stream, "commit review", 3, request).await? {
                        ResponsePayload::MachineCommitReview {
                            challenge,
                            checkout,
                            changes,
                            patches,
                        } => {
                            send.send((stream, challenge)).map_err(|_| changed)?;
                            Ok(super::FileReply::MachineReview {
                                checkout,
                                changes,
                                patches,
                            })
                        }
                        _ => Err("Update the daemon for machine commits.".into()),
                    }
                });
            }
            UiCommand::ConfirmMachineCommit { ticket } => {
                let pending = self.approval.take().filter(|(id, _)| id == ticket);
                self.start_commit(*ticket, async move {
                    let expired = "Commit review expired. Refresh Changes.";
                    let (_, mut receive) = pending.ok_or(expired)?;
                    let (mut stream, challenge) = receive.try_recv().map_err(|_| expired)?;
                    match background_rpc::call(
                        &mut stream,
                        "commit",
                        4,
                        ClientMessage::ConfirmMachineCommit { challenge },
                    )
                    .await?
                    {
                        ResponsePayload::MachineCommitted { id } => {
                            Ok(super::FileReply::Committed(id))
                        }
                        _ => Err("Commit outcome unknown.".into()),
                    }
                });
            }
            UiCommand::ReadFiles { ticket, request } => {
                self.approval = None;
                let ticket = *ticket;
                let committing = matches!(request.as_ref(), ActionRequest::CommitAll { .. });
                let message = (matches!(
                    request.as_ref(),
                    ActionRequest::ListFiles { .. }
                        | ActionRequest::PreviewFile { .. }
                        | ActionRequest::ListChanges { .. }
                        | ActionRequest::PreviewDiff { .. }
                        | ActionRequest::CommitAll { .. }
                ) && conn.supports(request.id()))
                .then(|| {
                    let mut msg = conn.action_message(*request.clone());
                    if committing && let ClientMessage::ExecuteActionV2(call) = &mut msg {
                        call.session_id = Some(ticket);
                    }
                    msg
                });
                let endpoint = endpoint.to_owned();
                let auth_token = auth_token.map(str::to_owned);
                let task = tokio::spawn(async move {
                    let result = tokio::time::timeout(INSPECTION_TIMEOUT, async {
                        let request = message.ok_or("Update the daemon to use Files.")?;
                        let mut stream =
                            background_rpc::connect(&endpoint, auth_token.as_deref(), "files")
                                .await?;
                        if committing {
                            background_rpc::call(
                                &mut stream,
                                "commit",
                                2,
                                ClientMessage::RegisterDesktopClient { session_id: ticket },
                            )
                            .await?;
                        }
                        match background_rpc::call(&mut stream, "files", 3, request).await? {
                            ResponsePayload::ActionV2(reply) => match reply.result {
                                ActionValue::Committed(id) => Ok(super::FileReply::Committed(id)),
                                ActionValue::Changes(set) => Ok(super::FileReply::Changes(set)),
                                ActionValue::Files(page) => Ok(super::FileReply::Page(page)),
                                ActionValue::FilePreview(preview) => {
                                    Ok(super::FileReply::Preview(preview))
                                }
                                _ => Err("Unexpected Files result.".into()),
                            },
                            _ => Err("Unexpected Files reply.".into()),
                        }
                    })
                    .await
                    .unwrap_or_else(|_| Err("File inspection timed out.".into()));
                    UiEvent::FilesRead { ticket, result }
                });
                self.files = Some(Inspection::new(task, LaneFailure::Files { ticket }));
            }
            UiCommand::ReadWorkspaceActivity {
                workspace_id,
                cursor,
                ticket,
            } => {
                let (workspace_id, ticket) = (*workspace_id, *ticket);
                let read = read_activity(conn, endpoint, auth_token, workspace_id, *cursor);
                let task = tokio::spawn(async move {
                    let result = read.await;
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
                let read = BackgroundRpc::new(endpoint, auth_token).read(
                    "Runner failure details",
                    request,
                    INSPECTION_TIMEOUT,
                    move |reply| match reply {
                        ResponsePayload::FailureTrace(trace)
                            if trace.as_ref().is_none_or(|trace| trace.pane_id == pane_id) =>
                        {
                            Some(trace)
                        }
                        _ => None,
                    },
                    "Unexpected reply to Runner failure details.",
                    "Runner failure details timed out.",
                );
                let task = tokio::spawn(async move {
                    let result = read.await;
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

/// One activity page of `workspace_id`, shared by the activity panel and the workspace view.
fn read_activity(
    conn: &RpcConnection,
    endpoint: &Path,
    auth_token: Option<&str>,
    workspace_id: WorkspaceId,
    cursor: Option<ActivityCursor>,
) -> impl Future<Output = Result<ActivityPage, String>> + Send + 'static {
    let request = conn.prepare_background(ClientMessage::ReadActivity {
        workspace_id,
        cursor,
    });
    BackgroundRpc::new(endpoint, auth_token).read(
        "activity",
        request,
        INSPECTION_TIMEOUT,
        move |reply| match reply {
            ResponsePayload::Activity(page) if page.workspace_id == workspace_id => Some(page),
            _ => None,
        },
        "Unexpected workspace activity response. Try again.",
        "Workspace activity timed out.",
    )
}

async fn inspect_setup(
    request: Option<ClientMessage>,
    rpc: BackgroundRpc,
) -> Result<SetupInspection, String> {
    let Some(request) = request else {
        return Err("Update the daemon on the workspace host to use guided setup.".into());
    };
    rpc.read(
        "setup inspection",
        request,
        INSPECTION_TIMEOUT,
        |reply| match reply {
            ResponsePayload::SetupInspection(inspection) => Some(inspection),
            _ => None,
        },
        "Unexpected reply to project inspection.",
        "Setup inspection timed out.",
    )
    .await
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
