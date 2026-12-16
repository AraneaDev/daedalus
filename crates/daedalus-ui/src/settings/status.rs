use super::{Control, SettingsAction, SettingsDialog};
use crate::workbench_operation::WorkbenchOperation;
use daedalus_proto::{
    AgentState, ClientMessage, ExternalStatus, PaneId, ResponsePayload, StatusLevel, WorkspaceId,
};
use uuid::Uuid;

fn agent_state_label(state: AgentState) -> &'static str {
    match state {
        AgentState::Idle => "Idle",
        AgentState::Thinking => "Thinking",
        AgentState::WaitingForApproval => "Waiting for approval",
        AgentState::Error => "Error",
    }
}

#[derive(Clone, Debug)]
struct PendingStatusUpdate {
    workspace: WorkspaceId,
    token: Uuid,
    success_message: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct StatusForm {
    source: String,
    label: String,
    detail: String,
    pub(super) level: StatusLevel,
    pub agent: Option<(PaneId, AgentState)>,
    pub(super) agents: Vec<(PaneId, String, AgentState)>,
    statuses: Vec<ExternalStatus>,
    has_scoped_reports: bool,
    needs_agent_choice: bool,
    status_result: Option<Result<&'static str, String>>,
    pending: Option<PendingStatusUpdate>,
}

impl Default for StatusForm {
    fn default() -> Self {
        Self {
            source: "desktop.manual".into(),
            label: String::new(),
            detail: String::new(),
            level: StatusLevel::Info,
            agent: None,
            agents: Vec::new(),
            statuses: Vec::new(),
            has_scoped_reports: false,
            needs_agent_choice: false,
            status_result: None,
            pending: None,
        }
    }
}

impl StatusForm {
    /// A blank form that keeps the in-flight update, so its reply still
    /// reports after the dialog is reopened.
    pub(super) fn reopened(&mut self) -> Self {
        Self {
            pending: self.pending.take(),
            ..Self::default()
        }
    }
}

impl SettingsDialog {
    pub fn status_update_pending(&self) -> bool {
        self.status.pending.is_some()
    }

    pub(super) fn detach_status_feedback(&mut self) {
        if let Some(pending) = &mut self.status.pending {
            pending.success_message = None;
        }
        self.status.status_result = None;
    }

