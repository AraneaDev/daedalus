use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use daedalus_proto::{ClientMessage, PaneId, RecentProject, ResponsePayload};
use tokio::sync::mpsc;
use tokio::task::{Id, JoinSet};
use tracing::warn;

use super::background_rpc::BackgroundRpc;
use super::lane_failure::{LaneFailure, reply, settle};
use super::rpc::RpcConnection;
use super::task_join::joined;
use super::{
    UiCommand, UiEvent, UiEventSink, WorkbenchOperation, agent_board, image_requests, inspection,
    local_client, recent_projects, repo_status_lane, session_init, terminal_reads, widget_lane,
};

/// Background lanes of one session. Commands routed here never reach `handle_command`.
///
/// Fields are declared in the reverse of the order they are started, so they drop in the
/// same order as the locals they replaced.
pub(super) struct Lanes<'a> {
    endpoint: &'a Path,
    auth_token: Option<&'a str>,
    sink: &'a Arc<dyn UiEventSink>,
    recent_session: Option<u64>,
    refresh_recents: Option<Option<u64>>,
    next_image: Option<image_requests::ImageRequest>,
    images: JoinSet<UiEvent>,
    worktrees: JoinSet<UiEvent>,
    destinations: JoinSet<UiEvent>,
    recents: JoinSet<Result<Vec<RecentProject>, String>>,
    action_feed: JoinSet<UiEvent>,
    agent_board: JoinSet<Option<UiEvent>>,
    /// Reply data for running worktree, action feed, agent board and image tasks, keyed by
    /// task id, so a panicked task still answers. Removed when the task finishes.
    pending_failures: HashMap<Id, LaneFailure>,
    inspections: inspection::Lane,
    terminal_reads: terminal_reads::Lane<'a>,
    widgets: widget_lane::WidgetLane<'a>,
    repo_status: repo_status_lane::RepoStatusLane<'a>,
    hydration: JoinSet<()>,
    local_client: Option<local_client::Lane>,
}

impl<'a> Lanes<'a> {
    pub(super) fn start(
        conn: &RpcConnection,
        sink: &'a Arc<dyn UiEventSink>,
        endpoint: &'a Path,
        auth_token: Option<&'a str>,
        worker_events: mpsc::Sender<UiEvent>,
        deferred: Vec<PaneId>,
    ) -> Self {
        let local_client = conn.supports("client.sessions.list").then(|| {
            local_client::Lane::start(
                endpoint,
                auth_token,
                conn.session_id,
                if conn.supports("notification.show") && conn.supports("feedback.draft") {
                    daedalus_proto::actions_v2::client_local::ClientCommand::PollInteractive
                } else if conn.supports("pane.view") {
                    daedalus_proto::actions_v2::client_local::ClientCommand::PollViewer
                } else {
                    daedalus_proto::actions_v2::client_local::ClientCommand::Poll
                },
                worker_events.clone(),
            )
        });
        let hydration = session_init::start_deferred_hydration(
            conn,
            worker_events,
            endpoint,
            auth_token,
            deferred,
        );
        let repo_status = repo_status_lane::RepoStatusLane::new(endpoint, auth_token, sink);
        let widgets = widget_lane::WidgetLane::new(endpoint, auth_token, sink);
        let terminal_reads = terminal_reads::Lane::new(endpoint, auth_token, sink, conn);
        // A queued startup read has no composer session. Explicit refreshes carry the dialog session.
        let refresh_recents = (conn.capabilities.recent_projects_supported
            || conn.supports("workspace.recent"))
        .then_some(None);
        Self {
            endpoint,
            auth_token,
            sink,
            recent_session: None,
            refresh_recents,
            next_image: None,
            images: JoinSet::new(),
            worktrees: JoinSet::new(),
            destinations: JoinSet::new(),
            recents: JoinSet::new(),
            action_feed: JoinSet::new(),
            agent_board: JoinSet::new(),
            pending_failures: HashMap::new(),
            inspections: inspection::Lane::default(),
            terminal_reads,
            widgets,
            repo_status,
            hydration,
            local_client,
        }
    }

