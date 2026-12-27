//! Shared organization lives beside the recovery slots it references. No viewer state.
mod images;
mod records;

use super::Registry;
use super::panes::{PaneInstallKind, PaneLaunch};
use crate::recovery::{Recovery, plain};
use daedalus_proto::actions_v2::TerminalTasks;
use daedalus_proto::task_tree::{TaskLayout, Trees};
use daedalus_proto::{PaneId, PaneRole, PaneStatus, PaneSummary, ProtoError, WorkspaceId};
use std::collections::HashSet;
use std::path::PathBuf;
use uuid::Uuid;

pub(super) fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.chars().count() <= 120 && label.chars().all(plain)
}

// Reuse the same constraints at restore and save. Restore can salvage intact entries,
// while a submitted edit must be valid in its entirety.
fn retain_valid(tasks: &mut TerminalTasks, owned: &HashSet<PaneId>) {
    let mut groups = HashSet::new();
    let mut assigned = HashSet::new();
    tasks.tabs.retain_mut(|tab| {
        if tab.id.is_nil()
            || !valid_label(&tab.name)
            || !(15..=85).contains(&tab.ratio)
            || groups.len() >= 128
            || !groups.insert(tab.id)
        {
            return false;
        }
        tab.panes
            .retain(|id| owned.contains(id) && assigned.insert(*id));
        true
    });
    let mut parked = HashSet::new();
    tasks
        .parked
        .retain(|id| owned.contains(id) && parked.insert(*id));
    tasks.names.retain(|key, label| {
        valid_label(label)
            && Uuid::parse_str(key)
                .is_ok_and(|id| id.to_string() == *key && owned.contains(&PaneId(id)))
    });
}

impl Recovery {
    pub(crate) fn normalize_tasks(&mut self) {
        let before = self.tasks.clone();
        let owned = self.panes.iter().map(|p| p.id).collect();
        self.normalize_records(&owned);
        retain_valid(&mut self.tasks, &owned);
        let count = self.trees.len();
        self.trees.retain(|key, tree| {
            self.tasks
                .tabs
                .iter()
                .any(|tab| tab.id.to_string() == *key && tree.matches(tab))
        });
        if before != self.tasks || count != self.trees.len() {
            self.tasks.revision = self.tasks.revision.saturating_add(1);
        }
    }

    pub(crate) fn update_task_pane(&mut self, old: PaneId, new: Option<PaneId>) {
        self.remap_labels(old, new);
        self.remap_task_membership(old, new);
    }

    pub(super) fn remap_task_membership(&mut self, old: PaneId, new: Option<PaneId>) {
        let tasks = &mut self.tasks;
        let mut changed = false;
        for ids in tasks
            .tabs
            .iter_mut()
            .map(|tab| &mut tab.panes)
            .chain([&mut tasks.parked])
        {
            if let Some(index) = ids.iter().position(|id| *id == old) {
                if let Some(id) = new {
                    ids[index] = id;
                } else {
                    ids.remove(index);
                }
                changed = true;
            }
        }
        if let Some(name) = tasks.names.remove(&old.to_string()) {
            if let Some(id) = new {
                tasks.names.insert(id.to_string(), name);
            }
            changed = true;
        }
        if changed {
            self.trees.retain(|key, tree| {
                let Some(tab) = tasks.tabs.iter_mut().find(|tab| tab.id.to_string() == *key) else {
                    return false;
                };
                let Some(updated) = tree.map_leaves(&|id| if id == old { new } else { Some(id) })
                else {
                    return false;
                };
                updated.project(tab);
                *tree = updated;
                tab.panes.len() > 1
            });
            tasks.revision = tasks.revision.saturating_add(1);
        }
    }
}

impl Registry {
    pub(crate) async fn terminal_tasks(
        &self,
        id: WorkspaceId,
    ) -> Result<TerminalTasks, ProtoError> {
        let map = self.workspaces.read().await;
        Ok(map
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?
            .recovery
            .tasks
            .clone())
    }

    pub(crate) async fn terminal_task_trees(
        &self,
        id: WorkspaceId,
    ) -> Result<TaskLayout, ProtoError> {
        let map = self.workspaces.read().await;
        let recovery = &map
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?
            .recovery;
        Ok(TaskLayout {
            tasks: recovery.tasks.clone(),
            trees: recovery.trees.clone(),
        })
    }

    pub(crate) async fn save_terminal_tasks(
        &self,
        id: WorkspaceId,
        tasks: TerminalTasks,
    ) -> Result<TerminalTasks, ProtoError> {
        Ok(self.save_task_layout(id, tasks, None).await?.tasks)
    }

