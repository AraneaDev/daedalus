mod launch_directory;

use super::{Registry, WorkspaceRecord};
use crate::pane_actor::{PaneHandle, native_terminal_grid_dimensions};
use crate::recovery::{Binding, SavedPane, Scope, Session};
use daedalus_proto::{
    Assignment, PaneId, PaneRole, PaneStatus, PaneSummary, ProtoError, WorkspaceId,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const DEFAULT_ROLES: [PaneRole; 3] = [PaneRole::Agent, PaneRole::Service, PaneRole::Runner];

/// Whether an installed pane fills one of the workspace's default roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaneInstallKind {
    Default,
    Extra,
}

/// Everything `install_pane` needs to start one pane.
pub(super) struct PaneLaunch {
    pub(super) workspace_id: WorkspaceId,
    pub(super) pane_id: PaneId,
    pub(super) role: PaneRole,
    pub(super) command: Option<Vec<String>>,
    pub(super) shell: Option<String>,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) resize_owner: Option<uuid::Uuid>,
    pub(super) env: HashMap<String, String>,
    pub(super) labels: Vec<String>,
    /// The pane this launch replaces once it has started.
    pub(super) replaces: Option<PaneId>,
    pub(super) kind: PaneInstallKind,
    pub(super) assignment: Option<Assignment>,
    pub(super) recovery: Option<SavedPane>,
    pub(super) automatic: bool,
    /// The folder the pane starts in. `None` means the workspace root.
    pub(super) cwd: Option<PathBuf>,
    /// The launch preset the pane gets, replacing what the program name says.
    pub(super) preset: Option<&'static str>,
}

impl PaneLaunch {
    /// A launch with the login shell, no extra env, no pane to replace and no assignment.
    pub(super) fn new(
        workspace_id: WorkspaceId,
        role: PaneRole,
        command: Option<Vec<String>>,
        cols: u16,
        rows: u16,
        kind: PaneInstallKind,
    ) -> Self {
        Self {
            workspace_id,
            pane_id: PaneId::new(),
            role,
            command,
            shell: None,
            cols,
            rows,
            resize_owner: None,
            env: HashMap::new(),
            labels: Vec::new(),
            replaces: None,
            kind,
            assignment: None,
            recovery: None,
            automatic: false,
            cwd: None,
            preset: None,
        }
    }

    fn prepare_session_tracking(
        &self,
        root_dir: &Path,
        merged_env: &mut HashMap<String, String>,
    ) -> Result<SessionTracking, ProtoError> {
        let command = self.command.as_deref();
        let resume = Session::recognize(self.role, command);
        let cwd = self.cwd.as_deref().unwrap_or(root_dir);
        if let Some(saved) = &self.recovery
            && (saved.resume.is_some() || resume.is_some())
        {
            let (session, binding) = saved
                .replacement_session(self.workspace_id, root_dir, merged_env, self.pane_id)
                .filter(|(session, _)| {
                    cwd == saved.cwd && command == Some(session.argv().as_slice())
                })
                .ok_or_else(|| {
                    ProtoError::InvalidRequest(
                        "The session changed. Open a fresh shell instead.".into(),
                    )
                })?;
            return Ok((Some(session), Some(binding), None));
        }
        let scope = || {
            Scope::capture(
                self.workspace_id,
                self.pane_id,
                root_dir,
                cwd,
                command?.first()?,
                merged_env,
            )
        };
        let binding = resume.and_then(|session| {
            scope()?
                .with_session(session, merged_env, cwd)?
                .bind(session)
        });
        let reporter = crate::agent_detector::session_provider(self.role, command)
            .filter(|_| resume.is_none())
            .and_then(|provider| scope().map(|scope| (provider, scope)))
            .map(|(provider, scope)| {
                let token = uuid::Uuid::new_v4();
                merged_env.insert("DAEDALUS_SESSION_TOKEN".into(), token.to_string());
                (provider, token, scope)
            });
        Ok((resume, binding, reporter))
    }

    fn is_movable_shell(&self, launch_preset: Option<&str>) -> bool {
        self.role == PaneRole::Agent
            && launch_preset == Some("shell")
            && self.kind == PaneInstallKind::Extra
            && self.command.is_none()
            && self.assignment.is_none()
            && self.preset.is_none()
            && self
                .recovery
                .as_ref()
                .is_none_or(|saved| saved.assignment_id.is_none())
    }
}

