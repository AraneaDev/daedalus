use super::common::{print_persistence_warning, supports_v2};
use crate::client::DaemonClient;
use crate::{
    WorkspaceAction, expect_ok, format_recent_project, parse_env_pairs, unexpected_response,
};
use daedalus_proto::ResponsePayload;
use daedalus_proto::actions::{DefaultAgent, PaneProvisionOptions, ProvisionState};
use daedalus_proto::actions_v2::{ActionCall, ActionRequest, ActionValue};
use daedalus_proto::{ClientMessage, WorkspaceId, WorkspaceInfo};
use std::collections::HashMap;
use std::path::PathBuf;

pub(super) async fn persistence_warning(
    client: &mut DaemonClient,
) -> Result<Option<&'static str>, Box<dyn std::error::Error>> {
    match client.request(ClientMessage::Ping).await? {
        ResponsePayload::Pong(daedalus_proto::PongInfo {
            persistence_health, ..
        }) => Ok(persistence_health.and_then(daedalus_proto::PersistenceHealth::warning)),
        other => Err(unexpected_response(other)),
    }
}

pub(crate) async fn execute(
    client: &mut DaemonClient,
    action: WorkspaceAction,
) -> Result<(), Box<dyn std::error::Error>> {
    match action {
        WorkspaceAction::Configure(args) => args.run(client).await?,
        WorkspaceAction::Import(args) => args.run(client).await?,
        WorkspaceAction::Export(args) => args.run(client).await?,
        WorkspaceAction::Update(args) => args.run(client).await?,
        WorkspaceAction::Create {
            name,
            dir,
            env,
            provision,
        } => {
            let root_dir = client.resolve_directory(Some(dir))?;
            let env_map = parse_env_pairs(&env)?;
            let warning = persistence_warning(client).await?;
            if provision {
                return provision_workspace(client, name, root_dir, env_map, warning).await;
            }
            match client
                .request(ClientMessage::CreateWorkspace {
                    name,
                    root_dir,
                    env: env_map,
                })
                .await?
            {
                ResponsePayload::WorkspaceCreated(ws) => {
                    println!("{}", ws.id);
                    print_persistence_warning(warning);
                }
                other => return Err(unexpected_response(other)),
            }
        }
        WorkspaceAction::List { json } => {
            match client.request(ClientMessage::ListWorkspaces).await? {
                ResponsePayload::Workspaces(list) => print_workspace_list(list, json)?,
                other => return Err(unexpected_response(other)),
            }
        }
        WorkspaceAction::Recent => {
            let supported = matches!(
                client.request(ClientMessage::Ping).await?,
                ResponsePayload::Pong(daedalus_proto::PongInfo {
                    recent_projects_supported: true,
                    ..
                })
            );
            if !supported {
                return Err("This daemon does not keep recent projects. Upgrade daedalusd.".into());
            }
            match client.request(ClientMessage::ListRecentProjects).await? {
                ResponsePayload::RecentProjects(list) if list.is_empty() => {
                    println!("No recent projects.");
                }
                ResponsePayload::RecentProjects(list) => {
                    for project in &list {
                        println!("{}", format_recent_project(project));
                    }
                }
                other => return Err(unexpected_response(other)),
            }
        }
        WorkspaceAction::Close {
            id,
            group,
            preview,
            compose_down,
            remove_worktree,
            force,
        } => {
            if group {
                return close_group(client, WorkspaceId(id), preview).await;
            }
            let warning = persistence_warning(client).await?;
            expect_ok(
                client
                    .request(ClientMessage::CloseWorkspace {
                        id: WorkspaceId(id),
                        compose_down,
                        remove_worktree,
                        force_remove_worktree: force,
                        remove_clean_team_worktrees: false,
                    })
                    .await?,
            )?;
            println!("closed {id}");
            print_persistence_warning(warning);
        }
    }
    Ok(())
}

