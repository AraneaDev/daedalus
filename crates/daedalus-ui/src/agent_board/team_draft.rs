//! The Start dialog's team draft: the shape, its role rows, the names the agents get, and
//! what the last start did. A leaf module like `model`: it knows nothing of `AppState`.

use super::editor::Editor;
use super::model::ComposeCursor;
use daedalus_proto::agent_bus::{self, Board};
use daedalus_proto::agent_team::{
    self, AgentClient, AgentOutcome, AgentSpec, Permissions, Place, RoleRow, TeamShape,
};
use std::collections::BTreeMap;
use uuid::Uuid;

/// What the Start dialog does. `NewGoal` is today's goal draft; the others start agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftMode {
    NewGoal,
    Team,
    AddAgent,
    AddToTeam,
}

impl DraftMode {
    pub fn title(self) -> &'static str {
        match self {
            Self::NewGoal => agent_team::NEW_GOAL,
            Self::Team => agent_team::START_A_TEAM,
            Self::AddAgent => agent_team::ADD_AN_AGENT,
            Self::AddToTeam => agent_team::ADD_AGENTS_TO_THE_TEAM,
        }
    }

    /// Whether this mode starts a team rather than adding agents.
    pub fn starts_team(self) -> bool {
        self == Self::Team
    }
}

/// A role row's setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowField {
    Role,
    Client,
    Model,
    Count,
    Where,
    Permissions,
    Lead,
}

/// A text field of the team dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TeamField {
    Role(usize),
    Model(usize),
    Name(usize),
    Goal,
    ShapeName,
}

impl TeamField {
    pub fn label(self) -> &'static str {
        match self {
            Self::Role(_) => agent_team::FIELD_ROLE,
            Self::Model(_) => agent_team::FIELD_MODEL,
            Self::Name(_) => agent_team::FIELD_NAME,
            Self::Goal => agent_team::FIELD_GOAL,
            Self::ShapeName => agent_team::FIELD_SHAPE_NAME,
        }
    }
}

/// The dialog's open picker: the shape list, a row's choices, or the extra-agent count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TeamPicker {
    Shape,
    Row(usize, RowField),
    Extra,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamAction {
    Open(DraftMode),
    /// Opens Add an agent from an agent request, prefilled with what the lead asked for.
    OpenFromRequest(Uuid),
    Mode(DraftMode),
    Shape(String),
    /// Sets a row's field from its wire value: the client id, "shared" or "worktree",
    /// "client_default" or "auto_approve", a count, "true" or "false" for the lead, or text.
    SetRow(usize, RowField, String),
    AddRow,
    RemoveRow(usize),
    SetName(usize, String),
    SetGoal(String),
    SetExtra(u8),
    SaveShape(String),
    /// The first step of Delete shape: asks to confirm.
    DeleteShape(String),
    /// The second step: deletes the saved shape.
    ConfirmDeleteShape(String),
    /// Steps back from Delete shape without deleting.
    KeepShape,
    Submit,
    RetryFailed,
    Close,
    /// Asks before stopping the team (`true`), or keeps it (`false`).
    ConfirmStop(bool),
    Stop,
    /// Focuses a text field.
    Field(TeamField),
    /// Replaces a text field's value, as assistive technology sets it.
    SetText(TeamField, String),
    /// Opens or closes a picker.
    Picker(TeamPicker),
}

/// The shapes the daemon offers: its built-in ones, then the ones saved on it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamShapes {
    pub builtin: Vec<TeamShape>,
    pub saved: Vec<TeamShape>,
}

impl TeamShapes {
    /// The built-in shapes, for before the daemon has answered.
    pub fn builtin() -> Self {
        Self {
            builtin: agent_team::builtin_shapes(),
            saved: Vec::new(),
        }
    }

    pub fn all(&self) -> impl Iterator<Item = &TeamShape> {
        self.builtin.iter().chain(&self.saved)
    }

    pub fn find(&self, name: &str) -> Option<&TeamShape> {
        self.all().find(|shape| shape.name == name)
    }

    pub fn is_saved(&self, name: &str) -> bool {
        self.saved.iter().any(|shape| shape.name == name)
    }
}

