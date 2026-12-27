//! One pending approval per private connection. Only the challenge crosses
//! back on confirmation. The daemon keeps the reviewed proposal immutable.
use super::{
    action_auth::{Credentials, Grant},
    machine_file,
    machine_policy::{self, Permission},
};
use crate::{
    registry::Registry,
    review::{changes, commit},
};
use daedalus_proto::{
    PaneId, ProtoError, ResponsePayload, WorkspaceId,
    actions_v2::{ChangeSet, DiffSection, FilePreview},
    encode_frame,
};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

const LIMIT: usize = 1024 * 1024;
type Target = (PathBuf, Option<PathBuf>);

pub(super) struct Request {
    pub machine: String,
    pub workspace: WorkspaceId,
    pub pane: PaneId,
    pub revision: String,
    pub message: String,
}

pub(super) struct Review {
    request: Request,
    target: Target,
    root: changes::Checkout,
    changes: ChangeSet,
    digest: [u8; 32],
    grant: Grant,
    epoch: Uuid,
    challenge: Uuid,
    expires: Instant,
}

fn invalid(reason: &str) -> ProtoError {
    ProtoError::InvalidRequest(reason.into())
}
fn stale() -> ProtoError {
    invalid("The commit review expired or changed. Review Changes again.")
}
fn too_large() -> ProtoError {
    invalid(
        "The commit review exceeds 128 paths, 256 KiB per patch or 1 MiB total. Use Git on the host.",
    )
}
fn check_patch(section: DiffSection, preview: &FilePreview) -> Result<(), ProtoError> {
    if preview.truncated {
        return Err(too_large());
    }
    let Some(text) = preview.text.as_deref() else {
        return Err(invalid(
            "Binary or non-UTF-8 files cannot be reviewed for a machine commit.",
        ));
    };
    if text.len() as u64 != preview.size || (section != DiffSection::Untracked && text.is_empty()) {
        return Err(invalid(
            "Git returned an incomplete patch. Review Changes again.",
        ));
    }
    if section != DiffSection::Untracked
        && text
            .lines()
            .any(|line| line.starts_with("Binary files ") || line == "GIT binary patch")
    {
        return Err(invalid("Git reported a binary patch. Use Git on the host."));
    }
    Ok(())
}

// A file may change and revert between two status reads. Include the
// complete response in the comparison, down to each rendered patch byte.
async fn render(
    target: &Target,
    root: &changes::Checkout,
    changes: &ChangeSet,
    challenge: Uuid,
) -> Result<(ResponsePayload, [u8; 32]), ProtoError> {
    let mut patches = vec![];
    let mut budget = LIMIT;
    for entry in &changes.entries {
        if entry.conflicted {
            return Err(invalid("Resolve Git conflicts before requesting a commit."));
        }
        for (section, needed) in [
            (
                DiffSection::Staged,
                !matches!(entry.index.as_str(), " " | "?"),
            ),
            (
                DiffSection::Unstaged,
                !matches!(entry.worktree.as_str(), " " | "?"),
            ),
            (DiffSection::Untracked, entry.index == "?"),
        ] {
            if needed {
                let patch = changes::preview(root, entry, section).await?;
                check_patch(section, &patch)?;
                budget = budget
                    .checked_sub(patch.text.as_ref().map_or(0, String::len))
                    .ok_or_else(too_large)?;
                patches.push((entry.path.clone(), section, patch));
            }
        }
    }
    if &changes::list_checkout(&target.0, root).await? != changes {
        return Err(stale());
    }
    let reply = ResponsePayload::MachineCommitReview {
        challenge,
        checkout: root.path.clone(),
        changes: changes.clone(),
        patches,
    };
    let bytes = encode_frame(&reply).map_err(|_| too_large())?;
    if bytes.len() > LIMIT {
        return Err(too_large());
    }
    Ok((reply, Sha256::digest(bytes).into()))
}

