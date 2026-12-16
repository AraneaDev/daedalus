use super::common::print_persistence_warning;
use crate::client::DaemonClient;
use crate::{WorktreeAction, parse_env_pairs, unexpected_response};
use daedalus_proto::ClientMessage;
use daedalus_proto::ResponsePayload;
use daedalus_proto::{WorktreeTarget, actions_v2::BranchIntent};

pub(crate) async fn execute(
    client: &mut DaemonClient,
    action: WorktreeAction,
) -> Result<(), Box<dyn std::error::Error>> {
    match action {
        WorktreeAction::List { dir } => {
            let repo_dir = client.resolve_directory(dir)?;
            match client
                .request(ClientMessage::DiscoverWorktrees { repo_dir })
                .await?
            {
                ResponsePayload::Worktrees(worktrees) => {
                    for wt in worktrees {
                        let branch = wt.branch.as_deref().unwrap_or("<detached>");
                        let short_head: String = wt.head.chars().take(8).collect();
                        let tag = if wt.is_primary { " [primary]" } else { "" };
                        println!("{}  {}  ({}){}", wt.path.display(), branch, short_head, tag);
                    }
                }
                other => return Err(unexpected_response(other)),
            }
        }
        WorktreeAction::Create {
            branch,
            dir,
            existing,
            base,
            path,
            env,
        } => {
            let repo_dir = client.resolve_directory(dir)?;
            let env_map = parse_env_pairs(&env)?;
            let info = match client.request(ClientMessage::Ping).await? {
                ResponsePayload::Pong(info) => info,
                other => return Err(unexpected_response(other)),
            };
            let warning = info
                .persistence_health
                .and_then(daedalus_proto::PersistenceHealth::warning);
            if base.is_some() || path.is_some() {
                if !info.worktree_target_supported {
                    return Err("Worktree placement requires a supporting daemon over local IPC or a human-authenticated connection.".into());
                }
                let target = WorktreeTarget {
                    base,
                    path,
                    parent: None,
                    intent: if existing {
                        BranchIntent::Existing
                    } else {
                        BranchIntent::Create
                    },
                };
                let preview = match client
                    .request(ClientMessage::PreviewWorktreeV2 {
                        repo_dir: repo_dir.clone(),
                        branch: branch.clone(),
                        target: target.clone(),
                    })
                    .await?
                {
                    ResponsePayload::WorktreePreviewV2(preview) => preview,
                    other => return Err(unexpected_response(other)),
                };
                match client
                    .request(ClientMessage::CreatePreviewedWorktreeV2 {
                        repo_dir,
                        branch,
                        target,
                        preview,
                        options: None,
                        env: env_map,
                    })
                    .await?
                {
                    ResponsePayload::WorktreeProvisioned(ws) => {
                        println!("{}", ws.workspace_id);
                        print_persistence_warning(warning);
                    }
                    other => return Err(unexpected_response(other)),
                }
                return Ok(());
            }
            match client
                .request(ClientMessage::CreateWorktreeWorkspace {
                    repo_dir,
                    branch,
                    create_branch: !existing,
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
    }
    Ok(())
}
