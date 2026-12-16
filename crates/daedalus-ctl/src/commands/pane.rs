use super::common::fetch_failure_trace;
use crate::{
    PaneAction,
    client::{ClientError, DaemonClient},
    expect_ok, parse_env_pairs, unexpected_response,
};
use daedalus_proto::{ClientMessage, PaneId, ResponsePayload, WorkspaceId, wrap_bracketed_paste};
use daedalus_proto::{
    GridRow, GridSnapshot, PaneStatus,
    actions_v2::{ActionCall, ActionRequest, ActionValue},
    task_tree::{Direction, SplitNode, TaskLayout, from_flat, neighbor},
};
use uuid::Uuid;

pub(crate) async fn execute(
    client: &mut DaemonClient,
    action: PaneAction,
) -> Result<(), ClientError> {
    match action {
        PaneAction::Spawn {
            program,
            workspace_id,
            role,
            shell,
            cols,
            rows,
            env,
            command,
        } => {
            let env_map = parse_env_pairs(&env)?;
            let cmd = if let Some(name) = program {
                if let Some(agent) = daedalus_proto::actions::DefaultAgent::from_alias(&name) {
                    agent.argv()
                } else {
                    let programs = match client.request(ClientMessage::ListWorkspaces).await? {
                        ResponsePayload::Workspaces(list) => list
                            .into_iter()
                            .find(|ws| ws.id == WorkspaceId(workspace_id))
                            .and_then(|ws| ws.manifest)
                            .map(|m| m.programs)
                            .unwrap_or_default(),
                        other => return Err(unexpected_response(other)),
                    };
                    Some(
                        daedalus_proto::programs::program_argv(&programs, &name)
                            .ok_or_else(|| format!("Unknown program {name}"))?,
                    )
                }
            } else if command.is_empty() {
                None
            } else {
                Some(command)
            };
            match client
                .request(ClientMessage::SpawnPane {
                    workspace_id: WorkspaceId(workspace_id),
                    role: role.into(),
                    command: cmd,
                    shell,
                    cols,
                    rows,
                    env: env_map,
                })
                .await?
            {
                ResponsePayload::PaneSpawned(pane) => println!("{}", pane.id),
                other => return Err(unexpected_response(other)),
            }
        }
        PaneAction::Close { pane_id } => {
            expect_ok(
                client
                    .request(ClientMessage::ClosePane {
                        pane_id: PaneId(pane_id),
                    })
                    .await?,
            )?;
            println!("closed {pane_id}");
        }
        PaneAction::Send {
            pane_id,
            text,
            newline,
            bracketed_paste,
            expect,
            keys,
        } => {
            if let Some(expected) = expect {
                let request = ClientMessage::GuardedInput {
                    pane_id: PaneId(pane_id),
                    expected,
                    text,
                    keys,
                };
                return match client.request(request).await? {
                    ResponsePayload::AgentTurn { turn, .. } => {
                        println!("{turn}");
                        Ok(())
                    }
                    other => Err(unexpected_response(other)),
                };
            }
            let mut bytes = if bracketed_paste {
                wrap_bracketed_paste(text.as_bytes())
            } else {
                text.into_bytes()
            };
            if newline {
                bytes.push(b'\n');
            }
            expect_ok(
                client
                    .request(ClientMessage::SendInput {
                        pane_id: PaneId(pane_id),
                        data: bytes,
                    })
                    .await?,
            )?;
        }
        PaneAction::CompleteTurn { pane_id, turn } => {
            check_turn(client, PaneId(pane_id), turn, true).await?;
        }
        PaneAction::WaitTurn {
            pane_id,
            turn,
            timeout,
        } => {
            use tokio::time::{Duration, sleep};
            tokio::time::timeout(Duration::from_secs(timeout), async {
                while !check_turn(client, PaneId(pane_id), turn, false).await? {
                    sleep(Duration::from_millis(250)).await;
                }
                Ok::<_, ClientError>(())
            })
            .await
            .map_err(|_| format!("Timed out waiting for turn {turn}"))??;
            println!("{turn}");
        }
        PaneAction::Resize {
            pane_id,
            cols,
            rows,
        } => {
            expect_ok(
                client
                    .request(ClientMessage::ResizePane {
                        pane_id: PaneId(pane_id),
                        cols,
                        rows,
                    })
                    .await?,
            )?;
        }
        PaneAction::Geometry { pane_id, json } => {
            let snap = snapshot(client, PaneId(pane_id)).await?;
            if json {
                println!(
                    "{}",
                    serde_json::json!({"pane_id":pane_id,"cols":snap.cols,"rows":snap.rows,"cursor":snap.cursor,"scrollback_len":snap.scrollback_len})
                );
            } else {
                println!(
                    "cols={} rows={} cursor_col={} cursor_row={} scrollback_len={}",
                    snap.cols, snap.rows, snap.cursor.col, snap.cursor.row, snap.scrollback_len
                );
            }
        }
        PaneAction::Read {
            pane_id,
            scrollback,
            offset,
            ..
        } => {
            let snap = snapshot(client, PaneId(pane_id)).await?;
            if let Some(count) = scrollback {
                print_rows(history(client, &snap, count, offset.unwrap_or_default()).await?);
            } else {
                print_rows(snap.rows_data);
            }
        }
        PaneAction::Focus(target) => navigate(client, target, Edit::Focus).await?,
        PaneAction::Swap(target) => navigate(client, target, Edit::Swap).await?,
        PaneAction::Divider { target, percent } => {
            navigate(client, target, Edit::Divider(percent)).await?
        }
        PaneAction::Snapshot { pane_id } => {
            match client
                .request(ClientMessage::GetSnapshot {
                    pane_id: PaneId(pane_id),
                })
                .await?
            {
                ResponsePayload::Snapshot(snap) => print_rows(snap.rows_data),
                other => return Err(unexpected_response(other)),
            }
        }
        PaneAction::Trace { pane_id } => match fetch_failure_trace(client, pane_id).await? {
            Some(t) => {
                println!(
                    "exit_code={} command={}",
                    t.exit_code,
                    t.command.as_deref().unwrap_or("<unknown>")
                );
                println!("{}", t.output);
            }
            None => println!("no failure trace"),
        },
    }
    Ok(())
}