    /// Starts a queued recent-projects read or image preview once its lane is idle.
    pub(super) fn start_queued(&mut self, conn: &RpcConnection) {
        if self.recents.is_empty()
            && let Some(session) = self.refresh_recents.take()
        {
            self.recent_session = session;
            let request = conn.prepare_background(ClientMessage::ListRecentProjects);
            recent_projects::request(&mut self.recents, self.endpoint, self.auth_token, request);
        }
        if self.images.is_empty()
            && let Some(request) = self.next_image.take()
        {
            let message = conn.prepare_background(ClientMessage::PreviewImage {
                workspace_id: request.workspace_id,
                path: request.path,
            });
            let task = image_requests::start(
                &mut self.images,
                self.endpoint,
                self.auth_token,
                message,
                request.pane_id,
                request.token,
            );
            self.pending_failures.insert(
                task,
                LaneFailure::Image {
                    pane_id: request.pane_id,
                    token: request.token,
                },
            );
        }
    }

    pub(super) fn has_jobs(&self) -> bool {
        !self.hydration.is_empty()
            || self.widgets.has_jobs()
            || self.terminal_reads.has_jobs()
            || self.inspections.has_jobs()
            || self.repo_status.has_job()
            || !self.agent_board.is_empty()
            || !self.action_feed.is_empty()
            || !self.worktrees.is_empty()
            || !self.destinations.is_empty()
            || !self.images.is_empty()
            || !self.recents.is_empty()
    }

    /// Waits for the next lane result and emits its event, in fixed lane priority.
    ///
    /// A panicked task is logged with the lane name and then emits its lane's usual error
    /// reply, except a widget poll and a recent-projects read, which report failure as before.
    /// A cancellation from `abort_all` is expected and stays silent.
    pub(super) async fn drain_completed(&mut self) {
        let sink = self.sink;
        tokio::select! {
            biased;
            Some(result) = self.hydration.join_next(), if !self.hydration.is_empty() => {
                joined("deferred hydration", result);
            }
            _ = self.widgets.join_next(), if self.widgets.has_jobs() => {}
            _ = self.terminal_reads.complete_next(), if self.terminal_reads.has_jobs() => {}
            result = self.inspections.complete(), if self.inspections.has_jobs() => {
                if let Some(event) = result {
                    sink.emit(event);
                }
            }
            _ = self.repo_status.join_next(), if self.repo_status.has_job() => {}
            Some(result) = self.agent_board.join_next_with_id(), if !self.agent_board.is_empty() => {
                let event = settle("agent board", result, &mut self.pending_failures)
                    .unwrap_or_else(|failure| failure.and_then(LaneFailure::event));
                if let Some(event) = event {
                    sink.emit(event);
                }
            }
            Some(result) = self.action_feed.join_next_with_id(), if !self.action_feed.is_empty() => {
                if let Some(event) = reply(settle("workbench activity", result, &mut self.pending_failures)) {
                    sink.emit(event);
                }
            }
            Some(result) = self.destinations.join_next_with_id(), if !self.destinations.is_empty() => {
                if let Some(event) = reply(settle("worktree preview", result, &mut self.pending_failures)) {
                    sink.emit(event);
                }
            }
            Some(result) = self.worktrees.join_next_with_id(), if !self.worktrees.is_empty() => {
                if let Some(event) = reply(settle("worktree discovery", result, &mut self.pending_failures)) {
                    sink.emit(event);
                }
            }
            Some(result) = self.images.join_next_with_id(), if !self.images.is_empty() => {
                if let Some(event) = reply(settle("image preview", result, &mut self.pending_failures)) {
                    sink.emit(event);
                }
            }
            Some(result) = self.recents.join_next(), if !self.recents.is_empty() => {
                let result = result.map_err(|error| error.to_string()).and_then(|result| result);
                if let Err(error) = &result {
                    warn!(%error, "listing recent projects failed");
                }
                if let Some(session) = self.recent_session.take() {
                    sink.emit(UiEvent::RecentProjectsFinished { session, result });
                } else if let Ok(projects) = result {
                    sink.emit(UiEvent::RecentProjectsLoaded(projects));
                }
            }
            else => {}
        }
    }

