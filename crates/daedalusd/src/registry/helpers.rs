//! Approved helper relationships last for the daemon session. Board names are labels,
//! never a lookup key for a process to stop.
use super::{PaneId, PaneStatus, ProtoError, Registry, ServerEvent, WorkspaceId};
use crate::agent_bus::TeamOp;
use daedalus_proto::actions_v2::HelperLink;
use daedalus_proto::agent_bus::{Board, Reply, Request};
use daedalus_proto::{AgentState, ProgramState};
use std::collections::HashMap;
use tokio::sync::OwnedMutexGuard;

#[derive(Default)]
pub(super) struct Helpers {
    groups: HashMap<WorkspaceId, Vec<Entry>>,
}

struct Entry {
    link: HelperLink,
    parent_exited: bool,
}

impl Helpers {
    fn entry(&mut self, id: WorkspaceId, helper: PaneId) -> Option<&mut Entry> {
        self.groups
            .get_mut(&id)?
            .iter_mut()
            .find(|entry| entry.link.helper == helper)
    }
}

fn program_status(state: ProgramState) -> &'static str {
    match state {
        ProgramState::Done => "done",
        ProgramState::Blocked | ProgramState::Error => "attention",
        ProgramState::Working | ProgramState::Idle => "running",
    }
}

impl Registry {
    fn helper_state(&self) -> std::sync::MutexGuard<'_, Helpers> {
        self.helpers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn helper_linked(&self, workspace: WorkspaceId, pane: PaneId) -> bool {
        self.helper_state()
            .groups
            .get(&workspace)
            .is_some_and(|group| {
                group
                    .iter()
                    .any(|entry| entry.link.parent == pane || entry.link.helper == pane)
            })
    }

    pub(super) fn record_helper(
        &self,
        id: WorkspaceId,
        parent: PaneId,
        parent_name: String,
        helper: PaneId,
        name: String,
    ) {
        self.helper_state()
            .groups
            .entry(id)
            .or_default()
            .push(Entry {
                link: HelperLink {
                    parent,
                    parent_name,
                    helper,
                    name,
                    stop_with_parent: false,
                    status: "running".into(),
                },
                parent_exited: false,
            });
        // A short-lived client may already have exited while its approval was saving.
        self.notify_membership();
    }

    pub(crate) async fn helper_links(
        &self,
        id: WorkspaceId,
    ) -> Result<Vec<HelperLink>, ProtoError> {
        if !self.workspaces.read().await.contains_key(&id) {
            return Err(ProtoError::WorkspaceNotFound(id));
        }
        Ok(self
            .helper_state()
            .groups
            .get(&id)
            .into_iter()
            .flatten()
            .map(|entry| entry.link.clone())
            .collect())
    }

    /// Keep the lifecycle lock through the decision and close. A reconnect or new
    /// task claim must not slip in between inspecting the board and stopping a pane.
    async fn helper_board(
        &self,
        id: WorkspaceId,
    ) -> Result<(Board, OwnedMutexGuard<()>), ProtoError> {
        let guard = self.lock_workspace_lifecycle(id).await?;
        self.board_under_lock(id, guard).await
    }

    pub(super) async fn board_under_lock(
        &self,
        id: WorkspaceId,
        guard: OwnedMutexGuard<()>,
    ) -> Result<(Board, OwnedMutexGuard<()>), ProtoError> {
        let (panes, _) = self.agent_pane_availability(id).await?;
        let (reply, _, _, guard) = self
            .agent_bus
            .request(id, Request::Board, None, panes, guard)
            .await?;
        let Reply::Board(board) = reply else {
            return Err(ProtoError::Internal("Expected an agent board".into()));
        };
        Ok((board, guard))
    }

    pub(crate) async fn set_helper_lifetime(
        &self,
        id: WorkspaceId,
        helper: PaneId,
        stop_with_parent: bool,
    ) -> Result<(), ProtoError> {
        let (board, _guard) = self.helper_board(id).await?;
        let mut state = self.helper_state();
        let entry = state
            .entry(id, helper)
            .filter(|entry| {
                !entry.parent_exited
                    && entry.link.status != "exited"
                    && same_pair(&board, &entry.link, true)
            })
            .ok_or_else(|| {
                ProtoError::InvalidRequest(
                    "Choose an approved helper whose original parent and helper are both online."
                        .into(),
                )
            })?;
        entry.link.stop_with_parent = stop_with_parent;
        Ok(())
    }

