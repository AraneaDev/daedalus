use super::{DaedalusApp, dialog_actions::FailureReviewOrigin};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use daedalus_ui::{
    bridge::UiCommand,
    state::{ConnectionState, FailureRecipients},
};

impl DaedalusApp {
    pub(super) fn open_failed_run(&mut self, workspace: WorkspaceId) {
        let Some(pane) = self
            .state
            .workspaces
            .iter()
            .find(|ws| ws.id == workspace)
            .and_then(|ws| self.state.failed_runner(ws))
        else {
            return;
        };
        self.select_failed_runner(workspace, pane);
    }

    pub(super) fn open_sidebar_failure(&mut self, workspace: WorkspaceId) {
        let Some(pane) = self
            .state
            .workspaces
            .iter()
            .find(|ws| ws.id == workspace)
            .and_then(|ws| self.state.sidebar_failed_runner(ws))
        else {
            return;
        };
        self.select_failed_runner(workspace, pane);
        if !self.has_runner_failure(workspace, pane) {
            self.show_toast("There is no recorded failure in this Runner.", false);
        } else if self.state.connection != ConnectionState::Connected
            || !self.request_runner_failure_review(
                workspace,
                pane,
                FailureReviewOrigin::WorkspaceRail,
            )
        {
            self.show_toast("Reconnect to inspect failed runs.", true);
        }
    }

    fn select_failed_runner(&mut self, workspace: WorkspaceId, pane: PaneId) {
        self.state.select_workspace(workspace);
        self.state.select_session(workspace, PaneRole::Runner, pane);
        self.state.recap.keyboard_row = None;
        self.reveal_active_workspace();
        self.schedule_resize_flush();
        self.request_redraw();
    }

    pub(super) fn forward_runner_failure_to_agent(&mut self) {
        match self.state.failure_recipient_choices() {
            Err(message) => self.show_toast(message, true),
            Ok(choices) => self.offer_failure_recipients(choices),
        }
    }

    fn offer_failure_recipients(&mut self, choices: FailureRecipients) {
        if choices.agents.len() == 1 {
            self.send_failure_to_recipient(choices);
        } else {
            self.state.failure_recipients = Some(choices);
            self.request_redraw();
        }
    }

    pub(super) fn send_failure_to_recipient(&mut self, choices: FailureRecipients) {
        let agent_pane_id = match self.state.validate_failure_recipient(&choices) {
            Ok(id) => id,
            Err(message) => {
                self.show_toast(message, true);
                return;
            }
        };
        self.send_command(UiCommand::ForwardRunnerFailureToAgent {
            runner_pane_id: choices.runner,
            agent_pane_id,
        });
        self.state
            .select_session(choices.workspace, PaneRole::Agent, agent_pane_id);
        if self.state.zoomed {
            self.schedule_resize_flush();
        }
        self.request_redraw();
    }
}
