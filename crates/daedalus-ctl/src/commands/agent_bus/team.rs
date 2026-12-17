//! `agent team` subcommands and `agent request-agent`: starting and stopping agent teams,
//! answering the lead's requests, and tidying the worktrees a team leaves behind.

use super::{REQUEST_TIMEOUT, Target, me, plan, request_bus, text};
use crate::client::{ClientError, DaemonClient};
use clap::Subcommand;
use daedalus_proto::actions_v2::{ActionCall, ActionRequest, ActionValue};
use daedalus_proto::agent_bus::{Board, Reply as BusReply, Request as BusRequest};
use daedalus_proto::agent_team::{
    AgentClient, AgentSpec, BRANCH_PREFIX, DEFAULT_EXTRA_AGENTS, Permissions, Place, Reply,
    RoleRow, TeamShape, WorktreeStatus, check_extra_agents, derive_names, stop_confirmation,
    validate_rows,
};
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time::timeout;
use uuid::Uuid;

/// What a call says when the daemon does not answer in time. A read changed nothing, so it only
/// timed out. A start or change may have gone through, so the user checks before retrying.
fn timed_out(mutates: bool) -> &'static str {
    if mutates {
        "The daemon did not answer in time. Run dae agent team to see what changed before retrying."
    } else {
        "Timed out reading the agent team."
    }
}
/// A starting terminal's size. The app resizes it to fit as soon as it attaches.
const COLS: u16 = 80;
const ROWS: u16 = 24;
/// Starting agents takes longer than a board read.
const START_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Subcommand)]
pub(super) enum TeamAction {
    /// Start a team from a saved shape or a shape file.
    Start {
        /// The name of a built-in or saved shape. See: team shapes
        #[arg(long, required_unless_present = "file", conflicts_with = "file")]
        shape: Option<String>,
        /// A JSON file with a team shape.
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
        /// The goal to hand to the lead once it is running.
        #[arg(long)]
        goal: Option<String>,
        /// How many extra agents the lead may request (0 to 4).
        #[arg(long, default_value_t = DEFAULT_EXTRA_AGENTS)]
        extra: u8,
    },
    /// Start more agents next to the team that is running.
    Add {
        #[arg(long)]
        role: String,
        /// The agent client: claude, codex or agy.
        #[arg(long, value_parser = parse_client)]
        client: AgentClient,
        #[arg(long)]
        model: Option<String>,
        /// How many agents with this role to start (1 to 8).
        #[arg(long, default_value_t = 1)]
        count: u8,
        /// Give each agent its own git worktree on a team/NAME branch.
        #[arg(long)]
        worktree: bool,
        /// Start the agents with their client's approval prompts off.
        #[arg(long)]
        auto_approve: bool,
    },
    /// Close the team's terminals and remove them from the board. Worktrees are kept.
    Stop {
        /// Do not ask first.
        #[arg(long)]
        yes: bool,
    },
    /// List the requests for more agents that wait for you.
    Requests,
    /// Start the agent a request asks for.
    StartRequest { id: Uuid },
    /// Decline a request for another agent.
    DeclineRequest {
        id: Uuid,
        /// What to tell the agent that asked.
        #[arg(long)]
        reason: Option<String>,
    },
    /// List the worktrees the team left behind, with their changes.
    Worktrees,
    /// Remove one team worktree.
    RemoveWorktree {
        /// For SSH or TCP, copy the exact path from agent team worktrees.
        path: PathBuf,
        /// Remove it although it has uncommitted changes. They are listed first.
        #[arg(long)]
        confirm_changes: bool,
        /// Close the agent that works in it first.
        #[arg(long)]
        close_agent: bool,
        /// Delete the team/NAME branch as well.
        #[arg(long)]
        delete_branch: bool,
        /// With --delete-branch, allow deleting the unmerged team branch. Otherwise,
        /// allow discarding detached commits that no branch contains.
        #[arg(long)]
        confirm_unmerged: bool,
    },
    /// Remove every team worktree that has no changes and nothing unmerged.
    RemoveClean,
    /// List the built-in and saved team shapes.
    Shapes,
    /// Save a team shape from a JSON file.
    SaveShape {
        #[arg(long, value_name = "PATH")]
        file: PathBuf,
    },
    /// Delete a saved team shape.
    DeleteShape { name: String },
}

