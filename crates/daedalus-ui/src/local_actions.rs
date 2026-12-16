use crate::DaedalusApp;
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::actions_v2::client_local::{
    Completion, Failure, MAX_TEXT_BYTES, Output, Prompt, valid_basename,
};
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::links::{DetectedLink, open_link};
use daedalus_ui::local_document;
use std::path::Path;

impl DaedalusApp {
    pub(super) fn scroll_local_prompt(&mut self, lines: isize) {
        if self.state.local_prompt.scroll_by(lines) {
            self.request_redraw();
        }
    }

    pub(super) fn decide_local_action(&mut self, approval_id: uuid::Uuid, approved: bool) {
        if self
            .state
            .local_prompt
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.approval_id == approval_id)
        {
            self.state.local_prompt.clear();
            if !self.send_command(UiCommand::DecideLocalAction {
                approval_id,
                approved,
            }) {
                self.show_toast("The local request is no longer available.", true);
            }
            self.request_redraw();
        }
    }

    pub(super) fn run_local_action(&mut self, prompt: Prompt) {
        let alert = matches!(prompt.request, ActionRequest::NotificationShow { .. });
        let outcome = match self.perform_local_action(prompt.request) {
            Ok(Some(output)) => Completion::Completed(output),
            Ok(None) => Completion::Cancelled,
            Err(error) => {
                if alert {
                    self.custom_alert_feedback(failure_message(error), true);
                } else {
                    self.show_toast(failure_message(error), true);
                }
                Completion::Failed(error)
            }
        };
        if !self.send_command(UiCommand::FinishLocalAction {
            approval_id: prompt.approval_id,
            outcome,
        }) {
            self.show_toast("The daemon did not confirm the local action result.", true);
        }
    }

    fn perform_local_action(&mut self, request: ActionRequest) -> Result<Option<Output>, Failure> {
        let output = match request {
            ActionRequest::NotificationShow {
                event_id,
                title,
                body,
                corner,
                sound,
            } => {
                if self.machines.background
                    || !self.custom_alert(&event_id, &title, &body, corner.as_deref(), sound)
                {
                    return Err(Failure::Unavailable);
                }
                Output::Done
            }
            ActionRequest::FeedbackDraft { origin, text } => {
                if self.machines.background || !self.review_feedback(&origin, &text) {
                    return Err(Failure::Unavailable);
                }
                Output::Done
            }
            ActionRequest::PaneView {
                workspace_id,
                pane_id,
                revision,
                zoom,
            } => {
                if self.machines.background
                    || self.state.active_workspace_id != Some(workspace_id)
                    || !self.state.task_membership_verified(workspace_id)
                    || self.state.terminal_input_notice().is_some()
                    || self
                        .state
                        .tasks()
                        .is_none_or(|tasks| tasks.revision != revision)
                    || self.state.task_of(pane_id).is_none()
                    || self.state.parked(pane_id)
                    || self.state.return_target().is_some()
                    || self.state.has_input_overlay()
                    || self.state.agent_board_visible()
                {
                    return Err(Failure::Unavailable);
                }
                let pane = &self
                    .state
                    .panes
                    .get(&pane_id)
                    .ok_or(Failure::Unavailable)?
                    .summary;
                if pane.workspace_id != workspace_id
                    || matches!(pane.status, daedalus_proto::PaneStatus::Exited { .. })
                {
                    return Err(Failure::Unavailable);
                }
                self.state.select_session(workspace_id, pane.role, pane_id);
                if self.state.focused_pane_id() != Some(pane_id) {
                    return Err(Failure::Unavailable);
                }
                if zoom.is_some_and(|value| value != self.state.zoomed()) {
                    self.state.toggle_zoom();
                }
                self.pointer.retire_selection_gestures(&self.state);
                self.schedule_resize_flush();
                self.request_redraw();
                Output::Done
            }
            ActionRequest::ClipboardReadText {} => {
                let text = self
                    .read_clipboard_text()
                    .map_err(|_| Failure::Unavailable)?;
                if text.len() > MAX_TEXT_BYTES {
                    return Err(Failure::TooLarge);
                }
                Output::ClipboardText { text }
            }
            ActionRequest::ClipboardWriteText { text } => {
                if text.len() > MAX_TEXT_BYTES {
                    return Err(Failure::TooLarge);
                }
                self.write_clipboard_text(text)
                    .map_err(|_| Failure::Unavailable)?;
                Output::Done
            }
            ActionRequest::PickOpen { kind } => {
                let Some(path) = self.toml_dialog(kind.label()).pick_file() else {
                    return Ok(None);
                };
                let basename = toml_basename(&path)?.to_owned();
                let text =
                    local_document::read_text(&path, Some(MAX_TEXT_BYTES)).map_err(file_error)?;
                Output::SelectedFile { basename, text }
            }
            ActionRequest::PickSave {
                kind,
                basename,
                text,
            } => {
                if !valid_basename(&basename) {
                    return Err(Failure::InvalidFile);
                }
                if text.len() > MAX_TEXT_BYTES {
                    return Err(Failure::TooLarge);
                }
                let Some(path) = self
                    .toml_dialog(kind.label())
                    .set_file_name(basename)
                    .save_file()
                else {
                    return Ok(None);
                };
                toml_basename(&path)?;
                local_document::write_text(&path, &text).map_err(file_error)?;
                Output::Done
            }
            ActionRequest::OpenUrl { url } => {
                self.open_local_link(&DetectedLink::Url(url))
                    .map_err(|_| Failure::Io)?;
                Output::Done
            }
            ActionRequest::OpenEditor { path, line, column } => {
                // The desktop and daemon may run on different platforms.
                if !path.is_absolute() {
                    return Err(Failure::InvalidFile);
                }
                let path = daedalus_proto::strip_windows_verbatim_prefix(
                    path.canonicalize().map_err(|_| Failure::InvalidFile)?,
                );
                if !path.is_file() || path.to_str().is_none() {
                    return Err(Failure::InvalidFile);
                }
                self.open_local_link(&DetectedLink::File {
                    path,
                    line: line.or(column.map(|_| 1)),
                    col: column,
                })
                .map_err(|_| Failure::Io)?;
                Output::Done
            }
            _ => return Err(Failure::Unavailable),
        };
        Ok(Some(output))
    }

    pub(super) fn toml_dialog(&self, label: &str) -> rfd::FileDialog {
        let mut dialog = rfd::FileDialog::new()
            .set_title(label)
            .add_filter(label, &["toml"]);
        if let Some(window) = self.window.as_deref() {
            dialog = dialog.set_parent(window);
        }
        dialog
    }

    pub(super) fn open_local_link(&self, link: &DetectedLink) -> std::io::Result<()> {
        open_link(link, self.ui_config.editor.as_deref())
    }
}

fn toml_basename(path: &Path) -> Result<&str, Failure> {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| valid_basename(name))
        .ok_or(Failure::InvalidFile)
}

fn file_error(error: std::io::Error) -> Failure {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => Failure::PermissionDenied,
        std::io::ErrorKind::FileTooLarge => Failure::TooLarge,
        std::io::ErrorKind::InvalidData => Failure::InvalidText,
        std::io::ErrorKind::InvalidInput => Failure::InvalidFile,
        _ => Failure::Io,
    }
}

fn failure_message(error: Failure) -> &'static str {
    match error {
        Failure::PermissionDenied => "Permission to complete the local action was denied.",
        Failure::Unavailable => "The local clipboard or control is unavailable.",
        Failure::InvalidFile => "Choose a regular file of the requested type.",
        Failure::InvalidText => "The selected file is not UTF-8.",
        Failure::TooLarge => "The local text exceeds 256 KiB.",
        Failure::Io => "The local action could not be completed.",
    }
}