    pub fn start_status_update(
        &mut self,
        workspace: WorkspaceId,
        token: Uuid,
        success_message: &'static str,
        focus: Control,
    ) {
        self.status.pending = Some(PendingStatusUpdate {
            workspace,
            token,
            success_message: Some(success_message),
        });
        self.status.status_result = None;
        self.error = None;
        self.dismiss_picker_outside(focus);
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
        if let Some(pending) = &self.status.pending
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
        let Some(pending) = self.status.pending.take() else {
            return;
        };
        self.revision = self.revision.wrapping_add(1);
        if self.open
            && self.is_status_page()
            && self.widget_workspace == Some(pending.workspace)
            && current_workspace == Some(pending.workspace)
            && let Some(message) = pending.success_message
        {
            self.status.status_result = Some(match response {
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
        if let Some(pending) = &self.status.pending {
            let message = if pending.success_message.is_some() {
                "Updating workspace status…"
            } else {
                "Waiting for the previous status update…"
            };
            return Some((message, false));
        }
        self.status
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
        let panel = &mut self.status;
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
                self.open_picker,
                Some(Control::StatusAgentPane | Control::AgentStateChoice)
            ) {
                self.open_picker = None;
            }
            if matches!(
                self.focus.picker(),
                Some(Control::StatusAgentPane | Control::AgentStateChoice)
            ) || self.focus == Control::SetAgentStatus
            {
                self.focus = Control::StatusSource;
                self.from_end = 0;
                self.select_all = false;
            }
        } else if target_changed && self.open_picker == Some(Control::AgentStateChoice) {
            self.open_picker = None;
            self.focus = Control::AgentStateChoice;
        } else if roster_changed && matches!(self.focus, Control::ChooseStatusAgent(_)) {
            self.focus = Control::StatusAgentPane;
        }
        // Only legacy reports can be edited without publisher credentials.
        let editable = statuses.iter().filter(|s| s.sequence.is_none());
        let has_scoped_reports = statuses.iter().any(|status| status.sequence.is_some());
        let statuses_changed = panel.has_scoped_reports != has_scoped_reports
            || !panel.statuses.iter().eq(editable.clone());
        if statuses_changed {
            panel.has_scoped_reports = has_scoped_reports;
            panel.statuses = editable.cloned().collect();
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

    pub fn status_agent_selected(&self, pane: PaneId) -> bool {
        self.status.agent.is_some_and(|(id, _)| id == pane) && !self.status.needs_agent_choice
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
        self.append_picker_options(&mut rows, StatusLevelChoice);
        rows.push(vec![PublishStatus, ClearStatus]);
        rows.push(vec![StatusAgentHeading]);
        if self.status.agent.is_some() {
            rows.push(vec![StatusAgentPane]);
            self.append_picker_options(&mut rows, StatusAgentPane);
            if self.open_picker == Some(AgentStateChoice) {
                rows.push(vec![AgentStateChoice]);
                self.append_picker_options(&mut rows, AgentStateChoice);
                rows.push(vec![SetAgentStatus]);
            } else {
                rows.push(vec![AgentStateChoice, SetAgentStatus]);
            }
        } else {
            rows.push(vec![StatusNoAgents]);
        }
        rows.push(vec![StatusSourcesHeading]);
        if self.status.statuses.is_empty() {
            rows.push(vec![StatusSourcesEmpty]);
        } else {
            rows.extend(
                (0..self.status.statuses.len()).map(|index| vec![ClearListedStatus(index)]),
            );
            rows.push(vec![ClearAllStatusSources]);
        }
        rows.push(vec![StatusBack, Cancel]);
        rows
    }

    pub(super) fn status_label(&self, control: Control) -> Option<String> {
        use Control::*;
        Some(match control {
            StatusPage => "Workspace status".into(),
            StatusBack => "Back".into(),
            StatusExternalHeading | StatusAgentHeading | StatusSourcesHeading => {
                control.status_heading()?.into()
            }
            StatusSourcesEmpty if self.status.has_scoped_reports => {
                "Only the publisher can clear these reports.".into()
            }
            StatusSourcesEmpty => "No external status has been published.".into(),
            ClearListedStatus(index) => {
                let status = self.status.statuses.get(index)?;
                format!("Clear {} · {}", status.label, status.source)
            }
            ClearAllStatusSources if self.status.has_scoped_reports => {
                "Clear all editable statuses".into()
            }
            ClearAllStatusSources => "Clear all external statuses".into(),
            ChooseStatusAgent(index) => self.status.agents.get(index)?.1.clone(),
            StatusAgentPane => {
                let pane = self.status.agent?.0;
                let label = self
                    .status
                    .agents
                    .iter()
                    .find(|(id, _, _)| *id == pane)
                    .map_or("Agent", |(_, label, _)| label.as_str());
                format!("Agent terminal · {label}")
            }
            StatusNoAgents => "No agent terminal available.".into(),
            StatusSource | StatusLabel | StatusDetail => self.status_value(control)?.into(),
            StatusLevelChoice => format!("Level · {}", self.status.level.label()),
            ChooseStatusLevel(level) => level.label().into(),
            PublishStatus => "Publish status".into(),
            ClearStatus => "Clear source".into(),
            AgentStateChoice => self.status.agent.map_or_else(
                || "Agent state".into(),
                |(_, value)| format!("Agent state · {}", agent_state_label(value)),
            ),
            ChooseAgentState(state) => agent_state_label(state).into(),
            SetAgentStatus => "Set agent state".into(),
            _ => return None,
        })
    }

    pub(super) fn status_field(&mut self, control: Control) -> Option<&mut String> {
        use Control::*;
        let panel = &mut self.status;
        Some(match control {
            StatusSource => &mut panel.source,
            StatusLabel => &mut panel.label,
            StatusDetail => &mut panel.detail,
            _ => return None,
        })
    }

    pub(super) fn status_value(&self, control: Control) -> Option<&str> {
        use Control::*;
        let panel = &self.status;
        Some(match control {
            StatusSource => &panel.source,
            StatusLabel => &panel.label,
            StatusDetail => &panel.detail,
            _ => return None,
        })
    }

    pub(super) fn status_enabled(&self, control: Control) -> bool {
        use Control::*;
        let panel = &self.status;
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
            StatusExternalHeading
            | StatusAgentHeading
            | StatusNoAgents
            | StatusSourcesHeading
            | StatusSourcesEmpty => false,
            StatusAgentPane => {
                panel.agents.len() > 1
                    || panel.needs_agent_choice
                    || self.open_picker == Some(StatusAgentPane)
            }
            ChooseStatusAgent(index) => {
                self.open_picker == Some(StatusAgentPane) && index < panel.agents.len()
            }
            ChooseStatusLevel(_) => self.open_picker == Some(StatusLevelChoice),
            ChooseAgentState(_) => {
                self.open_picker == Some(AgentStateChoice) && panel.agent.is_some()
            }
            ClearListedStatus(index) => index < panel.statuses.len(),
            ClearAllStatusSources => !panel.statuses.is_empty(),
            AgentStateChoice => panel.agent.is_some(),
            SetAgentStatus => panel.agent.is_some() && !panel.needs_agent_choice,
            _ => true,
        }
    }

    pub(super) fn status_command(&mut self, control: Control) -> SettingsAction {
        use Control::*;
        let panel = &mut self.status;
        let request = match control {
            StatusLevelChoice | StatusAgentPane | AgentStateChoice => {
                self.toggle_picker(control);
                return SettingsAction::None;
            }
            ChooseStatusLevel(level) => {
                panel.level = level;
                self.finish_picker_choice(StatusLevelChoice);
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
                self.finish_picker_choice(StatusAgentPane);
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
                self.finish_picker_choice(AgentStateChoice);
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
        dialog.status.agent = Some((PaneId::new(), AgentState::Idle));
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
        assert_eq!(dialog.status.level, StatusLevel::Warn);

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
        assert_eq!(dialog.status.agent.unwrap().1, AgentState::Idle);
    }

    #[test]
    fn diagnostics_status_forms_target_the_reviewed_workspace_and_agent() {
        let mut dialog = SettingsDialog::default();
        let workspace = WorkspaceId::new();
        let pane = PaneId::new();
        dialog.widget_workspace = Some(workspace);
        dialog.status.agent = Some((pane, AgentState::Idle));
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
