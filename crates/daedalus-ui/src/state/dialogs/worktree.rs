use crate::bridge::WorktreeReview;
use crate::state::remove_last_grapheme;
use daedalus_proto::actions_v2::BranchIntent;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorktreeControl {
    #[default]
    Branch,
    Intent,
    Base,
    Path,
    Checkouts,
    Cancel,
    Create,
}

/// State of the centered "New Git Worktree" branch-input modal (`Ctrl+Shift+W` / `+ Worktree`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorktreeModalState {
    session: u64,
    pub open: bool,
    pub branch_input: String,
    pub base_input: String,
    pub path_input: String,
    preview_ticket: u64,
    preview: Option<Result<WorktreeReview, String>>,
    preview_label: Option<String>,
    pub intent: Option<BranchIntent>,
    pub focus: WorktreeControl,
    pub repository: Option<std::path::PathBuf>,
    pub source_branch: Option<String>,
    show_missing_branch: bool,
    pub submitting: bool,
    submission_error: Option<String>,
    pub worktrees: Vec<daedalus_proto::GitWorktreeInfo>,
    pub discovery_pending: bool,
    pub discovery_error: Option<String>,
    pub worktree_index: usize,
    pub checkout_scroll: usize,
}

impl WorktreeModalState {
    pub fn target_fields(&self) -> [(WorktreeControl, &'static str, &str, &'static str); 2] {
        [
            (
                WorktreeControl::Base,
                "Base ref",
                &self.base_input,
                if self.branch_intent() == BranchIntent::Create {
                    "HEAD"
                } else {
                    "Leave blank"
                },
            ),
            (
                WorktreeControl::Path,
                "Exact path on host",
                &self.path_input,
                "Default destination",
            ),
        ]
    }

    pub const BRANCH_INTENTS: [BranchIntent; 2] = [BranchIntent::Create, BranchIntent::Existing];

    pub fn branch_intent(&self) -> BranchIntent {
        self.intent.unwrap_or(BranchIntent::Create)
    }

