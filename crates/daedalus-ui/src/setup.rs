mod installer;

use self::installer::SetupInstaller;
use super::{DaedalusApp, UiCommand};
use daedalus_proto::{PaneRole, ProjectSetupBaseline, SetupInspection, WorkspaceId, WorkspaceInfo};
use daedalus_ui::{
    assignments::Assignment,
    links::{DetectedLink, open_link},
    setup_review::SetupAction,
};
use std::path::PathBuf;
use winit::keyboard::Key;

/// What to run on a workspace once it exists.
enum SetupStep {
    Install(Vec<String>),
    Apply {
        assignments: Vec<Assignment>,
        launch: Vec<String>,
    },
    LaunchStored,
}

enum AfterCreate {
    Step(SetupStep),
    /// A reopened recent project: launch the stored agent assignments.
    /// `form` is the start-screen session that asked for it.
    Reopen {
        form: u64,
    },
}

struct SetupWorkspace {
    id: WorkspaceId,
    baseline: Result<ProjectSetupBaseline, String>,
}

#[derive(Default)]
pub(super) struct SetupFlow {
    first_list_seen: bool,
    request: u64,
    folder_request: Option<(u64, String, PathBuf)>,
    workspace: Option<SetupWorkspace>,
    after_create: Option<AfterCreate>,
    installer: SetupInstaller,
    editing_folder: bool,
    /// Start-screen session of a recent project being reopened with its stored setup.
    reopen: Option<u64>,
    awaiting_mutation: Option<(WorkspaceId, u64)>,
    review_check: Option<u64>,
}

impl SetupFlow {
    fn workspace_id(&self) -> Option<WorkspaceId> {
        self.workspace.as_ref().map(|workspace| workspace.id)
    }
}

impl DaedalusApp {
    pub(super) fn reset_setup_draft(&mut self) {
        self.setup.editing_folder = false;
        self.setup.installer.feedback = None;
        self.setup.installer.review_available = false;
        self.setup.review_check = None;
        self.setup.awaiting_mutation = None;
        self.setup.workspace = None;
        self.setup.folder_request = None;
        self.setup.reopen = None;
    }

    pub(super) fn offer_first_workspace(&mut self) {
        if self.state.settings.is_local_preferences() {
            return;
        }
        if std::mem::replace(&mut self.setup.first_list_seen, true) {
            return;
        }
        if self.state.workspaces.is_empty()
            && !self.config.bootstrap_explicit_dir
            && !self.state.workspace_form.open
            && !self.state.setup_review.open
        {
            self.create_new_workspace();
        }
    }

    pub(super) fn inspect_setup_folder(&mut self, name: String, folder: PathBuf) {
        self.setup.request = self.setup.request.wrapping_add(1);
        let session = self.setup.request;
        if self.send_command(UiCommand::InspectSetup {
            session,
            root_dir: folder.clone(),
            executables: if self.setup.editing_folder && self.state.setup_review.folder == folder {
                self.state.setup_review.executables()
            } else {
                Vec::new()
            },
        }) {
            self.setup.folder_request = Some((self.state.workspace_form.session(), name, folder));
            self.state.workspace_form.start_submission();
        } else {
            self.state.workspace_form.error = Some("Reconnect to check the project folder.".into());
        }
    }

    /// Reopens a recent project. One with a stored setup is created first and then started
    /// from the setup the daemon returns with it; one without opens the environment review.
    pub(super) fn reopen_project(&mut self, project: daedalus_proto::RecentProject) {
        if !project.has_setup {
            self.inspect_setup_folder(project.name, project.root_dir);
            return;
        }
        self.setup.request = self.setup.request.wrapping_add(1);
        if self.send_command(UiCommand::CreateManualWorkspace {
            session: self.setup.request,
            name: project.name,
            root_dir: project.root_dir,
        }) {
            self.setup.after_create = Some(AfterCreate::Reopen {
                form: self.state.workspace_form.session(),
            });
            self.state.workspace_form.start_submission();
        } else {
            self.state.workspace_form.error = Some("Reconnect to open this project.".into());
        }
    }