    /// Hands a command to its background lane. Returns `None` when a lane took it and
    /// `Some(cmd)` when it belongs to `handle_command`.
    pub(super) fn try_route(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        let cmd = self.route_terminal_read(conn, cmd)?;
        let cmd = self.route_inspection(conn, cmd)?;
        let cmd = self.route_local_action(cmd)?;
        let cmd = self.route_recent_projects(conn, cmd)?;
        let cmd = self.route_worktree_discovery(conn, cmd)?;
        let cmd = self.route_worktree_preview(cmd)?;
        let cmd = self.route_image_preview(conn, cmd)?;
        let cmd = self.route_action_feed(cmd)?;
        let cmd = self.route_agent_tail(conn, cmd)?;
        let cmd = self.route_agent_plan(conn, cmd)?;
        let cmd = self.route_agent_team(conn, cmd)?;
        let cmd = self.route_agent_board(conn, cmd)?;
        self.route_workbench(conn, cmd)
    }

    fn route_terminal_read(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        let Some(read) = terminal_reads::Read::prepare(&cmd, conn) else {
            return Some(cmd);
        };
        self.terminal_reads.enqueue(read);
        None
    }

    fn route_inspection(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        (!self
            .inspections
            .dispatch(&cmd, conn, self.endpoint, self.auth_token))
        .then_some(cmd)
    }

    fn route_local_action(&mut self, cmd: UiCommand) -> Option<UiCommand> {
        if !matches!(
            cmd,
            UiCommand::DecideLocalAction { .. } | UiCommand::FinishLocalAction { .. }
        ) {
            return Some(cmd);
        }
        if !self
            .local_client
            .as_ref()
            .is_some_and(|local| local.submit(cmd))
        {
            self.sink.emit(UiEvent::Toast {
                message: "The local approval connection is unavailable.".into(),
                is_error: true,
            });
        }
        None
    }

    fn route_recent_projects(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        let UiCommand::RefreshRecentProjects { session } = cmd else {
            return Some(cmd);
        };
        if conn.capabilities.recent_projects_supported || conn.supports("workspace.recent") {
            self.refresh_recents = Some(Some(session));
        } else {
            self.sink.emit(UiEvent::RecentProjectsFinished {
                session,
                result: Ok(Vec::new()),
            });
        }
        None
    }