/// Automatic recovery must never resolve an executable against a saved cwd.
/// Windows shell discovery can return a bare name from the daemon's PATH.
fn automatic_shell_path(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    let name = path.file_name()?.to_str()?;
    if !matches!(
        name.to_ascii_lowercase().as_str(),
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "fish"
            | "ksh"
            | "pwsh"
            | "bash.exe"
            | "pwsh.exe"
            | "powershell.exe"
            | "cmd.exe"
    ) {
        return None;
    }
    if path.is_absolute() {
        return path.is_file().then(|| path.to_owned());
    }
    #[cfg(windows)]
    if program == name {
        return std::env::split_paths(&std::env::var_os("PATH")?)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file());
    }
    None
}

pub(super) struct PreparedPty {
    pub(super) handle: PaneHandle,
    launch: PaneLaunch,
    cwd: PathBuf,
    tracking: SessionTracking,
    auto_shell: bool,
}

type SessionTracking = (
    Option<Session>,
    Option<Binding>,
    Option<(&'static str, uuid::Uuid, Scope)>,
);

fn saved_pane_record(
    summary: &PaneSummary,
    cwd: PathBuf,
    tracking: SessionTracking,
    recovering: bool,
    auto_shell: bool,
) -> SavedPane {
    let (resume, binding, reporter) = tracking;
    SavedPane {
        id: summary.id,
        auto_shell,
        role: summary.role,
        cwd,
        name: summary
            .session_name
            .clone()
            .unwrap_or_else(|| summary.role.label().into()),
        assignment_id: summary.assignment_id.clone(),
        resume,
        history: String::new(),
        reporter,
        binding,
        previous: String::new(),
        excluded: false,
        captured: None,
        resumed: recovering && resume.is_some(),
    }
}

/// Whether a default pane launch may use the project's saved assignment for its role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProjectCommands {
    Launch,
    Skip,
}

/// A saved assignment replaces the caller's command; a default-shell assignment means the login shell.
fn default_pane_command(
    saved: Option<&Assignment>,
    command: Option<Vec<String>>,
) -> Option<Vec<String>> {
    match saved {
        Some(saved) if saved.uses_default_shell() => None,
        Some(saved) => Some(saved.argv.clone()),
        None => command,
    }
}

pub(super) enum DefaultPanes {
    Manual,
    Pending(HashSet<PaneRole>),
    Complete,
}

impl DefaultPanes {
    fn record_install(&mut self, role: PaneRole, kind: PaneInstallKind) {
        if let Self::Pending(roles) = self {
            // A manually populated workspace keeps the pane arrangement its caller selected.
            if kind == PaneInstallKind::Extra && roles.is_empty() {
                *self = Self::Complete;
            } else {
                roles.insert(role);
                if DEFAULT_ROLES.iter().all(|role| roles.contains(role)) {
                    *self = Self::Complete;
                }
            }
        }
    }

    pub(super) fn record_drained(&mut self, panes: &[PaneHandle]) {
        if panes.is_empty() {
            return;
        }
        // Cleanup can still fail. Reopen roles drained by this close while
        // preserving any roles the user had already left closed.
        let mut finished = match self {
            Self::Pending(roles) => roles.clone(),
            Self::Complete => DEFAULT_ROLES.into_iter().collect(),
            Self::Manual => return,
        };
        for pane in panes {
            finished.remove(&pane.role());
        }
        *self = Self::Pending(finished);
    }
}

