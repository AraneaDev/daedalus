use daedalus_proto::PaneId;

#[derive(Debug, Default)]
pub struct CloseTerminalModalState {
    pub target: Option<PaneId>,
    pub confirm_focused: bool,
    pub submitting: bool,
    submission_error: Option<String>,
    session: u64,
}

impl CloseTerminalModalState {
    pub fn open(&mut self, pane: PaneId) {
        self.session = self.session.wrapping_add(1);
        self.target = Some(pane);
        self.confirm_focused = false;
        self.submitting = false;
        self.submission_error = None;
    }

    pub fn start_submission(&mut self) {
        self.submitting = true;
        self.submission_error = None;
    }

    pub fn fail_submission(&mut self, pane: PaneId, session: u64, message: String) {
        if self.target == Some(pane) && self.session == session && self.submitting {
            self.submitting = false;
            self.confirm_focused = true;
            self.submission_error = Some(message);
        }
    }

    pub fn submission_status(&self) -> Option<(&str, bool)> {
        if self.submitting {
            Some(("Closing terminal…", false))
        } else {
            self.submission_error
                .as_deref()
                .map(|message| (message, true))
        }
    }

    pub fn close(&mut self) {
        self.target = None;
        self.submitting = false;
        self.submission_error = None;
    }

    pub fn session(&self) -> u64 {
        self.session
    }
}
