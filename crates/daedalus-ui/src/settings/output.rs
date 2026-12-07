use super::{Control, Control::*, Page, SettingsDialog};
use crate::assignments::Assignment;
use daedalus_proto::{PaneId, WorkspaceId};

pub(crate) enum OutputRow<'a> {
    Metadata(&'a str, &'a str),
    Heading(&'a str),
    Code(&'a str),
}

impl SettingsDialog {
    pub(super) fn standalone_output_controls(&self) -> Vec<Vec<Control>> {
        let mut rows = vec![Vec::new()];
        if self.custom.action_output {
            self.append_detail_rows(&mut rows);
        }
        let mut actions = vec![Cancel];
        if self.output_runner.is_some() {
            actions.push(RunnerRecipient);
            if self.runner_assignment.is_some() {
                actions.push(RerunOutput);
            }
            actions.push(ForwardOutput);
        }
        rows.push(actions);
        rows
    }

    pub fn is_standalone_output(&self) -> bool {
        self.standalone_output.is_some()
    }

    pub fn open_widget_output(
        &mut self,
        workspace_id: WorkspaceId,
        state: daedalus_proto::workbench::WorkbenchState,
        index: usize,
        result: daedalus_proto::workbench::WidgetResult,
    ) {
        self.begin(Vec::new());
        self.page = Page::CustomWidgets;
        self.widget_workspace = Some(workspace_id);
        self.custom.accept_snapshot(state);
        self.custom.open_details(index);
        self.custom.action_output = true;
        self.custom.preview = Some(result);
        self.standalone_output = Some("Widget output");
        self.focus = Cancel;
    }

    pub(crate) fn is_runner_output(&self) -> bool {
        self.output_runner.is_some()
    }

    pub fn runner_output_source(&self) -> Option<(WorkspaceId, PaneId)> {
        Some((self.widget_workspace?, self.output_runner?))
    }

    pub fn runner_assignment(&self) -> Option<&Assignment> {
        self.runner_assignment.as_ref()
    }

    pub(crate) fn runner_recipient(&self) -> Option<PaneId> {
        self.runner_recipient
    }

    /// Sets what the open Runner failure offers: the rerun button only when the
    /// failed assignment is still saved, and the Agent to forward the output to.
    pub(crate) fn offer_runner_failure_actions(
        &mut self,
        rerun_available: bool,
        recipient: Option<PaneId>,
    ) {
        if !rerun_available {
            self.runner_assignment = None;
        }
        self.runner_recipient = recipient;
    }

    pub fn select_runner_recipient(
        &mut self,
        workspace: WorkspaceId,
        runner: PaneId,
        agent: PaneId,
    ) {
        if self.open && self.runner_output_source() == Some((workspace, runner)) {
            self.runner_recipient = Some(agent);
            self.set_focus(ForwardOutput);
            self.error = None;
        }
    }

    pub(crate) fn widget_output_level(&self) -> Option<daedalus_proto::StatusLevel> {
        if self.is_standalone_output() && !self.is_runner_output() {
            self.custom.preview.as_ref().map(|result| result.level)
        } else {
            None
        }
    }

    pub fn show_widget_test_result(&mut self, result: daedalus_proto::workbench::WidgetResult) {
        self.custom.preview = Some(result);
        if self.focus == CustomPreview {
            self.first_row = usize::MAX;
        }
    }

    pub fn inline_widget_output(&self) -> Option<&daedalus_proto::workbench::WidgetResult> {
        if self.is_custom_page()
            && self.custom.showing_details
            && self.custom.action_output
            && !self.is_standalone_output()
        {
            self.custom.preview.as_ref()
        } else {
            None
        }
    }

    pub fn open_runner_failure(
        &mut self,
        workspace: WorkspaceId,
        trace: daedalus_proto::FailureTrace,
    ) {
        let runner = trace.pane_id;
        let check = trace
            .runner_assignment
            .as_ref()
            .map(|assignment| assignment.name.as_str())
            .or(trace.command.as_deref())
            .unwrap_or("Runner command");
        let heading = format!("{check} · Exit {}", trace.exit_code);
        let mut details = vec![("Exit status".into(), trace.exit_code.to_string())];
        details.push(("Output".into(), trace.output));
        if let Some(command) = trace.command {
            details.push(("Command".into(), command));
        }
        if let Some(cwd) = trace.cwd {
            details.push((
                "Working directory".into(),
                cwd.to_string_lossy().into_owned(),
            ));
        }
        if let Some(branch) = trace.git_branch {
            details.push(("Branch".into(), branch));
        }
        if let Some(diff) = trace.git_diff_stat {
            details.push(("Git diff".into(), diff));
        }

        self.begin(Vec::new());
        self.page = Page::CustomWidgets;
        self.widget_workspace = Some(workspace);
        self.custom.showing_details = true;
        self.custom.action_output = true;
        self.custom.preview = Some(daedalus_proto::workbench::WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Runner failure".into(),
            level: daedalus_proto::StatusLevel::Error,
            details,
        });
        self.standalone_output = Some("Runner failure");
        self.output_runner = Some(runner);
        self.runner_heading = Some(heading);
        self.runner_assignment = trace.runner_assignment;
        self.focus = Cancel;
    }
}