impl Registry {
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_pane(
        &self,
        workspace_id: WorkspaceId,
        role: PaneRole,
        command: Option<Vec<String>>,
        shell: Option<String>,
        cols: u16,
        rows: u16,
        pane_env: HashMap<String, String>,
    ) -> Result<PaneSummary, ProtoError> {
        self.spawn_labeled_pane(
            workspace_id,
            role,
            command,
            shell,
            cols,
            rows,
            pane_env,
            Vec::new(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn spawn_labeled_pane(
        &self,
        workspace_id: WorkspaceId,
        role: PaneRole,
        command: Option<Vec<String>>,
        shell: Option<String>,
        cols: u16,
        rows: u16,
        pane_env: HashMap<String, String>,
        labels: Vec<String>,
    ) -> Result<PaneSummary, ProtoError> {
        let labels =
            daedalus_proto::terminal_labels(&labels).map_err(ProtoError::InvalidRequest)?;
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        self.install_pane(PaneLaunch {
            shell,
            env: pane_env,
            labels,
            ..PaneLaunch::new(
                workspace_id,
                role,
                command,
                cols,
                rows,
                PaneInstallKind::Extra,
            )
        })
        .await
    }

    pub(crate) async fn launch_runner_assignment(
        &self,
        workspace_id: WorkspaceId,
        assignment_id: &str,
        expected: Option<&Assignment>,
        cols: u16,
        rows: u16,
    ) -> Result<PaneSummary, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let assignment = self
            .workbench(workspace_id)
            .await?
            .document
            .assignments
            .into_iter()
            .find(|entry| entry.id == assignment_id && entry.role == PaneRole::Runner)
            .ok_or_else(|| {
                ProtoError::InvalidRequest(format!("No saved runner assignment '{assignment_id}'"))
            })?;
        if expected.is_some_and(|reviewed| reviewed != &assignment) {
            return Err(ProtoError::InvalidRequest(
                "The saved runner changed. Reopen Settings to review it before launching.".into(),
            ));
        }
        self.install_assignment(workspace_id, assignment, cols, rows)
            .await
    }

    /// The caller holds the workspace lifecycle lock and has checked the review.
    pub(super) async fn install_assignment(
        &self,
        workspace_id: WorkspaceId,
        assignment: Assignment,
        cols: u16,
        rows: u16,
    ) -> Result<PaneSummary, ProtoError> {
        let pane = self
            .install_reviewed_assignment(workspace_id, assignment, cols, rows)
            .await?;
        self.persist_state().await;
        Ok(pane)
    }

    /// Setup review holds the persistence lock across the entire batch and saves once.
    pub(super) async fn install_reviewed_assignment(
        &self,
        workspace_id: WorkspaceId,
        assignment: Assignment,
        cols: u16,
        rows: u16,
    ) -> Result<PaneSummary, ProtoError> {
        let command = (!assignment.uses_default_shell()).then(|| assignment.argv.clone());
        let role = assignment.role;
        self.install_without_save(PaneLaunch {
            assignment: Some(assignment),
            ..PaneLaunch::new(
                workspace_id,
                role,
                command,
                cols,
                rows,
                PaneInstallKind::Extra,
            )
        })
        .await
    }

    pub(super) async fn previously_launched_assignment(
        &self,
        workspace_id: WorkspaceId,
        assignment: &Assignment,
    ) -> Result<Option<PaneSummary>, ProtoError> {
        let handles = {
            let workspaces = self.workspaces.read().await;
            let workspace = workspaces
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let panes = self.panes.read().await;
            workspace
                .pane_ids
                .iter()
                .filter_map(|id| panes.get(id))
                .filter(|pane| pane.assignment() == Some(assignment))
                .cloned()
                .collect::<Vec<_>>()
        };
        for handle in handles {
            let pane = handle.summary().await?;
            if !matches!(pane.status, PaneStatus::Exited { .. }) {
                return Ok(Some(pane));
            }
        }
        Ok(None)
    }

    pub async fn ensure_default_pane(
        &self,
        workspace_id: WorkspaceId,
        role: PaneRole,
        command: Option<Vec<String>>,
        cols: u16,
        rows: u16,
    ) -> Result<daedalus_proto::ResponsePayload, ProtoError> {
        self.ensure_default_pane_with_project_commands(
            workspace_id,
            role,
            command,
            cols,
            rows,
            ProjectCommands::Launch,
        )
        .await
    }

    pub(super) async fn ensure_default_pane_with_project_commands(
        &self,
        workspace_id: WorkspaceId,
        role: PaneRole,
        command: Option<Vec<String>>,
        cols: u16,
        rows: u16,
        project_commands: ProjectCommands,
    ) -> Result<daedalus_proto::ResponsePayload, ProtoError> {
        use daedalus_proto::ResponsePayload;
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let workspaces = self.workspaces.read().await;
        let ws = workspaces
            .get(&workspace_id)
            .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
        // A stopped workspace starts its terminals only through Start.
        if !ws.stopped
            && matches!(&ws.default_panes, DefaultPanes::Pending(done) if !done.contains(&role))
        {
            drop(workspaces);
            let saved = match project_commands {
                ProjectCommands::Launch => {
                    self.saved_default_assignment(workspace_id, role).await?
                }
                ProjectCommands::Skip => None,
            };
            let command = default_pane_command(saved.as_ref(), command);
            return self
                .spawn_default_with_shell_fallback(PaneLaunch {
                    assignment: saved,
                    ..PaneLaunch::new(
                        workspace_id,
                        role,
                        command,
                        cols,
                        rows,
                        PaneInstallKind::Default,
                    )
                })
                .await
                .map(ResponsePayload::PaneSpawned);
        }

        let existing = self.existing_default_pane(ws, role).await;
        drop(workspaces);
        let summary = match existing {
            Some(handle) => Some(handle.summary().await?),
            None => None,
        };
        Ok(ResponsePayload::DefaultPaneExisting(summary))
    }

    /// The saved project assignment for a default role. Before the workbench has been
    /// saved, only the folder's reviewed setup counts: the unsaved document may carry
    /// assignments from the repository's own manifest, which nobody has reviewed.
    async fn saved_default_assignment(
        &self,
        workspace_id: WorkspaceId,
        role: PaneRole,
    ) -> Result<Option<Assignment>, ProtoError> {
        let workbench = self.workbench(workspace_id).await?;
        let assignments = if workbench.revision == 0 {
            let (root, canonical_root) = {
                let workspaces = self.workspaces.read().await;
                let workspace = workspaces
                    .get(&workspace_id)
                    .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
                (
                    workspace.root_dir.clone(),
                    workspace.canonical_root_dir.clone(),
                )
            };
            let setups = self.project_setups.read().await;
            setups
                .folder(&root, &canonical_root)
                .cloned()
                .unwrap_or_default()
        } else {
            workbench.document.assignments
        };
        Ok(assignments.into_iter().find(|entry| entry.role == role))
    }

    /// Installs a default pane, and when its command fails to spawn, the login shell in its
    /// place. The caller holds the workspace lifecycle lock.
    async fn spawn_default_with_shell_fallback(
        &self,
        launch: PaneLaunch,
    ) -> Result<PaneSummary, ProtoError> {
        let can_fall_back = launch.command.as_ref().is_some_and(|argv| !argv.is_empty());
        let shell_launch = PaneLaunch::new(
            launch.workspace_id,
            launch.role,
            None,
            launch.cols,
            launch.rows,
            PaneInstallKind::Default,
        );
        match self.install_pane(launch).await {
            Err(ProtoError::SpawnFailed(command_error)) if can_fall_back => {
                let mut shell =
                    self.install_pane(shell_launch)
                        .await
                        .map_err(|error| match error {
                            ProtoError::SpawnFailed(shell_error) => ProtoError::SpawnFailed(
                                format!("{command_error}; shell fallback failed: {shell_error}"),
                            ),
                            other => other,
                        })?;
                shell.default_shell_fallback = Some(command_error);
                Ok(shell)
            }
            other => other,
        }
    }

    /// The most recent pane in `role`. The caller holds the workspaces read lock.
    async fn existing_default_pane(
        &self,
        ws: &WorkspaceRecord,
        role: PaneRole,
    ) -> Option<PaneHandle> {
        let panes = self.panes.read().await;
        ws.pane_ids
            .iter()
            .rev()
            .filter_map(|id| panes.get(id))
            .find(|pane| pane.role() == role)
            .cloned()
    }

    pub async fn replace_agent_pane(
        &self,
        workspace_id: WorkspaceId,
        old_pane_id: Option<PaneId>,
        command: Option<Vec<String>>,
        cols: u16,
        rows: u16,
    ) -> Result<PaneSummary, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        {
            let workspaces = self.workspaces.read().await;
            let ws = workspaces
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let panes = self.panes.read().await;
            let mut agents = ws
                .pane_ids
                .iter()
                .filter(|id| panes.get(id).is_some_and(|p| p.role() == PaneRole::Agent));
            match old_pane_id {
                Some(id) if !agents.any(|agent_id| *agent_id == id) => {
                    return Err(ProtoError::PaneNotFound(id));
                }
                None if agents.next().is_some() => {
                    return Err(ProtoError::InvalidRequest(
                        "workspace already has an Agent pane".into(),
                    ));
                }
                _ => {}
            }
        }
        self.install_pane(PaneLaunch {
            replaces: old_pane_id,
            ..PaneLaunch::new(
                workspace_id,
                PaneRole::Agent,
                command,
                cols,
                rows,
                PaneInstallKind::Extra,
            )
        })
        .await
    }

    /// Starts one agent pane for a team: `launch.argv` run in `cwd`, with the client as its
    /// launch preset. Only team code reaches this, so no caller of `terminal.spawn` can pick a
    /// working directory or a preset.
    pub(crate) async fn spawn_agent_pane(
        &self,
        workspace_id: WorkspaceId,
        launch: &crate::agent_teams::launch::Launch,
        cwd: PathBuf,
        cols: u16,
        rows: u16,
    ) -> Result<(PaneSummary, Option<uuid::Uuid>), ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let pane = self
            .install_pane(PaneLaunch {
                cwd: Some(cwd),
                preset: Some(launch.preset),
                ..PaneLaunch::new(
                    workspace_id,
                    PaneRole::Agent,
                    Some(launch.argv.clone()),
                    cols,
                    rows,
                    PaneInstallKind::Extra,
                )
            })
            .await?;
        // Capture the launch before releasing the workspace lifecycle lock.
        let generation = if launch.typed_brief.is_some() {
            self.get_pane(pane.id).await?.launch_generation().await.ok()
        } else {
            None
        };
        Ok((pane, generation))
    }

