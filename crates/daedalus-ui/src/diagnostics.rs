use super::DaedalusApp;
use daedalus_proto::{PaneRole, WorkspaceId};
use daedalus_ui::action_feed::origin_label;
use daedalus_ui::bridge::{DiagnosticReport, UiCommand};
use daedalus_ui::state::ConnectionState;
use uuid::Uuid;

impl DaedalusApp {
    pub(super) fn refresh_diagnostics(&mut self) {
        let Some(workspace) = self.state.settings.widget_workspace else {
            return;
        };
        self.diagnostic_report = None;
        self.diagnostic_ticket = None;
        self.update_diagnostics_rows();
        if self.state.connection == ConnectionState::Connected {
            let ticket = Uuid::new_v4();
            if self.send_command(UiCommand::InspectDiagnostics {
                workspace_id: workspace,
                ticket,
            }) {
                self.diagnostic_ticket = Some((workspace, ticket));
            }
        }
        self.request_redraw();
    }

    pub(super) fn receive_diagnostics(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        result: Result<DiagnosticReport, String>,
    ) {
        if self
            .diagnostic_ticket
            .take_if(|pending| *pending == (workspace, ticket))
            .is_none()
            || self.state.settings.widget_workspace != Some(workspace)
            || !self.state.settings.open
            || !self.state.settings.is_diagnostics_page()
        {
            return;
        }
        match result {
            Ok(report) => self.diagnostic_report = Some((workspace, report)),
            Err(message) => self.state.settings.error = Some(message),
        }
        self.update_diagnostics_rows();
    }

    pub(super) fn update_diagnostics_rows(&mut self) {
        let Some(id) = self.state.settings.widget_workspace else {
            return;
        };
        let mut lines = Vec::new();
        if let Some(workspace) = self
            .state
            .workspaces
            .iter()
            .find(|workspace| workspace.id == id)
        {
            lines.push(format!(
                "{} · {}",
                workspace.name,
                workspace.root_dir.display()
            ));
            lines.push(format!("Workspace ID · {id}"));
            lines.push(format!("Open terminals · {}", workspace.panes.len()));
        }
        lines.push(format!("Connection · {:?}", self.state.connection));
        if let Some(warning) = self.state.persistence_warning() {
            lines.push(warning.into());
        }
        if let Some((_, report)) = self
            .diagnostic_report
            .as_ref()
            .filter(|(target, _)| *target == id)
        {
            lines.push(format!(
                "Daemon {} · {} terminal · {} isolation",
                report.daemon, report.terminal, report.isolation
            ));
            if let Some(inspection) = &report.workspace {
                lines.push(format!(
                    "Settings revision · {}",
                    inspection.workbench_revision
                ));
                lines.push(format!(
                    "Agents · {} participants, {} proposals, {} tasks",
                    inspection.board.participants,
                    inspection.board.proposals,
                    inspection.board.tasks
                ));
            }
            if let Some(session) = &report.session {
                lines.push(format!(
                    "Session {} · {}",
                    session.session_id,
                    origin_label(session.origin)
                ));
            }
        } else if self.state.connection == ConnectionState::Connected {
            lines.push("Waiting for daemon diagnostics…".into());
        }
        if self.state.active_workspace_id == Some(id)
            && let Some(pane) = self.state.pane_for_role(PaneRole::Agent)
        {
            let summary = &pane.summary;
            if self
                .state
                .settings
                .diagnostics
                .agent
                .is_none_or(|(pane, _)| pane != summary.id)
            {
                self.state.settings.diagnostics.agent = Some((
                    summary.id,
                    summary
                        .agent_state
                        .unwrap_or(daedalus_proto::AgentState::Idle),
                ));
            }
        } else {
            self.state.settings.diagnostics.agent = None;
        }
        let mut events = self.action_feed.rows(id).peekable();
        if events.peek().is_some() {
            lines.push(if self.action_feed.supported() {
                "Recent workspace activity".into()
            } else {
                "Cached workspace activity".into()
            });
            lines.extend(events);
        } else if self.action_feed.supported() {
            lines.push("No workbench activity has been recorded.".into());
        }
        self.state.settings.set_diagnostics(lines);
    }

    pub(super) fn copy_diagnostics(&mut self) {
        let report = self.state.settings.diagnostics.lines.join("\n");
        match self.ensure_clipboard().and_then(|clipboard| {
            clipboard
                .set_text(report)
                .map_err(|error| error.to_string())
        }) {
            Ok(()) => self.show_toast("Copied diagnostics to clipboard.", false),
            Err(error) => {
                self.state.settings.error = Some(format!("Could not copy diagnostics: {error}"))
            }
        }
        self.request_redraw();
    }
}