    pub fn branch_intent_label(intent: BranchIntent) -> &'static str {
        match intent {
            BranchIntent::Create => "Create a new branch",
            BranchIntent::Existing => "Use an existing branch",
        }
    }

    pub fn repository_context(&self) -> Option<String> {
        let repository = self
            .repository
            .as_ref()
            .filter(|path| !path.as_os_str().is_empty());
        match (&self.source_branch, repository) {
            (Some(branch), Some(path)) => {
                Some(format!("Current branch {branch} · {}", path.display()))
            }
            (Some(branch), None) => Some(format!("Current branch {branch}")),
            (None, Some(path)) => Some(path.display().to_string()),
            (None, None) => None,
        }
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn open(&mut self) {
        self.session += 1;
        self.invalidate_preview();
        self.base_input.clear();
        self.path_input.clear();
        self.open = true;
        self.branch_input.clear();
        self.source_branch = None;
        self.show_missing_branch = false;
        self.intent = None;
        self.focus = WorktreeControl::Branch;
        self.worktrees.clear();
        self.discovery_pending = false;
        self.discovery_error = None;
        self.submitting = false;
        self.submission_error = None;
        self.reset_checkouts();
    }

    pub fn selected_worktree(&self) -> Option<&daedalus_proto::GitWorktreeInfo> {
        self.worktrees.get(self.worktree_index)
    }

    pub fn reset_checkouts(&mut self) {
        self.worktree_index = 0;
        self.checkout_scroll = 0;
    }

    pub fn worktree_status(&self) -> &'static str {
        if self.discovery_pending {
            "Discovering worktrees…"
        } else if self.discovery_error.is_some() {
            "Retry loading checkouts"
        } else {
            "No worktrees found."
        }
    }

    pub fn cycle_focus(
        &mut self,
        backwards: bool,
        target_enabled: bool,
        checkouts_enabled: bool,
        create_enabled: bool,
    ) {
        let available: Vec<_> = [
            Some(WorktreeControl::Branch),
            Some(WorktreeControl::Intent),
            target_enabled.then_some(WorktreeControl::Base),
            target_enabled.then_some(WorktreeControl::Path),
            checkouts_enabled.then_some(WorktreeControl::Checkouts),
            Some(WorktreeControl::Cancel),
            create_enabled.then_some(WorktreeControl::Create),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.focus = match available.iter().position(|&control| control == self.focus) {
            Some(index) if backwards => available[(index + available.len() - 1) % available.len()],
            Some(index) => available[(index + 1) % available.len()],
            None if backwards => WorktreeControl::Cancel,
            None => WorktreeControl::Branch,
        };
    }

    pub fn target(&self, parent: Option<std::path::PathBuf>) -> daedalus_proto::WorktreeTarget {
        daedalus_proto::WorktreeTarget {
            base: (!self.base_input.is_empty()).then(|| self.base_input.clone()),
            path: (!self.path_input.is_empty()).then(|| self.path_input.clone().into()),
            parent: if self.path_input.is_empty() {
                parent
            } else {
                None
            },
            intent: self.branch_intent(),
        }
    }

    pub fn invalidate_preview(&mut self) {
        self.preview_ticket += 1;
        self.preview = None;
        self.preview_label = None;
    }

    pub fn begin_preview(&mut self) -> u64 {
        self.invalidate_preview();
        self.submission_error = None;
        self.preview_label = Some(if self.branch_input.trim().is_empty() {
            "Enter a branch to preview the destination".into()
        } else {
            "Checking destination…".into()
        });
        self.preview_ticket
    }

    pub fn finish_preview(&mut self, ticket: u64, result: Result<WorktreeReview, String>) {
        if self.open && ticket == self.preview_ticket {
            self.preview_label = result.as_ref().ok().map(|review| match review {
                WorktreeReview::Destination(destination) => {
                    format!("Destination · {}", destination.expected.display())
                }
                WorktreeReview::Target { preview, .. } => {
                    format!("Destination · {}", preview.path.display())
                }
            });
            self.preview = Some(result);
        }
    }

    pub fn review(&self) -> Option<&WorktreeReview> {
        self.preview.as_ref()?.as_ref().ok()
    }

    pub fn commit(&self) -> Option<&str> {
        match self.review()? {
            WorktreeReview::Target { preview, .. } => Some(&preview.commit),
            WorktreeReview::Destination(_) => None,
        }
    }

    pub fn start_submission(&mut self) {
        self.submitting = true;
        self.submission_error = None;
    }

    pub fn finish_submission(&mut self, session: u64, error: Option<String>) -> bool {
        if !self.open || self.session != session || !self.submitting {
            return false;
        }
        self.submitting = false;
        if error.is_none() {
            self.close();
        }
        self.submission_error = error;
        true
    }

    pub fn submission_status(&self) -> Option<(&str, bool)> {
        if self.submitting {
            Some(("Creating worktree…", false))
        } else {
            self.submission_error
                .as_deref()
                .map(|message| (message, true))
                .or_else(|| match &self.preview {
                    Some(Err(message)) => Some((message.as_str(), true)),
                    _ => self.preview_label.as_deref().map(|label| (label, false)),
                })
        }
    }

    pub fn checkout_label(checkout: &daedalus_proto::GitWorktreeInfo) -> String {
        let branch = checkout.branch.clone().unwrap_or_else(|| {
            let revision: String = checkout.head.chars().take(8).collect();
            format!("Detached HEAD · {revision}")
        });
        let primary = if checkout.is_primary {
            " · Primary checkout"
        } else {
            ""
        };
        format!("{branch}{primary} · {}", checkout.path.display())
    }

    pub fn scroll_checkouts(&mut self, steps: isize, capacity: usize) -> bool {
        let max = self.worktrees.len().saturating_sub(capacity);
        let next = self
            .checkout_scroll
            .min(max)
            .saturating_add_signed(steps)
            .min(max);
        let changed = next != self.checkout_scroll;
        self.checkout_scroll = next;
        changed
    }

    pub fn reveal_selected_checkout(&mut self, capacity: usize) {
        let minimum = (self.worktree_index + 1).saturating_sub(capacity);
        self.checkout_scroll = self.checkout_scroll.clamp(minimum, self.worktree_index);
    }

    pub fn advance_worktree(&mut self, direction: i8) {
        let len = self.worktrees.len();
        if len > 1 {
            self.worktree_index = if direction < 0 {
                (self.worktree_index + len - 1) % len
            } else {
                (self.worktree_index + 1) % len
            };
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.invalidate_preview();
        self.branch_input.clear();
        self.show_missing_branch = false;
        self.repository = None;
        self.discovery_pending = false;
        self.submitting = false;
        self.submission_error = None;
    }

    #[cfg(test)]
    pub fn push_char(&mut self, ch: char) {
        self.branch_input.push(ch);
        self.show_missing_branch = false;
    }

    fn input_mut(&mut self) -> Option<&mut String> {
        if self.submitting {
            return None;
        }
        self.invalidate_preview();
        match self.focus {
            WorktreeControl::Branch | WorktreeControl::Intent => {
                self.show_missing_branch = false;
                Some(&mut self.branch_input)
            }
            WorktreeControl::Base => Some(&mut self.base_input),
            WorktreeControl::Path => Some(&mut self.path_input),
            _ => None,
        }
    }

    pub fn push_text(&mut self, text: &str) {
        if let Some(input) = self.input_mut() {
            input.push_str(text);
        }
    }

    pub fn set_text(&mut self, text: String) {
        if self.submitting {
            return;
        }
        self.invalidate_preview();
        self.branch_input = text;
        self.show_missing_branch = false;
    }

    pub fn missing_branch(&self) -> bool {
        self.show_missing_branch
    }

    pub fn branch_for_submit(&mut self) -> Option<String> {
        let branch = self.branch_input.trim();
        self.show_missing_branch = branch.is_empty();
        if self.show_missing_branch {
            None
        } else {
            Some(branch.to_owned())
        }
    }

    pub fn pop_char(&mut self) {
        if let Some(input) = self.input_mut() {
            remove_last_grapheme(input);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_worktree_submission_keeps_the_field_open_until_corrected() {
        let mut form = WorktreeModalState::default();
        form.open();
        assert!(!form.missing_branch());
        assert_eq!(form.branch_for_submit(), None);
        assert!(form.open && form.missing_branch());
        form.push_text("topic");
        assert!(!form.missing_branch());
        assert_eq!(form.branch_for_submit().as_deref(), Some("topic"));
        form.close();
        form.open();
        assert!(!form.missing_branch());
    }
}

#[cfg(test)]
mod destination_tests {
    use super::*;
    fn destination(expected: &str) -> WorktreeReview {
        WorktreeReview::Destination(daedalus_proto::WorktreeDestination {
            parent: None,
            expected: expected.into(),
        })
    }
    #[test]
    fn only_latest_destination_can_be_submitted() {
        let mut modal = WorktreeModalState::default();
        modal.open();
        modal.push_text("one");
        let first = modal.begin_preview();
        modal.set_text("two".into());
        let next = modal.begin_preview();
        modal.finish_preview(first, Ok(destination("/wrong")));
        assert!(modal.review().is_none());
        modal.finish_preview(next, Ok(destination("/new folder/repo/two")));
        assert_eq!(modal.review(), Some(&destination("/new folder/repo/two")));
        modal.close();
        modal.open();
        modal.finish_preview(next, Ok(destination("/stale")));
        assert!(modal.review().is_none());
    }
}
