use super::rpc::{RpcConnection, RpcError};
use super::workspace::create_worktree_and_populate_workspace;
use super::{DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS, UiEvent, UiEventSink, background_rpc};
use crate::state::AgentPreset;
use daedalus_proto::{WorkspaceId, actions_v2::BranchIntent};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tracing::warn;

const MAX_PENDING: usize = 8;

struct Creation {
    repo_dir: PathBuf,
    branch: String,
    intent: Option<BranchIntent>,
    default_agent: AgentPreset,
    selection: Option<(Option<WorkspaceId>, u64)>,
}

pub(super) struct Lane {
    pending: VecDeque<Creation>,
    jobs: JoinSet<bool>,
    scoped_job: bool,
    events: mpsc::UnboundedSender<UiEvent>,
}

impl Lane {
    pub(super) fn new() -> (Self, mpsc::UnboundedReceiver<UiEvent>) {
        let (events, receiver) = mpsc::unbounded_channel();
        (
            Self {
                pending: VecDeque::new(),
                jobs: JoinSet::new(),
                scoped_job: false,
                events,
            },
            receiver,
        )
    }

    pub(super) fn enqueue(
        &mut self,
        repo_dir: PathBuf,
        branch: String,
        intent: Option<BranchIntent>,
        default_agent: AgentPreset,
        selection: Option<(Option<WorkspaceId>, u64)>,
        sink: &Arc<dyn UiEventSink>,
    ) {
        if self.pending.len() >= MAX_PENDING {
            emit_error(
                sink,
                "Too many worktree creations are already queued.".into(),
            );
            return;
        }
        self.pending.push_back(Creation {
            repo_dir,
            branch,
            intent,
            default_agent,
            selection,
        });
    }

    pub(super) fn has_job(&self) -> bool {
        !self.jobs.is_empty()
    }

    pub(super) fn has_scoped_job(&self) -> bool {
        self.scoped_job
    }

    pub(super) fn start_pending(
        &mut self,
        primary: &RpcConnection,
        endpoint: &Path,
        auth_token: Option<&str>,
    ) {
        if self.has_job() {
            return;
        }
        let Some(creation) = self.pending.pop_front() else {
            return;
        };
        self.scoped_job = creation.selection.is_some();
        let endpoint = endpoint.to_owned();
        let auth_token = auth_token.map(str::to_owned);
        let capabilities = primary.capabilities.clone();
        let session_id = primary.session_id;
        let resize_claims = Arc::clone(&primary.resize_claims);
        let sink: Arc<dyn UiEventSink> = Arc::new(CreationSink {
            events: self.events.clone(),
            selection: creation.selection,
        });
        self.jobs.spawn(async move {
            let stream = match background_rpc::connect(
                &endpoint,
                auth_token.as_deref(),
                "worktree creation",
            )
            .await
            {
                Ok(stream) => stream,
                Err(error) => {
                    emit_error(
                        &sink,
                        format!("Could not connect to create a worktree: {error}"),
                    );
                    return false;
                }
            };
            let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
            conn.capabilities = capabilities;
            conn.session_id = session_id;
            conn.resize_claims = resize_claims;
            let result = create_worktree_and_populate_workspace(
                &conn,
                &sink,
                creation.repo_dir,
                creation.branch,
                creation.intent,
                creation.default_agent,
                (DEFAULT_PANE_COLS, DEFAULT_PANE_ROWS),
            )
            .await;
            conn.close().await;
            match result {
                Ok(()) => false,
                Err(RpcError::TimedOut) => {
                    emit_error(
                        &sink,
                        "Daemon response timed out. Command outcome is unknown.".into(),
                    );
                    true
                }
                Err(RpcError::Disconnected) => {
                    emit_error(
                        &sink,
                        "Connection lost before the daemon confirmed the command.".into(),
                    );
                    true
                }
                Err(RpcError::Proto(error)) => {
                    warn!(%error, "worktree creation RPC returned error");
                    emit_error(&sink, format!("Daemon error: {error}"));
                    false
                }
            }
        });
    }

    pub(super) async fn complete(&mut self) -> bool {
        let finished = self.jobs.join_next().await;
        self.scoped_job = false;
        match finished {
            Some(Ok(reconcile)) => reconcile,
            Some(Err(error)) => {
                warn!(%error, "worktree creation task failed");
                true
            }
            None => false,
        }
    }
}

struct CreationSink {
    events: mpsc::UnboundedSender<UiEvent>,
    selection: Option<(Option<WorkspaceId>, u64)>,
}

impl UiEventSink for CreationSink {
    fn emit(&self, event: UiEvent) {
        let event = match (event, self.selection) {
            (UiEvent::WorkspaceCreated(workspace), Some((origin, navigation))) => {
                UiEvent::WorktreeWorkspaceCreated {
                    workspace,
                    origin,
                    navigation,
                }
            }
            (event, _) => event,
        };
        let _ = self.events.send(event);
    }
}

fn emit_error(sink: &Arc<dyn UiEventSink>, message: String) {
    sink.emit(UiEvent::Toast {
        message,
        is_error: true,
    });
}
