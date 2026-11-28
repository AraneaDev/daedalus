use super::Registry;
use crate::workbench::command;
use crate::workbench::runtime::{WidgetInputs, evaluate_widget};
use daedalus_proto::workbench::{
    CommandOutput, NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetResult,
    WorkspaceDocument,
};
use daedalus_proto::{PaneRole, ProtoError, WorkspaceId};

impl Registry {
    pub(crate) async fn invoke_widget_action(
        &self,
        id: WorkspaceId,
        widget_id: &str,
        action_id: &str,
    ) -> Result<WidgetActionResult, ProtoError> {
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        let state = self.workbench(id).await?;
        let definition = widget_definition(&state.document, widget_id)?;
        let action = definition
            .actions
            .iter()
            .find(|action| action.id == action_id)
            .ok_or_else(|| {
                ProtoError::InvalidRequest(format!("No action with ID '{action_id}'"))
            })?;
        self.execute_widget_action(id, action, lifecycle, None)
            .await
    }

    pub(crate) async fn activate_widget(
        &self,
        id: WorkspaceId,
        widget_id: &str,
        revision: u64,
        action_id: Option<&str>,
        size: (u16, u16),
    ) -> Result<WidgetActionResult, ProtoError> {
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        let state = self.workbench(id).await?;
        if state.revision != revision {
            return Err(ProtoError::InvalidRequest(
                "The widgets changed. Review the current button and try again.".into(),
            ));
        }
        let definition = widget_definition(&state.document, widget_id)?;
        let action = match action_id {
            Some(id) => definition
                .display
                .elements
                .iter()
                .position(|element| element.action_id() == Some(id))
                .and_then(|index| definition.element_action(index))
                .ok_or_else(|| {
                    ProtoError::InvalidRequest(format!("No button action with ID '{id}'"))
                })?,
            None => definition.primary_action().ok_or_else(|| {
                ProtoError::InvalidRequest("This widget has no primary action.".into())
            })?,
        };
        self.execute_widget_action(id, action, lifecycle, Some(size))
            .await
    }

    async fn execute_widget_action(
        &self,
        id: WorkspaceId,
        action: &NamedAction,
        lifecycle: tokio::sync::OwnedMutexGuard<()>,
        button_size: Option<(u16, u16)>,
    ) -> Result<WidgetActionResult, ProtoError> {
        let spec = match &action.action {
            WidgetAction::Terminal { role } | WidgetAction::Logs { role } => {
                drop(lifecycle);
                return self
                    .widget_workspace(id)
                    .await?
                    .info
                    .panes
                    .iter()
                    .rev()
                    .find(|pane| pane.role == *role)
                    .map(|pane| WidgetActionResult::Pane(pane.id))
                    .ok_or_else(|| ProtoError::InvalidRequest(format!("No {role} terminal")));
            }
            WidgetAction::OpenUrl { url } => return Ok(WidgetActionResult::OpenUrl(url.clone())),
            WidgetAction::Diff => {
                drop(lifecycle);
                let workspace = self.widget_workspace(id).await?;
                let inputs =
                    WidgetInputs::from([("git".into(), command::git_diff(&workspace.info).await)]);
                return Ok(WidgetActionResult::Output(evaluate_widget(
                    &WidgetDefinition::default(),
                    &inputs,
                    &action.label,
                )));
            }
            WidgetAction::Command {
                command,
                run_in_runner: false,
            } => command.clone(),
            WidgetAction::Command {
                command,
                run_in_runner: true,
            } => {
                let (cols, rows) = button_size.unwrap_or((120, 36));
                let pane = self
                    .install_pane(
                        id,
                        PaneRole::Runner,
                        Some(command.argv.clone()),
                        None,
                        cols,
                        rows,
                        Default::default(),
                        None,
                        false,
                        None,
                    )
                    .await?;
                if button_size.is_some() {
                    return Ok(WidgetActionResult::RunnerStarted(pane));
                }
                return Ok(WidgetActionResult::Output(WidgetResult {
                    label: "Runner started".into(),
                    level: daedalus_proto::StatusLevel::Info,
                    details: Vec::new(),
                    element_values: Default::default(),
                }));
            }
        };
        drop(lifecycle);
        let workspace = self.widget_workspace(id).await?;
        let fields = command::run(
            &workspace.info,
            &spec,
            &CommandOutput::Text { contains: None },
        )
        .await;
        let inputs = WidgetInputs::from([("command".into(), fields)]);
        Ok(WidgetActionResult::Output(evaluate_widget(
            &WidgetDefinition::default(),
            &inputs,
            &action.label,
        )))
    }
}

fn widget_definition<'a>(
    document: &'a WorkspaceDocument,
    widget_id: &str,
) -> Result<&'a WidgetDefinition, ProtoError> {
    document
        .widgets
        .iter()
        .find(|widget| widget.id == widget_id)
        .and_then(|widget| document.widget_definition(widget))
        .ok_or_else(|| ProtoError::InvalidRequest(format!("No widget with ID '{widget_id}'")))
}
