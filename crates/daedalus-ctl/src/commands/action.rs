use crate::{
    CustomActionCommand,
    client::{ClientError, DaemonClient},
    expect_ok, unexpected_response,
};
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload, WorkspaceId, WorkspaceInfo};
use std::path::PathBuf;

async fn resolve_directory(
    client: &mut DaemonClient,
    dir: Option<PathBuf>,
) -> Result<WorkspaceInfo, ClientError> {
    let root_dir = client.resolve_directory(dir)?;
    let result = client
        .request(ClientMessage::ResolveWorkspaceDirectory { root_dir })
        .await
        .map_err(directory_lookup_error)?;
    match result {
        ResponsePayload::WorkspaceResolved(ws) => Ok(ws),
        other => Err(unexpected_response(other)),
    }
}

fn directory_lookup_error(err: ClientError) -> ClientError {
    let unsupported = match err.downcast_ref::<ProtoError>() {
        Some(ProtoError::InvalidRequest(reason)) => {
            let reason = reason.to_ascii_lowercase();
            reason.contains("unsupported") || reason.contains("unknown request")
        }
        _ => false,
    };
    let disconnected = err
        .downcast_ref::<std::io::Error>()
        .is_some_and(|error| error.kind() == std::io::ErrorKind::UnexpectedEof);
    if unsupported || disconnected {
        format!("workspace directory lookup failed: {err}. For older daemons, pass --workspace <ID> or upgrade daedalusd").into()
    } else {
        err
    }
}

pub(crate) async fn execute(
    client: &mut DaemonClient,
    action: CustomActionCommand,
) -> Result<(), ClientError> {
    match action {
        CustomActionCommand::List {
            workspace,
            dir,
            json,
        } => {
            let ws = if let Some(id) = workspace {
                match client.request(ClientMessage::ListWorkspaces).await? {
                    ResponsePayload::Workspaces(list) => list
                        .into_iter()
                        .find(|ws| ws.id == WorkspaceId(id))
                        .ok_or_else(|| format!("workspace not found: {id}"))?,
                    other => return Err(unexpected_response(other)),
                }
            } else {
                resolve_directory(client, dir).await?
            };
            let actions = ws.manifest.map(|m| m.actions).unwrap_or_default();
            if json {
                println!("{}", serde_json::to_string_pretty(&actions)?);
            } else if actions.is_empty() {
                println!("no actions configured");
            } else {
                for a in actions {
                    if let Some(shortcut) = &a.shortcut {
                        println!(
                            "{}\t{}\t{}\t[{}]\t{}",
                            a.id, a.target, a.label, shortcut, a.command
                        );
                    } else {
                        println!("{}\t{}\t{}\t{}", a.id, a.target, a.label, a.command);
                    }
                }
            }
        }
        CustomActionCommand::Run {
            action_id,
            workspace,
            dir,
        } => {
            let workspace_id = match workspace {
                Some(id) => WorkspaceId(id),
                None => resolve_directory(client, dir).await?.id,
            };
            expect_ok(
                client
                    .request(ClientMessage::RunWorkspaceAction {
                        workspace_id,
                        action_id: action_id.clone(),
                    })
                    .await?,
            )?;
            println!("ran action {action_id}");
        }
    }
    Ok(())
}
