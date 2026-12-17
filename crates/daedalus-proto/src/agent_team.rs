//! Agent teams: the shapes a person starts, the requests agents raise for more
//! help, the worktrees a team leaves behind, and the copy that describes them.

use crate::agent_bus::agent_client_label;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

/// Branch prefix of a team member's worktree: `team/<name>`.
pub const BRANCH_PREFIX: &str = "team/";
/// The most extra agents a team may request on top of its starting roster.
pub const MAX_EXTRA_AGENTS: u8 = 4;
/// How many extra agents a new team may request unless the person says otherwise.
pub const DEFAULT_EXTRA_AGENTS: u8 = 2;

const MAX_ROLE_CHARS: usize = 32;
const MAX_MODEL_CHARS: usize = 64;
/// The refusal for a model name outside the plain token rule.
pub const MODEL_RULE: &str = "A model name may only use letters, digits and . _ - : / @ + [ ], and cannot start with a dash.";
const MAX_NAME_CHARS: usize = 64;
/// The most agents one role row starts.
pub const MAX_ROW_COUNT: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentClient {
    Claude,
    Codex,
    Agy,
}

impl AgentClient {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Agy];

    /// The wire id, which equals the launch preset name.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
        }
    }

    pub fn label(self) -> &'static str {
        agent_client_label(self.id())
    }

    /// Model names worth offering in a free-text field.
    pub const fn model_suggestions(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &["opus", "sonnet", "haiku", "fable"],
            Self::Codex => &["gpt-6.2-sol"],
            Self::Agy => &["gemini-4-neon-high", "gemini-4-neon-medium"],
        }
    }
}

