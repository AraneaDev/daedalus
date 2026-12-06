use super::lane_failure::{LaneFailure, settle_one};
use super::{UiCommand, UiEvent, UiEventSink, background_rpc};
use daedalus_proto::{ClientMessage, WorkspaceId};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tokio::task::{AbortHandle, JoinSet};

const MAX_ACTIVE_WORKSPACES: usize = 8;

struct WidgetJob {
    task: AbortHandle,
    manual: bool,
    /// The reply for a manual job whose task panics. A poll has none and stays silent.
    failure: Option<LaneFailure>,
}

pub(super) struct WidgetLane<'a> {
    endpoint: &'a Path,
    auth_token: Option<&'a str>,
    sink: &'a Arc<dyn UiEventSink>,
    jobs: JoinSet<Option<UiEvent>>,
    active: HashMap<WorkspaceId, WidgetJob>,
}

impl<'a> WidgetLane<'a> {
    pub(super) fn new(
        endpoint: &'a Path,
        auth_token: Option<&'a str>,
        sink: &'a Arc<dyn UiEventSink>,
    ) -> Self {
        Self {
            endpoint,
            auth_token,
            sink,
            jobs: JoinSet::new(),
            active: HashMap::new(),
        }
    }

    pub(super) fn has_jobs(&self) -> bool {
        !self.jobs.is_empty()
    }

    pub(super) async fn join_next(&mut self) {
        while let Some(result) = self.jobs.join_next_with_id().await {
            let (id, result) = match result {
                Ok((id, event)) => (id, Ok(event)),
                Err(error) => (error.id(), Err(error)),
            };
            let Some(workspace_id) = self
                .active
                .iter()
                .find_map(|(workspace_id, job)| (job.task.id() == id).then_some(*workspace_id))
            else {
                continue;
            };
            let failure = self
                .active
                .remove(&workspace_id)
                .and_then(|job| job.failure);
            let event = settle_one("widget", result, failure)
                .unwrap_or_else(|failure| failure.and_then(LaneFailure::event));
            if let Some(event) = event {
                self.sink.emit(event);
            }
            return;
        }
    }

    pub(super) fn dispatch(
        &mut self,
        command: &UiCommand,
        prepare: impl FnOnce(ClientMessage) -> ClientMessage,
    ) -> bool {
        let UiCommand::Workbench {
            workspace_id,
            operation,
            request,
        } = command
        else {
            return false;
        };
        let (manual, status) = match request.as_ref() {
            ClientMessage::PreviewWidget { .. } => (true, Some("Running widget preview…")),
            ClientMessage::GetWidgetResults {
                refresh: Some(_), ..
            } => (true, Some("Refreshing widget…")),
            ClientMessage::InvokeWidgetAction { .. } | ClientMessage::ActivateWidget { .. } => {
                (true, None)
            }
            ClientMessage::GetWidgetResults { refresh: None, .. } => (false, None),
            _ => return false,
        };

        let contention = if let Some(job) = self.active.get(workspace_id) {
            if !manual {
                return true;
            }
            if job.manual {
                Some("A widget operation is already running.")
            } else {
                // A manual operation takes precedence over a poll of the same workspace.
                job.task.abort();
                None
            }
        } else if self.active.len() >= MAX_ACTIVE_WORKSPACES {
            Some("The widget operation limit is reached. Try again when an operation finishes.")
        } else {
            None
        };
        if let Some(message) = contention {
            if manual {
                self.sink.emit(UiEvent::Workbench {
                    workspace_id: *workspace_id,
                    operation: operation.clone(),
                    response: Box::new(Err(message.into())),
                });
            }
            return true;
        }
        if let Some(message) = status
            && !matches!(operation, super::WorkbenchOperation::WidgetRefresh { .. })
        {
            self.sink.emit(UiEvent::Toast {
                message: message.into(),
                is_error: false,
            });
        }
        let workspace_id = *workspace_id;
        let operation = operation.clone();
        let request = prepare((**request).clone());
        let endpoint = self.endpoint.to_path_buf();
        let auth_token = self.auth_token.map(str::to_owned);
        let failure = manual.then(|| LaneFailure::Widget {
            workspace_id,
            operation: operation.clone(),
        });
        let task = self.jobs.spawn(async move {
            // Widget execution uses its configured limits. Dropping the lane
            // cancels the outstanding request and its separate connection.
            let response =
                background_rpc::request(&endpoint, auth_token.as_deref(), "widget", request).await;
            // Polling is advisory. A failed poll will be retried by the controller.
            if manual || response.is_ok() {
                Some(UiEvent::Workbench {
                    workspace_id,
                    operation,
                    response: Box::new(response),
                })
            } else {
                None
            }
        });
        self.active.insert(
            workspace_id,
            WidgetJob {
                task,
                manual,
                failure,
            },
        );
        true
    }
}

#[cfg(test)]
mod tests;