async fn close_group(
    client: &mut DaemonClient,
    id: WorkspaceId,
    preview_only: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    let warning =
        match client.request(ClientMessage::Ping).await? {
            ResponsePayload::Pong(info) if info.close_group_supported => info
                .persistence_health
                .and_then(daedalus_proto::PersistenceHealth::warning),
            ResponsePayload::Pong(_) => return Err(
                "Group close requires an updated daemon and a local connection or a human token."
                    .into(),
            ),
            other => return Err(unexpected_response(other)),
        };
    let preview = match client
        .request(ClientMessage::PreviewCloseGroup { id })
        .await?
    {
        ResponsePayload::CloseGroupPreview(Some(review)) if review.primary == id => review,
        ResponsePayload::CloseGroupPreview(None) => {
            return Err("Select a primary workspace with linked workspaces.".into());
        }
        other => return Err(unexpected_response(other)),
    };
    for member in &preview.members {
        println!(
            "{} {:?} {:?}{}",
            member.id,
            member.name,
            member.root,
            if member.deferred { " (deferred)" } else { "" }
        );
        if let Some(team) = &member.team {
            println!("  Team {:?} {:?}", team.name, team.members);
        }
        for pane in &member.panes {
            let pid = pane
                .root_pid
                .map(|pid| format!(" (PID {pid})"))
                .unwrap_or_default();
            println!("  {} {:?} {:?}{pid}", pane.id, pane.role, pane.status);
        }
    }
    println!(
        "Closing stops these terminals and teams. Checkouts, branches and Compose services are kept."
    );
    if preview_only {
        return Ok(());
    }
    print_persistence_warning(warning);
    eprint!(
        "Close {} workspaces? Type close to confirm: ",
        preview.members.len()
    );
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if answer.trim() != "close" {
        return Err("Group close cancelled.".into());
    }
    match client
        .request(ClientMessage::CloseWorkspaceGroup { preview })
        .await?
    {
        ResponsePayload::Ok => println!("Closed workspace group {id}"),
        ResponsePayload::CloseGroupWarning(message) => eprintln!("Warning: {message}"),
        other => return Err(unexpected_response(other)),
    }
    Ok(())
}

async fn provision_workspace(
    client: &mut DaemonClient,
    name: String,
    root_dir: PathBuf,
    env_map: HashMap<String, String>,
    warning: Option<&'static str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let request = ActionRequest::CreateWorkspace {
        name,
        root_dir,
        env: Some(env_map),
        options: PaneProvisionOptions {
            agent: DefaultAgent::Shell,
            cols: 80,
            rows: 24,
            launch_project_commands: true,
        },
    };
    if !supports_v2(client, Some(request.id())).await? {
        return Err("Update the daemon to use workspace create --provision.".into());
    }
    let reply = client
        .request(ClientMessage::ExecuteActionV2(Box::new(ActionCall {
            request_id: Some(uuid::Uuid::new_v4()),
            session_id: None,
            request,
        })))
        .await?;
    if let ResponsePayload::ActionV2(reply) = reply
        && let ActionValue::Provisioned(workspace) = reply.result
    {
        println!("{}", workspace.workspace_id);
        print_persistence_warning(warning);
        for outcome in workspace.outcomes {
            if outcome.state == ProvisionState::Failed {
                eprintln!("{} terminal still needs provisioning.", outcome.role);
            }
        }
        return Ok(());
    }
    Err("Unexpected daemon reply while provisioning the workspace.".into())
}

fn print_workspace_list(
    list: Vec<WorkspaceInfo>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if json {
        let identities: Vec<_> = list
            .iter()
            .map(|workspace| {
                serde_json::json!({
                    "id": workspace.id,
                    "name": workspace.name,
                    "root_dir": workspace.root_dir,
                    "pane_ids": workspace.panes.iter().map(|pane| pane.id).collect::<Vec<_>>(),
                })
            })
            .collect();
        println!("{}", serde_json::to_string(&identities)?);
        return Ok(());
    }
    for ws in list {
        println!("{}", format_workspace_line(&ws));
    }
    Ok(())
}

fn format_workspace_line(ws: &WorkspaceInfo) -> String {
    let mut line = format!(
        "{}  {}  ({})  panes={}",
        ws.id,
        ws.name,
        ws.root_dir.display(),
        ws.panes.len()
    );
    if let Some(branch) = &ws.git_branch {
        line.push_str(&format!("  branch={branch}"));
    }
    if ws.port_offset > 0 {
        line.push_str(&format!("  offset=+{}", ws.port_offset));
    }
    if !ws.external_statuses.is_empty() {
        let badges: Vec<String> = ws
            .external_statuses
            .iter()
            .map(|s| format!("{}:{}", s.source, s.label))
            .collect();
        line.push_str(&format!("  status=[{}]", badges.join(", ")));
    }
    line
}
