use super::{Control, SettingsAction, SettingsDialog};
use crate::bridge::WorkbenchOperation;
use crate::theme::ThemeName;
use daedalus_proto::{AgentState, ClientMessage, ExternalStatus, PaneId, StatusLevel};

const LINES_PER_PAGE: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticSection {
    Workspace,
    DaemonSession,
    RecentActivity,
    CachedActivity,
}

impl DiagnosticSection {
    pub fn title(self) -> &'static str {
        match self {
            Self::Workspace => "Workspace",
            Self::DaemonSession => "Daemon session",
            Self::RecentActivity => "Recent workspace activity",
            Self::CachedActivity => "Cached workspace activity",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Diagnostics {
    pub lines: Vec<String>,
    sections: Vec<(usize, DiagnosticSection)>,
    pub theme: ThemeName,
    page: usize,
    source: String,
    label: String,
    detail: String,
    level: StatusLevel,
    pub agent: Option<(PaneId, AgentState)>,
    agents: Vec<(PaneId, String, AgentState)>,
    statuses: Vec<ExternalStatus>,
    agent_picker_open: bool,
    needs_agent_choice: bool,
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            sections: Vec::new(),
            theme: ThemeName::default(),
            page: 0,
            source: "desktop.manual".into(),
            label: String::new(),
            detail: String::new(),
            level: StatusLevel::Info,
            agent: None,
            agents: Vec::new(),
            statuses: Vec::new(),
            agent_picker_open: false,
            needs_agent_choice: false,
        }
    }
}

