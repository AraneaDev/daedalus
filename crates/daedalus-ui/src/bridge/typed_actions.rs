use super::rpc::RpcError;
use daedalus_proto::WorkspaceId;
use daedalus_proto::actions::ActionRequest as LegacyAction;
use daedalus_proto::actions_v2::{ActionRequest, ActionValue, SettingsScope};
use daedalus_proto::agent_bus::{ApprovalMode, Request as AgentRequest};
use daedalus_proto::workbench::WorkbenchEdit;
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload};

/// Upgrade legacy requests whose replies retain the same domain payload.
pub(super) fn action_for(message: &ClientMessage) -> Option<ActionRequest> {
    let action = match message {
        ClientMessage::ListWorkspaces => ActionRequest::WorkspaceList {},
        ClientMessage::ListRecentProjects => ActionRequest::RecentProjects {},
        ClientMessage::CreateWorkspace {
            name,
            root_dir,
            env,
        } => ActionRequest::CreateWorkspaceOnly {
            name: name.clone(),
            root_dir: root_dir.clone(),
            env: env.clone(),
        },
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
        ClientMessage::GetWorkbench { workspace_id } => ActionRequest::GetSettings {
            workspace_id: *workspace_id,
        },
        ClientMessage::UpdateWorkbench {
            workspace_id,
            revision,
            document,
            layout_only,
            edit,
        } => ActionRequest::UpdateSettings {
            workspace_id: *workspace_id,
            revision: *revision,
            document: document.clone(),
            scope: if *layout_only {
                Some(SettingsScope::Layout)
            } else {
                match edit {
                    Some(WorkbenchEdit::Widgets) => Some(SettingsScope::Widgets),
                    Some(WorkbenchEdit::PaneWidgets) => Some(SettingsScope::PaneWidgets),
                    None => None,
                }
            },
        },
        ClientMessage::PreviewWidget {
            workspace_id,
            name,
            definition,
        } => ActionRequest::WidgetPreview {
            workspace_id: *workspace_id,
            name: name.clone(),
            definition: definition.clone(),
        },
        ClientMessage::GetWidgetResults {
            workspace_id,
            refresh: Some(widget),
        } => ActionRequest::WidgetRefresh {
            workspace_id: *workspace_id,
            widget: widget.clone(),
        },
        ClientMessage::GetWidgetResults {
            workspace_id,
            refresh: None,
        } => ActionRequest::WidgetResults {
            workspace_id: *workspace_id,
        },
        ClientMessage::ActivateWidget {
            workspace_id,
            widget,
            revision,
            action,
            cols,
            rows,
        } => ActionRequest::WidgetActivate {
            workspace_id: *workspace_id,
            widget: widget.clone(),
            revision: *revision,
            action_id: action.clone(),
            cols: *cols,
            rows: *rows,
        },
        ClientMessage::ListWidgetTemplates => ActionRequest::ListTemplates {},
        ClientMessage::UpdateWidgetTemplates {
            revision,
            templates,
        } => ActionRequest::UpdateTemplates {
            revision: *revision,
            templates: templates.clone(),
        },
        ClientMessage::DecodeWidgetTemplate { text } => {
            ActionRequest::DecodeTemplate { text: text.clone() }
        }
        ClientMessage::EncodeWidgetTemplate { template } => ActionRequest::EncodeTemplate {
            template: template.clone(),
        },
        ClientMessage::PreviewWorkspaceImport {
            workspace_id,
            source,
            linked,
        } => ActionRequest::PreviewImport {
            workspace_id: *workspace_id,
            source: source.clone(),
            linked: *linked,
        },
        ClientMessage::ResolveWorkspaceImport {
            workspace_id,
            revision,
            incoming,
            linked,
            resolutions,
        } => ActionRequest::ResolveImport {
            workspace_id: *workspace_id,
            revision: *revision,
            incoming: incoming.clone(),
            linked: *linked,
            resolutions: resolutions.clone(),
        },
        ClientMessage::ApplyWorkspaceImport {
            workspace_id,
            revision,
            expected_assignments,
            incoming,
            linked,
            resolutions,
        } => ActionRequest::ApplyImport {
            workspace_id: *workspace_id,
            revision: *revision,
            expected_assignments: expected_assignments.as_ref()?.clone(),
            incoming: incoming.clone(),
            linked: *linked,
            resolutions: resolutions.clone(),
        },
        ClientMessage::ExportWorkspace { workspace_id } => ActionRequest::ExportWorkspace {
            workspace_id: *workspace_id,
        },
        ClientMessage::PreviewWorkspaceCreation {
            root_dir,
            source,
            linked,
        } => ActionRequest::PreviewCreation {
            root_dir: root_dir.clone(),
            source: source.clone(),
            linked: *linked,
        },
        ClientMessage::ApplyWorkspaceCreation { preview } => ActionRequest::ApplyCreation {
            preview: preview.clone(),
        },
        ClientMessage::CheckWorkspaceRepo { workspace_id } => ActionRequest::RepoStatus {
            workspace_id: *workspace_id,
        },
        ClientMessage::ReadActivity {
            workspace_id,
            cursor,
        } => ActionRequest::ReadActivity {
            workspace_id: *workspace_id,
            after: *cursor,
        },
        ClientMessage::AgentBus {
            workspace_id,
            request,
        } => agent_action(*workspace_id, request.clone(), None),
        ClientMessage::PublishExternalStatus {
            workspace_id: Some(workspace_id),
            source,
            level,
            label,
            detail,
            ..
        } => ActionRequest::PublishStatus {
            workspace_id: *workspace_id,
            source: source.clone(),
            level: *level,
            label: label.clone(),
            detail: detail.clone(),
        },
        ClientMessage::ClearExternalStatus {
            workspace_id: Some(workspace_id),
            source,
            ..
        } => ActionRequest::ClearStatus {
            workspace_id: *workspace_id,
            source: Some(source.clone()),
        },
        ClientMessage::SetAgentState {
            pane_id: Some(pane_id),
            state,
            ..
        } => ActionRequest::SetAgentStatus {
            pane_id: *pane_id,
            state: *state,
        },
        _ => return None,
    };
    Some(action)
}

