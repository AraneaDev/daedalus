use super::panes::DefaultPanes;
use super::persistence::WorkspaceChange;
use super::{ComposeEnvironment, Registry, WorkspaceRecord, canonicalize};
use crate::isolation;
use crate::journal::Journal;
use crate::manifest;
use crate::persistence::{PersistedWorkspace, RegisteredWorktree};
use crate::worktree;
use daedalus_proto::{
    GitWorkspaceStatus, GitWorktreeInfo, ProtoError, WorkspaceId, WorkspaceInfo, WorkspaceManifest,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// Git removes its private directory on unregister, but a later worktree can
// reuse even that directory name. Share a marker across registrations of the
// same checkout. A missing marker never authorizes removal on restore.
impl RegisteredWorktree {
    fn git_dir(root: &Path) -> Option<PathBuf> {
        let out = worktree::run_git_with_timeout(
            root,
            &["rev-parse".as_ref(), "--absolute-git-dir".as_ref()],
        )
        .ok()?;
        if !out.status.success() || out.stdout_was_lossy {
            return None;
        }
        let dir = Path::new(out.stdout.strip_suffix('\n')?);
        canonicalize(dir).ok()
    }

    fn read_id(path: &Path) -> Option<uuid::Uuid> {
        use std::io::Read;
        if !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        let mut file = crate::file_read::open_regular_file(path).ok()?;
        let mut bytes = [0; 16];
        if file.metadata().ok()?.len() != 16 {
            return None;
        }
        file.read_exact(&mut bytes).ok()?;
        Some(uuid::Uuid::from_bytes(bytes))
    }

    fn register(root: &Path) -> Option<Self> {
        use std::io::Write;
        let git_dir = Self::git_dir(root)?;
        let marker = git_dir.join("daedalus-worktree-id");
        let id = match std::fs::File::create_new(&marker) {
            Ok(mut file) => {
                let id = uuid::Uuid::new_v4();
                file.write_all(id.as_bytes()).ok()?;
                id
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                Self::read_id(&marker)?
            }
            Err(_) => return None,
        };
        Some(Self { git_dir, id })
    }

    pub(super) fn verify(expected: Option<&Self>, root: &Path) -> Result<(), ProtoError> {
        let Some(expected) = expected else {
            return Err(ProtoError::InvalidRequest(
                "No recorded Git worktree identity. Close without removing the worktree and reopen it to register the current checkout.".into(),
            ));
        };
        if Self::git_dir(root).as_ref() != Some(&expected.git_dir)
            || Self::read_id(&expected.git_dir.join("daedalus-worktree-id")) != Some(expected.id)
        {
            return Err(ProtoError::InvalidRequest(
                "Git worktree identity changed since registration. Close without removing the worktree.".into(),
            ));
        }
        Ok(())
    }
}

impl Registry {
    pub fn set_worktrees_dir(&self, dir: PathBuf) {
        if let Ok(mut guard) = self.worktrees_dir.write() {
            *guard = Some(dir);
        }
    }

    pub(super) fn worktrees_base_dir(&self) -> PathBuf {
        if let Ok(guard) = self.worktrees_dir.read()
            && let Some(dir) = guard.as_ref()
        {
            return dir.clone();
        }
        worktree::default_worktrees_dir()
    }

    pub async fn create_workspace(
        &self,
        name: String,
        root_dir: PathBuf,
        env: HashMap<String, String>,
    ) -> Result<WorkspaceInfo, ProtoError> {
        self.create_workspace_with_mode(name, root_dir, env, false)
            .await
    }

    pub(crate) async fn create_workspace_with_mode(
        &self,
        name: String,
        root_dir: PathBuf,
        env: HashMap<String, String>,
        manual_launch: bool,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let create_guard = self.create_lock.lock().await;
        let mut info = self
            .register_workspace(name, root_dir, env, manual_launch)
            .await?;
        drop(create_guard);
        self.attach_project_setup(&mut info).await;
        Ok(info)
    }

    /// Registers the workspace while the caller holds `create_lock`.
    pub(super) async fn register_workspace(
        &self,
        name: String,
        root_dir: PathBuf,
        env: HashMap<String, String>,
        manual_launch: bool,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let root_dir =
            std::path::absolute(root_dir).map_err(|err| ProtoError::IoError(err.to_string()))?;
        let deferred = self.find_deferred_workspace(&root_dir).await;
        let record = self
            .prepare_workspace_record(name, root_dir, env, manual_launch, deferred)
            .await?;
        self.publish_workspace(record).await
    }

    pub(super) fn available_slot(used_slots: &HashSet<u16>, preferred: Option<u16>) -> Option<u16> {
        preferred
            .filter(|slot| !used_slots.contains(slot))
            .or_else(|| (0..=u16::MAX).find(|slot| !used_slots.contains(slot)))
    }

    /// Allocates a slot and prepares runtime settings without exposing the workspace.
    /// The caller holds `create_lock` until it publishes or drops the record.
    pub(super) async fn prepare_workspace_record(
        &self,
        name: String,
        root_dir: PathBuf,
        env: HashMap<String, String>,
        manual_launch: bool,
        deferred: Option<PersistedWorkspace>,
    ) -> Result<WorkspaceRecord, ProtoError> {
        let root_dir =
            std::path::absolute(root_dir).map_err(|err| ProtoError::IoError(err.to_string()))?;
        if !root_dir.is_dir() {
            return Err(ProtoError::InvalidRequest(format!(
                "root_dir does not exist or is not a directory: {}",
                root_dir.display()
            )));
        }

        let (slot_index, reserved_ports, reserved_compose_projects) = {
            let ws_map = self.workspaces.read().await;
            let pending = self.deferred_workspaces.read().await;
            let used_slots: HashSet<u16> = ws_map
                .values()
                .map(|ws| ws.slot_index)
                .chain(
                    pending
                        .iter()
                        .filter(|entry| {
                            entry.root_dir.is_absolute()
                                && deferred.as_ref().is_none_or(|retry| retry.id != entry.id)
                        })
                        .map(|entry| entry.slot_index),
                )
                .collect();
            let slot_index =
                Self::available_slot(&used_slots, deferred.as_ref().map(|entry| entry.slot_index))
                    .ok_or_else(|| {
                        ProtoError::Internal("no workspace slots available".to_string())
                    })?;
            let reserved_ports: HashSet<u16> = ws_map
                .values()
                .flat_map(|ws| ws.reserved_ports.iter().copied())
                .collect();
            let retired = self.retired_compose_projects.read().await;
            let reserved_compose_projects = ws_map
                .values()
                .filter_map(|record| record.compose_project_identity.as_ref())
                .chain(
                    pending
                        .iter()
                        .filter(|entry| deferred.as_ref().is_none_or(|retry| retry.id != entry.id))
                        .filter_map(|entry| entry.compose_project_name.as_ref()),
                )
                .chain(retired.iter())
                .cloned()
                .collect();
            (slot_index, reserved_ports, reserved_compose_projects)
        };

        let new_registration = deferred.is_none();
        let mut entry = deferred.unwrap_or_else(|| PersistedWorkspace {
            id: WorkspaceId::new(),
            name,
            root_dir,
            registered_checkout_root: None,
            registered_worktree: None,
            awaiting_checkout_target: false,
            slot_index,
            manual_launch,
            agent_preset: None,
            compose_project_name: None,
            compose_project_override: None,
            compose_requires_caller_environment: false,
            stopped: false,
            relaunch_assignments: Vec::new(),
            recovery: Default::default(),
        });
        entry.slot_index = slot_index;
        Self::prepare_registered_workspace(
            &entry,
            env,
            reserved_ports,
            &reserved_compose_projects,
            new_registration,
        )
        .await
    }

    pub(super) async fn prepare_registered_workspace(
        entry: &PersistedWorkspace,
        mut env: HashMap<String, String>,
        reserved_ports: HashSet<u16>,
        reserved_compose_projects: &HashSet<String>,
        new_registration: bool,
    ) -> Result<WorkspaceRecord, ProtoError> {
        let id = entry.id;
        let root_dir = entry.root_dir.clone();
        let slot_index = entry.slot_index;
        let preferred = entry
            .compose_project_name
            .clone()
            .unwrap_or_else(|| isolation::sanitize_compose_project(&entry.name, slot_index));
        let compose_project =
            isolation::available_compose_project(preferred, id, reserved_compose_projects);
        let saved_compose_project = entry
            .compose_project_name
            .is_some()
            .then(|| compose_project.clone());
        if let Some(project) = &entry.compose_project_override {
            env.entry(isolation::COMPOSE_PROJECT_NAME_ENV.to_string())
                .or_insert_with(|| project.clone());
        }
        let expected_checkout = entry.awaiting_registered_checkout().map(Path::to_path_buf);
        let (prepared, registered_worktree) = tokio::task::spawn_blocking(move || {
            let check_checkout = |current: Option<&Path>| {
                if expected_checkout
                    .as_deref()
                    .is_some_and(|expected| Some(expected) != current)
                {
                    Err(ProtoError::InvalidRequest(format!(
                        "The registered workspace checkout target changed: {}",
                        root_dir.display()
                    )))
                } else {
                    Ok(())
                }
            };
            if expected_checkout.is_some() {
                let current = std::fs::canonicalize(&root_dir)
                    .map(daedalus_proto::strip_windows_verbatim_prefix);
                check_checkout(current.as_deref().ok())?;
            }
            let prepared = prepare_workspace_components(
                id,
                compose_project,
                &root_dir,
                slot_index,
                env,
                &reserved_ports,
            )
            .map_err(|error| ProtoError::IoError(error.to_string()))?;
            check_checkout(prepared.canonical_root_dir.as_deref())?;
            let registered_worktree = if new_registration
                && prepared.git_status.as_ref().is_some_and(|s| s.is_worktree)
            {
                prepared
                    .canonical_root_dir
                    .as_deref()
                    .and_then(RegisteredWorktree::register)
            } else {
                None
            };
            Ok::<_, ProtoError>((prepared, registered_worktree))
        })
        .await
        .map_err(|error| {
            ProtoError::Internal(format!("workspace preparation task failed: {error}"))
        })??;

        let registered_checkout_root = entry.registered_checkout_root.clone().or_else(|| {
            let canonical = prepared.canonical_root_dir.as_ref()?;
            if new_registration {
                return Some(canonical.clone());
            }
            // A legacy entry can only identify its registration target if its
            // persisted path already names the canonical checkout directly.
            let lexical = daedalus_proto::strip_windows_verbatim_prefix(
                entry.root_dir.components().collect(),
            );
            (lexical.is_absolute() && &lexical == canonical).then(|| canonical.clone())
        });
        Ok(build_workspace_record(
            entry,
            prepared,
            saved_compose_project,
            registered_checkout_root,
            registered_worktree.or_else(|| entry.registered_worktree.clone()),
        ))
    }

    pub(super) async fn publish_workspace(
        &self,
        record: WorkspaceRecord,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let info = {
            let reserved = self.retired_compose_projects.read().await;
            record.to_info(Vec::new(), &reserved)
        };
        self.commit_workspace_change(WorkspaceChange::Register(Box::new(record)))
            .await?;
        Ok(info)
    }

    pub async fn discover_worktrees(
        &self,
        repo_dir: PathBuf,
    ) -> Result<Vec<GitWorktreeInfo>, ProtoError> {
        if !repo_dir.is_dir() {
            return Err(ProtoError::InvalidRequest(format!(
                "repo_dir does not exist or is not a directory: {}",
                repo_dir.display()
            )));
        }

        tokio::task::spawn_blocking(move || worktree::discover_worktrees(&repo_dir))
            .await
            .map_err(|e| ProtoError::Internal(format!("worktree discovery task failed: {e}")))?
            .map_err(ProtoError::InvalidRequest)
    }

    fn worktree_parent(&self, parent: Option<PathBuf>) -> Result<PathBuf, ProtoError> {
        match parent {
            Some(path) if path.is_absolute() && path.is_dir() => path
                .canonicalize()
                .map_err(|error| ProtoError::InvalidRequest(error.to_string())),
            Some(_) => Err(ProtoError::InvalidRequest(
                "Choose an existing absolute worktree folder in Preferences.".into(),
            )),
            None => std::path::absolute(self.worktrees_base_dir())
                .map_err(|err| ProtoError::IoError(err.to_string())),
        }
    }

    pub(crate) async fn preview_worktree(
        &self,
        repo_dir: PathBuf,
        branch: String,
        parent: Option<PathBuf>,
    ) -> Result<PathBuf, ProtoError> {
        let base = self.worktree_parent(parent)?;
        tokio::task::spawn_blocking(move || worktree::preview_worktree(&repo_dir, &branch, &base))
            .await
            .map_err(|e| ProtoError::Internal(format!("worktree preview task failed: {e}")))?
            .map_err(ProtoError::InvalidRequest)
    }

    pub(crate) async fn preview_worktree_target(
        &self,
        repo_dir: PathBuf,
        branch: String,
        target: daedalus_proto::WorktreeTarget,
    ) -> Result<daedalus_proto::WorktreeTargetPreview, ProtoError> {
        let parent = self.worktree_parent(target.parent.clone())?;
        tokio::task::spawn_blocking(move || {
            worktree::preview_target(&repo_dir, &branch, &parent, &target)
        })
        .await
        .map_err(|e| ProtoError::Internal(format!("worktree preview task failed: {e}")))?
        .map_err(ProtoError::InvalidRequest)
    }

    pub(crate) async fn create_worktree_target(
        &self,
        repo_dir: PathBuf,
        branch: String,
        target: daedalus_proto::WorktreeTarget,
        preview: daedalus_proto::WorktreeTargetPreview,
        env: HashMap<String, String>,
        options: Option<daedalus_proto::actions::PaneProvisionOptions>,
    ) -> Result<daedalus_proto::actions_v2::ProvisionedWorkspace, ProtoError> {
        if let Some(options) = &options {
            super::actions::validate_dimensions(options.cols, options.rows)?;
        }
        let parent = self.worktree_parent(target.parent.clone())?;
        let name = branch.clone();
        let wt = tokio::task::spawn_blocking(move || {
            worktree::create_reviewed(&repo_dir, &branch, &parent, &target, &preview)
        })
        .await
        .map_err(|e| ProtoError::Internal(format!("worktree creation task failed: {e}")))?
        .map_err(ProtoError::InvalidRequest)?;
        let workspace = self.register_created_worktree(wt, name, env).await?;
        let outcomes = match options {
            Some(options) => self.provision_panes(workspace.id, options).await?,
            None => Vec::new(),
        };
        Ok(daedalus_proto::actions_v2::ProvisionedWorkspace {
            workspace_id: workspace.id,
            outcomes,
        })
    }

    pub(crate) async fn create_previewed_worktree(
        &self,
        repo_dir: PathBuf,
        branch: String,
        create_branch: bool,
        destination: daedalus_proto::WorktreeDestination,
        options: daedalus_proto::actions::PaneProvisionOptions,
    ) -> Result<daedalus_proto::actions_v2::ProvisionedWorkspace, ProtoError> {
        super::actions::validate_dimensions(options.cols, options.rows)?;
        let workspace = self
            .register_worktree(
                repo_dir,
                branch,
                create_branch,
                HashMap::new(),
                Some(destination),
            )
            .await?;
        let outcomes = self.provision_panes(workspace.id, options).await?;
        Ok(daedalus_proto::actions_v2::ProvisionedWorkspace {
            workspace_id: workspace.id,
            outcomes,
        })
    }

    pub async fn create_worktree_workspace(
        &self,
        repo_dir: PathBuf,
        branch: String,
        create_branch: bool,
        env: HashMap<String, String>,
    ) -> Result<WorkspaceInfo, ProtoError> {
        self.register_worktree(repo_dir, branch, create_branch, env, None)
            .await
    }

    async fn register_worktree(
        &self,
        repo_dir: PathBuf,
        branch: String,
        create_branch: bool,
        env: HashMap<String, String>,
        destination: Option<daedalus_proto::WorktreeDestination>,
    ) -> Result<WorkspaceInfo, ProtoError> {
        if !repo_dir.is_dir() {
            return Err(ProtoError::InvalidRequest(format!(
                "repo_dir does not exist or is not a directory: {}",
                repo_dir.display()
            )));
        }

        let (base_dir, expected) = match destination {
            Some(destination) => (
                self.worktree_parent(destination.parent)?,
                Some(destination.expected),
            ),
            None => (self.worktrees_base_dir(), None),
        };
        let branch_clone = branch.clone();
        let wt = tokio::task::spawn_blocking(move || {
            worktree::create_checked_worktree(
                &repo_dir,
                &branch_clone,
                create_branch,
                &base_dir,
                expected.as_deref(),
            )
        })
        .await
        .map_err(|e| ProtoError::Internal(format!("worktree creation task failed: {e}")))?
        .map_err(ProtoError::InvalidRequest)?;

        self.register_created_worktree(wt, branch, env).await
    }

    async fn register_created_worktree(
        &self,
        wt: worktree::CreatedWorktree,
        branch: String,
        env: HashMap<String, String>,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let path = wt.info.path.clone();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| wt.info.branch.clone())
            .unwrap_or(branch);

        // Git hooks can run while other workspace requests proceed. Serialize registration
        // and rollback from here, and check whether a request already claimed this checkout.
        let create_guard = self.create_lock.clone().lock_owned().await;
        let mut info = match self
            .register_workspace(name, path.clone(), env, false)
            .await
        {
            Ok(info) => info,
            Err(error) => {
                let users = self.checkout_users(None).await;
                let cleanup = tokio::task::spawn_blocking(move || {
                    // The blocking rollback can outlive its requester.
                    let _create_guard = create_guard;
                    if let Some(workspace) =
                        users.iter().find(|user| user.uses(&wt.canonical_target))
                    {
                        return Err(format!(
                            "workspace {:?} is using the checkout",
                            workspace.name
                        ));
                    }
                    wt.rollback()
                });
                let cleanup_error = match cleanup.await {
                    Ok(Ok(())) => return Err(error),
                    Ok(Err(reason)) => reason,
                    Err(task_error) => task_error.to_string(),
                };
                return Err(ProtoError::IoError(format!(
                    "{error}. Worktree cleanup at {} failed: {cleanup_error}. Inspect the checkout and branch with git worktree list before retrying.",
                    path.display()
                )));
            }
        };
        drop(create_guard);
        self.attach_project_setup(&mut info).await;
        Ok(info)
    }

    /// The caller holds the creation lock until cleanup finishes.
    pub(super) async fn checkout_users(&self, excluding: Option<WorkspaceId>) -> Vec<CheckoutUser> {
        let workspaces = self.workspaces.read().await;
        let deferred = self.deferred_workspaces.read().await;
        workspaces
            .values()
            .filter(|record| Some(record.id) != excluding)
            .map(|record| CheckoutUser {
                name: record.name.clone(),
                root_dir: record.root_dir.clone(),
                canonical_root_dir: Some(record.canonical_root_dir.clone()),
                registered_checkout_root: record.registered_checkout_root.clone(),
            })
            .chain(
                deferred
                    .iter()
                    .filter(|record| Some(record.id) != excluding)
                    .map(|record| CheckoutUser {
                        name: record.name.clone(),
                        root_dir: record.root_dir.clone(),
                        canonical_root_dir: None,
                        registered_checkout_root: record.registered_checkout_root.clone(),
                    }),
            )
            .collect()
    }
}