pub(super) fn parse_client(value: &str) -> Result<AgentClient, String> {
    AgentClient::ALL
        .into_iter()
        .find(|client| Some(client.id()) == daedalus_proto::canonical_agent_preset(value))
        .ok_or_else(|| format!("\"{value}\" is not a client. Use claude, codex or agy."))
}

/// Reads a `TeamShape` from JSON and checks its rows.
fn shape_from_json(text: &str) -> Result<TeamShape, ClientError> {
    let shape: TeamShape = serde_json::from_str(text)
        .map_err(|error| format!("The shape file is not valid: {error}"))?;
    validate_rows(&shape.rows)?;
    Ok(shape)
}

/// Whether a name is on the board or `team/<name>` is held by a listed worktree.
fn taken_names(board: &Board, worktrees: &[WorktreeStatus]) -> Vec<String> {
    let on_board = board.participants.iter().map(|member| member.name.clone());
    let held = worktrees
        .iter()
        .filter_map(|status| status.branch.strip_prefix(BRANCH_PREFIX).map(str::to_owned));
    on_board.chain(held).collect()
}

fn name_agents(rows: &[RoleRow], taken: &[String]) -> Vec<AgentSpec> {
    derive_names(rows, &|name| taken.iter().any(|taken| taken == name))
}

/// The `agent.request` an agent's `request-agent` sends. `from` is always the caller's own
/// participant; the command has no flag to say otherwise.
fn request_agent(
    workspace_id: WorkspaceId,
    from: String,
    role: String,
    client: AgentClient,
    model: Option<String>,
    reason: String,
) -> ActionRequest {
    ActionRequest::AgentRequest {
        workspace_id,
        from,
        role,
        client,
        model,
        reason,
    }
}

async fn send(
    client: &mut DaemonClient,
    request: ActionRequest,
    budget: Duration,
) -> Result<ResponsePayload, ClientError> {
    let mutates = request.mutates();
    let call = ActionCall {
        request_id: mutates.then(Uuid::new_v4),
        session_id: None,
        request,
    };
    let response = timeout(
        budget,
        client.request(ClientMessage::ExecuteActionV2(Box::new(call))),
    )
    .await
    .map_err(|_| timed_out(mutates))??;
    match response {
        ResponsePayload::ActionV2(reply) => match reply.result {
            ActionValue::Rpc(value) => Ok(*value),
            _ => Err("The daemon did not return a team reply.".into()),
        },
        other => Err(crate::unexpected_response(other)),
    }
}

async fn team_call(
    client: &mut DaemonClient,
    request: ActionRequest,
    budget: Duration,
) -> Result<Reply, ClientError> {
    match send(client, request, budget).await? {
        ResponsePayload::AgentTeam(reply) => Ok(reply),
        other => Err(crate::unexpected_response(other)),
    }
}

async fn board(client: &mut DaemonClient, workspace: WorkspaceId) -> Result<Board, ClientError> {
    match request_bus(client, workspace, BusRequest::Board).await? {
        BusReply::Board(board) => Ok(board),
        _ => Err("The daemon did not return the board.".into()),
    }
}

async fn worktrees(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
) -> Result<Vec<WorktreeStatus>, ClientError> {
    match team_call(
        client,
        ActionRequest::TeamWorktrees { workspace_id },
        REQUEST_TIMEOUT,
    )
    .await?
    {
        Reply::Worktrees { worktrees } => Ok(worktrees),
        _ => Err("The daemon did not return the worktrees.".into()),
    }
}

async fn shapes(
    client: &mut DaemonClient,
) -> Result<(Vec<TeamShape>, Vec<TeamShape>), ClientError> {
    match team_call(client, ActionRequest::TeamShapes {}, REQUEST_TIMEOUT).await? {
        Reply::Shapes { builtin, saved } => Ok((builtin, saved)),
        _ => Err("The daemon did not return the shapes.".into()),
    }
}

/// The `--json` form of `agent team requests`: the board's team and its waiting requests,
/// labeled like the daemon's team replies.
fn requests_json(board: &Board) -> serde_json::Value {
    serde_json::json!({
        "kind": "agent_requests",
        "team": board.team,
        "agent_requests": board.agent_requests,
    })
}

/// Under `--json` nobody is there to answer a prompt.
fn stop_needs_yes(json: bool, yes: bool) -> Result<(), ClientError> {
    if json && !yes {
        return Err(
            "With --json there is no prompt to answer. Pass --yes to stop the team.".into(),
        );
    }
    Ok(())
}

