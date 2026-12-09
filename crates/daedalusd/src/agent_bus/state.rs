mod plans;

use daedalus_proto::agent_bus::{
    ApprovalMode, Board, Event, EventKind, EventPage, Participant, Reply, Request, Task,
};
use daedalus_proto::{PaneId, ProtoError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use uuid::Uuid;

const MAX_PARTICIPANTS: usize = 32;
const MAX_TASKS: usize = 64;
const RETAINED_EVENTS: usize = 512;
const PAGE_SIZE: usize = 64;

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
        online: &HashSet<PaneId>,
    ) -> Result<Reply, ProtoError> {
        match request {
            Request::List => Ok(Reply::Members {
                orchestrator: self.orchestrator.clone(),
                participants: self.participants(online),
            }),
            Request::Board => Ok(Reply::Board(Board {
                orchestrator: self.orchestrator.clone(),
                participants: self.participants(online),
                mode: self.approval_mode,
                proposals: self.proposals.iter().cloned().collect(),
                tasks: self.tasks.iter().cloned().collect(),
                managed_busy: self
                    .participants
                    .keys()
                    .filter(|name| self.plans.occupies(name))
                    .cloned()
                    .collect(),
                recent: self
                    .events
                    .iter()
                    .skip(self.events.len().saturating_sub(PAGE_SIZE))
                    .cloned()
                    .collect(),
            })),
            Request::Inbox { name, after } => self.participant(name).and_then(|_| {
                Ok(Reply::Inbox {
                    tasks: self
                        .tasks
                        .iter()
                        .filter(|task| &task.to == name)
                        .cloned()
                        .collect(),
                    messages: self.page(
                        *after,
                        |kind| matches!(kind, EventKind::Message { to, .. } if to == name),
                    )?,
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

    fn participants(&self, online: &HashSet<PaneId>) -> Vec<Participant> {
        self.participants
            .iter()
            .map(|(name, &pane)| Participant {
                name: name.clone(),
                pane,
                online: online.contains(&pane),
                client: None,
                model: None,
                nudges: true,
                last_output_at: None,
            })
            .collect()
    }

    pub(super) fn write(
        &mut self,
        request: Request,
        online: &HashSet<PaneId>,
    ) -> Result<Reply, ProtoError> {
        match request {
            Request::Join { name, pane, .. } => self.join(name, pane, online),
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
                self.require_online(&from, online)?;
                self.participant(&to)?;
                require_text("Message", &text, 4096)?;
                self.record(EventKind::Message { from, to, text })?;
                Ok(self.updated())
            }
            Request::SetNudges { .. } | Request::ReadInbox { .. } => {
                Err(invalid("The daemon does not serve this request yet"))
            }
            Request::List | Request::Board | Request::Inbox { .. } | Request::Timeline { .. } => {
                Err(ProtoError::Internal(
                    "Agent bus query cannot change state".into(),
                ))
            }
        }
    }

    fn join(
        &mut self,
        name: String,
        pane: PaneId,
        online: &HashSet<PaneId>,
    ) -> Result<Reply, ProtoError> {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        {
            return Err(invalid(
                "Participant names must use 1–64 letters, digits, dots, underscores, or hyphens",
            ));
        }
        if !online.contains(&pane) {
            return Err(invalid("Choose an open agent pane in this workspace"));
        }
        if let Some(previous) = self.participants.get(&name) {
            if *previous == pane {
                return Ok(self.updated());
            }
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
        self.participants.insert(name.clone(), pane);
        self.record(EventKind::Joined { name, pane })?;
        Ok(self.updated())
    }

    fn leave(&mut self, name: String) -> Result<Reply, ProtoError> {
        self.participant(&name)?;
        if self.plans.uses_participant(&name) {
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
        self.participants.remove(&name);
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
        if self.events.len() >= RETAINED_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(Event {
            sequence: self.sequence,
            kind,
        });
        Ok(())
    }

    fn page(
        &self,
        after: u64,
        include: impl Fn(&EventKind) -> bool,
    ) -> Result<EventPage, ProtoError> {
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
            .filter(|event| event.sequence > after && include(&event.kind));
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

fn take_task(tasks: &mut VecDeque<Task>, id: Uuid) -> Option<Task> {
    let index = tasks.iter().position(|task| task.id == id)?;
    tasks.remove(index)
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
