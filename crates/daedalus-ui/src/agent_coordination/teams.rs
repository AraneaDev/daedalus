//! The Start dialog's team modes and Stop team: the drafts, the team actions they send and
//! the replies that come back.

use super::DaedalusApp;
use daedalus_proto::WorkspaceId;
use daedalus_proto::actions_v2::ActionRequest;
use daedalus_proto::agent_team::{self, Reply, TeamShape};
use daedalus_proto::board_copy;
use daedalus_ui::agent_board::{
    self, Action, ComposeBox, DraftMode, EditorKind, PlanAction, Popover, RowField, StartResult,
    TeamAction, TeamDraft, TeamPicker, TeamShapes, team_draft::FIRST_SHAPE,
};
use daedalus_ui::bridge::UiCommand;
use std::time::Instant;
use uuid::Uuid;

/// The terminal size new agent terminals open at, as `daedalus-ctl agent team` does; the
/// panes take their real size once shown.
const TERMINAL_COLS: u16 = 80;
const TERMINAL_ROWS: u16 = 24;

impl DaedalusApp {
    pub(super) fn activate_team(&mut self, action: TeamAction, visible: bool) {
        if !visible {
            return;
        }
        // An edit answers the last refusal.
        if matches!(
            action,
            TeamAction::Shape(_)
                | TeamAction::SetRow(..)
                | TeamAction::AddRow
                | TeamAction::RemoveRow(_)
                | TeamAction::SetName(..)
                | TeamAction::SetGoal(_)
                | TeamAction::SetExtra(_)
                | TeamAction::SetText(..)
        ) && let Some(draft) = self.state.agent_board.team_draft.as_mut()
        {
            draft.error = None;
        }
        match action {
            TeamAction::Open(mode) => self.open_team_dialog(mode),
            TeamAction::OpenFromRequest(request) => self.open_team_request(request),
            TeamAction::Mode(mode) => self.switch_team_mode(mode),
            TeamAction::Shape(name) => {
                let shape = self.team_shape(&name);
                let panel = &mut self.state.agent_board;
                let board = panel.snapshot.clone();
                if let Some(draft) = panel.team_draft.as_mut() {
                    draft.reset_rows(&shape, &|name| on_board(board.as_ref(), name));
                    panel.focused = Some(Action::Team(TeamAction::Picker(TeamPicker::Shape)));
                }
            }
            TeamAction::SetRow(index, field, value) => {
                let panel = &mut self.state.agent_board;
                let Some(draft) = panel.team_draft.as_mut() else {
                    return;
                };
                if draft.set_row(index, field, &value) {
                    // A choice from a picker closes it and returns focus to it.
                    if draft.picker == Some(TeamPicker::Row(index, field)) {
                        draft.picker = None;
                        panel.focused = Some(Action::Team(TeamAction::Picker(TeamPicker::Row(
                            index, field,
                        ))));
                    }
                    if matches!(field, RowField::Role | RowField::Count | RowField::Lead) {
                        panel.refresh_team_names();
                    }
                }
            }
            TeamAction::AddRow => {
                let panel = &mut self.state.agent_board;
                if let Some(draft) = panel.team_draft.as_mut() {
                    let mut row = draft
                        .rows
                        .last()
                        .cloned()
                        .unwrap_or_else(|| agent_team::builtin_shapes()[0].rows[0].clone());
                    row.orchestrator = false;
                    draft.rows.push(row);
                    draft.picker = None;
                    let index = draft.rows.len() - 1;
                    panel.refresh_team_names();
                    panel.focused = Some(Action::Team(TeamAction::Field(
                        agent_board::TeamField::Role(index),
                    )));
                }
            }
            TeamAction::RemoveRow(index) => {
                let panel = &mut self.state.agent_board;
                if let Some(draft) = panel.team_draft.as_mut()
                    && draft.rows.len() > 1
                    && index < draft.rows.len()
                {
                    draft.remove_row(index);
                    draft.picker = None;
                    draft.cursor_field = None;
                    panel.refresh_team_names();
                    panel.focused = Some(Action::Team(TeamAction::AddRow));
                }
            }
            TeamAction::SetName(index, name) => {
                let panel = &mut self.state.agent_board;
                if let Some(slot) = panel
                    .team_draft
                    .as_mut()
                    .and_then(|draft| draft.names.get_mut(index))
                {
                    *slot = name;
                    if let Some(draft) = panel.team_draft.as_mut() {
                        draft.name_typed(index);
                    }
                }
            }
            TeamAction::SetGoal(goal) => {
                if let Some(draft) = self.state.agent_board.team_draft.as_mut() {
                    draft.goal = goal;
                }
            }
            TeamAction::SetExtra(extra) => {
                let panel = &mut self.state.agent_board;
                if let Some(draft) = panel.team_draft.as_mut()
                    && extra <= agent_team::MAX_EXTRA_AGENTS
                {
                    draft.extra_agents = extra;
                    if draft.picker == Some(TeamPicker::Extra) {
                        draft.picker = None;
                        panel.focused = Some(Action::Team(TeamAction::Picker(TeamPicker::Extra)));
                    }
                }
            }
            TeamAction::SaveShape(name) => self.save_team_shape(&name),
            TeamAction::DeleteShape(name) => {
                let panel = &mut self.state.agent_board;
                if let Some(draft) = panel.team_draft.as_mut() {
                    draft.confirm_delete = Some(name.clone());
                    panel.focused = Some(Action::Team(TeamAction::KeepShape));
                }
            }
            TeamAction::KeepShape => {
                let panel = &mut self.state.agent_board;
                if let Some(draft) = panel.team_draft.as_mut()
                    && let Some(name) = draft.confirm_delete.take()
                {
                    panel.focused = Some(Action::Team(TeamAction::DeleteShape(name)));
                }
            }
            TeamAction::ConfirmDeleteShape(name) => {
                let asked = self
                    .state
                    .agent_board
                    .team_draft
                    .as_ref()
                    .is_some_and(|draft| draft.confirm_delete.as_ref() == Some(&name));
                if asked && self.state.agent_board.team_shapes_pending.is_none() {
                    let ticket = self.send_team(ActionRequest::TeamShapeDelete { name });
                    self.state.agent_board.team_shapes_pending = ticket;
                    if let Some(draft) = self.state.agent_board.team_draft.as_mut() {
                        draft.confirm_delete = None;
                    }
                    self.state.agent_board.focused =
                        Some(Action::Team(TeamAction::Picker(TeamPicker::Shape)));
                }
            }
            TeamAction::Submit => self.submit_team(),
            TeamAction::RetryFailed => self.retry_failed_agents(),
            TeamAction::Close => self.close_team_dialog(),
            TeamAction::ConfirmStop(ask) => {
                let panel = &mut self.state.agent_board;
                if ask && panel.running_team().is_some() {
                    panel.popover = Some(Popover::StopTeam);
                    panel.focused = Some(Action::Team(TeamAction::ConfirmStop(false)));
                } else if !ask {
                    panel.popover = None;
                    // On a narrow board Stop team waits in "More actions": focus goes there.
                    panel.focused = Some(Action::Team(TeamAction::ConfirmStop(true)));
                    self.retarget_header_focus();
                }
            }
            TeamAction::Stop => self.stop_team(),
            TeamAction::Field(field) => {
                let panel = &mut self.state.agent_board;
                if panel.team_draft.is_some() {
                    panel.focused = Some(Action::Team(TeamAction::Field(field)));
                }
            }
            TeamAction::SetText(field, text) => {
                let panel = &mut self.state.agent_board;
                if panel.team_draft.is_some() {
                    panel.set_box(ComposeBox::Team(field), String::new());
                    panel.compose_insert(ComposeBox::Team(field), &text);
                    panel.focused = Some(Action::Team(TeamAction::Field(field)));
                }
            }
            TeamAction::Picker(which) => {
                if let Some(draft) = self.state.agent_board.team_draft.as_mut() {
                    draft.picker = (draft.picker != Some(which)).then_some(which);
                }
            }
        }
    }