/// The shape the dialog opens on the first time.
pub const FIRST_SHAPE: &str = "Lead + 2 builders";

/// What a start reported: the team it made, one outcome per agent, and its notes.
#[derive(Debug, Clone, PartialEq)]
pub struct StartResult {
    pub team: Option<agent_team::Team>,
    pub outcomes: Vec<AgentOutcome>,
    pub notes: Vec<String>,
}

#[derive(Debug)]
pub struct TeamDraft {
    pub mode: DraftMode,
    /// The mode the rows were set up for: a team's shape, or one added agent.
    pub rows_mode: DraftMode,
    pub shape: String,
    pub rows: Vec<RoleRow>,
    /// The agents' names, one per agent the rows make, in row order.
    pub names: Vec<String>,
    pub goal: String,
    pub extra_agents: u8,
    /// What the last start did, one outcome per agent.
    pub outcomes: Vec<AgentOutcome>,
    /// The agent request this draft answers, when it was opened from one.
    pub request: Option<Uuid>,
    /// The names the person typed, by row and by agent within the row. Only the others
    /// are derived again when the rows change.
    typed: BTreeMap<(usize, usize), String>,
    /// The saved shape whose Delete waits for its second step.
    pub confirm_delete: Option<String>,
    /// The members of the team the last start reported.
    pub members: Vec<String>,
    /// Lines the last start added: a goal that was not sent, a team that was not recorded.
    pub notes: Vec<String>,
    /// Why the dialog refused to send, or why the daemon refused.
    pub error: Option<String>,
    pub picker: Option<TeamPicker>,
    /// The name "Save as shape" saves under.
    pub shape_name: String,
    /// The caret in the focused text field, and which field that is.
    pub cursor: ComposeCursor,
    pub cursor_field: Option<TeamField>,
    /// The New goal draft, kept while a team mode shows.
    pub goal_editor: Option<Editor>,
}

fn row(role: &str) -> RoleRow {
    RoleRow {
        role: role.into(),
        client: AgentClient::Claude,
        model: None,
        count: 1,
        place: Place::Shared,
        permissions: Permissions::ClientDefault,
        orchestrator: false,
    }
}

impl TeamDraft {
    /// A draft in `mode`: a team starts from `shape`, an added agent from one Builder row.
    pub fn new(mode: DraftMode, shape: &TeamShape, taken: &dyn Fn(&str) -> bool) -> Self {
        let mut draft = Self {
            mode,
            rows_mode: mode,
            shape: shape.name.clone(),
            rows: Vec::new(),
            names: Vec::new(),
            goal: String::new(),
            extra_agents: agent_team::DEFAULT_EXTRA_AGENTS,
            outcomes: Vec::new(),
            request: None,
            typed: BTreeMap::new(),
            confirm_delete: None,
            members: Vec::new(),
            notes: Vec::new(),
            error: None,
            picker: None,
            shape_name: String::new(),
            cursor: ComposeCursor::default(),
            cursor_field: None,
            goal_editor: None,
        };
        draft.reset_rows(shape, taken);
        draft
    }

    /// Puts back the rows the mode starts with.
    pub fn reset_rows(&mut self, shape: &TeamShape, taken: &dyn Fn(&str) -> bool) {
        self.rows_mode = self.mode;
        // New rows are a new start: the last one's outcomes and typed names go.
        self.typed.clear();
        self.outcomes.clear();
        self.members.clear();
        self.notes.clear();
        self.error = None;
        self.confirm_delete = None;
        self.rows = if self.mode.starts_team() {
            self.shape = shape.name.clone();
            shape.rows.clone()
        } else {
            vec![row(agent_team::DEFAULT_ROLE)]
        };
        self.picker = None;
        self.refresh_names(taken);
    }