/// The changes a `--confirm-changes` removal takes with it. Under `--json` the list goes to
/// stderr, so stdout carries only the daemon's reply.
fn changes_notice(changes: &[String]) -> Option<String> {
    if changes.is_empty() {
        return None;
    }
    let mut notice = String::from("Removing these changes with the worktree:");
    for change in changes {
        notice.push_str("\n  ");
        notice.push_str(change);
    }
    Some(notice)
}

fn confirmed(question: &str) -> Result<bool, ClientError> {
    print!("{question} [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn show(reply: &Reply, json: bool, lines: impl FnOnce() -> String) -> Result<(), ClientError> {
    if json {
        println!("{}", serde_json::to_string_pretty(reply)?);
    } else {
        let text = lines();
        if !text.is_empty() {
            println!("{text}");
        }
    }
    Ok(())
}

pub(super) async fn run(
    client: &mut DaemonClient,
    action: TeamAction,
    target: Target,
    json: bool,
) -> Result<(), ClientError> {
    let workspace_id = target.resolve_in_pane(client).await?;
    match action {
        TeamAction::Start {
            shape,
            file,
            goal,
            extra,
        } => {
            check_extra_agents(extra)?;
            let shape = match (shape, file) {
                (_, Some(file)) => shape_from_json(&super::super::document_io::read_input(&file)?)?,
                (Some(name), None) => {
                    let (builtin, saved) = shapes(client).await?;
                    builtin
                        .into_iter()
                        .chain(saved)
                        .find(|shape| shape.name == name)
                        .ok_or_else(|| {
                            format!(
                                "There is no team shape called \"{name}\". Run: agent team shapes"
                            )
                        })?
                }
                (None, None) => return Err("Give --shape or --file.".into()),
            };
            let taken = taken_names(
                &board(client, workspace_id).await?,
                &worktrees(client, workspace_id).await?,
            );
            let agents = name_agents(&shape.rows, &taken);
            let reply = team_call(
                client,
                ActionRequest::TeamStart {
                    workspace_id,
                    name: shape.name,
                    agents,
                    goal,
                    extra_agents: extra,
                    cols: COLS,
                    rows: ROWS,
                },
                START_TIMEOUT,
            )
            .await?;
            show(&reply, json, || text::started(&reply))
        }
        TeamAction::Add {
            role,
            client: agent_client,
            model,
            count,
            worktree,
            auto_approve,
        } => {
            let rows = [RoleRow {
                role,
                client: agent_client,
                model,
                count,
                place: if worktree {
                    Place::Worktree
                } else {
                    Place::Shared
                },
                permissions: if auto_approve {
                    Permissions::AutoApprove
                } else {
                    Permissions::ClientDefault
                },
                orchestrator: false,
            }];
            validate_rows(&rows)?;
            let taken = taken_names(
                &board(client, workspace_id).await?,
                &worktrees(client, workspace_id).await?,
            );
            let reply = team_call(
                client,
                ActionRequest::AgentStart {
                    workspace_id,
                    agents: name_agents(&rows, &taken),
                    cols: COLS,
                    rows: ROWS,
                },
                START_TIMEOUT,
            )
            .await?;
            show(&reply, json, || text::started(&reply))
        }
        TeamAction::Stop { yes } => {
            stop_needs_yes(json, yes)?;
            if !yes {
                let board = board(client, workspace_id).await?;
                let Some(team) = board.team else {
                    return Err("No team is running here.".into());
                };
                let plan_active = plan::board(client, workspace_id).await?.active.is_some();
                println!("{}", stop_confirmation(&team, plan_active));
                if !confirmed("Stop team?")? {
                    println!("The team keeps running.");
                    return Ok(());
                }
            }
            let reply = team_call(
                client,
                ActionRequest::TeamStop { workspace_id },
                START_TIMEOUT,
            )
            .await?;
            show(&reply, json, || text::stopped(&reply))
        }
        TeamAction::Requests => {
            let board = board(client, workspace_id).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&requests_json(&board))?);
                return Ok(());
            }
            println!("{}", text::requests(&board));
            Ok(())
        }
        TeamAction::StartRequest { id } => {
            let reply = team_call(
                client,
                ActionRequest::AgentRequestStart {
                    workspace_id,
                    request: id,
                    agent: None,
                    cols: COLS,
                    rows: ROWS,
                },
                START_TIMEOUT,
            )
            .await?;
            show(&reply, json, || text::started(&reply))
        }
        TeamAction::DeclineRequest { id, reason } => {
            let reply = team_call(
                client,
                ActionRequest::AgentRequestDecline {
                    workspace_id,
                    request: id,
                    reason,
                },
                REQUEST_TIMEOUT,
            )
            .await?;
            show(&reply, json, || "Declined the request.".into())
        }
        TeamAction::Worktrees => {
            let worktrees = worktrees(client, workspace_id).await?;
            let lines = text::worktrees(&worktrees);
            show(&Reply::Worktrees { worktrees }, json, || lines)
        }
        TeamAction::RemoveWorktree {
            path,
            confirm_changes,
            close_agent,
            delete_branch,
            confirm_unmerged,
        } => {
            let listed = worktrees(client, workspace_id).await?;
            let status = select_worktree(listed, &path, client.shares_local_filesystem()).ok_or(
                "This workspace has no team worktree at that path. Run: agent team worktrees",
            )?;
            let reviewed_worktree = Some((&status).into());
            let confirmed_changes = if confirm_changes {
                if let Some(notice) = changes_notice(&status.changes) {
                    if json {
                        eprintln!("{notice}");
                    } else {
                        println!("{notice}");
                    }
                }
                status.changes
            } else {
                Vec::new()
            };
            let reply = team_call(
                client,
                ActionRequest::TeamWorktreeRemove {
                    workspace_id,
                    path: status.path,
                    reviewed_worktree,
                    confirmed_changes,
                    close_agent,
                    delete_branch,
                    confirm_unmerged,
                },
                REQUEST_TIMEOUT,
            )
            .await?;
            show(&reply, json, || text::removed(&reply))
        }
        TeamAction::RemoveClean => {
            let reply = team_call(
                client,
                ActionRequest::TeamWorktreeRemoveClean { workspace_id },
                START_TIMEOUT,
            )
            .await?;
            show(&reply, json, || text::removed(&reply))
        }
        TeamAction::Shapes => {
            let (builtin, saved) = shapes(client).await?;
            let lines = text::shapes(&builtin, &saved);
            show(&Reply::Shapes { builtin, saved }, json, || lines)
        }
        TeamAction::SaveShape { file } => {
            let shape = shape_from_json(&super::super::document_io::read_input(&file)?)?;
            let name = shape.name.clone();
            let reply = team_call(
                client,
                ActionRequest::TeamShapeSave { shape },
                REQUEST_TIMEOUT,
            )
            .await?;
            show(&reply, json, || format!("Saved the shape {name}."))
        }
        TeamAction::DeleteShape { name } => {
            let reply = team_call(
                client,
                ActionRequest::TeamShapeDelete { name: name.clone() },
                REQUEST_TIMEOUT,
            )
            .await?;
            show(&reply, json, || format!("Deleted the shape {name}."))
        }
    }
}