    /// The shape called `name`, or the first one offered.
    fn team_shape(&self, name: &str) -> TeamShape {
        let builtin = TeamShapes::builtin();
        let shapes = self
            .state
            .agent_board
            .team_shapes
            .as_ref()
            .unwrap_or(&builtin);
        shapes
            .find(name)
            .or_else(|| shapes.find(FIRST_SHAPE))
            .or_else(|| shapes.all().next())
            .cloned()
            .unwrap_or_else(|| TeamShape {
                name: FIRST_SHAPE.into(),
                rows: Vec::new(),
            })
    }

    /// Opens the Start dialog in `mode`, in place of any other drawer. A team mode opens
    /// on the last shape started on this device, or "Lead + 2 builders" the first time.
    fn open_team_dialog(&mut self, mode: DraftMode) {
        if mode == DraftMode::NewGoal {
            self.switch_team_mode(mode);
            return;
        }
        let panel = &mut self.state.agent_board;
        let goal_mode = panel
            .editor
            .as_ref()
            .is_some_and(|editor| editor.kind == EditorKind::NewGoal);
        // A draft left from a New goal that has since closed is not the open dialog.
        if panel
            .team_draft
            .as_ref()
            .is_some_and(|draft| draft.mode == DraftMode::NewGoal && !goal_mode)
        {
            panel.team_draft = None;
        }
        if panel.team_draft.is_some() || goal_mode {
            self.switch_team_mode(mode);
            return;
        }
        panel.push_drawer_opener(Action::Team(TeamAction::Open(mode)));
        panel.editor = None;
        panel.suspended_goal = None;
        panel.details = None;
        panel.plans.view = None;
        panel.attention_return = None;
        panel.close_agent_drawer();
        panel.drawer_offset = 0.;
        let last = self.preferences.last_team_shape();
        let shape = self.team_shape(last.as_deref().unwrap_or(FIRST_SHAPE));
        let panel = &mut self.state.agent_board;
        let board = panel.snapshot.clone();
        let mut draft = TeamDraft::new(mode, &shape, &|name| on_board(board.as_ref(), name));
        // A start that answered while the dialog was closed shows what it did.
        if let Some(result) = panel.team_result.take() {
            draft.record_start(result);
        }
        panel.team_draft = Some(draft);
        panel.focused = Some(Action::Team(TeamAction::Mode(mode)));
        self.read_team_shapes();
        self.request_redraw();
    }

