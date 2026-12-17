use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::agent_bus::{ApprovalMode, Board, PERSON, Reply, Request, TEAM, TaskStage};
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId, agent_team};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

use super::{
    UiEvent, background_rpc, background_rpc::BackgroundRpc, lane_failure::LaneFailure,
    rpc::RpcConnection, typed_actions,
};
use crate::ui_commands::WorkspaceScope;

#[derive(Debug, Default, Clone, Copy)]
pub struct AgentBoardCheck {
    /// Last retained event already loaded by the cross-workspace inbox.
    pub inbox_after: Option<u64>,
    pub mode: Option<ApprovalMode>,
    pub reconnect: bool,
    pub offline_task: bool,
    pub cancel_stage: Option<TaskStage>,
}

pub(super) struct Transport<'a> {
    pub connection: &'a RpcConnection,
    pub endpoint: &'a Path,
    pub token: Option<&'a str>,
}

impl Transport<'_> {
    pub(super) fn standalone(
        &self,
        workspace_id: WorkspaceId,
        ticket: Uuid,
        request: Request,
        check: AgentBoardCheck,
        scope: WorkspaceScope,
    ) -> Operation {
        let action = (request != Request::Board).then(|| {
            let expected_mode = check
                .mode
                .filter(|_| self.connection.supports("agent.dispatch_checked"));
            let action = typed_actions::agent_action(workspace_id, request.clone(), expected_mode);
            if self.connection.supports(action.id()) {
                self.connection.action_message_with_id(action, Some(ticket))
            } else {
                ClientMessage::AgentBus {
                    workspace_id,
                    request: request.clone(),
                }
            }
        });
        let board = self.connection.prepare_background(ClientMessage::AgentBus {
            workspace_id,
            request: Request::Board,
        });
        Operation {
            endpoint: self.endpoint.to_owned(),
            token: self.token.map(str::to_owned),
            workspace_id,
            ticket,
            request,
            action,
            board,
            check,
            scope,
        }
    }

    pub(super) fn managed(
        &self,
        ticket: Uuid,
        request: ActionRequest,
        scope: WorkspaceScope,
    ) -> Option<ManagedOperation> {
        let workspace_id = match &request {
            ActionRequest::AgentPlanGet { workspace_id }
            | ActionRequest::AgentPlanApply { workspace_id, .. } => *workspace_id,
            _ => return None,
        };
        Some(ManagedOperation {
            workspace_id,
            ticket,
            supported: self.connection.supports(request.id()),
            request: self
                .connection
                .action_message_with_id(request, Some(ticket)),
            endpoint: self.endpoint.to_owned(),
            token: self.token.map(str::to_owned),
            scope,
        })
    }
}

impl Transport<'_> {
    pub(super) fn team(
        &self,
        workspace_id: WorkspaceId,
        ticket: Uuid,
        request: ActionRequest,
        scope: WorkspaceScope,
    ) -> TeamOperation {
        TeamOperation {
            workspace_id,
            ticket,
            mutates: request.mutates(),
            request: self
                .connection
                .action_message_with_id(request, Some(ticket)),
            endpoint: self.endpoint.to_owned(),
            token: self.token.map(str::to_owned),
            scope,
        }
    }
}

impl Transport<'_> {
    /// The close dialog's read of the workspace being closed: its board, for whether a team
    /// runs, and its team worktrees.
    pub(super) fn close_team(&self, workspace_id: WorkspaceId, ticket: Uuid) -> CloseTeamOperation {
        CloseTeamOperation {
            workspace_id,
            ticket,
            board: self.connection.prepare_background(ClientMessage::AgentBus {
                workspace_id,
                request: Request::Board,
            }),
            worktrees: self.connection.action_message_with_id(
                ActionRequest::TeamWorktrees { workspace_id },
                Some(ticket),
            ),
            endpoint: self.endpoint.to_owned(),
            token: self.token.map(str::to_owned),
        }
    }
}

pub(super) struct CloseTeamOperation {
    workspace_id: WorkspaceId,
    ticket: Uuid,
    board: ClientMessage,
    worktrees: ClientMessage,
    endpoint: PathBuf,
    token: Option<String>,
}