fn print_rows(rows: Vec<GridRow>) {
    for row in rows {
        let line: String = row.cells.iter().map(|c| c.text.as_str()).collect();
        println!("{}", line.trim_end());
    }
}

async fn check_turn(
    client: &mut DaemonClient,
    pane_id: PaneId,
    turn: Uuid,
    acknowledge: bool,
) -> Result<bool, ClientError> {
    match client
        .request(ClientMessage::AgentTurn {
            pane_id,
            turn,
            acknowledge,
        })
        .await?
    {
        ResponsePayload::AgentTurn { turn: id, complete }
            if id == turn && (complete || !acknowledge) =>
        {
            Ok(complete)
        }
        other => Err(unexpected_response(other)),
    }
}

async fn action(
    client: &mut DaemonClient,
    request: ActionRequest,
) -> Result<ActionValue, ClientError> {
    let call = ActionCall {
        request_id: request.mutates().then(Uuid::new_v4),
        session_id: None,
        request,
    };
    match client
        .request(ClientMessage::ExecuteActionV2(Box::new(call)))
        .await?
    {
        ResponsePayload::ActionV2(reply) => Ok(reply.result),
        other => Err(unexpected_response(other)),
    }
}

async fn snapshot(client: &mut DaemonClient, pane_id: PaneId) -> Result<GridSnapshot, ClientError> {
    if let ActionValue::Rpc(reply) =
        action(client, ActionRequest::TerminalSnapshot { pane_id }).await?
        && let ResponsePayload::Snapshot(snap) = *reply
        && snap.pane_id == pane_id
    {
        return Ok(snap);
    }
    Err("Unexpected terminal snapshot.".into())
}

async fn history(
    client: &mut DaemonClient,
    snap: &GridSnapshot,
    count: u16,
    offset: usize,
) -> Result<Vec<GridRow>, ClientError> {
    let count = usize::from(count).min(snap.scrollback_len.saturating_sub(offset));
    if count == 0 {
        return Ok(Vec::new());
    }
    // The daemon counts from the last row of the live viewport.
    let offset_from_bottom = usize::from(snap.rows).saturating_add(offset);
    let request = ActionRequest::TerminalScrollback {
        pane_id: snap.pane_id,
        offset_from_bottom,
        count,
    };
    if let ActionValue::Rpc(reply) = action(client, request).await?
        && let ResponsePayload::ScrollbackRows {
            pane_id,
            rows,
            page,
            total_scrollback,
        } = *reply
        && pane_id == snap.pane_id
        && total_scrollback >= count + offset
        && page.is_none_or(|bounds| bounds.offset_from_bottom == offset_from_bottom)
    {
        // Offsets include the viewport. A concurrent resize can move the
        // requested page into the live screen even when its offset matches.
        let current = snapshot(client, snap.pane_id).await?;
        if same_history_view(snap, &current) {
            return Ok(rows);
        }
    }
    Err("Terminal history changed. Read the page again.".into())
}

#[derive(Debug, clap::Args)]
pub(crate) struct Target {
    workspace_id: Uuid,
    pane_id: Uuid,
    direction: Compass,
    /// Require this shared task revision before navigating or editing.
    #[arg(long)]
    revision: Option<u64>,
}

#[derive(Debug, clap::ValueEnum, Clone, Copy)]
enum Compass {
    Left,
    Right,
    Up,
    Down,
}