    /// The reopened workspace exists: start it from its stored setup, or review it.
    fn reopened(&mut self, form: u64, ws: &WorkspaceInfo) -> Option<SetupStep> {
        if ws.setup.is_some() {
            self.setup.reopen = Some(form);
            self.state.workspace_form.finish_submission(form, None);
            return Some(SetupStep::LaunchStored);
        }
        // The setup is gone since the list was made. The review then belongs to this
        // workspace, so its Open applies here instead of creating the workspace again.
        self.state.setup_review.folder = ws.root_dir.clone();
        self.inspect_setup_folder(ws.name.clone(), ws.root_dir.clone());
        None
    }

    pub(super) fn setup_inspected(
        &mut self,
        session: u64,
        result: Result<SetupInspection, String>,
    ) {
        if session != self.setup.request {
            return;
        }
        if let Some((form, name, folder)) = self.setup.folder_request.take() {
            if !self
                .state
                .workspace_form
                .finish_submission(form, result.as_ref().err().cloned())
            {
                return;
            }
            if let Ok(info) = result {
                if self.state.setup_review.folder != folder {
                    self.setup.workspace = None;
                }
                if self.setup.editing_folder && self.state.setup_review.folder == folder {
                    self.state.setup_review.name = name;
                    self.state.setup_review.open = true;
                    self.state.setup_review.refresh(info);
                } else {
                    self.state.setup_review.begin(name, folder, info);
                }
                self.setup.editing_folder = false;
            }
        } else if self
            .setup
            .review_check
            .take_if(|ticket| *ticket == session)
            .is_some()
        {
            self.state.setup_review.busy = false;
            match result {
                Ok(info) => {
                    self.state.setup_review.refresh(info);
                    self.state.setup_review.feedback = self
                        .setup
                        .installer
                        .feedback
                        .take()
                        .unwrap_or_else(|| "Tool check complete.".into());
                }
                Err(message) => {
                    self.state.setup_review.feedback = self
                        .setup
                        .installer
                        .feedback
                        .take()
                        .map_or(message.clone(), |status| format!("{status} {message}"));
                }
            }
        }
    }

    pub(super) fn setup_key(&mut self, key: &Key) {
        use winit::keyboard::NamedKey;
        if let Key::Named(direction @ (NamedKey::PageUp | NamedKey::PageDown)) = key {
            if let Some(metrics) = self.viewport_metrics() {
                let review = &mut self.state.setup_review;
                let layout = review.layout(metrics.setup_review_modal(), metrics.scale_factor);
                let travel = (layout.body.height - 24. * layout.unit).max(0.);
                let delta = if *direction == NamedKey::PageUp {
                    -travel
                } else {
                    travel
                };
                if review.scroll_body(&layout, delta) {
                    self.request_redraw();
                }
            }
            return;
        }
        let review = &self.state.setup_review;
        let before = (review.focus, review.tool_revision());
        if self.form_paste_key(key) {
            if let Some(text) = self.form_clipboard() {
                self.state.setup_review.insert_text(&text);
            }
        } else {
            let action = self.state.setup_review.key(key, self.modifiers);
            self.handle_setup_action(action);
        }
        let review = &self.state.setup_review;
        if before != (review.focus, review.tool_revision()) {
            self.reveal_setup_focus();
        }
        self.request_redraw();
    }

    pub(super) fn reveal_setup_focus(&mut self) {
        if self.state.active_overlay() == Some(daedalus_ui::state::ActiveOverlay::SetupReview)
            && let Some(metrics) = self.viewport_metrics()
        {
            let review = &mut self.state.setup_review;
            let layout = review.layout(metrics.setup_review_modal(), metrics.scale_factor);
            review.reveal_control(&layout, review.focus);
        }
    }

    pub(super) fn handle_setup_action(&mut self, action: SetupAction) {
        let review = &mut self.state.setup_review;
        match action {
            SetupAction::None => {}
            SetupAction::Cancel => {
                review.open = false;
                self.setup.workspace = None;
            }
            SetupAction::Back => {
                self.setup.editing_folder = true;
                review.open = false;
                self.state.workspace_form.revisit(
                    &review.folder,
                    &review.name,
                    self.setup.workspace.is_some(),
                );
            }
            SetupAction::Help(url) => {
                if let Err(e) = open_link(&DetectedLink::Url(url), None) {
                    review.feedback = e.to_string();
                }
            }
            SetupAction::Check => self.check_setup_review(),
            SetupAction::Install(argv) => self.prepare_setup(SetupStep::Install(argv)),
            SetupAction::Open => match review.commands() {
                Err(e) => review.feedback = e,
                Ok(rows) => {
                    let mut assignments = Vec::new();
                    let mut launch = Vec::new();
                    for (role, argv, start) in rows {
                        let (id, name) = match role {
                            PaneRole::Agent => ("setup-agent", "Coding agent"),
                            PaneRole::Service => ("setup-service", "Development server"),
                            PaneRole::Runner => ("setup-runner", "Run tests"),
                        };
                        assignments.push(Assignment {
                            id: id.into(),
                            name: name.into(),
                            role,
                            argv,
                        });
                        if start {
                            launch.push(id.into());
                        }
                    }
                    self.prepare_setup(SetupStep::Apply {
                        assignments,
                        launch,
                    });
                }
            },
        }
        self.request_redraw();
    }