impl CloseTeamOperation {
    pub(super) fn failure(&self) -> LaneFailure {
        LaneFailure::CloseWorkspaceTeam {
            workspace_id: self.workspace_id,
            ticket: self.ticket,
        }
    }

    pub(super) async fn run(self) -> Option<UiEvent> {
        let token = self.token.as_deref();
        let team_running = read_board(&self.endpoint, token, self.board)
            .await
            .ok()
            .map(|board| board.team.is_some());
        let read = async {
            match background_rpc::request_if(
                &self.endpoint,
                token,
                "agent teams",
                self.worktrees,
                || true,
            )
            .await?
            {
                ResponsePayload::AgentTeam(agent_team::Reply::Worktrees { worktrees }) => {
                    Ok(worktrees)
                }
                _ => Err(agent_team::TEAM_ACTION_UNEXPECTED_REPLY.into()),
            }
        };
        let worktrees = tokio::time::timeout(Duration::from_secs(10), read)
            .await
            .unwrap_or_else(|_| Err(agent_team::TEAM_ACTION_TIMED_OUT.into()));
        Some(UiEvent::CloseWorkspaceTeam {
            workspace_id: self.workspace_id,
            ticket: self.ticket,
            team_running,
            worktrees: Box::new(worktrees),
        })
    }
}

/// A team action, modelled on `ManagedOperation`: one typed request whose reply is a team
/// reply. Starting agents opens terminals and may create worktrees, so it gets longer.
pub(super) struct TeamOperation {
    workspace_id: WorkspaceId,
    ticket: Uuid,
    mutates: bool,
    request: ClientMessage,
    endpoint: PathBuf,
    token: Option<String>,
    scope: WorkspaceScope,
}

impl TeamOperation {
    pub(super) fn failure(&self) -> LaneFailure {
        LaneFailure::AgentTeam {
            workspace_id: self.workspace_id,
            ticket: self.ticket,
        }
    }

    pub(super) async fn run(self) -> Option<UiEvent> {
        let budget = Duration::from_secs(if self.mutates { 60 } else { 10 });
        let operation = async {
            match background_rpc::request_if(
                &self.endpoint,
                self.token.as_deref(),
                "agent teams",
                self.request,
                || self.scope.is_current(),
            )
            .await?
            {
                ResponsePayload::AgentTeam(reply) => Ok(reply),
                _ => Err(agent_team::TEAM_ACTION_UNEXPECTED_REPLY.into()),
            }
        };
        let result = tokio::time::timeout(budget, operation)
            .await
            .unwrap_or_else(|_| Err(agent_team::TEAM_ACTION_TIMED_OUT.into()));
        Some(UiEvent::AgentTeam {
            workspace_id: self.workspace_id,
            ticket: self.ticket,
            result: Box::new(result),
        })
    }
}

pub(super) struct ManagedOperation {
    workspace_id: WorkspaceId,
    ticket: Uuid,
    supported: bool,
    request: ClientMessage,
    endpoint: PathBuf,
    token: Option<String>,
    scope: WorkspaceScope,
}

impl ManagedOperation {
    /// The reply data needed if the task running this operation panics.
    pub(super) fn failure(&self) -> LaneFailure {
        LaneFailure::AgentPlan {
            workspace_id: self.workspace_id,
            ticket: self.ticket,
        }
    }

    pub(super) async fn run(self) -> Option<UiEvent> {
        let operation = async {
            if !self.supported {
                return Err("Update the daemon to manage agent plans.".into());
            }
            match background_rpc::request_if(
                &self.endpoint,
                self.token.as_deref(),
                "agent plans",
                self.request,
                || self.scope.is_current(),
            )
            .await?
            {
                ResponsePayload::AgentPlan(reply) => Ok(reply.board),
                _ => Err("Unexpected agent plan reply.".into()),
            }
        };
        let result = tokio::time::timeout(Duration::from_secs(5), operation)
            .await
            .unwrap_or_else(|_| {
                Err("Agent plan request timed out. Refreshing workspace plans.".into())
            });
        Some(UiEvent::AgentPlan {
            workspace_id: self.workspace_id,
            ticket: self.ticket,
            result: Box::new(result),
        })
    }
}

