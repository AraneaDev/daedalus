use super::{Control, SettingsAction, SettingsDialog};
use crate::bridge::WorkbenchOperation;
use crate::theme::ThemeName;
use daedalus_proto::{
    AgentState, ClientMessage, ExternalStatus, PaneId, ResponsePayload, StatusLevel, WorkspaceId,
};
use uuid::Uuid;

const LINES_PER_PAGE: usize = 6;
const STATUS_LEVELS: [StatusLevel; 4] = [
    StatusLevel::Info,
    StatusLevel::Ok,
    StatusLevel::Warn,
    StatusLevel::Error,
];
const AGENT_STATES: [AgentState; 4] = [
    AgentState::Idle,
    AgentState::Thinking,
    AgentState::WaitingForApproval,
    AgentState::Error,
];

fn status_level_label(level: StatusLevel) -> &'static str {
    match level {
        StatusLevel::Info => "Info",
        StatusLevel::Ok => "OK",
        StatusLevel::Warn => "Warning",
        StatusLevel::Error => "Error",
    }
}

fn agent_state_label(state: AgentState) -> &'static str {
    match state {
        AgentState::Idle => "Idle",
        AgentState::Thinking => "Thinking",
        AgentState::WaitingForApproval => "Waiting for approval",
        AgentState::Error => "Error",
    }
}

impl Control {
    pub fn status_picker(self) -> Option<Self> {
        Some(match self {
            Self::StatusAgentPane | Self::ChooseStatusAgent(_) => Self::StatusAgentPane,
            Self::StatusLevelChoice | Self::ChooseStatusLevel(_) => Self::StatusLevelChoice,
            Self::AgentStateChoice | Self::ChooseAgentState(_) => Self::AgentStateChoice,
            _ => return None,
        })
    }
}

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
pub(super) struct PendingStatusUpdate {
    workspace: WorkspaceId,
    token: Uuid,
    success_message: Option<&'static str>,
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
    open_picker: Option<Control>,
    needs_agent_choice: bool,
    status_result: Option<Result<&'static str, String>>,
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
            open_picker: None,
            needs_agent_choice: false,
            status_result: None,
        }
    }
}

impl SettingsDialog {
    pub fn status_update_pending(&self) -> bool {
        self.pending_status.is_some()
    }

    pub(super) fn detach_status_feedback(&mut self) {
        if let Some(pending) = &mut self.pending_status {
            pending.success_message = None;
        }
        self.diagnostics.status_result = None;
    }