    /// Opens Add an agent from a lead's request, with what it asked for.
    fn open_team_request(&mut self, request: Uuid) {
        let Some(asked) = self.state.agent_board.snapshot.as_ref().and_then(|board| {
            board
                .agent_requests
                .iter()
                .find(|asked| asked.id == request)
                .cloned()
        }) else {
            return;
        };
        // A request being answered, from its row or a dialog, is not offered again.
        if self.state.agent_board.answering_request(request) {
            return;
        }
        self.state.agent_board.team_draft = None;
        self.open_team_dialog(DraftMode::AddToTeam);
        let panel = &mut self.state.agent_board;
        if let Some(draft) = panel.team_draft.as_mut()
            && let Some(row) = draft.rows.first_mut()
        {
            row.role = asked.role.clone();
            row.client = asked.client;
            row.model = asked.model.clone();
            draft.request = Some(request);
            panel.refresh_team_names();
        }
    }

    /// Switches the Start dialog's mode. The New goal draft and the team draft are kept
    /// apart, so switching back finds each as it was left.
    fn switch_team_mode(&mut self, mode: DraftMode) {
        let panel = &mut self.state.agent_board;
        let goal_editor = panel
            .editor
            .take_if(|editor| editor.kind == EditorKind::NewGoal);
        if mode == DraftMode::NewGoal {
            let stashed = goal_editor.or_else(|| {
                panel
                    .team_draft
                    .as_mut()
                    .and_then(|draft| draft.goal_editor.take())
            });
            // The mode to fall back to when no goal can start here.
            let team_mode = if panel.running_team().is_some() {
                DraftMode::AddToTeam
            } else {
                DraftMode::Team
            };
            let was = panel
                .team_draft
                .as_ref()
                .map(|draft| draft.mode)
                .filter(|mode| *mode != DraftMode::NewGoal)
                .unwrap_or(team_mode);
            if let Some(draft) = panel.team_draft.as_mut() {
                draft.mode = DraftMode::NewGoal;
                draft.picker = None;
            }
            panel.focused = Some(Action::Team(TeamAction::Mode(DraftMode::NewGoal)));
            match stashed {
                Some(editor) => panel.editor = Some(editor),
                None => {
                    self.open_plan_editor(EditorKind::NewGoal);
                    let panel = &mut self.state.agent_board;
                    if panel.editor.is_none() {
                        // No goal can start here now: the dialog stays where it was.
                        if let Some(draft) = panel.team_draft.as_mut() {
                            draft.mode = was;
                            panel.focused = Some(Action::Team(TeamAction::Mode(was)));
                        }
                    }
                }
            }
            self.request_redraw();
            return;
        }
        let board = panel.snapshot.clone();
        let taken = |name: &str| on_board(board.as_ref(), name);
        match panel
            .team_draft
            .as_ref()
            .map(|draft| (draft.rows_mode, draft.shape.clone()))
        {
            Some((rows_mode, shape)) => {
                // A team starts from a shape; an added agent from one row.
                let shape = (rows_mode.starts_team() != mode.starts_team())
                    .then(|| self.team_shape(&shape));
                let panel = &mut self.state.agent_board;
                if let Some(draft) = panel.team_draft.as_mut() {
                    if goal_editor.is_some() {
                        draft.goal_editor = goal_editor;
                    }
                    let changed = draft.mode != mode;
                    draft.mode = mode;
                    if let Some(shape) = shape {
                        draft.reset_rows(&shape, &taken);
                    } else if changed && !draft.outcomes.is_empty() {
                        // The last start's outcomes belong to the mode it ran in: Start is
                        // offered again, with names that avoid the agents it added.
                        draft.outcomes.clear();
                        draft.refresh_names(&taken);
                    }
                }
            }
            None => {
                let last = self.preferences.last_team_shape();
                let shape = self.team_shape(last.as_deref().unwrap_or(FIRST_SHAPE));
                let panel = &mut self.state.agent_board;
                let mut draft = TeamDraft::new(mode, &shape, &taken);
                draft.goal_editor = goal_editor;
                panel.team_draft = Some(draft);
                self.read_team_shapes();
            }
        }
        let panel = &mut self.state.agent_board;
        panel.drawer_offset = 0.;
        panel.focused = Some(Action::Team(TeamAction::Mode(mode)));
        self.request_redraw();
    }

