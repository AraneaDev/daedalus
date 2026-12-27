//! Starting, growing and stopping a workspace's team of agent panes.
//!
//! Every entry point holds the workspace's team lock for its whole run, so a stop that arrives
//! while a start is still opening terminals waits for it and then closes every agent it started.
//! The team lock is always taken before the workspace lifecycle lock, never while holding it.

use super::{ProtoError, Registry, WorkspaceId};
use crate::agent_bus::brief::{Roster, RosterMember, brief_for};
use crate::agent_bus::{TeamOp, TeamOpReply};
use crate::agent_teams::launch::{launch, reparses_command_line, role_launch, role_program};
use crate::agent_teams::store::TeamWorktree;
use crate::agent_teams::worktrees::create_team_worktree;
use crate::worktree::CreatedWorktree;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{Board, Reply as BusReply, Request};
use daedalus_proto::agent_plan::Command;
use daedalus_proto::agent_team::{
    self, AgentOutcome, AgentSpec, BRANCH_PREFIX, Permissions, Place, RoleRow, StopOutcome, Team,
    check_shape_name, derive_names, validate_agents,
};
use daedalus_proto::{PaneId, WorkspaceManifest};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

/// An agent that started: its terminal, the worktree made for it, if any, and whether its
/// name was new on the board. A rollback takes only a name the start created off the board.
pub(crate) struct StartedAgent {
    pane: PaneId,
    worktree: Option<CreatedWorktree>,
    created: bool,
}

/// What starting an agent needs to know about its workspace.
struct TeamWorkspace {
    root: PathBuf,
    canonical_root: PathBuf,
    manifest: Option<WorkspaceManifest>,
    /// The `PATH` the pane is spawned with: the workspace's own, else the daemon's.
    path: Option<OsString>,
    pathext: Option<String>,
}

