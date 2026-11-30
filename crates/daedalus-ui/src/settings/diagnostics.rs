use super::{Control, SettingsAction, SettingsDialog};
use crate::bridge::WorkbenchOperation;
use crate::theme::ThemeName;
use daedalus_proto::{AgentState, ClientMessage, PaneId, StatusLevel};

const LINES_PER_PAGE: usize = 6;

#[derive(Clone, Debug)]
pub struct Diagnostics {
    pub lines: Vec<String>,
    pub theme: ThemeName,
    page: usize,
    source: String,
    label: String,
    detail: String,
    level: StatusLevel,
    pub agent: Option<(PaneId, AgentState)>,
    needs_agent_choice: bool,
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            theme: ThemeName::default(),
            page: 0,
            source: "desktop.manual".into(),
            label: String::new(),
            detail: String::new(),
            level: StatusLevel::Info,
            agent: None,
            needs_agent_choice: false,
        }
    }
}

impl SettingsDialog {
    pub fn sync_diagnostic_agent(&mut self, current: Option<(PaneId, AgentState)>) {
        let panel = &mut self.diagnostics;
        if panel.agent.map(|(id, _)| id) != current.map(|(id, _)| id) {
            panel.needs_agent_choice |= panel.agent.is_some();
            panel.agent = current;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn set_diagnostics(&mut self, lines: Vec<String>) {
        self.diagnostics.lines = lines;
        self.diagnostics.page = self
            .diagnostics
            .page
            .min(self.diagnostics.lines.len().saturating_sub(1) / LINES_PER_PAGE);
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
        for index in start..start + count {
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
            vec![StatusSource],
            vec![StatusLabel],
            vec![StatusDetail],
            vec![StatusLevelChoice, PublishStatus, ClearStatus],
        ];
        if self.diagnostics.agent.is_some() {
            rows.push(vec![AgentStateChoice, SetAgentStatus]);
        }
        rows.push(vec![Cancel]);
        rows
    }

    pub(super) fn diagnostic_label(&self, control: Control) -> Option<String> {
        use Control::*;
        Some(match control {
            DiagnosticsPage => "Diagnostics".into(),
            DiagnosticLine(index) => self
                .diagnostics
                .lines
                .get(index)
                .cloned()
                .unwrap_or_default(),
            DiagnosticRefresh => "Refresh diagnostics".into(),
            DiagnosticCopy => "Copy diagnostics".into(),
            DiagnosticTheme => format!("Theme · {}", self.diagnostics.theme),
            DiagnosticPrev => "Previous activity".into(),
            DiagnosticNext => "Next activity".into(),
            StatusPage => "Workspace status".into(),
            StatusLevelChoice => format!("Level · {:?}", self.diagnostics.level),
            PublishStatus => "Publish status".into(),
            ClearStatus => "Clear source".into(),
            AgentStateChoice => self.diagnostics.agent.map_or_else(
                || "Agent status".into(),
                |(_, value)| format!("Agent · {value}"),
            ),
            SetAgentStatus => "Set agent status".into(),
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
            DiagnosticLine(_) => false,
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
