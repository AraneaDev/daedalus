use super::DaedalusApp;
use daedalus_proto::actions_v2::WorkspaceInspection;
use daedalus_proto::{AgentState, PaneRole, PaneStatus, WorkspaceId};
use daedalus_ui::bridge::{DiagnosticReport, UiCommand};
use daedalus_ui::{
    settings::DiagnosticSection,
    state::{ConnectionState, WorkspaceView},
};
use std::time::{SystemTime, UNIX_EPOCH};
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
        self.state.settings.clear_error();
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
        let inspection = report.and_then(|report| report.workspace.as_deref());
        let workspace_lines = workspace_lines(id, workspace, inspection);
        let refresh = self
            .diagnostics
            .refresh
            .filter(|(workspace, _)| *workspace == id)
            .map(|(_, time)| time);
        let waiting = self
            .diagnostics
            .ticket
            .is_some_and(|(target, _)| target == id);
        let session_lines = session_lines(
            self.state.connection,
            refresh,
            self.state.persistence_warning(),
            report,
            waiting,
        );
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

fn workspace_lines(
    id: WorkspaceId,
    workspace: Option<&WorkspaceView>,
    inspection: Option<&WorkspaceInspection>,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(workspace) = workspace {
        lines.push(format!(
            "{} · {}",
            workspace.name,
            workspace.root_dir.display()
        ));
        lines.push(format!("Workspace ID · {id}"));
    }
    if let Some(inspection) = inspection {
        lines.push(format!(
            "Workbench revision · {}",
            inspection.workbench_revision
        ));
    }
    if let Some(workspace) = workspace {
        lines.push(format!("Open terminals · {}", workspace.panes.len()));
    }
    if let Some(inspection) = inspection {
        lines.push(format!(
            "Agent board · {} participants, {} proposals, {} tasks",
            inspection.board.participants, inspection.board.proposals, inspection.board.tasks
        ));
    }
    lines
}

fn session_lines(
    connection: ConnectionState,
    refresh: Option<SystemTime>,
    persistence_warning: Option<&'static str>,
    report: Option<&DiagnosticReport>,
    waiting: bool,
) -> Vec<String> {
    let mut lines = vec![format!("Connection · {connection:?}")];
    let last = refresh
        .and_then(format_utc_clock)
        .unwrap_or_else(|| "Unavailable".into());
    lines.push(format!("Last successful refresh · {last}"));
    if let Some(warning) = persistence_warning {
        lines.push(warning.into());
    }
    if let Some(report) = report {
        if let Some(session) = &report.session {
            use daedalus_proto::PersistenceHealth;
            if persistence_warning.is_none() {
                lines.push(
                    session
                        .persistence_health
                        .map_or(
                            PersistenceHealth::UNAVAILABLE,
                            PersistenceHealth::description,
                        )
                        .into(),
                );
            }
            lines.push(format!("Session origin · {}", session.origin.label()));
            lines.push(format!("Session ID · {}", session.session_id));
        }
        lines.push(format!(
            "Daemon {} · {} terminal · {} isolation",
            report.daemon, report.terminal, report.isolation
        ));
    } else if waiting {
        lines.push("Waiting for daemon diagnostics…".into());
    }
    lines
}

/// Time of day of `time` as `HH:MM:SS UTC`, or `None` before the Unix epoch.
fn format_utc_clock(time: SystemTime) -> Option<String> {
    let seconds = time.duration_since(UNIX_EPOCH).ok()?.as_secs() % 86_400;
    Some(format!(
        "{:02}:{:02}:{:02} UTC",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn utc_clock_shows_the_time_of_day() {
        let time = UNIX_EPOCH + Duration::from_secs(3 * 86_400 + 13 * 3600 + 5 * 60 + 9);
        assert_eq!(format_utc_clock(time).as_deref(), Some("13:05:09 UTC"));
        assert_eq!(
            format_utc_clock(UNIX_EPOCH).as_deref(),
            Some("00:00:00 UTC")
        );
        assert_eq!(format_utc_clock(UNIX_EPOCH - Duration::from_secs(1)), None);
    }

    #[test]
    fn session_lines_without_a_report() {
        let waiting = session_lines(ConnectionState::Connected, None, None, None, true);
        assert_eq!(
            waiting,
            [
                "Connection · Connected",
                "Last successful refresh · Unavailable",
                "Waiting for daemon diagnostics…",
            ]
        );
        let idle = session_lines(ConnectionState::Connected, None, None, None, false);
        assert_eq!(idle.len(), 2);
    }

    #[test]
    fn session_lines_with_a_report_skip_the_waiting_line() {
        let report = DiagnosticReport {
            daemon: "1.0".into(),
            terminal: "vt".into(),
            isolation: "none".into(),
            workspace: None,
            session: None,
        };
        let lines = session_lines(
            ConnectionState::Connected,
            Some(UNIX_EPOCH + Duration::from_secs(61)),
            Some("Saving is failing."),
            Some(&report),
            true,
        );
        assert_eq!(
            lines,
            [
                "Connection · Connected",
                "Last successful refresh · 00:01:01 UTC",
                "Saving is failing.",
                "Daemon 1.0 · vt terminal · none isolation",
            ]
        );
    }

    #[test]
    fn workspace_lines_are_empty_without_a_workspace_or_report() {
        assert!(workspace_lines(WorkspaceId(uuid::Uuid::nil()), None, None).is_empty());
    }
}
