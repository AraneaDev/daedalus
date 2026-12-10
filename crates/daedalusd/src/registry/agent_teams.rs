//! Starting, growing and stopping a workspace's team of agent panes.
//!
//! Every entry point holds the workspace's team lock for its whole run, so a stop that arrives
//! while a start is still opening terminals waits for it and then closes every agent it started.
//! The team lock is always taken before the workspace lifecycle lock, never while holding it.

use super::{ProtoError, Registry, WorkspaceId};
use crate::agent_bus::brief::{Roster, RosterMember, brief_for};
use crate::agent_bus::{TeamOp, TeamOpReply};
use crate::agent_teams::launch::{cmd_shim, launch};
use crate::agent_teams::store::TeamWorktree;
use crate::agent_teams::worktrees::create_team_worktree;
use crate::worktree::CreatedWorktree;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{Board, Reply as BusReply, Request};
use daedalus_proto::agent_plan::Command;
use daedalus_proto::agent_team::{
    self, AgentOutcome, AgentSpec, BRANCH_PREFIX, Permissions, Place, RoleRow, StopOutcome, Team,
    derive_names, validate_agents,
};
use daedalus_proto::{PaneId, WorkspaceManifest};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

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
        let name = match name.trim() {
            "" => "Team".to_owned(),
            name => name.to_owned(),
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
            members: agents.iter().map(roster_member).collect(),
            goal: goal.clone(),
            extra_agents,
        };
        let mut outcomes = Vec::with_capacity(agents.len());
        let mut started = Vec::new();
        for spec in agents {
            let error = self.start_one(id, &spec, &roster, size).await.err();
            if error.is_none() {
                started.push(spec.name.clone());
            }
            outcomes.push(AgentOutcome { spec, error });
        }
        if started.is_empty() {
            return Ok(agent_team::Reply::Started {
                team: None,
                outcomes,
                goal_error: goal.map(|_| goal_not_created(lead.as_deref())),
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
        self.agent_team_op(id, TeamOp::Begin(team.clone())).await?;
        let lead = lead.filter(|lead| started.contains(lead));
        let mut goal_error = None;
        if let Some(lead) = &lead
            && let Err(error) = self
                .agent_bus(id, Request::SelectOrchestrator { name: lead.clone() })
                .await
        {
            tracing::warn!(workspace = %id, %lead, %error, "Could not make the team's lead the orchestrator");
            goal_error = goal.is_some().then(|| message(error));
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
            let error = match self.start_one(id, &spec, &roster, size).await {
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
            outcomes.push(AgentOutcome { spec, error });
        }
        Ok(agent_team::Reply::Started {
            team: self.agent_board(id).await?.team,
            outcomes,
            goal_error: None,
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
                derive_names(&[row], &taken)
                    .into_iter()
                    .next()
                    .ok_or_else(|| ProtoError::Internal("No name for the requested agent".into()))?
            }
        };
        let roster = self.current_roster(id, std::slice::from_ref(&spec)).await?;
        let error = self.start_one(id, &spec, &roster, size).await.err();
        if error.is_none() {
            self.agent_team_op(
                id,
                TeamOp::RequestStarted {
                    request,
                    name: spec.name.clone(),
                },
            )
            .await?;
        }
        Ok(agent_team::Reply::Started {
            team: self.agent_board(id).await?.team,
            outcomes: vec![AgentOutcome { spec, error }],
            goal_error: None,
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
            match self.close_pane(member.pane).await {
                Ok(()) | Err(ProtoError::PaneNotFound(_)) => {}
                Err(error) => {
                    tracing::warn!(workspace = %id, pane = %member.pane, %error, "Could not close a team member's pane");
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
    ) -> Result<PaneId, String> {
        let workspace = self.team_workspace(id).await.map_err(message)?;
        let name = &spec.name;
        let mut worktree = None;
        let cwd = match spec.place {
            Place::Shared => workspace.root.clone(),
            Place::Worktree => {
                let created = self.create_worktree(&workspace, name).await?;
                let path = created.info.path.clone();
                worktree = Some(created);
                path
            }
        };

        let brief = brief_for(roster, name);
        let mut plan = launch(spec, workspace.manifest.as_ref(), brief.clone(), true);
        // `cmd.exe` re-parses its arguments, so a `.cmd` or `.bat` client gets its brief typed.
        if cfg!(windows)
            && cmd_shim(
                &plan.argv[0],
                workspace.path.as_deref(),
                workspace.pathext.as_deref(),
            )
        {
            plan = launch(spec, workspace.manifest.as_ref(), brief, false);
        }
        let (cols, rows) = size;
        let pane = match self.spawn_agent_pane(id, &plan, cwd, cols, rows).await {
            Ok(summary) => summary.id,
            Err(error) => {
                let reason = format!(
                    "The terminal for {name} ({}) did not open: {}",
                    plan.argv[0],
                    message(error)
                );
                return Err(self.undo_start(&workspace, None, worktree, reason).await);
            }
        };

        // The join-time brief only knows who joined so far, so the planned one is queued instead.
        let joined = self
            .agent_bus(
                id,
                Request::Join {
                    name: name.clone(),
                    pane,
                    model: spec.model.clone(),
                    client: Some(spec.client.id().to_owned()),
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
                    permissions: spec.permissions,
                    branch: worktree.as_ref().map(|_| format!("{BRANCH_PREFIX}{name}")),
                },
            )
            .await;
        if let Err(error) = recorded {
            if let Err(left) = self
                .agent_bus(id, Request::Leave { name: name.clone() })
                .await
            {
                tracing::warn!(workspace = %id, %name, error = %left, "Could not take a failed agent off the board");
            }
            let reason = format!("{name} could not join the team: {}", message(error));
            return Err(self
                .undo_start(&workspace, Some(pane), worktree, reason)
                .await);
        }
        if let Some(text) = plan.typed_brief {
            self.with_nudges(|nudges| nudges.queue_brief(id, name, pane, text));
        }
        Ok(pane)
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
        let (created, base_branch) =
            tokio::task::spawn_blocking(move || create_team_worktree(&repo, &agent, &base_dir))
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| format!("The worktree for {name} was not created: {error}"))?;
        let record = TeamWorktree {
            path: created.info.path.clone(),
            branch: format!("{BRANCH_PREFIX}{name}"),
            base_branch,
            agent: name.to_owned(),
            created_at_ms: now_ms(),
        };
        if let Err(error) = self
            .team_store
            .record_worktree(&workspace.canonical_root, record)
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
        members.extend(adding.iter().map(roster_member));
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

    async fn team_lock(&self, id: WorkspaceId) -> OwnedMutexGuard<()> {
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

fn roster_member(agent: &AgentSpec) -> RosterMember {
    RosterMember {
        name: agent.name.clone(),
        client: Some(agent.client.id().to_owned()),
        model: agent.model.clone(),
    }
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::PaneRole;
    use daedalus_proto::actions::ActionOrigin;
    use daedalus_proto::agent_bus::{Board, Reply as BusReply, Request};
    use daedalus_proto::agent_plan::Command;
    use daedalus_proto::agent_team::{AgentClient, AgentOutcome, Permissions, Place, Reply};
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    const SIZE: (u16, u16) = (80, 24);

    /// A git checkout registered as a workspace whose `PATH` starts with a folder of fake
    /// clients. Each fake client writes its folder and arguments to `out/<pid>` and waits.
    struct Fixture {
        registry: Arc<Registry>,
        workspace: WorkspaceId,
        checkout: PathBuf,
        bin: PathBuf,
        _dirs: Vec<TempDir>,
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    impl Fixture {
        async fn new(clients: &[AgentClient]) -> Self {
            let runtime = TempDir::new().unwrap();
            let checkout = TempDir::new().unwrap();
            let bin = TempDir::new().unwrap();
            let worktrees = TempDir::new().unwrap();
            git(checkout.path(), &["init", "-q", "-b", "main"]);
            git(
                checkout.path(),
                &["commit", "-q", "--allow-empty", "-m", "start"],
            );
            std::fs::create_dir(bin.path().join("out")).unwrap();
            let registry = Registry::new(
                Supervisor::with_mode(IsolationMode::PgidFallback),
                ShellIntegration::prepare(runtime.path()).unwrap(),
                tokio::sync::broadcast::channel(16).0,
            );
            registry.set_worktrees_dir(worktrees.path().to_path_buf());
            let path = format!("{}:/usr/bin:/bin", bin.path().display());
            let workspace = registry
                .create_workspace(
                    "repo".into(),
                    checkout.path().to_path_buf(),
                    HashMap::from([("PATH".to_owned(), path)]),
                )
                .await
                .unwrap()
                .id;
            let fixture = Self {
                registry: Arc::new(registry),
                workspace,
                checkout: checkout.path().canonicalize().unwrap(),
                bin: bin.path().to_path_buf(),
                _dirs: vec![runtime, checkout, bin, worktrees],
            };
            for client in clients {
                fixture.install(*client);
            }
            fixture
        }

        fn install(&self, client: AgentClient) {
            let script = self.bin.join(client.id());
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\nout={out}/$$\n{{ printf '%s\\0' \"$(pwd -P)\"; \
                     for a in \"$@\"; do printf '%s\\0' \"$a\"; done; }} > $out.tmp\n\
                     mv $out.tmp $out\nexec sleep 60\n",
                    out = self.bin.join("out").display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn uninstall(&self, client: AgentClient) {
            std::fs::remove_file(self.bin.join(client.id())).unwrap();
        }

        /// The folder and arguments of the fake client started for `name`.
        async fn launched(&self, name: &str) -> (PathBuf, Vec<String>) {
            let marker = format!("You are {name} on");
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                for entry in std::fs::read_dir(self.bin.join("out")).unwrap() {
                    let path = entry.unwrap().path();
                    if path.extension().is_some() {
                        continue;
                    }
                    let text = std::fs::read_to_string(&path).unwrap();
                    let mut fields: Vec<String> = text.split('\0').map(str::to_owned).collect();
                    fields.pop();
                    if fields.iter().any(|field| field.contains(&marker)) {
                        let cwd = PathBuf::from(fields.remove(0));
                        return (cwd, fields);
                    }
                }
                assert!(Instant::now() < deadline, "{name} never started");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        async fn agent_panes(&self) -> Vec<PaneId> {
            let workspaces = self.registry.workspaces.read().await;
            let panes = self.registry.panes.read().await;
            workspaces[&self.workspace]
                .pane_ids
                .iter()
                .filter(|pane| panes.get(pane).is_some_and(|p| p.role() == PaneRole::Agent))
                .copied()
                .collect()
        }

        async fn board(&self) -> Board {
            let BusReply::Board(board) = self
                .registry
                .agent_bus(self.workspace, Request::Board)
                .await
                .unwrap()
            else {
                panic!("expected a board");
            };
            board
        }

        fn worktree_list(&self) -> String {
            git(&self.checkout, &["worktree", "list", "--porcelain"])
        }

        fn team_branches(&self) -> String {
            git(&self.checkout, &["branch", "--list", "team/*"])
        }

        async fn close(self) {
            self.registry.close_all().await;
        }
    }

    fn agent(name: &str, client: AgentClient, place: Place) -> AgentSpec {
        AgentSpec {
            name: name.into(),
            role: name
                .trim_end_matches(|c: char| c == '-' || c.is_ascii_digit())
                .into(),
            client,
            model: None,
            place,
            permissions: Permissions::ClientDefault,
            orchestrator: false,
        }
    }

    fn lead() -> AgentSpec {
        AgentSpec {
            orchestrator: true,
            model: Some(" opus ".into()),
            ..agent("lead", AgentClient::Claude, Place::Shared)
        }
    }

    fn started(reply: &Reply) -> (Option<agent_team::Team>, &[AgentOutcome], Option<&str>) {
        let Reply::Started {
            team,
            outcomes,
            goal_error,
        } = reply
        else {
            panic!("expected a start reply, got {reply:?}");
        };
        (team.clone(), outcomes, goal_error.as_deref())
    }

    fn errors(outcomes: &[AgentOutcome]) -> Vec<Option<&str>> {
        outcomes
            .iter()
            .map(|outcome| outcome.error.as_deref())
            .collect()
    }

    #[tokio::test]
    async fn a_team_starts_joined_briefed_and_led() {
        let fixture = Fixture::new(&[AgentClient::Claude, AgentClient::Codex]).await;
        let reviewer = AgentSpec {
            model: Some("gpt-6.2-sol".into()),
            ..agent("reviewer", AgentClient::Codex, Place::Worktree)
        };
        let builder = |name: &str| AgentSpec {
            model: Some("sonnet".into()),
            ..agent(name, AgentClient::Claude, Place::Shared)
        };
        let agents = vec![lead(), builder("builder-1"), builder("builder-2"), reviewer];
        let reply = fixture
            .registry
            .team_start(
                fixture.workspace,
                "Build + review".into(),
                agents,
                Some(" Ship it ".into()),
                2,
                SIZE,
            )
            .await
            .unwrap();
        let (team, outcomes, goal_error) = started(&reply);
        assert_eq!(errors(outcomes), [None; 4]);
        assert_eq!(goal_error, None);
        let names = ["lead", "builder-1", "builder-2", "reviewer"];
        let team = team.unwrap();
        assert_eq!(team.members, names);
        assert_eq!(
            (team.name.as_str(), team.extra_agents, team.extra_used),
            ("Build + review", 2, 0)
        );
        assert_eq!(fixture.agent_panes().await.len(), 4);

        let board = fixture.board().await;
        assert_eq!(board.team.unwrap().members, names);
        assert_eq!(board.orchestrator.as_deref(), Some("lead"));
        for (name, client, model) in [
            ("lead", "claude", "opus"),
            ("builder-1", "claude", "sonnet"),
            ("builder-2", "claude", "sonnet"),
            ("reviewer", "codex", "gpt-6.2-sol"),
        ] {
            let member = board.participants.iter().find(|p| p.name == name).unwrap();
            assert!(member.online, "{name} is online");
            assert_eq!(member.client.as_deref(), Some(client));
            assert_eq!(member.model.as_deref(), Some(model));
            assert_eq!(
                member.role.as_deref(),
                Some(name.trim_end_matches(['-', '1', '2']))
            );
        }
        let reviewer = board
            .participants
            .iter()
            .find(|p| p.name == "reviewer")
            .unwrap();
        assert_eq!(reviewer.branch.as_deref(), Some("team/reviewer"));

        // Each client got its own brief as an argument, naming the roster, the goal and the lead.
        for name in names {
            let (cwd, args) = fixture.launched(name).await;
            let brief = args.last().unwrap();
            assert!(
                brief.starts_with(&format!("[daedalus] You are {name} on")),
                "{brief}"
            );
            assert!(brief.contains("Goal: \"Ship it\"."), "{brief}");
            if name == "reviewer" {
                let records = fixture.registry.team_store.worktrees(&fixture.checkout);
                assert_eq!(records.len(), 1);
                assert_eq!(records[0].branch, "team/reviewer");
                assert_eq!(records[0].base_branch, "main");
                assert_eq!(cwd, records[0].path.canonicalize().unwrap());
            } else {
                assert_eq!(cwd, fixture.checkout);
            }
            if name == "lead" {
                assert!(brief.contains("Lead: you."), "{brief}");
                assert!(
                    brief.contains("builder-1 (Claude), builder-2 (Claude), reviewer (Codex)"),
                    "{brief}"
                );
                assert!(
                    brief.contains("up to 2 more agents: dae request-agent"),
                    "{brief}"
                );
                assert_eq!(&args[..2], ["--model", "opus"]);
            } else {
                assert!(brief.contains("Lead: lead (Claude · opus)."), "{brief}");
                assert!(!brief.contains("dae request-agent"), "{brief}");
            }
        }
        assert!(fixture.team_branches().contains("team/reviewer"));

        let (plan, _) = fixture
            .registry
            .agent_plan(fixture.workspace, None)
            .await
            .unwrap();
        let plan = plan.board.active.unwrap();
        assert_eq!(plan.goal, "Ship it");
        assert_eq!(plan.lead, "lead");
        assert_eq!(plan.team, ["builder-1", "builder-2", "reviewer"]);

        assert_eq!(
            fixture
                .registry
                .team_start(
                    fixture.workspace,
                    "Again".into(),
                    vec![builder("x")],
                    None,
                    2,
                    SIZE
                )
                .await,
            Err(ProtoError::InvalidRequest(
                "A team is already running here. Use Add agents to the team.".into()
            ))
        );
        fixture.close().await;
    }

    #[tokio::test]
    async fn an_agy_member_gets_the_planned_team_brief_typed() {
        let fixture = Fixture::new(&[AgentClient::Claude, AgentClient::Agy]).await;
        let agents = vec![
            lead(),
            agent("scout", AgentClient::Agy, Place::Shared),
            agent("builder", AgentClient::Claude, Place::Shared),
        ];
        let reply = fixture
            .registry
            .team_start(
                fixture.workspace,
                "".into(),
                agents,
                Some("Ship it".into()),
                1,
                SIZE,
            )
            .await
            .unwrap();
        let (team, outcomes, _) = started(&reply);
        assert_eq!(errors(outcomes), [None; 3]);
        assert_eq!(team.unwrap().name, "Team");
        let scout = fixture
            .board()
            .await
            .participants
            .into_iter()
            .find(|p| p.name == "scout")
            .unwrap();
        let queued = fixture.registry.with_nudges(|nudges| {
            nudges
                .queued_brief(fixture.workspace, "scout")
                .map(|(pane, text)| (pane, text.to_owned()))
        });
        let (pane, text) = queued.expect("the team brief waits to be typed");
        assert_eq!(pane, scout.pane);
        // The planned roster, not the board at join time: builder joined after scout.
        assert!(text.contains("You are scout on"), "{text}");
        assert!(text.contains("builder (Claude)"), "{text}");
        assert!(text.contains("Goal: \"Ship it\"."), "{text}");
        // Claude members get theirs on the command line, so nothing waits for them.
        assert!(
            fixture
                .registry
                .with_nudges(|n| n.queued_brief(fixture.workspace, "builder").is_none())
        );
        fixture.close().await;
    }

    #[tokio::test]
    async fn a_failed_agent_leaves_no_worktree_branch_or_terminal_and_the_rest_start() {
        let fixture = Fixture::new(&[AgentClient::Claude]).await;
        let agents = vec![
            agent("builder-1", AgentClient::Claude, Place::Shared),
            agent("reviewer", AgentClient::Codex, Place::Worktree),
            agent("builder-2", AgentClient::Claude, Place::Worktree),
        ];
        let reply = fixture
            .registry
            .team_start(fixture.workspace, "Crew".into(), agents, None, 2, SIZE)
            .await
            .unwrap();
        let (team, outcomes, _) = started(&reply);
        let error = outcomes[1].error.as_deref().expect("the reviewer failed");
        assert!(
            error.contains("reviewer") && error.contains("codex"),
            "{error}"
        );
        assert_eq!(outcomes[0].error, None);
        assert_eq!(outcomes[2].error, None);
        assert_eq!(team.unwrap().members, ["builder-1", "builder-2"]);
        assert_eq!(fixture.agent_panes().await.len(), 2);
        let board = fixture.board().await;
        let names: Vec<_> = board.participants.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["builder-1", "builder-2"]);
        assert!(!fixture.worktree_list().contains("team-reviewer"));
        assert!(!fixture.team_branches().contains("team/reviewer"));
        assert!(fixture.team_branches().contains("team/builder-2"));
        let records = fixture.registry.team_store.worktrees(&fixture.checkout);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].agent, "builder-2");

        // A name taken between deriving it and joining: the pane and worktree go again.
        let panes = fixture.agent_panes().await;
        let reply = fixture
            .registry
            .agents_start(
                fixture.workspace,
                vec![agent("builder-1", AgentClient::Claude, Place::Worktree)],
                SIZE,
            )
            .await
            .unwrap();
        let (_, outcomes, _) = started(&reply);
        let error = outcomes[0].error.as_deref().expect("the join failed");
        assert!(error.contains("builder-1"), "{error}");
        assert_eq!(fixture.agent_panes().await, panes);
        assert!(!fixture.worktree_list().contains("team-builder-1"));
        assert!(!fixture.team_branches().contains("team/builder-1"));
        assert_eq!(
            fixture
                .registry
                .team_store
                .worktrees(&fixture.checkout)
                .len(),
            1
        );
        fixture.close().await;
    }

    #[tokio::test]
    async fn retry_failed_and_add_agents_join_the_running_team() {
        let fixture = Fixture::new(&[AgentClient::Claude]).await;
        let reviewer = agent("reviewer", AgentClient::Codex, Place::Shared);
        let reply = fixture
            .registry
            .team_start(
                fixture.workspace,
                "Crew".into(),
                vec![lead(), reviewer.clone()],
                None,
                2,
                SIZE,
            )
            .await
            .unwrap();
        assert!(started(&reply).1[1].error.is_some());
        fixture.install(AgentClient::Codex);
        // Retry failed.
        let reply = fixture
            .registry
            .agents_start(fixture.workspace, vec![reviewer], SIZE)
            .await
            .unwrap();
        let (team, outcomes, _) = started(&reply);
        assert_eq!(errors(outcomes), [None]);
        assert_eq!(team.unwrap().members, ["lead", "reviewer"]);
        // Add agents to the team: not counted against the allowance.
        let reply = fixture
            .registry
            .agents_start(
                fixture.workspace,
                vec![agent("docs", AgentClient::Claude, Place::Shared)],
                SIZE,
            )
            .await
            .unwrap();
        let team = started(&reply).0.unwrap();
        assert_eq!(team.members, ["lead", "reviewer", "docs"]);
        assert_eq!(team.extra_used, 0);
        // The new agent's brief names the board as it stands.
        let (_, args) = fixture.launched("docs").await;
        let brief = args.last().unwrap();
        assert!(brief.contains("Lead: lead (Claude · opus)."), "{brief}");
        assert!(brief.contains("reviewer (Codex)"), "{brief}");
        assert_eq!(
            fixture.board().await.team.unwrap().members,
            ["lead", "reviewer", "docs"]
        );
        fixture.close().await;

        // Add an agent without a team: no team, no membership.
        let fixture = Fixture::new(&[AgentClient::Claude]).await;
        let reply = fixture
            .registry
            .agents_start(
                fixture.workspace,
                vec![agent("solo", AgentClient::Claude, Place::Shared)],
                SIZE,
            )
            .await
            .unwrap();
        let (team, outcomes, _) = started(&reply);
        assert_eq!((team, errors(outcomes)), (None, vec![None]));
        let board = fixture.board().await;
        assert_eq!(board.team, None);
        assert_eq!(board.participants.len(), 1);
        fixture.close().await;
    }

    async fn request(fixture: &Fixture, role: &str, client: &str) -> Uuid {
        fixture
            .registry
            .agent_bus(
                fixture.workspace,
                Request::RequestAgent {
                    from: "lead".into(),
                    role: role.into(),
                    client: client.into(),
                    model: None,
                    reason: "More hands.".into(),
                },
            )
            .await
            .unwrap();
        fixture.board().await.agent_requests.last().unwrap().id
    }

    #[tokio::test]
    async fn a_failed_start_from_a_request_keeps_the_request_and_its_slot() {
        let fixture = Fixture::new(&[AgentClient::Claude, AgentClient::Codex]).await;
        fixture.uninstall(AgentClient::Codex);
        fixture
            .registry
            .team_start(
                fixture.workspace,
                "Crew".into(),
                vec![lead()],
                None,
                2,
                SIZE,
            )
            .await
            .unwrap();
        let first = request(&fixture, "Docs", "codex").await;
        let second = request(&fixture, "Tests", "claude").await;
        let reply = fixture
            .registry
            .agent_request_start(fixture.workspace, first, None, SIZE)
            .await
            .unwrap();
        let (_, outcomes, _) = started(&reply);
        assert!(outcomes[0].error.is_some());
        assert_eq!(outcomes[0].spec.name, "docs");
        let board = fixture.board().await;
        let waiting: Vec<_> = board.agent_requests.iter().map(|r| r.id).collect();
        assert_eq!(waiting, [first, second]);
        assert_eq!(board.team.unwrap().extra_used, 0);

        fixture.install(AgentClient::Codex);
        let reply = fixture
            .registry
            .agent_request_start(fixture.workspace, first, None, SIZE)
            .await
            .unwrap();
        let (team, outcomes, _) = started(&reply);
        assert_eq!(errors(outcomes), [None]);
        assert_eq!(outcomes[0].spec.client, AgentClient::Codex);
        let team = team.unwrap();
        assert_eq!(
            (team.members.as_slice(), team.extra_used),
            (&["lead".to_owned(), "docs".to_owned()][..], 1)
        );
        let board = fixture.board().await;
        assert_eq!(
            board
                .agent_requests
                .iter()
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            [second]
        );
        let docs = board
            .participants
            .iter()
            .find(|p| p.name == "docs")
            .unwrap();
        assert_eq!(docs.role.as_deref(), Some("Docs"));

        assert_eq!(
            fixture
                .registry
                .agent_request_decline(fixture.workspace, second, Some("Not now.".into()))
                .await,
            Ok(Reply::Declined)
        );
        assert!(fixture.board().await.agent_requests.is_empty());
        fixture.close().await;
    }

    #[tokio::test]
    async fn stop_team_during_a_start_waits_and_closes_every_agent_that_started() {
        let fixture = Fixture::new(&[AgentClient::Claude]).await;
        let agents = vec![
            agent("builder-1", AgentClient::Claude, Place::Shared),
            agent("builder-2", AgentClient::Claude, Place::Worktree),
            agent("builder-3", AgentClient::Claude, Place::Worktree),
        ];
        let registry = Arc::clone(&fixture.registry);
        let workspace = fixture.workspace;
        let start = tokio::spawn(async move {
            registry
                .team_start(workspace, "Crew".into(), agents, None, 2, SIZE)
                .await
        });
        // Click Stop once the start holds the team lock and before it finishes.
        let deadline = Instant::now() + Duration::from_secs(10);
        while fixture.registry.team_lock_free(workspace) {
            assert!(Instant::now() < deadline, "the start never began");
            tokio::task::yield_now().await;
        }
        assert!(!start.is_finished());
        let registry = Arc::clone(&fixture.registry);
        let stop = tokio::spawn(async move { registry.team_stop(workspace).await });
        let started_reply = start.await.unwrap().unwrap();
        assert_eq!(errors(started(&started_reply).1), [None; 3]);
        let Reply::Stopped { outcomes } = stop.await.unwrap().unwrap() else {
            panic!("expected a stop reply");
        };
        let stopped: Vec<_> = outcomes
            .iter()
            .map(|o| (o.name.as_str(), o.kept_on_board.clone()))
            .collect();
        assert_eq!(
            stopped,
            [
                ("builder-1", None),
                ("builder-2", None),
                ("builder-3", None)
            ]
        );
        assert!(fixture.agent_panes().await.is_empty());
        let board = fixture.board().await;
        assert!(board.participants.is_empty());
        assert_eq!(board.team, None);
        // Worktrees are kept.
        assert_eq!(
            fixture
                .registry
                .team_store
                .worktrees(&fixture.checkout)
                .len(),
            2
        );
        assert!(fixture.team_branches().contains("team/builder-3"));
        fixture.close().await;
    }

    #[tokio::test]
    async fn stop_team_keeps_plan_members_on_the_board_and_says_why() {
        let fixture = Fixture::new(&[AgentClient::Claude]).await;
        fixture
            .registry
            .team_start(
                fixture.workspace,
                "Crew".into(),
                vec![lead(), agent("builder", AgentClient::Claude, Place::Shared)],
                None,
                2,
                SIZE,
            )
            .await
            .unwrap();
        fixture
            .registry
            .agent_plan(
                fixture.workspace,
                Some((
                    Command::Create {
                        plan_id: Uuid::new_v4(),
                        goal: "Ship it".into(),
                        lead: "lead".into(),
                        team: Vec::new(),
                    },
                    ActionOrigin::HumanAuthenticated,
                )),
            )
            .await
            .unwrap();
        let Reply::Stopped { outcomes } =
            fixture.registry.team_stop(fixture.workspace).await.unwrap()
        else {
            panic!("expected a stop reply");
        };
        assert_eq!(outcomes[0].name, "lead");
        let reason = outcomes[0]
            .kept_on_board
            .as_deref()
            .expect("the lead stays");
        assert!(reason.contains("plan"), "{reason}");
        assert_eq!(outcomes[1].name, "builder");
        assert_eq!(outcomes[1].kept_on_board, None);
        assert!(fixture.agent_panes().await.is_empty());
        let board = fixture.board().await;
        assert_eq!(board.team, None);
        let names: Vec<_> = board
            .participants
            .iter()
            .map(|p| (p.name.as_str(), p.online))
            .collect();
        assert_eq!(names, [("lead", false)]);
        assert_eq!(
            fixture.registry.team_stop(fixture.workspace).await,
            Err(ProtoError::InvalidRequest(
                "No team is running here.".into()
            ))
        );
        fixture.close().await;
    }
}