impl Registry {
    /// Starts a team: every agent in order, then the team record, the lead and the goal plan.
    pub(crate) async fn team_start(
        &self,
        id: WorkspaceId,
        name: String,
        agents: Vec<AgentSpec>,
        goal: Option<String>,
        extra_agents: u8,
        size: (u16, u16),
    ) -> Result<agent_team::Reply, ProtoError> {
        let _team = self.team_lock(id).await;
        let agents = trimmed_models(agents);
        let goal = goal
            .map(|goal| goal.trim().to_owned())
            .filter(|goal| !goal.is_empty());
        validate_agents(&agents, extra_agents, goal.as_deref())
            .map_err(ProtoError::InvalidRequest)?;
        // A team starts under its shape's name, so a shape saved before the name limit, or
        // written by hand, is refused here rather than erased from the store.
        let name = match name.trim() {
            "" => "Team".to_owned(),
            name => {
                check_shape_name(name).map_err(ProtoError::InvalidRequest)?;
                name.to_owned()
            }
        };
        if self.agent_board(id).await?.team.is_some() {
            return Err(ProtoError::InvalidRequest(
                "A team is already running here. Use Add agents to the team.".into(),
            ));
        }
        let lead = agents
            .iter()
            .find(|agent| agent.orchestrator)
            .map(|agent| agent.name.clone());
        // Every brief names the whole planned team and the goal, so agents that start first
        // still learn about the ones after them.
        let roster = Roster {
            lead: lead.clone(),
            members: self.planned_members(id, &agents).await,
            goal: goal.clone(),
            extra_agents,
        };
        let mut outcomes = Vec::with_capacity(agents.len());
        let mut started = Vec::new();
        for spec in agents {
            let (pane, error) = match self.start_one(id, &spec, &roster, size).await {
                Ok(agent) => (Some(agent.pane), None),
                Err(error) => (None, Some(error)),
            };
            if error.is_none() {
                started.push(spec.name.clone());
            }
            outcomes.push(AgentOutcome { spec, error, pane });
        }
        if started.is_empty() {
            return Ok(agent_team::Reply::Started {
                team: None,
                outcomes,
                goal_error: goal.map(|_| goal_not_created(lead.as_deref())),
                team_error: None,
            });
        }
        let team = Team {
            id: Uuid::new_v4(),
            name,
            members: started.clone(),
            extra_agents,
            extra_used: 0,
            started_at_ms: now_ms(),
        };
        // The agents run already, so a failure from here on is reported, never returned.
        if let Err(error) = self.agent_team_op(id, TeamOp::Begin(team.clone())).await {
            tracing::warn!(workspace = %id, %error, "Could not record a started team");
            return Ok(agent_team::Reply::Started {
                team: None,
                outcomes,
                goal_error: goal.map(|_| {
                    "The team was not recorded, so the lead did not get the goal.".to_owned()
                }),
                team_error: Some(format!(
                    "The agents started, but the team was not recorded: {}",
                    message(error)
                )),
            });
        }
        let lead = lead.filter(|lead| started.contains(lead));
        let mut goal_error = None;
        if let Some(lead) = &lead
            && let Err(error) = self
                .agent_bus(id, Request::SelectOrchestrator { name: lead.clone() })
                .await
        {
            tracing::warn!(workspace = %id, %lead, %error, "Could not make the team's lead the orchestrator");
            let reason = message(error);
            // Without a goal this is the only place the person learns that the lead's agent
            // requests will be refused.
            if let Some(outcome) = outcomes
                .iter_mut()
                .find(|outcome| outcome.spec.name == *lead)
            {
                outcome.error = Some(format!("{lead} started but is not the lead: {reason}"));
            }
            goal_error = goal.is_some().then_some(reason);
        }
        if let Some(goal) = goal
            && goal_error.is_none()
        {
            goal_error = match &lead {
                None => Some(goal_not_created(roster.lead.as_deref())),
                Some(lead) => {
                    let command = Command::Create {
                        plan_id: Uuid::new_v4(),
                        goal,
                        lead: lead.clone(),
                        team: started
                            .iter()
                            .filter(|name| *name != lead)
                            .cloned()
                            .collect(),
                    };
                    self.agent_plan(id, Some((command, ActionOrigin::HumanAuthenticated)))
                        .await
                        .err()
                        .map(message)
                }
            };
        }
        Ok(agent_team::Reply::Started {
            team: Some(team),
            outcomes,
            goal_error,
            team_error: None,
        })
    }

    /// Add an agent, Add agents to the team and Retry failed. The agents join the running team,
    /// if there is one, and never count against its allowance.
    pub(crate) async fn agents_start(
        &self,
        id: WorkspaceId,
        agents: Vec<AgentSpec>,
        size: (u16, u16),
    ) -> Result<agent_team::Reply, ProtoError> {
        let _team = self.team_lock(id).await;
        let agents = trimmed_models(agents);
        validate_agents(&agents, 0, None).map_err(ProtoError::InvalidRequest)?;
        let roster = self.current_roster(id, &agents).await?;
        let mut outcomes = Vec::with_capacity(agents.len());
        for spec in agents {
            let started = self.start_one(id, &spec, &roster, size).await;
            let pane = started.as_ref().ok().map(|agent| agent.pane);
            let error = match started {
                Ok(_) if spec.orchestrator => self
                    .agent_bus(
                        id,
                        Request::SelectOrchestrator {
                            name: spec.name.clone(),
                        },
                    )
                    .await
                    .err()
                    .map(|error| {
                        format!(
                            "{} started but is not the lead: {}",
                            spec.name,
                            message(error)
                        )
                    }),
                Ok(_) => None,
                Err(error) => Some(error),
            };
            outcomes.push(AgentOutcome { spec, error, pane });
        }
        Ok(agent_team::Reply::Started {
            team: self.running_team(id).await,
            outcomes,
            goal_error: None,
            team_error: None,
        })
    }

