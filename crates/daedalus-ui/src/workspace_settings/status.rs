use super::super::DaedalusApp;
use daedalus_proto::{ClientMessage, PaneId, WorkspaceId};
use daedalus_ui::{
    bridge::{UiCommand, WorkbenchOperation},
    settings::Control,
    state::ConnectionState,
};
use uuid::Uuid;

impl DaedalusApp {
    pub(super) fn published_status_current(
        &self,
        workspace: WorkspaceId,
        source: &Option<String>,
    ) -> bool {
        self.state.settings.open
            && self.state.settings.is_status_page()
            && self.state.settings.widget_workspace == Some(workspace)
            && self.state.active_workspace().is_some_and(|view| {
                view.id == workspace
                    && source.as_ref().map_or_else(
                        || {
                            view.external_statuses
                                .iter()
                                .any(|status| status.sequence.is_none())
                        },
                        |source| {
                            view.external_statuses
                                .iter()
                                .any(|status| status.sequence.is_none() && &status.source == source)
                        },
                    )
            })
    }

    pub(super) fn request_status_update(
        &mut self,
        workspace: WorkspaceId,
        token: Uuid,
        request: Option<ClientMessage>,
    ) {
        let settings = &self.state.settings;
        if !settings.open
            || !settings.is_status_page()
            || settings.widget_workspace != Some(workspace)
            || self.state.active_workspace_id != Some(workspace)
            || settings.status_update_pending()
        {
            return;
        }

        let (success, focus) = match &request {
            Some(ClientMessage::PublishExternalStatus { .. }) => {
                ("Status published.", Control::StatusSource)
            }
            Some(ClientMessage::SetAgentState { .. }) => {
                let focus = if settings.enabled(Control::StatusAgentPane) {
                    Control::StatusAgentPane
                } else {
                    Control::AgentStateChoice
                };
                ("Agent state updated.", focus)
            }
            _ => ("Status cleared.", Control::StatusSource),
        };
        let command = match request {
            Some(request) => UiCommand::Workbench {
                workspace_id: workspace,
                operation: WorkbenchOperation::StatusEdit(token),
                request: Box::new(request),
            },
            None => UiCommand::ClearAllPublishedStatuses {
                workspace_id: workspace,
                token,
            },
        };
        if self.state.connection == ConnectionState::Connected && self.send_command(command) {
            self.state
                .settings
                .start_status_update(workspace, token, success, focus);
        } else {
            self.state
                .settings
                .show_error("Reconnect before updating workspace status.");
        }
    }

    /// Whether the Agent a status edit targets is still the selected, live Agent of the
    /// workspace the status page shows.
    pub(super) fn status_agent_still_valid(
        &self,
        pane_id: Option<PaneId>,
        workspace_id: Option<WorkspaceId>,
    ) -> bool {
        pane_id.is_some_and(|id| {
            self.state.settings.open
                && self.state.settings.is_status_page()
                && self.state.settings.widget_workspace == workspace_id
                && self.state.active_workspace_id == workspace_id
                && self.state.settings.status_agent_selected(id)
                && self.state.panes.get(&id).is_some_and(|pane| {
                    Some(pane.summary.workspace_id) == workspace_id
                        && pane.summary.role == daedalus_proto::PaneRole::Agent
                        && !matches!(
                            pane.summary.status,
                            daedalus_proto::PaneStatus::Exited { .. }
                        )
                })
        })
    }
}
