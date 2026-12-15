use super::Registry;
use crate::persistence::{PersistedProjectSetup, PersistedState, PersistedWorkspaceSetup};
use crate::registry::persistence::PersistenceWriteState;
use crate::workbench::store::next_revision;
use daedalus_proto::actions_v2::{AssignmentOutcome, SetupLaunch};
use daedalus_proto::workbench::WorkbenchState;
use daedalus_proto::{
    Assignment, PaneSummary, ProjectSetupBaseline, ProtoError, WorkspaceId, WorkspaceInfo,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use tokio::sync::OwnedMutexGuard;

struct SetupReview {
    root_dir: PathBuf,
    canonical_root: PathBuf,
    workbench: WorkbenchState,
    folder: Option<Vec<Assignment>>,
}

impl SetupReview {
    fn baseline(&self) -> ProjectSetupBaseline {
        ProjectSetupBaseline {
            assignments: if self.workbench.revision > 0 {
                Some(self.workbench.document.assignments.clone())
            } else {
                self.folder.clone()
            },
        }
    }

    fn needs_save(&self, assignments: &[Assignment]) -> bool {
        let effective = if self.workbench.revision > 0 {
            Some(self.workbench.document.assignments.as_slice())
        } else {
            self.folder.as_deref()
        };
        effective != Some(assignments) || self.folder.as_deref() != Some(assignments)
    }
}

#[derive(Default)]
pub(in crate::registry) struct ProjectSetupState {
    folders: BTreeMap<PathBuf, Vec<Assignment>>,
    workspaces: HashMap<WorkspaceId, PersistedWorkspaceSetup>,
}

impl ProjectSetupState {
    pub(in crate::registry) fn folder(
        &self,
        root: &Path,
        canonical_root: &Path,
    ) -> Option<&Vec<Assignment>> {
        self.folders
            .get(canonical_root)
            .or_else(|| self.folders.get(root))
    }

    pub(in crate::registry) fn workspace(
        &self,
        id: WorkspaceId,
    ) -> Option<&PersistedWorkspaceSetup> {
        self.workspaces.get(&id)
    }

    pub(in crate::registry) fn confirm(
        &mut self,
        root: PathBuf,
        assignments: Vec<Assignment>,
        workspace: Option<PersistedWorkspaceSetup>,
    ) {
        self.folders.insert(root, assignments);
        if let Some(workspace) = workspace {
            self.workspaces.insert(workspace.workspace_id, workspace);
        }
    }

    pub(in crate::registry) fn save_into(&self, state: &mut PersistedState) {
        state.project_setups = self
            .folders
            .iter()
            .map(|(root, assignments)| PersistedProjectSetup {
                root_dir: root.clone(),
                assignments: assignments.clone(),
            })
            .collect();
        let registered: HashSet<_> = state.workspaces.iter().map(|ws| ws.id).collect();
        state.workspace_setups = self
            .workspaces
            .values()
            .filter(|setup| registered.contains(&setup.workspace_id))
            .cloned()
            .collect();
        state
            .workspace_setups
            .sort_by_key(|setup| setup.workspace_id.0);
    }

    pub(super) fn restore(&mut self, state: &mut PersistedState) {
        self.folders = std::mem::take(&mut state.project_setups)
            .into_iter()
            .map(|setup| (setup.root_dir, setup.assignments))
            .collect();
        self.workspaces = std::mem::take(&mut state.workspace_setups)
            .into_iter()
            .map(|setup| (setup.workspace_id, setup))
            .collect();
    }

    pub(in crate::registry) fn forget_workspace(&mut self, id: WorkspaceId) {
        self.workspaces.remove(&id);
    }
}

pub(super) fn canonical_setup_root(root: &Path) -> PathBuf {
    super::resolve_project_root(root)
        .unwrap_or_else(|| daedalus_proto::strip_windows_verbatim_prefix(root.to_path_buf()))
}

/// Promote available legacy literal keys. Prefer an existing canonical record
/// when an older snapshot saved different values under both spellings.
pub(super) async fn normalize_project_roots(state: &mut PersistedState) {
    let mut entries: BTreeMap<_, _> = std::mem::take(&mut state.project_setups)
        .into_iter()
        .map(|setup| (setup.root_dir, setup.assignments))
        .collect();
    let mut seen = HashSet::new();
    let roots = entries
        .keys()
        .chain(
            state
                .recent_projects
                .iter()
                .filter(|entry| entry.canonical_root_dir.is_none())
                .map(|entry| &entry.root_dir),
        )
        .filter(|root| seen.insert((*root).clone()))
        .cloned();
    let resolved = super::resolve_project_roots(roots).await;
    for entry in &mut state.recent_projects {
        if entry.canonical_root_dir.is_none() {
            entry.canonical_root_dir = resolved.get(&entry.root_dir).cloned();
        }
    }
    let aliases: BTreeMap<_, _> = resolved
        .into_iter()
        .filter(|(root, canonical)| root != canonical)
        .collect();
    for (alias, canonical) in aliases {
        if let Some(assignments) = entries.remove(&alias) {
            entries.entry(canonical).or_insert(assignments);
        }
    }
    state.project_setups = entries
        .into_iter()
        .map(|(root_dir, assignments)| PersistedProjectSetup {
            root_dir,
            assignments,
        })
        .collect();
}

impl Registry {
    /// Saves an explicit setup as the folder default and, for a versioned workspace,
    /// records one workspace revision with the same assignments.
    pub async fn set_project_setup(
        &self,
        workspace_id: WorkspaceId,
        assignments: Vec<Assignment>,
    ) -> Result<(), ProtoError> {
        self.try_set_project_setup_tracked(workspace_id, assignments, None)
            .await
            .map(|_| ())
    }

    pub(crate) async fn try_set_project_setup_tracked(
        &self,
        workspace_id: WorkspaceId,
        assignments: Vec<Assignment>,
        expected: Option<ProjectSetupBaseline>,
    ) -> Result<(Option<ProjectSetupBaseline>, bool), ProtoError> {
        daedalus_proto::validate_assignments(&assignments).map_err(ProtoError::InvalidRequest)?;
        let lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        // Two workspace IDs can refer to the same folder. Serialize the
        // baseline check with other writes of that folder's default.
        let mode = self.persist_lock.clone().lock_owned().await;
        let review = self.setup_review(workspace_id).await?;
        if let Some(expected) = expected {
            let current = review.baseline();
            if current != expected {
                // An unrelated edit can create the first workbench document
                // and materialize the folder defaults without changing setup.
                let unchanged_defaults = review.workbench.revision > 0
                    && expected.assignments == review.folder
                    && review.workbench.document.assignments
                        == self.initial_workbench(workspace_id).await?.assignments;
                if !unchanged_defaults {
                    return Ok((Some(current), false));
                }
            }
        }
        if !review.needs_save(&assignments) {
            return Ok((None, false));
        }
        self.save_setup_review(workspace_id, review, assignments, lifecycle, mode)
            .await?;
        Ok((None, true))
    }

    pub(crate) async fn launch_saved_assignment(
        &self,
        workspace_id: WorkspaceId,
        expected: Assignment,
        cols: u16,
        rows: u16,
    ) -> Result<PaneSummary, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let _mode = self.persist_lock.lock().await;
        let reviewed = self.setup_review(workspace_id).await?.baseline();
        if !reviewed
            .assignments
            .is_some_and(|assignments| assignments.contains(&expected))
        {
            return Err(ProtoError::InvalidRequest(
                "The saved assignment changed. Open Launch again to review it.".into(),
            ));
        }
        let pane = self
            .install_reviewed_assignment(workspace_id, expected, cols, rows)
            .await?;
        drop(_mode);
        self.persist_state().await;
        Ok(pane)
    }

    async fn setup_review(&self, workspace_id: WorkspaceId) -> Result<SetupReview, ProtoError> {
        let (root_dir, canonical_root) = {
            let workspaces = self.workspaces.read().await;
            let workspace = workspaces
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            (
                workspace.root_dir.clone(),
                workspace.canonical_root_dir.clone(),
            )
        };
        let workbench = self.workbench(workspace_id).await?;
        let folder = self
            .project_setups
            .read()
            .await
            .folder(&root_dir, &canonical_root)
            .cloned();
        Ok(SetupReview {
            root_dir,
            canonical_root,
            workbench,
            folder,
        })
    }

    async fn save_setup_review(
        &self,
        workspace_id: WorkspaceId,
        mut review: SetupReview,
        assignments: Vec<Assignment>,
        lifecycle: OwnedMutexGuard<()>,
        mode: OwnedMutexGuard<PersistenceWriteState>,
    ) -> Result<(OwnedMutexGuard<()>, OwnedMutexGuard<PersistenceWriteState>), ProtoError> {
        let versioned = if review.workbench.revision > 0 {
            review.workbench.revision = next_revision(review.workbench.revision)?;
            review
                .workbench
                .document
                .assignments
                .clone_from(&assignments);
            Some((workspace_id, review.workbench))
        } else {
            None
        };
        self.persist_project_setup(
            review.root_dir,
            review.canonical_root,
            assignments,
            versioned,
            lifecycle,
            mode,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::registry) async fn launch_setup_review(
        &self,
        workspace_id: WorkspaceId,
        expected: ProjectSetupBaseline,
        draft: Option<Vec<Assignment>>,
        launch: Vec<String>,
        cols: u16,
        rows: u16,
    ) -> Result<(SetupLaunch, bool), ProtoError> {
        let lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let mode = self.persist_lock.clone().lock_owned().await;
        let review = self.setup_review(workspace_id).await?;
        let mut baseline = review.baseline();
        if baseline != expected {
            return Ok((
                SetupLaunch {
                    committed: false,
                    baseline,
                    outcomes: Vec::new(),
                },
                false,
            ));
        }
        let reviewed = draft
            .as_deref()
            .or(baseline.assignments.as_deref())
            .unwrap_or(&[]);
        daedalus_proto::validate_assignments(reviewed).map_err(ProtoError::InvalidRequest)?;
        let ids: HashSet<_> = launch.iter().map(String::as_str).collect();
        if ids.len() != launch.len()
            || ids
                .iter()
                .any(|id| !reviewed.iter().any(|entry| entry.id == *id))
        {
            return Err(ProtoError::InvalidRequest(
                "Launch selections must identify distinct assignments in the reviewed setup."
                    .into(),
            ));
        }
        let selected = reviewed
            .iter()
            .filter(|entry| ids.contains(entry.id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        let mut changed = draft.as_ref().is_some_and(|draft| review.needs_save(draft));
        let (_lifecycle, _mode) = if let Some(assignments) = draft.filter(|_| changed) {
            baseline.assignments = Some(assignments.clone());
            self.save_setup_review(workspace_id, review, assignments, lifecycle, mode)
                .await?
        } else {
            (lifecycle, mode)
        };

        let mut installed = false;
        let mut outcomes = Vec::with_capacity(selected.len());
        for assignment in selected {
            let mut outcome = AssignmentOutcome {
                assignment_id: assignment.id.clone(),
                role: assignment.role,
                pane: None,
                error_code: None,
            };
            match self
                .previously_launched_assignment(workspace_id, &assignment)
                .await
            {
                Ok(Some(pane)) => outcome.pane = Some(pane),
                Ok(None) => match self
                    .install_reviewed_assignment(workspace_id, assignment, cols, rows)
                    .await
                {
                    Ok(pane) => {
                        outcome.pane = Some(pane);
                        installed = true;
                        changed = true;
                    }
                    Err(error) => outcome.error_code = Some(setup_error_code(&error).into()),
                },
                Err(error) => outcome.error_code = Some(setup_error_code(&error).into()),
            }
            outcomes.push(outcome);
        }
        drop(_mode);
        if installed {
            self.persist_state().await;
        }
        Ok((
            SetupLaunch {
                committed: true,
                baseline,
                outcomes,
            },
            changed,
        ))
    }

    pub(crate) async fn attach_project_setup(&self, info: &mut WorkspaceInfo) {
        if self
            .managed_runner
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        if let Some(state) = self.configured_workbench(info.id).await {
            info.name = state.document.name;
            info.setup = Some(state.document.assignments);
            return;
        }
        let canonical_root = self
            .workspaces
            .read()
            .await
            .get(&info.id)
            .map(|workspace| workspace.canonical_root_dir.clone());
        info.setup = self
            .project_setups
            .read()
            .await
            .folder(
                &info.root_dir,
                canonical_root.as_deref().unwrap_or(&info.root_dir),
            )
            .cloned();
    }
}

fn setup_error_code(error: &ProtoError) -> &'static str {
    match error {
        ProtoError::WorkspaceNotFound(_) => "workspace_not_found",
        ProtoError::PaneNotFound(_) => "pane_not_found",
        ProtoError::InvalidRequest(_) => "invalid_request",
        ProtoError::Unauthorized(_) => "unauthorized",
        ProtoError::SpawnFailed(_) => "spawn_failed",
        ProtoError::IoError(_) => "io_error",
        ProtoError::Internal(_) => "internal",
    }
}
