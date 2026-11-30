use daedalus_proto::agent_bus::{ApprovalMode, Board, Reply, Request};
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId};
use std::{path::Path, time::Duration};
use uuid::Uuid;

use super::{UiEvent, background_rpc};
use crate::agent_board::{Stage, WorkspaceScope, can_bind_pane, is_write, online, stage, task};

#[derive(Debug, Default, Clone, Copy)]
pub struct AgentBoardCheck {
    pub mode: Option<ApprovalMode>,
    pub reconnect: bool,
    pub offline_task: bool,
    pub cancel_stage: Option<Stage>,
}

fn validate(board: &Board, request: &Request, check: AgentBoardCheck) -> Result<(), &'static str> {
    let participant = |name: &str| board.participants.iter().find(|member| member.name == name);
    let orchestrator =
        |name: &str| board.orchestrator.as_deref() == Some(name) && online(board, name);
    let stale_task = "The task changed. Check the latest board before taking another action.";
    match request {
        Request::Join { name, pane } => {
            let same_name = participant(name);
            let returning_owner = check.reconnect.then_some(name.as_str());
            if !can_bind_pane(board, *pane, returning_owner)
                || if check.reconnect {
                    same_name.is_none_or(|member| member.online)
                } else {
                    same_name.is_some()
                }
            {
                return Err(
                    "Participant or terminal availability changed. Check Participants and try again.",
                );
            }
        }
        Request::SelectOrchestrator { name } if !online(board, name) => {
            return Err("Choose an online orchestrator.");
        }
        Request::Dispatch { from, to, .. } => {
            if check.mode.is_some_and(|mode| mode != board.mode) {
                return Err("The approval policy changed. Review the draft and submit again.");
            }
            if !orchestrator(from) || !online(board, to) {
                return Err("Choose an online recipient and check the current orchestrator.");
            }
        }
        Request::Approve { task } | Request::Reject { task }
            if !board.proposals.iter().any(|proposal| proposal.id == *task) =>
        {
            return Err(stale_task);
        }
        Request::Claim { name } if !online(board, name) => {
            return Err("The participant is offline. Reconnect before claiming.");
        }
        Request::Claim { name } if board.managed_busy.contains(name) => {
            return Err("This participant has a managed task to finish or recover.");
        }
        Request::Finish { name, task: id, .. }
            if !online(board, name)
                || !board
                    .tasks
                    .iter()
                    .any(|task| task.id == *id && task.to == *name && task.claimed) =>
        {
            return Err(stale_task);
        }
        Request::Cancel { from, task: id }
            if !orchestrator(from)
                || check
                    .cancel_stage
                    .is_some_and(|expected| stage(board, *id) != Some(expected))
                || task(board, *id)
                    .is_none_or(|task| check.offline_task && online(board, &task.to)) =>
        {
            return Err(stale_task);
        }
        Request::Leave { name }
            if participant(name).is_none()
                || board
                    .tasks
                    .iter()
                    .chain(&board.proposals)
                    .any(|task| task.to == *name) =>
        {
            return Err("Finish or cancel the participant’s assignments before removing them.");
        }
        Request::Send { from, to, .. } if !online(board, from) || participant(to).is_none() => {
            return Err("Check the sender and recipient in Participants.");
        }
        _ => {}
    }
    Ok(())
}

async fn read_reply(
    endpoint: &Path,
    token: Option<&str>,
    message: ClientMessage,
    current: impl FnOnce() -> bool,
) -> Result<Reply, String> {
    let operation = background_rpc::request_if(endpoint, token, "agent board", message, current);
    match tokio::time::timeout(Duration::from_secs(5), operation).await {
        Ok(Ok(ResponsePayload::AgentBus(reply))) => Ok(reply),
        Ok(Ok(_)) => Err("Unexpected Agent Board response.".into()),
        Ok(Err(error)) => Err(error),
        Err(_) => Err("Agent Board request timed out.".into()),
    }
}

