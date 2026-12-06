use super::DaedalusApp;
use daedalus_proto::{FailureTrace, PaneId, PaneRole, WorkspaceId};
use daedalus_ui::{
    assignments::Assignment,
    bridge::{AssignmentLaunch, UiCommand},
    state::{ConnectionState, FailureRecipients},
};

pub(super) struct RunnerFailureReview {
    workspace: WorkspaceId,
    pane: PaneId,
    ticket: uuid::Uuid,
    navigation: u64,
    origin: FailureReviewOrigin,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FailureReviewOrigin {
    Sessions,
    WorkspaceRail,
}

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
        if daedalus_ui::agent_board::is_visible(&self.state) {
            self.activate_agent_board(daedalus_ui::agent_board::Action::Toggle);
        }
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
        self.state.open_failure_recipients(choices);
        self.request_redraw();
    }

    pub(super) fn send_failure_to_recipient(
        &mut self,
        choices: FailureRecipients,
    ) -> Result<(), &'static str> {
        let agent_pane_id = self.state.validate_failure_recipient(&choices)?;
        if !self.send_command(UiCommand::ForwardRunnerFailureToAgent {
            runner_pane_id: choices.runner,
            agent_pane_id,
        }) {
            return Err("Reconnect to forward this Runner failure.");
        }
        self.state
            .select_session(choices.workspace, PaneRole::Agent, agent_pane_id);
        if self.state.zoomed() {
            self.schedule_resize_flush();
        }
        Ok(())
    }

    pub(super) fn has_runner_failure(&self, workspace: WorkspaceId, pane: PaneId) -> bool {
        self.state.panes.get(&pane).is_some_and(|pane| {
            let summary = &pane.summary;
            summary.workspace_id == workspace
                && summary.role == PaneRole::Runner
                && summary.has_failure_trace
        })
    }

    pub(super) fn request_runner_failure_review(
        &mut self,
        workspace: WorkspaceId,
        pane: PaneId,
        origin: FailureReviewOrigin,
    ) -> bool {
        let ticket = uuid::Uuid::new_v4();
        if !self.send_command(UiCommand::InspectFailureTrace {
            pane_id: pane,
            ticket,
        }) {
            return false;
        }
        self.runner_failure_ticket = Some(RunnerFailureReview {
            workspace,
            pane,
            ticket,
            navigation: self.state.terminal_navigation(),
            origin,
        });
        true
    }

    pub(super) fn receive_runner_failure(
        &mut self,
        pane: PaneId,
        ticket: uuid::Uuid,
        result: Result<Option<FailureTrace>, String>,
    ) {
        let Some(review) = self
            .runner_failure_ticket
            .take_if(|review| (review.pane, review.ticket) == (pane, ticket))
        else {
            return;
        };
        if !self
            .state
            .launch_selection_is_current(review.workspace, review.navigation)
            || !self.has_runner_failure(review.workspace, pane)
            || self.state.has_input_overlay()
            || daedalus_ui::agent_board::is_visible(&self.state)
            || (review.origin == FailureReviewOrigin::WorkspaceRail
                && self
                    .state
                    .active_workspace()
                    .and_then(|workspace| self.state.sidebar_failed_runner(workspace))
                    != Some(pane))
        {
            return;
        }
        match result {
            Ok(Some(trace)) if trace.pane_id == pane => {
                self.state.open_runner_report(review.workspace, trace);
                if review.origin == FailureReviewOrigin::WorkspaceRail {
                    self.state.settings.output_opener =
                        Some(daedalus_ui::state::OutputOpener::FailedRun {
                            workspace: review.workspace,
                            pane,
                            navigation: review.navigation,
                        });
                }
                self.request_redraw();
            }
            Ok(_) => self.show_toast("This Runner failure is no longer available.", false),
            Err(error) => self.show_toast(error, true),
        }
    }

    /// Settings is open and still shows this runner's output.
    pub(super) fn runner_output_is_shown(&self, workspace: WorkspaceId, runner: PaneId) -> bool {
        self.state.settings.open
            && self.state.settings.runner_output_source() == Some((workspace, runner))
    }

    pub(super) fn rerun_runner_failure(
        &mut self,
        workspace: WorkspaceId,
        assignment: Assignment,
    ) -> Result<(), String> {
        match self.project_setups.load(workspace) {
            Ok(saved) if saved.contains(&assignment) => {
                if self.launch_assignment(workspace, assignment, AssignmentLaunch::ReviewedRunner) {
                    self.state.settings.close();
                    Ok(())
                } else {
                    Err("Reconnect to rerun this check.".into())
                }
            }
            Ok(_) => Err("The saved runner changed. Review it in Launch before rerunning.".into()),
            Err(error) => Err(error),
        }
    }

    pub(super) fn forward_runner_failure(
        &mut self,
        workspace: WorkspaceId,
        runner: PaneId,
    ) -> Result<(), &'static str> {
        let Some(agent) = self.state.runner_report_recipient()? else {
            self.choose_runner_recipient(workspace, runner);
            return Ok(());
        };
        let mut choices = self
            .state
            .failure_recipient_choices_for(workspace, runner)?;
        if let Some(index) = choices.agents.iter().position(|&id| id == agent) {
            choices.selected = index;
            self.send_failure_to_recipient(choices)?;
            self.state.settings.close();
        }
        Ok(())
    }

    /// Opens the recipient picker for a runner failure that Settings still shows.
    pub(super) fn choose_runner_recipient(&mut self, workspace: WorkspaceId, runner: PaneId) {
        if !self.state.settings.open
            || self.state.settings.runner_output_source() != Some((workspace, runner))
        {
            return;
        }
        match self.state.failure_recipient_choices_for(workspace, runner) {
            Ok(mut choices) => {
                choices.report_revision = Some(self.state.settings.revision());
                if let Ok(Some(agent)) = self.state.runner_report_recipient()
                    && let Some(index) = choices.agents.iter().position(|&id| id == agent)
                {
                    choices.selected = index;
                }
                self.state.open_failure_recipients(choices);
            }
            Err(message) => self.state.settings.show_error(message),
        }
        self.request_redraw();
    }
}