    fn check_setup_review(&mut self) {
        self.setup.request = self.setup.request.wrapping_add(1);
        let session = self.setup.request;
        let cmd = UiCommand::InspectSetup {
            session,
            root_dir: self.state.setup_review.folder.clone(),
            executables: self.state.setup_review.executables(),
        };
        self.setup.review_check = self
            .setup_send(cmd, "Checking tools on the daemon host…")
            .then_some(session);
    }

    fn setup_send(&mut self, cmd: UiCommand, message: &str) -> bool {
        let sent = self.send_command(cmd);
        self.state.setup_review.busy = sent;
        self.state.setup_review.feedback = if sent {
            message
        } else {
            "Reconnect and try again."
        }
        .into();
        sent
    }

    fn prepare_setup(&mut self, action: SetupStep) {
        if self.state.setup_review.busy || self.setup.installer.is_running() {
            return;
        }
        if self
            .setup
            .workspace_id()
            .is_some_and(|id| self.state.workspaces.iter().any(|ws| ws.id == id))
        {
            self.run_setup_action(action);
        } else {
            self.setup.request = self.setup.request.wrapping_add(1);
            let cmd = UiCommand::CreateManualWorkspace {
                session: self.setup.request,
                name: self.state.setup_review.name.clone(),
                root_dir: self.state.setup_review.folder.clone(),
            };
            if self.setup_send(cmd, "Creating workspace…") {
                self.setup.after_create = Some(AfterCreate::Step(action));
            }
        }
    }

    fn run_setup_action(&mut self, action: SetupStep) {
        let Some(workspace) = &self.setup.workspace else {
            return;
        };
        let workspace_id = workspace.id;
        let navigation = self.state.advance_terminal_navigation();
        let cmd = match action {
            SetupStep::Install(argv) => UiCommand::InstallSetupTool { workspace_id, argv },
            SetupStep::Apply {
                assignments,
                launch,
            } => {
                let expected = match &workspace.baseline {
                    Ok(baseline) => baseline.clone(),
                    Err(message) => {
                        self.state.setup_review.busy = false;
                        self.state.setup_review.feedback.clone_from(message);
                        self.request_redraw();
                        return;
                    }
                };
                UiCommand::ApplySetup {
                    workspace_id,
                    assignments,
                    launch,
                    expected,
                    navigation,
                }
            }
            SetupStep::LaunchStored => UiCommand::LaunchStoredSetup {
                workspace_id,
                navigation,
            },
        };
        self.setup.awaiting_mutation = self
            .setup_send(cmd, "Preparing workspace…")
            .then_some((workspace_id, navigation));
    }

    pub(super) fn setup_created(&mut self, session: u64, ws: WorkspaceInfo) {
        let id = ws.id;
        self.project_setups.absorb(std::slice::from_ref(&ws));
        self.state.upsert_workspace(ws.clone());
        if self.setup.request == session
            && let Some(action) = self.setup.after_create.take()
            && match action {
                AfterCreate::Reopen { form } => {
                    self.state.workspace_form.is_current_submission(form)
                }
                AfterCreate::Step(_) => self.state.setup_review.open,
            }
        {
            self.setup.workspace = Some(SetupWorkspace {
                id,
                baseline: self.project_setups.guided_baseline(&ws),
            });
            self.state.select_workspace(id);
            let action = match action {
                AfterCreate::Reopen { form } => self.reopened(form, &ws),
                AfterCreate::Step(step) => Some(step),
            };
            if let Some(action) = action {
                self.run_setup_action(action);
            }
        }
        self.schedule_resize_flush();
    }