    /// Reads the shapes the daemon offers, unless a read is on its way.
    fn read_team_shapes(&mut self) {
        if self.state.agent_board.team_shapes_pending.is_none() {
            let ticket = self.send_team(ActionRequest::TeamShapes {});
            self.state.agent_board.team_shapes_pending = ticket;
        }
    }

    fn save_team_shape(&mut self, name: &str) {
        let panel = &mut self.state.agent_board;
        let Some(draft) = panel.team_draft.as_mut() else {
            return;
        };
        if name.trim().is_empty() {
            panel.focused = Some(Action::Team(TeamAction::Field(
                agent_board::TeamField::ShapeName,
            )));
            return;
        }
        if let Err(error) = agent_team::validate_rows(&draft.as_shape(name).rows) {
            draft.error = Some(error);
            return;
        }
        if panel.team_shapes_pending.is_some() {
            return;
        }
        let shape = draft.as_shape(name);
        let ticket = self.send_team(ActionRequest::TeamShapeSave { shape });
        self.state.agent_board.team_shapes_pending = ticket;
    }

    /// Starts what the dialog shows: a team, or agents for the board or the running team.
    /// One start at a time; a second Submit while one is on its way does nothing.
    fn submit_team(&mut self) {
        let panel = &mut self.state.agent_board;
        let Some(workspace_id) = panel.workspace else {
            return;
        };
        let Some(draft) = panel.team_dialog() else {
            return;
        };
        if panel.team_start.is_some() {
            // The answer to the start in flight clears this.
            if let Some(draft) = panel.team_draft.as_mut() {
                draft.error = Some(board_copy::START_IN_PROGRESS.to_string());
            }
            self.request_redraw();
            return;
        }
        if !draft.outcomes.is_empty() {
            return;
        }
        // A request answered, or being answered, from its row is not answered again.
        if let Some(request) = draft.request
            && (panel.answering_request(request) || !panel.request_waits(request))
        {
            return;
        }
        let agents = draft.agents();
        let goal = Some(draft.goal.trim().to_string())
            .filter(|goal| draft.mode.starts_team() && !goal.is_empty());
        // A refused name already says why beside its field; focus goes there.
        if let Some(index) = (0..draft.names.len()).find(|index| draft.name_error(*index).is_some())
        {
            panel.focused = Some(Action::Team(TeamAction::Field(
                agent_board::TeamField::Name(index),
            )));
            return;
        }
        let checked = agent_team::validate_agents(&agents, draft.extra_agents, goal.as_deref());
        let request = match (draft.mode, draft.request) {
            (_, Some(request)) => ActionRequest::AgentRequestStart {
                workspace_id,
                request,
                agent: agents.first().cloned(),
                cols: TERMINAL_COLS,
                rows: TERMINAL_ROWS,
            },
            (DraftMode::Team, None) => ActionRequest::TeamStart {
                workspace_id,
                // A shape deleted from under the dialog leaves its rows unnamed.
                name: Some(draft.shape.clone())
                    .filter(|shape| !shape.is_empty())
                    .unwrap_or_else(|| board_copy::REGION_TEAM.to_string()),
                agents,
                goal,
                extra_agents: draft.extra_agents,
                cols: TERMINAL_COLS,
                rows: TERMINAL_ROWS,
            },
            _ => ActionRequest::AgentStart {
                workspace_id,
                agents,
                cols: TERMINAL_COLS,
                rows: TERMINAL_ROWS,
            },
        };
        if let Err(error) = checked {
            if let Some(draft) = self.state.agent_board.team_draft.as_mut() {
                draft.error = Some(error);
            }
            return;
        }
        let ticket = self.send_team(request);
        let panel = &mut self.state.agent_board;
        panel.team_start = ticket;
        panel.team_start_request =
            ticket.and(panel.team_draft.as_ref().and_then(|draft| draft.request));
        if let Some(draft) = panel.team_draft.as_mut() {
            draft.error = None;
        }
    }