async fn read_board(
    endpoint: &Path,
    token: Option<&str>,
    message: ClientMessage,
) -> Result<Board, String> {
    match read_reply(endpoint, token, message, || true).await? {
        Reply::Board(board) => Ok(board),
        _ => Err("Unexpected Agent Board snapshot.".into()),
    }
}

pub(super) struct Operation {
    pub endpoint: std::path::PathBuf,
    pub token: Option<String>,
    pub workspace_id: WorkspaceId,
    pub ticket: Uuid,
    pub request: Request,
    pub action: Option<ClientMessage>,
    pub board: ClientMessage,
    pub check: AgentBoardCheck,
    pub scope: WorkspaceScope,
}

impl Operation {
    pub(super) async fn run(self, detail: impl FnOnce(UiEvent)) -> Option<UiEvent> {
        if !self.scope.is_current() {
            return None;
        }
        let result_event = |result| UiEvent::AgentBoard {
            workspace_id: self.workspace_id,
            ticket: self.ticket,
            result: Box::new(result),
        };
        let endpoint = &self.endpoint;
        let token = self.token.as_deref();
        if let Some(action) = self.action {
            if is_write(&self.request) {
                match read_board(endpoint, token, self.board.clone()).await {
                    Ok(board) => {
                        if let Err(message) = validate(&board, &self.request, self.check) {
                            return Some(result_event(Err(message.into())));
                        }
                    }
                    Err(error) => {
                        return Some(result_event(Err(format!(
                            "Could not check the latest board. {error}"
                        ))));
                    }
                }
            }
            if !self.scope.is_current() {
                return None;
            }
            match read_reply(endpoint, token, action, || self.scope.is_current()).await {
                Ok(reply) => detail(UiEvent::AgentBoardDetail {
                    workspace_id: self.workspace_id,
                    ticket: self.ticket,
                    reply: Box::new(reply),
                }),
                Err(error) => {
                    return Some(result_event(Err(if is_write(&self.request) {
                        format!(
                            "The operation was not confirmed. Check the Agent Board before trying again. {error}"
                        )
                    } else {
                        error
                    })));
                }
            }
        }
        if !self.scope.is_current() {
            return None;
        }
        let snapshot = read_board(endpoint, token, self.board).await;
        Some(result_event(snapshot))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::agent_bus::Task;
    use daedalus_proto::transport::IpcListener;
    use daedalus_proto::{Request as Frame, ServerMessage, read_frame, write_frame};

    #[test]
    fn claim_preflight_rejects_a_new_managed_blocker() {
        use daedalus_proto::{PaneId, agent_bus::Participant};

        let mut board = Board {
            participants: vec![Participant {
                name: "worker".into(),
                pane: PaneId::new(),
                online: true,
            }],
            managed_busy: vec!["worker".into()],
            ..Board::default()
        };
        let claim = Request::Claim {
            name: "worker".into(),
        };
        assert!(validate(&board, &claim, AgentBoardCheck::default()).is_err());
        board.managed_busy.clear();
        assert!(validate(&board, &claim, AgentBoardCheck::default()).is_ok());
    }
    #[test]
    fn goal_registration_preflight_rejects_existing_offline_bindings() {
        use daedalus_proto::{PaneId, agent_bus::Participant};

        let bound = PaneId::new();
        let open = PaneId::new();
        let board = Board {
            participants: vec![
                Participant {
                    name: "retained".into(),
                    pane: bound,
                    online: false,
                },
                Participant {
                    name: "other".into(),
                    pane: PaneId::new(),
                    online: false,
                },
            ],
            ..Default::default()
        };
        let join = |name: &str, pane| Request::Join {
            name: name.into(),
            pane,
        };
        let register = AgentBoardCheck::default();
        let reconnect = AgentBoardCheck {
            reconnect: true,
            ..register
        };
        assert!(validate(&board, &join("new", bound), register).is_err());
        assert!(validate(&board, &join("new", open), register).is_ok());
        assert!(validate(&board, &join("other", bound), reconnect).is_err());
        assert!(validate(&board, &join("retained", bound), reconnect).is_ok());
        assert!(validate(&board, &join("retained", open), reconnect).is_ok());
    }

    #[tokio::test]
    async fn retiring_a_workspace_during_preflight_skips_the_write() {
        let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
            .await
            .unwrap();
        let endpoint = listener.local_endpoint();
        let workspace_id = WorkspaceId::new();
        let mut state = crate::state::AppState::default();
        state.active_workspace_id = Some(workspace_id);
        let scope = state.agent_board.scope.clone();
        let task = Task {
            id: Uuid::new_v4(),
            from: "lead".into(),
            to: "builder".into(),
            goal: "Test".into(),
            done_when: "Passed".into(),
            artifacts: vec![],
            claimed: false,
        };
        let request = Request::Approve { task: task.id };
        let operation = tokio::spawn(
            Operation {
                endpoint,
                token: None,
                workspace_id,
                ticket: Uuid::new_v4(),
                action: Some(ClientMessage::AgentBus {
                    workspace_id,
                    request: request.clone(),
                }),
                board: ClientMessage::AgentBus {
                    workspace_id,
                    request: Request::Board,
                },
                request,
                check: AgentBoardCheck::default(),
                scope,
            }
            .run(|_| panic!("retired preflight must not emit a write reply")),
        );

        let mut peer = listener.accept().await.unwrap();
        let preflight = read_frame::<_, Frame>(&mut peer).await.unwrap().unwrap();
        assert!(matches!(
            preflight.payload,
            ClientMessage::AgentBus {
                request: Request::Board,
                ..
            }
        ));
        state.select_workspace(WorkspaceId::new());
        write_frame(
            &mut peer,
            &ServerMessage::Response {
                id: preflight.id,
                result: Ok(ResponsePayload::AgentBus(Reply::Board(Board {
                    proposals: vec![task],
                    ..Default::default()
                }))),
            },
        )
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(1), operation)
                .await
                .unwrap()
                .unwrap()
                .is_none()
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(25), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_valid_write_reply_is_delivered_while_refresh_is_still_pending() {
        let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
            .await
            .unwrap();
        let endpoint = listener.local_endpoint();
        let workspace_id = WorkspaceId::new();
        let ticket = Uuid::new_v4();
        let request = Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        };
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let operation = tokio::spawn(
            Operation {
                endpoint,
                token: None,
                workspace_id,
                ticket,
                action: Some(ClientMessage::AgentBus {
                    workspace_id,
                    request: request.clone(),
                }),
                board: ClientMessage::AgentBus {
                    workspace_id,
                    request: Request::Board,
                },
                request,
                check: AgentBoardCheck::default(),
                scope: WorkspaceScope::default(),
            }
            .run(move |event| {
                send.send(event).unwrap();
            }),
        );

        let mut preflight = listener.accept().await.unwrap();
        let frame = read_frame::<_, Frame>(&mut preflight)
            .await
            .unwrap()
            .unwrap();
        write_frame(
            &mut preflight,
            &ServerMessage::Response {
                id: frame.id,
                result: Ok(ResponsePayload::AgentBus(Reply::Board(Board::default()))),
            },
        )
        .await
        .unwrap();
        let mut mutation = listener.accept().await.unwrap();
        let frame = read_frame::<_, Frame>(&mut mutation)
            .await
            .unwrap()
            .unwrap();
        write_frame(
            &mut mutation,
            &ServerMessage::Response {
                id: frame.id,
                result: Ok(ResponsePayload::AgentBus(Reply::Updated { sequence: 8 })),
            },
        )
        .await
        .unwrap();

        let mut refresh = listener.accept().await.unwrap();
        let _ = read_frame::<_, Frame>(&mut refresh).await.unwrap().unwrap();
        assert!(
            matches!(receive.try_recv().unwrap(), UiEvent::AgentBoardDetail {
            workspace_id: id, ticket: response_ticket, reply,
        } if id == workspace_id && response_ticket == ticket && matches!(*reply, Reply::Updated { sequence: 8 }))
        );
        drop(refresh);
        assert!(
            matches!(operation.await.unwrap(), Some(UiEvent::AgentBoard { result, .. }) if result.is_err())
        );
    }
}