pub(super) struct CheckoutUser {
    pub(super) name: String,
    root_dir: PathBuf,
    canonical_root_dir: Option<PathBuf>,
    registered_checkout_root: Option<PathBuf>,
}

impl CheckoutUser {
    pub(super) fn uses(&self, checkout: &Path) -> bool {
        self.canonical_root_dir
            .as_deref()
            .into_iter()
            .chain(self.registered_checkout_root.as_deref())
            .any(|root| root.starts_with(checkout))
            || self.root_dir.is_absolute()
                && canonicalize(&self.root_dir).is_ok_and(|root| root.starts_with(checkout))
    }
}

struct PreparedWorkspaceComponents {
    isolation: isolation::PreparedWorkspaceIsolation,
    git_branch: Option<String>,
    git_status: Option<GitWorkspaceStatus>,
    canonical_root_dir: Option<PathBuf>,
    manifest: Option<WorkspaceManifest>,
    project: daedalus_proto::ProjectInfo,
    external_compose_project: Option<String>,
    compose_project_override: Option<String>,
    caller_overrides_manifest: bool,
}

fn prepare_workspace_components(
    id: WorkspaceId,
    compose_project: String,
    root_dir: &Path,
    slot_index: u16,
    caller_env: HashMap<String, String>,
    reserved_ports: &HashSet<u16>,
) -> std::io::Result<PreparedWorkspaceComponents> {
    // Generated Compose paths must stay with this checkout if its alias moves.
    let canonical_root_dir = std::fs::canonicalize(root_dir)
        .ok()
        .map(daedalus_proto::strip_windows_verbatim_prefix);
    let checkout = canonical_root_dir.as_deref().unwrap_or(root_dir);
    let loaded_manifest = manifest::load_project_manifest(checkout);
    let extra_ports = loaded_manifest
        .as_ref()
        .map(|m| m.extra_ports.as_slice())
        .unwrap_or(&[]);
    let mut merged_env = loaded_manifest
        .as_ref()
        .map(|m| m.env.clone())
        .unwrap_or_default();
    let caller_overrides_manifest = caller_env
        .iter()
        .any(|(key, value)| merged_env.get(key) != Some(value));
    let compose_project_override = caller_env.get(isolation::COMPOSE_PROJECT_NAME_ENV).cloned();
    merged_env.extend(caller_env);
    let external_compose_project = merged_env.get(isolation::COMPOSE_PROJECT_NAME_ENV).cloned();

    let isolation = isolation::plan_workspace_isolation(
        compose_project,
        checkout,
        slot_index,
        &merged_env,
        reserved_ports,
        extra_ports,
        isolation::workspace_compose_override_path(checkout, id),
    )?;
    let (git_status, git_branch) = match worktree::git_workspace_status_and_branch(checkout) {
        Some((status, branch)) => (Some(status), branch),
        None => (None, worktree::current_branch(checkout)),
    };
    let project = daedalus_proto::ProjectInfo {
        repository: worktree::primary_checkout(checkout),
        tools: manifest::detect_tools(checkout, isolation.compose_override.is_some()),
    };
    Ok(PreparedWorkspaceComponents {
        project,
        isolation,
        git_branch,
        git_status,
        canonical_root_dir,
        manifest: loaded_manifest.map(|m| m.workspace_manifest),
        external_compose_project,
        compose_project_override,
        caller_overrides_manifest,
    })
}

