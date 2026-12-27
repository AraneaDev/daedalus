use super::{ConnectionState, DaedalusApp, UiCommand};
use daedalus_proto::rpc::InboxCredential;
use daedalus_ui::state::inbox::ReadError;
use winit::keyboard::{Key, NamedKey};

impl DaedalusApp {
    pub(super) fn poll_reads(&mut self, refresh: bool) {
        if self.state.connection != ConnectionState::Connected {
            return;
        }
        use daedalus_proto::rpc::InboxRead;
        for command in self
            .state
            .inbox
            .reads
            .requests(&self.state.workspaces, refresh)
        {
            let UiCommand::InboxRead {
                ticket,
                request: InboxRead::List { workspace_id } | InboxRead::Mark { workspace_id, .. },
                ..
            } = command
            else {
                unreachable!()
            };
            if !self.send_command(command) {
                self.state
                    .inbox
                    .reads
                    .receive(workspace_id, ticket, Err(ReadError::Unavailable));
            }
        }
    }

    pub(crate) fn inbox_password_text(&mut self, text: &str) -> bool {
        if self.state.action_palette.inbox_sign_in_cancelled {
            return true;
        }
        let Some(key) = &mut self.state.action_palette.inbox_password else {
            return false;
        };
        let text = text.trim();
        if key.0.len() + text.len() <= 43
            && text
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        {
            key.0.push_str(text);
            self.request_redraw();
        }
        true
    }

    pub(crate) fn inbox_read_key(&mut self, key: &Key, text: Option<&str>, repeat: bool) -> bool {
        if !self.state.action_palette.inbox {
            return false;
        }
        let was_masked = self.state.action_palette.inbox_password.is_some();
        let palette = &mut self.state.action_palette;
        if let Some(password) = &mut palette.inbox_password {
            match key {
                Key::Named(NamedKey::Escape) => {
                    palette.inbox_sign_in_cancelled = false;
                    palette.inbox_password = None;
                }
                _ if palette.inbox_sign_in_cancelled => return true,
                Key::Named(NamedKey::Enter) if !repeat => {
                    let password = palette.inbox_password.take().unwrap();
                    self.state.inbox.reads.sign_in(password);
                    self.poll_reads(true);
                }
                Key::Named(NamedKey::Backspace) => {
                    password.0.pop();
                }
                _ if self.form_paste_key(key) => {
                    if !repeat && let Some(value) = self.form_clipboard() {
                        self.inbox_password_text(&value);
                    }
                }
                _ if !self.modifiers.control_key() && !self.modifiers.super_key() => {
                    if let Some(text) = text {
                        self.inbox_password_text(text);
                    }
                }
                _ => {}
            }
        } else if self.modifiers.is_empty() {
            match key {
                Key::Named(NamedKey::F2) if !repeat && self.state.inbox.reads.can_sign_in() => {
                    palette.inbox_password = Some(InboxCredential(String::new()));
                    palette.query_focused = true;
                }
                Key::Named(NamedKey::F3) if !repeat => {
                    self.state.inbox.reads.toggle();
                    self.poll_reads(true);
                }
                Key::Named(NamedKey::F4) if !repeat => self.state.inbox.reads.sign_out(),
                _ => return false,
            }
        } else {
            return false;
        }
        if was_masked != self.state.action_palette.inbox_password.is_some() {
            self.invalidate_input();
        }
        self.state.inbox.opening = None;
        self.state.inbox.notice = None;
        self.state.inbox.pending_agent = None;
        self.state.refresh_command_palette();
        self.request_redraw();
        true
    }
}