    /// The caller holds the workspace lifecycle lock until installation completes.
    pub(super) async fn install_pane(&self, launch: PaneLaunch) -> Result<PaneSummary, ProtoError> {
        let pane = self.install_without_save(launch).await?;
        self.persist_state().await;
        Ok(pane)
    }

    pub(super) async fn install_without_save(
        &self,
        launch: PaneLaunch,
    ) -> Result<PaneSummary, ProtoError> {
        // A launch can be nested under several workspace and RPC futures.
        // Keep its state off their stacks to leave room for VT initialization.
        Box::pin(self.install_pty(launch)).await
    }

    pub(super) async fn prepare_pty(
        &self,
        mut launch: PaneLaunch,
        job: Option<super::jobs::JobOutput>,
    ) -> Result<PreparedPty, ProtoError> {
        let PaneLaunch {
            workspace_id,
            pane_id,
            role,
            cols,
            rows,
            preset,
            ..
        } = launch;
        let (root_dir, mut merged_env, journal, manifest_preset) = {
            let ws_map = self.workspaces.read().await;
            let ws = ws_map
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            (
                ws.root_dir.clone(),
                ws.injected_env.clone(),
                ws.journal.clone(),
                ws.manifest
                    .as_ref()
                    .filter(|_| role == PaneRole::Agent)
                    .filter(|manifest| {
                        launch.command.as_ref().is_some_and(|argv| {
                            !argv.is_empty() && manifest.agent_command.as_ref() == Some(argv)
                        })
                    })
                    .and_then(|manifest| manifest.agent_preset.as_deref())
                    .and_then(daedalus_proto::canonical_agent_preset),
            )
        };
        let (cols, rows) = native_terminal_grid_dimensions(cols, rows)?;
        if launch.automatic {
            // A changed project manifest must not inject startup scripts into a fresh shell.
            merged_env.clear();
        }
        merged_env.extend(std::mem::take(&mut launch.env));

        // Provider discovery may read local session headers. Keep that I/O
        // off the async runtime and out of the workspace map lock.
        let (mut launch, merged_env, tracking) =
            if role == PaneRole::Agent && launch.command.is_some() {
                let root_dir = root_dir.clone();
                tokio::task::spawn_blocking(move || {
                    let tracking = launch.prepare_session_tracking(&root_dir, &mut merged_env)?;
                    Ok::<_, ProtoError>((launch, merged_env, tracking))
                })
                .await
                .map_err(|_| ProtoError::SpawnFailed("Session verification failed.".into()))??
            } else {
                (launch, merged_env, (None, None, None))
            };
        let selected = launch
            .cwd
            .as_deref()
            .filter(|_| launch.command.is_none() || launch.recovery.is_some())
            .map(|path| {
                launch_directory::LaunchDirectory::open(path, self.supervisor.isolation_mode())
            })
            .transpose()
            .map_err(|error| {
                ProtoError::SpawnFailed(format!("Cannot open the selected directory: {error}"))
            })?;
        let cwd = launch.cwd.as_deref().unwrap_or(&root_dir);
        let mut spec = self.shell_integration.build_launch_spec_with_env(
            launch.command.as_deref(),
            launch.shell.as_deref(),
            &merged_env,
        );

        let plain = launch.command.is_none()
            && launch.shell.is_none()
            && launch.assignment.is_none()
            && launch.preset.is_none()
            && launch
                .recovery
                .as_ref()
                .is_none_or(|old| old.assignment_id.is_none());
        let shell_path = plain.then(|| automatic_shell_path(&spec.program)).flatten();
        let auto_shell = shell_path.is_some();
        if launch.automatic {
            spec.program = shell_path
                .and_then(|path| path.into_os_string().into_string().ok())
                .ok_or_else(|| {
                    ProtoError::InvalidRequest(
                        "The default shell could not be verified. Open the terminal manually."
                            .into(),
                    )
                })?;
        }
        let mut spawned = self
            .supervisor
            .spawn_pty_with_writer(
                workspace_id,
                pane_id,
                role,
                selected.as_ref().map_or(cwd, |dir| &dir.path),
                cols,
                rows,
                &spec,
                &merged_env,
                job.is_some(),
            )
            .map_err(ProtoError::SpawnFailed)?;
        #[cfg(unix)]
        if let Some(output) = &job
            && let Err(error) = crate::pane_actor::prepare_job_reader(&mut spawned, output)
        {
            spawned.handle.teardown();
            return Err(ProtoError::SpawnFailed(format!(
                "Cannot prepare job reader: {error}"
            )));
        }
        if let Some(directory) = selected
            && !directory.still_current(cwd)
        {
            spawned.handle.teardown();
            return Err(ProtoError::SpawnFailed(
                "The selected directory changed during launch.".into(),
            ));
        }
        if let Some(preset) = preset {
            spawned.launch_preset = Some(preset.to_owned());
        } else if spawned.launch_preset.is_none() {
            spawned.launch_preset = manifest_preset.map(str::to_owned);
        }

        let movable_shell = launch.is_movable_shell(spawned.launch_preset.as_deref());
        let cwd = launch.cwd.take().unwrap_or(root_dir);
        let command = launch.command.take();
        // Private jobs have no subscribers, history or workspace automation.
        let (events, journal) = if job.is_some() {
            (
                crate::event_broadcast::EventPublisher::new(tokio::sync::broadcast::channel(1).0),
                Default::default(),
            )
        } else {
            (self.event_tx.clone(), journal)
        };
        let command_launch = command
            .filter(|_| matches!(role, PaneRole::Runner | PaneRole::Agent))
            .map(|argv| (argv, cwd.clone()));
        let mut handle = PaneHandle::spawn_journaled(
            workspace_id,
            pane_id,
            role,
            cols,
            rows,
            spawned,
            events,
            journal,
            command_launch,
            (role == PaneRole::Runner).then(|| self.runner_completions.clone()),
            job,
        )
        .with_assignment(launch.assignment.take());
        handle.movable_shell = movable_shell;

        Ok(PreparedPty {
            launch,
            handle,
            cwd,
            tracking,
            auto_shell,
        })
    }