impl From<Compass> for Direction {
    fn from(value: Compass) -> Self {
        match value {
            Compass::Left => Self::Left,
            Compass::Right => Self::Right,
            Compass::Up => Self::Up,
            Compass::Down => Self::Down,
        }
    }
}

enum Edit {
    Focus,
    Swap,
    Divider(u16),
}

async fn layout_action(
    client: &mut DaemonClient,
    request: ActionRequest,
) -> Result<TaskLayout, ClientError> {
    match action(client, request).await? {
        ActionValue::TaskTrees(layout) => Ok(layout),
        _ => Err("Unexpected task layout response.".into()),
    }
}

async fn navigate(
    client: &mut DaemonClient,
    target: Target,
    edit: Edit,
) -> Result<(), ClientError> {
    let workspace_id = WorkspaceId(target.workspace_id);
    let source = PaneId(target.pane_id);
    let mut layout =
        layout_action(client, ActionRequest::TerminalTaskTrees { workspace_id }).await?;
    if target
        .revision
        .is_some_and(|revision| revision != layout.tasks.revision)
    {
        return Err("Terminal tasks changed. Refresh and retry.".into());
    }
    let tab = layout
        .tasks
        .tabs
        .iter_mut()
        .find(|tab| tab.panes.contains(&source))
        .ok_or("Pane is missing from this workspace's shared tasks.")?;
    let key = tab.id.to_string();
    let mut tree = layout
        .trees
        .get(&key)
        .cloned()
        .or_else(|| from_flat(tab))
        .filter(|tree| tree.matches(tab))
        .ok_or("Invalid task layout.")?;
    let ActionValue::Workspace(info) =
        action(client, ActionRequest::InspectWorkspace { workspace_id }).await?
    else {
        return Err("Unexpected workspace inspection.".into());
    };
    let visible = tree.map_leaves(&|id| {
        (!layout.tasks.parked.contains(&id)
            && info.workspace.panes.iter().any(|pane| {
                pane.id == id
                    && pane.workspace_id == workspace_id
                    && !matches!(pane.status, PaneStatus::Exited { .. })
            }))
        .then_some(id)
    });
    let other = visible
        .and_then(|tree| neighbor(&tree, source, target.direction.into()))
        .ok_or("No live neighbor in that direction.")?;
    match edit {
        Edit::Focus => {
            println!("{other}");
            return Ok(());
        }
        Edit::Swap => {
            tree = tree
                .map_leaves(&|id| {
                    Some(if id == source {
                        other
                    } else if id == other {
                        source
                    } else {
                        id
                    })
                })
                .ok_or("Missing task panes.")?;
        }
        Edit::Divider(percent) => {
            let path = divider_path(&tree, source, other);
            if !tree.resize(&path, i32::from(percent)) {
                return Err("Missing split between the selected panes.".into());
            }
        }
    }
    tree.project(tab);
    if layout.trees.contains_key(&key) || matches!(edit, Edit::Divider(_)) {
        layout.trees.insert(key, tree);
    }
    let saved = layout_action(
        client,
        ActionRequest::TerminalSaveTaskTrees {
            workspace_id,
            layout,
        },
    )
    .await?;
    println!("{}", saved.tasks.revision);
    Ok(())
}

// The lowest split containing both live leaves is their divider. Follow the
// full tree so parked branches keep their original positions.
fn divider_path(mut node: &SplitNode, a: PaneId, b: PaneId) -> Vec<bool> {
    fn contains(node: &SplitNode, id: PaneId) -> bool {
        match node {
            SplitNode::Leaf(pane) => *pane == id,
            SplitNode::Split { first, second, .. } => contains(first, id) || contains(second, id),
        }
    }
    let mut path = Vec::new();
    while let SplitNode::Split { first, second, .. } = node {
        let left = contains(first, a);
        if left != contains(first, b) {
            break;
        }
        path.push(!left);
        node = if left { first } else { second };
    }
    path
}

fn same_history_view(before: &GridSnapshot, after: &GridSnapshot) -> bool {
    before.rows == after.rows
        && before.cols == after.cols
        && before.history_generation == after.history_generation
        && before.terminal_modes.alternate_screen == after.terminal_modes.alternate_screen
}

#[test]
fn history_rejects_a_page_that_moved_into_the_live_viewport() {
    let before = GridSnapshot {
        pane_id: PaneId(Uuid::new_v4()),
        seq: 1,
        rows: 3,
        cols: 80,
        rows_data: vec![],
        cursor: Default::default(),
        terminal_modes: Default::default(),
        scrollback_len: 30,
        history_generation: 0,
        insight: None,
        activity: None,
    };
    let mut after = before.clone();
    after.seq += 1;
    assert!(same_history_view(&before, &after));
    after.rows = 9;
    assert!(!same_history_view(&before, &after));
    after.rows = 3;
    after.history_generation += 1;
    assert!(!same_history_view(&before, &after));
}
