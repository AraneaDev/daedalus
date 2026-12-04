use super::Registry;
use crate::workbench::command;
use crate::workbench::runtime::{WidgetInputs, evaluate_widget};
use crate::workbench::store::{Change, RepoLink};
use daedalus_proto::workbench::{
    CommandOutput, NamedAction, WidgetAction, WidgetActionResult, WidgetDefinition, WidgetInstance,
    WidgetResult, WorkbenchState, WorkspaceDocument,
};
use daedalus_proto::{PaneRole, ProtoError, WorkspaceId};

pub(super) enum WidgetEdit {
    Create(WidgetInstance),
    Update(WidgetInstance),
    Duplicate { id: String, new_id: String },
    Remove(String),
    Move { id: String, position: usize },
    Pin { id: String, pinned: bool },
}

impl Registry {
    pub(super) async fn edit_widget(
        &self,
        id: WorkspaceId,
        revision: u64,
        edit: WidgetEdit,
    ) -> Result<Change<WorkbenchState>, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        let _setup = self.lock_initial_workbench_setup(revision == 0).await;
        let mut state = self.workbench(id).await?;
        if state.revision != revision {
            return Ok(Change::Conflict(state));
        }

        let before = state.document.clone();
        let document = &mut state.document;
        match edit {
            WidgetEdit::Create(widget) => {
                self.embed_widget_template(document, &widget).await?;
                document.widgets.push(widget);
            }
            WidgetEdit::Update(widget) => {
                let index = widget_index(document, &widget.id)?;
                self.embed_widget_template(document, &widget).await?;
                document.widgets[index] = widget;
            }
            WidgetEdit::Duplicate { id, new_id } => {
                let index = widget_index(document, &id)?;
                let mut copied = document.widgets[index].clone();
                copied.id = new_id;
                copied.name.push_str(" copy");
                document.widgets.insert(index + 1, copied);
            }
            WidgetEdit::Remove(id) => {
                let index = widget_index(document, &id)?;
                document.widgets.remove(index);
            }
            WidgetEdit::Move { id, position } => {
                if !(1..=document.widgets.len()).contains(&position) {
                    return Err(ProtoError::InvalidRequest(
                        "Position is outside the widget list.".into(),
                    ));
                }
                let index = widget_index(document, &id)?;
                let widget = document.widgets.remove(index);
                document.widgets.insert(position - 1, widget);
            }
            WidgetEdit::Pin { id, pinned } => {
                let index = widget_index(document, &id)?;
                document.widgets[index].pinned = pinned;
            }
        }
        if state.document == before {
            return Ok(Change::Applied(state));
        }
        self.commit_workbench_locked(id, Some(revision), state.document, RepoLink::Keep)
            .await
    }

    async fn embed_widget_template(
        &self,
        document: &mut WorkspaceDocument,
        widget: &WidgetInstance,
    ) -> Result<(), ProtoError> {
        if let Some(id) = widget.template.as_ref()
            && !document.templates.iter().any(|template| template.id == *id)
            && let Some(template) = self
                .workbench_store
                .library()
                .await?
                .templates
                .into_iter()
                .find(|template| template.id == *id)
        {
            document.templates.push(template);
        }
        Ok(())
    }

    #[cfg(all(test, unix))]
    pub(crate) async fn invoke_widget_action(
        &self,
        id: WorkspaceId,
        widget_id: &str,
        action_id: &str,
    ) -> Result<WidgetActionResult, ProtoError> {
        self.invoke_widget_action_tracked(id, widget_id, action_id)
            .await
            .map(|(reply, _)| reply)
    }

    pub(crate) async fn invoke_widget_action_tracked(
        &self,
        id: WorkspaceId,
        widget_id: &str,
        action_id: &str,
    ) -> Result<(WidgetActionResult, bool), ProtoError> {
        self.invoke_widget(id, widget_id, action_id, None).await
    }

    pub(crate) async fn invoke_widget_action_reviewed(
        &self,
        id: WorkspaceId,
        widget_id: &str,
        revision: u64,
        action_id: &str,
    ) -> Result<(WidgetActionResult, bool), ProtoError> {
        self.invoke_widget(id, widget_id, action_id, Some(revision))
            .await
    }

    async fn invoke_widget(
        &self,
        id: WorkspaceId,
        widget_id: &str,
        action_id: &str,
        revision: Option<u64>,
    ) -> Result<(WidgetActionResult, bool), ProtoError> {
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        let state = self.workbench(id).await?;
        if revision.is_some_and(|revision| state.revision != revision) {
            return Err(stale_widget());
        }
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

    #[cfg(all(test, unix))]
    pub(crate) async fn activate_widget(
        &self,
        id: WorkspaceId,
        widget_id: &str,
        revision: u64,
        action_id: Option<&str>,
        size: (u16, u16),
    ) -> Result<WidgetActionResult, ProtoError> {
        self.activate_widget_tracked(id, widget_id, revision, action_id, size)
            .await
            .map(|(reply, _)| reply)
    }

    pub(crate) async fn activate_widget_tracked(
        &self,
        id: WorkspaceId,
        widget_id: &str,
        revision: u64,
        action_id: Option<&str>,
        size: (u16, u16),
    ) -> Result<(WidgetActionResult, bool), ProtoError> {
        let lifecycle = self.lock_workspace_lifecycle(id).await?;
        let state = self.workbench(id).await?;
        if state.revision != revision {
            return Err(stale_widget());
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
    ) -> Result<(WidgetActionResult, bool), ProtoError> {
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
                    .map(|pane| (WidgetActionResult::Pane(pane.id), false))
                    .ok_or_else(|| ProtoError::InvalidRequest(format!("No {role} terminal")));
            }
            WidgetAction::OpenUrl { url } => {
                return Ok((WidgetActionResult::OpenUrl(url.clone()), false));
            }
            WidgetAction::Diff => {
                drop(lifecycle);
                let workspace = self.widget_workspace(id).await?;
                let inputs =
                    WidgetInputs::from([("git".into(), command::git_diff(&workspace.info).await)]);
                return Ok((
                    WidgetActionResult::Output(evaluate_widget(
                        &WidgetDefinition::default(),
                        &inputs,
                        &action.label,
                    )),
                    false,
                ));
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
                    return Ok((WidgetActionResult::RunnerStarted(pane), true));
                }
                return Ok((
                    WidgetActionResult::Output(WidgetResult {
                        label: "Runner started".into(),
                        level: daedalus_proto::StatusLevel::Info,
                        details: Vec::new(),
                        observed_keys: Default::default(),
                        element_values: Default::default(),
                    }),
                    true,
                ));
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
        Ok((
            WidgetActionResult::Output(evaluate_widget(
                &WidgetDefinition::default(),
                &inputs,
                &action.label,
            )),
            true,
        ))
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

fn widget_index(document: &WorkspaceDocument, id: &str) -> Result<usize, ProtoError> {
    document
        .widgets
        .iter()
        .position(|widget| widget.id == id)
        .ok_or_else(|| ProtoError::InvalidRequest(format!("No widget with ID '{id}'")))
}

fn stale_widget() -> ProtoError {
    ProtoError::InvalidRequest(
        "The widgets changed. Review the current button and try again.".into(),
    )
}