    fn route_worktree_preview(&mut self, cmd: UiCommand) -> Option<UiCommand> {
        let UiCommand::PreviewWorktree {
            ticket,
            repo_dir,
            branch,
            parent,
            target,
        } = cmd
        else {
            return Some(cmd);
        };
        self.destinations.abort_all();
        let rpc = BackgroundRpc::new(self.endpoint, self.auth_token);
        let task = self.destinations.spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let message = match &target {
                Some(target) => ClientMessage::PreviewWorktreeV2 {
                    repo_dir,
                    branch,
                    target: target.clone(),
                },
                None => ClientMessage::PreviewWorktree {
                    repo_dir,
                    branch,
                    parent: parent.clone(),
                },
            };
            let result = rpc
                .read(
                    "worktree preview",
                    message,
                    Duration::from_secs(10),
                    move |reply| match (target, reply) {
                        (Some(target), ResponsePayload::WorktreePreviewV2(preview)) => {
                            Some(super::WorktreeReview::Target { target, preview })
                        }
                        (None, ResponsePayload::WorktreePreview(expected)) => {
                            Some(super::WorktreeReview::Destination(
                                daedalus_proto::WorktreeDestination { parent, expected },
                            ))
                        }
                        _ => None,
                    },
                    "Unexpected worktree location reply.",
                    "Worktree preview timed out. Edit the branch to retry.",
                )
                .await;
            UiEvent::WorktreePreview { ticket, result }
        });
        self.pending_failures
            .insert(task.id(), LaneFailure::WorktreePreview { ticket });
        None
    }

    fn route_worktree_discovery(
        &mut self,
        conn: &RpcConnection,
        cmd: UiCommand,
    ) -> Option<UiCommand> {
        let UiCommand::DiscoverWorktrees { session, repo_dir } = cmd else {
            return Some(cmd);
        };
        self.worktrees.abort_all();
        let request = conn.prepare_background(ClientMessage::DiscoverWorktrees { repo_dir });
        let read = BackgroundRpc::new(self.endpoint, self.auth_token).read(
            "worktree discovery",
            request,
            Duration::from_secs(10),
            |reply| match reply {
                ResponsePayload::Worktrees(worktrees) => Some(worktrees),
                _ => None,
            },
            "Unexpected reply when listing worktrees.",
            "Worktree discovery timed out.",
        );
        let task = self.worktrees.spawn(async move {
            let result = read.await;
            UiEvent::WorktreesDiscovered { session, result }
        });
        self.pending_failures
            .insert(task.id(), LaneFailure::Worktrees { session });
        None
    }

    fn route_image_preview(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        let UiCommand::PreviewImage {
            workspace_id,
            pane_id,
            token,
            path,
        } = cmd
        else {
            return Some(cmd);
        };
        if conn.capabilities.image_preview_supported || conn.supports("terminal.preview_image") {
            self.next_image = Some(image_requests::ImageRequest {
                workspace_id,
                pane_id,
                token,
                path,
            });
        } else {
            self.sink.emit(UiEvent::ImagePreview {
                pane_id,
                token,
                result: Err("This daemon does not support workspace image previews.".into()),
            });
        }
        None
    }

    fn route_action_feed(&mut self, cmd: UiCommand) -> Option<UiCommand> {
        let UiCommand::ReadActionEvents { token, after } = cmd else {
            return Some(cmd);
        };
        let read = BackgroundRpc::new(self.endpoint, self.auth_token).read(
            "workbench activity",
            ClientMessage::ReadActionEventsV2 { after },
            Duration::from_secs(5),
            |reply| match reply {
                ResponsePayload::ActionEventsV2(page) => Some(page),
                _ => None,
            },
            "Unexpected workbench activity reply.",
            "Workbench activity timed out.",
        );
        let task = self.action_feed.spawn(async move {
            let result = read.await;
            UiEvent::ActionFeedPage { token, result }
        });
        self.pending_failures
            .insert(task.id(), LaneFailure::ActionFeed { token });
        None
    }

    /// Reads an agent terminal's screen for the agent drawer: the snapshot's rows as text,
    /// each row's cells joined and its trailing blanks cut.
    fn route_agent_tail(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        let UiCommand::AgentTerminalTail {
            workspace_id,
            ticket,
            pane_id,
        } = cmd
        else {
            return Some(cmd);
        };
        let read = BackgroundRpc::new(self.endpoint, self.auth_token).read(
            "agent terminal",
            conn.prepare_background(ClientMessage::GetSnapshot { pane_id }),
            Duration::from_secs(5),
            |reply| match reply {
                ResponsePayload::Snapshot(snapshot) => Some(
                    snapshot
                        .rows_data
                        .into_iter()
                        .map(|row| {
                            let line: String =
                                row.cells.into_iter().map(|cell| cell.text).collect();
                            line.trim_end().to_owned()
                        })
                        .collect(),
                ),
                _ => None,
            },
            daedalus_proto::board_copy::UNEXPECTED_TERMINAL_REPLY,
            daedalus_proto::board_copy::TERMINAL_READ_TIMED_OUT,
        );
        let task = self.action_feed.spawn(async move {
            let result = read.await;
            UiEvent::AgentTerminalTail {
                workspace_id,
                ticket,
                result,
            }
        });
        self.pending_failures.insert(
            task.id(),
            LaneFailure::AgentTerminalTail {
                workspace_id,
                ticket,
            },
        );
        None
    }

    fn agent_transport<'c>(&self, conn: &'c RpcConnection) -> agent_board::Transport<'c>
    where
        'a: 'c,
    {
        agent_board::Transport {
            connection: conn,
            endpoint: self.endpoint,
            token: self.auth_token,
        }
    }

    fn route_agent_plan(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        let UiCommand::AgentPlan {
            ticket,
            request,
            scope,
        } = cmd
        else {
            return Some(cmd);
        };
        if let Some(operation) = self.agent_transport(conn).managed(ticket, request, scope) {
            let failure = operation.failure();
            let task = self.agent_board.spawn(operation.run());
            self.pending_failures.insert(task.id(), failure);
        }
        None
    }

    fn route_agent_team(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        if let UiCommand::PreviewCloseGroup { id, ticket } = cmd {
            let read = BackgroundRpc::new(self.endpoint, self.auth_token).read(
                "linked workspaces",
                ClientMessage::PreviewCloseGroup { id },
                Duration::from_secs(15),
                |reply| match reply {
                    ResponsePayload::CloseGroupPreview(preview) => Some(preview),
                    _ => None,
                },
                "Unexpected linked workspace reply.",
                "Checking linked workspaces timed out.",
            );
            let task = self.agent_board.spawn(async move {
                Some(UiEvent::CloseGroupPreview {
                    ticket,
                    result: read.await,
                })
            });
            self.pending_failures
                .insert(task.id(), LaneFailure::PreviewCloseGroup { ticket });
            return None;
        }
        if let UiCommand::CloseWorkspaceTeam {
            workspace_id,
            ticket,
        } = cmd
        {
            let operation = self.agent_transport(conn).close_team(workspace_id, ticket);
            let failure = operation.failure();
            let task = self.agent_board.spawn(operation.run());
            self.pending_failures.insert(task.id(), failure);
            return None;
        }
        let UiCommand::AgentTeam {
            workspace_id,
            ticket,
            request,
            scope,
        } = cmd
        else {
            return Some(cmd);
        };
        let operation = self
            .agent_transport(conn)
            .team(workspace_id, ticket, request, scope);
        let failure = operation.failure();
        let task = self.agent_board.spawn(operation.run());
        self.pending_failures.insert(task.id(), failure);
        None
    }

    fn route_agent_board(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        let UiCommand::AgentBoard {
            workspace_id,
            ticket,
            request,
            check,
            scope,
        } = cmd
        else {
            return Some(cmd);
        };
        let operation =
            self.agent_transport(conn)
                .standalone(workspace_id, ticket, request, check, scope);
        let failure = operation.failure();
        let sink = Arc::clone(self.sink);
        let task = self
            .agent_board
            .spawn(operation.run(move |event| sink.emit(event)));
        self.pending_failures.insert(task.id(), failure);
        None
    }

    fn route_workbench(&mut self, conn: &RpcConnection, cmd: UiCommand) -> Option<UiCommand> {
        let prepare = |request| match (&cmd, &request) {
            (
                UiCommand::Workbench {
                    operation: WorkbenchOperation::WidgetAction { revision, .. },
                    ..
                },
                ClientMessage::InvokeWidgetAction {
                    workspace_id,
                    widget,
                    action,
                },
            ) if conn.supports("widget.invoke") => {
                conn.action_message(daedalus_proto::actions_v2::ActionRequest::WidgetInvoke {
                    workspace_id: *workspace_id,
                    widget: widget.clone(),
                    revision: *revision,
                    action_id: action.clone(),
                })
            }
            _ => conn.prepare_background(request),
        };
        if (conn.capabilities.workbench_supported || conn.supports("settings.get"))
            && (self.repo_status.dispatch(&cmd, prepare) || self.widgets.dispatch(&cmd, prepare))
        {
            return None;
        }
        Some(cmd)
    }
}
