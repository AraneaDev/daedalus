use crate::state::line_cursor::LineCursor;
use crate::text_edit::SearchMove;
use crate::text_edit::argument_line_ranges;
use daedalus_proto::PaneId;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Outcome, Participant, Request, Task};
use daedalus_proto::agent_plan::{self, Command};
use std::ops::Range;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorKind {
    Join(PaneId),
    Reconnect(String),
    Rebind {
        name: String,
        pane: PaneId,
    },
    Dispatch,
    Message,
    Finish {
        name: String,
        task: Uuid,
    },
    NewGoal,
    SendPlanBack {
        plan_id: Uuid,
        revision: u64,
    },
    CancelPlan {
        plan_id: Uuid,
        revision: u64,
    },
    RecoverPlan {
        plan_id: Uuid,
        task_id: String,
        attempt_id: Uuid,
        needs_confirmation: bool,
    },
    ConfirmPlanStopped(PaneId),
}

impl EditorKind {
    pub fn is_plan(&self) -> bool {
        matches!(
            self,
            Self::NewGoal
                | Self::SendPlanBack { .. }
                | Self::CancelPlan { .. }
                | Self::RecoverPlan { .. }
                | Self::ConfirmPlanStopped(_)
        )
    }

    pub fn rebind(&self, pane: PaneId) -> Self {
        match self {
            Self::Reconnect(name) => Self::Rebind {
                name: name.clone(),
                pane,
            },
            _ => self.clone(),
        }
    }

    pub fn has_participant_picker(&self, field: Field) -> bool {
        matches!(
            (self, field),
            (Self::Dispatch, Field::To) | (Self::Message, Field::From | Field::To)
        )
    }

    pub fn participants<'a>(
        &self,
        field: Field,
        board: &'a Board,
    ) -> impl Iterator<Item = &'a Participant> {
        board
            .participants
            .iter()
            .filter(move |member| match (self, field) {
                (Self::Dispatch, Field::To) | (Self::Message, Field::From) => member.online,
                (Self::Message, Field::To) => true,
                _ => false,
            })
    }

    pub fn title(&self) -> &'static str {
        match self {
            Self::Join(_) => daedalus_proto::board_copy::ADD_AN_OPEN_TERMINAL,
            Self::Reconnect(_) | Self::Rebind { .. } => "Reconnect participant",
            Self::Dispatch => "Dispatch task",
            Self::Message => "Send a message",
            Self::Finish { .. } => "Report result",
            Self::NewGoal => "New goal",
            Self::SendPlanBack { .. } => "Send back",
            Self::CancelPlan { .. } => "Cancel goal",
            Self::RecoverPlan { .. } => "Recover task",
            Self::ConfirmPlanStopped(_) => "Confirm stopped pane",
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
    Note,
    Reason,
}

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::From => "From",
            Self::To => "To",
            Self::Goal => "Goal",
            Self::DoneWhen => "Done when",
            Self::Artifacts => "Artifact references, one per line",
            Self::Message => "Message",
            Self::Result => "Result",
            Self::Note => "Revision note",
            Self::Reason => "Cancellation reason",
        }
    }

    pub fn picker_label(self) -> &'static str {
        if self == Self::To {
            "Recipient"
        } else {
            self.label()
        }
    }

    pub fn is_multiline(self) -> bool {
        matches!(
            self,
            Self::Goal
                | Self::DoneWhen
                | Self::Artifacts
                | Self::Message
                | Self::Result
                | Self::Note
                | Self::Reason
        )
    }

    pub fn filter_input(self, raw: &str) -> Option<String> {
        if !self.is_multiline() {
            return crate::text_edit::filter_modal_text(raw, true);
        }
        let text: String = normalize_line_endings(raw)
            .chars()
            .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
            .collect();
        (!text.is_empty()).then_some(text)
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
            Self::Note => 8,
            Self::Reason => 9,
        }
    }
}

#[derive(Debug)]
pub struct Editor {
    pub session: Uuid,
    pub kind: EditorKind,
    pub goal_parent: Option<Uuid>,
    pub goal_submitted: bool,
    values: [String; 10],
    pub plan_lead: String,
    pub plan_lead_open: bool,
    pub plan_team: Vec<String>,
    pub plan_assignee: Option<String>,
    pub plan_confirmed: bool,
    pub outcome: Outcome,
    pub mode: ApprovalMode,
    pub brief: Option<Task>,
    pub context: Option<String>,
    pub open_participant_picker: Option<Field>,
    original_artifacts: Option<Vec<String>>,
    preview_lines_from_end: [usize; 10],
    cursors: [LineCursor; 10],
    pub error: Option<String>,
}