    /// Derives the names from the rows again, skipping the ones `taken` and the ones the
    /// person typed, which stay as typed.
    pub fn refresh_names(&mut self, taken: &dyn Fn(&str) -> bool) {
        let rows = &self.rows;
        self.typed.retain(|(row, agent), _| {
            rows.get(*row)
                .is_some_and(|r| *agent < usize::from(r.count))
        });
        let typed: Vec<String> = self
            .typed
            .values()
            .map(|name| name.trim().to_string())
            .collect();
        let derived = agent_team::derive_names(&self.rows, &|name| {
            taken(name) || typed.iter().any(|typed| typed == name)
        });
        self.names = self
            .slots()
            .zip(derived)
            .map(|(slot, agent)| self.typed.get(&slot).cloned().unwrap_or(agent.name))
            .collect();
    }

    /// Each agent's place: its row, and which of that row's agents it is.
    fn slots(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.rows
            .iter()
            .enumerate()
            .flat_map(|(row, r)| (0..usize::from(r.count)).map(move |agent| (row, agent)))
    }

    /// Keeps the name in field `index` as the person typed it.
    pub fn name_typed(&mut self, index: usize) {
        let slot = self.slots().nth(index);
        if let (Some(slot), Some(name)) = (slot, self.names.get(index).cloned()) {
            self.typed.insert(slot, name);
        }
    }

    /// Removes a row; the names typed in later rows move up with them.
    pub fn remove_row(&mut self, index: usize) {
        if index >= self.rows.len() || self.rows.len() < 2 {
            return;
        }
        self.rows.remove(index);
        self.typed = std::mem::take(&mut self.typed)
            .into_iter()
            .filter(|((row, _), _)| *row != index)
            .map(|((row, agent), name)| ((if row > index { row - 1 } else { row }, agent), name))
            .collect();
    }

    /// The agents a start sends: the rows' agents under the names in the dialog.
    pub fn agents(&self) -> Vec<AgentSpec> {
        let mut agents = agent_team::derive_names(&self.rows, &|_| false);
        for (agent, name) in agents.iter_mut().zip(&self.names) {
            agent.name = name.trim().to_string();
            agent.model = agent
                .model
                .take()
                .map(|model| model.trim().to_string())
                .filter(|model| !model.is_empty());
            agent.role = agent.role.trim().to_string();
        }
        if !self.mode.starts_team() {
            for agent in &mut agents {
                agent.orchestrator = false;
            }
        }
        agents
    }

    /// The footer: what starting does.
    pub fn summary(&self) -> String {
        agent_team::start_summary(&self.agents())
    }

    /// Why the name in field `index` cannot be used, while the person types it.
    pub fn name_error(&self, index: usize) -> Option<String> {
        let name = self.names.get(index)?.trim();
        agent_bus::is_reserved_name(name).then(|| agent_bus::reserved_name_error(name))
    }

    /// Whether `outcome`'s agent is running: it started cleanly, or it is in the team or on
    /// the board, on the pane the start reported, even though something went wrong (such as
    /// not becoming the lead). A participant of the same name on another pane is not it.
    pub fn started(&self, outcome: &AgentOutcome, board: Option<&Board>) -> bool {
        let name = &outcome.spec.name;
        outcome.error.is_none()
            || self.members.contains(name)
            || outcome.pane.is_some_and(|pane| {
                board.is_some_and(|board| {
                    board
                        .participants
                        .iter()
                        .any(|m| &m.name == name && m.pane == pane)
                })
            })
    }

    /// The agents whose start failed, for Retry failed.
    pub fn failed(&self, board: Option<&Board>) -> Vec<AgentSpec> {
        self.outcomes
            .iter()
            .filter(|outcome| !self.started(outcome, board))
            .map(|outcome| outcome.spec.clone())
            .collect()
    }

    /// Takes in a start's outcomes: a retry replaces the outcomes of the agents it retried.
    pub fn record_start(&mut self, result: StartResult) {
        let StartResult {
            team,
            outcomes,
            notes,
        } = result;
        if let Some(team) = team {
            self.members = team.members;
        }
        for outcome in outcomes {
            match self
                .outcomes
                .iter_mut()
                .find(|known| known.spec.name == outcome.spec.name)
            {
                Some(known) => *known = outcome,
                None => self.outcomes.push(outcome),
            }
        }
        self.notes = notes;
        self.error = None;
    }

