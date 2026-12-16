use super::{
    ActionRequest, ActionValue, ClientError, ClientMessage, DaemonClient, PaneId, ResponsePayload,
    WorkspaceId, action, unexpected_response,
};
use daedalus_proto::{
    actions_v2::TerminalRecords, edit_terminal_label, matches_terminal_labels, terminal_labels,
};
use serde::Serialize;

async fn records(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
) -> Result<TerminalRecords, ClientError> {
    match action(client, ActionRequest::TerminalRecords { workspace_id }).await? {
        ActionValue::Records(records) => Ok(records),
        _ => Err("Expected terminal records.".into()),
    }
}

pub(super) async fn edit(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
    pane_id: PaneId,
    assignment: Option<String>,
    remove: Option<String>,
) -> Result<(), ClientError> {
    let (key, value) = match (assignment.as_deref(), remove.as_deref()) {
        (Some(text), None) => {
            let (key, value) = text
                .split_once('=')
                .ok_or("Use key=value to set a label.")?;
            (key, Some(value))
        }
        (None, Some(key)) => (key, None),
        _ => return Err("Supply key=value or --remove KEY.".into()),
    };
    let records = records(client, workspace_id).await?;
    let mut labels = records
        .labels
        .get(&pane_id.to_string())
        .or_else(|| {
            records
                .finished
                .iter()
                .find(|r| r.pane_id == pane_id)
                .map(|r| &r.labels)
        })
        .cloned()
        .unwrap_or_default();
    edit_terminal_label(&mut labels, key, value)?;
    let request = ActionRequest::TerminalSaveRecords {
        workspace_id,
        pane_id,
        revision: records.revision,
        labels: Some(labels),
        kept: None,
        remove: false,
    };
    let ActionValue::Records(saved) = action(client, request).await? else {
        return Err("Expected updated terminal records.".into());
    };
    println!("{}", saved.revision);
    Ok(())
}

#[derive(Serialize)]
struct Row {
    workspace_id: WorkspaceId,
    pane_id: PaneId,
    finished: bool,
    labels: Vec<String>,
}

pub(super) async fn list(
    client: &mut DaemonClient,
    scope: Option<WorkspaceId>,
    filters: &[String],
    json: bool,
) -> Result<(), ClientError> {
    let filters = terminal_labels(filters)?;
    let workspaces = match client.request(ClientMessage::ListWorkspaces).await? {
        ResponsePayload::Workspaces(items) => items,
        other => return Err(unexpected_response(other)),
    };
    if let Some(id) = scope
        && !workspaces.iter().any(|w| w.id == id)
    {
        return Err("Workspace is unavailable.".into());
    }
    let mut rows = Vec::new();
    for ws in workspaces
        .into_iter()
        .filter(|w| scope.is_none_or(|id| id == w.id))
    {
        let mut data = records(client, ws.id).await?;
        let mut push = |pane_id, finished, labels: Vec<String>| {
            if matches_terminal_labels(&labels, &filters) {
                rows.push(Row {
                    workspace_id: ws.id,
                    pane_id,
                    finished,
                    labels,
                });
            }
        };
        for pane in ws.panes {
            // Exited panes can stay open after their history was removed or evicted.
            if !matches!(pane.status, daedalus_proto::PaneStatus::Exited { .. })
                && !data.finished.iter().any(|r| r.pane_id == pane.id)
            {
                push(
                    pane.id,
                    false,
                    data.labels.remove(&pane.id.to_string()).unwrap_or_default(),
                );
            }
        }
        for item in data.finished {
            push(item.pane_id, true, item.labels);
        }
    }
    if json {
        println!("{}", serde_json::to_string(&rows)?);
    } else {
        for row in rows {
            println!(
                "{}\t{}\t{}\t{}",
                row.workspace_id,
                row.pane_id,
                if row.finished { "finished" } else { "live" },
                row.labels.join(",")
            );
        }
    }
    Ok(())
}
