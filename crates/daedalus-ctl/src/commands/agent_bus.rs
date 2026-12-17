use super::workspace_target::Target;
use crate::client::{ClientError, DaemonClient};
use crate::unexpected_response;
use clap::{Args, Subcommand, ValueEnum};
use daedalus_proto::agent_bus::{
    ApprovalMode, Outcome, PERSON, Participant, Reply, Request, TEAM, reserved_name_error,
};
use daedalus_proto::agent_plan::{Artifact, ArtifactKind, TaskResult};
use daedalus_proto::agent_team::AgentClient;
use daedalus_proto::{ClientMessage, PaneId, ResponsePayload, WorkspaceId};
pub(crate) use me::pane_from_env;
use me::{Claimed, NOTHING_CLAIMED, claimed, me};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};
use uuid::Uuid;

mod helpers;
mod me;
mod plan;
mod start;
mod team;
mod text;

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// How the program was started and which kind of token it holds.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Caller {
    /// Started as `dae`, the short form for agents.
    pub dae: bool,
    /// Connected with the pane's agent token rather than a person's.
    pub agent_token: bool,
}

/// True when `argv[0]` names `dae` (`dae.exe` on Windows counts too).
pub(crate) fn invoked_as_dae(argv0: &OsStr) -> bool {
    // `Path` does not split on backslashes on Unix, so do it by hand for `C:\bin\dae.exe`.
    let name = argv0.to_string_lossy();
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    Path::new(name).file_stem() == Some(OsStr::new("dae"))
}

/// `dae X` is `daedalus-ctl agent X`.
pub(crate) fn dae_args(mut args: Vec<OsString>) -> Vec<OsString> {
    args.insert(args.len().min(1), "agent".into());
    args
}