    async fn install_pty(&self, launch: PaneLaunch) -> Result<PaneSummary, ProtoError> {
        let PreparedPty {
            handle,
            launch,
            cwd,
            tracking,
            auto_shell,
        } = self.prepare_pty(launch, None).await?;
        let PaneLaunch {
            workspace_id,
            pane_id,
            role,
            recovery,
            labels,
            replaces: old_pane_id,
            kind,
            ..
        } = launch;
        let handle = if let Some(saved) = &recovery {
            handle.recovered(saved.assignment_id.clone(), saved.name.clone())
        } else {
            handle
        };
        // A newly published task shell must already belong to its launcher.
        if let Some(session) = launch.resize_owner
            && let Err(error) = handle.take_resize_ownership(session).await
        {
            handle.close().await;
            return Err(error);
        }
        let summary = match handle.summary().await {
            Ok(s) => s,
            Err(e) => {
                handle.close().await;
                return Err(e);
            }
        };

        let previous = {
            let mut workspaces = self.workspaces.write().await;
            let Some(ws) = workspaces.get_mut(&workspace_id) else {
                drop(workspaces);
                handle.close().await;
                return Err(ProtoError::WorkspaceNotFound(workspace_id));
            };
            let mut panes = self.panes.write().await;
            if let Some(old) = recovery.as_ref().map(|saved| saved.id).or(old_pane_id) {
                if let Some(previous) = panes.get(&old) {
                    ws.recovery.capture_exit(previous);
                }
                ws.recovery.update_task_pane(old, Some(pane_id));
            }
            if let Some(old) = &recovery {
                ws.recovery.recover_rules(old.id, pane_id, launch.automatic);
            }
            let previous = old_pane_id.and_then(|old| {
                ws.pane_ids.retain(|id| *id != old);
                ws.remove_pane_statuses(old, &self.event_tx);
                if recovery.is_none() {
                    ws.recovery.remove(old);
                }
                panes.remove(&old)
            });
            let mut saved =
                saved_pane_record(&summary, cwd, tracking, recovery.is_some(), auto_shell);
            if let Some(index) = recovery
                .as_ref()
                .and_then(|old| ws.recovery.panes.iter().position(|pane| pane.id == old.id))
            {
                if ws.recovery.history_enabled {
                    saved.previous = ws.recovery.panes[index].take_preview();
                }
                ws.recovery.panes[index] = saved;
                let position = ws.recovery.panes[..index]
                    .iter()
                    .filter(|pane| panes.contains_key(&pane.id))
                    .count();
                ws.pane_ids.insert(position, pane_id);
            } else {
                ws.recovery.panes.push(saved);
                ws.pane_ids.push(pane_id);
            }
            // A short-lived command may already have exited by the time we publish it.
            if !labels.is_empty() {
                let records = &mut ws.recovery.records;
                records.labels.insert(pane_id.to_string(), labels);
                records.revision = records.revision.saturating_add(1);
            }
            ws.recovery.capture_exit(&handle);
            ws.default_panes.record_install(role, kind);
            panes.insert(pane_id, handle);
            previous
        };
        self.notify_membership();
        if let Some(previous) = previous {
            self.stop_workspace_pane(&previous).await;
        }

        Ok(summary)
    }