    pub(super) fn setup_creation_failed(&mut self, session: u64, message: String) {
        if self.setup.request == session {
            if let Some(AfterCreate::Reopen { form }) = self.setup.after_create.take() {
                // The form may have been dismissed or reopened since; then say it here.
                if !self
                    .state
                    .workspace_form
                    .finish_submission(form, Some(message.clone()))
                {
                    self.show_toast(message, true);
                }
                return;
            }
            self.state.setup_review.busy = false;
            self.state.setup_review.feedback = message;
        }
    }

    fn finish_setup_mutation(&mut self, id: WorkspaceId) -> Option<bool> {
        let (_, navigation) = self
            .setup
            .awaiting_mutation
            .take_if(|(workspace, _)| *workspace == id)?;
        (self.setup.workspace_id() == Some(id))
            .then(|| self.state.launch_selection_is_current(id, navigation))
    }

    pub(super) fn setup_applied(&mut self, id: WorkspaceId, error: Option<String>) {
        self.refresh_test_runner(id);
        if let Some(message) = error {
            self.setup_failed(id, message);
            return;
        }
        let Some(current) = self.finish_setup_mutation(id) else {
            return;
        };
        self.state.setup_review.busy = false;
        self.state.setup_review.open = false;
        if current {
            self.state.select_workspace(id);
        }
        self.setup.workspace = None;
        self.setup.reopen = None;
        self.request_redraw();
    }

    pub(super) fn setup_failed(&mut self, id: WorkspaceId, message: String) {
        let Some(current) = self.finish_setup_mutation(id) else {
            return;
        };
        self.state.setup_review.busy = false;
        if self.setup.reopen.take().is_some() {
            // A reopened project never showed the review, so there is nothing to return to.
            self.setup.workspace = None;
            self.show_toast(message, true);
        } else {
            self.state.setup_review.open |= current;
            self.state.setup_review.feedback = message;
        }
    }

    pub(super) fn setup_disconnected(&mut self) {
        self.setup.request = self.setup.request.wrapping_add(1);
        self.setup.folder_request = None;
        self.setup.reopen = None;
        let checking = self.setup.review_check.take().is_some();
        let creating = self.setup.after_create.take().is_some();
        let mutating = self.setup.awaiting_mutation.take().is_some();
        let uncertain = creating || mutating;
        if uncertain {
            self.state.setup_review.open = false;
            self.state.setup_review.busy = false;
            self.setup.workspace = None;
            self.show_toast("Connection lost during setup. Check the workspace list and Settings before retrying.", true);
            return;
        }
        if self.setup.installer.wait_for_snapshot() {
            self.state.setup_review.open = false;
            self.state.setup_review.busy = true;
            return;
        }
        if self.state.setup_review.open || checking {
            self.state.setup_review.busy = false;
            self.state.setup_review.feedback =
                "Connection lost. Check the workspace and tools after reconnecting.".into();
        }
    }

    pub(super) fn workspace_form_key(&mut self, key: &Key) {
        if self.form_paste_key(key) {
            if let Some(text) = self.form_clipboard() {
                self.state.workspace_form.insert_text(&text);
            }
            self.request_redraw();
            return;
        }
        let action = self.state.workspace_form.key(key, self.modifiers);
        self.handle_workspace_form(action);
    }

    pub(super) fn handle_workspace_form(
        &mut self,
        action: daedalus_ui::workspace_form::WorkspaceFormAction,
    ) {
        use daedalus_ui::workspace_form::WorkspaceFormAction as Action;
        match action {
            Action::None => {}
            Action::Cancel => self.state.workspace_form.open = false,
            Action::Save { name, folder } => self.inspect_setup_folder(name, folder),
            Action::CreateOnly { name, folder } => {
                let session = self.state.workspace_form.session();
                if self.state.connection == daedalus_ui::state::ConnectionState::Connected
                    && self.send_command(UiCommand::CreateWorkspaceOnly {
                        session,
                        name,
                        root_dir: folder,
                    })
                {
                    self.state.workspace_form.start_submission();
                } else {
                    self.state.workspace_form.error =
                        Some("Reconnect to create a workspace.".into());
                }
            }

            Action::Reopen(project) => self.reopen_project(project),
            Action::RefreshRecent => self.refresh_recent_projects(),
        }
        self.request_redraw();
    }
}