#[derive(Debug, Args)]
pub(crate) struct Agent {
    #[command(subcommand)]
    action: Action,
    /// Print the daemon's reply as JSON instead of short text.
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Switch {
    On,
    Off,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Start a named program at an empty interactive shell prompt.
    Start(start::Start),
    /// List approved helpers or wait for a group of them to finish.
    Helpers(helpers::Helpers),
    /// Coordinate an approved plan and exchange task handoff results.
    Plan(plan::Plan),
    /// Join an agent pane to the board. NAME defaults to the client name, made unique.
    Join {
        name: Option<String>,
        #[arg(env = "DAEDALUS_PANE_ID")]
        pane: Option<Uuid>,
        /// The model this agent runs, for example "Opus 5.5".
        #[arg(long)]
        model: Option<String>,
        /// The agent client (claude, codex, agy) when the pane's command does not show it.
        #[arg(long = "client")]
        client_name: Option<String>,
        #[command(flatten)]
        target: Target,
    },
    /// Remove a participant whose inbox has no active tasks.
    Leave {
        name: String,
        #[command(flatten)]
        target: Target,
    },
    /// Choose the participant allowed to dispatch tasks.
    Orchestrator {
        name: String,
        #[command(flatten)]
        target: Target,
    },
    /// List the participants and whether their panes are open.
    List(Target),
    /// Show the workspace task board, approval mode, and participants.
    Board(Target),
    /// Choose whether new tasks require approval or are queued immediately.
    ApprovalMode {
        #[arg(value_enum)]
        mode: DispatchMode,
        #[command(flatten)]
        target: Target,
    },
    /// Propose a task or queue it immediately when auto-start is enabled.
    Dispatch {
        from: String,
        to: String,
        goal: String,
        /// Describe what must be true when the task is complete.
        #[arg(long)]
        done_when: String,
        /// Attach a file path, commit, or other artifact reference.
        #[arg(long = "artifact")]
        artifacts: Vec<String>,
        #[command(flatten)]
        target: Target,
    },
    /// Approve a proposed task and queue it for the assigned participant.
    Approve {
        task: Uuid,
        #[command(flatten)]
        target: Target,
    },
    /// Reject a proposed task.
    Reject {
        task: Uuid,
        #[command(flatten)]
        target: Target,
    },
    /// Resume a claimed task or claim the next queued task.
    Next {
        /// The participant; omit it to act as the one joined from this pane.
        name: Option<String>,
        /// Wait up to this many seconds when there is no task yet.
        #[arg(long, default_value_t = 0, value_name = "SECONDS")]
        wait: u64,
        #[command(flatten)]
        target: Target,
    },
    /// Report a result or blocker for a claimed task.
    Finish {
        name: String,
        task: Uuid,
        #[arg(value_enum)]
        outcome: TaskOutcome,
        result: String,
        #[command(flatten)]
        target: Target,
    },
    /// Cancel a proposed, queued, or claimed task.
    Cancel {
        from: String,
        task: Uuid,
        #[command(flatten)]
        target: Target,
    },
    /// Message a participant: `[FROM] TO TEXT`. FROM defaults to this pane's participant.
    /// TO `team` reaches every other participant and `person` reaches the person; only the
    /// person sends with FROM `person`.
    #[command(visible_alias = "ask")]
    Send {
        #[arg(num_args = 2..=3, value_names = ["FROM", "TO", "TEXT"])]
        args: Vec<String>,
        #[command(flatten)]
        target: Target,
    },
    /// Read this pane's unread messages, or a named participant's tasks and messages.
    Inbox {
        name: Option<String>,
        /// Preview unread messages for this pane, waiting up to SECONDS. Leaves them unread.
        #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..=86400),
            conflicts_with_all = ["name", "all", "after"])]
        wait: Option<u64>,
        /// Preview messages after this sequence without marking them as read.
        #[arg(long)]
        after: Option<u64>,
        /// Preview all retained messages, starting after the optional cursor.
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        target: Target,
    },
    /// Finish the claimed task as completed.
    Done {
        summary: String,
        /// A file path to hand over.
        #[arg(long = "artifact")]
        artifacts: Vec<String>,
        /// A git commit that holds the work.
        #[arg(long = "commit", value_name = "SHA")]
        commits: Vec<String>,
        /// A workspace path to hand over.
        #[arg(long = "path", value_name = "PATH")]
        paths: Vec<String>,
        /// A summary of the tests that were run.
        #[arg(long = "tests", value_name = "TEXT")]
        tests: Vec<String>,
        #[command(flatten)]
        target: Target,
    },
    /// Finish the claimed task as blocked.
    Blocked {
        why: String,
        #[command(flatten)]
        target: Target,
    },
    /// Show who is on the board, or manage agent teams with a subcommand.
    Team {
        #[command(subcommand)]
        action: Option<team::TeamAction>,
        #[command(flatten)]
        target: Target,
    },
    /// Ask the person to start another agent. You get a message when they answer.
    RequestAgent {
        /// What the new agent is for, for example "Docs".
        #[arg(long)]
        role: String,
        /// The agent client: claude, codex or agy.
        #[arg(long, value_parser = team::parse_client)]
        client: AgentClient,
        /// The model to run, for example "opus".
        #[arg(long)]
        model: Option<String>,
        /// Why the team needs this agent.
        #[arg(long)]
        reason: String,
        #[command(flatten)]
        target: Target,
    },
    /// Switch nudges on or off for this pane's participant.
    Nudges {
        #[arg(value_enum)]
        state: Switch,
        /// Another participant. `dae` does not accept it: an agent switches only its own.
        name: Option<String>,
        #[command(flatten)]
        target: Target,
    },
    /// Read the workspace's agent events.
    Timeline {
        #[arg(long, default_value_t = 0)]
        after: u64,
        /// Keep watching and print one JSON event per line.
        #[arg(long)]
        follow: bool,
        #[command(flatten)]
        target: Target,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TaskOutcome {
    Completed,
    Blocked,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum DispatchMode {
    RequireApproval,
    AutoStart,
}

impl From<DispatchMode> for ApprovalMode {
    fn from(mode: DispatchMode) -> Self {
        match mode {
            DispatchMode::RequireApproval => Self::RequireApproval,
            DispatchMode::AutoStart => Self::AutoStart,
        }
    }
}

/// `person` and `team` on the command line name the person and the team on the bus.
fn party(name: String) -> String {
    match name.as_str() {
        "person" => PERSON.to_owned(),
        "team" => TEAM.to_owned(),
        _ => name,
    }
}

/// Where a message goes. A participant that already carries the name `team` or `person` would
/// be shadowed by the team or the person, so that name gets the reserved-name error instead.
/// Without a board to check (`None`) the message goes to the team or the person as usual.
fn send_target(to: String, participants: Option<&[Participant]>) -> Result<String, ClientError> {
    let shadowed = matches!(to.as_str(), "person" | "team")
        && participants
            .into_iter()
            .flatten()
            .any(|participant| participant.name.eq_ignore_ascii_case(&to));
    if shadowed {
        return Err(reserved_name_error(&to).into());
    }
    Ok(party(to))
}

impl From<TaskOutcome> for Outcome {
    fn from(outcome: TaskOutcome) -> Self {
        match outcome {
            TaskOutcome::Completed => Self::Completed,
            TaskOutcome::Blocked => Self::Blocked,
        }
    }
}

impl Agent {
    pub async fn run(self, client: &mut DaemonClient, caller: Caller) -> Result<(), ClientError> {
        let json = self.json;
        // Short forms print text under `dae` and whenever a name was left for the pane to fill in.
        let text = |filled_in: bool| !json && (caller.dae || filled_in);
        let (target, request) = match self.action {
            Action::Start(start) => return start.run(client, json).await,
            Action::Plan(plan) => return plan.run(client).await,
            Action::Helpers(options) => return options.run(client, caller, json).await,
            Action::Join {
                name,
                pane,
                model,
                client_name,
                target,
            } => {
                let pane = match pane {
                    Some(pane) => PaneId(pane),
                    None => me::pane_from_env()?,
                };
                let as_text = text(name.is_none());
                let request = Request::Join {
                    name: name.unwrap_or_default(),
                    pane,
                    model,
                    client: client_name,
                    deliver_brief: false,
                };
                let workspace = target.resolve_in_pane(client).await?;
                let reply = request_bus(client, workspace, request).await?;
                return match (as_text, &reply) {
                    (
                        true,
                        Reply::Updated {
                            joined_as: Some(name),
                            brief,
                            ..
                        },
                    ) => {
                        if let Some(brief) = brief {
                            println!("{brief}\n");
                        }
                        println!("Joined as {name}.");
                        Ok(())
                    }
                    _ => print_reply(&reply),
                };
            }
            Action::Orchestrator { name, target } => (target, Request::SelectOrchestrator { name }),
            Action::Leave { name, target } => (target, Request::Leave { name }),
            Action::List(target) => (target, Request::List),
            Action::Board(target) => (target, Request::Board),
            Action::ApprovalMode { mode, target } => {
                (target, Request::SetApprovalMode { mode: mode.into() })
            }
            Action::Dispatch {
                from,
                to,
                goal,
                done_when,
                artifacts,
                target,
            } => (
                target,
                Request::Dispatch {
                    from,
                    to,
                    goal,
                    done_when,
                    artifacts,
                },
            ),
            Action::Approve { task, target } => (target, Request::Approve { task }),
            Action::Reject { task, target } => (target, Request::Reject { task }),
            Action::Next { name, wait, target } => {
                let workspace = target.resolve_in_pane(client).await?;
                let wait = Duration::from_secs(wait);
                let Some(name) = name else {
                    let task = next_task(client, workspace, wait).await?;
                    return print_next(&task, json);
                };
                let reply = claim(client, workspace, name, wait).await?;
                return match (&reply, text(false)) {
                    (Reply::Claimed { task }, true) => {
                        println!(
                            "{}",
                            task.as_ref()
                                .map_or(text::NO_TASK.into(), text::direct_task)
                        );
                        Ok(())
                    }
                    _ => print_reply(&reply),
                };
            }
            Action::Finish {
                name,
                task,
                outcome,
                result,
                target,
            } => (
                target,
                Request::Finish {
                    name,
                    task,
                    outcome: outcome.into(),
                    result,
                },
            ),
            Action::Done {
                summary,
                artifacts,
                commits,
                paths,
                tests,
                target,
            } => {
                let workspace = target.resolve_in_pane(client).await?;
                let artifacts = done_artifacts(&artifacts, &commits, &paths, &tests);
                return finish_claimed(
                    client,
                    workspace,
                    Outcome::Completed,
                    summary,
                    artifacts,
                    json,
                )
                .await;
            }
            Action::Blocked { why, target } => {
                let workspace = target.resolve_in_pane(client).await?;
                return finish_claimed(client, workspace, Outcome::Blocked, why, Vec::new(), json)
                    .await;
            }
            Action::Send { args, target } => {
                let workspace = target.resolve_in_pane(client).await?;
                let filled_in = args.len() == 2;
                let mut args = args.into_iter();
                let from = if filled_in {
                    me(client, workspace).await?
                } else {
                    party(args.next().unwrap_or_default())
                };
                let to = args.next().unwrap_or_default();
                let to = if matches!(to.as_str(), "person" | "team") {
                    let lookup = request_bus(client, workspace, Request::List).await;
                    let participants = match &lookup {
                        Ok(Reply::Members { participants, .. }) => Some(participants.as_slice()),
                        _ => None,
                    };
                    send_target(to, participants)?
                } else {
                    to
                };
                let text_ = args.next().unwrap_or_default();
                let reply = request_bus(
                    client,
                    workspace,
                    Request::Send {
                        from,
                        to: to.clone(),
                        text: text_,
                    },
                )
                .await?;
                if text(filled_in) {
                    println!("Sent to {to}.");
                    return Ok(());
                }
                return print_reply(&reply);
            }
            Action::Cancel { from, task, target } => (target, Request::Cancel { from, task }),
            Action::Inbox {
                wait: Some(seconds),
                target,
                ..
            } => {
                let workspace = target.resolve_in_pane(client).await?;
                let reply =
                    helpers::wait_for_message(client, workspace, pane_from_env()?, seconds).await?;
                if text(true)
                    && let Reply::Inbox { messages, .. } = &reply
                {
                    println!("{}", text::inbox(&[], messages, None));
                    return Ok(());
                }
                return print_reply(&reply);
            }
            Action::Inbox {
                wait: None,
                name,
                after,
                all,
                target,
            } => {
                let workspace = target.resolve_in_pane(client).await?;
                let filled_in = name.is_none();
                let name = match name {
                    Some(name) => name,
                    None => me(client, workspace).await?,
                };
                let reply = if filled_in && !all && after.is_none() {
                    request_bus(client, workspace, Request::ReadInbox { name }).await?
                } else {
                    inbox_history(client, workspace, name, after.unwrap_or_default(), all).await?
                };
                return match (&reply, text(filled_in)) {
                    (
                        Reply::Inbox {
                            tasks,
                            messages,
                            unread,
                        },
                        true,
                    ) => {
                        println!("{}", text::inbox(tasks, messages, *unread));
                        Ok(())
                    }
                    _ => print_reply(&reply),
                };
            }
            Action::Team {
                action: Some(action),
                target,
            } => return team::run(client, action, target, json).await,
            Action::RequestAgent {
                role,
                client: agent_client,
                model,
                reason,
                target,
            } => {
                return team::request_agent_from_pane(
                    client,
                    target,
                    role,
                    agent_client,
                    model,
                    reason,
                    json,
                )
                .await;
            }
            Action::Team {
                action: None,
                target,
            } => {
                let workspace = target.resolve_in_pane(client).await?;
                let reply = request_bus(client, workspace, Request::List).await?;
                return match (&reply, json) {
                    (Reply::Members { participants, .. }, false) => {
                        println!("{}", text::team(participants, now_ms()));
                        Ok(())
                    }
                    _ => print_reply(&reply),
                };
            }
            Action::Nudges {
                state,
                name,
                target,
            } => {
                let workspace = target.resolve_in_pane(client).await?;
                let skip_lookup = name.is_some() && (caller.dae || !caller.agent_token);
                let own = if skip_lookup {
                    None
                } else {
                    Some(me(client, workspace).await?)
                };
                let name = nudge_name(caller, name, own.as_deref())?;
                let enabled = matches!(state, Switch::On);
                let reply = request_bus(
                    client,
                    workspace,
                    Request::SetNudges {
                        name: name.clone(),
                        enabled,
                    },
                )
                .await?;
                if json {
                    return print_reply(&reply);
                }
                println!("Nudges {} for {name}.", if enabled { "on" } else { "off" });
                return Ok(());
            }
            Action::Timeline {
                after,
                follow: true,
                target,
            } => {
                let workspace = target.resolve_in_pane(client).await?;
                return follow_timeline(client, workspace, after).await;
            }
            Action::Timeline {
                after,
                follow: false,
                target,
            } => (target, Request::Timeline { after }),
        };
        let workspace = target.resolve_in_pane(client).await?;
        print_reply(&request_bus(client, workspace, request).await?)
    }
}

/// Which participant `nudges` acts on. `own` is the participant on this pane, when looked up.
fn nudge_name(
    caller: Caller,
    requested: Option<String>,
    own: Option<&str>,
) -> Result<String, ClientError> {
    match requested {
        Some(_) if caller.dae => {
            Err("dae nudges takes no name. An agent can switch only its own nudges.".into())
        }
        // The agent token is workspace-wide, so the daemon cannot tell whose nudges these are.
        Some(name) if caller.agent_token && Some(name.as_str()) != own => {
            Err("An agent can switch only its own nudges.".into())
        }
        Some(name) => Ok(name),
        None => own.map(str::to_owned).ok_or_else(|| me::UNJOINED.into()),
    }
}

/// Typed plan artifacts from the `done` flags. A bare `--artifact` is a workspace path.
fn done_artifacts(
    artifacts: &[String],
    commits: &[String],
    paths: &[String],
    tests: &[String],
) -> Vec<Artifact> {
    let typed = |kind, values: &[String]| {
        values
            .iter()
            .map(move |value| Artifact {
                kind,
                value: value.clone(),
            })
            .collect::<Vec<_>>()
    };
    [
        typed(ArtifactKind::WorkspacePath, artifacts),
        typed(ArtifactKind::WorkspacePath, paths),
        typed(ArtifactKind::GitCommit, commits),
        typed(ArtifactKind::TestSummary, tests),
    ]
    .concat()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

enum Next {
    Plan(Box<daedalus_proto::agent_plan::Claim>),
    Direct(Option<daedalus_proto::agent_bus::Task>),
}

/// The agent's next task: a ready plan task first, then the direct queue.
async fn next_task(
    client: &mut DaemonClient,
    workspace: WorkspaceId,
    wait: Duration,
) -> Result<Next, ClientError> {
    let name = me(client, workspace).await?;
    let start = Instant::now();
    loop {
        if let Some(claim) = plan::try_claim(client, workspace, &name).await? {
            return Ok(Next::Plan(Box::new(claim)));
        }
        let reply = claim(client, workspace, name.clone(), Duration::ZERO).await?;
        match reply {
            Reply::Claimed { task: Some(task) } => return Ok(Next::Direct(Some(task))),
            Reply::Claimed { task: None } if start.elapsed() >= wait => {
                return Ok(Next::Direct(None));
            }
            _ => sleep(wait.saturating_sub(start.elapsed()).min(POLL_INTERVAL)).await,
        }
    }
}

fn print_next(next: &Next, json: bool) -> Result<(), ClientError> {
    match (next, json) {
        (Next::Plan(claim), false) => println!("{}", text::plan_claim(claim)),
        (Next::Direct(task), false) => println!(
            "{}",
            task.as_ref()
                .map_or(text::NO_TASK.into(), text::direct_task)
        ),
        (Next::Plan(claim), true) => println!("{}", serde_json::to_string_pretty(claim)?),
        (Next::Direct(task), true) => {
            print_reply(&Reply::Claimed { task: task.clone() })?;
        }
    }
    Ok(())
}

/// Reports the task this pane's participant has claimed, whichever kind it is.
async fn finish_claimed(
    client: &mut DaemonClient,
    workspace: WorkspaceId,
    outcome: Outcome,
    summary: String,
    artifacts: Vec<Artifact>,
    json: bool,
) -> Result<(), ClientError> {
    let name = me(client, workspace).await?;
    let Some(claimed) = claimed(client, workspace, &name).await? else {
        return Err(NOTHING_CLAIMED.into());
    };
    let done = match outcome {
        Outcome::Completed => "completed",
        Outcome::Blocked => "blocked",
    };
    match claimed {
        Claimed::Plan {
            plan_id,
            task_id,
            attempt_id,
        } => {
            let target = plan::ReportTarget {
                plan_id,
                task_id: &task_id,
                attempt_id,
                assignee: &name,
            };
            let result = TaskResult { summary, artifacts };
            let reply = plan::report(client, workspace, target, outcome, result).await?;
            if json {
                return plan::print(&reply);
            }
            println!("Reported {task_id} as {done}.");
        }
        Claimed::Direct { task } => {
            // A direct task's result is one line of text, so the artifacts ride along in it.
            let mut result = summary;
            if !artifacts.is_empty() {
                let values: Vec<_> = artifacts
                    .iter()
                    .map(|artifact| artifact.value.as_str())
                    .collect();
                result = format!("{result} ({})", values.join(", "));
            }
            let request = Request::Finish {
                name,
                task,
                outcome,
                result,
            };
            let reply = request_bus(client, workspace, request).await?;
            if json {
                return print_reply(&reply);
            }
            println!("Reported the task as {done}.");
        }
    }
    Ok(())
}

async fn request_bus(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
    request: Request,
) -> Result<Reply, ClientError> {
    request_bus_with_timeout(client, workspace_id, request, REQUEST_TIMEOUT).await
}

async fn request_bus_with_timeout(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
    request: Request,
    budget: Duration,
) -> Result<Reply, ClientError> {
    let timeout_message = if matches!(request, Request::Claim { .. }) {
        "The daemon did not answer the claim in time. It may have claimed a task. Run agent next again to resume it."
    } else {
        "The daemon did not answer the agent bus request in time"
    };
    let reply = timeout(
        budget,
        client.request(ClientMessage::AgentBus {
            workspace_id,
            request,
        }),
    )
    .await
    .map_err(|_| ClientError::from(timeout_message))??;
    match reply {
        ResponsePayload::AgentBus(reply) => Ok(reply),
        other => Err(unexpected_response(other)),
    }
}

async fn claim(
    client: &mut DaemonClient,
    workspace: WorkspaceId,
    name: String,
    wait: Duration,
) -> Result<Reply, ClientError> {
    let start = Instant::now();
    loop {
        let remaining = wait.saturating_sub(start.elapsed());
        let budget = if wait.is_zero() {
            REQUEST_TIMEOUT
        } else if remaining.is_zero() {
            return Ok(Reply::Claimed { task: None });
        } else {
            remaining.min(REQUEST_TIMEOUT)
        };
        let reply = request_bus_with_timeout(
            client,
            workspace,
            Request::Claim { name: name.clone() },
            budget,
        )
        .await?;
        match reply {
            Reply::Claimed { task: None } if !wait.is_zero() => {}
            Reply::Claimed { .. } => return Ok(reply),
            other => return Err(unexpected_response(ResponsePayload::AgentBus(other))),
        }
        sleep(wait.saturating_sub(start.elapsed()).min(POLL_INTERVAL)).await;
    }
}

fn print_reply(reply: &Reply) -> Result<(), ClientError> {
    println!("{}", serde_json::to_string_pretty(reply)?);
    Ok(())
}

async fn inbox_history(
    client: &mut DaemonClient,
    workspace: WorkspaceId,
    name: String,
    mut after: u64,
    all: bool,
) -> Result<Reply, ClientError> {
    // Match the daemon's retention window and page size. Don't chase new arrivals forever.
    const PAGE_SIZE: usize = 64;
    const RETAINED_EVENTS: usize = 512;
    let mut events = Vec::new();
    let mut gap = false;
    loop {
        let request = Request::Inbox {
            name: name.clone(),
            after,
        };
        let mut reply = request_bus(client, workspace, request).await?;
        let Reply::Inbox { messages, .. } = &mut reply else {
            return Err(unexpected_response(ResponsePayload::AgentBus(reply)));
        };
        let full = messages.events.len() == PAGE_SIZE;
        if !messages.events.is_empty() && messages.cursor <= after {
            return Err("The inbox cursor did not advance.".into());
        }
        after = messages.cursor;
        gap |= messages.gap;
        events.append(&mut messages.events);
        if !all || !full || events.len() >= RETAINED_EVENTS {
            messages.events = events;
            messages.gap = gap;
            return Ok(reply);
        }
    }
}

async fn follow_timeline(
    client: &mut DaemonClient,
    workspace: WorkspaceId,
    mut after: u64,
) -> Result<(), ClientError> {
    loop {
        let reply = request_bus(client, workspace, Request::Timeline { after }).await?;
        let Reply::Timeline { page } = reply else {
            return Err(unexpected_response(ResponsePayload::AgentBus(reply)));
        };
        {
            let mut out = io::stdout().lock();
            if page.gap {
                let first_sequence = page.events.first().map(|event| event.sequence);
                writeln!(
                    out,
                    "{}",
                    serde_json::json!({
                        "kind": "timeline_gap", "after": after, "first_sequence": first_sequence,
                    })
                )?;
            }
            for event in &page.events {
                serde_json::to_writer(&mut out, event)?;
                writeln!(out)?;
            }
            out.flush()?;
        }
        after = page.cursor;
        if page.events.is_empty() {
            sleep(POLL_INTERVAL).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enum_names;
    use clap::Parser;
    use daedalus_proto::agent_bus::Participant;
    use daedalus_proto::agent_plan::ArtifactKind;
    use std::ffi::{OsStr, OsString};

    #[test]
    fn a_participant_named_team_or_person_is_not_silently_the_team() {
        let named = |name: &str| Participant {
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
        };
        let taken = [named("lead"), named("Team"), named("person")];
        for name in ["team", "person"] {
            let error = send_target(name.into(), Some(&taken))
                .unwrap_err()
                .to_string();
            assert!(error.contains("is reserved"), "{error}");
            assert!(error.contains(name), "{error}");
        }
        assert_eq!(
            send_target("team".into(), Some(&[named("lead")])).unwrap(),
            TEAM
        );
        assert_eq!(send_target("person".into(), Some(&[])).unwrap(), PERSON);
        assert_eq!(send_target("lead".into(), Some(&taken)).unwrap(), "lead");
        // A failed board lookup does not stop the message.
        assert_eq!(send_target("team".into(), None).unwrap(), TEAM);
        assert_eq!(send_target("person".into(), None).unwrap(), PERSON);
    }

    #[test]
    fn task_outcome_covers_every_outcome() {
        // Exhaustive: a new Outcome fails to compile here; add it to `all` too.
        let all = [Outcome::Completed, Outcome::Blocked];
        for outcome in all {
            match outcome {
                Outcome::Completed | Outcome::Blocked => {}
            }
        }
        assert_eq!(
            enum_names::cli::<TaskOutcome>(),
            enum_names::wire(all.map(|outcome| serde_json::to_value(outcome).unwrap()))
        );
    }

    #[test]
    fn dispatch_mode_covers_every_approval_mode() {
        // Exhaustive: a new ApprovalMode fails to compile here; add it to `all` too.
        let all = [ApprovalMode::RequireApproval, ApprovalMode::AutoStart];
        for mode in all {
            match mode {
                ApprovalMode::RequireApproval | ApprovalMode::AutoStart => {}
            }
        }
        // Deliberate difference: clap spells values in kebab-case (`require-approval`)
        // while the wire uses snake_case (`require_approval`).
        let wire_as_cli = enum_names::wire(all.map(|mode| serde_json::to_value(mode).unwrap()))
            .into_iter()
            .map(|id| id.replace('_', "-"))
            .collect();
        assert_eq!(enum_names::cli::<DispatchMode>(), wire_as_cli);
    }

    fn participant(name: &str, model: Option<&str>, last_output_at: Option<u64>) -> Participant {
        Participant {
            name: name.into(),
            pane: PaneId(Uuid::from_u128(1)),
            online: true,
            client: Some("claude".into()),
            model: model.map(str::to_owned),
            nudges: true,
            last_output_at,
            role: None,
            auto_approve: false,
            branch: None,
            agent_state: None,
            last_line: None,
        }
    }

    #[test]
    fn dae_is_daedalus_ctl_agent() {
        for program in ["dae", "/usr/local/bin/dae", "dae.exe", r"C:\bin\dae.exe"] {
            assert!(invoked_as_dae(OsStr::new(program)), "{program}");
        }
        for program in ["daedalus-ctl", "daedalus-ctl.exe", "mydae"] {
            assert!(!invoked_as_dae(OsStr::new(program)), "{program}");
        }
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            dae_args(args(&["dae", "next", "--wait", "5"])),
            args(&["dae", "agent", "next", "--wait", "5"])
        );
        assert_eq!(dae_args(args(&["dae"])), args(&["dae", "agent"]));
        let parsed = crate::Cli::try_parse_from(dae_args(args(&["dae", "next"]))).unwrap();
        assert!(matches!(parsed.command, crate::Commands::Agent(_)));
    }

    #[test]
    fn done_maps_flags_to_typed_plan_artifacts() {
        let artifacts = done_artifacts(
            &["notes.md".into()],
            &["abc123".into()],
            &["src/lib.rs".into()],
            &["12 passed".into()],
        );
        let pairs: Vec<_> = artifacts
            .iter()
            .map(|artifact| (artifact.kind, artifact.value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                (ArtifactKind::WorkspacePath, "notes.md"),
                (ArtifactKind::WorkspacePath, "src/lib.rs"),
                (ArtifactKind::GitCommit, "abc123"),
                (ArtifactKind::TestSummary, "12 passed"),
            ]
        );
        let parsed = crate::Cli::try_parse_from([
            "dae",
            "agent",
            "done",
            "Pinned it",
            "--commit",
            "abc",
            "--path",
            "a.rs",
            "--tests",
            "ok",
        ])
        .unwrap();
        assert!(matches!(parsed.command, crate::Commands::Agent(_)));
    }

    #[test]
    fn team_prints_client_model_state_and_last_active() {
        let now = 1_700_000_012_000;
        let known = participant("builder-1", Some("Sonnet 5.5"), Some(1_700_000_000_000));
        assert_eq!(
            text::team(&[known], now),
            "builder-1  Claude · Sonnet 5.5  online  active 12s ago  nudges on"
        );
        let mut unknown = participant("lead", None, None);
        unknown.online = false;
        unknown.nudges = false;
        assert_eq!(
            text::team(&[unknown], now),
            "lead  Claude · model unknown  offline  activity unknown  nudges off"
        );
    }

    #[test]
    fn team_shows_role_branch_and_auto_approve_when_set() {
        let mut member = participant("builder-1", Some("Sonnet 5.5"), None);
        member.role = Some("Builder".into());
        member.branch = Some("team/builder-1".into());
        member.auto_approve = true;
        assert_eq!(
            text::team(&[member], 0),
            "builder-1  Claude · Sonnet 5.5  online  activity unknown  nudges on  role Builder  branch team/builder-1  auto-approve"
        );
    }

    #[test]
    fn unjoined_pane_and_nothing_claimed_explain_the_next_command() {
        let members = [participant("lead", None, None)];
        let other = PaneId(Uuid::from_u128(2));
        assert_eq!(
            me::participant_on(&members, other).unwrap_err().to_string(),
            "This terminal has not joined the board. Run: dae join NAME"
        );
        assert_eq!(
            me::participant_on(&members, PaneId(Uuid::from_u128(1))).unwrap(),
            "lead"
        );
        assert_eq!(me::claimed_in(&[], None, "lead"), None);
        assert_eq!(me::NOTHING_CLAIMED, "Nothing is claimed. Run: dae next");
    }

    #[test]
    fn an_agent_token_cannot_switch_another_participants_nudges() {
        let agent = Caller {
            dae: false,
            agent_token: true,
        };
        let person = Caller {
            dae: false,
            agent_token: false,
        };
        let refused = nudge_name(agent, Some("builder".into()), Some("lead")).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "An agent can switch only its own nudges."
        );
        assert_eq!(
            nudge_name(agent, Some("lead".into()), Some("lead")).unwrap(),
            "lead"
        );
        assert_eq!(nudge_name(agent, None, Some("lead")).unwrap(), "lead");
        assert_eq!(
            nudge_name(person, Some("builder".into()), None).unwrap(),
            "builder"
        );
    }

    #[test]
    fn dae_nudges_takes_no_name() {
        let dae = Caller {
            dae: true,
            agent_token: true,
        };
        assert!(nudge_name(dae, Some("lead".into()), Some("lead")).is_err());
        assert!(crate::Cli::try_parse_from(["dae", "agent", "nudges", "off"]).is_ok());
        assert_eq!(nudge_name(dae, None, Some("lead")).unwrap(), "lead");
    }
}
