use super::workspace_target::Target;
use crate::client::{ClientError, DaemonClient};
use crate::unexpected_response;
use clap::{Args, Subcommand, ValueEnum};
use daedalus_proto::agent_bus::{ApprovalMode, Outcome, Reply, Request};
use daedalus_proto::{ClientMessage, PaneId, ResponsePayload, WorkspaceId};
use std::io::{self, Write};
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};
use uuid::Uuid;

mod plan;

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Args)]
pub(crate) struct Agent {
    #[command(subcommand)]
    action: Action,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Coordinate an approved plan and exchange task handoff results.
    Plan(plan::Plan),
    /// Join an already-open agent pane under a workspace name.
    Join {
        name: String,
        #[arg(env = "DAEDALUS_PANE_ID")]
        pane: Uuid,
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
        name: String,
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
    /// Send a message to another participant.
    Send {
        from: String,
        to: String,
        text: String,
        #[command(flatten)]
        target: Target,
    },
    /// Read a participant's tasks and messages.
    Inbox {
        name: String,
        #[arg(long, default_value_t = 0)]
        after: u64,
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

impl From<TaskOutcome> for Outcome {
    fn from(outcome: TaskOutcome) -> Self {
        match outcome {
            TaskOutcome::Completed => Self::Completed,
            TaskOutcome::Blocked => Self::Blocked,
        }
    }
}

impl Agent {
    pub async fn run(self, client: &mut DaemonClient) -> Result<(), ClientError> {
        let (target, request) = match self.action {
            Action::Plan(plan) => return plan.run(client).await,
            Action::Join { name, pane, target } => (
                target,
                Request::Join {
                    name,
                    pane: PaneId(pane),
                    model: None,
                    client: None,
                    deliver_brief: false,
                },
            ),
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
                let reply = claim(client, workspace, name, Duration::from_secs(wait)).await?;
                return print_reply(&reply);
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
            Action::Send {
                from,
                to,
                text,
                target,
            } => (target, Request::Send { from, to, text }),
            Action::Cancel { from, task, target } => (target, Request::Cancel { from, task }),
            Action::Inbox {
                name,
                after,
                target,
            } => (target, Request::Inbox { name, after }),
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
}
