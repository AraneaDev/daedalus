use super::DaedalusApp;
use daedalus_proto::{PaneId, PaneStatus};
use daedalus_ui::{
    bridge::UiCommand,
    state::{ConnectionState, ImageUpload, SessionAction},
};
use std::{io::Read, path::Path, sync::Arc};

pub(super) const MAX_BYTES: u64 = 1024 * 1024;

// Review a bounded, immutable copy. The daemon fully decodes it before writing or pasting.
fn read_png(path: &Path) -> Result<Vec<u8>, &'static str> {
    let invalid = "Select a PNG of at most 1 MiB.";
    let meta = path.metadata().map_err(|_| "Cannot inspect this file.")?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(invalid);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| "Cannot open this file.")?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read this file.")?;
    if bytes.len() as u64 > MAX_BYTES
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || !bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
    {
        return Err(invalid);
    }
    Ok(bytes)
}

impl DaedalusApp {
    pub(super) fn pick_terminal_image(&mut self, pane: PaneId, navigation: u64) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Select PNG to upload")
            .add_filter("PNG", &["png"]);
        if let Some(window) = self.window.as_deref() {
            dialog = dialog.set_parent(window);
        }
        if let Some(path) = dialog.pick_file() {
            self.review_terminal_image(pane, navigation, &path);
        }
    }

    pub(super) fn review_terminal_image(&mut self, pane: PaneId, navigation: u64, path: &Path) {
        let png = match read_png(path) {
            Ok(bytes) => bytes,
            Err(message) => {
                self.show_toast(message, true);
                return;
            }
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.review_png(pane, navigation, &name, png);
    }

    pub(super) fn review_png(&mut self, pane: PaneId, navigation: u64, name: &str, png: Vec<u8>) {
        let Some(session) = self.state.daemon_features.image_session else {
            self.show_toast("Image paste is unavailable for this terminal.", true);
            return;
        };
        let Some(ws) = self.state.active_workspace() else {
            return;
        };
        let Some(terminal_name) = self.state.terminal_label(pane) else {
            return;
        };
        let host = self.state.remote_host.as_deref().unwrap_or("local daemon");
        let choices = [
            (Some(false), "Cancel".into()),
            (None, format!("File · {name}")),
            (None, format!("Host · {host}")),
            (None, format!("Workspace · {} · {}", ws.id.short(), ws.name)),
            (None, ws.id.to_string()),
            (
                None,
                format!("Terminal · {} · {terminal_name}", pane.short()),
            ),
            (None, pane.to_string()),
            (
                Some(true),
                format!(
                    "Upload and paste path · {} / {}",
                    ws.id.short(),
                    pane.short()
                ),
            ),
        ];
        let upload = ImageUpload {
            workspace: ws.id,
            remote_host: self.state.remote_host.clone(),
            workspace_name: ws.name.clone(),
            terminal_name,
            session,
            pane,
            navigation,
            png,
        };
        self.open_session_choices(
            choices
                .into_iter()
                .map(|(confirm, label)| SessionAction::ImageReview { confirm, label })
                .collect(),
        );
        self.state.action_palette.image_upload = Some(Arc::new(upload));
    }

    pub(super) fn confirm_terminal_image(&mut self, selected: usize) {
        let Some(SessionAction::ImageReview {
            confirm: Some(confirm),
            ..
        }) = self
            .state
            .action_palette
            .session_actions
            .as_ref()
            .and_then(|rows| rows.get(selected))
        else {
            return;
        };
        let confirm = *confirm;
        let Some(upload) = self.state.action_palette.image_upload.take() else {
            return;
        };
        self.state.action_palette.close();
        self.request_redraw();
        if !confirm {
            return;
        }
        let pane_id = upload.pane;
        if self.state.terminal_input_notice().is_some()
            || self.state.remote_host != upload.remote_host
            || self.state.connection != ConnectionState::Connected
            || self.state.daemon_features.image_session != Some(upload.session)
            || !self
                .state
                .launch_selection_is_current(upload.workspace, upload.navigation)
            || self
                .state
                .active_workspace()
                .is_none_or(|ws| ws.name != upload.workspace_name || !ws.panes.contains(&pane_id))
            || self.state.focused_pane_id() != Some(pane_id)
            || self.state.terminal_label(pane_id).as_ref() != Some(&upload.terminal_name)
            || self.state.panes.get(&pane_id).is_none_or(|p| {
                p.summary.workspace_id != upload.workspace
                    || matches!(p.summary.status, PaneStatus::Exited { .. })
            })
        {
            self.show_toast("The destination changed. Choose the PNG again.", true);
            return;
        }
        if !self.send_command(UiCommand::PasteImage(upload)) {
            self.show_toast("Reconnect to paste the PNG path.", true);
        }
    }
}
