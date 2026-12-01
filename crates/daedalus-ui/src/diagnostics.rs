use super::DaedalusApp;
use daedalus_proto::{AgentState, PaneId, PaneRole, WorkspaceId};
use daedalus_ui::action_feed::origin_label;
use daedalus_ui::bridge::{DiagnosticReport, UiCommand};
use daedalus_ui::{settings::DiagnosticSection, state::ConnectionState};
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

    pub(super) fn current_diagnostic_agent(&self) -> Option<(PaneId, AgentState)> {
        let workspace = self.state.settings.widget_workspace?;
        if self.state.active_workspace_id != Some(workspace) {
            return None;
        }
        let pane = self.state.pane_for_role(PaneRole::Agent)?;
        Some((
            pane.summary.id,
            pane.summary.agent_state.unwrap_or(AgentState::Idle),
        ))
    }

    pub(super) fn sync_diagnostic_agent(&mut self) {
        let target = self.current_diagnostic_agent();
        self.state.settings.sync_diagnostic_agent(target);
    }

    pub(super) fn update_diagnostics_rows(&mut self) {
        let Some(id) = self.state.settings.widget_workspace else {
            return;
        };
        let workspace = self
            .state
            .workspaces
            .iter()
            .find(|workspace| workspace.id == id);
        let report = self
            .diagnostic_report
            .as_ref()
            .filter(|(target, _)| *target == id)
            .map(|(_, report)| report);
        let inspection = report.and_then(|report| report.workspace.as_ref());
        let mut workspace_lines = Vec::new();
        if let Some(workspace) = workspace {
            workspace_lines.push(format!(
                "{} · {}",
                workspace.name,
                workspace.root_dir.display()
            ));
            workspace_lines.push(format!("Workspace ID · {id}"));
        }
        if let Some(inspection) = inspection {
            workspace_lines.push(format!(
                "Workbench revision · {}",
                inspection.workbench_revision
            ));
        }
        if let Some(workspace) = workspace {
            workspace_lines.push(format!("Open terminals · {}", workspace.panes.len()));
        }
        if let Some(inspection) = inspection {
            workspace_lines.push(format!(
                "Agent board · {} participants, {} proposals, {} tasks",
                inspection.board.participants, inspection.board.proposals, inspection.board.tasks
            ));
        }
        let mut session_lines = vec![format!("Connection · {:?}", self.state.connection)];
        if let Some(warning) = self.state.persistence_warning() {
            session_lines.push(warning.into());
        }
        if let Some(report) = report {
            if let Some(session) = &report.session {
                session_lines.push(format!("Session origin · {}", origin_label(session.origin)));
                session_lines.push(format!("Session ID · {}", session.session_id));
            }
            session_lines.push(format!(
                "Daemon {} · {} terminal · {} isolation",
                report.daemon, report.terminal, report.isolation
            ));
        } else if self.state.connection == ConnectionState::Connected {
            session_lines.push("Waiting for daemon diagnostics…".into());
        }
        self.sync_diagnostic_agent();
        let activity_section = if self.action_feed.supported() {
            DiagnosticSection::RecentActivity
        } else {
            DiagnosticSection::CachedActivity
        };
        let mut activity_lines: Vec<_> = self.action_feed.rows(id).collect();
        if activity_lines.is_empty() && self.action_feed.supported() {
            activity_lines.push("No workbench activity has been recorded.".into());
        }
        self.state.settings.set_diagnostics([
            (DiagnosticSection::Workspace, workspace_lines),
            (DiagnosticSection::DaemonSession, session_lines),
            (activity_section, activity_lines),
        ]);
    }

    pub(super) fn copy_diagnostics(&mut self) {
        let report = self.state.settings.diagnostic_report_text();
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