    pub fn start_status_update(
        &mut self,
        workspace: WorkspaceId,
        token: Uuid,
        success_message: &'static str,
        focus: Control,
    ) {
        self.pending_status = Some(PendingStatusUpdate {
            workspace,
            token,
            success_message: Some(success_message),
        });
        self.diagnostics.status_result = None;
        self.error = None;
        self.dismiss_status_picker_outside(focus);
        self.set_focus(focus);
        self.select_all = false;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn finish_status_update(
        &mut self,
        workspace: WorkspaceId,
        token: Uuid,
        current_workspace: Option<WorkspaceId>,
        response: Result<ResponsePayload, String>,
    ) {
        if let Some(pending) = &self.pending_status
            && (pending.workspace, pending.token) == (workspace, token)
        {
            self.complete_status_update(current_workspace, response);
        }
    }

    pub fn interrupt_status_update(&mut self, current_workspace: Option<WorkspaceId>) {
        if self.status_update_pending() {
            self.complete_status_update(
                current_workspace,
                Err("Connection lost before the daemon confirmed the status update. Check the current status before retrying.".into()),
            );
        }
    }

    fn complete_status_update(
        &mut self,
        current_workspace: Option<WorkspaceId>,
        response: Result<ResponsePayload, String>,
    ) {
        let Some(pending) = self.pending_status.take() else {
            return;
        };
        self.revision = self.revision.wrapping_add(1);
        if self.open
            && self.is_status_page()
            && self.widget_workspace == Some(pending.workspace)
            && current_workspace == Some(pending.workspace)
            && let Some(message) = pending.success_message
        {
            self.diagnostics.status_result = Some(match response {
                Ok(ResponsePayload::Ok) => Ok(message),
                Ok(_) => Err("Unexpected reply while updating workspace status.".into()),
                Err(error) => Err(error),
            });
        }
    }

    pub fn status_feedback(&self) -> Option<(&str, bool)> {
        if !self.is_status_page() {
            return None;
        }
        if let Some(pending) = &self.pending_status {
            let message = if pending.success_message.is_some() {
                "Updating workspace status…"
            } else {
                "Waiting for the previous status update…"
            };
            return Some((message, false));
        }
        self.diagnostics
            .status_result
            .as_ref()
            .map(|result| match result {
                Ok(message) => (*message, false),
                Err(message) => (message.as_str(), true),
            })
    }

    pub fn sync_status_targets(
        &mut self,
        agents: Vec<(PaneId, String, AgentState)>,
        selected: Option<PaneId>,
        statuses: &[ExternalStatus],
    ) {
        let panel = &mut self.diagnostics;
        let old_agent = panel.agent.map(|(id, _)| id);
        let target_changed = !agents.iter().any(|(id, _, _)| Some(*id) == old_agent);
        if target_changed {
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
            if matches!(
                panel.open_picker,
                Some(Control::StatusAgentPane | Control::AgentStateChoice)
            ) {
                panel.open_picker = None;
            }
            if matches!(
                self.focus.status_picker(),
                Some(Control::StatusAgentPane | Control::AgentStateChoice)
            ) || self.focus == Control::SetAgentStatus
            {
                self.focus = Control::StatusSource;
                self.from_end = 0;
                self.select_all = false;
            }
        } else if target_changed && panel.open_picker == Some(Control::AgentStateChoice) {
            panel.open_picker = None;
            self.focus = Control::AgentStateChoice;
        } else if roster_changed && matches!(self.focus, Control::ChooseStatusAgent(_)) {
            self.focus = Control::StatusAgentPane;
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

    pub(super) fn status_picker_trigger(&self) -> Option<Control> {
        self.diagnostics
            .open_picker
            .filter(|_| self.is_status_page())
    }

    pub(super) fn dismiss_status_picker_outside(&mut self, control: Control) {
        if self.diagnostics.open_picker.is_some()
            && self.diagnostics.open_picker != control.status_picker()
        {
            self.diagnostics.open_picker = None;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn status_picker_options(&self, trigger: Control) -> Vec<Control> {
        match trigger {
            Control::StatusAgentPane => (0..self.diagnostics.agents.len())
                .map(Control::ChooseStatusAgent)
                .collect(),
            Control::StatusLevelChoice => STATUS_LEVELS
                .into_iter()
                .map(Control::ChooseStatusLevel)
                .collect(),
            Control::AgentStateChoice => AGENT_STATES
                .into_iter()
                .map(Control::ChooseAgentState)
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(super) fn focus_status_picker_option(&mut self, down: bool) {
        let Some(trigger) = self.status_picker_trigger() else {
            return;
        };
        let choices = self.status_picker_options(trigger);
        let index = match choices.iter().position(|&choice| choice == self.focus) {
            Some(index) if down => (index + 1).min(choices.len() - 1),
            Some(index) => index.saturating_sub(1),
            None => choices
                .iter()
                .position(|&choice| self.status_picker_option_selected(choice) == Some(true))
                .unwrap_or(0),
        };
        if let Some(&choice) = choices.get(index) {
            self.set_focus(choice);
        }
    }

    pub fn status_picker_expanded(&self, control: Control) -> Option<bool> {
        (control.status_picker() == Some(control))
            .then(|| self.status_picker_trigger() == Some(control))
    }

    pub fn status_picker_option_selected(&self, control: Control) -> Option<bool> {
        let panel = &self.diagnostics;
        Some(match control {
            Control::ChooseStatusAgent(index) => panel
                .agents
                .get(index)
                .is_some_and(|(id, _, _)| panel.agent.is_some_and(|(selected, _)| selected == *id)),
            Control::ChooseStatusLevel(level) => panel.level == level,
            Control::ChooseAgentState(state) => {
                panel.agent.is_some_and(|(_, selected)| selected == state)
            }
            _ => return None,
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
        ];
        let append_options = |rows: &mut Vec<Vec<Control>>, trigger| {
            if self.diagnostics.open_picker == Some(trigger) {
                rows.extend(
                    self.status_picker_options(trigger)
                        .into_iter()
                        .map(|option| vec![option]),
                );
            }
        };
        append_options(&mut rows, StatusLevelChoice);
        rows.push(vec![PublishStatus, ClearStatus]);
        rows.push(vec![StatusAgentHeading]);
        if self.diagnostics.agent.is_some() {
            rows.push(vec![StatusAgentPane]);
            append_options(&mut rows, StatusAgentPane);
            if self.diagnostics.open_picker == Some(AgentStateChoice) {
                rows.push(vec![AgentStateChoice]);
                append_options(&mut rows, AgentStateChoice);
                rows.push(vec![SetAgentStatus]);
            } else {
                rows.push(vec![AgentStateChoice, SetAgentStatus]);
            }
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
            StatusSource | StatusLabel | StatusDetail => self.diagnostic_value(control)?.into(),
            StatusLevelChoice => format!("Level · {}", status_level_label(self.diagnostics.level)),
            ChooseStatusLevel(level) => status_level_label(level).into(),
            PublishStatus => "Publish status".into(),
            ClearStatus => "Clear source".into(),
            AgentStateChoice => self.diagnostics.agent.map_or_else(
                || "Agent state".into(),
                |(_, value)| format!("Agent state · {}", agent_state_label(value)),
            ),
            ChooseAgentState(state) => agent_state_label(state).into(),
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
        if self.status_update_pending()
            && matches!(
                control,
                PublishStatus
                    | ClearStatus
                    | SetAgentStatus
                    | ClearListedStatus(_)
                    | ClearAllStatusSources
            )
        {
            return false;
        }
        match control {
            DiagnosticHeading(_)
            | DiagnosticLine(_)
            | StatusExternalHeading
            | StatusAgentHeading
            | StatusNoAgents
            | StatusSourcesHeading
            | StatusSourcesEmpty => false,
            StatusAgentPane => {
                panel.agents.len() > 1
                    || panel.needs_agent_choice
                    || panel.open_picker == Some(StatusAgentPane)
            }
            ChooseStatusAgent(index) => {
                panel.open_picker == Some(StatusAgentPane) && index < panel.agents.len()
            }
            ChooseStatusLevel(_) => panel.open_picker == Some(StatusLevelChoice),
            ChooseAgentState(_) => {
                panel.open_picker == Some(AgentStateChoice) && panel.agent.is_some()
            }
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
            StatusLevelChoice | StatusAgentPane | AgentStateChoice => {
                panel.open_picker = (panel.open_picker != Some(control)).then_some(control);
                self.revision = self.revision.wrapping_add(1);
                return SettingsAction::None;
            }
            ChooseStatusLevel(level) => {
                panel.level = level;
                self.finish_status_choice(StatusLevelChoice);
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
                self.finish_status_choice(StatusAgentPane);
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
            ChooseAgentState(choice) => {
                if let Some((_, state)) = &mut panel.agent {
                    panel.needs_agent_choice = false;
                    *state = choice;
                }
                self.finish_status_choice(AgentStateChoice);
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
            operation: WorkbenchOperation::StatusEdit(Uuid::new_v4()),
            request: Box::new(request),
        }
    }

    fn finish_status_choice(&mut self, trigger: Control) {
        self.diagnostics.open_picker = None;
        self.focus = trigger;
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::WorkspaceId;
    use winit::keyboard::{Key, ModifiersState, NamedKey};

    #[test]
    fn a_closed_agent_picker_recovers_focus_when_the_last_agent_exits() {
        let mut dialog = SettingsDialog::default();
        let pane = PaneId::new();
        dialog.activate(Control::StatusPage);
        dialog.sync_status_targets(
            vec![(pane, "Review Agent".into(), AgentState::Idle)],
            Some(pane),
            &[],
        );
        dialog.set_focus(Control::AgentStateChoice);
        assert_eq!(dialog.focus, Control::AgentStateChoice);

        dialog.sync_status_targets(Vec::new(), None, &[]);
        assert_eq!(dialog.focus, Control::StatusSource);
        assert!(
            dialog
                .control_order()
                .any(|control| control == Control::StatusNoAgents)
        );
        assert!(!dialog.enabled(Control::SetAgentStatus));
    }

    #[test]
    fn status_selectors_reveal_choices_and_escape_restores_the_trigger() {
        let mut dialog = SettingsDialog::default();
        dialog.diagnostics.agent = Some((PaneId::new(), AgentState::Idle));
        dialog.activate(Control::StatusPage);
        dialog.activate(Control::StatusLevelChoice);
        assert!(dialog.control_order().any(|c| dialog.label(c) == "Warning"));
        for key in [
            NamedKey::ArrowDown,
            NamedKey::ArrowDown,
            NamedKey::ArrowDown,
        ] {
            dialog.key(&Key::Named(key), ModifiersState::empty());
        }
        assert_eq!(dialog.label(dialog.focus), "Warning");
        dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
        assert_eq!(dialog.focus, Control::StatusLevelChoice);
        assert_eq!(dialog.diagnostics.level, StatusLevel::Warn);

        dialog.activate(Control::AgentStateChoice);
        assert!(
            dialog
                .control_order()
                .any(|c| dialog.label(c) == "Waiting for approval")
        );
        dialog.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
        assert_eq!(dialog.focus, Control::ChooseAgentState(AgentState::Idle));
        dialog.key(&Key::Named(NamedKey::Escape), ModifiersState::empty());
        assert_eq!(dialog.focus, Control::AgentStateChoice);
        assert!(
            !dialog
                .control_order()
                .any(|c| dialog.label(c) == "Thinking")
        );
        assert_eq!(dialog.diagnostics.agent.unwrap().1, AgentState::Idle);
    }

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
        assert_eq!(dialog.visible_label(Control::StatusSource, 80), "manual");
        let SettingsAction::Workbench {
            operation: WorkbenchOperation::StatusEdit(_),
            request,
        } = dialog.activate(Control::PublishStatus)
        else {
            panic!("expected publish request");
        };
        assert_eq!(
            dialog.visible_label(Control::StatusLabel, 80),
            "Build is ready"
        );
        assert!(
            matches!(*request, ClientMessage::PublishExternalStatus { workspace_id: Some(id), source, label, .. } if id == workspace && source == "manual" && label == "Build is ready")
        );
        dialog.activate(Control::AgentStateChoice);
        dialog.activate(Control::ChooseAgentState(AgentState::Thinking));
        let SettingsAction::Workbench { request, .. } = dialog.activate(Control::SetAgentStatus)
        else {
            panic!("expected agent update");
        };
        assert!(
            matches!(*request, ClientMessage::SetAgentState { pane_id: Some(id), state: AgentState::Thinking, .. } if id == pane)
        );
    }
}