    async fn stop_helper(&self, id: WorkspaceId, helper: PaneId) -> Result<(), ProtoError> {
        let (board, guard) = self.helper_board(id).await?;
        let link = {
            let mut state = self.helper_state();
            let Some(entry) = state.entry(id, helper) else {
                return Ok(());
            };
            if entry.parent_exited || !entry.link.stop_with_parent || entry.link.status == "exited"
            {
                return Ok(());
            }
            // Decide once on parent exit. A held writer must not be stopped later
            // merely because an unrelated membership event arrives after release.
            entry.parent_exited = true;
            entry.link.clone()
        };
        if !same_pair(&board, &link, false)
            || board.managed_busy.contains(&link.name)
            || board
                .tasks
                .iter()
                .chain(&board.proposals)
                .any(|task| task.to == link.name)
        {
            return Ok(());
        }
        let (writers, guard) = self.agent_bus.tracked_writer_panes(id, guard).await?;
        if writers.contains(&link.helper) {
            return Ok(());
        }
        self.close_pane_locked(id, link.helper, guard).await
    }

    pub(super) async fn observe_helper_program(&self, pane: PaneId, state: ProgramState) {
        if let Ok(handle) = self.get_pane(pane).await {
            self.update_helper(handle.workspace_id(), pane, program_status(state))
                .await;
        }
    }

    pub(crate) async fn observe_helpers(&self, event: &ServerEvent) {
        let changed = match *event {
            ServerEvent::AgentStateChanged {
                workspace_id,
                pane_id,
                state,
            } => {
                let active = self
                    .helper_state()
                    .entry(workspace_id, pane_id)
                    .is_some_and(|entry| entry.link.status != "exited");
                if active {
                    let status = self.helper_status(pane_id, Some(state)).await;
                    self.update_helper(workspace_id, pane_id, status).await;
                }
                return;
            }
            ServerEvent::PaneExited { pane_id, .. }
            | ServerEvent::PaneStatusChanged {
                pane_id,
                status: PaneStatus::Exited { .. },
                ..
            } => Some(pane_id),
            // Explicit close removes a pane without emitting PaneExited.
            ServerEvent::WorkspaceMembershipChanged => None,
            _ => return,
        };
        let workspaces = self.workspaces.read().await;
        let mut active = Vec::new();
        {
            let mut state = self.helper_state();
            state.groups.retain(|id, _| workspaces.contains_key(id));
            for (&id, group) in &state.groups {
                for entry in group {
                    let link = &entry.link;
                    if link.status != "exited" {
                        let parent =
                            (!entry.parent_exited && link.stop_with_parent).then_some(link.parent);
                        active.push((id, link.helper, parent));
                    }
                }
            }
        }
        drop(workspaces);
        for (id, helper, parent) in active {
            if changed == Some(helper) {
                self.update_helper(id, helper, "exited").await;
            } else if changed.is_none() {
                let status = self.helper_status(helper, None).await;
                self.update_helper(id, helper, status).await;
            }
            if let Some(parent) = parent
                && (changed == Some(parent)
                    || (changed.is_none() && self.helper_status(parent, None).await == "exited"))
                && let Err(error) = self.stop_helper(id, helper).await
            {
                tracing::warn!(%id, %helper, %error, "Could not stop helper");
            }
        }
    }

    async fn helper_status(&self, pane: PaneId, agent: Option<AgentState>) -> &'static str {
        let Ok(handle) = self.get_pane(pane).await else {
            return "exited";
        };
        let Ok(summary) = handle.summary().await else {
            return "running";
        };
        if matches!(summary.status, PaneStatus::Exited { .. }) {
            return "exited";
        }
        match summary.program_status.map(|program| program.state) {
            Some(state) => program_status(state),
            _ if matches!(
                agent.or(summary.agent_state),
                Some(AgentState::WaitingForApproval | AgentState::Error)
            ) =>
            {
                "attention"
            }
            _ => "running",
        }
    }

    async fn update_helper(&self, id: WorkspaceId, helper: PaneId, status: &str) {
        let report = {
            let mut state = self.helper_state();
            let Some(entry) = state.entry(id, helper) else {
                return;
            };
            let link = &mut entry.link;
            if link.status == status || link.status == "exited" {
                return;
            }
            link.status = status.into();
            let message = match status {
                "attention" => "needs attention",
                "exited" => "exited",
                _ => return,
            };
            TeamOp::HelperReport {
                parent: link.parent,
                to: link.parent_name.clone(),
                text: format!("Helper {} ({helper}) {message}.", link.name),
            }
        };
        if let Err(error) = self.agent_team_op(id, report).await {
            tracing::warn!(%id, %helper, %error, "Could not report helper status");
        }
    }
}

fn same_pair(board: &Board, link: &HelperLink, parent_online: bool) -> bool {
    let member = |name: &str, pane, online| {
        board
            .participants
            .iter()
            .any(|p| p.name == name && p.pane == pane && p.online == online)
    };
    member(&link.parent_name, link.parent, parent_online) && member(&link.name, link.helper, true)
}