    /// Starts again only the agents that did not start.
    fn retry_failed_agents(&mut self) {
        let panel = &self.state.agent_board;
        let (Some(workspace_id), Some(draft)) = (panel.workspace, panel.team_dialog()) else {
            return;
        };
        if panel.team_start.is_some() {
            return;
        }
        let agents = draft.failed(panel.snapshot.as_ref());
        if agents.is_empty() {
            return;
        }
        if let Some(request) = draft.request
            && (panel.answering_request(request) || !panel.request_waits(request))
        {
            return;
        }
        // A draft that answers a lead's request retries through that request.
        let answers = draft.request;
        let request = match draft.request {
            Some(request) => ActionRequest::AgentRequestStart {
                workspace_id,
                request,
                agent: agents.first().cloned(),
                cols: TERMINAL_COLS,
                rows: TERMINAL_ROWS,
            },
            None => ActionRequest::AgentStart {
                workspace_id,
                agents,
                cols: TERMINAL_COLS,
                rows: TERMINAL_ROWS,
            },
        };
        let ticket = self.send_team(request);
        self.state.agent_board.team_start = ticket;
        self.state.agent_board.team_start_request = ticket.and(answers);
    }

    fn close_team_dialog(&mut self) {
        let panel = &mut self.state.agent_board;
        if panel.team_draft.take().is_none() {
            return;
        }
        panel
            .editor
            .take_if(|editor| editor.kind == EditorKind::NewGoal);
        panel.drawer_offset = 0.;
        panel.focused = Some(
            panel
                .pop_drawer_opener()
                .unwrap_or_else(|| panel.region_focus()),
        );
        // An opener that waits in a closed "More actions" hands focus to that menu.
        self.retarget_header_focus();
        self.request_redraw();
    }

    /// Stops the running team, once the person confirmed it. One stop at a time.
    fn stop_team(&mut self) {
        let panel = &mut self.state.agent_board;
        panel.popover = None;
        let Some(workspace_id) = panel.workspace else {
            return;
        };
        if panel.team_stop.is_some() || panel.running_team().is_none() {
            return;
        }
        panel.focused = Some(panel.region_focus());
        let ticket = self.send_team(ActionRequest::TeamStop { workspace_id });
        self.state.agent_board.team_stop = ticket;
    }

    /// Sends a team action for the board's workspace; `None` when it could not be sent,
    /// with the reason on the board.
    pub(super) fn send_team(&mut self, request: ActionRequest) -> Option<Uuid> {
        let panel = &mut self.state.agent_board;
        let workspace_id = panel.workspace?;
        let ticket = Uuid::new_v4();
        let scope = panel.scope.clone();
        if self.send_command(UiCommand::AgentTeam {
            workspace_id,
            ticket,
            request,
            scope,
        }) {
            Some(ticket)
        } else {
            let error = agent_team::TEAM_ACTION_NOT_SENT.to_string();
            match self.state.agent_board.team_draft.as_mut() {
                Some(draft) => draft.error = Some(error),
                None => self.state.agent_board.notice = Some((error, true)),
            }
            None
        }
    }

