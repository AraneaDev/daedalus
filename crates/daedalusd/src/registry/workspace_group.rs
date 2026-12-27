use super::persistence::WorkspaceChange;
use super::{Registry, canonicalize};
use crate::worktree;
use daedalus_proto::{
    CloseGroupMember, CloseGroupPane, CloseGroupPreview, ProtoError, WorkspaceId,
};
use std::collections::HashSet;
use std::path::PathBuf;
use tokio::sync::OwnedMutexGuard;

struct Candidate {
    id: WorkspaceId,
    name: String,
    path: PathBuf,
    registered: Option<PathBuf>,
    repository: Option<PathBuf>,
    deferred: bool,
}

fn stale() -> ProtoError {
    ProtoError::InvalidRequest(
        "The linked workspace group changed. Review it again before closing.".into(),
    )
}

fn verified_members(
    primary: PathBuf,
    candidates: Vec<Candidate>,
    allow_redundant: bool,
) -> Result<Vec<CloseGroupMember>, ProtoError> {
    let listed = worktree::discover_worktrees(&primary).map_err(ProtoError::InvalidRequest)?;
    let mut roots = HashSet::new();
    let mut verified_primary = false;
    for entry in listed {
        let path = canonicalize(&entry.path).unwrap_or(entry.path);
        if entry.is_primary {
            if verified_primary || path != primary {
                return Err(stale());
            }
            verified_primary = true;
        }
        if !roots.insert(path) {
            return Err(stale());
        }
    }
    if !verified_primary {
        return Err(stale());
    }
    let mut members = Vec::new();
    let mut seen = HashSet::new();
    let mut ambiguous = false;
    for candidate in candidates {
        // An old registration can name a symlink underneath the primary which
        // resolves to a linked checkout. Test both targets before exclusion.
        let current = canonicalize(&candidate.path).ok();
        let root = candidate.registered.as_ref().unwrap_or(&candidate.path);
        if !roots.contains(root) && !current.as_ref().is_some_and(|path| roots.contains(path)) {
            // A subdirectory is not a checkout. A former linked checkout outside
            // all listed roots, however, cannot be silently dropped from review.
            if candidate.repository.as_ref() == Some(&primary)
                && !roots.iter().any(|checkout| root.starts_with(checkout))
            {
                return Err(stale());
            }
            continue;
        }
        // A directory may have become its own repository after registration.
        // The live listing verified the primary above. Check each link from its
        // own root as well, and always require the original canonical target.
        if candidate.registered.is_none()
            || current.as_ref() != Some(root)
            || (root != &primary && worktree::primary_checkout(root).as_ref() != Some(&primary))
        {
            return Err(stale());
        }
        ambiguous |= !seen.insert(root.clone());
        members.push(CloseGroupMember {
            id: candidate.id,
            name: candidate.name,
            root: root.clone(),
            deferred: candidate.deferred,
            panes: Vec::new(),
            team: None,
        });
    }
    if !seen.contains(&primary) {
        return Err(stale());
    }
    if seen.len() < 2 {
        return Ok(Vec::new());
    }
    // A state-only close may release one primary registration while another
    // active, verified primary stays open. Never use this for group execution.
    if allow_redundant
        && members
            .iter()
            .filter(|member| !member.deferred && member.root == primary)
            .count()
            > 1
    {
        return Ok(Vec::new());
    }
    if ambiguous {
        return Err(ProtoError::InvalidRequest("Multiple workspaces use the same checkout. Resolve duplicate registrations before closing the group.".into()));
    }
    members.sort_by_key(|member| member.id.0);
    Ok(members)
}