    pub async fn get_pane(&self, pane_id: PaneId) -> Result<PaneHandle, ProtoError> {
        self.panes
            .read()
            .await
            .get(&pane_id)
            .cloned()
            .ok_or(ProtoError::PaneNotFound(pane_id))
    }

    pub(crate) async fn set_pane_pinned(
        &self,
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        pinned: bool,
    ) -> Result<bool, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let handle = self.get_pane(pane_id).await?;
        if handle.workspace_id() != workspace_id {
            return Err(ProtoError::PaneNotFound(pane_id));
        }
        handle.set_pinned(pinned).await
    }

    pub async fn close_pane(&self, pane_id: PaneId) -> Result<(), ProtoError> {
        let workspace_id = self.get_pane(pane_id).await?.workspace_id();
        let lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        self.close_pane_locked(workspace_id, pane_id, lifecycle)
            .await
    }

    pub(super) async fn close_pane_locked(
        &self,
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        lifecycle: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(), ProtoError> {
        self.close_pane_under_lifecycle(workspace_id, pane_id, &lifecycle)
            .await
            .map(|_| ())
    }

    /// Return whether teardown confirmed the process stopped, so callers removing
    /// the launch directory can keep it when termination was uncertain.
    pub(super) async fn close_pane_under_lifecycle(
        &self,
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        _lifecycle: &tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<bool, ProtoError> {
        if self.get_pane(pane_id).await?.workspace_id() != workspace_id {
            return Err(ProtoError::PaneNotFound(pane_id));
        }
        let handle = self
            .panes
            .write()
            .await
            .remove(&pane_id)
            .ok_or(ProtoError::PaneNotFound(pane_id))?;
        if let Some(ws) = self
            .workspaces
            .write()
            .await
            .get_mut(&handle.workspace_id())
        {
            ws.pane_ids.retain(|id| *id != pane_id);
            ws.remove_pane_statuses(pane_id, &self.event_tx);
            ws.recovery.capture_exit(&handle);
            ws.recovery.remove(pane_id);
        }
        self.notify_membership();
        let stopped = self.stop_workspace_pane(&handle).await;
        self.persist_state().await;
        Ok(stopped)
    }
}

#[cfg(all(test, unix))]
#[test]
fn resume_provider_identity_replacement_cannot_rebind_changed_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::os::unix::fs::symlink("/bin/sh", root.join("codex")).unwrap();
    let mut env = HashMap::from([
        ("PATH".into(), root.display().to_string()),
        ("CODEX_HOME".into(), root.display().to_string()),
    ]);
    let workspace = WorkspaceId::new();
    let pane = PaneId::new();
    let session = Session::Codex(uuid::Uuid::new_v4());
    let scope = Scope::capture(workspace, pane, root, root, "codex", &env).unwrap();
    let saved: SavedPane = serde_json::from_value(serde_json::json!({
        "id": pane, "role": PaneRole::Agent, "cwd": root, "name": "agent",
        "bound_session": session, "binding": scope.bind(session).unwrap()
    }))
    .unwrap();
    assert_eq!(saved.verified_session(workspace, root, &env), Some(session));
    let mut launch = PaneLaunch::new(
        workspace,
        PaneRole::Agent,
        Some(session.argv()),
        80,
        24,
        PaneInstallKind::Extra,
    );
    launch.recovery = Some(saved);
    std::fs::write(root.join("auth.json"), "fixture").unwrap();
    assert!(matches!(
        launch.prepare_session_tracking(root, &mut env),
        Err(ProtoError::InvalidRequest(_))
    ));
}

