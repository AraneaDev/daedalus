use super::{POLL_INTERVAL, REQUEST_TIMEOUT, Target, TaskOutcome};
use crate::client::{ClientError, DaemonClient};
use clap::{Args, Subcommand};
use daedalus_proto::actions_v2::{ActionCall, ActionRequest, ActionValue};
use daedalus_proto::agent_bus::Outcome;
use daedalus_proto::agent_plan::{Board, Claim, Command, Reply, TaskResult, TaskStatus};
use daedalus_proto::{ClientMessage, PaneId, ResponsePayload, WorkspaceId};
use std::path::PathBuf;
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};
use uuid::Uuid;

#[derive(Debug, Args)]
pub(super) struct Plan {
    #[command(subcommand)]
    action: Action,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Read the current goal, reviewed plan, and recent results.
    Status(Target),
    /// Submit a goal for the selected lead to plan.
    Goal {
        goal: String,
        #[arg(long)]
        lead: String,
        #[arg(long = "team")]
        team: Vec<String>,
        /// Reuse this ID when retrying the same goal.
        #[arg(long)]
        id: Option<Uuid>,
        #[command(flatten)]
        target: Target,
    },
    /// Propose a revision from a JSON array of task specifications.
    Propose {
        plan_id: Uuid,
        base_revision: u64,
        lead: String,
        #[arg(long, default_value = "-")]
        file: PathBuf,
        #[command(flatten)]
        target: Target,
    },
    /// Approve a specific proposal revision.
    Approve {
        plan_id: Uuid,
        revision: u64,
        #[command(flatten)]
        target: Target,
    },
    /// Ask the lead to revise the proposal.
    SendBack {
        plan_id: Uuid,
        revision: u64,
        note: String,
        #[command(flatten)]
        target: Target,
    },
    /// Resume a claimed attempt or claim the next ready task.
    Claim {
        plan_id: Uuid,
        assignee: String,
        #[arg(long, default_value_t = 0, value_name = "SECONDS")]
        wait: u64,
        #[command(flatten)]
        target: Target,
    },
    /// Report completion or a blocker with a JSON result and artifact references.
    Report {
        plan_id: Uuid,
        task_id: String,
        attempt_id: Uuid,
        assignee: String,
        #[arg(value_enum)]
        outcome: TaskOutcome,
        #[arg(long, default_value = "-")]
        file: PathBuf,
        #[command(flatten)]
        target: Target,
    },
    /// Retry an interrupted or blocked attempt, optionally assigning a teammate.
    Recover {
        plan_id: Uuid,
        task_id: String,
        attempt_id: Uuid,
        #[arg(long)]
        assignee: Option<String>,
        #[arg(long)]
        confirm_stopped: bool,
        #[command(flatten)]
        target: Target,
    },
    /// Cancel a plan and invalidate its active attempts.
    Cancel {
        plan_id: Uuid,
        revision: u64,
        reason: String,
        #[command(flatten)]
        target: Target,
    },
    /// Confirm a cancelled writer has stopped when the daemon cannot verify it.
    ConfirmStopped {
        pane: Uuid,
        #[command(flatten)]
        target: Target,
    },
}

impl Plan {
    pub(super) async fn run(self, client: &mut DaemonClient) -> Result<(), ClientError> {
        let (target, command) = match self.action {
            Action::Status(target) => (target, None),
            Action::Goal {
                goal,
                lead,
                team,
                id,
                target,
            } => (
                target,
                Some(Command::Create {
                    plan_id: id.unwrap_or_else(Uuid::new_v4),
                    goal,
                    lead,
                    team,
                }),
            ),
            Action::Propose {
                plan_id,
                base_revision,
                lead,
                file,
                target,
            } => (
                target,
                Some(Command::Propose {
                    plan_id,
                    base_revision,
                    lead,
                    tasks: serde_json::from_str(&super::super::document_io::read_input(&file)?)?,
                }),
            ),
            Action::Approve {
                plan_id,
                revision,
                target,
            } => (target, Some(Command::Approve { plan_id, revision })),
            Action::SendBack {
                plan_id,
                revision,
                note,
                target,
            } => (
                target,
                Some(Command::SendBack {
                    plan_id,
                    revision,
                    note,
                }),
            ),
            Action::Claim {
                plan_id,
                assignee,
                wait,
                target,
            } => {
                let workspace_id = target.resolve_in_pane(client).await?;
                return print(
                    &claim(
                        client,
                        workspace_id,
                        plan_id,
                        assignee,
                        Duration::from_secs(wait),
                    )
                    .await?,
                );
            }
            Action::Report {
                plan_id,
                task_id,
                attempt_id,
                assignee,
                outcome,
                file,
                target,
            } => (
                target,
                Some(Command::Report {
                    plan_id,
                    task_id,
                    attempt_id,
                    assignee,
                    outcome: outcome.into(),
                    result: serde_json::from_str(&super::super::document_io::read_input(&file)?)?,
                }),
            ),
            Action::Recover {
                plan_id,
                task_id,
                attempt_id,
                assignee,
                confirm_stopped,
                target,
            } => (
                target,
                Some(Command::Recover {
                    plan_id,
                    task_id,
                    attempt_id,
                    assignee,
                    confirm_stopped,
                }),
            ),
            Action::Cancel {
                plan_id,
                revision,
                reason,
                target,
            } => (
                target,
                Some(Command::Cancel {
                    plan_id,
                    revision,
                    reason,
                }),
            ),
            Action::ConfirmStopped { pane, target } => {
                (target, Some(Command::ConfirmStopped { pane: PaneId(pane) }))
            }
        };
        let workspace_id = target.resolve_in_pane(client).await?;
        let request = command.map_or(ActionRequest::AgentPlanGet { workspace_id }, |command| {
            ActionRequest::AgentPlanApply {
                workspace_id,
                command,
            }
        });
        print(&call(client, request, REQUEST_TIMEOUT).await?)
    }
}

