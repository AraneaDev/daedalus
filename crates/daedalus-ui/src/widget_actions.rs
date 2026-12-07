use super::DaedalusApp;
use daedalus_proto::ClientMessage;
use daedalus_ui::bridge::WorkbenchOperation;
use daedalus_ui::layout::footer::widget_footer_action;
use daedalus_ui::state::ConnectionState;

impl DaedalusApp {
    pub(super) fn activate_widget(&mut self, index: Option<usize>) {
        self.activate_widget_at(index, None);
    }

    pub(super) fn activate_widget_element(&mut self, widget: usize, element: usize) {
        self.activate_widget_at(Some(widget), Some(element));
    }

    fn activate_widget_at(&mut self, index: Option<usize>, element: Option<usize>) {
        let button = index.and_then(|index| {
            let (id, state) = self.state.workbench.as_ref()?;
            if self.state.active_workspace_id != Some(*id) || state.revision == 0 {
                return None;
            }
            let widget = state
                .document
                .widgets
                .get(index)
                .filter(|widget| widget.pinned)?;
            let definition = state.document.widget_definition(widget)?;
            let (_, action_id) = widget_footer_action(definition, element)?;
            let action = action_id.map(str::to_owned);
            Some((*id, state.revision, widget.id.clone(), action))
        });
        let Some((id, revision, widget, action)) = button else {
            self.open_widget_details(index);
            return;
        };
        if self.state.widget_actions_pending() {
            return;
        }
        let (cols, rows) = self.launch_pane_size();
        if self.state.connection != ConnectionState::Connected
            || !self.request_workbench_as(
                id,
                WorkbenchOperation::WidgetButton {
                    widget: widget.clone(),
                    revision,
                    navigation: 0,
                    element,
                },
                ClientMessage::ActivateWidget {
                    workspace_id: id,
                    widget,
                    revision,
                    action,
                    cols,
                    rows,
                },
            )
        {
            self.show_toast("Reconnect to run widget actions.", true);
        }
    }

    pub(super) fn open_widget_details(&mut self, index: Option<usize>) {
        self.open_workspace_settings();
        if !self.state.settings.open {
            return;
        }
        self.state.settings.open_custom_new();
        if let Some((workspace, state)) = &self.state.workbench
            && self.state.active_workspace_id == Some(*workspace)
            && (index.is_none()
                || index.is_some_and(|index| {
                    state
                        .document
                        .widgets
                        .get(index)
                        .is_some_and(|widget| widget.pinned)
                }))
        {
            self.state.settings.output_opener =
                Some(daedalus_ui::state::OutputOpener::WidgetDetails {
                    workspace: *workspace,
                    widget: index.map(|index| state.document.widgets[index].id.clone()),
                });
        }
        if let Some(index) = index {
            self.show_widget_details(index);
        }
        self.request_redraw();
    }

    pub(super) fn show_widget_details(&mut self, index: usize) {
        if self.state.settings.open_widget_report(index) {
            self.state.settings.custom.preview =
                self.state.settings.custom.selected().and_then(|widget| {
                    self.state
                        .widget_results
                        .iter()
                        .find(|snapshot| snapshot.id == widget.id)
                        .map(|snapshot| snapshot.result.clone())
                });
        }
    }
}