    /// Starts the agent a request asked for, or `agent` when the person changed it. A failed
    /// start leaves the request waiting in its place.
    pub(crate) async fn agent_request_start(
        &self,
        id: WorkspaceId,
        request: Uuid,
        agent: Option<AgentSpec>,
        size: (u16, u16),
    ) -> Result<agent_team::Reply, ProtoError> {
        let _team = self.team_lock(id).await;
        let TeamOpReply::Request(asked) = self.agent_team_op(id, TeamOp::Request(request)).await?
        else {
            return Err(ProtoError::Internal("Expected an agent request".into()));
        };
        let spec = match agent {
            Some(spec) => {
                let agents = trimmed_models(vec![spec]);
                validate_agents(&agents, 0, None).map_err(ProtoError::InvalidRequest)?;
                agents.into_iter().next().expect("one agent")
            }
            None => {
                let board = self.agent_board(id).await?;
                let workspace = self.team_workspace(id).await?;
                let held = self.team_store.worktrees(&workspace.canonical_root);
                let taken = |name: &str| {
                    board.participants.iter().any(|member| member.name == name)
                        || held
                            .iter()
                            .any(|record| record.branch == format!("{BRANCH_PREFIX}{name}"))
                };
                let row = RoleRow {
                    role: asked.role.clone(),
                    client: asked.client,
                    model: asked.model.clone(),
                    count: 1,
                    place: Place::Shared,
                    permissions: Permissions::ClientDefault,
                    orchestrator: false,
                };
                let spec = derive_names(&[row], &taken)
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        ProtoError::Internal("No name for the requested agent".into())
                    })?;
                // The request was checked when it was made, but the saved copy may have been
                // changed since: an unchanged start is checked again like a changed one.
                let agents = trimmed_models(vec![spec]);
                validate_agents(&agents, 0, None).map_err(ProtoError::InvalidRequest)?;
                agents.into_iter().next().expect("one agent")
            }
        };
        let roster = self.current_roster(id, std::slice::from_ref(&spec)).await?;
        let (pane, error) = match self.start_one(id, &spec, &roster, size).await {
            Err(error) => (None, Some(error)),
            Ok(started) => {
                let name = spec.name.clone();
                match self
                    .agent_team_op(id, TeamOp::RequestStarted { request, name })
                    .await
                {
                    Ok(reply) => {
                        // An old request without an exact requester remains independent.
                        if let TeamOpReply::Started(Some(parent)) = reply {
                            self.record_helper(
                                id,
                                parent,
                                asked.from,
                                started.pane,
                                spec.name.clone(),
                            );
                        }
                        (Some(started.pane), None)
                    }
                    // A request still waiting must not have an agent running for it, or the
                    // allowance could be passed: the agent goes again and the request waits.
                    Err(error) => {
                        let reason = format!(
                            "{} was not kept because the request could not be marked as started: {}",
                            spec.name,
                            message(error)
                        );
                        (
                            None,
                            Some(self.undo_joined(id, &spec.name, started, reason).await),
                        )
                    }
                }
            }
        };
        Ok(agent_team::Reply::Started {
            team: self.running_team(id).await,
            outcomes: vec![AgentOutcome { spec, error, pane }],
            goal_error: None,
            team_error: None,
        })
    }

    pub(crate) async fn agent_request_decline(
        &self,
        id: WorkspaceId,
        request: Uuid,
        reason: Option<String>,
    ) -> Result<agent_team::Reply, ProtoError> {
        let _team = self.team_lock(id).await;
        self.agent_team_op(id, TeamOp::Decline { request, reason })
            .await?;
        Ok(agent_team::Reply::Declined)
    }

    /// Closes every member's terminal and takes it off the board. A member the active plan or
    /// a task still needs stays on the board, offline, and its outcome says why.
    pub(crate) async fn team_stop(&self, id: WorkspaceId) -> Result<agent_team::Reply, ProtoError> {
        let _team = self.team_lock(id).await;
        self.stop_team_locked(id).await
    }

    /// [`Self::team_stop`] for a caller that holds the team lock already.
    async fn stop_team_locked(&self, id: WorkspaceId) -> Result<agent_team::Reply, ProtoError> {
        let board = self.agent_board(id).await?;
        let Some(team) = board.team else {
            return Err(ProtoError::InvalidRequest(
                "No team is running here.".into(),
            ));
        };
        let mut outcomes = Vec::with_capacity(team.members.len());
        for name in team.members {
            let Some(member) = board.participants.iter().find(|member| member.name == name) else {
                outcomes.push(StopOutcome {
                    name,
                    kept_on_board: None,
                });
                continue;
            };
            if let Some((generation, key)) =
                self.with_nudges(|n| n.stop_key(id, &name, member.pane))
                && let Ok(handle) = self.get_pane(member.pane).await
                && let Err(error) = crate::agent_nudge::runner::bounded_write(handle.launch_write(
                    generation,
                    key.bytes().to_vec(),
                    true,
                ))
                .await
            {
                tracing::debug!(%error, "Skipped the team program's stop key");
            }
            match self.close_pane(member.pane).await {
                Ok(()) | Err(ProtoError::PaneNotFound(_)) => {}
                // A member whose terminal still runs stays on the board, where it can be seen.
                Err(error) => {
                    tracing::warn!(workspace = %id, pane = %member.pane, %error, "Could not close a team member's pane");
                    outcomes.push(StopOutcome {
                        name,
                        kept_on_board: Some(format!(
                            "Its terminal did not close: {}",
                            message(error)
                        )),
                    });
                    continue;
                }
            }
            let kept_on_board = self
                .agent_bus(id, Request::Leave { name: name.clone() })
                .await
                .err()
                .map(message);
            outcomes.push(StopOutcome {
                name,
                kept_on_board,
            });
        }
        self.agent_team_op(id, TeamOp::End).await?;
        Ok(agent_team::Reply::Stopped { outcomes })
    }

    /// Starts one agent: its worktree, its terminal, its place on the board. A failed step
    /// undoes the earlier ones, so a failed agent leaves nothing behind.
    pub(crate) async fn start_one(
        &self,
        id: WorkspaceId,
        spec: &AgentSpec,
        roster: &Roster,
        size: (u16, u16),
    ) -> Result<StartedAgent, String> {
        let workspace = self.team_workspace(id).await.map_err(message)?;
        // Held until the agent is on the board or its start is undone, so Remove all clean in
        // any workspace on this folder never sees its worktree recorded with nobody on it.
        let _worktrees = match spec.place {
            Place::Worktree => Some(self.worktree_lock(&workspace.canonical_root).await),
            Place::Shared => None,
        };
        let name = &spec.name;
        let brief = brief_for(roster, name);
        let plan =
            if let Some(role) = role_launch(spec, workspace.manifest.as_ref(), brief.clone())? {
                role
            } else {
                let mut plan = launch(spec, workspace.manifest.as_ref(), brief.clone(), true);
                // A command line parsed again, by `cmd.exe` for a `.cmd` or `.bat` client or by a
                // wrapper such as `cmd /c`, must keep the brief off the command line.
                if cfg!(windows)
                    && reparses_command_line(
                        &plan.argv,
                        workspace.path.as_deref(),
                        workspace.pathext.as_deref(),
                    )
                {
                    plan = launch(spec, workspace.manifest.as_ref(), brief, false);
                }
                plan
            };
        // A participant of this name may be on the board already, offline: the join below
        // reconnects it, and a rollback must leave it there.
        let created = !self
            .agent_board(id)
            .await
            .map_err(message)?
            .participants
            .iter()
            .any(|member| member.name == *name);
        // Take registration after the folder lock, like team removal. Until the pane
        // is published an ordinary close cannot see that the new checkout is in use.
        let registration = match spec.place {
            Place::Worktree => Some(self.create_lock.lock().await),
            Place::Shared => None,
        };
        let mut worktree = None;
        let cwd = match spec.place {
            Place::Shared => workspace.root.clone(),
            Place::Worktree => {
                let created = self.create_worktree(&workspace, name).await?;
                let path = created.canonical_target.clone();
                worktree = Some(created);
                #[cfg(test)]
                {
                    let pause = self
                        .start_pause
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take();
                    if let Some((reached, release)) = pause {
                        let _ = reached.send(());
                        let _ = release.await;
                    }
                }
                path
            }
        };

        let (cols, rows) = size;
        let (pane, generation) = match self.spawn_agent_pane(id, &plan, cwd, cols, rows).await {
            Ok((summary, generation)) => (summary.id, generation),
            Err(error) => {
                let reason = format!(
                    "The terminal for {name} ({}) did not open: {}",
                    plan.argv[0],
                    message(error)
                );
                return Err(self.undo_start(&workspace, None, worktree, reason).await);
            }
        };

        drop(registration);

        // The join-time brief only knows who joined so far, so the planned one is queued instead.
        let joined = self
            .agent_bus(
                id,
                Request::Join {
                    name: name.clone(),
                    pane,
                    model: if plan.preset == "generic" {
                        None
                    } else {
                        spec.model.clone()
                    },
                    client: Some(plan.preset.to_owned()),
                    deliver_brief: false,
                },
            )
            .await;
        match joined {
            Ok(BusReply::Updated {
                joined_as: Some(joined),
                ..
            }) if joined == *name => {}
            Ok(_) => {
                let reason = format!("{name} did not join the board");
                return Err(self
                    .undo_start(&workspace, Some(pane), worktree, reason)
                    .await);
            }
            Err(error) => {
                let reason = format!("{name} could not join the board: {}", message(error));
                return Err(self
                    .undo_start(&workspace, Some(pane), worktree, reason)
                    .await);
            }
        }
        let recorded = self
            .agent_team_op(
                id,
                TeamOp::Joined {
                    name: name.clone(),
                    role: spec.role.clone(),
                    permissions: if plan.preset == "generic" {
                        Permissions::ClientDefault
                    } else {
                        spec.permissions
                    },
                    branch: worktree.as_ref().map(|_| format!("{BRANCH_PREFIX}{name}")),
                },
            )
            .await;
        if let Err(error) = recorded {
            let reason = format!("{name} could not join the team: {}", message(error));
            let started = StartedAgent {
                pane,
                worktree,
                created,
            };
            return Err(self.undo_joined(id, name, started, reason).await);
        }
        if let Some(text) = plan.typed_brief {
            if let Some(generation) = generation {
                let launch = crate::agent_nudge::BriefLaunch {
                    generation,
                    input: plan.input,
                };
                self.with_nudges(|nudges| nudges.queue_brief(id, name, pane, text, launch));
            } else if let Err(error) = self.agent_brief_undelivered(id, name.clone(), text).await {
                tracing::warn!(%error, "Could not record an undelivered agent brief");
            }
        }
        Ok(StartedAgent {
            pane,
            worktree,
            created,
        })
    }

    /// Takes an agent that joined back off the board, then undoes the rest of its start. Only a
    /// name the start created leaves, and only while it still holds the start's terminal: a
    /// participant that was there before, or that reconnected since, stays.
    async fn undo_joined(
        &self,
        id: WorkspaceId,
        name: &str,
        started: StartedAgent,
        reason: String,
    ) -> String {
        let ours = started.created
            && self.agent_board(id).await.is_ok_and(|board| {
                board
                    .participants
                    .iter()
                    .any(|member| member.name == name && member.pane == started.pane)
            });
        if ours
            && let Err(left) = self
                .agent_bus(
                    id,
                    Request::Leave {
                        name: name.to_owned(),
                    },
                )
                .await
        {
            tracing::warn!(workspace = %id, %name, error = %left, "Could not take a failed agent off the board");
        }
        let workspace = match self.team_workspace(id).await {
            Ok(workspace) => workspace,
            Err(error) => return format!("{reason}. {}", message(error)),
        };
        self.undo_start(&workspace, Some(started.pane), started.worktree, reason)
            .await
    }

    async fn create_worktree(
        &self,
        workspace: &TeamWorkspace,
        name: &str,
    ) -> Result<CreatedWorktree, String> {
        let (repo, agent, base_dir) = (
            workspace.root.clone(),
            name.to_owned(),
            self.worktrees_base_dir(),
        );
        let (created, base_branch, registration_id) =
            tokio::task::spawn_blocking(move || create_team_worktree(&repo, &agent, &base_dir))
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| format!("The worktree for {name} was not created: {error}"))?;
        let record = TeamWorktree {
            path: created.info.path.clone(),
            registration_id: Some(registration_id),
            branch: format!("{BRANCH_PREFIX}{name}"),
            base_branch,
            agent: name.to_owned(),
            created_at_ms: now_ms(),
        };
        if let Err(error) = self
            .team_store
            .record_worktree(&workspace.canonical_root, record)
            .await
        {
            let reason = format!(
                "The worktree for {name} was not recorded: {}",
                message(error)
            );
            return Err(self
                .undo_start(workspace, None, Some(created), reason)
                .await);
        }
        Ok(created)
    }

    /// Closes `pane` and removes the worktree made for it, newest first. Returns `reason`, with
    /// a note when git refuses to remove the worktree.
    async fn undo_start(
        &self,
        workspace: &TeamWorkspace,
        pane: Option<PaneId>,
        worktree: Option<CreatedWorktree>,
        reason: String,
    ) -> String {
        if let Some(pane) = pane
            && let Err(error) = self.close_pane(pane).await
        {
            tracing::warn!(%pane, %error, "Could not close the pane of an agent that failed to start");
        }
        let Some(created) = worktree else {
            return reason;
        };
        let path = created.info.path.clone();
        let rolled_back = tokio::task::spawn_blocking(move || created.rollback())
            .await
            .map_err(|error| error.to_string())
            .and_then(|result| result);
        match rolled_back {
            Ok(()) => {
                if let Err(error) = self
                    .team_store
                    .forget_worktree(&workspace.canonical_root, &path)
                    .await
                {
                    tracing::warn!(path = %path.display(), %error, "Could not forget a removed team worktree");
                }
                reason
            }
            Err(error) => format!(
                "{}. The worktree at {} was kept: {error}",
                reason.trim_end_matches('.'),
                path.display()
            ),
        }
    }

    /// The client selection on older team requests does not describe a generic program.
    async fn planned_members(&self, id: WorkspaceId, agents: &[AgentSpec]) -> Vec<RosterMember> {
        let workspaces = self.workspaces.read().await;
        let manifest = workspaces.get(&id).and_then(|ws| ws.manifest.as_ref());
        agents
            .iter()
            .map(|agent| {
                let generic = role_program(agent, manifest).is_some_and(|p| p.generic_agent());
                let client = if generic {
                    "generic"
                } else {
                    agent.client.id()
                };
                RosterMember {
                    name: agent.name.clone(),
                    client: Some(client.to_owned()),
                    model: if generic { None } else { agent.model.clone() },
                }
            })
            .collect()
    }

    /// The board as it stands plus `adding`, for the brief of an agent added later.
    async fn current_roster(
        &self,
        id: WorkspaceId,
        adding: &[AgentSpec],
    ) -> Result<Roster, ProtoError> {
        let board = self.agent_board(id).await?;
        let (plan, _) = self.agent_plan(id, None).await?;
        let active = plan.board.active;
        let lead = adding
            .iter()
            .find(|agent| agent.orchestrator)
            .map(|agent| agent.name.clone())
            .or_else(|| active.as_ref().map(|plan| plan.lead.clone()))
            .or(board.orchestrator);
        let mut members: Vec<RosterMember> = board
            .participants
            .iter()
            .filter(|member| !adding.iter().any(|agent| agent.name == member.name))
            .map(|member| RosterMember {
                name: member.name.clone(),
                client: member.client.clone(),
                model: member.model.clone(),
            })
            .collect();
        members.extend(self.planned_members(id, adding).await);
        let extra_agents = board.team.map_or(0, |team| {
            let used = usize::from(team.extra_used) + board.agent_requests.len();
            u8::try_from(usize::from(team.extra_agents).saturating_sub(used)).unwrap_or(0)
        });
        Ok(Roster {
            lead,
            members,
            goal: active.map(|plan| plan.goal),
            extra_agents,
        })
    }

    /// The running team for a reply sent after agents started, when reading it must not fail.
    async fn running_team(&self, id: WorkspaceId) -> Option<Team> {
        self.agent_board(id)
            .await
            .inspect_err(|error| tracing::warn!(workspace = %id, %error, "Could not read the team"))
            .ok()
            .and_then(|board| board.team)
    }

    async fn agent_board(&self, id: WorkspaceId) -> Result<Board, ProtoError> {
        match self.agent_bus(id, Request::Board).await? {
            BusReply::Board(board) => Ok(board),
            _ => Err(ProtoError::Internal("Expected an agent board".into())),
        }
    }

    async fn team_workspace(&self, id: WorkspaceId) -> Result<TeamWorkspace, ProtoError> {
        let workspaces = self.workspaces.read().await;
        let workspace = workspaces
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?;
        let env = |key: &str| {
            workspace
                .injected_env
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
                .map(|(_, value)| value.clone())
        };
        Ok(TeamWorkspace {
            root: workspace.root_dir.clone(),
            canonical_root: workspace.canonical_root_dir.clone(),
            manifest: workspace.manifest.clone(),
            path: env("PATH")
                .map(OsString::from)
                .or_else(|| std::env::var_os("PATH")),
            pathext: env("PATHEXT").or_else(|| std::env::var("PATHEXT").ok()),
        })
    }

    /// The worktree lock of the folder `root`; see `Registry::worktree_locks`.
    async fn worktree_lock(&self, root: &std::path::Path) -> OwnedMutexGuard<()> {
        let lock = Arc::clone(
            self.worktree_locks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(root.to_path_buf())
                .or_default(),
        );
        lock.lock_owned().await
    }

    pub(super) async fn team_lock(&self, id: WorkspaceId) -> OwnedMutexGuard<()> {
        let lock = Arc::clone(
            self.team_locks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry(id)
                .or_default(),
        );
        lock.lock_owned().await
    }

    /// Whether no team start, change or stop runs on workspace `id` right now.
    #[cfg(all(test, unix))]
    fn team_lock_free(&self, id: WorkspaceId) -> bool {
        let locks = self
            .team_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.get(&id).is_none_or(|lock| lock.try_lock().is_ok())
    }
}

/// Models are free text: surrounding spaces go and an empty one means the client's default.
fn trimmed_models(agents: Vec<AgentSpec>) -> Vec<AgentSpec> {
    agents
        .into_iter()
        .map(|agent| AgentSpec {
            model: agent
                .model
                .map(|model| model.trim().to_owned())
                .filter(|model| !model.is_empty()),
            ..agent
        })
        .collect()
}

fn goal_not_created(lead: Option<&str>) -> String {
    match lead {
        Some(lead) => format!("The goal was not created because {lead} did not start."),
        None => "The goal was not created because the team has no lead.".into(),
    }
}

/// The plain message of `error`, without the kind prefix its display adds.
fn message(error: ProtoError) -> String {
    match error {
        ProtoError::InvalidRequest(text)
        | ProtoError::Unauthorized(text)
        | ProtoError::SpawnFailed(text)
        | ProtoError::IoError(text)
        | ProtoError::Internal(text) => text,
        other => other.to_string(),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

mod worktrees;
pub(crate) use worktrees::Removal;

#[cfg(all(test, unix))]
mod tests;