impl Request {
    pub(super) async fn prepare(
        self,
        registry: &Registry,
        credentials: &Credentials,
        grant: Grant,
    ) -> Result<(Review, ResponsePayload), ProtoError> {
        credentials.revalidate(grant)?;
        machine_policy::authorize(registry, grant, &self.machine, Permission::Commit)?;
        commit::validate_message(&self.message)?;
        let state = registry.state_path().ok_or_else(stale)?;
        let target = registry
            .review_target(self.workspace, self.pane, true)
            .await?;
        let cwd = target.1.as_deref().ok_or_else(stale)?;
        machine_file::review_access(state, &self.machine, cwd, &[])?;
        let root = changes::checkout(&target.0, Some(cwd)).await?;
        machine_file::review_access(state, &self.machine, &root.path, &[])?;
        let changes = changes::list_checkout(&target.0, &root).await?;
        if changes.revision != self.revision {
            return Err(stale());
        }
        if changes.entries.is_empty() || changes.branch.is_none() {
            return Err(invalid(
                "Choose a branch with changes before requesting a commit.",
            ));
        }
        if changes.entries.len() > 128 {
            return Err(too_large());
        }
        machine_file::review_access(state, &self.machine, &root.path, &changes.entries)?;
        let challenge = Uuid::new_v4();
        let (reply, digest) = render(&target, &root, &changes, challenge).await?;
        let review = Review {
            request: self,
            target,
            root,
            changes,
            digest,
            grant,
            epoch: registry.action_cursor().await.epoch,
            challenge,
            expires: Instant::now() + Duration::from_secs(60),
        };
        review
            .check(registry, credentials, grant, challenge)
            .await?;
        Ok((review, reply))
    }
}

impl Review {
    async fn check(
        &self,
        registry: &Registry,
        credentials: &Credentials,
        grant: Grant,
        challenge: Uuid,
    ) -> Result<(), ProtoError> {
        let r = &self.request;
        if self.grant != grant
            || challenge != self.challenge
            || self.epoch != registry.action_cursor().await.epoch
            || self.target != registry.review_target(r.workspace, r.pane, true).await?
        {
            return Err(stale());
        }
        use std::os::unix::fs::MetadataExt;
        // Hold the original descriptor across confirmation. A directory
        // replaced at the same path cannot reuse its device/inode pair.
        let identity = |dir: &std::fs::File| {
            dir.metadata()
                .map(|m| (m.dev(), m.ino()))
                .map_err(|_| stale())
        };
        let current =
            crate::file_read::open_workspace_path(&self.root.path, std::path::Path::new(""), true)?;
        if identity(&current)? != identity(&self.root.directory)? {
            return Err(stale());
        }
        machine_file::review_access(
            registry.state_path().ok_or_else(stale)?,
            &r.machine,
            &self.root.path,
            &self.changes.entries,
        )?;
        credentials.revalidate(grant)?;
        machine_policy::authorize(registry, grant, &r.machine, Permission::Commit)?;
        if Instant::now() >= self.expires {
            return Err(stale());
        }
        Ok(())
    }
}

pub(super) async fn confirm(
    registry: &Registry,
    credentials: &Credentials,
    grant: Grant,
    review: Option<Review>,
    challenge: Uuid,
) -> Result<ResponsePayload, ProtoError> {
    let review = review.ok_or_else(stale)?;
    // A prepared reference hook can change Git's patch rendering without
    // changing the revision. Repeat the full review inside the transaction.
    let recheck = || async {
        review
            .check(registry, credentials, grant, challenge)
            .await?;
        if changes::list_checkout(&review.target.0, &review.root).await? != review.changes
            || render(&review.target, &review.root, &review.changes, challenge)
                .await?
                .1
                != review.digest
        {
            return Err(stale());
        }
        review.check(registry, credentials, grant, challenge).await
    };
    recheck().await?;
    let request = &review.request;
    let id = commit::commit_all(
        &review.target.0,
        review.target.1.as_deref(),
        &request.revision,
        commit::Message::Confirmed(&request.message),
        recheck(),
    )
    .await?;
    Ok(ResponsePayload::MachineCommitted { id })
}

#[cfg(test)]
#[test]
fn machine_commit_incomplete_patches_are_refused() {
    for text in [
        None,
        Some(""),
        Some("diff --git a/a b/a\nBinary files a/a and b/a differ\n"),
        Some("GIT binary patch\n"),
    ] {
        let patch = FilePreview {
            text: text.map(String::from),
            size: text.map_or(0, |s| s.len() as u64),
            truncated: false,
        };
        assert!(check_patch(DiffSection::Staged, &patch).is_err());
    }
    let mut patch = FilePreview {
        text: Some("ok".into()),
        size: 2,
        truncated: true,
    };
    assert!(check_patch(DiffSection::Untracked, &patch).is_err());
    patch.truncated = false;
    patch.size = 3;
    assert!(check_patch(DiffSection::Untracked, &patch).is_err());
}