    /// Takes in a team action's reply: the shapes, a start's outcomes, or a stop.
    pub(crate) fn receive_agent_team(
        &mut self,
        workspace_id: WorkspaceId,
        ticket: Uuid,
        result: Result<Reply, String>,
    ) {
        if self.state.agent_board.workspace != Some(workspace_id)
            || self.receive_team_answer(ticket, &result)
        {
            return;
        }
        let panel = &mut self.state.agent_board;
        if panel.team_shapes_pending == Some(ticket) {
            panel.team_shapes_pending = None;
            match result {
                Ok(Reply::Shapes { builtin, saved }) => {
                    let shapes = TeamShapes { builtin, saved };
                    if let Some(draft) = panel.team_draft.as_mut() {
                        // A shape just saved becomes the one shown.
                        let saved = draft.shape_name.trim().to_string();
                        if !saved.is_empty() && shapes.is_saved(&saved) {
                            draft.shape = saved;
                            draft.shape_name.clear();
                        }
                        // A shape just deleted no longer names the rows.
                        if shapes.find(&draft.shape).is_none() {
                            draft.shape.clear();
                        }
                    }
                    panel.team_shapes = Some(shapes);
                }
                Ok(_) => {}
                Err(error) => {
                    if let Some(draft) = panel.team_draft.as_mut() {
                        draft.error = Some(error);
                    }
                }
            }
        } else if panel.team_stop == Some(ticket) {
            panel.team_stop = None;
            match result {
                Ok(_) => self.refresh_after_team_change(),
                Err(error) => panel.notice = Some((error, true)),
            }
        } else if panel.team_start == Some(ticket) {
            panel.team_start = None;
            let answers = panel.team_start_request.take();
            match result {
                Ok(Reply::Started {
                    team,
                    outcomes,
                    goal_error,
                    team_error,
                }) => {
                    let notes = goal_error
                        .as_deref()
                        .map(agent_team::goal_not_sent)
                        .into_iter()
                        .chain(team_error)
                        .collect();
                    // A request the start answered leaves the board at once.
                    let answered =
                        answers.filter(|_| outcomes.iter().all(|outcome| outcome.error.is_none()));
                    let started = StartResult {
                        team,
                        outcomes,
                        notes,
                    };
                    // The dialog's shape when it shows; otherwise the team's own.
                    let shape = match panel.team_draft.as_ref() {
                        Some(draft) => draft.mode.starts_team().then(|| draft.shape.clone()),
                        None => started.team.as_ref().map(|team| team.name.clone()),
                    };
                    match panel.team_draft.as_mut() {
                        Some(draft) => draft.record_start(started),
                        // Closed meanwhile: the outcomes wait for the dialog to open again.
                        None => panel.team_result = Some(started),
                    }
                    if let Some(shape) = shape.filter(|shape| !shape.is_empty())
                        && let Err(error) = self.preferences.save_last_team_shape(&shape)
                    {
                        tracing::warn!(%error, "could not keep the last team shape");
                    }
                    if let Some(request) = answered {
                        self.forget_request(request);
                    }
                    self.refresh_after_team_change();
                }
                Ok(_) => {}
                Err(error) => {
                    match panel.team_draft.as_mut() {
                        Some(draft) => draft.error = Some(error),
                        None => panel.notice = Some((error, true)),
                    }
                    // A start that timed out may still have opened terminals.
                    self.refresh_after_team_change();
                }
            }
        }
        self.request_redraw();
    }

    /// Reads the board again, quietly, so the cards follow a start or a stop.
    pub(super) fn refresh_after_team_change(&mut self) {
        let now = Instant::now();
        self.state.agent_board.refresh_at = Some(now);
        self.poll_agent_board(now);
    }
}

fn on_board(board: Option<&daedalus_proto::agent_bus::Board>, name: &str) -> bool {
    board.is_some_and(|board| board.participants.iter().any(|member| member.name == name))
}

/// Whether `action` turns into the Start dialog's New goal mode.
pub(super) fn opens_new_goal(action: &Action) -> bool {
    matches!(
        action,
        Action::Plan(PlanAction::NewGoal) | Action::Edit(EditorKind::NewGoal)
    )
}
