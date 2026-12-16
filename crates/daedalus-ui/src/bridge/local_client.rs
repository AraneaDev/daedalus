use super::{UiCommand, UiEvent, background_rpc};
use daedalus_proto::actions_v2::client_local::{ClientCommand, ClientReply, Prompt};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use uuid::Uuid;

const POLL_INTERVAL: Duration = Duration::from_millis(500);
const RPC_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct Lane {
    commands: mpsc::Sender<UiCommand>,
    worker: JoinHandle<()>,
}

impl Lane {
    pub(super) fn start(
        endpoint: &Path,
        auth_token: Option<&str>,
        session: Uuid,
        viewer: ClientCommand,
        events: mpsc::Sender<UiEvent>,
    ) -> Self {
        let (commands, receiver) = mpsc::channel(8);
        let worker = tokio::spawn(run(
            endpoint.to_owned(),
            auth_token.map(str::to_owned),
            session,
            viewer,
            events,
            receiver,
        ));
        Self { commands, worker }
    }

    pub(super) fn submit(&self, command: UiCommand) -> bool {
        self.commands.try_send(command).is_ok()
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

async fn run(
    endpoint: PathBuf,
    auth_token: Option<String>,
    session: Uuid,
    viewer: ClientCommand,
    events: mpsc::Sender<UiEvent>,
    mut commands: mpsc::Receiver<UiCommand>,
) {
    loop {
        let mut approval = Approval::default();
        let result =
            match ControlConnection::connect(&endpoint, auth_token.as_deref(), session).await {
                Ok(mut conn) => {
                    // Approval commands belong to the registration that displayed their ID.
                    while let Ok(command) = commands.try_recv() {
                        let _ = events.send(unavailable(&command)).await;
                    }
                    approval
                        .serve(&mut conn, &events, &mut commands, viewer.clone())
                        .await
                }
                Err(error) => Err(error),
            };
        if let Err(error) = result {
            tracing::debug!(%error, "local approval connection interrupted");
        } else {
            return;
        }
        if approval.prompt.is_some() {
            let _ = events.send(UiEvent::LocalPrompt(None)).await;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

struct ControlConnection {
    stream: IpcStream,
    next_id: u64,
}

impl ControlConnection {
    async fn connect(endpoint: &Path, token: Option<&str>, session: Uuid) -> Result<Self, String> {
        let stream = tokio::time::timeout(RPC_TIMEOUT, IpcStream::connect(endpoint))
            .await
            .map_err(|_| "Local approval connection timed out.".to_string())?
            .map_err(|error| error.to_string())?;
        let mut conn = Self { stream, next_id: 0 };
        if let Some(token) = token.filter(|token| !token.is_empty())
            && conn
                .call(ClientMessage::Authenticate {
                    token: token.to_owned(),
                })
                .await
                .map_err(|_| "Local approval authentication failed.")?
                .map_err(|_| "Local approval authentication failed.")?
                != ResponsePayload::Ok
        {
            return Err("Unexpected local approval authentication reply.".into());
        }
        if conn
            .call(ClientMessage::RegisterDesktopClient {
                session_id: session,
            })
            .await?
            .map_err(|error| error.to_string())?
            != ResponsePayload::Ok
        {
            return Err("Unexpected local approval registration reply.".into());
        }
        Ok(conn)
    }

    async fn call(
        &mut self,
        request: ClientMessage,
    ) -> Result<Result<ResponsePayload, ProtoError>, String> {
        self.next_id += 1;
        tokio::time::timeout(
            RPC_TIMEOUT,
            background_rpc::exchange(&mut self.stream, "local approval", self.next_id, request),
        )
        .await
        .map_err(|_| "Local approval reply timed out.".to_string())?
    }
}

#[derive(Default)]
struct Approval {
    prompt: Option<Box<Prompt>>,
    running: Option<Uuid>,
}

impl Approval {
    async fn serve(
        &mut self,
        conn: &mut ControlConnection,
        events: &mpsc::Sender<UiEvent>,
        commands: &mut mpsc::Receiver<UiCommand>,
        viewer: ClientCommand,
    ) -> Result<(), String> {
        let registration = std::sync::Arc::new(());
        let mut poll = tokio::time::interval(POLL_INTERVAL);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                command = commands.recv() => {
                    let Some(command) = command else { return Ok(()) };
                    self.handle(conn, events, command).await?;
                }
                _ = poll.tick(), if self.running.is_none() => {
                    let started = std::time::Instant::now();
                    let command = viewer.clone();
                    let prompt = match conn
                        .call(ClientMessage::LocalClient(command))
                        .await?
                    {
                        Ok(ResponsePayload::LocalClient(ClientReply::Prompt(prompt))) => prompt,
                        Err(error) => {
                            tracing::debug!(%error, "local approval poll refused");
                            continue;
                        }
                        Ok(_) => return Err("Unexpected local approval poll reply.".into()),
                    };
                    if viewer != ClientCommand::Poll && prompt.as_ref().is_some_and(|p| matches!(p.request, daedalus_proto::actions_v2::ActionRequest::PaneView { .. } | daedalus_proto::actions_v2::ActionRequest::NotificationShow { .. } | daedalus_proto::actions_v2::ActionRequest::FeedbackDraft { .. })) {
                        let prompt = prompt.expect("checked pane view");
                        let approval_id = prompt.approval_id;
                        // A short-lived navigation can be polled ahead of an
                        // approval already on screen. Keep that approval intact.
                        if self.prompt.is_some() {
                            match conn.call(ClientMessage::LocalClient(ClientCommand::Decline { approval_id })).await? {
                                Ok(ResponsePayload::LocalClient(ClientReply::Ok)) | Err(_) => continue,
                                _ => return Err("Unexpected pane view decline reply.".into()),
                            }
                        }
                        let deadline = started + Duration::from_millis(prompt.expires_in_ms.min(5000));
                        match conn.call(ClientMessage::LocalClient(ClientCommand::Begin { approval_id })).await? {
                            Ok(ResponsePayload::LocalClient(ClientReply::Ok)) => {
                                self.running = Some(approval_id);
                                let _ = events.send(UiEvent::ApplyPaneView {
                                    prompt, deadline, registration: std::sync::Arc::downgrade(&registration),
                                }).await;
                            }
                            Err(_) => continue,
                            _ => return Err("Unexpected pane view acknowledgement.".into()),
                        }
                        continue;
                    }
                    let identity = |prompt: &Option<Box<Prompt>>|
                        prompt.as_ref().map(|prompt| prompt.approval_id);
                    if identity(&self.prompt) != identity(&prompt) {
                        self.prompt = prompt;
                        let _ = events.send(UiEvent::LocalPrompt(self.prompt.clone())).await;
                    }
                }
            }
        }
    }

    async fn handle(
        &mut self,
        conn: &mut ControlConnection,
        events: &mpsc::Sender<UiEvent>,
        action: UiCommand,
    ) -> Result<(), String> {
        let (request, notice, begin) = match action {
            UiCommand::DecideLocalAction {
                approval_id,
                approved,
            } if self
                .prompt
                .as_ref()
                .is_some_and(|prompt| prompt.approval_id == approval_id) =>
            {
                let prompt = self.prompt.take();
                let command = if approved {
                    ClientCommand::Begin { approval_id }
                } else {
                    ClientCommand::Decline { approval_id }
                };
                (
                    command,
                    "The local request is no longer available.",
                    prompt.filter(|_| approved),
                )
            }
            UiCommand::FinishLocalAction {
                approval_id,
                outcome,
            } if self.running == Some(approval_id) => {
                self.running = None;
                (
                    ClientCommand::Finish {
                        approval_id,
                        outcome,
                    },
                    "The daemon did not confirm the local action result.",
                    None,
                )
            }
            other => {
                let _ = events.send(unavailable(&other)).await;
                return Ok(());
            }
        };

        let result = conn.call(ClientMessage::LocalClient(request)).await;
        if matches!(
            result,
            Ok(Ok(ResponsePayload::LocalClient(ClientReply::Ok)))
        ) {
            if let Some(prompt) = begin {
                self.running = Some(prompt.approval_id);
                let _ = events.send(UiEvent::RunLocalAction(prompt)).await;
            }
            return Ok(());
        }
        let _ = events
            .send(UiEvent::Toast {
                message: notice.into(),
                is_error: true,
            })
            .await;
        match result {
            // The daemon refused this request, but the socket still owns pending approvals.
            Ok(Err(error)) => {
                tracing::debug!(%error, "local approval action refused");
                Ok(())
            }
            Ok(Ok(_)) => Err("Unexpected local approval action reply.".into()),
            Err(error) => Err(error),
        }
    }
}

fn unavailable(command: &UiCommand) -> UiEvent {
    let message = if matches!(command, UiCommand::FinishLocalAction { .. }) {
        "The daemon did not confirm the local action result."
    } else {
        "The local request is no longer available."
    };
    UiEvent::Toast {
        message: message.into(),
        is_error: true,
    }
}
