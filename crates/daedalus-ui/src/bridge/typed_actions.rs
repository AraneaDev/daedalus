use super::rpc::RpcError;
use daedalus_proto::actions::ActionRequest as LegacyAction;
use daedalus_proto::actions_v2::{ActionRequest, ActionValue};
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload};

/// Upgrade legacy requests whose replies retain the same domain payload.
pub(super) fn action_for(message: &ClientMessage) -> Option<ActionRequest> {
    let action = match message {
        ClientMessage::ListWorkspaces => ActionRequest::WorkspaceList {},
        ClientMessage::ListRecentProjects => ActionRequest::RecentProjects {},
        ClientMessage::CreateManualWorkspace { name, root_dir } => {
            ActionRequest::CreateManualWorkspace {
                name: name.clone(),
                root_dir: root_dir.clone(),
            }
        }
        ClientMessage::CloseWorkspace {
            id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
        } => ActionRequest::CloseWorkspace {
            workspace_id: *id,
            compose_down: *compose_down,
            remove_worktree: *remove_worktree,
            force_remove_worktree: *force_remove_worktree,
        },
        ClientMessage::DiscoverWorktrees { repo_dir } => ActionRequest::DiscoverWorktrees {
            repo_dir: repo_dir.clone(),
        },
        ClientMessage::InspectSetup {
            root_dir,
            executables,
        } => ActionRequest::InspectSetup {
            root_dir: root_dir.clone(),
            executables: executables.clone(),
        },
        ClientMessage::SpawnPane {
            workspace_id,
            role,
            command,
            shell,
            cols,
            rows,
            env,
        } => ActionRequest::SpawnPane {
            workspace_id: *workspace_id,
            role: *role,
            command: command.clone(),
            shell: shell.clone(),
            cols: *cols,
            rows: *rows,
            env: env.clone(),
        },
        ClientMessage::ReplaceAgentPane {
            workspace_id,
            old_pane_id,
            command,
            cols,
            rows,
        } => ActionRequest::ReplaceAgent {
            workspace_id: *workspace_id,
            old_pane_id: *old_pane_id,
            command: command.clone(),
            cols: *cols,
            rows: *rows,
        },
        ClientMessage::ClosePane { pane_id }
        | ClientMessage::ExecuteActionFrom {
            request: LegacyAction::ClosePane { pane_id },
            ..
        } => ActionRequest::ClosePane { pane_id: *pane_id },
        ClientMessage::SendInput { pane_id, data } => ActionRequest::TerminalBytes {
            pane_id: *pane_id,
            data: data.clone(),
        },
        ClientMessage::Paste { pane_id, data } => ActionRequest::TerminalPaste {
            pane_id: *pane_id,
            text: std::str::from_utf8(data).ok()?.to_owned(),
        },
        ClientMessage::ResizePane {
            pane_id,
            cols,
            rows,
        } => ActionRequest::TerminalResize {
            pane_id: *pane_id,
            cols: *cols,
            rows: *rows,
        },
        ClientMessage::GetSnapshot { pane_id } => {
            ActionRequest::TerminalSnapshot { pane_id: *pane_id }
        }
        ClientMessage::GetScrollback {
            pane_id,
            offset_from_bottom,
            count,
        } => ActionRequest::TerminalScrollback {
            pane_id: *pane_id,
            offset_from_bottom: *offset_from_bottom,
            count: *count,
        },
        ClientMessage::SearchPane {
            pane_id,
            query,
            case_sensitive,
        }
        | ClientMessage::ExecuteActionFrom {
            request:
                LegacyAction::SearchPane {
                    pane_id,
                    query,
                    case_sensitive,
                },
            ..
        } => ActionRequest::SearchPane {
            pane_id: *pane_id,
            query: query.clone(),
            case_sensitive: *case_sensitive,
        },
        ClientMessage::GetFailureTrace { pane_id } => {
            ActionRequest::FailureTrace { pane_id: *pane_id }
        }
        ClientMessage::PreviewImage { workspace_id, path } => ActionRequest::PreviewImage {
            workspace_id: *workspace_id,
            path: path.clone(),
        },
        ClientMessage::RunWorkspaceAction {
            workspace_id,
            action_id,
        } => ActionRequest::RunWorkspaceAction {
            workspace_id: *workspace_id,
            action_id: action_id.clone(),
        },
        _ => return None,
    };
    Some(action)
}

pub(super) fn rpc_value(value: ActionValue) -> Result<ResponsePayload, RpcError> {
    match value {
        ActionValue::Rpc(payload) => Ok(*payload),
        _ => Err(unexpected("typed workbench action")),
    }
}

pub(super) fn unexpected(action: &str) -> RpcError {
    RpcError::Proto(ProtoError::Internal(format!(
        "Unexpected reply to {action}."
    )))
}