    pub(crate) async fn save_task_layout(
        &self,
        id: WorkspaceId,
        mut tasks: TerminalTasks,
        trees: Option<Trees>,
    ) -> Result<TaskLayout, ProtoError> {
        let mut saved = TaskLayout::default();
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        self.edit_recovery(id, |recovery, _| {
            if tasks.revision != recovery.tasks.revision {
                return Err(ProtoError::InvalidRequest(
                    "Terminal tasks changed. Refresh and retry.".into(),
                ));
            }
            let owned = recovery.panes.iter().map(|p| p.id).collect();
            let mut checked = tasks.clone();
            retain_valid(&mut checked, &owned);
            if tasks != checked {
                return Err(ProtoError::InvalidRequest(
                    "Invalid task name, ID, split ratio or pane membership.".into(),
                ));
            }
            // A legacy edit can still rename or park panes, but each nested
            // tab must retain exactly the same projection, including its root.
            let trees = trees.unwrap_or_else(|| recovery.trees.clone());
            if trees.iter().any(|(key, tree)| {
                !tasks.tabs.iter().any(|tab| tab.id.to_string() == *key && tree.matches(tab))
            }) {
                return Err(ProtoError::InvalidRequest(
                    "Invalid nested split or changed projection. Refresh and use a client with nested task support.".into(),
                ));
            }
            tasks.revision = tasks.revision.checked_add(1).ok_or_else(|| {
                ProtoError::InvalidRequest("Terminal task revision exhausted.".into())
            })?;
            recovery.tasks = tasks.clone();
            recovery.trees = trees.clone();
            saved = TaskLayout { tasks, trees };
            Ok(())
        })
        .await?;
        Ok(saved)
    }

    pub(super) async fn valid_pane_view(
        &self,
        workspace: WorkspaceId,
        pane: PaneId,
        revision: u64,
    ) -> bool {
        self.live_terminal(workspace, pane).await.is_ok()
            && self.terminal_tasks(workspace).await.is_ok_and(|tasks| {
                tasks.revision == revision
                    && !tasks.parked.contains(&pane)
                    && tasks.tabs.iter().any(|tab| tab.panes.contains(&pane))
            })
    }

    async fn live_terminal(
        &self,
        workspace: WorkspaceId,
        pane: PaneId,
    ) -> Result<(crate::pane_actor::PaneHandle, PaneSummary, bool), ProtoError> {
        let handle = self.get_pane(pane).await?;
        if handle.workspace_id() != workspace {
            return Err(ProtoError::PaneNotFound(pane));
        }
        let (summary, local) = handle.summary_with_cwd_origin().await?;
        if matches!(summary.status, PaneStatus::Exited { .. }) {
            return Err(ProtoError::PaneNotFound(pane));
        }
        Ok((handle, summary, local))
    }

    #[cfg(unix)]
    pub(crate) async fn review_target(
        &self,
        id: WorkspaceId,
        pane: PaneId,
        follow: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), ProtoError> {
        let (handle, summary, local) = self.live_terminal(id, pane).await?;
        let cwd = if follow && local {
            terminal_cwd(handle, summary.cwd).await?
        } else {
            None
        };
        let workspaces = self.workspaces.read().await;
        let ws = workspaces
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?;
        Ok((ws.canonical_root_dir.clone(), cwd))
    }

    pub(crate) async fn new_shell(
        &self,
        id: WorkspaceId,
        sibling: Option<PaneId>,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<PaneSummary, ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        let mut cwd = cwd.map(PathBuf::from);
        if let Some(pane) = sibling {
            let (handle, summary, local) = self.live_terminal(id, pane).await?;
            if cwd.is_none() {
                if !local {
                    return Err(ProtoError::InvalidRequest("The sibling reported a directory on another host. Choose an absolute path on the daemon host.".into()));
                }
                cwd = terminal_cwd(handle, summary.cwd).await?;
            }
        }
        let cwd = {
            let map = self.workspaces.read().await;
            let ws = map.get(&id).ok_or(ProtoError::WorkspaceNotFound(id))?;
            cwd.or_else(|| {
                ws.recovery
                    .panes
                    .iter()
                    .find(|p| Some(p.id) == sibling)
                    .map(|p| p.cwd.clone())
            })
            .unwrap_or_else(|| ws.root_dir.clone())
        };
        if !cwd.is_absolute()
            || cwd.to_str().is_none()
            || !tokio::fs::metadata(&cwd).await.is_ok_and(|m| m.is_dir())
        {
            return Err(ProtoError::InvalidRequest(
                "Choose an existing absolute directory on the daemon host.".into(),
            ));
        }
        let mut launch = PaneLaunch::new(
            id,
            PaneRole::Agent,
            None,
            cols,
            rows,
            PaneInstallKind::Extra,
        );
        launch.cwd = Some(cwd);
        self.install_pane(launch).await
    }
}

pub(super) async fn terminal_cwd(
    handle: crate::pane_actor::PaneHandle,
    cwd: Option<PathBuf>,
) -> Result<Option<PathBuf>, ProtoError> {
    // Direct processes and shells without integration may not report OSC 7.
    #[cfg(target_os = "linux")]
    if cwd.is_none()
        && let Some(root) = handle.monitor_root()
    {
        return tokio::task::spawn_blocking(move || {
            let pid = root.live_pid()?;
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            let link = format!("/proc/{pid}/cwd");
            let directory = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(nix::libc::O_PATH | nix::libc::O_DIRECTORY)
                .open(&link)
                .ok()?;
            let held = directory.metadata().ok()?;
            let path = std::fs::read_link(link).ok()?;
            // Linux appends " (deleted)" to an unlinked cwd. A real sibling
            // may have that exact name. Check identity against the pinned cwd.
            let named = std::fs::metadata(&path).ok()?;
            (held.dev() == named.dev() && held.ino() == named.ino() && root.is_current())
                .then_some(path)
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()));
    }
    #[cfg(not(target_os = "linux"))]
    drop(handle);

    Ok(cwd)
}

#[cfg(all(test, unix))]
mod tests;
