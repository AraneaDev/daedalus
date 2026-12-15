use super::{ActionOrigin, ActionValue, ProtoError, Registry, WorkspaceId, is_person};
use daedalus_proto::PaneId;

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) enum Read {
    List {
        relative: Option<String>,
        offset: usize,
    },
    Preview(String),
    Changes,
    Diff {
        revision: String,
        path: String,
        section: daedalus_proto::actions_v2::DiffSection,
    },
}

pub(super) async fn read(
    registry: &Registry,
    origin: ActionOrigin,
    workspace: WorkspaceId,
    pane: PaneId,
    read: Read,
) -> Result<ActionValue, ProtoError> {
    if !is_person(origin) {
        return Err(ProtoError::Unauthorized(
            "Only the person can browse workspace files.".into(),
        ));
    }
    #[cfg(not(unix))]
    {
        let _ = (registry, workspace, pane, read);
        Err(ProtoError::InvalidRequest(
            "Files requires a Unix daemon.".into(),
        ))
    }
    #[cfg(unix)]
    {
        let follow = matches!(
            read,
            Read::List { relative: None, .. } | Read::Changes | Read::Diff { .. }
        );
        let (root, cwd) = registry.review_target(workspace, pane, follow).await?;
        let result = match read {
            Read::Changes => {
                return crate::review::changes::list(&root, cwd.as_deref())
                    .await
                    .map(ActionValue::Changes);
            }
            Read::Diff {
                revision,
                path,
                section,
            } => {
                return crate::review::changes::diff(
                    &root,
                    cwd.as_deref(),
                    &revision,
                    &path,
                    section,
                )
                .await
                .map(ActionValue::FilePreview);
            }
            Read::List { relative, offset } => {
                tokio::task::spawn_blocking(move || {
                    crate::review::list_files(&root, cwd.as_deref(), relative.as_deref(), offset)
                        .map(ActionValue::Files)
                })
                .await
            }
            Read::Preview(relative) => {
                tokio::task::spawn_blocking(move || {
                    crate::review::preview(&root, &relative).map(ActionValue::FilePreview)
                })
                .await
            }
        };
        result.map_err(|error| ProtoError::Internal(error.to_string()))?
    }
}

pub(super) async fn commit(
    registry: &Registry,
    workspace: WorkspaceId,
    pane: PaneId,
    revision: &str,
    message: &str,
) -> Result<ActionValue, ProtoError> {
    #[cfg(not(unix))]
    {
        let _ = (registry, workspace, pane, revision, message);
        Err(ProtoError::InvalidRequest(
            "Commit all requires a Unix daemon.".into(),
        ))
    }
    #[cfg(unix)]
    {
        let target = registry.review_target(workspace, pane, true).await?;
        crate::review::commit::commit_all(
            &target.0,
            target.1.as_deref(),
            revision,
            message,
            async {
                if registry.review_target(workspace, pane, true).await? != target {
                    return Err(ProtoError::InvalidRequest(
                        "The terminal changed directory. Review Changes again.".into(),
                    ));
                }
                Ok(())
            },
        )
        .await
        .map(ActionValue::Committed)
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn phase_03_worktree_switch_during_hook_cancels_publication() {
    use crate::{
        shell_integration::ShellIntegration,
        supervisor::{IsolationMode, Supervisor},
    };
    use daedalus_proto::PaneRole;
    use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command, time::Duration};

    fn git(root: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
    }
    fn state(root: &Path) -> (String, Vec<u8>) {
        let index = git(root, &["rev-parse", "--git-path", "index"]);
        (
            git(root, &["rev-parse", "HEAD"]),
            fs::read(root.join(index)).unwrap(),
        )
    }
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().canonicalize().unwrap();
    let main = workspace.join("main");
    let linked = workspace.join("linked");
    fs::create_dir(&main).unwrap();
    git(&main, &["init", "-b", "main"]);
    for (name, value) in [
        ("user.name", "Review"),
        ("user.email", "review@example.org"),
        ("commit.gpgSign", "false"),
        ("core.hooksPath", ".git/hooks"),
    ] {
        git(&main, &["config", name, value]);
    }
    git(&main, &["commit", "--allow-empty", "-m", "base"]);
    git(&main, &["worktree", "add", "-b", "linked", "../linked"]);
    for root in [&main, &linked] {
        fs::write(root.join("note"), "staged").unwrap();
        git(root, &["add", "note"]);
        fs::write(root.join("note"), "working").unwrap();
    }
    let hook = main.join(".git/hooks/pre-commit");
    fs::write(
        &hook,
        "#!/bin/sh\ntouch .git/started\nwhile ! test -f .git/resume; do sleep 0.02; done\n",
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let registry = Registry::new(
        Supervisor::with_mode(IsolationMode::PgidFallback),
        ShellIntegration::prepare(&workspace).unwrap(),
        tokio::sync::broadcast::channel(64).0,
    );
    let id = registry
        .create_workspace("Switch".into(), workspace.clone(), Default::default())
        .await
        .unwrap()
        .id;
    let script = r#"cd main
printf '\033]7;file://localhost%s\007' "$PWD"
while ! test -f .git/started; do sleep 0.02; done
cd ../linked
printf '\033]7;file://localhost%s\007' "$PWD"
exec /bin/cat"#;
    let pane = registry
        .spawn_pane(
            id,
            PaneRole::Agent,
            Some(vec!["/bin/sh".into(), "-c".into(), script.into()]),
            None,
            80,
            24,
            Default::default(),
        )
        .await
        .unwrap()
        .id;
    let handle = registry.get_pane(pane).await.unwrap();
    let wait_for_cwd = async |path: &Path| {
        tokio::time::timeout(Duration::from_secs(8), async {
            while handle.summary().await.unwrap().cwd.as_deref() != Some(path) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    };
    wait_for_cwd(&main).await;
    let ActionValue::Changes(set) = read(
        &registry,
        ActionOrigin::HumanAuthenticated,
        id,
        pane,
        Read::Changes,
    )
    .await
    .unwrap() else {
        panic!("expected checkout review")
    };
    let before = (state(&main), state(&linked));
    let (result, ()) = tokio::join!(
        commit(&registry, id, pane, &set.revision, "reviewed"),
        async {
            wait_for_cwd(&linked).await;
            fs::write(main.join(".git/resume"), "").unwrap();
        }
    );
    registry.close_all().await;
    assert!(
        matches!(result,Err(ProtoError::InvalidRequest(ref detail)) if detail.contains("changed directory")),
        "{result:?}"
    );
    assert_eq!(before, (state(&main), state(&linked)));
}
