use super::{actions, legacy_actions, workbench};

use super::subscription::Subscription;
use crate::registry::Registry;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::ActionKind;
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload};
use daedalus_vt::{VtConfig, create_vt_engine};

pub(super) async fn dispatch_request(
    registry: &Registry,
    filter: &Subscription,
    msg: ClientMessage,
    origin: ActionOrigin,
) -> Result<ResponsePayload, ProtoError> {
    if registry
        .managed_runner
        .load(std::sync::atomic::Ordering::Acquire)
        && !runner_message(&msg)
    {
        return Err(ProtoError::InvalidRequest(
            "This dedicated live session only manages its existing Runner.".into(),
        ));
    }
    let mutation = legacy_actions::LegacyMutation::identify(registry, &msg).await;
    let response = dispatch(registry, filter, msg, origin).await?;
    if let Some(mutation) = mutation {
        mutation.record(registry, &response, origin).await;
    }
    Ok(response)
}

async fn dispatch(
    registry: &Registry,
    filter: &Subscription,
    msg: ClientMessage,
    origin: ActionOrigin,
) -> Result<ResponsePayload, ProtoError> {
    match msg {
        ClientMessage::Job(_) => Err(ProtoError::Unauthorized(
            "Jobs require a direct terminal connection.".into(),
        )),
        ClientMessage::InboxRead { .. } => Err(ProtoError::Unauthorized(
            "Inbox receipts require a direct viewer connection.".into(),
        )),
        ClientMessage::PreviewWorktreeV2 { .. }
        | ClientMessage::CreatePreviewedWorktreeV2 { .. } => Err(ProtoError::Unauthorized(
            "Worktree destinations require a trusted local connection or a human token.".into(),
        )),
        ClientMessage::PreviewWorktree { .. } | ClientMessage::CreatePreviewedWorktree { .. } => {
            Err(ProtoError::Unauthorized(
                "Worktree destinations require a local desktop connection.".into(),
            ))
        }
        ClientMessage::MachineFile(_) => Err(ProtoError::Unauthorized(
            "Machine files require a direct owner connection.".into(),
        )),
        ClientMessage::RegisterDesktopClient { .. } | ClientMessage::LocalClient(_) => Err(
            ProtoError::Unauthorized("A live registered desktop connection is required.".into()),
        ),
        ClientMessage::ExecuteActionV2(call) => Ok(ResponsePayload::ActionV2(Box::new(
            actions::execute(registry, *call, origin).await?,
        ))),
        ClientMessage::ReadActionEventsV2 { after } => Ok(ResponsePayload::ActionEventsV2(
            registry.action_events_v2(after).await,
        )),
        ClientMessage::ExecuteAction(request) => Ok(ResponsePayload::Action(
            registry.execute_action_from(request, origin).await?,
        )),
        ClientMessage::ExecuteActionFrom { request, source } => Ok(ResponsePayload::Action(
            registry
                .execute_action_from(
                    request,
                    if origin.is_authenticated_role() {
                        origin
                    } else {
                        source.into()
                    },
                )
                .await?,
        )),
        ClientMessage::ReadActionEvents { after } => Ok(ResponsePayload::ActionEvents(
            registry.action_events(after).await,
        )),
        ClientMessage::AgentBus {
            workspace_id,
            request,
        } => {
            if let daedalus_proto::agent_bus::Request::Send { from, .. } = &request {
                actions::require_person_to_send_as_person(from, origin)?;
            }
            let action = legacy_actions::bus_mutation_kind(&request);
            let (reply, committed) = registry.agent_bus_tracked(workspace_id, request).await?;
            if committed && let Some(action) = action {
                registry
                    .record_action(Some(workspace_id), action, origin)
                    .await;
            }
            Ok(ResponsePayload::AgentBus(reply))
        }
        ClientMessage::Ping => {
            let vt_backend = create_vt_engine(VtConfig::default())
                .backend_name()
                .to_string();
            let standard = !registry
                .managed_runner
                .load(std::sync::atomic::Ordering::Acquire);
            Ok(ResponsePayload::Pong(daedalus_proto::PongInfo {
                version: env!("CARGO_PKG_VERSION").to_string(),
                vt_backend,
                isolation_mode: registry.isolation_mode().as_str().to_string(),
                journal_supported: standard,
                inspect_setup_supported: standard,
                recent_projects_supported: standard,
                project_setup_supported: standard,
                image_preview_supported: standard && cfg!(unix),
                paste_supported: true,
                workbench_supported: standard,
                workspace_membership_supported: true,
                runner_assignment_supported: standard,
                guarded_runner_assignment_supported: standard,
                resolved_import_preview_supported: standard,
                agent_launch_metadata_supported: standard,
                default_pane_fallback_supported: standard,
                bounded_scrollback_offsets_supported: true,
                inbox_reads_supported: standard && registry.state_path().is_some(),
                daemon_epoch: Some(registry.action_cursor().await.epoch),
                jobs_supported: false,
                machine_commit: None,
                agent_board_supported: standard,
                close_group_supported: false,
                worktree_preview_supported: false,
                worktree_target_supported: false,
                action_api_version: standard.then_some(daedalus_proto::actions::VERSION),
                action_v2_ids: daedalus_proto::actions_v2::action_ids()
                    .iter()
                    .filter(|id| standard || runner_action(id))
                    .filter(|id| {
                        **id != "changes.commit_all" || origin == ActionOrigin::HumanAuthenticated
                    })
                    .filter(|id| {
                        cfg!(unix)
                            || !matches!(
                                **id,
                                "files.list"
                                    | "files.preview"
                                    | "changes.list"
                                    | "changes.diff"
                                    | "changes.commit_all"
                            )
                    })
                    .map(|id| (*id).to_owned())
                    .collect(),
                persistence_health: registry.persistence_health(),
                home_dir: std::env::home_dir(),
            }))
        }
        ClientMessage::ReviewMachineCommit { .. } | ClientMessage::ConfirmMachineCommit { .. } => {
            Err(ProtoError::Unauthorized(
                "Machine commits require private IPC on a Unix host.".into(),
            ))
        }
        ClientMessage::ReviewForward { .. } | ClientMessage::ConfirmForward { .. } => Err(
            ProtoError::Unauthorized("Port forwarding requires private IPC.".into()),
        ),
        ClientMessage::ReviewMachineStream(_)
        | ClientMessage::ConfirmMachineStream { .. }
        | ClientMessage::ReviewMachineCommand(_)
        | ClientMessage::ConfirmMachineCommand { .. } => Err(ProtoError::Unauthorized(
            "Machine commands require direct IPC.".into(),
        )),
        ClientMessage::Authenticate { .. } => Ok(ResponsePayload::Ok),
        ClientMessage::CreateManualWorkspace { name, root_dir } => {
            Ok(ResponsePayload::WorkspaceCreated(
                registry
                    .create_workspace_with_mode(name, root_dir, Default::default(), true)
                    .await?,
            ))
        }
        ClientMessage::CreateWorkspace {
            name,
            root_dir,
            env,
        } => Ok(ResponsePayload::WorkspaceCreated(
            registry.create_workspace(name, root_dir, env).await?,
        )),
        ClientMessage::InspectSetup {
            root_dir,
            executables,
        } => Ok(ResponsePayload::SetupInspection(
            Registry::inspect_project_setup(root_dir, executables).await?,
        )),
        ClientMessage::ResolveWorkspaceDirectory { root_dir } => Ok(
            ResponsePayload::WorkspaceResolved(registry.workspace_for_directory(root_dir).await?),
        ),
        ClientMessage::ReadActivity {
            workspace_id,
            cursor,
        } => Ok(ResponsePayload::Activity(
            registry.read_activity(workspace_id, cursor).await?,
        )),
        ClientMessage::WatchWorkspaceMembership => {
            filter.watch_membership().await;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::ListWorkspaces => Ok(ResponsePayload::Workspaces(
            registry.list_workspaces().await,
        )),
        ClientMessage::PreviewCloseGroup { .. } | ClientMessage::CloseWorkspaceGroup { .. } => Err(
            ProtoError::Unauthorized("Group close requires a local owner or human token.".into()),
        ),
        ClientMessage::CloseWorkspace {
            id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
            remove_clean_team_worktrees,
        } => {
            let flags = actions::CloseFlags {
                compose_down,
                remove_worktree,
                force_remove_worktree,
                remove_clean_team_worktrees,
                reviewed_team_worktrees: None,
            };
            actions::close_workspace(registry, id, flags, origin).await?;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::SetAgentState {
            pane_id,
            workspace_id,
            root_dir,
            state,
        } => {
            let (id, committed) = registry
                .set_agent_state_tracked(pane_id, workspace_id, root_dir, state)
                .await?;
            if committed {
                registry
                    .record_action(Some(id), ActionKind::SetAgentStatus, origin)
                    .await;
            }
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::PublishScopedStatus {
            workspace_id,
            root_dir,
            source,
            publisher,
            level,
            label,
            detail,
        } => {
            let id = registry
                .update_scoped_status(
                    workspace_id,
                    root_dir,
                    source,
                    publisher,
                    Some((level, label, detail)),
                )
                .await?;
            registry
                .record_action(Some(id), ActionKind::PublishStatus, origin)
                .await;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::ClearScopedStatus {
            workspace_id,
            root_dir,
            source,
            publisher,
        } => {
            let id = registry
                .update_scoped_status(workspace_id, root_dir, source, publisher, None)
                .await?;
            registry
                .record_action(Some(id), ActionKind::ClearStatus, origin)
                .await;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::ClearExternalStatus {
            workspace_id,
            root_dir,
            source,
        } => {
            let (id, committed) = registry
                .clear_external_status_tracked(workspace_id, root_dir, Some(source))
                .await?;
            if committed {
                registry
                    .record_action(Some(id), ActionKind::ClearStatus, origin)
                    .await;
            }
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::DiscoverWorktrees { repo_dir } => Ok(ResponsePayload::Worktrees(
            registry.discover_worktrees(repo_dir).await?,
        )),
        ClientMessage::CreateWorktreeWorkspace {
            repo_dir,
            branch,
            create_branch,
            env,
        } => Ok(ResponsePayload::WorkspaceCreated(
            registry
                .create_worktree_workspace(repo_dir, branch, create_branch, env)
                .await?,
        )),
        ClientMessage::PublishExternalStatus {
            workspace_id,
            root_dir,
            source,
            level,
            label,
            detail,
        } => {
            let (_, id, committed) = registry
                .publish_external_status_tracked(
                    workspace_id,
                    root_dir,
                    source,
                    level,
                    label,
                    detail,
                )
                .await?;
            if committed {
                registry
                    .record_action(Some(id), ActionKind::PublishStatus, origin)
                    .await;
            }
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::SpawnLabeledPane {
            labels,
            workspace_id,
            role,
            command,
            shell,
            cols,
            rows,
            env,
        } => Ok(ResponsePayload::PaneSpawned(
            registry
                .spawn_labeled_pane(workspace_id, role, command, shell, cols, rows, env, labels)
                .await?,
        )),
        ClientMessage::SpawnPane {
            workspace_id,
            role,
            command,
            shell,
            cols,
            rows,
            env,
        } => Ok(ResponsePayload::PaneSpawned(
            registry
                .spawn_pane(workspace_id, role, command, shell, cols, rows, env)
                .await?,
        )),
        ClientMessage::EnsureDefaultPane {
            workspace_id,
            role,
            command,
            cols,
            rows,
        } => {
            registry
                .ensure_default_pane(workspace_id, role, command, cols, rows)
                .await
        }
        ClientMessage::ReplaceAgentPane {
            workspace_id,
            old_pane_id,
            command,
            cols,
            rows,
        } => Ok(ResponsePayload::PaneSpawned(
            registry
                .replace_agent_pane(workspace_id, old_pane_id, command, cols, rows)
                .await?,
        )),
        ClientMessage::LaunchRunnerAssignment {
            workspace_id,
            assignment_id,
            expected,
            cols,
            rows,
        } => Ok(ResponsePayload::PaneSpawned(
            registry
                .launch_runner_assignment(
                    workspace_id,
                    &assignment_id,
                    expected.as_ref(),
                    cols,
                    rows,
                )
                .await?,
        )),
        ClientMessage::ClosePane { pane_id } => {
            registry.close_pane(pane_id).await?;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::StartShellAgent {
            pane_id,
            alias,
            argv,
            timeout_ms,
        } => {
            registry
                .start_shell_agent(pane_id, alias, argv, timeout_ms)
                .await
        }
        ClientMessage::ResolveShellAgent { alias } => registry.resolve_shell_agent(&alias).await,
        ClientMessage::SendObserved {
            pane_id,
            expected,
            text,
            keys,
            generation,
        } => {
            let turn = registry
                .get_pane(pane_id)
                .await?
                .send_observed(expected, text, keys, generation)
                .await?;
            Ok(ResponsePayload::ObservedTurn {
                turn,
                state: daedalus_proto::ObservedTurn::Pending,
            })
        }
        ClientMessage::ObserveTurn { pane_id, turn } => {
            let state = match registry.get_pane(pane_id).await {
                Ok(pane) => pane.observed_turn(turn).await?,
                Err(ProtoError::PaneNotFound(_)) => daedalus_proto::ObservedTurn::Replaced,
                Err(error) => return Err(error),
            };
            Ok(ResponsePayload::ObservedTurn { turn, state })
        }
        ClientMessage::GuardedInput {
            pane_id,
            expected,
            text,
            keys,
        } => {
            let turn = registry
                .get_pane(pane_id)
                .await?
                .guarded_input(expected, text, keys, true)
                .await?;
            Ok(ResponsePayload::AgentTurn {
                turn,
                complete: false,
            })
        }
        ClientMessage::AgentTurn {
            pane_id,
            turn,
            acknowledge,
        } => {
            let complete = registry
                .get_pane(pane_id)
                .await?
                .agent_turn(turn, acknowledge)
                .await?;
            Ok(ResponsePayload::AgentTurn { turn, complete })
        }
        ClientMessage::SendInput { pane_id, data } => {
            registry.get_pane(pane_id).await?.send_input(data).await?;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::Paste { pane_id, data } => {
            registry.get_pane(pane_id).await?.paste(data).await?;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::ResizePane {
            pane_id,
            cols,
            rows,
        } => {
            let pane = registry.get_pane(pane_id).await?;
            if pane.resize_for(None, cols, rows).await? {
                registry
                    .record_action(
                        Some(pane.workspace_id()),
                        ActionKind::TerminalResize,
                        origin,
                    )
                    .await;
            }
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::ExplainDetection { .. }
        | ClientMessage::ReloadDetectionRules
        | ClientMessage::FetchDetectionRules => Err(ProtoError::Unauthorized(
            "Detection diagnostics require a local owner connection.".into(),
        )),
        ClientMessage::GetDetectionWindow { pane_id } => Ok(ResponsePayload::DetectionWindow {
            pane_id,
            text: registry.get_pane(pane_id).await?.detection_window().await?,
        }),
        ClientMessage::GetSnapshot { pane_id } => Ok(ResponsePayload::Snapshot(
            registry.get_pane(pane_id).await?.snapshot().await?,
        )),
        ClientMessage::GetScrollback {
            pane_id,
            offset_from_bottom,
            count,
        } => {
            let history = registry
                .get_pane(pane_id)
                .await?
                .scrollback_page(offset_from_bottom, count)
                .await?;
            Ok(ResponsePayload::ScrollbackRows {
                pane_id,
                total_scrollback: history.total_scrollback,
                rows: history.rows,
                page: history.page,
            })
        }
        ClientMessage::SearchPane {
            pane_id,
            query,
            case_sensitive,
        } => {
            let (total_scrollback, matches) = registry
                .get_pane(pane_id)
                .await?
                .search(query, case_sensitive)
                .await?;
            Ok(ResponsePayload::SearchMatches {
                pane_id,
                total_scrollback,
                matches,
            })
        }
        ClientMessage::GetFailureTrace { pane_id } => Ok(ResponsePayload::FailureTrace(
            registry.get_failure_trace(pane_id).await?,
        )),
        ClientMessage::Subscribe {
            pane_ids,
            project_setup_events,
        } => {
            filter.subscribe(pane_ids, project_setup_events).await;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::PreviewImage { workspace_id, path } => Ok(ResponsePayload::ImagePreview(
            registry.preview_image(workspace_id, path).await?,
        )),
        ClientMessage::ListRecentProjects => Ok(ResponsePayload::RecentProjects(
            registry.recent_projects().await,
        )),
        ClientMessage::SetProjectSetup {
            workspace_id,
            assignments,
            expected,
        } => {
            let (conflict, committed) = registry
                .try_set_project_setup_tracked(workspace_id, assignments, expected)
                .await?;
            if committed {
                registry
                    .record_action(Some(workspace_id), ActionKind::SaveAndLaunch, origin)
                    .await;
            }
            Ok(conflict.map_or(ResponsePayload::Ok, ResponsePayload::ProjectSetupConflict))
        }
        ClientMessage::Unsubscribe => {
            filter.unsubscribe().await;
            Ok(ResponsePayload::Ok)
        }
        ClientMessage::RunWorkspaceAction {
            workspace_id,
            action_id,
        } => {
            registry
                .run_workspace_action(workspace_id, &action_id)
                .await?;
            Ok(ResponsePayload::Ok)
        }
        request @ (ClientMessage::GetWorkbench { .. }
        | ClientMessage::WatchWorkbench { .. }
        | ClientMessage::UpdateWorkbench { .. }
        | ClientMessage::SeedLegacyWorkbench { .. }
        | ClientMessage::ListWidgetTemplates
        | ClientMessage::UpdateWidgetTemplates { .. }
        | ClientMessage::PreviewWorkspaceImport { .. }
        | ClientMessage::ResolveWorkspaceImport { .. }
        | ClientMessage::ApplyWorkspaceImport { .. }
        | ClientMessage::ExportWorkspace { .. }
        | ClientMessage::PreviewWorkspaceCreation { .. }
        | ClientMessage::ApplyWorkspaceCreation { .. }
        | ClientMessage::CheckWorkspaceRepo { .. }
        | ClientMessage::DecodeWidgetTemplate { .. }
        | ClientMessage::EncodeWidgetTemplate { .. }
        | ClientMessage::PreviewWidget { .. }
        | ClientMessage::GetWidgetResults { .. }
        | ClientMessage::InvokeWidgetAction { .. }
        | ClientMessage::ActivateWidget { .. }) => {
            workbench::dispatch(registry, filter, request, origin).await
        }
    }
}

// Managed workers carry no project or team state between generations. Keep mutations
// confined to the existing PTY, and advertise exactly the actions admitted here.
fn runner_action(id: &str) -> bool {
    matches!(
        id,
        "workspace.list"
            | "terminal.snapshot"
            | "terminal.updates"
            | "terminal.search"
            | "terminal.scrollback"
            | "terminal.scrollback_at"
            | "terminal.failure_trace"
            | "terminal.resize"
            | "terminal.take_resize_ownership"
            | "terminal.paste"
            | "terminal.send_bytes"
            | "terminal.input"
            | "terminal.set_pinned"
    )
}
fn runner_message(msg: &ClientMessage) -> bool {
    use ClientMessage::*;
    match msg {
        ExecuteActionV2(call) => runner_action(call.request.id()),
        Ping
        | ListWorkspaces
        | Subscribe { .. }
        | Unsubscribe
        | WatchWorkspaceMembership
        | GetSnapshot { .. }
        | GetScrollback { .. }
        | GetFailureTrace { .. }
        | SearchPane { .. }
        | SendInput { .. }
        | Paste { .. }
        | ResizePane { .. }
        | ReadActionEventsV2 { .. } => true,
        _ => false,
    }
}
