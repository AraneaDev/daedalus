use daedalus_proto::PaneId;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Outcome, Request, Task};
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorKind {
    Join(PaneId),
    Reconnect(String),
    Rebind { name: String, pane: PaneId },
    Dispatch,
    Message,
    Finish { name: String, task: Uuid },
}

impl EditorKind {
    pub fn rebind(&self, pane: PaneId) -> Self {
        match self {
            Self::Reconnect(name) => Self::Rebind {
                name: name.clone(),
                pane,
            },
            _ => self.clone(),
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            Self::Join(_) => "Register participant",
            Self::Reconnect(_) | Self::Rebind { .. } => "Reconnect participant",
            Self::Dispatch => "Dispatch task",
            Self::Message => "Send message",
            Self::Finish { .. } => "Finish task",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    From,
    To,
    Goal,
    DoneWhen,
    Artifacts,
    Message,
    Result,
}

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Participant name",
            Self::From => "From",
            Self::To => "To",
            Self::Goal => "Goal",
            Self::DoneWhen => "Done when",
            Self::Artifacts => "Artifacts (comma-separated)",
            Self::Message => "Message",
            Self::Result => "Result",
        }
    }

    fn slot(self) -> usize {
        match self {
            Self::Name => 0,
            Self::From => 1,
            Self::To => 2,
            Self::Goal => 3,
            Self::DoneWhen => 4,
            Self::Artifacts => 5,
            Self::Message => 6,
            Self::Result => 7,
        }
    }
}

#[derive(Debug)]
pub struct Editor {
    pub session: Uuid,
    pub kind: EditorKind,
    values: [String; 8],
    pub outcome: Outcome,
    pub mode: ApprovalMode,
    pub brief: Option<Task>,
    pub context: Option<String>,
    original_artifacts: Option<Vec<String>>,
    select_all: bool,
    pub error: Option<String>,
}

impl Editor {
    pub fn new(kind: EditorKind, board: &Board) -> Self {
        let mut values = std::array::from_fn(|_| String::new());
        if matches!(kind, EditorKind::Dispatch | EditorKind::Message) {
            values[Field::From.slot()] = board
                .orchestrator
                .clone()
                .or_else(|| {
                    board
                        .participants
                        .iter()
                        .find(|member| member.online)
                        .map(|member| member.name.clone())
                })
                .unwrap_or_default();
            let from = &values[Field::From.slot()];
            values[Field::To.slot()] = board
                .participants
                .iter()
                .find(|member| {
                    &member.name != from && (kind == EditorKind::Message || member.online)
                })
                .map(|member| member.name.clone())
                .unwrap_or_default();
        }
        Self {
            session: Uuid::new_v4(),
            kind: kind.clone(),
            values,
            outcome: Outcome::Completed,
            mode: board.mode,
            brief: match &kind {
                EditorKind::Finish { task, .. } => super::task(board, *task).cloned(),
                _ => None,
            },
            context: None,
            original_artifacts: None,
            select_all: true,
            error: None,
        }
    }

    pub fn follow_up(board: &Board, task: Option<&Task>, context: Option<String>) -> Self {
        let mut editor = Self::new(EditorKind::Dispatch, board);
        editor.set_value(Field::To, String::new());
        if let Some(task) = task {
            editor.set_value(Field::Goal, task.goal.clone());
            editor.set_value(Field::DoneWhen, task.done_when.clone());
            editor.set_value(Field::Artifacts, task.artifacts.join(", "));
            editor.original_artifacts = Some(task.artifacts.clone());
        }
        editor.context = context;
        editor
    }

    pub fn refresh_policy(&mut self, board: &Board) -> Result<(), String> {
        if self.kind == EditorKind::Dispatch {
            let from = board.orchestrator.as_deref().unwrap_or_default();
            if self.mode != board.mode || self.value(Field::From) != from {
                self.mode = board.mode;
                self.values[Field::From.slot()] = from.to_owned();
                return Err("The orchestrator or approval policy changed. Review the draft and submit again.".into());
            }
        }
        Ok(())
    }

