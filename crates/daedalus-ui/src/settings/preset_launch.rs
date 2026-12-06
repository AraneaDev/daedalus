use super::{Control, NEXT_SAVE_REQUEST, PAGE_SIZE, SettingsDialog};
use crate::{assignments::Assignment, workbench_operation::PresetLaunchResult};
use daedalus_proto::WorkspaceId;
use std::sync::atomic::Ordering;

const UNCERTAIN: &str =
    "Could not confirm all launches. Check which terminals started before trying again.";

#[derive(Clone, Debug, Default)]
pub(super) struct PresetLaunch {
    pub(super) pending: Option<(WorkspaceId, u64)>,
    failures: Vec<(Assignment, String)>,
    failure_page: usize,
    result: Option<Result<&'static str, String>>,
}

impl SettingsDialog {
    pub fn start_preset_launch(&mut self, workspace: WorkspaceId) -> u64 {
        let request = NEXT_SAVE_REQUEST.fetch_add(1, Ordering::Relaxed);
        self.preset_launch = PresetLaunch {
            pending: Some((workspace, request)),
            ..PresetLaunch::default()
        };
        self.error = None;
        self.revision = self.revision.wrapping_add(1);
        request
    }

    pub fn finish_preset_launch(
        &mut self,
        workspace: WorkspaceId,
        request: u64,
        result: PresetLaunchResult,
    ) -> bool {
        if self.preset_launch.pending != Some((workspace, request)) {
            return false;
        }
        self.preset_launch.pending = None;
        if !self.open {
            return true;
        }
        self.revision = self.revision.wrapping_add(1);
        match result {
            Ok(failures) if failures.is_empty() => {
                self.show_preset_confirmation(
                    "Shared settings saved and selected terminals started.",
                );
            }
            Ok(failures) => {
                self.preset_launch.result =
                    Some(Err("Settings saved. Some terminals failed to start.".into()));
                self.preset_launch.failures = failures;
                self.focus = Control::RetryPresetLaunch;
            }
            Err(message) => {
                self.preset_launch.result = Some(Err(message));
                self.focus = Control::Cancel;
            }
        }
        true
    }

    pub fn confirm_preset_save(&mut self) {
        if self.open && self.is_assignments_page() {
            self.show_preset_confirmation("Shared settings saved.");
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn show_preset_confirmation(&mut self, message: &'static str) {
        self.preset_launch = PresetLaunch {
            result: Some(Ok(message)),
            ..PresetLaunch::default()
        };
        let focus = if self.assignments.is_empty() {
            Control::AssignmentsPage
        } else {
            Control::SelectAssignment(self.assignments.selected)
        };
        self.set_focus(focus);
    }

    pub(super) fn clear_preset_launch_success(&mut self) {
        if matches!(self.preset_launch.result, Some(Ok(_))) {
            self.preset_launch.result = None;
        }
    }

    pub fn fail_uncertain_preset_launch(&mut self) {
        if let Some((workspace, request)) = self.preset_launch.pending {
            self.finish_preset_launch(workspace, request, Err(UNCERTAIN.into()));
        }
    }

    pub fn clear_preset_retry(&mut self, message: String) {
        self.preset_launch = PresetLaunch {
            result: Some(Err(message)),
            ..PresetLaunch::default()
        };
        self.focus = Control::Cancel;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn failed_presets(&self) -> Vec<Assignment> {
        self.preset_launch
            .failures
            .iter()
            .map(|(assignment, _)| assignment.clone())
            .collect()
    }

    pub fn preset_launch_feedback(&self) -> Option<(&str, bool)> {
        if !self.is_assignments_page() {
            None
        } else if self.preset_launch.pending.is_some() {
            Some(("Starting terminals…", false))
        } else {
            match self.preset_launch.result.as_ref()? {
                Ok(message) => Some((message, false)),
                Err(message) => Some((message, true)),
            }
        }
    }

    pub(super) fn preset_launch_rows(&self, rows: &mut Vec<Vec<Control>>) {
        let count = self.preset_launch.failures.len();
        if count == 0 {
            return;
        }
        let start = self.preset_launch.failure_page * PAGE_SIZE;
        rows.extend(
            (start..(start + PAGE_SIZE).min(count))
                .map(|index| vec![Control::PresetLaunchFailure(index)]),
        );
        if count > PAGE_SIZE {
            rows.push(vec![
                Control::PreviousLaunchFailures,
                Control::NextLaunchFailures,
            ]);
        }
        rows.push(vec![Control::RetryPresetLaunch]);
    }

    pub(super) fn preset_launch_label(&self, control: Control) -> Option<String> {
        Some(match control {
            Control::PresetLaunchFailure(index) => {
                let (assignment, reason) = self.preset_launch.failures.get(index)?;
                format!("{} · {reason}", assignment.name)
            }
            Control::RetryPresetLaunch => "Retry failed launches".into(),
            Control::PreviousLaunchFailures => "‹ Failed presets".into(),
            Control::NextLaunchFailures => "Failed presets ›".into(),
            _ => return None,
        })
    }

    pub(super) fn preset_launch_enabled(&self, control: Control) -> Option<bool> {
        Some(match control {
            Control::PresetLaunchFailure(_) => false,
            Control::RetryPresetLaunch => !self.preset_launch.failures.is_empty(),
            Control::PreviousLaunchFailures => self.preset_launch.failure_page > 0,
            Control::NextLaunchFailures => {
                (self.preset_launch.failure_page + 1) * PAGE_SIZE
                    < self.preset_launch.failures.len()
            }
            _ => return None,
        })
    }

    pub(super) fn page_launch_failures(&mut self, next: bool) {
        let page = &mut self.preset_launch.failure_page;
        if next {
            *page += 1;
        } else {
            *page -= 1;
        }
        if self.preset_launch_enabled(self.focus) == Some(false) {
            self.focus = if next {
                Control::PreviousLaunchFailures
            } else {
                Control::NextLaunchFailures
            };
        }
    }
}