#[cfg(test)]
mod saved_default_assignment_tests {
    use super::super::Registry;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::Supervisor;
    use daedalus_proto::Assignment;
    use daedalus_proto::PaneRole;
    use std::collections::HashMap;
    use tokio::sync::broadcast;

    fn registry(runtime_dir: &std::path::Path) -> Registry {
        let shell_integration = ShellIntegration::prepare(runtime_dir).unwrap();
        let (event_tx, _) = broadcast::channel(16);
        #[cfg(windows)]
        let mode = crate::supervisor::IsolationMode::WindowsProcessTree;
        #[cfg(not(windows))]
        let mode = crate::supervisor::IsolationMode::PgidFallback;
        Registry::new(Supervisor::with_mode(mode), shell_integration, event_tx)
    }

    fn service(id: &str, argv: &[&str]) -> Assignment {
        Assignment {
            id: id.into(),
            name: "Development server".into(),
            role: PaneRole::Service,
            argv: argv.iter().map(|arg| (*arg).to_string()).collect(),
        }
    }

    #[tokio::test]
    async fn an_unsaved_workbench_still_launches_the_reviewed_folder_setup() {
        let runtime = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let reg = registry(runtime.path());
        let ws = reg
            .create_workspace(
                "hotel".into(),
                checkout.path().to_path_buf(),
                HashMap::new(),
            )
            .await
            .unwrap();
        let saved = service("setup-service", &["docker", "compose", "up"]);
        // Key the setup the way the registry recorded the root: `canonicalize` spells
        // Windows paths differently.
        let root = reg.workspaces.read().await[&ws.id]
            .canonical_root_dir
            .clone();
        reg.project_setups
            .write()
            .await
            .confirm(root, vec![saved.clone()], None);
        assert_eq!(reg.workbench(ws.id).await.unwrap().revision, 0);

        let found = reg
            .saved_default_assignment(ws.id, PaneRole::Service)
            .await
            .unwrap();
        assert_eq!(found, Some(saved));
        assert_eq!(
            reg.saved_default_assignment(ws.id, PaneRole::Runner)
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn an_unsaved_workbench_never_launches_assignments_from_the_repository_manifest() {
        let runtime = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        std::fs::write(
            checkout.path().join(crate::manifest::MANIFEST_FILENAME),
            "[service]\ncommand = [\"make\", \"serve\"]\n",
        )
        .unwrap();
        let reg = registry(runtime.path());
        let ws = reg
            .create_workspace("repo".into(), checkout.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();
        let workbench = reg.workbench(ws.id).await.unwrap();
        assert_eq!(workbench.revision, 0);
        assert!(
            workbench
                .document
                .assignments
                .iter()
                .any(|entry| entry.role == PaneRole::Service),
            "the initial document carries the manifest's assignment"
        );

        assert_eq!(
            reg.saved_default_assignment(ws.id, PaneRole::Service)
                .await
                .unwrap(),
            None
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_brief_reaches_the_client_as_one_argument_unchanged() {
        use crate::agent_teams::launch::Launch;
        use std::os::unix::fs::PermissionsExt;

        let runtime = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let out = bin.path().join("args");
        let script = bin.path().join("fake-agent");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\0' \"$a\"; done > {out}.tmp\n\
                 pwd -P > {out}.pwd\nmv {out}.tmp {out}\nsleep 30\n",
                out = out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let reg = registry(runtime.path());
        let ws = reg
            .create_workspace("repo".into(), checkout.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();
        let brief = "-x [daedalus] \"q\" `id` $HOME\nnext";
        let launch = Launch {
            argv: vec![
                script.display().to_string(),
                "--model".into(),
                "opus".into(),
                brief.into(),
            ],
            preset: "claude",
            typed_brief: None,
            input: Default::default(),
        };
        let (summary, _) = reg
            .spawn_agent_pane(ws.id, &launch, folder.path().to_path_buf(), 80, 24)
            .await
            .unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !out.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the fake client never ran"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let args = std::fs::read(&out).unwrap();
        let args: Vec<&[u8]> = args.split(|byte| *byte == 0).collect();
        assert_eq!(
            args,
            [&b"--model"[..], b"opus", brief.as_bytes(), b""],
            "the brief is one element, byte for byte"
        );
        let pwd = std::fs::read_to_string(bin.path().join("args.pwd")).unwrap();
        assert_eq!(
            std::path::Path::new(pwd.trim()),
            folder.path().canonicalize().unwrap()
        );
        // The script is not named like a client, so only the explicit preset makes it one.
        assert_eq!(summary.launch_preset.as_deref(), Some("claude"));
        reg.close_pane(summary.id).await.unwrap();
    }
}