impl Editor {
    pub fn new(kind: EditorKind, board: &Board) -> Self {
        let mut values = std::array::from_fn(|_| String::new());
        if kind.has_participant_picker(Field::To) {
            values[Field::From.slot()] = board
                .orchestrator
                .as_ref()
                .filter(|name| {
                    kind != EditorKind::Message
                        || kind
                            .participants(Field::From, board)
                            .any(|member| &member.name == *name)
                })
                .cloned()
                .or_else(|| {
                    board
                        .participants
                        .iter()
                        .find(|member| member.online)
                        .map(|member| member.name.clone())
                })
                .unwrap_or_default();
            let from = &values[Field::From.slot()];
            values[Field::To.slot()] = kind
                .participants(Field::To, board)
                .find(|member| &member.name != from)
                .map(|member| member.name.clone())
                .unwrap_or_default();
        }
        let cursors = std::array::from_fn(|index| {
            let mut cursor = LineCursor::default();
            cursor.select_all(&values[index]);
            cursor
        });
        Self {
            session: Uuid::new_v4(),
            kind: kind.clone(),
            goal_parent: None,
            goal_submitted: false,
            values,
            plan_lead: String::new(),
            plan_lead_open: false,
            plan_team: Vec::new(),
            plan_assignee: None,
            plan_confirmed: false,
            outcome: Outcome::Completed,
            mode: board.mode,
            brief: match &kind {
                EditorKind::Finish { task, .. } => board.task(*task).cloned(),
                _ => None,
            },
            context: None,
            open_participant_picker: None,
            original_artifacts: None,
            preview_lines_from_end: [0; 10],
            cursors,
            error: None,
        }
    }

    pub fn new_plan(
        kind: EditorKind,
        board: &agent_plan::Board,
        orchestrator: Option<&str>,
    ) -> Self {
        let mut editor = Self::new(kind, &Board::default());
        if editor.kind == EditorKind::NewGoal {
            let choices: Vec<_> = board
                .participants
                .iter()
                .filter(|member| member.online)
                .collect();
            let preferred = board.lead.as_deref().or(orchestrator);
            editor.plan_lead = choices
                .iter()
                .find(|member| Some(member.name.as_str()) == preferred)
                .or_else(|| choices.first())
                .map_or_else(String::new, |member| member.name.clone());
            editor.plan_team = choices
                .into_iter()
                .filter(|member| member.name != editor.plan_lead)
                .map(|member| member.name.clone())
                .collect();
        }
        editor
    }

    pub fn follow_up(board: &Board, task: Option<&Task>, context: Option<String>) -> Self {
        let mut editor = Self::new(EditorKind::Dispatch, board);
        editor.set_value(Field::To, String::new());
        if let Some(task) = task {
            editor.set_value(Field::Goal, task.goal.clone());
            editor.set_value(Field::DoneWhen, task.done_when.clone());
            editor.set_value(
                Field::Artifacts,
                normalize_line_endings(&task.artifacts.join("\n")),
            );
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
            EditorKind::NewGoal => &[Goal],
            EditorKind::SendPlanBack { .. } => &[Note],
            EditorKind::CancelPlan { .. } => &[Reason],
            EditorKind::RecoverPlan { .. } | EditorKind::ConfirmPlanStopped(_) => &[],
        }
    }

    pub fn value(&self, field: Field) -> &str {
        &self.values[field.slot()]
    }

    pub fn select_all(&mut self, field: Field) {
        let slot = field.slot();
        self.cursors[slot].select_all(&self.values[slot]);
    }

    pub fn selection(&self, field: Field) -> Range<usize> {
        self.cursors[field.slot()].selection(self.value(field))
    }

    /// Selection anchor and caret in their original direction.
    pub fn selection_endpoints(&self, field: Field) -> Range<usize> {
        self.cursors[field.slot()].selection_endpoints(self.value(field))
    }

    pub fn move_cursor(
        &mut self,
        field: Field,
        movement: SearchMove,
        select: bool,
        whole_field: bool,
    ) {
        let slot = field.slot();
        let value = &self.values[slot];
        let cursor = &mut self.cursors[slot];
        match movement {
            SearchMove::Home | SearchMove::End if field.is_multiline() && !whole_field => {
                let caret = cursor.cursor(value);
                let line = argument_line_ranges(value)
                    .take_while(|line| line.start <= caret)
                    .last()
                    .expect("line containing the caret");
                let target = if movement == SearchMove::Home {
                    line.start
                } else {
                    line.start + value[line.clone()].trim_end_matches(['\r', '\n']).len()
                };
                cursor.move_to(target, select);
            }
            _ => cursor.move_cursor(value, movement, select),
        }
        self.reveal_caret(field);
    }