/// Compare daemon paths verbatim before considering local aliases. Even Path equality
/// interprets separators according to the client's OS, which may differ from the daemon's.
fn select_worktree(
    mut listed: Vec<WorktreeStatus>,
    typed: &Path,
    local: bool,
) -> Option<WorktreeStatus> {
    if let Some(index) = listed
        .iter()
        .position(|status| status.path.as_os_str() == typed.as_os_str())
    {
        return Some(listed.swap_remove(index));
    }
    if !local {
        return None;
    }

    let absolute = std::path::absolute(typed).ok();
    let index = listed
        .iter()
        .position(|status| status.path == typed || Some(&status.path) == absolute.as_ref())
        .or_else(|| {
            let canonical = typed.canonicalize().ok()?;
            listed.iter().position(|status| {
                status
                    .path
                    .canonicalize()
                    .is_ok_and(|path| path == canonical)
            })
        })?;
    Some(listed.swap_remove(index))
}

/// Asks the person for another agent, as the participant on this pane.
pub(super) async fn request_agent_from_pane(
    client: &mut DaemonClient,
    target: Target,
    role: String,
    agent_client: AgentClient,
    model: Option<String>,
    reason: String,
    json: bool,
) -> Result<(), ClientError> {
    let workspace = target.resolve_in_pane(client).await?;
    let from = me(client, workspace).await?;
    let who = match &model {
        Some(model) => format!("{} · {model}", agent_client.label()),
        None => agent_client.label().to_owned(),
    };
    let reply = match send(
        client,
        request_agent(workspace, from, role.clone(), agent_client, model, reason),
        REQUEST_TIMEOUT,
    )
    .await?
    {
        ResponsePayload::AgentBus(reply) => reply,
        other => return Err(crate::unexpected_response(other)),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&reply)?);
    } else {
        println!("Asked the person for {role} ({who}). You will get a message when they answer.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::agent_bus::Action;
    use clap::Parser;
    use daedalus_proto::PaneId;
    use daedalus_proto::agent_bus::Participant;

    fn parse(args: &[&str]) -> Action {
        let mut full = vec!["daedalus-ctl", "agent"];
        full.extend_from_slice(args);
        let crate::Commands::Agent(agent) = crate::Cli::try_parse_from(full).unwrap().command
        else {
            panic!("expected an agent command");
        };
        agent.action
    }

    #[test]
    fn team_without_a_subcommand_still_shows_the_board() {
        assert!(matches!(
            parse(&["team"]),
            Action::Team { action: None, .. }
        ));
        assert!(matches!(
            parse(&["team", "--workspace", &Uuid::nil().to_string()]),
            Action::Team { action: None, .. }
        ));
        // The same flags work after a subcommand.
        assert!(matches!(
            parse(&["team", "requests", "--workspace", &Uuid::nil().to_string()]),
            Action::Team {
                action: Some(TeamAction::Requests),
                ..
            }
        ));
    }

    #[test]
    fn a_bad_client_is_echoed_back() {
        let error = parse_client("bogus").unwrap_err();
        assert!(error.contains("bogus"), "{error}");
        assert!(error.contains("claude, codex or agy"), "{error}");
        assert!(parse_client("codex").is_ok());
    }

    #[test]
    fn a_timeout_tells_a_read_from_a_change() {
        assert_eq!(timed_out(false), "Timed out reading the agent team.");
        let change = timed_out(true);
        assert!(
            change.contains("Run dae agent team to see what changed"),
            "{change}"
        );
        assert!(!ActionRequest::TeamShapes {}.mutates());
        assert!(
            ActionRequest::TeamStop {
                workspace_id: WorkspaceId::new()
            }
            .mutates()
        );
    }

    fn member(name: &str) -> Participant {
        Participant {
            name: name.into(),
            pane: PaneId(Uuid::from_u128(1)),
            online: true,
            client: None,
            model: None,
            nudges: true,
            last_output_at: None,
            role: None,
            auto_approve: false,
            branch: None,
            agent_state: None,
            last_line: None,
        }
    }

    fn held(branch: &str) -> WorktreeStatus {
        WorktreeStatus {
            registration_id: None,
            created_at_ms: 0,
            path: PathBuf::from("/worktrees/x"),
            branch: branch.into(),
            base_branch: "main".into(),
            agent: "x".into(),
            agent_on_board: false,
            agent_pane: None,
            uncommitted: 0,
            changes: Vec::new(),
            ahead: 0,
            merged: true,
            error: None,
        }
    }

    #[test]
    fn team_start_reads_a_shape_file_and_derives_names() {
        let shape = shape_from_json(
            r#"{"name":"Crew","rows":[
                {"role":"Lead","client":"claude","count":1,"orchestrator":true},
                {"role":"Builder","client":"codex","model":"gpt-6.2-sol","count":2,"place":"worktree"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(shape.name, "Crew");
        let board = Board {
            participants: vec![member("builder-1")],
            ..Board::default()
        };
        let taken = taken_names(&board, &[held("team/builder-2"), held("other/x")]);
        let agents = name_agents(&shape.rows, &taken);
        let names: Vec<_> = agents.iter().map(|agent| agent.name.as_str()).collect();
        assert_eq!(names, ["lead", "builder-3", "builder-4"]);
        assert!(agents[0].orchestrator);
        assert_eq!(agents[1].place, Place::Worktree);
        assert_eq!(agents[1].model.as_deref(), Some("gpt-6.2-sol"));

        let refused = shape_from_json(r#"{"name":"Empty","rows":[]}"#).unwrap_err();
        assert_eq!(refused.to_string(), "Add at least one role.");
        assert!(shape_from_json("not json").is_err());
    }

    #[test]
    fn request_agent_always_asks_as_this_pane() {
        // There is no flag to ask as somebody else.
        let refused = crate::Cli::try_parse_from([
            "dae",
            "agent",
            "request-agent",
            "--role",
            "Docs",
            "--client",
            "claude",
            "--reason",
            "More hands.",
            "--from",
            "builder",
        ]);
        assert!(refused.is_err());
        let Action::RequestAgent { client, model, .. } = parse(&[
            "request-agent",
            "--role",
            "Docs",
            "--client",
            "codex",
            "--model",
            "gpt-6.2-sol",
            "--reason",
            "More hands.",
        ]) else {
            panic!("expected request-agent");
        };
        assert_eq!(client, AgentClient::Codex);
        let ActionRequest::AgentRequest {
            from,
            client,
            model: sent_model,
            ..
        } = request_agent(
            WorkspaceId(Uuid::nil()),
            "lead".into(),
            "Docs".into(),
            AgentClient::Codex,
            model,
            "More hands.".into(),
        )
        else {
            panic!("expected agent.request");
        };
        assert_eq!(
            (from.as_str(), client, sent_model.as_deref()),
            ("lead", AgentClient::Codex, Some("gpt-6.2-sol"))
        );
    }

    #[test]
    fn json_output_is_one_labeled_object_and_prompts_stay_off_stdout() {
        assert_eq!(
            requests_json(&Board::default()),
            serde_json::json!({"kind": "agent_requests", "team": null, "agent_requests": []})
        );
        assert_eq!(
            stop_needs_yes(true, false).unwrap_err().to_string(),
            "With --json there is no prompt to answer. Pass --yes to stop the team."
        );
        assert!(stop_needs_yes(true, true).is_ok() && stop_needs_yes(false, false).is_ok());
        assert_eq!(changes_notice(&[]), None);
        assert_eq!(
            changes_notice(&["M src/lib.rs".into(), "?? notes.txt".into()]).unwrap(),
            "Removing these changes with the worktree:\n  M src/lib.rs\n  ?? notes.txt"
        );
    }

    fn checkout(path: &Path) -> WorktreeStatus {
        WorktreeStatus {
            path: path.into(),
            ..held("team/x")
        }
    }

    #[test]
    fn only_local_worktrees_use_the_client_working_directory() {
        let here = std::env::current_dir().unwrap();
        let listed = checkout(&here.join("src"));
        for typed in ["src", "src/", "./src/../src"] {
            assert!(select_worktree(vec![listed.clone()], Path::new(typed), true).is_some());
            assert!(select_worktree(vec![listed.clone()], Path::new(typed), false).is_none());
        }
        let gone = checkout(&here.join("no-such-worktree"));
        assert!(select_worktree(vec![gone], Path::new("no-such-worktree/"), true).is_some());
        assert!(select_worktree(vec![listed], Path::new("tests"), true).is_none());
    }

    #[test]
    fn remote_paths_keep_the_daemons_separator_rules() {
        for (listed, other) in [
            (r"/work/a\b", "/work/a/b"),
            (r"C:\work\a", "C:/work/a"),
            ("/work/a", "/work/./a"),
        ] {
            let entry = checkout(Path::new(listed));
            assert!(select_worktree(vec![entry.clone()], Path::new(other), false).is_none());
            assert!(select_worktree(vec![entry], Path::new(listed), false).is_some());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_local_symlink_cannot_override_an_exact_registration() {
        let dir = tempfile::tempdir().unwrap();
        let alias = dir.path().join("a");
        let target = dir.path().join("b");
        std::fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, &alias).unwrap();
        for local in [true, false] {
            let entries = vec![checkout(&alias), checkout(&target)];
            assert_eq!(
                select_worktree(entries, &target, local).unwrap().path,
                target
            );
        }
        assert!(select_worktree(vec![checkout(&alias)], &target, false).is_none());
        assert!(select_worktree(vec![checkout(&alias)], &target, true).is_some());
    }

    #[test]
    fn a_team_that_was_not_recorded_does_not_blame_a_goal() {
        let reply = Reply::Started {
            team: None,
            outcomes: Vec::new(),
            goal_error: None,
            team_error: Some("The agents started, but the team was not recorded: disk full".into()),
        };
        assert_eq!(
            text::started(&reply),
            "The agents started, but the team was not recorded: disk full"
        );
    }
}