pub(super) async fn call(
    client: &mut DaemonClient,
    request: ActionRequest,
    budget: Duration,
) -> Result<Reply, ClientError> {
    let call = ActionCall {
        request_id: request.mutates().then(Uuid::new_v4),
        session_id: None,
        request,
    };
    let response = timeout(
        budget,
        client.request(ClientMessage::ExecuteActionV2(Box::new(call))),
    )
    .await
    .map_err(|_| "The daemon did not answer. Read agent plan status before retrying.")??;
    if let ResponsePayload::ActionV2(reply) = response
        && let ActionValue::Rpc(value) = reply.result
        && let ResponsePayload::AgentPlan(reply) = *value
    {
        Ok(reply)
    } else {
        Err("The daemon did not return an agent plan reply.".into())
    }
}

async fn claim(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
    plan_id: Uuid,
    assignee: String,
    wait: Duration,
) -> Result<Reply, ClientError> {
    let request = ActionRequest::AgentPlanApply {
        workspace_id,
        command: Command::Claim {
            plan_id,
            assignee: assignee.clone(),
        },
    };
    if wait.is_zero() {
        return call(client, request, REQUEST_TIMEOUT).await;
    }

    let start = Instant::now();
    loop {
        let remaining = wait.saturating_sub(start.elapsed());
        let snapshot = call(
            client,
            ActionRequest::AgentPlanGet { workspace_id },
            remaining.min(REQUEST_TIMEOUT),
        )
        .await?;
        let Some(plan) = snapshot
            .board
            .active
            .as_ref()
            .filter(|plan| plan.id == plan_id)
        else {
            return if snapshot.board.history.iter().any(|plan| plan.id == plan_id) {
                Ok(snapshot)
            } else {
                Err("This workspace has no plan with that ID.".into())
            };
        };
        if plan.lead != assignee && !plan.team.contains(&assignee) {
            return Err("That participant is not on the selected plan team.".into());
        }
        // Keep idle polls read-only. The daemon still arbitrates simultaneous claims.
        let claimable = plan.tasks.iter().any(|task| {
            task.spec.assignee == assignee
                && matches!(task.status, TaskStatus::Ready | TaskStatus::Running)
        });
        let remaining = wait.saturating_sub(start.elapsed());
        let reply = if claimable && !remaining.is_zero() {
            call(client, request.clone(), remaining.min(REQUEST_TIMEOUT)).await?
        } else {
            snapshot
        };
        let remaining = wait.saturating_sub(start.elapsed());
        if reply.claim.is_some() || remaining <= POLL_INTERVAL {
            return Ok(reply);
        }
        sleep(POLL_INTERVAL).await;
    }
}

pub(super) fn print(reply: &Reply) -> Result<(), ClientError> {
    println!("{}", serde_json::to_string_pretty(reply)?);
    Ok(())
}

pub(super) async fn board(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
) -> Result<Board, ClientError> {
    let request = ActionRequest::AgentPlanGet { workspace_id };
    Ok(call(client, request, REQUEST_TIMEOUT).await?.board)
}

/// Claims the active plan's next task for `name`, if the plan has one ready or running.
pub(super) async fn try_claim(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
    name: &str,
) -> Result<Option<Claim>, ClientError> {
    let board = board(client, workspace_id).await?;
    let Some(plan) = board.active else {
        return Ok(None);
    };
    let claimable = plan.tasks.iter().any(|task| {
        task.spec.assignee == name && matches!(task.status, TaskStatus::Ready | TaskStatus::Running)
    });
    if !claimable {
        return Ok(None);
    }
    let request = ActionRequest::AgentPlanApply {
        workspace_id,
        command: Command::Claim {
            plan_id: plan.id,
            assignee: name.to_owned(),
        },
    };
    Ok(call(client, request, REQUEST_TIMEOUT).await?.claim)
}

pub(super) async fn report(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
    command: ReportTarget<'_>,
    outcome: Outcome,
    result: TaskResult,
) -> Result<Reply, ClientError> {
    let request = ActionRequest::AgentPlanApply {
        workspace_id,
        command: Command::Report {
            plan_id: command.plan_id,
            task_id: command.task_id.to_owned(),
            attempt_id: command.attempt_id,
            assignee: command.assignee.to_owned(),
            outcome,
            result,
        },
    };
    call(client, request, REQUEST_TIMEOUT).await
}

pub(super) struct ReportTarget<'a> {
    pub plan_id: Uuid,
    pub task_id: &'a str,
    pub attempt_id: Uuid,
    pub assignee: &'a str,
}
