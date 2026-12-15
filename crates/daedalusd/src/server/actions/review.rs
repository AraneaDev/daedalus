use super::{ActionOrigin, ActionValue, ProtoError, Registry, WorkspaceId, is_person};
use daedalus_proto::PaneId;

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) enum Read {
    List {
        relative: Option<String>,
        offset: usize,
    },
    Preview(String),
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
        let follow = matches!(read, Read::List { relative: None, .. });
        let (root, cwd) = registry.review_target(workspace, pane, follow).await?;
        tokio::task::spawn_blocking(move || match read {
            Read::List { relative, offset } => {
                crate::review::list_files(&root, cwd.as_deref(), relative.as_deref(), offset)
                    .map(ActionValue::Files)
            }
            Read::Preview(relative) => {
                crate::review::preview(&root, &relative).map(ActionValue::FilePreview)
            }
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }
}