pub(super) fn agent_action(
    workspace_id: WorkspaceId,
    request: AgentRequest,
    expected_mode: Option<ApprovalMode>,
) -> ActionRequest {
    match request {
        AgentRequest::Join { name, pane } => ActionRequest::AgentJoin {
            workspace_id,
            name,
            pane,
        },
        AgentRequest::Leave { name } => ActionRequest::AgentLeave { workspace_id, name },
        AgentRequest::SelectOrchestrator { name } => {
            ActionRequest::AgentSelectOrchestrator { workspace_id, name }
        }
        AgentRequest::List => ActionRequest::AgentList { workspace_id },
        AgentRequest::Board => ActionRequest::AgentBoard { workspace_id },
        AgentRequest::SetApprovalMode { mode } => {
            ActionRequest::AgentSetApprovalMode { workspace_id, mode }
        }
        AgentRequest::Dispatch {
            from,
            to,
            goal,
            done_when,
            artifacts,
        } => match expected_mode {
            Some(expected_mode) => ActionRequest::AgentDispatchChecked {
                workspace_id,
                from,
                to,
                goal,
                done_when,
                artifacts,
                expected_mode,
            },
            None => ActionRequest::AgentDispatch {
                workspace_id,
                from,
                to,
                goal,
                done_when,
                artifacts,
            },
        },
        AgentRequest::Approve { task } => ActionRequest::AgentApprove { workspace_id, task },
        AgentRequest::Reject { task } => ActionRequest::AgentReject { workspace_id, task },
        AgentRequest::Claim { name } => ActionRequest::AgentClaim { workspace_id, name },
        AgentRequest::Finish {
            name,
            task,
            outcome,
            result,
        } => ActionRequest::AgentFinish {
            workspace_id,
            name,
            task,
            outcome,
            result,
        },
        AgentRequest::Cancel { from, task } => ActionRequest::AgentCancel {
            workspace_id,
            from,
            task,
        },
        AgentRequest::Send { from, to, text } => ActionRequest::AgentSend {
            workspace_id,
            from,
            to,
            text,
        },
        AgentRequest::Inbox { name, after } => ActionRequest::AgentInbox {
            workspace_id,
            name,
            after,
        },
        AgentRequest::Timeline { after } => ActionRequest::AgentTimeline {
            workspace_id,
            after,
        },
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_dispatch_uses_checked_typed_action() {
        let workspace_id = WorkspaceId::new();
        let dispatch = AgentRequest::Dispatch {
            from: "lead".into(),
            to: "worker".into(),
            goal: "Review the change".into(),
            done_when: "The decision is recorded".into(),
            artifacts: vec!["review.md".into()],
        };
        assert!(matches!(
            agent_action(workspace_id, dispatch.clone(), Some(ApprovalMode::RequireApproval)),
            ActionRequest::AgentDispatchChecked {
                workspace_id: id,
                expected_mode: ApprovalMode::RequireApproval,
                from, to, goal, done_when, artifacts,
            } if id == workspace_id && from == "lead" && to == "worker"
                && goal == "Review the change" && done_when == "The decision is recorded"
                && artifacts == ["review.md"]
        ));
        assert!(matches!(
            agent_action(workspace_id, dispatch, None),
            ActionRequest::AgentDispatch { workspace_id: id, .. } if id == workspace_id
        ));
    }
}
