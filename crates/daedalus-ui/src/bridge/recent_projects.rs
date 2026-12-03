use super::{UiEvent, background_rpc, rpc::RpcConnection};
use daedalus_proto::{ClientMessage, RecentProject, ResponsePayload};
use std::path::Path;
use std::time::Duration;
use tokio::task::JoinSet;
use tracing::warn;

enum Read {
    Initial,
    Refresh(u64),
}

pub(super) struct Lane {
    jobs: JoinSet<Result<Vec<RecentProject>, String>>,
    pending: Option<Read>,
    active_session: Option<u64>,
}

impl Lane {
    pub(super) fn new(conn: &RpcConnection) -> Self {
        Self {
            jobs: JoinSet::new(),
            pending: supported(conn).then_some(Read::Initial),
            active_session: None,
        }
    }

    pub(super) fn enqueue(&mut self, conn: &RpcConnection, session: u64) -> Option<UiEvent> {
        if !supported(conn) {
            return Some(UiEvent::RecentProjectsFinished {
                session,
                result: Ok(Vec::new()),
            });
        }
        self.pending = Some(Read::Refresh(session));
        None
    }

    pub(super) fn start_pending(
        &mut self,
        conn: &RpcConnection,
        endpoint: &Path,
        auth_token: Option<&str>,
    ) {
        if !self.jobs.is_empty() {
            return;
        }
        let Some(read) = self.pending.take() else {
            return;
        };
        self.active_session = match read {
            Read::Initial => None,
            Read::Refresh(session) => Some(session),
        };
        let request = conn.prepare_background(ClientMessage::ListRecentProjects);
        let endpoint = endpoint.to_path_buf();
        let auth_token = auth_token.map(str::to_owned);
        self.jobs
            .spawn(async move { fetch(&endpoint, auth_token.as_deref(), request).await });
    }

    pub(super) fn has_jobs(&self) -> bool {
        !self.jobs.is_empty()
    }

    pub(super) async fn complete(&mut self) -> Option<UiEvent> {
        let result = self
            .jobs
            .join_next()
            .await?
            .map_err(|error| error.to_string())
            .and_then(|result| result);
        if let Err(error) = &result {
            warn!(%error, "listing recent projects failed");
        }
        match self.active_session.take() {
            Some(session) => Some(UiEvent::RecentProjectsFinished { session, result }),
            None => result.ok().map(UiEvent::RecentProjectsLoaded),
        }
    }
}

fn supported(conn: &RpcConnection) -> bool {
    conn.capabilities.recent_projects_supported || conn.supports("workspace.recent")
}

async fn fetch(
    endpoint: &Path,
    auth_token: Option<&str>,
    request: ClientMessage,
) -> Result<Vec<RecentProject>, String> {
    // The daemon handles requests in order on each connection. Keep folder
    // probes on a separate stream so they cannot delay terminal commands.
    let response = tokio::time::timeout(
        Duration::from_secs(30),
        background_rpc::request(endpoint, auth_token, "recent-projects", request),
    )
    .await
    .map_err(|_| "Recent projects request timed out.".to_string())??;

    match response {
        ResponsePayload::RecentProjects(projects) => Ok(projects),
        other => Err(format!(
            "Unexpected response to ListRecentProjects: {other:?}"
        )),
    }
}
