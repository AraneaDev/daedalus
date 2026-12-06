use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use daedalus_proto::{ClientMessage, PaneId, RecentProject, ResponsePayload};
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinSet};
use tracing::warn;

use super::rpc::RpcConnection;
use super::{
    UiCommand, UiEvent, UiEventSink, WorkbenchOperation, agent_board, background_rpc,
    image_requests, inspection, local_client, recent_projects, repo_status_lane, session_init,
    terminal_reads, widget_lane,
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
    recents: JoinSet<Result<Vec<RecentProject>, String>>,
    action_feed: JoinSet<UiEvent>,
    agent_board: JoinSet<Option<UiEvent>>,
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
            local_client::Lane::start(endpoint, auth_token, conn.session_id, worker_events.clone())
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
            recents: JoinSet::new(),
            action_feed: JoinSet::new(),
            agent_board: JoinSet::new(),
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
            image_requests::start(
                &mut self.images,
                self.endpoint,
                self.auth_token,
                message,
                request.pane_id,
                request.token,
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
            || !self.images.is_empty()
            || !self.recents.is_empty()
    }

    /// Waits for the next lane result and emits its event, in fixed lane priority.
    ///
    /// Returns without emitting when a lane task failed to join. A panic is logged with
    /// the lane name; a cancellation from `abort_all` is expected and stays silent.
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
            Some(result) = self.agent_board.join_next(), if !self.agent_board.is_empty() => {
                if let Some(Some(event)) = joined("agent board", result) {
                    sink.emit(event);
                }
            }
            Some(result) = self.action_feed.join_next(), if !self.action_feed.is_empty() => {
                if let Some(event) = joined("workbench activity", result) {
                    sink.emit(event);
                }
            }
            Some(result) = self.worktrees.join_next(), if !self.worktrees.is_empty() => {
                if let Some(event) = joined("worktree discovery", result) {
                    sink.emit(event);
                }
            }
            Some(result) = self.images.join_next(), if !self.images.is_empty() => {
                match result {
                    Ok(event) => sink.emit(event),
                    Err(error) => warn!(%error, "image preview task failed"),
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
        let endpoint = self.endpoint;
        let auth_token = self.auth_token;
        let sink = self.sink;
        if let Some(read) = terminal_reads::Read::prepare(&cmd, conn) {
            self.terminal_reads.enqueue(read);
            return None;
        }
        if self.inspections.dispatch(&cmd, conn, endpoint, auth_token) {
            return None;
        }
        if matches!(
            cmd,
            UiCommand::DecideLocalAction { .. } | UiCommand::FinishLocalAction { .. }
        ) {
            if !self
                .local_client
                .as_ref()
                .is_some_and(|local| local.submit(cmd))
            {
                sink.emit(UiEvent::Toast {
                    message: "The local approval connection is unavailable.".into(),
                    is_error: true,
                });
            }
            return None;
        }
        if let UiCommand::RefreshRecentProjects { session } = cmd {
            if conn.capabilities.recent_projects_supported || conn.supports("workspace.recent") {
                self.refresh_recents = Some(Some(session));
            } else {
                sink.emit(UiEvent::RecentProjectsFinished {
                    session,
                    result: Ok(Vec::new()),
                });
            }
            return None;
        }
        if let UiCommand::DiscoverWorktrees { session, repo_dir } = cmd {
            self.worktrees.abort_all();
            let request = conn.prepare_background(ClientMessage::DiscoverWorktrees { repo_dir });
            let endpoint = endpoint.to_owned();
            let auth_token = auth_token.map(str::to_owned);
            self.worktrees.spawn(async move {
                let operation = background_rpc::request(
                    &endpoint,
                    auth_token.as_deref(),
                    "worktree discovery",
                    request,
                );
                let result = match tokio::time::timeout(Duration::from_secs(10), operation).await {
                    Ok(Ok(ResponsePayload::Worktrees(worktrees))) => Ok(worktrees),
                    Ok(Ok(_)) => Err("Unexpected reply when listing worktrees.".into()),
                    Ok(Err(error)) => Err(error),
                    Err(_) => Err("Worktree discovery timed out.".into()),
                };
                UiEvent::WorktreesDiscovered { session, result }
            });
            return None;
        }
        if let UiCommand::PreviewImage {
            workspace_id,
            pane_id,
            token,
            path,
        } = cmd
        {
            if conn.capabilities.image_preview_supported || conn.supports("terminal.preview_image")
            {
                self.next_image = Some(image_requests::ImageRequest {
                    workspace_id,
                    pane_id,
                    token,
                    path,
                });
            } else {
                sink.emit(UiEvent::ImagePreview {
                    pane_id,
                    token,
                    result: Err("This daemon does not support workspace image previews.".into()),
                });
            }
            return None;
        }
        if let UiCommand::ReadActionEvents { token, after } = cmd {
            let endpoint = endpoint.to_owned();
            let auth_token = auth_token.map(str::to_owned);
            self.action_feed.spawn(async move {
                let operation = background_rpc::request(
                    &endpoint,
                    auth_token.as_deref(),
                    "workbench activity",
                    ClientMessage::ReadActionEventsV2 { after },
                );
                let result = match tokio::time::timeout(Duration::from_secs(5), operation).await {
                    Ok(Ok(ResponsePayload::ActionEventsV2(page))) => Ok(page),
                    Ok(Ok(_)) => Err("Unexpected workbench activity reply.".into()),
                    Ok(Err(error)) => Err(error),
                    Err(_) => Err("Workbench activity timed out.".into()),
                };
                UiEvent::ActionFeedPage { token, result }
            });
            return None;
        }
        let transport = agent_board::Transport {
            connection: conn,
            endpoint,
            token: auth_token,
        };
        if let UiCommand::AgentPlan {
            ticket,
            request,
            scope,
        } = cmd
        {
            if let Some(operation) = transport.managed(ticket, request, scope) {
                self.agent_board.spawn(operation.run());
            }
            return None;
        }
        if let UiCommand::AgentBoard {
            workspace_id,
            ticket,
            request,
            check,
            scope,
        } = cmd
        {
            let operation = transport.standalone(workspace_id, ticket, request, check, scope);
            let sink = Arc::clone(sink);
            self.agent_board
                .spawn(operation.run(move |event| sink.emit(event)));
            return None;
        }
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

/// Unwraps a finished lane task. A panic is logged with the lane name, because the
/// request it served gets no reply; a cancellation from `abort_all` stays silent.
pub(super) fn joined<T>(lane: &'static str, result: Result<T, JoinError>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            if error.is_panic() {
                warn!(lane, %error, "bridge lane task panicked");
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Write};
    use std::sync::Mutex;

    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn lane_join_warns_on_panic_but_not_on_cancellation() {
        let mut tasks = JoinSet::new();
        tasks.spawn(async { panic!("lane fixture panic") });
        let panicked = tasks.join_next().await.unwrap();
        tasks.spawn(std::future::pending::<()>());
        tasks.abort_all();
        let cancelled = tasks.join_next().await.unwrap();

        let captured = Arc::new(Mutex::new(Vec::new()));
        let buffer = Arc::clone(&captured);
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(move || Capture(Arc::clone(&buffer)))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(joined::<()>("worktree discovery", panicked), None);
            assert_eq!(joined::<()>("workbench activity", cancelled), None);
            assert_eq!(joined("agent board", Ok(7)), Some(7));
        });
        let output = String::from_utf8(captured.lock().unwrap().clone()).unwrap();
        assert!(
            output.contains("WARN") && output.contains("worktree discovery"),
            "{output}"
        );
        assert!(!output.contains("workbench activity"), "{output}");
        assert!(!output.contains("agent board"), "{output}");
    }
}