/// Where an agent works.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// The workspace's own checkout.
    #[default]
    Shared,
    /// A git worktree on its own `team/<name>` branch.
    Worktree,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permissions {
    #[default]
    ClientDefault,
    AutoApprove,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleRow {
    pub role: String,
    pub client: AgentClient,
    #[serde(default)]
    pub model: Option<String>,
    pub count: u8,
    #[serde(default)]
    pub place: Place,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub orchestrator: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamShape {
    pub name: String,
    pub rows: Vec<RoleRow>,
}

/// One agent to start, with its final name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSpec {
    pub name: String,
    pub role: String,
    pub client: AgentClient,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub place: Place,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub orchestrator: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Team {
    pub id: Uuid,
    pub name: String,
    pub members: Vec<String>,
    pub extra_agents: u8,
    pub extra_used: u8,
    pub started_at_ms: u64,
}

/// A request from an agent for the person to start another agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRequest {
    pub id: Uuid,
    pub from: String,
    pub role: String,
    pub client: AgentClient,
    #[serde(default)]
    pub model: Option<String>,
    pub reason: String,
    pub requested_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedWorktree {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration_id: Option<Uuid>,
    pub created_at_ms: u64,
    pub path: PathBuf,
    pub branch: String,
    pub base_branch: String,
    pub agent: String,
    /// A manual removal may close only this terminal when supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pane: Option<crate::PaneId>,
}

impl From<&WorktreeStatus> for ReviewedWorktree {
    fn from(status: &WorktreeStatus) -> Self {
        Self {
            registration_id: status.registration_id,
            created_at_ms: status.created_at_ms,
            path: status.path.clone(),
            branch: status.branch.clone(),
            base_branch: status.base_branch.clone(),
            agent: status.agent.clone(),
            agent_pane: status.agent_pane,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration_id: Option<Uuid>,
    /// Distinguishes a new registration at a previously reviewed path.
    #[serde(default)]
    pub created_at_ms: u64,
    pub path: PathBuf,
    pub branch: String,
    pub base_branch: String,
    pub agent: String,
    pub agent_on_board: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pane: Option<crate::PaneId>,
    pub uncommitted: u32,
    /// Every changed path, uncapped, so a removal can compare the full set.
    pub changes: Vec<String>,
    pub ahead: u32,
    pub merged: bool,
    /// Why git could not read this worktree. The counts are then zero and mean nothing.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentOutcome {
    pub spec: AgentSpec,
    #[serde(default)]
    pub error: Option<String>,
    /// The terminal the agent runs in, when it started and was kept. A participant of the
    /// same name on another pane is someone else.
    #[serde(default)]
    pub pane: Option<crate::PaneId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopOutcome {
    pub name: String,
    #[serde(default)]
    pub kept_on_board: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptWorktree {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Started {
        team: Option<Team>,
        outcomes: Vec<AgentOutcome>,
        /// Why the lead did not get the goal. Only set when a goal was given.
        goal_error: Option<String>,
        /// Why the agents that started are not a recorded team.
        #[serde(default)]
        team_error: Option<String>,
    },
    Stopped {
        outcomes: Vec<StopOutcome>,
    },
    Worktrees {
        worktrees: Vec<WorktreeStatus>,
    },
    Removed {
        removed: Vec<PathBuf>,
        kept: Vec<KeptWorktree>,
    },
    Shapes {
        builtin: Vec<TeamShape>,
        saved: Vec<TeamShape>,
    },
    Declined,
}

fn row(role: &str, client: AgentClient, count: u8, orchestrator: bool) -> RoleRow {
    RoleRow {
        role: role.into(),
        client,
        model: None,
        count,
        place: Place::Shared,
        permissions: Permissions::ClientDefault,
        orchestrator,
    }
}

/// The shapes every installation offers.
pub fn builtin_shapes() -> Vec<TeamShape> {
    let lead = || row("Lead", AgentClient::Claude, 1, true);
    vec![
        TeamShape {
            name: "Solo".into(),
            rows: vec![lead()],
        },
        TeamShape {
            name: "Lead + 2 builders".into(),
            rows: vec![lead(), row("Builder", AgentClient::Claude, 2, false)],
        },
        TeamShape {
            name: "Build + review".into(),
            rows: vec![
                lead(),
                row("Builder", AgentClient::Claude, 1, false),
                row("Reviewer", AgentClient::Codex, 1, false),
            ],
        },
    ]
}

fn check_role(role: &str) -> Result<(), String> {
    if role.is_empty() || role.chars().count() > MAX_ROLE_CHARS {
        return Err(format!("A role needs 1 to {MAX_ROLE_CHARS} characters."));
    }
    let plain = role
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'));
    if !plain || role.starts_with(' ') || role.ends_with(' ') {
        return Err(format!(
            "The role \"{role}\" may only use letters, digits, spaces, dots, dashes and underscores."
        ));
    }
    Ok(())
}

/// A model travels as one argv element, and on Windows a `.cmd` shim hands the command line
/// to `cmd.exe`, which reads it again. Only plain token characters pass, so no shell or client
/// option parser can read the name as anything but a name.
fn check_model(model: Option<&str>) -> Result<(), String> {
    let Some(model) = model else {
        return Ok(());
    };
    if model.chars().count() > MAX_MODEL_CHARS {
        return Err(format!(
            "A model name has at most {MAX_MODEL_CHARS} characters."
        ));
    }
    let plain = model
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-:/@+[]".contains(c));
    if !plain || model.starts_with('-') {
        return Err(MODEL_RULE.into());
    }
    Ok(())
}

/// Checks a shape's name, already trimmed: present, and no longer than an agent's name.
pub fn check_shape_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Give the shape a name.".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "A shape name has at most {MAX_NAME_CHARS} characters."
        ));
    }
    Ok(())
}

/// Checks the rows of a shape against the limits the daemon enforces.
pub fn validate_rows(rows: &[RoleRow]) -> Result<(), String> {
    if rows.is_empty() {
        return Err("Add at least one role.".into());
    }
    let mut leads = 0;
    for row in rows {
        check_role(&row.role)?;
        check_model(row.model.as_deref())?;
        if row.count == 0 || row.count > MAX_ROW_COUNT {
            return Err(format!(
                "The role \"{}\" needs 1 to {MAX_ROW_COUNT} agents.",
                row.role
            ));
        }
        if row.orchestrator {
            leads += 1;
            if row.count != 1 {
                return Err("The lead role is a single agent.".into());
            }
        }
    }
    if leads > 1 {
        return Err("Only one role can be the lead.".into());
    }
    Ok(())
}

fn valid_participant_name(name: &str) -> bool {
    (1..=MAX_NAME_CHARS).contains(&name.chars().count())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Whether `team/<name>` is a branch name git accepts.
fn valid_branch_name(name: &str) -> bool {
    !name.starts_with(['.', '-'])
        && !name.ends_with('.')
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("/.")
        && !name.contains(".lock/")
}

/// Refuses a request for more than `MAX_EXTRA_AGENTS` extra agents.
pub fn check_extra_agents(extra_agents: u8) -> Result<(), String> {
    if extra_agents > MAX_EXTRA_AGENTS {
        return Err(format!(
            "A team may request at most {MAX_EXTRA_AGENTS} extra agents."
        ));
    }
    Ok(())
}

/// Checks the agents a start would create.
pub fn validate_agents(
    agents: &[AgentSpec],
    extra_agents: u8,
    goal: Option<&str>,
) -> Result<(), String> {
    if agents.is_empty() {
        return Err("Add at least one agent.".into());
    }
    check_extra_agents(extra_agents)?;
    let mut leads = 0;
    for (index, agent) in agents.iter().enumerate() {
        if !valid_participant_name(&agent.name) {
            return Err(format!(
                "The name \"{}\" needs 1 to {MAX_NAME_CHARS} letters, digits, dots, dashes or underscores.",
                agent.name
            ));
        }
        if crate::agent_bus::is_reserved_name(&agent.name) {
            return Err(crate::agent_bus::reserved_name_error(&agent.name));
        }
        if agent.place == Place::Worktree && !valid_branch_name(&agent.name) {
            return Err(format!(
                "The name \"{}\" cannot be used as a worktree branch.",
                agent.name
            ));
        }
        if agents[..index].iter().any(|other| other.name == agent.name) {
            return Err(format!("The name \"{}\" is used twice.", agent.name));
        }
        check_role(&agent.role)?;
        check_model(agent.model.as_deref())?;
        if agent.orchestrator {
            leads += 1;
        }
    }
    if leads > 1 {
        return Err("Only one agent can be the lead.".into());
    }
    if goal.is_some_and(|goal| !goal.trim().is_empty()) && leads == 0 {
        return Err("A goal needs a lead. Mark one role as the lead.".into());
    }
    Ok(())
}

/// Turns rows into named agents. `taken` says whether a name is on the board
/// or `team/<name>` is held by a kept worktree. Reserved names are never given.
pub fn derive_names(rows: &[RoleRow], taken: &dyn Fn(&str) -> bool) -> Vec<AgentSpec> {
    let mut agents: Vec<AgentSpec> = Vec::new();
    for row in rows {
        let base = row.role.to_lowercase().replace(' ', "-");
        let free = |name: &str, agents: &[AgentSpec]| {
            !taken(name)
                && !crate::agent_bus::is_reserved_name(name)
                && !agents.iter().any(|agent| agent.name == name)
        };
        let mut made = 0;
        if row.count == 1 && free(&base, &agents) {
            agents.push(spec(row, base.clone()));
            continue;
        }
        let mut index = 1u32;
        while made < row.count {
            let name = format!("{base}-{index}");
            index += 1;
            if free(&name, &agents) {
                agents.push(spec(row, name));
                made += 1;
            }
        }
    }
    agents
}

fn spec(row: &RoleRow, name: String) -> AgentSpec {
    AgentSpec {
        name,
        role: row.role.clone(),
        client: row.client,
        model: row.model.clone(),
        place: row.place,
        permissions: row.permissions,
        orchestrator: row.orchestrator,
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// What starting these agents does, for the confirmation line.
pub fn start_summary(agents: &[AgentSpec]) -> String {
    let worktrees = agents
        .iter()
        .filter(|agent| agent.place == Place::Worktree)
        .count();
    let mut text = format!(
        "Opens {} in this workspace",
        plural(agents.len(), "agent terminal", "agent terminals")
    );
    match worktrees {
        0 => {}
        1 => text.push_str(", 1 in its own worktree"),
        count => text.push_str(&format!(", {count} in their own worktrees")),
    }
    text
}

/// The headline of a pending agent request. `position` counts the requests
/// ahead of this one in the queue.
pub fn request_title(request: &AgentRequest, team: &Team, position: usize) -> String {
    let client = request.client.label();
    let who = match &request.model {
        Some(model) => format!("{client} · {model}"),
        None => client.to_string(),
    };
    let number = usize::from(team.extra_used) + position + 1;
    format!(
        "{} wants another agent: {who} as {} ({number} of {} extra)",
        request.from, request.role, team.extra_agents
    )
}

/// One line about a team worktree.
pub fn worktree_detail(status: &WorktreeStatus) -> String {
    let agent = if status.agent_on_board {
        format!("{} (on the board)", status.agent)
    } else {
        status.agent.clone()
    };
    if let Some(error) = &status.error {
        return format!("{} · {agent} · {error}", status.branch);
    }
    let changes = match status.uncommitted {
        0 => "no uncommitted changes".to_string(),
        count => plural(count as usize, "uncommitted change", "uncommitted changes"),
    };
    format!(
        "{} · {agent} · {changes} · {} ahead of {}",
        status.branch,
        plural(status.ahead as usize, "commit", "commits"),
        status.base_branch
    )
}

// The team dialog's labels, identical in the native app and the browser.
pub const START_A_TEAM: &str = "Start a team";
pub const ADD_AGENTS_TO_THE_TEAM: &str = "Add agents to the team";
pub const ADD_AN_AGENT: &str = "Add an agent";
pub const STOP_TEAM: &str = "Stop team";
pub const STOP_TEAM_TITLE: &str = "Stop team?";
pub const NEW_GOAL: &str = "New goal";
pub const FIELD_SHAPE: &str = "Shape";
pub const FIELD_ROLE: &str = "Role";
pub const FIELD_CLIENT: &str = "Client";
pub const FIELD_MODEL: &str = "Model";
/// Opens the client's model names under the Model field.
pub const MODEL_SUGGESTIONS: &str = "Model suggestions";
pub const FIELD_COUNT: &str = "Count";
pub const FIELD_WHERE: &str = "Where";
pub const FIELD_PERMISSIONS: &str = "Permissions";
pub const FIELD_LEAD: &str = "Lead";
pub const FIELD_NAME: &str = "Name";
pub const FIELD_GOAL: &str = "Goal";
pub const FIELD_EXTRA_AGENTS: &str = "Extra agents the lead may request";
/// The name a shape is saved under.
pub const FIELD_SHAPE_NAME: &str = "Shape name";
pub const ADD_ROLE: &str = "Add role";
pub const REMOVE_ROLE: &str = "Remove role";
pub const SAVE_AS_SHAPE: &str = "Save as shape";
pub const DELETE_SHAPE: &str = "Delete shape";
pub const START: &str = "Start";
pub const RETRY_FAILED: &str = "Retry failed";
pub const CLOSE: &str = "Close";
pub const CANCEL: &str = "Cancel";
/// Shown when a team action never left the app, for example while disconnected.
pub const TEAM_ACTION_NOT_SENT: &str = "The team action could not be sent.";
/// The daemon answered a team action with something else.
pub const TEAM_ACTION_UNEXPECTED_REPLY: &str = "Unexpected agent team reply.";
/// A team action took longer than its budget; it may still have run.
pub const TEAM_ACTION_TIMED_OUT: &str =
    "The team action timed out. Refresh the board to see what changed.";
/// The app's own task for a team action ended without an answer.
pub const TEAM_ACTION_FAILED: &str = "The team action failed unexpectedly.";
/// The role a new row starts with when adding agents.
pub const DEFAULT_ROLE: &str = "Builder";

/// The second step of Delete shape: "Delete Review pair".
pub fn delete_shape_confirm(name: &str) -> String {
    format!("Delete {name}")
}

// A lead's request for another agent, answered on its Needs you row.
/// Opens Add an agent with what the lead asked for; Start there answers the request.
pub const CHANGE_REQUEST: &str = "Change…";
pub const DECLINE: &str = "Decline";
pub const START_IT: &str = "Start it";
/// The optional reason Decline sends the lead.
pub const DECLINE_REASON: &str = "Reason (optional)";

// The Worktrees section at the bottom of the Team column, and the close dialog.
pub const WORKTREES: &str = "Worktrees";
pub const COPY_PATH: &str = "Copy path";
pub const PATH_COPIED: &str = "Path copied.";
pub const REMOVE: &str = "Remove";
pub const REMOVE_ALL_CLEAN: &str = "Remove all clean";
pub const ALSO_DELETE_BRANCH: &str = "Also delete the branch";
/// The close dialog, while a team runs in the workspace.
pub const CLOSE_STOPS_TEAM: &str = "Stops the team and closes its terminals first.";

/// How many changed paths a removal names before it counts the rest.
const NAMED_CHANGES: usize = 5;

/// Clean: nothing uncommitted, no commits beyond the base, and git could read it. Whether
/// the agent is on the board does not matter here; Remove all clean also skips those.
pub fn is_clean(status: &WorktreeStatus) -> bool {
    status.uncommitted == 0 && status.ahead == 0 && status.error.is_none()
}

/// The section's heading, which opens and closes it: "Worktrees · 3".
pub fn worktrees_heading(count: usize) -> String {
    format!("{WORKTREES} · {count}")
}

/// A worktree's folder as the section shows it, with hidden characters taken out.
pub fn worktree_path(path: &std::path::Path) -> String {
    crate::board_copy::visible(&path.display().to_string())
}

/// The removal confirmation's title.
pub fn remove_worktree_title(agent: &str) -> String {
    format!("Remove the worktree for {agent}?")
}

/// What a removal loses: the changed paths, the first few by name. Empty without changes.
pub fn uncommitted_lost(changes: &[String]) -> String {
    if changes.is_empty() {
        return String::new();
    }
    let named: Vec<String> = changes
        .iter()
        .take(NAMED_CHANGES)
        .map(|path| crate::board_copy::visible(path))
        .collect();
    let mut paths = named.join(", ");
    if changes.len() > NAMED_CHANGES {
        paths.push_str(&format!(" and {} more", changes.len() - NAMED_CHANGES));
    }
    format!(
        "It has {}: {paths}. {} will be lost.",
        plural(changes.len(), "uncommitted change", "uncommitted changes"),
        if changes.len() == 1 { "It" } else { "They" }
    )
}

/// A removal whose agent is still on the board closes that agent's terminal first.
pub fn closes_agent_terminal(agent: &str) -> String {
    format!("{agent} is still on the board. Its terminal will be closed first.")
}

/// Asked before an unmerged branch is deleted with its worktree.
pub fn unmerged_branch(branch: &str, base: &str) -> String {
    format!("{branch} is not merged into {base}. Delete it anyway?")
}

/// Removing a worktree deletes the files git ignores in it too.
pub fn ignored_files_deleted(worktrees: usize) -> &'static str {
    if worktrees == 1 {
        "Ignored files in it are deleted too."
    } else {
        "Ignored files in them are deleted too."
    }
}

/// The close dialog's last line when a short window leaves no room for `count` more rows.
pub fn close_rows_hidden(count: usize) -> String {
    format!("{count} more not shown. Make the window taller to see them.")
}

/// The close dialog's checkbox, and the second step of Remove all clean.
pub fn remove_clean_worktrees(count: usize) -> String {
    format!(
        "Remove {}",
        plural(count, "clean worktree", "clean worktrees")
    )
}

/// The close dialog, for a worktree it keeps because of its uncommitted changes or its
/// commits beyond the base branch.
pub fn worktree_kept(agent: &str, uncommitted: u32, ahead: u32, base: &str) -> String {
    let changes = plural(
        uncommitted as usize,
        "uncommitted change",
        "uncommitted changes",
    );
    let commits = format!(
        "{} ahead of {base}",
        plural(ahead as usize, "commit", "commits")
    );
    match (uncommitted > 0, ahead > 0) {
        (true, true) => format!("{agent}'s worktree has {changes} and {commits}, and is kept."),
        (false, true) => format!("{agent}'s worktree has {commits} and is kept."),
        _ => format!("{agent}'s worktree has {changes} and is kept."),
    }
}

impl Place {
    pub const ALL: [Self; 2] = [Self::Shared, Self::Worktree];

    pub fn label(self) -> &'static str {
        match self {
            Self::Shared => "Shared checkout",
            Self::Worktree => "Own worktree",
        }
    }
}

impl Permissions {
    pub const ALL: [Self; 2] = [Self::ClientDefault, Self::AutoApprove];

    pub fn label(self) -> &'static str {
        match self {
            Self::ClientDefault => "Client default",
            Self::AutoApprove => "Auto-approve",
        }
    }
}

/// One agent's outcome after a start. `started` says whether it is running: on the board
/// or in the team. A started agent may still carry a reason, such as not becoming the lead.
pub fn outcome_line(outcome: &AgentOutcome, started: bool) -> String {
    let name = &outcome.spec.name;
    let state = if started { "Started" } else { "Failed" };
    match &outcome.error {
        Some(reason) => format!("{name} · {state} · {reason}"),
        None => format!("{name} · {state}"),
    }
}

/// Why the lead did not get the goal it was started with.
pub fn goal_not_sent(error: &str) -> String {
    format!("The goal was not sent · {error}")
}

/// The confirmation shown before a team is stopped.
pub fn stop_confirmation(team: &Team, plan_active: bool) -> String {
    let names = match team.members.as_slice() {
        [] => "no one".to_string(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    };
    let mut text = format!(
        "Closes the terminals of {names} and removes them from the board. Worktrees are kept."
    );
    if plan_active {
        text.push_str(
            " Agents on the active goal plan stay on the board, offline, until you cancel the plan.",
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::DefaultAgent;
    use crate::agent_bus::{Board, Event, EventKind};
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../scripts/tests/fixtures/agent-team-copy.json"
        ))
        .unwrap()
    }

    fn cases<T: DeserializeOwned>(fixture: &Value, section: &str, key: &str) -> Vec<(T, String)> {
        fixture[section]
            .as_array()
            .unwrap()
            .iter()
            .map(|case| {
                (
                    serde_json::from_value(case[key].clone()).unwrap(),
                    case["text"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn the_copy_fixture_matches() {
        let fixture = fixture();
        for (agents, text) in cases::<Vec<AgentSpec>>(&fixture, "start_summary", "agents") {
            assert_eq!(start_summary(&agents), text);
        }
        for case in fixture["request_title"].as_array().unwrap() {
            let request: AgentRequest = serde_json::from_value(case["request"].clone()).unwrap();
            let team: Team = serde_json::from_value(case["team"].clone()).unwrap();
            let position = case["position"].as_u64().unwrap() as usize;
            assert_eq!(
                request_title(&request, &team, position),
                case["text"].as_str().unwrap()
            );
        }
        for (status, text) in cases::<WorktreeStatus>(&fixture, "worktree_detail", "status") {
            assert_eq!(worktree_detail(&status), text);
        }
        for case in fixture["derive_names"].as_array().unwrap() {
            let rows: Vec<RoleRow> = serde_json::from_value(case["rows"].clone()).unwrap();
            let taken: Vec<String> = serde_json::from_value(case["taken"].clone()).unwrap();
            let names: Vec<String> = serde_json::from_value(case["names"].clone()).unwrap();
            let derived = derive_names(&rows, &|name| taken.iter().any(|t| t == name));
            assert_eq!(
                derived
                    .into_iter()
                    .map(|agent| agent.name)
                    .collect::<Vec<_>>(),
                names
            );
        }
    }

    #[test]
    fn the_dialog_copy_fixture_matches() {
        let fixture = fixture();
        let labels = &fixture["dialog_labels"];
        for (key, value) in [
            ("start_a_team", START_A_TEAM),
            ("add_agents_to_the_team", ADD_AGENTS_TO_THE_TEAM),
            ("add_an_agent", ADD_AN_AGENT),
            ("stop_team", STOP_TEAM),
            ("stop_team_title", STOP_TEAM_TITLE),
            ("new_goal", NEW_GOAL),
            ("shape", FIELD_SHAPE),
            ("role", FIELD_ROLE),
            ("client", FIELD_CLIENT),
            ("model", FIELD_MODEL),
            ("model_suggestions", MODEL_SUGGESTIONS),
            ("count", FIELD_COUNT),
            ("where", FIELD_WHERE),
            ("shared_checkout", Place::Shared.label()),
            ("own_worktree", Place::Worktree.label()),
            ("permissions", FIELD_PERMISSIONS),
            ("client_default", Permissions::ClientDefault.label()),
            ("auto_approve", Permissions::AutoApprove.label()),
            ("lead", FIELD_LEAD),
            ("name", FIELD_NAME),
            ("goal", FIELD_GOAL),
            ("extra_agents", FIELD_EXTRA_AGENTS),
            ("shape_name", FIELD_SHAPE_NAME),
            ("add_role", ADD_ROLE),
            ("remove_role", REMOVE_ROLE),
            ("save_as_shape", SAVE_AS_SHAPE),
            ("delete_shape", DELETE_SHAPE),
            ("start", START),
            ("retry_failed", RETRY_FAILED),
            ("close", CLOSE),
            ("cancel", CANCEL),
            ("not_sent", TEAM_ACTION_NOT_SENT),
            ("unexpected_reply", TEAM_ACTION_UNEXPECTED_REPLY),
            ("timed_out", TEAM_ACTION_TIMED_OUT),
            ("failed", TEAM_ACTION_FAILED),
            ("default_role", DEFAULT_ROLE),
        ] {
            assert_eq!(labels[key].as_str(), Some(value), "{key}");
        }
        assert_eq!(
            fixture["max_row_count"].as_u64(),
            Some(u64::from(MAX_ROW_COUNT))
        );
        assert_eq!(
            labels["delete_shape_confirm"].as_str(),
            Some(delete_shape_confirm("Review pair").as_str())
        );
        for case in fixture["outcome_line"].as_array().unwrap() {
            let outcome: AgentOutcome = serde_json::from_value(case["outcome"].clone()).unwrap();
            let started = case["started"].as_bool().unwrap();
            assert_eq!(
                outcome_line(&outcome, started),
                case["text"].as_str().unwrap()
            );
        }
        for case in fixture["goal_not_sent"].as_array().unwrap() {
            assert_eq!(
                goal_not_sent(case["error"].as_str().unwrap()),
                case["text"].as_str().unwrap()
            );
        }
    }

    /// The values the browser's team dialog mirrors: Stop team's confirmation, the
    /// reserved names, the clients and their model suggestions, the limits and the shapes.
    #[test]
    fn the_validation_fixture_matches() {
        let fixture = fixture();
        for case in fixture["validate_rows"].as_array().unwrap() {
            let rows: Vec<RoleRow> = serde_json::from_value(case["rows"].clone()).unwrap();
            let expected = case["error"].as_str().map(str::to_string);
            assert_eq!(validate_rows(&rows).err(), expected, "{case}");
        }
        for case in fixture["validate_agents"].as_array().unwrap() {
            let agents: Vec<AgentSpec> = serde_json::from_value(case["agents"].clone()).unwrap();
            let extra = u8::try_from(case["extra_agents"].as_u64().unwrap()).unwrap();
            let expected = case["error"].as_str().map(str::to_string);
            assert_eq!(
                validate_agents(&agents, extra, case["goal"].as_str()).err(),
                expected,
                "{case}"
            );
        }
    }

    #[test]
    fn the_team_dialog_values_fixture_matches() {
        let fixture = fixture();
        for case in fixture["stop_confirmation"].as_array().unwrap() {
            let team: Team = serde_json::from_value(case["team"].clone()).unwrap();
            let plan_active = case["plan_active"].as_bool().unwrap();
            assert_eq!(
                stop_confirmation(&team, plan_active),
                case["text"].as_str().unwrap()
            );
        }
        assert_eq!(
            fixture["reserved_names"],
            json!(crate::agent_bus::RESERVED_NAMES)
        );
        for case in fixture["reserved_name_error"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            assert!(crate::agent_bus::is_reserved_name(name), "{name}");
            assert_eq!(
                crate::agent_bus::reserved_name_error(name),
                case["text"].as_str().unwrap()
            );
        }
        for client in AgentClient::ALL {
            assert_eq!(
                fixture["client_labels"][client.id()].as_str(),
                Some(client.label())
            );
            assert_eq!(
                fixture["model_suggestions"][client.id()],
                json!(client.model_suggestions())
            );
        }
        assert_eq!(
            fixture["max_extra_agents"].as_u64(),
            Some(u64::from(MAX_EXTRA_AGENTS))
        );
        assert_eq!(
            fixture["default_extra_agents"].as_u64(),
            Some(u64::from(DEFAULT_EXTRA_AGENTS))
        );
        let shapes: Vec<TeamShape> =
            serde_json::from_value(fixture["builtin_shapes"].clone()).unwrap();
        assert_eq!(shapes, builtin_shapes());
    }

    #[test]
    fn the_request_and_worktree_copy_fixture_matches() {
        let fixture = fixture();
        let text = |case: &Value| case["text"].as_str().unwrap().to_string();
        let count = |case: &Value| case["count"].as_u64().unwrap() as usize;
        let labels = &fixture["request_labels"];
        for (key, value) in [
            ("change", CHANGE_REQUEST),
            ("decline", DECLINE),
            ("start_it", START_IT),
            ("decline_reason", DECLINE_REASON),
        ] {
            assert_eq!(labels[key].as_str(), Some(value), "{key}");
        }
        let labels = &fixture["worktree_labels"];
        for (key, value) in [
            ("worktrees", WORKTREES),
            ("copy_path", COPY_PATH),
            ("path_copied", PATH_COPIED),
            ("remove", REMOVE),
            ("remove_all_clean", REMOVE_ALL_CLEAN),
            ("also_delete_branch", ALSO_DELETE_BRANCH),
            ("close_stops_team", CLOSE_STOPS_TEAM),
        ] {
            assert_eq!(labels[key].as_str(), Some(value), "{key}");
        }
        for case in fixture["worktrees_heading"].as_array().unwrap() {
            assert_eq!(worktrees_heading(count(case)), text(case));
        }
        for case in fixture["is_clean"].as_array().unwrap() {
            let status: WorktreeStatus = serde_json::from_value(case["status"].clone()).unwrap();
            assert_eq!(
                is_clean(&status),
                case["clean"].as_bool().unwrap(),
                "{case}"
            );
        }
        for case in fixture["remove_worktree_title"].as_array().unwrap() {
            assert_eq!(
                remove_worktree_title(case["agent"].as_str().unwrap()),
                text(case)
            );
        }
        for case in fixture["uncommitted_lost"].as_array().unwrap() {
            let changes: Vec<String> = serde_json::from_value(case["changes"].clone()).unwrap();
            assert_eq!(uncommitted_lost(&changes), text(case));
        }
        for case in fixture["closes_agent_terminal"].as_array().unwrap() {
            assert_eq!(
                closes_agent_terminal(case["agent"].as_str().unwrap()),
                text(case)
            );
        }
        for case in fixture["unmerged_branch"].as_array().unwrap() {
            assert_eq!(
                unmerged_branch(
                    case["branch"].as_str().unwrap(),
                    case["base"].as_str().unwrap()
                ),
                text(case)
            );
        }
        for case in fixture["ignored_files_deleted"].as_array().unwrap() {
            assert_eq!(ignored_files_deleted(count(case)), text(case));
        }
        for case in fixture["close_rows_hidden"].as_array().unwrap() {
            assert_eq!(close_rows_hidden(count(case)), text(case));
        }
        for case in fixture["remove_clean_worktrees"].as_array().unwrap() {
            assert_eq!(remove_clean_worktrees(count(case)), text(case));
        }
        for case in fixture["worktree_kept"].as_array().unwrap() {
            assert_eq!(
                worktree_kept(
                    case["agent"].as_str().unwrap(),
                    case["uncommitted"].as_u64().unwrap() as u32,
                    case["ahead"].as_u64().unwrap() as u32,
                    case["base"].as_str().unwrap(),
                ),
                text(case)
            );
        }
        for case in fixture["worktree_path"].as_array().unwrap() {
            let path = std::path::Path::new(case["path"].as_str().unwrap());
            assert_eq!(worktree_path(path), text(case));
        }
    }

    fn row(role: &str, count: u8, orchestrator: bool) -> RoleRow {
        RoleRow {
            role: role.into(),
            client: AgentClient::Claude,
            model: None,
            count,
            place: Place::Shared,
            permissions: Permissions::ClientDefault,
            orchestrator,
        }
    }

    #[test]
    fn names_skip_taken_ones_and_held_branches() {
        let rows = [row("Lead", 1, true), row("Builder", 3, false)];
        let names = |taken: &[&str]| {
            derive_names(&rows, &|name| taken.contains(&name))
                .into_iter()
                .map(|agent| agent.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&["builder-2"]),
            ["lead", "builder-1", "builder-3", "builder-4"]
        );
        // Two rows with one role do not collide inside one call.
        let twice = derive_names(&[row("Docs", 1, false), row("Docs", 1, false)], &|_| false);
        assert_eq!(twice[0].name, "docs");
        assert_eq!(twice[1].name, "docs-1");
        let review = derive_names(&[row("Code Review", 1, false)], &|_| false);
        assert_eq!(review[0].name, "code-review");
    }

    fn agent(name: &str) -> AgentSpec {
        AgentSpec {
            name: name.into(),
            role: "Builder".into(),
            client: AgentClient::Claude,
            model: None,
            place: Place::Shared,
            permissions: Permissions::ClientDefault,
            orchestrator: false,
        }
    }

    #[test]
    fn rows_and_agents_are_validated_with_the_spec_limits() {
        assert!(validate_rows(&[row("Lead", 1, true), row("Builder", 8, false)]).is_ok());
        for bad in ["", &"x".repeat(33), "a/b"] {
            assert!(validate_rows(&[row(bad, 1, false)]).is_err(), "{bad}");
        }
        assert!(validate_rows(&[row("A", 0, false)]).is_err());
        assert!(validate_rows(&[row("A", 9, false)]).is_err());
        assert!(validate_rows(&[row("A", 1, true), row("B", 1, true)]).is_err());
        assert!(validate_rows(&[row("A", 2, true)]).is_err());
        let mut long_model = row("A", 1, false);
        long_model.model = Some("m".repeat(65));
        assert!(validate_rows(&[long_model]).is_err());

        let team = [agent("builder-1"), agent("builder-2")];
        assert!(validate_agents(&team, MAX_EXTRA_AGENTS, None).is_ok());
        assert!(validate_agents(&team, 5, None).is_err());
        assert!(validate_agents(&[agent("a"), agent("a")], 0, None).is_err());
        assert_eq!(
            validate_agents(&team, 0, Some("Ship it")).unwrap_err(),
            "A goal needs a lead. Mark one role as the lead."
        );
        let mut lead = agent("lead");
        lead.orchestrator = true;
        assert!(validate_agents(&[lead.clone()], 0, Some("Ship it")).is_ok());
        let mut second = agent("second");
        second.orchestrator = true;
        assert!(validate_agents(&[lead, second], 0, None).is_err());
        assert!(validate_agents(&[], 0, None).is_err());
        // A typed name that would read as the person or the team is refused before a launch.
        for name in ["person", "Team"] {
            assert_eq!(
                validate_agents(&[agent(name)], 0, None).unwrap_err(),
                format!("{name} is reserved. Choose another name.")
            );
        }
        assert!(validate_agents(&[agent("teammate")], 0, None).is_ok());
        // A worktree name has to be a branch name git accepts.
        let mut dotted = agent("a..b");
        assert!(validate_agents(&[dotted.clone()], 0, None).is_ok());
        dotted.place = Place::Worktree;
        assert!(validate_agents(&[dotted], 0, None).is_err());
    }

    #[test]
    fn a_model_name_is_a_plain_token_that_no_shell_reads_twice() {
        let with_model = |model: &str| {
            let mut row = row("Builder", 1, false);
            row.model = Some(model.into());
            let mut spec = agent("builder");
            spec.model = Some(model.into());
            (validate_rows(&[row]), validate_agents(&[spec], 0, None))
        };
        for good in [
            "opus",
            "gpt-6.2-sol",
            "gemini-4-neon-high",
            "claude-opus-5-5[1m]",
            "org/model:tag",
            "name@v1+fast",
        ] {
            let (rows, agents) = with_model(good);
            assert!(rows.is_ok() && agents.is_ok(), "{good}");
        }
        for bad in [
            "x&calc",
            "--approve-for-me",
            "-m",
            "gpt\nrm -rf",
            "gpt\x1b[2K",
            "gpt\rsonnet",
            "a\"b",
            "%PATH%",
            "a b",
            "a|b",
            "a^b",
            "a<b",
        ] {
            let (rows, agents) = with_model(bad);
            assert_eq!(rows.unwrap_err(), MODEL_RULE, "{bad:?}");
            assert_eq!(agents.unwrap_err(), MODEL_RULE, "{bad:?}");
        }
    }

    #[test]
    fn builtin_shapes_are_solo_lead_and_two_builders_and_build_and_review() {
        let shapes = builtin_shapes();
        let names: Vec<_> = shapes.iter().map(|shape| shape.name.as_str()).collect();
        assert_eq!(names, ["Solo", "Lead + 2 builders", "Build + review"]);
        for shape in &shapes {
            validate_rows(&shape.rows).unwrap();
            assert!(shape.rows[0].orchestrator && shape.rows[0].role == "Lead");
        }
        assert_eq!(shapes[1].rows[1].count, 2);
        assert_eq!(shapes[2].rows[2].client, AgentClient::Codex);
    }

    #[test]
    fn the_stop_confirmation_names_the_members() {
        let team = Team {
            id: Uuid::nil(),
            name: "t".into(),
            members: vec!["lead".into(), "builder-1".into(), "builder-2".into()],
            extra_agents: 2,
            extra_used: 0,
            started_at_ms: 1,
        };
        let base = "Closes the terminals of lead, builder-1 and builder-2 and removes them from the board. Worktrees are kept.";
        assert_eq!(stop_confirmation(&team, false), base);
        assert_eq!(
            stop_confirmation(&team, true),
            format!(
                "{base} Agents on the active goal plan stay on the board, offline, until you cancel the plan."
            )
        );
    }

    #[test]
    fn client_ids_match_the_default_agent_list() {
        let mut team: Vec<_> = AgentClient::ALL.iter().map(|c| c.id()).collect();
        let mut known: Vec<_> = DefaultAgent::ALL
            .iter()
            .filter(|agent| **agent != DefaultAgent::Shell)
            .map(|agent| agent.id())
            .collect();
        team.sort_unstable();
        known.sort_unstable();
        assert_eq!(team, known);
        assert_eq!(AgentClient::Codex.label(), "Codex");
        assert_eq!(
            AgentClient::Claude.model_suggestions(),
            ["opus", "sonnet", "haiku", "fable"]
        );
        assert_eq!(AgentClient::Codex.model_suggestions(), ["gpt-6.2-sol"]);
        assert_eq!(
            AgentClient::Agy.model_suggestions(),
            ["gemini-4-neon-high", "gemini-4-neon-medium"]
        );
    }

    #[test]
    fn a_board_with_a_team_and_requests_survives_msgpack_and_json() {
        let request = AgentRequest {
            id: Uuid::from_u128(7),
            from: "lead".into(),
            role: "docs".into(),
            client: AgentClient::Claude,
            model: Some("haiku".into()),
            reason: "Needs docs".into(),
            requested_at_ms: 9,
        };
        let board = Board {
            team: Some(Team {
                id: Uuid::from_u128(1),
                name: "Crew".into(),
                members: vec!["lead".into()],
                extra_agents: 2,
                extra_used: 1,
                started_at_ms: 5,
            }),
            agent_requests: vec![request.clone()],
            recent: vec![Event {
                sequence: 1,
                at_ms: 0,
                kind: EventKind::AgentRequested { request },
            }],
            ..Board::default()
        };
        let reply = crate::agent_bus::Reply::Board(board);
        let packed = rmp_serde::to_vec_named(&reply).unwrap();
        assert_eq!(
            rmp_serde::from_slice::<crate::agent_bus::Reply>(&packed).unwrap(),
            reply
        );
        let json = serde_json::to_value(&reply).unwrap();
        assert_eq!(
            serde_json::from_value::<crate::agent_bus::Reply>(json).unwrap(),
            reply
        );
        let started = Reply::Started {
            team: None,
            outcomes: vec![],
            goal_error: None,
            team_error: None,
        };
        let json = serde_json::to_value(&started).unwrap();
        assert_eq!(
            json!({"kind": "started", "team": null, "outcomes": [], "goal_error": null,
                "team_error": null}),
            json
        );
        assert_eq!(serde_json::from_value::<Reply>(json).unwrap(), started);
    }

    #[test]
    fn replies_and_the_board_match_the_published_schemas() {
        let schema = |id: &str| {
            crate::actions_v2::catalog()
                .into_iter()
                .find(|action| action.id == id)
                .unwrap()
                .output_schema
        };
        let wrap = |kind: &str, value: Value| {
            json!({"result": {"type": "rpc", "value": {kind: value}},
                "cursor": {"epoch": Uuid::nil(), "sequence": 1}})
        };
        let started = Reply::Started {
            team: None,
            outcomes: vec![AgentOutcome {
                spec: agent("lead"),
                error: Some("No terminal".into()),
                pane: None,
            }],
            goal_error: None,
            team_error: None,
        };
        let value = wrap("AgentTeam", serde_json::to_value(&started).unwrap());
        assert!(crate::actions_v2::reply_matches_schema(
            &schema("team.start"),
            &value
        ));
        let declined = wrap("AgentTeam", serde_json::to_value(Reply::Declined).unwrap());
        assert!(crate::actions_v2::reply_matches_schema(
            &schema("agent.request.start"),
            &declined
        ));
        let board = crate::agent_bus::Reply::Board(Board {
            team: Some(Team {
                id: Uuid::nil(),
                name: "Crew".into(),
                members: vec![],
                extra_agents: 2,
                extra_used: 0,
                started_at_ms: 1,
            }),
            ..Board::default()
        });
        let value = wrap("AgentBus", serde_json::to_value(&board).unwrap());
        assert!(crate::actions_v2::reply_matches_schema(
            &schema("agent.board"),
            &value
        ));
    }
}
