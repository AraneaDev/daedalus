//! Action availability for `GET /api/v2/actions`: which actions apply to the
//! workspace, pane and UI session named in the query, and why the rest do not.

use crate::registry::Registry;
use daedalus_proto::WorkspaceId;
use daedalus_proto::actions_v2::client_local;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct CatalogScope {
    query: bool,
    workspace: Option<WorkspaceId>,
    pane: Option<daedalus_proto::PaneId>,
    session: Option<Uuid>,
}

impl CatalogScope {
    pub(super) fn parse(query: Option<&str>) -> Result<Self, ()> {
        let mut scope = Self::default();
        if let Some(query) = query {
            scope.query = true;
            for field in query.split('&') {
                match field.split_once('=') {
                    Some(("workspace_id", value)) if scope.workspace.is_none() => {
                        scope.workspace = Some(WorkspaceId(Uuid::parse_str(value).map_err(|_| ())?))
                    }
                    Some(("pane_id", value)) if scope.pane.is_none() => {
                        scope.pane = Some(daedalus_proto::PaneId(
                            Uuid::parse_str(value).map_err(|_| ())?,
                        ))
                    }
                    Some(("session_id", value)) if scope.session.is_none() => {
                        scope.session = Some(Uuid::parse_str(value).map_err(|_| ())?)
                    }
                    _ => return Err(()),
                }
            }
        }
        Ok(scope)
    }
}

/// Builds the v2 catalog body, marking each action's availability for `scope`.
pub(super) async fn catalog(registry: &Registry, scope: CatalogScope) -> Value {
    let pane = match scope.pane {
        Some(id) => registry.get_pane(id).await.ok(),
        None => None,
    };
    let workspace = match scope.workspace {
        Some(id) => registry
            .workspace_action_index()
            .await
            .into_iter()
            .any(|(workspace, _)| workspace == id),
        None => false,
    };
    let actions = daedalus_proto::actions_v2::catalog()
        .into_iter()
        .map(|definition| {
            let properties = &definition.input_schema["properties"]["request"]["properties"];
            let required = &definition.input_schema["properties"]["request"]["required"];
            let requires_workspace = required
                .as_array()
                .is_some_and(|required| required.iter().any(|item| item == "workspace_id"));
            let requires_pane = ["pane_id", "runner_pane_id", "pane"]
                .into_iter()
                .any(|field| properties.get(field).is_some());
            let reason = if scope.query && client_local::is_operation(&definition.id) {
                scope
                    .session
                    .map_or(Some("Select a connected client window or tab."), |id| {
                        registry.client_local_unavailable(id, &definition.id)
                    })
            } else if !cfg!(unix)
                && matches!(
                    definition.id.as_str(),
                    "files.list"
                        | "files.preview"
                        | "changes.list"
                        | "changes.diff"
                        | "changes.commit_all"
                )
            {
                Some("File browsing is unavailable on this daemon host.")
            } else if definition.id == "terminal.preview_image" && !cfg!(unix) {
                Some("Image previews are unavailable on this daemon host.")
            } else if scope.query && requires_workspace && !workspace {
                Some("Select an available workspace.")
            } else if scope.query
                && requires_pane
                // Recovery targets a dormant offer, which has no live terminal.
                && !matches!(definition.id.as_str(), "recovery.open" | "recovery.discard")
                && pane
                    .as_ref()
                    .is_none_or(|pane| scope.workspace.is_some_and(|id| pane.workspace_id() != id))
            {
                Some("Select an available terminal in this workspace.")
            } else if scope.query
                && definition.id == "agent.join"
                && pane
                    .as_ref()
                    .is_some_and(|pane| pane.role() != daedalus_proto::PaneRole::Agent)
            {
                Some("Choose an Agent terminal to join the board.")
            } else if scope.query
                && matches!(
                    definition.id.as_str(),
                    "session.inspect" | "terminal.take_resize_ownership"
                )
                && scope.session.is_none()
            {
                Some("Identify the UI session.")
            } else {
                None
            };
            let mut entry = json!(definition);
            if scope.query || reason.is_some() {
                entry["available"] = json!(reason.is_none());
                entry["disabled_reason"] = json!(reason);
            }
            entry
        })
        .collect::<Vec<_>>();
    json!({"version":daedalus_proto::actions_v2::VERSION, "actions": actions})
}
