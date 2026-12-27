mod plans;
mod team;

pub(crate) use team::{TeamOp, TeamOpReply};

use super::brief::brief;
use super::{Feed, PaneAvailability};
use daedalus_proto::agent_bus::{
    ApprovalMode, Board, Event, EventKind, EventPage, PERSON, Participant, Reply, Request, TEAM,
    Task, agent_client_label, is_reserved_name, reserved_name_error,
};
use daedalus_proto::agent_team::{AgentRequest, Team};
use daedalus_proto::{PaneId, ProtoError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use uuid::Uuid;

const MAX_PARTICIPANTS: usize = 32;
const MAX_TASKS: usize = 64;
const RETAINED_EVENTS: usize = 512;
const PAGE_SIZE: usize = 64;
const PROFILE_TEXT_LIMIT: usize = 64;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct State {
    pub sequence: u64,
    participants: BTreeMap<String, PaneId>,
    orchestrator: Option<String>,
    #[serde(default)]
    approval_mode: ApprovalMode,
    #[serde(default)]
    proposals: VecDeque<Task>,
    tasks: VecDeque<Task>,
    events: VecDeque<Event>,
    #[serde(default)]
    plans: plans::Plans,
    #[serde(default)]
    profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    read_cursors: BTreeMap<String, u64>,
    /// The team running in this workspace, if the person started one.
    #[serde(default)]
    team: Option<Team>,
    /// Requests for more agents, waiting for the person.
    #[serde(default)]
    agent_requests: Vec<AgentRequest>,
    /// Pin the requester across reconnects. Older snapshots have no proof of identity.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    request_parents: BTreeMap<Uuid, PaneId>,
    /// Retained helper messages belong to one parent pane even after a reconnect.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    helper_recipients: BTreeMap<u64, PaneId>,
}

/// What a participant told the bus about itself, kept with its name.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Profile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nudges_off: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_approve: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl State {
    pub(super) fn require_approval_mode(&self, expected: ApprovalMode) -> Result<(), ProtoError> {
        if self.approval_mode != expected {
            return Err(invalid(
                "The approval policy changed. Review the draft and submit again.",
            ));
        }
        Ok(())
    }

    pub(super) fn read(
        &self,
        request: &Request,
        panes: &PaneAvailability,
    ) -> Result<Reply, ProtoError> {
        match request {
            Request::List => Ok(Reply::Members {
                orchestrator: self.orchestrator.clone(),
                participants: self.participants(panes),
            }),
            Request::Board => Ok(Reply::Board(Board {
                orchestrator: self.orchestrator.clone(),
                participants: self.participants(panes),
                mode: self.approval_mode,
                proposals: self.proposals.iter().cloned().collect(),
                tasks: self.tasks.iter().cloned().collect(),
                managed_busy: self
                    .participants
                    .keys()
                    .filter(|name| self.plans.occupies(name))
                    .cloned()
                    .collect(),
                team: self.team.clone(),
                agent_requests: self.agent_requests.clone(),
                recent: self
                    .events
                    .iter()
                    .skip(self.events.len().saturating_sub(PAGE_SIZE))
                    .cloned()
                    .collect(),
            })),
            Request::PeekInbox { pane } => {
                let name = self
                    .participants
                    .iter()
                    .find_map(|(name, id)| (id == pane).then_some(name))
                    .ok_or_else(|| invalid("This pane has left the board"))?;
                self.require_online(name, &panes.online)?;
                let after = self.read_cursors.get(name).copied().unwrap_or(0);
                Ok(Reply::Inbox {
                    tasks: Vec::new(),
                    messages: self.page(after, |event| self.addressed_to(event, name))?,
                    unread: None,
                })
            }
            Request::Inbox { name, after } => self.participant(name).and_then(|_| {
                Ok(Reply::Inbox {
                    tasks: self
                        .tasks
                        .iter()
                        .filter(|task| &task.to == name)
                        .cloned()
                        .collect(),
                    messages: self.page(*after, |event| self.addressed_to(event, name))?,
                    unread: None,
                })
            }),
            Request::Timeline { after } => self
                .page(*after, |_| true)
                .map(|page| Reply::Timeline { page }),
            _ => Err(ProtoError::Internal(
                "Agent bus write cannot be served as a query".into(),
            )),
        }
    }

    fn participants(&self, panes: &PaneAvailability) -> Vec<Participant> {
        self.participants
            .iter()
            .map(|(name, &pane)| Participant {
                name: name.clone(),
                pane,
                online: panes.online.contains(&pane),
                client: self
                    .profile(name)
                    .and_then(|profile| profile.client.clone()),
                model: self.profile(name).and_then(|profile| profile.model.clone()),
                nudges: !self.profile(name).is_some_and(|profile| profile.nudges_off),
                last_output_at: panes.last_output.get(&pane).copied(),
                agent_state: panes.states.get(&pane).copied(),
                last_line: panes.last_lines.get(&pane).cloned(),
                role: self.profile(name).and_then(|profile| profile.role.clone()),
                auto_approve: self
                    .profile(name)
                    .is_some_and(|profile| profile.auto_approve),
                branch: self
                    .profile(name)
                    .and_then(|profile| profile.branch.clone()),
            })
            .collect()
    }

    pub(super) fn completed_tasks(&self) -> impl Iterator<Item = (Uuid, u64)> + '_ {
        self.events.iter().filter_map(|event| match event.kind {
            EventKind::TaskFinished {
                task,
                outcome: daedalus_proto::agent_bus::Outcome::Completed,
                ..
            } => Some((task, event.sequence)),
            _ => None,
        })
    }

    pub(super) fn profile(&self, name: &str) -> Option<&Profile> {
        self.profiles.get(name)
    }

    /// Names of everyone who has joined, in name order.
    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.participants.keys().map(String::as_str)
    }

    /// The open plan's goal, if there is one.
    pub(super) fn goal(&self) -> Option<&str> {
        self.plans.goal()
    }

    /// The active plan's lead while a plan is open, otherwise the orchestrator.
    pub(super) fn lead(&self) -> Option<String> {
        self.plans
            .lead()
            .or(self.orchestrator.as_deref())
            .map(str::to_owned)
    }

    fn addressed_to(&self, event: &Event, name: &str) -> bool {
        if let Some(parent) = self.helper_recipients.get(&event.sequence)
            && self.participants.get(name) != Some(parent)
        {
            return false;
        }
        matches!(&event.kind, EventKind::Message { from, to, .. } if to == name || (to == TEAM && from != name))
    }

    /// Messages to `name` that arrived after its read cursor.
    pub(super) fn unread(&self, name: &str) -> Vec<&Event> {
        let cursor = self.read_cursors.get(name).copied().unwrap_or(0);
        self.events
            .iter()
            .filter(|event| event.sequence > cursor && self.addressed_to(event, name))
            .collect()
    }

    /// Participants saved before read cursors existed have read everything so far.
    pub(super) fn seed_read_cursors(&mut self) {
        let sequence = self.sequence;
        for name in self.participants.keys() {
            self.read_cursors.entry(name.clone()).or_insert(sequence);
        }
    }

    /// Only name-addressed events can trigger a nudge. A helper report stays on
    /// the board and in its parent's inbox, outside the name-based paste queue.
    pub(super) fn feed(&self, after: u64, panes: &PaneAvailability) -> Feed {
        let board = match self.read(&Request::Board, panes) {
            Ok(Reply::Board(board)) => board,
            _ => Board::default(),
        };
        Feed {
            events: self
                .events
                .iter()
                .filter(|event| {
                    event.sequence > after && !self.helper_recipients.contains_key(&event.sequence)
                })
                .cloned()
                .collect(),
            board,
            lead: self.lead(),
        }
    }

    /// Records a brief the daemon gave up typing, unless `name` left meanwhile.
    pub(super) fn brief_undelivered(
        &mut self,
        name: String,
        brief: String,
    ) -> Result<bool, ProtoError> {
        if !self.participants.contains_key(&name) {
            return Ok(false);
        }
        self.record(EventKind::BriefUndelivered { name, brief })?;
        Ok(true)
    }

    /// Whether profiles or read cursors differ from `before`. Neither records an event.
    pub(super) fn unrecorded_changes(&self, before: &State) -> bool {
        self.profiles != before.profiles || self.read_cursors != before.read_cursors
    }

    pub(super) fn write(
        &mut self,
        request: Request,
        panes: &PaneAvailability,
    ) -> Result<Reply, ProtoError> {
        let online = &panes.online;
        match request {
            Request::Join {
                name,
                pane,
                model,
                client,
                ..
            } => self.join(name, pane, model, client, panes),
            Request::Leave { name } => self.leave(name),
            Request::SelectOrchestrator { name } => {
                self.require_online(&name, online)?;
                if self.orchestrator.as_deref() == Some(&name) {
                    return Ok(self.updated());
                }
                self.orchestrator = Some(name.clone());
                self.record(EventKind::OrchestratorSelected { name })?;
                Ok(self.updated())
            }
            Request::SetApprovalMode { mode } => {
                if self.approval_mode != mode {
                    self.approval_mode = mode;
                    self.record(EventKind::ApprovalModeChanged { mode })?;
                }
                Ok(self.updated())
            }
            Request::Dispatch {
                from,
                to,
                goal,
                done_when,
                artifacts,
            } => {
                self.require_orchestrator(&from, online)?;
                self.require_online(&to, online)?;
                let task = Task {
                    id: Uuid::new_v4(),
                    from,
                    to,
                    goal,
                    done_when,
                    artifacts,
                    claimed: false,
                    // Stamped once: approval moves the task and keeps its age.
                    created_at_ms: now_ms(),
                    claimed_at_ms: None,
                };
                self.dispatch(task)
            }
            Request::Approve { task } => {
                if let Some(task) = self.tasks.iter().find(|candidate| candidate.id == task) {
                    return Ok(Reply::Dispatched { task: task.clone() });
                }
                let task = self.take_proposal(task)?;
                self.enqueue(task)
            }
            Request::Reject { task } => self.reject(task),
            Request::Claim { name } => {
                self.require_online(&name, online)?;
                self.claim(name)
            }
            Request::Finish {
                name,
                task,
                outcome,
                result,
            } => {
                self.require_online(&name, online)?;
                require_text("Task result", &result, 4096)?;
                let event = EventKind::TaskFinished {
                    name,
                    task,
                    outcome,
                    result,
                };
                self.finish(event)
            }
            Request::Cancel { from, task } => self.cancel(from, task, online),
            Request::Send { from, to, text } => {
                // Whether the sender may speak as the person is the server's check: the origin
                // is not known here.
                if from != PERSON {
                    self.require_online(&from, online)?;
                } else if to == PERSON {
                    return Err(invalid("The person cannot send a message to the person."));
                }
                if to != PERSON && to != TEAM {
                    self.participant(&to)?;
                }
                require_text("Message", &text, 4096)?;
                self.record(EventKind::Message { from, to, text })?;
                Ok(self.updated())
            }
            Request::SetNudges { name, enabled } => {
                self.participant(&name)?;
                self.profiles.entry(name).or_default().nudges_off = !enabled;
                Ok(self.updated())
            }
            Request::ReadInbox { name } => self.read_inbox(name),
            Request::RequestAgent {
                from,
                role,
                client,
                model,
                reason,
            } => self.request_agent(from, role, client, model, reason),
            Request::List
            | Request::Board
            | Request::PeekInbox { .. }
            | Request::Inbox { .. }
            | Request::Timeline { .. } => Err(ProtoError::Internal(
                "Agent bus query cannot change state".into(),
            )),
        }
    }

    fn join(
        &mut self,
        name: String,
        pane: PaneId,
        model: Option<String>,
        client: Option<String>,
        panes: &PaneAvailability,
    ) -> Result<Reply, ProtoError> {
        let model = profile_text("Model", model)?;
        let reported = profile_text("Client", client)?.map(|client| client.to_ascii_lowercase());
        if reported.as_deref().is_some_and(|client| !is_name(client)) {
            return Err(invalid(
                "Client names must use letters, digits, dots, underscores, or hyphens",
            ));
        }
        // A detected client always wins; a reported one only fills an empty detection.
        let client = panes.presets.get(&pane).cloned().or(reported);
        let name = if name.is_empty() {
            self.default_name(pane, client.as_deref())
        } else {
            name
        };
        if !is_name(&name) {
            return Err(invalid(
                "Participant names must use 1–64 letters, digits, dots, underscores, or hyphens",
            ));
        }
        if is_reserved_name(&name) {
            return Err(invalid(reserved_name_error(&name)));
        }
        if !panes.online.contains(&pane) {
            return Err(invalid("Choose an open agent pane in this workspace"));
        }
        let rejoin = self.participants.get(&name) == Some(&pane);
        if !rejoin {
            self.connect(&name, pane, &panes.online)?;
        }
        let profile = self.profiles.entry(name.clone()).or_default();
        profile.client = client.or(profile.client.take());
        profile.model = model.or(profile.model.take());
        Ok(Reply::Updated {
            sequence: self.sequence,
            brief: (!rejoin).then(|| brief(self, &name)),
            joined_as: Some(name),
        })
    }

    /// The name an unnamed join takes: the pane's current name, else its client's, made unique.
    fn default_name(&self, pane: PaneId, client: Option<&str>) -> String {
        if let Some((name, _)) = self.participants.iter().find(|(_, other)| **other == pane) {
            return name.clone();
        }
        let base = client
            .filter(|client| agent_client_label(client) != "Agent")
            .unwrap_or("agent");
        std::iter::once(base.to_owned())
            .chain((2..).map(|suffix| format!("{base}-{suffix}")))
            .find(|candidate| !self.participants.contains_key(candidate))
            .expect("an unused suffix exists")
    }

    fn connect(
        &mut self,
        name: &str,
        pane: PaneId,
        online: &HashSet<PaneId>,
    ) -> Result<(), ProtoError> {
        if let Some(previous) = self.participants.get(name) {
            if online.contains(previous) {
                return Err(invalid(
                    "This participant is already connected to an open pane",
                ));
            }
        } else if self.participants.len() >= MAX_PARTICIPANTS {
            return Err(invalid(
                "This workspace has reached its agent participant limit",
            ));
        }
        if self.participants.values().any(|&existing| existing == pane) {
            return Err(invalid("This pane has already joined under another name"));
        }
        if self.participants.insert(name.to_owned(), pane).is_none() {
            // Messages to an earlier participant of the same name are not news to this one.
            self.read_cursors.insert(name.to_owned(), self.sequence);
        }
        self.record(EventKind::Joined {
            name: name.to_owned(),
            pane,
        })
    }

    fn read_inbox(&mut self, name: String) -> Result<Reply, ProtoError> {
        self.participant(&name)?;
        let after = self.read_cursors.get(&name).copied().unwrap_or(0);
        let messages = self.page(after, |event| self.addressed_to(event, &name))?;
        self.read_cursors.insert(name.clone(), messages.cursor);
        Ok(Reply::Inbox {
            tasks: self
                .tasks
                .iter()
                .filter(|task| task.to == name)
                .cloned()
                .collect(),
            // Messages past one page stay unread for the next call.
            unread: Some(self.unread(&name).len() as u64),
            messages,
        })
    }

    pub(super) fn check_leave(&self, name: &str) -> Result<PaneId, ProtoError> {
        let pane = self.participant(name)?;
        if self.plans.uses_participant(name) {
            return Err(invalid(
                "Close the active plan before removing one of its participants",
            ));
        }
        if self
            .tasks
            .iter()
            .chain(&self.proposals)
            .any(|task| task.to == name)
        {
            return Err(invalid(
                "Finish or cancel this participant's tasks and proposals before removing them",
            ));
        }
        Ok(pane)
    }

    fn leave(&mut self, name: String) -> Result<Reply, ProtoError> {
        self.check_leave(&name)?;
        self.participants.remove(&name);
        self.profiles.remove(&name);
        self.read_cursors.remove(&name);
        self.forget_team_member(&name);
        if self.orchestrator.as_deref() == Some(&name) {
            self.orchestrator = None;
        }
        self.record(EventKind::ParticipantLeft { name })?;
        Ok(self.updated())
    }

    fn reject(&mut self, task: Uuid) -> Result<Reply, ProtoError> {
        if let Some(previous) = self.events.iter().find(
            |event| matches!(event.kind, EventKind::TaskRejected { task: id, .. } if id == task),
        ) {
            return Ok(Reply::Updated {
                sequence: previous.sequence,
                joined_as: None,
                brief: None,
            });
        }
        let proposal = self.take_proposal(task)?;
        self.record(EventKind::TaskRejected {
            task,
            to: proposal.to,
        })?;
        Ok(self.updated())
    }

    fn cancel(
        &mut self,
        from: String,
        task: Uuid,
        online: &HashSet<PaneId>,
    ) -> Result<Reply, ProtoError> {
        self.require_orchestrator(&from, online)?;
        let cancelled =
            take_task(&mut self.proposals, task).or_else(|| take_task(&mut self.tasks, task));
        let to = cancelled
            .ok_or_else(|| invalid("This workspace has no active task with that ID"))?
            .to;
        self.record(EventKind::TaskCancelled { by: from, task, to })?;
        Ok(self.updated())
    }

    fn dispatch(&mut self, task: Task) -> Result<Reply, ProtoError> {
        require_text("Task goal", &task.goal, 4096)?;
        require_text("Completion condition", &task.done_when, 2048)?;
        if task.artifacts.len() > 8 {
            return Err(invalid("A task can reference up to eight artifacts"));
        }
        for artifact in &task.artifacts {
            require_text("Artifact reference", artifact, 512)?;
        }
        if self.tasks.len() + self.proposals.len() >= MAX_TASKS {
            return Err(invalid("This workspace has reached its active task limit"));
        }
        if self.approval_mode == ApprovalMode::RequireApproval {
            self.proposals.push_back(task.clone());
            self.record(EventKind::TaskProposed { task: task.clone() })?;
            return Ok(Reply::Proposed { task });
        }
        self.enqueue(task)
    }

    fn take_proposal(&mut self, task: Uuid) -> Result<Task, ProtoError> {
        take_task(&mut self.proposals, task)
            .ok_or_else(|| invalid("This workspace has no pending task proposal with that ID"))
    }

    fn enqueue(&mut self, task: Task) -> Result<Reply, ProtoError> {
        self.tasks.push_back(task.clone());
        self.record(EventKind::TaskDispatched { task: task.clone() })?;
        Ok(Reply::Dispatched { task })
    }

    fn claim(&mut self, name: String) -> Result<Reply, ProtoError> {
        if self.plans.occupies(&name) {
            return Ok(Reply::Claimed { task: None });
        }
        if let Some(task) = self
            .tasks
            .iter()
            .find(|task| task.to == name && task.claimed)
        {
            return Ok(Reply::Claimed {
                task: Some(task.clone()),
            });
        }
        let Some(task) = self.tasks.iter_mut().find(|task| task.to == name) else {
            return Ok(Reply::Claimed { task: None });
        };
        task.claimed = true;
        task.claimed_at_ms = Some(now_ms());
        let task = task.clone();
        self.record(EventKind::TaskClaimed {
            name,
            task: task.id,
        })?;
        Ok(Reply::Claimed { task: Some(task) })
    }

    fn finish(&mut self, event: EventKind) -> Result<Reply, ProtoError> {
        let EventKind::TaskFinished { name, task, .. } = &event else {
            return Err(ProtoError::Internal("Expected a task result".into()));
        };
        if let Some(previous) = self.events.iter().find(|previous| previous.kind == event) {
            return Ok(Reply::Updated {
                sequence: previous.sequence,
                joined_as: None,
                brief: None,
            });
        }
        let index = self
            .tasks
            .iter()
            .position(|candidate| {
                candidate.id == *task && candidate.to == *name && candidate.claimed
            })
            .ok_or_else(|| invalid("This participant has not claimed that task"))?;
        self.tasks.remove(index);
        self.record(event)?;
        Ok(self.updated())
    }

    fn participant(&self, name: &str) -> Result<PaneId, ProtoError> {
        self.participants
            .get(name)
            .copied()
            .ok_or_else(|| invalid("That participant has not joined this workspace"))
    }

    fn require_online(&self, name: &str, online: &HashSet<PaneId>) -> Result<(), ProtoError> {
        if online.contains(&self.participant(name)?) {
            Ok(())
        } else {
            Err(invalid(
                "That participant has no open agent pane in this workspace",
            ))
        }
    }

    fn require_orchestrator(&self, name: &str, online: &HashSet<PaneId>) -> Result<(), ProtoError> {
        if self.orchestrator.as_deref() != Some(name) {
            return Err(invalid(
                "Only the selected orchestrator can dispatch or cancel tasks",
            ));
        }
        self.require_online(name, online)
    }

    fn updated(&self) -> Reply {
        Reply::Updated {
            sequence: self.sequence,
            joined_as: None,
            brief: None,
        }
    }

    fn record(&mut self, kind: EventKind) -> Result<(), ProtoError> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| ProtoError::Internal("Agent bus sequence exhausted".into()))?;
        if self.events.len() >= RETAINED_EVENTS
            && let Some(expired) = self.events.pop_front()
        {
            self.helper_recipients.remove(&expired.sequence);
        }
        self.events.push_back(Event {
            sequence: self.sequence,
            at_ms: now_ms(),
            kind,
        });
        Ok(())
    }

    fn page(&self, after: u64, include: impl Fn(&Event) -> bool) -> Result<EventPage, ProtoError> {
        if after > self.sequence {
            return Err(invalid("Timeline cursor is ahead of this workspace"));
        }
        let gap = self
            .events
            .front()
            .is_some_and(|event| after < event.sequence.saturating_sub(1));
        let mut matches = self
            .events
            .iter()
            .filter(|event| event.sequence > after && include(event));
        let events: Vec<_> = matches.by_ref().take(PAGE_SIZE).cloned().collect();
        let cursor = if matches.next().is_some() {
            events.last().map_or(after, |event| event.sequence)
        } else {
            self.sequence
        };
        Ok(EventPage {
            cursor,
            gap,
            events,
        })
    }
}

/// The wall clock in Unix milliseconds, taken inside a state write so it is saved with it.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

fn take_task(tasks: &mut VecDeque<Task>, id: Uuid) -> Option<Task> {
    let index = tasks.iter().position(|task| task.id == id)?;
    tasks.remove(index)
}

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

/// Trims a self-reported profile value; an empty value reports nothing.
fn profile_text(label: &str, text: Option<String>) -> Result<Option<String>, ProtoError> {
    let Some(text) = text.map(|text| text.trim().to_owned()) else {
        return Ok(None);
    };
    if text.chars().count() > PROFILE_TEXT_LIMIT || text.chars().any(char::is_control) {
        return Err(invalid(format!(
            "{label} must be at most {PROFILE_TEXT_LIMIT} characters, without control characters"
        )));
    }
    Ok(Some(text).filter(|text| !text.is_empty()))
}

fn require_text(label: &str, text: &str, limit: usize) -> Result<(), ProtoError> {
    if text.trim().is_empty() || text.len() > limit || text.contains('\0') {
        return Err(invalid(format!(
            "{label} must be nonempty and at most {limit} bytes"
        )));
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> ProtoError {
    ProtoError::InvalidRequest(message.into())
}