    pub fn set_value(&mut self, field: Field, text: String) {
        if self.fields().contains(&field) {
            let slot = field.slot();
            self.cursors[slot] = LineCursor::at_end(&text);
            self.preview_lines_from_end[slot] = 0;
            self.values[slot] = text;
            self.error = None;
        }
    }

    pub fn insert_text(&mut self, field: Field, text: &str) {
        self.edit_text(field, |cursor, value| cursor.push_text(value, text));
    }

    pub fn backspace(&mut self, field: Field) {
        self.edit_text(field, |cursor, value| {
            cursor.pop_char(value);
        });
    }

    pub fn delete(&mut self, field: Field) {
        self.edit_text(field, |cursor, value| {
            cursor.delete_char(value);
        });
    }

    fn edit_text(&mut self, field: Field, edit: impl FnOnce(&mut LineCursor, &mut String)) {
        if self.fields().contains(&field) {
            let slot = field.slot();
            edit(&mut self.cursors[slot], &mut self.values[slot]);
            self.reveal_caret(field);
            self.error = None;
        }
    }

    fn reveal_caret(&mut self, field: Field) {
        let slot = field.slot();
        let value = &self.values[slot];
        let caret = self.cursors[slot].cursor(value);
        self.preview_lines_from_end[slot] = argument_line_ranges(&value[caret..]).count() - 1;
    }

    pub fn preview_lines_from_end(&self, field: Field) -> usize {
        self.preview_lines_from_end[field.slot()]
    }

    pub fn scroll_lines(&mut self, field: Field, earlier: bool) {
        let line_count = argument_line_ranges(self.value(field)).count();
        let delta = if earlier { 1 } else { -1 };
        let offset = &mut self.preview_lines_from_end[field.slot()];
        *offset = offset
            .saturating_add_signed(delta)
            .min(line_count.saturating_sub(1));
    }