fn build_workspace_record(
    entry: &PersistedWorkspace,
    prepared: PreparedWorkspaceComponents,
    saved_compose_project: Option<String>,
    registered_checkout_root: Option<PathBuf>,
    registered_worktree: Option<RegisteredWorktree>,
) -> WorkspaceRecord {
    let isolation::PreparedWorkspaceIsolation {
        plan,
        compose_override,
        effective_host_ports,
    } = prepared.isolation;
    let compose_project_identity = if prepared.external_compose_project.is_some() {
        saved_compose_project
    } else {
        plan.compose_project_name.clone().or(saved_compose_project)
    };
    let compose_environment = if entry.compose_requires_caller_environment {
        ComposeEnvironment::MissingCallerOverrides
    } else if prepared.caller_overrides_manifest
        && prepared.external_compose_project.is_none()
        && plan.compose_project_name.is_some()
    {
        ComposeEnvironment::WithCallerOverrides
    } else {
        ComposeEnvironment::Reconstructible
    };
    WorkspaceRecord {
        id: entry.id,
        name: entry.name.clone(),
        root_dir: entry.root_dir.clone(),
        canonical_root_dir: prepared.canonical_root_dir.unwrap_or_else(|| {
            daedalus_proto::strip_windows_verbatim_prefix(entry.root_dir.clone())
        }),
        registered_checkout_root,
        registered_worktree,
        slot_index: plan.slot_index,
        port_offset: plan.port_offset,
        compose_project_identity,
        compose_project_name: plan.compose_project_name,
        external_compose_project: prepared.external_compose_project,
        compose_project_override: prepared.compose_project_override,
        compose_environment,
        pending_compose_override: compose_override,
        git_branch: prepared.git_branch,
        git_status: prepared.git_status,
        injected_env: plan.injected_env,
        reserved_ports: effective_host_ports,
        pane_ids: Vec::new(),
        recovery: entry.recovery.clone(),
        default_panes: if entry.manual_launch {
            DefaultPanes::Manual
        } else if !entry.recovery.panes.is_empty() {
            DefaultPanes::Complete
        } else {
            DefaultPanes::Pending(HashSet::new())
        },
        compose_removed: false,
        worktree_removed: false,
        stopped: entry.stopped,
        relaunch_assignments: entry.relaunch_assignments.clone(),
        automation: Default::default(),
        automation_started: std::time::Instant::now(),
        lifecycle: Default::default(),
        widget_commands: Default::default(),
        journal: Journal::default(),
        bound_ports: Vec::new(),
        containers: Vec::new(),
        external_statuses: Vec::new(),
        status_publishers: Default::default(),
        manifest: prepared.manifest,
        project: prepared.project,
    }
}
