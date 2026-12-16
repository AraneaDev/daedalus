use super::DaedalusApp;
use daedalus_ui::links::{DetectedLink, open_link};
use daedalus_ui::state::ActiveOverlay;
use daedalus_ui::state::feedback::{Control, DESTINATION, Draft, Layout};
use winit::keyboard::{Key, NamedKey};

impl DaedalusApp {
    pub(super) fn review_feedback(&mut self, origin: &str, text: &str) -> bool {
        if self.state.has_input_overlay() {
            return false;
        }
        let Some(draft) = Draft::new(origin, text) else {
            return false;
        };
        self.invalidate_input();
        self.pointer.end_drag();
        self.pointer.awaiting_paint = self.renderer.is_some();
        self.state.feedback = Some(draft);
        self.request_redraw();
        true
    }

    pub(super) fn feedback_key(&mut self, key: &Key, text: Option<&str>, repeat: bool) {
        let layout = self.viewport_metrics().map_or_else(
            || Layout::new(900., 600., 1.),
            |m| Layout::new(m.size.width as f32, m.size.height as f32, m.scale_factor),
        );
        let shift = self.modifiers.shift_key();
        let primary = if cfg!(target_os = "macos") {
            self.modifiers.super_key()
        } else {
            self.modifiers.control_key()
        };
        let Some(draft) = self.state.feedback.as_mut() else {
            return;
        };
        match key {
            Key::Named(NamedKey::Escape) => self.activate_feedback(Control::Cancel),
            Key::Character(c)
                if primary && c.eq_ignore_ascii_case("a") && draft.focus == Control::Editor =>
            {
                draft.select_all()
            }
            Key::Character(c)
                if primary && c.eq_ignore_ascii_case("v") && draft.focus == Control::Editor =>
            {
                let text = self.read_clipboard_text();
                if let Some(draft) = &mut self.state.feedback {
                    match text {
                        Ok(text) => draft.insert(&text.replace("\r\n", "\n")),
                        Err(_) => draft.notice = Some("Clipboard unavailable."),
                    }
                }
            }
            _ if primary || self.modifiers.alt_key() || self.modifiers.super_key() => return,
            Key::Named(NamedKey::Tab) if !repeat => draft.cycle(shift),
            Key::Named(NamedKey::Enter | NamedKey::Space)
                if draft.focus != Control::Editor && !repeat =>
            {
                let control = draft.focus;
                self.activate_feedback(control);
            }
            _ if draft.focus != Control::Editor => return,
            Key::Named(NamedKey::Space) => draft.insert(" "),
            Key::Named(named) => draft.edit(*named, shift, &layout),
            _ => {
                if let Some(value) = text.or_else(|| key.to_text()) {
                    draft.insert(value);
                }
            }
        }
        self.request_redraw();
    }

    pub(super) fn activate_feedback(&mut self, control: Control) {
        self.confirm_feedback(control, |url| {
            open_link(&DetectedLink::Url(url.into()), None)
        });
        self.request_redraw();
    }

    pub(super) fn confirm_feedback(
        &mut self,
        control: Control,
        open: impl FnOnce(&'static str) -> std::io::Result<()>,
    ) {
        if self.state.active_overlay() != Some(ActiveOverlay::Feedback) {
            return;
        }
        let Some(mut draft) = self.state.feedback.take() else {
            return;
        };
        match control {
            Control::Cancel => {
                self.invalidate_input();
                return;
            }
            Control::Editor => draft.focus = Control::Editor,
            Control::Copy | Control::Open => {
                // Keep untrusted draft text out of browser history and opener arguments.
                draft.focus = Control::Editor;
                draft.notice = Some(if draft.text().trim().is_empty() {
                    "Enter feedback before copying."
                } else if self.write_clipboard_text(draft.text().to_owned()).is_err() {
                    "Clipboard unavailable. Draft retained."
                } else if control == Control::Copy {
                    "Copied. Paste into a GitHub issue when ready."
                } else if open(DESTINATION).is_err() {
                    "Copied. Could not open GitHub. Try again later."
                } else {
                    self.invalidate_input();
                    self.show_toast("Feedback copied. Paste and submit on GitHub.", false);
                    return;
                });
            }
        }
        self.state.feedback = Some(draft);
    }
}
