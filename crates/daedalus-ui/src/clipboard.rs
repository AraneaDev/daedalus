use super::DaedalusApp;

impl DaedalusApp {
    fn ensure_clipboard(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.clipboard.is_none() {
            let cb =
                arboard::Clipboard::new().map_err(|err| format!("Clipboard unavailable: {err}"))?;
            self.clipboard = Some(cb);
        }
        Ok(self.clipboard.as_mut().expect("clipboard initialized"))
    }

    pub(super) fn read_clipboard_text(&mut self) -> Result<String, String> {
        self.ensure_clipboard()?
            .get_text()
            .map_err(|error| format!("Failed to read clipboard: {error}"))
    }

    pub(super) fn write_clipboard_text(&mut self, text: String) -> Result<(), String> {
        self.ensure_clipboard()?
            .set_text(text)
            .map_err(|error| format!("Failed to copy to clipboard: {error}"))
    }

    pub(super) fn clipboard_text(&mut self) -> Option<String> {
        match self.read_clipboard_text() {
            Ok(text) => (!text.is_empty()).then_some(text),
            Err(err) => {
                self.show_toast(err, true);
                None
            }
        }
    }
}
