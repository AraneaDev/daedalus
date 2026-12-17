use super::DaedalusApp;
use daedalus_proto::{
    WorkspaceId,
    actions_v2::{ActionRequest, TerminalTasks},
};
use daedalus_ui::bridge::UiCommand;
use std::time::{Duration, Instant};

// Background metadata replies must never complete an interactive task read.
pub(super) const INDEX_READ: u64 = u64::MAX;

impl DaedalusApp {
    pub(super) fn refresh_task_index(&mut self, active: WorkspaceId) {
        let now = Instant::now();
        if self.state.inbox.task_refresh.is_some_and(|due| due > now) {
            return;
        }
        self.state.inbox.task_refresh = Some(now + Duration::from_secs(5));
        for _ in 0..self.state.workspaces.len() {
            if self.state.inbox.task_reads.len() >= 2 {
                break;
            }
            let cursor = self.state.inbox.task_cursor % self.state.workspaces.len();
            self.state.inbox.task_cursor = cursor + 1;
            let workspace_id = self.state.workspaces[cursor].id;
            if workspace_id != active
                && !self.state.inbox.task_reads.contains(&workspace_id)
                && self.send_command(UiCommand::TerminalTasks {
                    request: Box::new(ActionRequest::TerminalTasks { workspace_id }),
                    navigation: INDEX_READ,
                    select: None,
                })
            {
                self.state.inbox.task_reads.insert(workspace_id);
            }
        }
    }

    pub(super) fn receive_task_index(
        &mut self,
        workspace: WorkspaceId,
        result: Result<TerminalTasks, String>,
    ) {
        if self.state.inbox.task_reads.remove(&workspace) {
            if let Ok(tasks) = result {
                self.state.inbox.task_index.insert(workspace, tasks);
            } else {
                self.state.inbox.task_index.remove(&workspace);
            }
        }
    }
}
