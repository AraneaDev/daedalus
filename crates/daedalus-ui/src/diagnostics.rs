use super::DaedalusApp;
use daedalus_proto::{AgentState, PaneRole, PaneStatus, WorkspaceId};
use daedalus_ui::action_feed::origin_label;
use daedalus_ui::bridge::{DiagnosticReport, UiCommand};
use daedalus_ui::{settings::DiagnosticSection, state::ConnectionState};
use uuid::Uuid;

/// The settings diagnostics page's daemon request and its last result.
#[derive(Default)]
pub(super) struct DiagnosticRequests {
    pub(super) ticket: Option<(WorkspaceId, Uuid)>,
    pub(super) report: Option<(WorkspaceId, DiagnosticReport)>,
    pub(super) refresh: Option<(WorkspaceId, std::time::SystemTime)>,
}

impl DiagnosticRequests {
    pub(super) fn disconnected(&mut self) {
        self.ticket = None;
        self.report = None;
        self.refresh = None;
    }
}

impl DaedalusApp {
    pub(super) fn refresh_diagnostics(&mut self) {
        let Some(workspace) = self.state.settings.widget_workspace else {
            return;
        };
        self.diagnostics.report = None;
        self.diagnostics.ticket = None;
        self.state.settings.error = None;
        if self.state.connection == ConnectionState::Connected {
            let ticket = Uuid::new_v4();
            if self.send_command(UiCommand::InspectDiagnostics {
                workspace_id: workspace,
                ticket,
            }) {
                self.diagnostics.ticket = Some((workspace, ticket));
            }
        }
        self.update_diagnostics_rows();
        self.request_redraw();
    }

    pub(super) fn receive_diagnostics(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        result: Result<DiagnosticReport, String>,
    ) {
        if self
            .diagnostics
            .ticket
            .take_if(|pending| *pending == (workspace, ticket))
            .is_none()
            || self.state.settings.widget_workspace != Some(workspace)
            || !self.state.settings.open
            || !self.state.settings.is_diagnostics_page()
        {
            return;
        }
        match result {
            Ok(report) => {
                self.diagnostics.report = Some((workspace, report));
                self.diagnostics.refresh = Some((workspace, std::time::SystemTime::now()));
            }
            Err(message) => self.state.settings.show_error(message),
        }
        self.update_diagnostics_rows();
    }

    pub(super) fn sync_status_targets(&mut self) {
        let target = self.state.settings.widget_workspace;
        let workspace = self.state.workspaces.iter().find(|workspace| {
            Some(workspace.id) == target && Some(workspace.id) == self.state.active_workspace_id
        });
        let mut agents = workspace.map_or_else(Vec::new, |workspace| {
            self.state
                .workspace_panes(workspace)
                .filter(|pane| {
                    pane.role == PaneRole::Agent
                        && !matches!(pane.status, PaneStatus::Exited { .. })
                })
                .map(|pane| {
                    (
                        pane.id,
                        self.state
                            .session_name(pane.id)
                            .unwrap_or("Agent")
                            .to_owned(),
                        pane.agent_state.unwrap_or(AgentState::Idle),
                    )
                })
                .collect()
        });
        let ids: Vec<_> = agents
            .iter()
            .map(|(id, _, _)| id.0.simple().to_string())
            .collect();
        for (index, (_, label, _)) in agents.iter_mut().enumerate() {
            let id = &ids[index];
            let mut end = 8;
            while end < id.len()
                && ids
                    .iter()
                    .enumerate()
                    .any(|(i, other)| i != index && other.starts_with(&id[..end]))
            {
                end += 1;
            }
            label.push_str(" · ");
            label.push_str(&id[..end]);
        }
        let focused = self.state.pane_id_for_role(PaneRole::Agent);
        let statuses =
            workspace.map_or(&[][..], |workspace| workspace.external_statuses.as_slice());
        self.state
            .settings
            .sync_status_targets(agents, focused, statuses);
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
            .diagnostics
            .report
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
        let last = self
            .diagnostics
            .refresh
            .filter(|(workspace, _)| *workspace == id)
            .and_then(|(_, time)| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or_else(
                || "Unavailable".into(),
                |duration| {
                    let seconds = duration.as_secs() % 86_400;
                    format!(
                        "{:02}:{:02}:{:02} UTC",
                        seconds / 3600,
                        seconds / 60 % 60,
                        seconds % 60
                    )
                },
            );
        session_lines.push(format!("Last successful refresh · {last}"));
        if let Some(warning) = self.state.persistence_warning() {
            session_lines.push(warning.into());
        }
        if let Some(report) = report {
            if let Some(session) = &report.session {
                use daedalus_proto::PersistenceHealth;
                if self.state.persistence_warning().is_none() {
                    session_lines.push(match session.persistence_health {
                        Some(PersistenceHealth::Durable) => "Workspace changes are saved.",
                        Some(PersistenceHealth::NotConfigured) => "Workspace persistence is not configured.",
                        Some(PersistenceHealth::TemporarySnapshotRejected) => "Workspace changes are temporary. Repair the rejected snapshot and restart the daemon.",
                        None => "Workspace persistence health is unavailable.",
                    }.into());
                }
                session_lines.push(format!("Session origin · {}", origin_label(session.origin)));
                session_lines.push(format!("Session ID · {}", session.session_id));
            }
            session_lines.push(format!(
                "Daemon {} · {} terminal · {} isolation",
                report.daemon, report.terminal, report.isolation
            ));
        } else if self
            .diagnostics
            .ticket
            .is_some_and(|(target, _)| target == id)
        {
            session_lines.push("Waiting for daemon diagnostics…".into());
        }
        self.sync_status_targets();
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
            (DiagnosticSection::DaemonSession, session_lines),
            (activity_section, activity_lines),
            (DiagnosticSection::Workspace, workspace_lines),
        ]);
    }

    pub(super) fn copy_diagnostics(&mut self) {
        let report = self.state.settings.diagnostic_report_text();
        match self.write_clipboard_text(report) {
            Ok(()) => self.show_toast("Copied diagnostics to clipboard.", false),
            Err(error) => self.state.settings.show_error(error),
        }
        self.request_redraw();
    }
}