    fn artifact_references(&self) -> Vec<String> {
        let text = self.value(Field::Artifacts);
        if let Some(original) = &self.original_artifacts
            && text == normalize_line_endings(&original.join("\n"))
        {
            return original.clone();
        }
        let separators: &[char] = if text.contains(['\r', '\n']) {
            &['\r', '\n']
        } else {
            &[',']
        };
        text.split(separators)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn required(&self, field: Field) -> Result<String, String> {
        let value = self.value(field).trim();
        if value.is_empty() {
            Err(format!("Enter {}.", field.label().to_lowercase()))
        } else {
            Ok(value.to_owned())
        }
    }

    pub fn request(&self) -> Result<Request, String> {
        let request = match &self.kind {
            EditorKind::Join(pane) => Request::Join {
                name: self.required(Field::Name)?,
                pane: *pane,
                model: None,
                client: None,
                deliver_brief: true,
            },
            EditorKind::Reconnect(_) => return Err("Choose a replacement terminal.".into()),
            EditorKind::Rebind { name, pane } => Request::Join {
                name: name.clone(),
                pane: *pane,
                model: None,
                client: None,
                deliver_brief: true,
            },
            EditorKind::Dispatch => Request::Dispatch {
                from: self.required(Field::From)?,
                to: self
                    .required(Field::To)
                    .map_err(|_| "Choose an online recipient.".to_owned())?,
                goal: self.required(Field::Goal)?,
                done_when: self.required(Field::DoneWhen)?,
                artifacts: self.artifact_references(),
            },
            EditorKind::Message => Request::Send {
                from: self.required(Field::From)?,
                to: self.required(Field::To)?,
                text: self.required(Field::Message)?,
            },
            EditorKind::Finish { name, task } => Request::Finish {
                name: name.clone(),
                task: *task,
                outcome: self.outcome,
                result: self.required(Field::Result)?,
            },
            _ => return Err("Use the plan action for this form.".into()),
        };
        Ok(request)
    }

    pub fn plan_request(&self) -> Result<Command, String> {
        let command = match &self.kind {
            EditorKind::NewGoal if !self.plan_lead.is_empty() => Command::Create {
                plan_id: self.session,
                goal: self.required(Field::Goal)?,
                lead: self.plan_lead.clone(),
                team: self.plan_team.clone(),
            },
            EditorKind::NewGoal => return Err("Select a registered lead.".into()),
            EditorKind::SendPlanBack { plan_id, revision } => Command::SendBack {
                plan_id: *plan_id,
                revision: *revision,
                note: self.required(Field::Note)?,
            },
            EditorKind::CancelPlan { plan_id, revision } => Command::Cancel {
                plan_id: *plan_id,
                revision: *revision,
                reason: self.required(Field::Reason)?,
            },
            EditorKind::RecoverPlan {
                plan_id,
                task_id,
                attempt_id,
                needs_confirmation,
            } if !needs_confirmation || self.plan_confirmed => Command::Recover {
                plan_id: *plan_id,
                task_id: task_id.clone(),
                attempt_id: *attempt_id,
                assignee: self.plan_assignee.clone(),
                confirm_stopped: self.plan_confirmed,
            },
            EditorKind::ConfirmPlanStopped(pane) if self.plan_confirmed => {
                Command::ConfirmStopped { pane: *pane }
            }
            EditorKind::RecoverPlan { .. } | EditorKind::ConfirmPlanStopped(_) => {
                return Err("Confirm that the previous writer stopped.".into());
            }
            _ => return Err("Use the standalone agent action for this form.".into()),
        };
        Ok(command)
    }
}

fn normalize_line_endings(value: &str) -> String {
    value.replace("\r\n", "\n").replace('\r', "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::agent_bus::Participant;

    #[test]
    fn multiline_caret_reveals_its_line_and_replaces_a_full_grapheme() {
        let mut editor = Editor::new(EditorKind::Dispatch, &Board::default());
        let field = Field::Goal;
        editor.set_value(field, "First\ncafe\u{301}".into());
        editor.move_cursor(field, SearchMove::Left, true, false);
        assert_eq!(&editor.value(field)[editor.selection(field)], "e\u{301}");
        editor.insert_text(field, "x");
        assert_eq!(editor.value(field), "First\ncafx");

        editor.move_cursor(field, SearchMove::Home, false, false);
        assert_eq!(editor.selection(field), 6..6);
        editor.move_cursor(field, SearchMove::Home, false, true);
        assert_eq!(editor.preview_lines_from_end(field), 1);
        editor.insert_text(field, "Edit ");
        assert_eq!(editor.value(field), "Edit First\ncafx");
        assert_eq!(editor.preview_lines_from_end(field), 1);
    }

    #[test]
    fn prefilled_windows_line_endings_edit_as_one_grapheme() {
        let mut editor = Editor::new(EditorKind::Dispatch, &Board::default());
        let field = Field::Goal;
        editor.set_value(field, "one\r\ntwo".into());
        editor.move_cursor(field, SearchMove::Home, false, true);
        editor.move_cursor(field, SearchMove::End, false, false);
        assert_eq!(editor.selection(field), 3..3);
        editor.delete(field);
        assert_eq!(editor.value(field), "onetwo");

        editor.set_value(field, "one\ntwo\nthree".into());
        editor.scroll_lines(field, true);
        editor.select_all(field);
        assert_eq!(editor.preview_lines_from_end(field), 1);
    }

    #[test]
    fn artifact_lines_keep_embedded_commas_and_skip_blank_lines() {
        let board = Board {
            orchestrator: Some("lead".into()),
            participants: vec![Participant {
                name: "maker".into(),
                pane: PaneId::new(),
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
            }],
            ..Default::default()
        };
        let mut editor = Editor::new(EditorKind::Dispatch, &board);
        editor.set_value(Field::Goal, "Verify output".into());
        editor.set_value(Field::DoneWhen, "Checks pass".into());
        editor.set_value(
            Field::Artifacts,
            " report,final.txt\r\n\r\n notes.md\n   \nlogs/test.txt".into(),
        );
        let Request::Dispatch { artifacts, .. } = editor.request().unwrap() else {
            panic!("expected a task dispatch");
        };
        assert_eq!(artifacts, ["report,final.txt", "notes.md", "logs/test.txt"]);
    }

    #[test]
    fn unchanged_or_restored_follow_up_reuses_exact_artifact_references() {
        let task = Task {
            id: Uuid::new_v4(),
            from: "lead".into(),
            to: "maker".into(),
            goal: "Verify output".into(),
            done_when: "Checks pass".into(),
            artifacts: vec![" reports/a,b.txt ".into(), "verbatim\r\npath".into()],
            claimed: false,
            claimed_at_ms: None,
            created_at_ms: 0,
        };
        let mut editor = Editor::follow_up(&Board::default(), Some(&task), None);
        let original_text = editor.value(Field::Artifacts).to_owned();
        assert_eq!(original_text, " reports/a,b.txt \nverbatim\npath");
        assert_eq!(editor.artifact_references(), task.artifacts);
        editor.set_value(Field::Artifacts, " added,file.txt\n".into());
        assert_eq!(editor.artifact_references(), ["added,file.txt"]);
        editor.set_value(Field::Artifacts, original_text);
        assert_eq!(editor.artifact_references(), task.artifacts);
    }

    #[test]
    fn dispatch_requires_a_goal_and_builds_the_reviewed_eligibility_fields() {
        let board = Board {
            orchestrator: Some("lead".into()),
            participants: vec![Participant {
                name: "maker".into(),
                pane: PaneId::new(),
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