impl SettingsDialog {
    pub fn sync_status_targets(
        &mut self,
        agents: Vec<(PaneId, String, AgentState)>,
        selected: Option<PaneId>,
        statuses: &[ExternalStatus],
    ) {
        let panel = &mut self.diagnostics;
        let old_agent = panel.agent.map(|(id, _)| id);
        if !agents.iter().any(|(id, _, _)| Some(*id) == old_agent) {
            panel.needs_agent_choice |= old_agent.is_some();
            panel.agent = agents
                .iter()
                .find(|(id, _, _)| Some(*id) == selected)
                .or_else(|| agents.first())
                .map(|(id, _, state)| (*id, *state));
        }
        let roster_changed = !panel
            .agents
            .iter()
            .map(|(id, label, _)| (id, label))
            .eq(agents.iter().map(|(id, label, _)| (id, label)));
        panel.agents = agents;
        if panel.agents.is_empty() {
            panel.agent_picker_open = false;
        }
        let statuses_changed = panel.statuses != statuses;
        if statuses_changed {
            panel.statuses = statuses.to_vec();
            if matches!(
                self.focus,
                Control::ClearListedStatus(_) | Control::ClearAllStatusSources
            ) {
                self.set_focus(Control::StatusSource);
            }
        }
        if roster_changed || statuses_changed {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(super) fn close_status_agent_picker(&mut self) {
        self.diagnostics.agent_picker_open = false;
    }

    pub(super) fn focus_status_agent_option(&mut self, down: bool) {
        let agents = &self.diagnostics.agents;
        if agents.is_empty() {
            return;
        }
        let index = match self.focus {
            Control::ChooseStatusAgent(index) => {
                if down {
                    (index + 1).min(agents.len() - 1)
                } else {
                    index.saturating_sub(1)
                }
            }
            _ => agents
                .iter()
                .position(|(id, _, _)| self.status_agent_option_is_current(*id))
                .unwrap_or(0),
        };
        self.set_focus(Control::ChooseStatusAgent(index));
    }

    fn status_agent_option_is_current(&self, id: PaneId) -> bool {
        self.diagnostics
            .agent
            .is_some_and(|(selected, _)| selected == id)
    }

    pub fn status_agent_picker_open(&self) -> bool {
        self.diagnostics.agent_picker_open
    }

    pub fn status_agent_option_selected(&self, index: usize) -> bool {
        self.diagnostics
            .agents
            .get(index)
            .is_some_and(|(id, _, _)| {
                self.diagnostics
                    .agent
                    .is_some_and(|(selected, _)| selected == *id)
            })
    }

    pub fn status_agent_selected(&self, pane: PaneId) -> bool {
        self.diagnostics.agent.is_some_and(|(id, _)| id == pane)
            && !self.diagnostics.needs_agent_choice
    }

    pub fn set_diagnostics(
        &mut self,
        sections: impl IntoIterator<Item = (DiagnosticSection, Vec<String>)>,
    ) {
        let panel = &mut self.diagnostics;
        panel.lines.clear();
        panel.sections.clear();
        for (section, lines) in sections {
            if !lines.is_empty() {
                panel.sections.push((panel.lines.len(), section));
                panel.lines.extend(lines);
            }
        }
        panel.page = panel
            .page
            .min(panel.lines.len().saturating_sub(1) / LINES_PER_PAGE);
    }

    pub fn diagnostic_report_text(&self) -> String {
        let panel = &self.diagnostics;
        panel
            .sections
            .iter()
            .enumerate()
            .map(|(index, &(start, section))| {
                let end = panel
                    .sections
                    .get(index + 1)
                    .map_or(panel.lines.len(), |&(next, _)| next);
                format!(
                    "{}\n{}",
                    section.title(),
                    panel.lines[start..end].join("\n")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub(crate) fn diagnostic_section(&self, control: Control) -> Option<DiagnosticSection> {
        let Control::DiagnosticHeading(index) = control else {
            return None;
        };
        self.diagnostics
            .sections
            .get(index)
            .map(|&(_, section)| section)
    }

    pub(super) fn diagnostic_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        use Control::*;
        let panel = &self.diagnostics;
        let start = panel.page * LINES_PER_PAGE;
        let count = panel.lines.len().saturating_sub(start).min(LINES_PER_PAGE);
        let mut rows = vec![
            pages,
            vec![DiagnosticRefresh, DiagnosticCopy],
            vec![DiagnosticTheme, StatusPage],
        ];
        let mut last_section = None;
        for index in start..start + count {
            let section = panel
                .sections
                .partition_point(|(offset, _)| *offset <= index)
                - 1;
            if last_section != Some(section) {
                rows.push(vec![DiagnosticHeading(section)]);
                last_section = Some(section);
            }
            rows.push(vec![DiagnosticLine(index)]);
        }
        if panel.lines.len() > LINES_PER_PAGE {
            rows.push(vec![DiagnosticPrev, DiagnosticNext]);
        }
        rows.push(vec![Cancel]);
        rows
    }

    pub(super) fn status_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        use Control::*;
        let mut rows = vec![
            pages,
            vec![StatusExternalHeading],
            vec![StatusSource],
            vec![StatusLabel],
            vec![StatusDetail],
            vec![StatusLevelChoice],
            vec![PublishStatus, ClearStatus],
            vec![StatusAgentHeading],
        ];
        if self.diagnostics.agent.is_some() {
            rows.push(vec![StatusAgentPane]);
            if self.diagnostics.agent_picker_open {
                rows.extend(
                    (0..self.diagnostics.agents.len()).map(|index| vec![ChooseStatusAgent(index)]),
                );
            }
            rows.push(vec![AgentStateChoice, SetAgentStatus]);
        } else {
            rows.push(vec![StatusNoAgents]);
        }
        rows.push(vec![StatusSourcesHeading]);
        if self.diagnostics.statuses.is_empty() {
            rows.push(vec![StatusSourcesEmpty]);
        } else {
            rows.extend(
                (0..self.diagnostics.statuses.len()).map(|index| vec![ClearListedStatus(index)]),
            );
            rows.push(vec![ClearAllStatusSources]);
        }
        rows.push(vec![StatusBack, Cancel]);
        rows
    }

    pub(super) fn diagnostic_label(&self, control: Control) -> Option<String> {
        use Control::*;
        Some(match control {
            DiagnosticsPage => "Diagnostics".into(),
            DiagnosticHeading(_) => self.diagnostic_section(control)?.title().into(),
            DiagnosticLine(index) => self
                .diagnostics
                .lines
                .get(index)
                .cloned()
                .unwrap_or_default(),
            DiagnosticRefresh => "Refresh diagnostics".into(),
            DiagnosticCopy => "Copy diagnostics".into(),
            DiagnosticTheme => format!("Theme · {}", self.diagnostics.theme),
            DiagnosticPrev => "Previous page".into(),
            DiagnosticNext => "Next page".into(),
            StatusPage => "Workspace status".into(),
            StatusBack => "Back".into(),
            StatusExternalHeading | StatusAgentHeading | StatusSourcesHeading => {
                control.status_heading()?.into()
            }
            StatusSourcesEmpty => "No external status has been published.".into(),
            ClearListedStatus(index) => {
                let status = self.diagnostics.statuses.get(index)?;
                format!("Clear {} · {}", status.label, status.source)
            }
            ClearAllStatusSources => "Clear all external statuses".into(),
            ChooseStatusAgent(index) => self.diagnostics.agents.get(index)?.1.clone(),
            StatusAgentPane => {
                let pane = self.diagnostics.agent?.0;
                let label = self
                    .diagnostics
                    .agents
                    .iter()
                    .find(|(id, _, _)| *id == pane)
                    .map_or("Agent", |(_, label, _)| label.as_str());
                format!("Agent terminal · {label}")
            }
            StatusNoAgents => "No agent terminal available.".into(),
            StatusLevelChoice => format!("Level · {:?}", self.diagnostics.level),
            PublishStatus => "Publish status".into(),
            ClearStatus => "Clear source".into(),
            AgentStateChoice => self.diagnostics.agent.map_or_else(
                || "Agent status".into(),
                |(_, value)| format!("Agent · {value}"),
            ),
            SetAgentStatus => "Set agent state".into(),
            _ => return None,
        })
    }

    pub(super) fn diagnostic_field(&mut self, control: Control) -> Option<&mut String> {
        use Control::*;
        let panel = &mut self.diagnostics;
        Some(match control {
            StatusSource => &mut panel.source,
            StatusLabel => &mut panel.label,
            StatusDetail => &mut panel.detail,
            _ => return None,
        })
    }

    pub(super) fn diagnostic_value(&self, control: Control) -> Option<&str> {
        use Control::*;
        let panel = &self.diagnostics;
        Some(match control {
            StatusSource => &panel.source,
            StatusLabel => &panel.label,
            StatusDetail => &panel.detail,
            _ => return None,
        })
    }

    pub(super) fn diagnostic_enabled(&self, control: Control) -> bool {
        use Control::*;
        let panel = &self.diagnostics;
        match control {
            DiagnosticHeading(_)
            | DiagnosticLine(_)
            | StatusExternalHeading
            | StatusAgentHeading
            | StatusNoAgents
            | StatusSourcesHeading
            | StatusSourcesEmpty => false,
            StatusAgentPane => {
                self.diagnostics.agents.len() > 1
                    || panel.needs_agent_choice
                    || panel.agent_picker_open
            }
            ChooseStatusAgent(index) => panel.agent_picker_open && index < panel.agents.len(),
            ClearListedStatus(index) => index < panel.statuses.len(),
            ClearAllStatusSources => !panel.statuses.is_empty(),
            DiagnosticPrev => panel.page > 0,
            DiagnosticNext => (panel.page + 1) * LINES_PER_PAGE < panel.lines.len(),
            DiagnosticCopy => !panel.lines.is_empty(),
            AgentStateChoice => panel.agent.is_some(),
            SetAgentStatus => panel.agent.is_some() && !panel.needs_agent_choice,
            _ => true,
        }
    }

    pub(super) fn diagnostic_command(&mut self, control: Control) -> SettingsAction {
        use Control::*;
        let panel = &mut self.diagnostics;
        let request = match control {
            DiagnosticRefresh => return SettingsAction::RefreshDiagnostics,
            DiagnosticCopy => return SettingsAction::CopyDiagnostics,
            DiagnosticTheme => return SettingsAction::NextTheme,
            DiagnosticPrev => {
                panel.page = panel.page.saturating_sub(1);
                return SettingsAction::None;
            }
            DiagnosticNext => {
                panel.page += 1;
                return SettingsAction::None;
            }
            StatusLevelChoice => {
                panel.level = match panel.level {
                    StatusLevel::Info => StatusLevel::Ok,
                    StatusLevel::Ok => StatusLevel::Warn,
                    StatusLevel::Warn => StatusLevel::Error,
                    StatusLevel::Error => StatusLevel::Info,
                };
                return SettingsAction::None;
            }
            StatusAgentPane => {
                panel.agent_picker_open = !panel.agent_picker_open;
                self.revision = self.revision.wrapping_add(1);
                return SettingsAction::None;
            }
            ChooseStatusAgent(index) => {
                if let Some((id, _, state)) = panel.agents.get(index)
                    && (panel.needs_agent_choice
                        || panel.agent.is_none_or(|(selected, _)| selected != *id))
                {
                    panel.agent = Some((*id, *state));
                    panel.needs_agent_choice = false;
                }
                panel.agent_picker_open = false;
                self.focus = StatusAgentPane;
                self.revision = self.revision.wrapping_add(1);
                return SettingsAction::None;
            }
            ClearListedStatus(index) => {
                return match (self.widget_workspace, panel.statuses.get(index)) {
                    (Some(workspace), Some(status)) => {
                        SettingsAction::ClearPublishedStatus(workspace, Some(status.source.clone()))
                    }
                    _ => SettingsAction::None,
                };
            }
            ClearAllStatusSources => {
                return self
                    .widget_workspace
                    .map_or(SettingsAction::None, |workspace| {
                        SettingsAction::ClearPublishedStatus(workspace, None)
                    });
            }
            AgentStateChoice => {
                if let Some((_, state)) = &mut panel.agent {
                    panel.needs_agent_choice = false;
                    *state = match state {
                        AgentState::Idle => AgentState::Thinking,
                        AgentState::Thinking => AgentState::WaitingForApproval,
                        AgentState::WaitingForApproval => AgentState::Error,
                        AgentState::Error => AgentState::Idle,
                    };
                }
                return SettingsAction::None;
            }
            SetAgentStatus => {
                let Some((id, state)) = panel.agent else {
                    return SettingsAction::None;
                };
                ClientMessage::SetAgentState {
                    pane_id: Some(id),
                    workspace_id: self.widget_workspace,
                    root_dir: None,
                    state,
                }
            }
            PublishStatus | ClearStatus => {
                let source = panel.source.trim().to_owned();
                if source.is_empty() {
                    self.invalid_field = Some(StatusSource);
                    self.error = Some("Enter a status source.".into());
                    return SettingsAction::None;
                }
                if control == PublishStatus && panel.label.trim().is_empty() {
                    self.invalid_field = Some(StatusLabel);
                    self.error = Some("Enter a label before publishing status.".into());
                    return SettingsAction::None;
                }
                if control == ClearStatus {
                    ClientMessage::ClearExternalStatus {
                        workspace_id: self.widget_workspace,
                        root_dir: None,
                        source,
                    }
                } else {
                    ClientMessage::PublishExternalStatus {
                        workspace_id: self.widget_workspace,
                        root_dir: None,
                        source,
                        level: panel.level,
                        label: panel.label.trim().into(),
                        detail: (!panel.detail.trim().is_empty())
                            .then(|| panel.detail.trim().into()),
                    }
                }
            }
            _ => return SettingsAction::None,
        };
        SettingsAction::Workbench {
            operation: WorkbenchOperation::StatusEdit,
            request: Box::new(request),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::WorkspaceId;

    #[test]
    fn diagnostics_status_forms_target_the_reviewed_workspace_and_agent() {
        let mut dialog = SettingsDialog::default();
        let workspace = WorkspaceId::new();
        let pane = PaneId::new();
        dialog.widget_workspace = Some(workspace);
        dialog.diagnostics.agent = Some((pane, AgentState::Idle));
        dialog.activate(Control::DiagnosticsPage);
        dialog.activate(Control::StatusPage);
        dialog.set_value(Control::StatusSource, "manual");
        dialog.set_value(Control::StatusLabel, "Build is ready");
        let SettingsAction::Workbench {
            operation: WorkbenchOperation::StatusEdit,
            request,
        } = dialog.activate(Control::PublishStatus)
        else {
            panic!("expected publish request");
        };
        assert!(
            matches!(*request, ClientMessage::PublishExternalStatus { workspace_id: Some(id), source, label, .. } if id == workspace && source == "manual" && label == "Build is ready")
        );
        dialog.activate(Control::AgentStateChoice);
        let SettingsAction::Workbench { request, .. } = dialog.activate(Control::SetAgentStatus)
        else {
            panic!("expected agent update");
        };
        assert!(
            matches!(*request, ClientMessage::SetAgentState { pane_id: Some(id), state: AgentState::Thinking, .. } if id == pane)
        );
    }
}