    pub fn fields(&self) -> &'static [Field] {
        use Field::*;
        match self.kind {
            EditorKind::Join(_) => &[Name],
            EditorKind::Reconnect(_) | EditorKind::Rebind { .. } => &[],
            EditorKind::Dispatch => &[To, Goal, DoneWhen, Artifacts],
            EditorKind::Message => &[From, To, Message],
            EditorKind::Finish { .. } => &[Result],
        }
    }

    pub fn value(&self, field: Field) -> &str {
        &self.values[field.slot()]
    }

    pub fn select_all(&mut self) {
        self.select_all = true;
    }

    pub fn set_value(&mut self, field: Field, text: String) {
        if self.fields().contains(&field) {
            if field == Field::Artifacts {
                self.original_artifacts = None;
            }
            self.values[field.slot()] = text;
            self.error = None;
            self.select_all = false;
        }
    }

    pub fn append(&mut self, field: Field, text: &str) {
        if self.fields().contains(&field) {
            if field == Field::Artifacts {
                self.original_artifacts = None;
            }
            if self.select_all {
                self.values[field.slot()].clear();
            }
            self.values[field.slot()].push_str(text);
            self.select_all = false;
            self.error = None;
        }
    }

    pub fn backspace(&mut self, field: Field) {
        if self.fields().contains(&field) {
            if field == Field::Artifacts {
                self.original_artifacts = None;
            }
            let value = &mut self.values[field.slot()];
            if self.select_all {
                value.clear();
            } else if let Some((index, _)) = value.grapheme_indices(true).next_back() {
                value.truncate(index);
            }
            self.select_all = false;
            self.error = None;
        }
    }

    pub fn request(&self) -> Result<Request, String> {
        let required = |field: Field| {
            let value = self.value(field).trim();
            if value.is_empty() {
                Err(format!("Enter {}.", field.label().to_lowercase()))
            } else {
                Ok(value.to_owned())
            }
        };
        let request = match &self.kind {
            EditorKind::Join(pane) => Request::Join {
                name: required(Field::Name)?,
                pane: *pane,
            },
            EditorKind::Reconnect(_) => return Err("Choose a replacement terminal.".into()),
            EditorKind::Rebind { name, pane } => Request::Join {
                name: name.clone(),
                pane: *pane,
            },
            EditorKind::Dispatch => Request::Dispatch {
                from: required(Field::From)?,
                to: required(Field::To)?,
                goal: required(Field::Goal)?,
                done_when: required(Field::DoneWhen)?,
                artifacts: self.original_artifacts.clone().unwrap_or_else(|| {
                    self.value(Field::Artifacts)
                        .split(',')
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned)
                        .collect()
                }),
            },
            EditorKind::Message => Request::Send {
                from: required(Field::From)?,
                to: required(Field::To)?,
                text: required(Field::Message)?,
            },
            EditorKind::Finish { name, task } => Request::Finish {
                name: name.clone(),
                task: *task,
                outcome: self.outcome,
                result: required(Field::Result)?,
            },
        };
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::agent_bus::Participant;

    #[test]
    fn dispatch_requires_a_goal_and_builds_the_reviewed_eligibility_fields() {
        let board = Board {
            orchestrator: Some("lead".into()),
            participants: vec![Participant {
                name: "maker".into(),
                pane: PaneId::new(),
                online: true,
            }],
            ..Default::default()
        };
        let mut editor = Editor::new(EditorKind::Dispatch, &board);
        assert!(editor.request().unwrap_err().contains("goal"));
        editor.set_value(Field::Goal, "Implement filters".into());
        editor.set_value(Field::DoneWhen, "Tests pass".into());
        editor.set_value(Field::Artifacts, "notes.md, patch.diff, ".into());
        assert_eq!(
            editor.request().unwrap(),
            Request::Dispatch {
                from: "lead".into(),
                to: "maker".into(),
                goal: "Implement filters".into(),
                done_when: "Tests pass".into(),
                artifacts: vec!["notes.md".into(), "patch.diff".into()],
            }
        );
    }
}