fn validate(board: &Board, request: &Request, check: AgentBoardCheck) -> Result<(), &'static str> {
    let participant = |name: &str| board.participants.iter().find(|member| member.name == name);
    let orchestrator =
        |name: &str| board.orchestrator.as_deref() == Some(name) && board.participant_online(name);
    let stale_task = "The task changed. Check the latest board before taking another action.";
    match request {
        Request::Join { name, pane, .. } => {
            let same_name = participant(name);
            let returning_owner = check.reconnect.then_some(name.as_str());
            if !board.can_bind_pane(*pane, returning_owner)
                || if check.reconnect {
                    same_name.is_none_or(|member| member.online)
                } else {
                    same_name.is_some()
                }
            {
                return Err(daedalus_proto::board_copy::AVAILABILITY_CHANGED);
            }
        }
        Request::SelectOrchestrator { name } if !board.participant_online(name) => {
            return Err("Choose an online orchestrator.");
        }
        Request::Dispatch { from, to, .. } => {
            if check.mode.is_some_and(|mode| mode != board.mode) {
                return Err("The approval policy changed. Review the draft and submit again.");
            }
            if !orchestrator(from) || !board.participant_online(to) {
                return Err("Choose an online recipient and check the current orchestrator.");
            }
        }
        Request::SetApprovalMode { .. } if check.mode.is_some_and(|mode| mode != board.mode) => {
            return Err("The approval policy changed. Review the current policy before saving.");
        }
        Request::Approve { task } | Request::Reject { task }
            if !board.proposals.iter().any(|proposal| proposal.id == *task) =>
        {
            return Err(stale_task);
        }
        Request::Claim { name } if !board.participant_online(name) => {
            return Err(daedalus_proto::board_copy::CLAIM_OFFLINE);
        }
        Request::Claim { name } if board.managed_busy.contains(name) => {
            return Err(daedalus_proto::board_copy::CLAIM_MANAGED_BUSY);
        }
        Request::Finish { name, task: id, .. }
            if !board.participant_online(name)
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
                    .is_some_and(|expected| board.stage(*id) != Some(expected))
                || board.task(*id).is_none_or(|task| {
                    check.offline_task && board.participant_online(&task.to)
                }) =>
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
            return Err(daedalus_proto::board_copy::REMOVE_BLOCKED_BY_TASKS);
        }
        // The person sends from outside the board; an agent sender must be online. A
        // message to the team needs no participant of that name.
        Request::Send { from, to, .. }
            if from != PERSON && !board.participant_online(from)
                || to != TEAM && participant(to).is_none() =>
        {
            return Err("Check the sender and recipient in Team.");
        }
        _ => {}
    }
    Ok(())
}

async fn read_reply(
    endpoint: &Path,
    token: Option<&str>,
    message: ClientMessage,
    current: impl FnOnce() -> bool + Send,
) -> Result<Reply, String> {
    BackgroundRpc::new(endpoint, token)
        .read_if(
            "agent board",
            message,
            Duration::from_secs(5),
            |response| match response {
                ResponsePayload::AgentBus(reply) => Some(reply),
                _ => None,
            },
            "Unexpected Agent Board response.",
            "Agent Board request timed out.",
            current,
        )
        .await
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
    endpoint: PathBuf,
    token: Option<String>,
    workspace_id: WorkspaceId,
    ticket: Uuid,
    request: Request,
    action: Option<ClientMessage>,
    board: ClientMessage,
    check: AgentBoardCheck,
    scope: WorkspaceScope,
}

impl Operation {
    /// The Board contains a tail of its history. Fill only a gap before
    /// that tail, using the same read-only transport and retention as the Board.
    async fn read_inbox_history(&self, mut after: u64) -> Result<Board, String> {
        let mut board =
            read_board(&self.endpoint, self.token.as_deref(), self.board.clone()).await?;
        let Some(first) = board.recent.first().map(|event| event.sequence) else {
            return Ok(board);
        };
        let mut older = vec![];
        while after.saturating_add(1) < first && older.len() < 512 {
            let workspace_id = self.workspace_id;
            let message = match self.board.clone() {
                ClientMessage::ExecuteActionV2(mut call) => {
                    call.request = ActionRequest::AgentTimeline {
                        workspace_id,
                        after,
                    };
                    ClientMessage::ExecuteActionV2(call)
                }
                _ => ClientMessage::AgentBus {
                    workspace_id,
                    request: Request::Timeline { after },
                },
            };
            let Reply::Timeline { page } =
                read_reply(&self.endpoint, self.token.as_deref(), message, || {
                    self.scope.is_current()
                })
                .await?
            else {
                return Err("Unexpected timeline response".into());
            };
            if page.cursor <= after || page.events.is_empty() {
                break;
            }
            after = page.cursor;
            older.extend(
                page.events
                    .into_iter()
                    .filter(|event| event.sequence < first),
            );
        }
        older.append(&mut board.recent);
        board.recent = older;
        Ok(board)
    }