    /// Sets a row's field from its wire value. Returns whether the rows changed.
    pub fn set_row(&mut self, index: usize, field: RowField, value: &str) -> bool {
        let Some(row) = self.rows.get_mut(index) else {
            return false;
        };
        match field {
            RowField::Role => row.role = value.to_string(),
            RowField::Model => {
                row.model = (!value.is_empty()).then(|| value.to_string());
            }
            RowField::Client => {
                let Some(client) = AgentClient::ALL
                    .into_iter()
                    .find(|client| client.id() == value)
                else {
                    return false;
                };
                if row.client != client {
                    row.model = None;
                }
                row.client = client;
            }
            RowField::Count => match value.parse::<u8>() {
                Ok(count) if (1..=agent_team::MAX_ROW_COUNT).contains(&count) => row.count = count,
                _ => return false,
            },
            RowField::Where => {
                row.place = match value {
                    "shared" => Place::Shared,
                    "worktree" => Place::Worktree,
                    _ => return false,
                }
            }
            RowField::Permissions => {
                row.permissions = match value {
                    "client_default" => Permissions::ClientDefault,
                    "auto_approve" => Permissions::AutoApprove,
                    _ => return false,
                }
            }
            RowField::Lead => {
                let lead = value == "true";
                // One row leads, and the lead is a single agent.
                for other in &mut self.rows {
                    other.orchestrator = false;
                }
                let row = &mut self.rows[index];
                row.orchestrator = lead;
                if lead {
                    row.count = 1;
                }
            }
        }
        if field != RowField::Lead && self.rows[index].orchestrator {
            self.rows[index].count = 1;
        }
        true
    }

    /// A text field's value.
    pub fn text(&self, field: TeamField) -> &str {
        match field {
            TeamField::Role(index) => self.rows.get(index).map_or("", |row| row.role.as_str()),
            TeamField::Model(index) => self
                .rows
                .get(index)
                .and_then(|row| row.model.as_deref())
                .unwrap_or(""),
            TeamField::Name(index) => self.names.get(index).map_or("", String::as_str),
            TeamField::Goal => &self.goal,
            TeamField::ShapeName => &self.shape_name,
        }
    }

    /// The shape the dialog's rows would save as.
    pub fn as_shape(&self, name: &str) -> TeamShape {
        let mut rows = self.rows.clone();
        for row in &mut rows {
            row.role = row.role.trim().to_string();
            row.model = row
                .model
                .take()
                .map(|model| model.trim().to_string())
                .filter(|model| !model.is_empty());
        }
        TeamShape {
            name: name.trim().to_string(),
            rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::PaneId;

    fn on_board(name: &str, pane: PaneId) -> Board {
        Board {
            participants: vec![
                serde_json::from_value(serde_json::json!({
                    "name": name, "pane": pane, "online": true,
                }))
                .unwrap(),
            ],
            ..Board::default()
        }
    }

    fn outcome(name: &str, error: Option<&str>, pane: Option<PaneId>) -> AgentOutcome {
        AgentOutcome {
            spec: AgentSpec {
                name: name.into(),
                role: "Docs".into(),
                client: AgentClient::Claude,
                model: None,
                place: Place::Shared,
                permissions: Permissions::ClientDefault,
                orchestrator: false,
            },
            error: error.map(str::to_owned),
            pane,
        }
    }

    #[test]
    fn a_same_named_participant_on_another_pane_is_not_the_started_agent() {
        let draft = TeamDraft::new(
            DraftMode::AddAgent,
            &agent_team::builtin_shapes()[0],
            &|_| false,
        );
        let earlier = PaneId::new();
        let board = on_board("docs", earlier);
        // docs was on the board before the start, which failed: the start did not run it.
        let failed = outcome("docs", Some("docs could not join the board"), None);
        assert!(!draft.started(&failed, Some(&board)));

        // An agent that started but did not become the lead runs on the pane it reported.
        let ours = PaneId::new();
        let not_lead = outcome("docs", Some("docs started but is not the lead"), Some(ours));
        assert!(draft.started(&not_lead, Some(&on_board("docs", ours))));
        assert!(!draft.started(&not_lead, Some(&board)));
    }
}