impl Registry {
    pub(super) async fn is_primary_workspace(&self, id: WorkspaceId) -> Result<bool, ProtoError> {
        let root = {
            let workspaces = self.workspaces.read().await;
            let ws = workspaces
                .get(&id)
                .ok_or(ProtoError::WorkspaceNotFound(id))?;
            if ws.project.repository.as_ref() == Some(&ws.canonical_root_dir) {
                return Ok(true);
            }
            ws.canonical_root_dir.clone()
        };
        // A nested checkout may still have the outer repository cached from
        // before git init. Recheck both absent and non-primary discoveries.
        tokio::task::spawn_blocking(move || {
            if matches!(root.join(".git").try_exists(), Ok(false)) {
                return Ok(false);
            }
            let listed = worktree::discover_worktrees(&root).map_err(ProtoError::InvalidRequest)?;
            Ok(listed.iter().any(|entry| {
                entry.is_primary && canonicalize(&entry.path).ok().as_ref() == Some(&root)
            }))
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    async fn group_members(
        &self,
        id: WorkspaceId,
        allow_redundant: bool,
    ) -> Result<Vec<CloseGroupMember>, ProtoError> {
        if !self.is_primary_workspace(id).await? {
            return Ok(Vec::new());
        }
        let (primary, candidates) = {
            let workspaces = self.workspaces.read().await;
            let ws = workspaces
                .get(&id)
                .ok_or(ProtoError::WorkspaceNotFound(id))?;
            let deferred = self.deferred_workspaces.read().await;
            if workspaces.len() == 1 && deferred.is_empty() {
                return Ok(Vec::new());
            }
            let candidates = workspaces
                .values()
                .map(|record| Candidate {
                    id: record.id,
                    name: record.name.clone(),
                    path: record.root_dir.clone(),
                    registered: record.registered_checkout_root.clone(),
                    repository: record.project.repository.clone(),
                    deferred: false,
                })
                .chain(deferred.iter().map(|entry| Candidate {
                    id: entry.id,
                    name: entry.name.clone(),
                    path: entry.root_dir.clone(),
                    registered: entry.registered_checkout_root.clone(),
                    repository: None,
                    deferred: true,
                }))
                .collect();
            (ws.canonical_root_dir.clone(), candidates)
        };
        tokio::task::spawn_blocking(move || verified_members(primary, candidates, allow_redundant))
            .await
            .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    pub(super) async fn guard_primary_close(
        &self,
        id: WorkspaceId,
        state_only: bool,
    ) -> Result<(), ProtoError> {
        let members = self.group_members(id, state_only).await?;
        if members.is_empty() {
            return Ok(());
        }
        let affected = members
            .iter()
            .map(|member| format!("{:?} ({}, {:?})", member.name, member.id, member.root))
            .collect::<Vec<_>>()
            .join(", ");
        Err(ProtoError::InvalidRequest(format!(
            "Closing this primary workspace affects linked workspaces: {affected}. Review with workspace close {id} --group --preview."
        )))
    }

    pub(crate) async fn preview_close_group(
        &self,
        id: WorkspaceId,
    ) -> Result<Option<CloseGroupPreview>, ProtoError> {
        let _registration = self.create_lock.lock().await;
        let mut members = self.group_members(id, true).await?;
        if members.is_empty() {
            return Ok(None);
        }
        let _guards = self.inspect_group(&mut members).await?;
        Ok(Some(CloseGroupPreview {
            epoch: self.action_cursor().await.epoch,
            primary: id,
            members,
        }))
    }

    async fn inspect_group(
        &self,
        members: &mut [CloseGroupMember],
    ) -> Result<Vec<OwnedMutexGuard<()>>, ProtoError> {
        let mut guards = Vec::new();
        for member in members.iter().filter(|member| !member.deferred) {
            guards.push(self.lock_workspace_lifecycle(member.id).await?);
        }
        let locks = guards;
        let mut guards = Vec::with_capacity(locks.len());
        for (member, guard) in members
            .iter_mut()
            .filter(|member| !member.deferred)
            .zip(locks)
        {
            let (board, guard) = self.board_under_lock(member.id, guard).await?;
            guards.push(guard);
            member.team = board.team;
            let ids = self
                .workspaces
                .read()
                .await
                .get(&member.id)
                .ok_or_else(stale)?
                .pane_ids
                .clone();
            for id in ids {
                let handle = self.get_pane(id).await?;
                let summary = handle.summary().await?;
                if handle.workspace_id() != member.id || summary.id != id {
                    return Err(stale());
                }
                let root_pid = if let Some(root) = handle.monitor_root() {
                    tokio::task::spawn_blocking(move || {
                        if !root.is_current() {
                            return Err(stale());
                        }
                        Ok(root.live_pid())
                    })
                    .await
                    .map_err(|error| ProtoError::Internal(error.to_string()))??
                } else {
                    None
                };
                member.panes.push(CloseGroupPane {
                    id,
                    role: summary.role,
                    status: summary.status,
                    root_pid,
                });
            }
            member.panes.sort_by_key(|pane| pane.id.0);
        }
        Ok(guards)
    }

    pub(crate) async fn close_workspace_group(
        &self,
        preview: &CloseGroupPreview,
    ) -> Result<Vec<daedalus_proto::PaneId>, ProtoError> {
        if self.action_cursor().await.epoch != preview.epoch {
            return Err(stale());
        }
        // Derive the lock set ourselves. Never trust a client-supplied ordering or ID.
        let mut members = self.group_members(preview.primary, false).await?;
        if members.is_empty() {
            return Err(stale());
        }
        let mut teams = Vec::new();
        for member in members.iter().filter(|member| !member.deferred) {
            teams.push(self.team_lock(member.id).await);
        }
        let _registration = self.create_lock.lock().await;
        if self.group_members(preview.primary, false).await? != members {
            return Err(stale());
        }
        let _guards = self.inspect_group(&mut members).await?;
        if members != preview.members {
            return Err(stale());
        }
        let unverified = self
            .commit_workspace_change(WorkspaceChange::CloseGroup {
                primary: preview.primary,
                // Carry private handles into the commit worker while all member
                // lifecycle locks are held. A rejected snapshot leaves them running.
                jobs: members
                    .iter()
                    .flat_map(|member| self.jobs.running(member.id))
                    .collect(),
                ids: members.iter().map(|member| member.id).collect(),
            })
            .await?;
        for member in members {
            self.forget_team_lock(member.id);
        }
        Ok(unverified)
    }
}