    /// The reply data needed if the task running this operation panics.
    pub(super) fn failure(&self) -> LaneFailure {
        LaneFailure::AgentBoard {
            workspace_id: self.workspace_id,
            ticket: self.ticket,
            scope: self.scope.clone(),
        }
    }

    pub(super) async fn run(mut self, detail: impl FnOnce(UiEvent)) -> Option<UiEvent> {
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
        if let Some(action) = self.action.take() {
            if self.request.is_write() {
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
                Ok(reply) => {
                    if self.request == Request::List && !matches!(reply, Reply::Members { .. }) {
                        return Some(result_event(Err(
                            daedalus_proto::board_copy::UNEXPECTED_AGENT_LIST.into(),
                        )));
                    }
                    detail(UiEvent::AgentBoardDetail {
                        workspace_id: self.workspace_id,
                        ticket: self.ticket,
                        reply: Box::new(reply),
                    });
                    if self.request == Request::List {
                        return None;
                    }
                }
                Err(error) => {
                    return Some(result_event(Err(if self.request.is_write() {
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
        let snapshot = match self.check.inbox_after {
            Some(after) => self.read_inbox_history(after).await,
            None => read_board(endpoint, token, self.board).await,
        };
        Some(result_event(snapshot))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{NoopSink, ipc_pair};
    use super::*;
    use daedalus_proto::agent_bus::Task;
    use daedalus_proto::transport::IpcListener;
    use daedalus_proto::{Request as Frame, ServerMessage, read_frame, write_frame};

    #[tokio::test]
    async fn standalone_dispatch_uses_the_best_advertised_transport() {
        let (stream, _peer) = ipc_pair().await;
        let mut connection = RpcConnection::new(stream, std::sync::Arc::new(NoopSink));
        let workspace_id = WorkspaceId::new();
        let ticket = Uuid::new_v4();
        let request = Request::Dispatch {
            from: "lead".into(),
            to: "worker".into(),
            goal: "build it".into(),
            done_when: "checked".into(),
            artifacts: vec![],
        };
        for supported in [Some("agent.dispatch_checked"), Some("agent.dispatch"), None] {
            connection.capabilities.action_v2_ids =
                supported.into_iter().map(str::to_owned).collect();
            let operation = Transport {
                connection: &connection,
                endpoint: Path::new("unused"),
                token: None,
            }
            .standalone(
                workspace_id,
                ticket,
                request.clone(),
                AgentBoardCheck {
                    mode: Some(ApprovalMode::RequireApproval),
                    ..Default::default()
                },
                WorkspaceScope::default(),
            );
            if let Some(id) = supported {
                let Some(ClientMessage::ExecuteActionV2(action)) = operation.action else {
                    panic!("expected the advertised v2 action");
                };
                assert_eq!(action.request.id(), id);
                assert_eq!(action.request_id, Some(ticket));
                assert_eq!(action.session_id, Some(connection.session_id));
            } else {
                assert_eq!(
                    operation.action,
                    Some(ClientMessage::AgentBus {
                        workspace_id,
                        request: request.clone(),
                    })
                );
            }
            assert_eq!(
                operation.board,
                ClientMessage::AgentBus {
                    workspace_id,
                    request: Request::Board,
                }
            );
        }
        connection.close().await;
    }

    #[test]
    fn approval_policy_preflight_requires_the_reviewed_mode() {
        let mode = ApprovalMode::AutoStart;
        let request = Request::SetApprovalMode { mode };
        let check = AgentBoardCheck {
            mode: Some(ApprovalMode::RequireApproval),
            ..AgentBoardCheck::default()
        };
        assert_eq!(validate(&Board::default(), &request, check), Ok(()));
        assert_eq!(
            validate(
                &Board {
                    mode,
                    ..Board::default()
                },
                &request,
                check
            ),
            Err("The approval policy changed. Review the current policy before saving.")
        );
    }

    #[test]
    fn the_person_may_message_the_team_but_not_an_unknown_agent() {
        let send = |to: &str| Request::Send {
            from: PERSON.into(),
            to: to.into(),
            text: "Ship it".into(),
        };
        let check = AgentBoardCheck::default();
        assert_eq!(validate(&Board::default(), &send(TEAM), check), Ok(()));
        assert_eq!(
            validate(&Board::default(), &send("builder"), check),
            Err("Check the sender and recipient in Team.")
        );
    }

    #[test]
    fn claim_preflight_rejects_a_new_managed_blocker() {
        use daedalus_proto::{PaneId, agent_bus::Participant};

        let mut board = Board {
            participants: vec![Participant {
                name: "worker".into(),
                pane: PaneId::new(),
                online: true,
                client: None,
                model: None,
                nudges: true,
                last_output_at: None,
                role: None,
                auto_approve: false,
                branch: None,
                agent_state: None,
                last_line: None,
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
                    client: None,
                    model: None,
                    nudges: true,
                    last_output_at: None,
                    role: None,
                    auto_approve: false,
                    branch: None,
                    agent_state: None,
                    last_line: None,
                },
                Participant {
                    name: "other".into(),
                    pane: PaneId::new(),
                    online: false,
                    client: None,
                    model: None,
                    nudges: true,
                    last_output_at: None,
                    role: None,
                    auto_approve: false,
                    branch: None,
                    agent_state: None,
                    last_line: None,
                },
            ],
            ..Default::default()
        };
        let join = |name: &str, pane| Request::Join {
            name: name.into(),
            pane,
            model: None,
            client: None,
            deliver_brief: false,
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
            claimed_at_ms: None,
            created_at_ms: 0,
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
    async fn participant_roster_reply_does_not_require_a_board_read() {
        let mut listener = IpcListener::bind(Path::new("tcp://127.0.0.1:0"))
            .await
            .unwrap();
        let workspace_id = WorkspaceId::new();
        let ticket = Uuid::new_v4();
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let operation = tokio::spawn(
            Operation {
                endpoint: listener.local_endpoint(),
                token: None,
                workspace_id,
                ticket,
                request: Request::List,
                action: Some(ClientMessage::AgentBus {
                    workspace_id,
                    request: Request::List,
                }),
                board: ClientMessage::AgentBus {
                    workspace_id,
                    request: Request::Board,
                },
                check: AgentBoardCheck::default(),
                scope: WorkspaceScope::default(),
            }
            .run(move |event| send.send(event).unwrap()),
        );
        let mut peer = listener.accept().await.unwrap();
        let frame = read_frame::<_, Frame>(&mut peer).await.unwrap().unwrap();
        assert!(matches!(
            frame.payload,
            ClientMessage::AgentBus {
                request: Request::List,
                ..
            }
        ));
        let members = Reply::Members {
            orchestrator: None,
            participants: Vec::new(),
        };
        write_frame(
            &mut peer,
            &ServerMessage::Response {
                id: frame.id,
                result: Ok(ResponsePayload::AgentBus(members.clone())),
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
        assert!(matches!(
            receive.recv().await,
            Some(UiEvent::AgentBoardDetail { ticket: returned, reply, .. })
                if returned == ticket && *reply == members
        ));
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
                result: Ok(ResponsePayload::AgentBus(Reply::Updated {
                    sequence: 8,
                    joined_as: None,
                    brief: None,
                })),
            },
        )
        .await
        .unwrap();

        let mut refresh = listener.accept().await.unwrap();
        let _ = read_frame::<_, Frame>(&mut refresh).await.unwrap().unwrap();
        assert!(
            matches!(receive.try_recv().unwrap(), UiEvent::AgentBoardDetail {
            workspace_id: id, ticket: response_ticket, reply,
        } if id == workspace_id && response_ticket == ticket && matches!(*reply, Reply::Updated { sequence: 8, .. }))
        );
        drop(refresh);
        assert!(
            matches!(operation.await.unwrap(), Some(UiEvent::AgentBoard { result, .. }) if result.is_err())
        );
    }
}
