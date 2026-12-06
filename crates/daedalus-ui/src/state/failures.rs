use super::{AppState, ConnectionState, FailureRecipients, OutputOpener, WorkspaceView};
use daedalus_proto::{PaneId, PaneRole, PaneStatus, PaneSummary, WorkspaceId};

impl AppState {
    pub fn failure_recipient_choices(&self) -> Result<FailureRecipients, &'static str> {
        let ws = self
            .active_workspace()
            .ok_or("Workspace is not available")?;
        let runner = self
            .pane_id_for_role(PaneRole::Runner)
            .ok_or("Runner pane is not available")?;
        self.failure_recipient_choices_for(ws.id, runner)
    }

    pub fn failure_recipient_choices_for(
        &self,
        workspace: WorkspaceId,
        runner: PaneId,
    ) -> Result<FailureRecipients, &'static str> {
        let ws = self.runner_failure_workspace(workspace, runner)?;
        let agents: Vec<_> = self.failure_agents(ws).map(|pane| pane.id).collect();
        if agents.is_empty() {
            return Err("No live agent is available");
        }
        let current = self.pane_id_for_role(PaneRole::Agent);
        let selected = agents
            .iter()
            .position(|id| Some(*id) == current)
            .unwrap_or(0);
        Ok(FailureRecipients {
            session: uuid::Uuid::new_v4(),
            workspace: ws.id,
            runner,
            agents,
            selected,
            report_revision: None,
        })
    }

    pub(super) fn runner_failure_workspace(
        &self,
        workspace: WorkspaceId,
        runner: PaneId,
    ) -> Result<&WorkspaceView, &'static str> {
        let ws = self
            .active_workspace()
            .filter(|ws| ws.id == workspace)
            .ok_or("The source workspace has changed")?;
        if !self.workspace_panes(ws).any(|pane| {
            pane.id == runner && pane.role == PaneRole::Runner && pane.has_failure_trace
        }) {
            return Err("No failure trace captured in Runner pane yet");
        }
        Ok(ws)
    }

    pub(super) fn failure_agents<'a>(
        &'a self,
        workspace: &'a WorkspaceView,
    ) -> impl Iterator<Item = &'a PaneSummary> {
        self.workspace_panes(workspace).filter(|pane| {
            pane.role == PaneRole::Agent && !matches!(pane.status, PaneStatus::Exited { .. })
        })
    }

    pub fn open_runner_report(
        &mut self,
        workspace: WorkspaceId,
        trace: daedalus_proto::FailureTrace,
    ) {
        let default = self
            .runner_failure_workspace(workspace, trace.pane_id)
            .ok()
            .and_then(|current| {
                let mut agents = self.failure_agents(current);
                let first = agents.next()?;
                agents.next().is_none().then_some(first.id)
            });
        let rerun_available = trace.runner_assignment.as_ref().is_some_and(|assignment| {
            assignment.role == PaneRole::Runner
                && self.active_workspace().is_some_and(|current| {
                    current.id == workspace
                        && current
                            .setup
                            .as_ref()
                            .is_some_and(|saved| saved.contains(assignment))
                })
        });
        self.settings.open_runner_failure(workspace, trace);
        if !rerun_available {
            self.settings.runner_assignment = None;
        }
        self.settings.runner_recipient = default;
    }

    pub fn runner_report_recipient(&self) -> Result<Option<PaneId>, &'static str> {
        let (workspace, runner) = self
            .settings
            .runner_output_source()
            .ok_or("This Runner failure is no longer available.")?;
        let current = self
            .runner_failure_workspace(workspace, runner)
            .map_err(|_| "This Runner failure is no longer available.")?;
        let mut agents = self.failure_agents(current);
        let first = agents
            .next()
            .ok_or("Start an Agent to forward this failure.")?;
        if let Some(selected) = self.settings.runner_recipient {
            return (first.id == selected || agents.any(|agent| agent.id == selected))
                .then_some(Some(selected))
                .ok_or("The selected Agent is no longer available.");
        }
        Ok(None)
    }

    pub fn runner_report_recipient_name(&self) -> String {
        if let Ok(Some(agent)) = self.runner_report_recipient()
            && let Some(workspace) = self.active_workspace()
        {
            let names = self.terminal_names(workspace);
            if let Some((_, name)) = names.iter().find(|(pane, _)| *pane == agent) {
                if names
                    .iter()
                    .any(|(pane, other)| *pane != agent && other == name)
                {
                    return format!("{name} · {}", agent.short());
                }
                return name.clone();
            }
        }
        "Select an agent".into()
    }

    pub fn failure_recipients(&self) -> Option<&FailureRecipients> {
        self.failure_recipients.as_ref()
    }

    pub fn open_failure_recipients(&mut self, choices: FailureRecipients) {
        self.failure_recipients = Some(choices);
    }

    /// Closes the recipient dialog and hands back its choices.
    pub fn take_failure_recipients(&mut self) -> Option<FailureRecipients> {
        self.failure_recipients.take()
    }

    pub fn close_failure_recipients(&mut self) {
        self.failure_recipients = None;
    }

    /// Moves the recipient selection; does nothing while the dialog is closed.
    pub fn advance_failure_recipient(&mut self, steps: isize) {
        if let Some(choices) = &mut self.failure_recipients {
            choices.advance(steps);
        }
    }

    /// Selects the recipient at `index`; does nothing while the dialog is closed.
    pub fn select_failure_recipient(&mut self, index: usize) {
        if let Some(choices) = &mut self.failure_recipients {
            choices.selected = index;
        }
    }

    pub fn validate_failure_recipient(
        &self,
        choices: &FailureRecipients,
    ) -> Result<PaneId, &'static str> {
        let ws = self
            .active_workspace()
            .filter(|ws| ws.id == choices.workspace)
            .ok_or("The source workspace has changed")?;
        if !self.workspace_panes(ws).any(|pane| {
            pane.role == PaneRole::Runner && pane.id == choices.runner && pane.has_failure_trace
        }) {
            return Err("The original Runner failure is no longer available");
        }
        choices
            .agents
            .get(choices.selected)
            .copied()
            .filter(|id| {
                self.workspace_panes(ws).any(|pane| {
                    pane.id == *id
                        && pane.role == PaneRole::Agent
                        && !matches!(pane.status, PaneStatus::Exited { .. })
                })
            })
            .ok_or("The selected agent is no longer available")
    }

    pub(crate) fn recipient_name(&self, agent: PaneId) -> &str {
        self.session_name(agent).unwrap_or("Agent")
    }

    pub fn failure_recipient_label(&self, agent: PaneId) -> String {
        format!("{} · {}", self.recipient_name(agent), agent.short())
    }

    /// A successful latest runner takes precedence over older failures in the sidebar.
    pub fn sidebar_runner_passed(&self, ws: &WorkspaceView) -> bool {
        self.workspace_panes(ws)
            .rev()
            .find(|pane| pane.role == PaneRole::Runner)
            .is_some_and(|pane| match pane.status {
                PaneStatus::Exited { code: Some(code) } => code == 0,
                _ => pane.last_exit_code == Some(0),
            })
    }

    pub fn sidebar_failed_runner(&self, ws: &WorkspaceView) -> Option<PaneId> {
        if self.sidebar_runner_passed(ws) {
            return None;
        }
        self.failed_runner(ws)
    }

    pub fn output_focus_target(
        &self,
        layout: &crate::layout::WorkspaceLayout,
    ) -> Option<(crate::layout::HitTarget, crate::layout::Rect)> {
        use crate::layout::HitTarget;
        match self.focused_output_opener.as_ref()? {
            OutputOpener::Widget(_) => self.widget_focus_target(layout),
            OutputOpener::WidgetDetails { workspace, widget } => {
                self.widget_details_focus_target(layout, *workspace, widget.as_deref())
            }
            OutputOpener::FailedRun {
                workspace,
                pane,
                navigation,
            } => {
                if self.has_input_overlay()
                    || crate::agent_board::is_visible(self)
                    || self.connection != ConnectionState::Connected
                    || !self.launch_selection_is_current(*workspace, *navigation)
                    || self
                        .active_workspace()
                        .and_then(|ws| self.sidebar_failed_runner(ws))
                        != Some(*pane)
                    || !self.panes.get(pane)?.summary.has_failure_trace
                {
                    return None;
                }
                layout
                    .failed_run_buttons
                    .iter()
                    .find(|(id, _)| id == workspace)
                    .map(|(_, rect)| (HitTarget::SidebarFailedRun(*workspace), *rect))
            }
        }
    }

    /// The last-listed runner whose latest known result failed, across all panes in the workspace.
    pub fn failed_runner(&self, ws: &WorkspaceView) -> Option<PaneId> {
        self.workspace_panes(ws)
            .rev()
            .filter(|pane| pane.role == PaneRole::Runner)
            .find(|pane| {
                let code = match pane.status {
                    PaneStatus::Exited { code: Some(code) } => Some(code),
                    _ => pane.last_exit_code,
                };
                // The daemon can retain a historical trace after a successful run.
                code.map_or(pane.has_failure_trace, |code| code != 0)
            })
            .map(|pane| pane.id)
    }

    pub fn runner_has_failure(&self) -> bool {
        self.pane_for_role(PaneRole::Runner)
            .is_some_and(|pane| pane.summary.has_failure_trace)
    }
}
