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
