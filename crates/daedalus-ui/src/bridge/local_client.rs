use super::{RpcConnection, UiCommand, UiEvent, UiEventSink};
use daedalus_proto::actions_v2::client_local::{ClientCommand, ClientReply, Prompt};
use daedalus_proto::{ClientMessage, ResponsePayload};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct LocalClient {
    prompt: Option<Box<Prompt>>,
    running: bool,
}

impl LocalClient {
    pub(super) async fn register(conn: &RpcConnection) -> Option<Self> {
        matches!(
            conn.call(ClientMessage::RegisterDesktopClient {
                session_id: conn.session_id
            })
            .await,
            Ok(ResponsePayload::Ok)
        )
        .then(Self::default)
    }

    pub(super) async fn poll(&mut self, conn: &RpcConnection, sink: &Arc<dyn UiEventSink>) {
        if self.running {
            return;
        }
        let prompt = match conn
            .call(ClientMessage::LocalClient(ClientCommand::Poll))
            .await
        {
            Ok(ResponsePayload::LocalClient(ClientReply::Prompt(prompt))) => prompt,
            _ => None,
        };
        let identity =
            |prompt: &Option<Box<Prompt>>| prompt.as_ref().map(|prompt| prompt.approval_id);
        if identity(&self.prompt) != identity(&prompt) {
            self.prompt = prompt;
            sink.emit(UiEvent::LocalPrompt(self.prompt.clone()));
        }
    }

    pub(super) async fn handle(
        &mut self,
        conn: &RpcConnection,
        sink: &Arc<dyn UiEventSink>,
        action: UiCommand,
    ) {
        match action {
            UiCommand::DecideLocalAction {
                approval_id,
                approved,
            } => {
                if self
                    .prompt
                    .as_ref()
                    .is_none_or(|prompt| prompt.approval_id != approval_id)
                {
                    return;
                }
                let Some(prompt) = self.prompt.take() else {
                    return;
                };
                let command = if approved {
                    ClientCommand::Begin { approval_id }
                } else {
                    ClientCommand::Decline { approval_id }
                };
                match conn.call(ClientMessage::LocalClient(command)).await {
                    Ok(ResponsePayload::LocalClient(ClientReply::Ok)) if approved => {
                        self.running = true;
                        sink.emit(UiEvent::RunLocalAction(prompt));
                    }
                    Ok(ResponsePayload::LocalClient(ClientReply::Ok)) => {}
                    _ => sink.emit(UiEvent::Toast {
                        message: "The local request is no longer available.".into(),
                        is_error: true,
                    }),
                }
            }
            UiCommand::FinishLocalAction {
                approval_id,
                outcome,
            } => {
                self.running = false;
                if !matches!(
                    conn.call(ClientMessage::LocalClient(ClientCommand::Finish {
                        approval_id,
                        outcome
                    }))
                    .await,
                    Ok(ResponsePayload::LocalClient(ClientReply::Ok))
                ) {
                    sink.emit(UiEvent::Toast {
                        message: "The daemon did not confirm the local action result.".into(),
                        is_error: true,
                    });
                }
            }
            _ => {}
        }
    }
}
