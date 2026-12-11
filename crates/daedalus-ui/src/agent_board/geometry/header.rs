//! The board's header: its actions, the compact menu and the header menu.

use super::*;

/// Where the workspace picker sits: after the title on a desktop board, on the action row of
/// a compact one. `title_end` is how far the title reaches; `trailing` is the room kept at
/// the end of the row for Refresh and Back.
pub(super) fn picker_slot(
    header: Rect,
    mode: FrameMode,
    row_height: f32,
    title_end: f32,
    trailing: f32,
    scale: f32,
    picker_alone: bool,
) -> Rect {
    let w = header.width;
    // A compact header with an open drawer is one row, so the picker joins the title.
    if mode == FrameMode::Compact && header.height >= 2. * row_height && picker_alone {
        // The picker has the action row to itself; the actions sit on rows below.
        Rect::new(header.x, header.y + 2. * row_height, w, row_height)
    } else if mode == FrameMode::Compact && header.height >= 2. * row_height {
        Rect::new(header.x, header.y + 2. * row_height, w * 0.5, row_height)
    } else {
        let room = (w - trailing - title_end).max(0.);
        let span = (w * 0.32).min(240. * scale).min(room);
        Rect::new(header.x + title_end, header.y, span, row_height)
    }
}
/// How a compact header places the workspace picker and the header's actions below the goal
/// row: side by side while their labels fit, otherwise the picker on a row of its own and the
/// actions one a row.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CompactActions {
    pub(super) picker_alone: bool,
    pub(super) stacked: bool,
    pub(super) count: usize,
}
impl CompactActions {
    /// The compact header's rows: title, goal, then the picker and action rows.
    pub(super) fn rows(self) -> usize {
        let picker = usize::from(self.picker_alone);
        2 + picker + if self.stacked { self.count.max(1) } else { 1 }
    }
}
pub(super) fn compact_actions(
    state: &AppState,
    mode: FrameMode,
    width: f32,
    scale: f32,
    kept: Option<usize>,
) -> CompactActions {
    if mode != FrameMode::Compact {
        return CompactActions::default();
    }
    let mut actions = board_actions(state);
    if let Some(kept) = kept {
        actions.truncate(kept);
    }
    let total: f32 = actions
        .iter()
        .map(|cell| label_span(&cell.0, scale, f32::INFINITY))
        .sum();
    let picker = state.workspaces.len() > 1 && !actions.is_empty();
    let picker_alone = picker && total > width * 0.5;
    CompactActions {
        picker_alone,
        stacked: total > width,
        count: actions.len(),
    }
}
/// The title's span: enough for "Agent Board", leaving room for Refresh and Back.
pub(super) fn title_span(header: Rect, scale: f32, back_span: f32, refresh_span: f32) -> f32 {
    (140. * scale).min((header.width - back_span - refresh_span).max(0.))
}
pub(super) fn header_spans(
    header: Rect,
    scale: f32,
    refresh_span: f32,
    show_refresh: bool,
    mode: FrameMode,
    menu: bool,
) -> (f32, f32) {
    // A compact header is short of room: its last button takes only what its label needs, so
    // the title keeps "Agent Board" whole.
    let back = if mode == FrameMode::Compact {
        let label = if menu {
            board_copy::MORE_ACTIONS
        } else {
            board_copy::BACK_TO_TERMINALS
        };
        label_span(label, scale, header.width * 0.55)
    } else {
        (144. * scale).min(header.width * 0.55)
    };
    let refresh = if show_refresh {
        refresh_span.min(header.width * 0.22)
    } else {
        0.
    };
    (back, refresh)
}
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_header(
    b: &mut LayoutBuilder,
    state: &AppState,
    header: Rect,
    mode: FrameMode,
    show_refresh: bool,
    workspace_picker: bool,
    controls: bool,
    menu: Option<HeaderMenu>,
) {
    let panel = &state.agent_board;
    let (scale, row) = (b.scale, b.row_height);
    let (x, w) = (header.x, header.width);
    let row_y = |index: usize| header.y + index as f32 * row;
    b.region = Region::Header;
    let (back_span, refresh_span) = header_spans(
        header,
        scale,
        b.refresh_span,
        show_refresh,
        mode,
        menu.is_some(),
    );
    let title = title_span(header, scale, back_span, refresh_span);
    let current_workspace = state
        .active_workspace()
        .filter(|_| state.workspaces.len() > 1);
    let picker = picker_slot(
        header,
        mode,
        row,
        title,
        back_span + refresh_span,
        scale,
        b.compact.picker_alone,
    );
    b.push(
        vec![label("Agent Board", Appearance::Title)],
        row_y(0),
        row,
        x,
        title,
        None,
    );
    if show_refresh {
        b.push(
            vec![button(board_copy::REFRESH_BOARD, Action::CheckBoard)],
            row_y(0),
            row,
            x + w - back_span - refresh_span,
            refresh_span,
            None,
        );
    }
    if let Some(workspace) = current_workspace {
        b.push(
            vec![button(
                workspace_label(state, workspace),
                Action::WorkspacePicker,
            )],
            picker.y,
            row,
            picker.x,
            picker.width,
            None,
        );
    }
    if controls && !workspace_picker && panel.workspace == state.active_workspace_id {
        layout_header_controls(
            b,
            state,
            header,
            mode,
            menu.map(|menu| menu.kept),
            current_workspace.is_some(),
        );
    }
    // A narrow board keeps the header's actions after the first two in "More actions".
    let back = if menu.is_some() {
        let open = panel.popover == Some(Popover::MoreActions);
        control(
            board_copy::MORE_ACTIONS,
            Action::Popover(Some(Popover::MoreActions)),
            if open {
                Appearance::Selected
            } else {
                Appearance::Button
            },
        )
    } else {
        button(board_copy::BACK_TO_TERMINALS, Action::Toggle)
    };
    b.push(
        vec![back],
        row_y(0),
        row,
        x + w - back_span,
        back_span,
        None,
    );
}
/// The goal line and the policy chip, then the board actions at the end of the row.
pub(super) fn layout_header_controls(
    b: &mut LayoutBuilder,
    state: &AppState,
    header: Rect,
    mode: FrameMode,
    kept: Option<usize>,
    picker: bool,
) {
    let panel = &state.agent_board;
    let (scale, row) = (b.scale, b.row_height);
    let (x, w) = (header.x, header.width);
    let mut left = x;
    let goal_row = header.y + row;
    if panel.plans_supported {
        let active = panel
            .plans
            .board
            .as_ref()
            .and_then(|board| board.active.as_ref());
        let text = daedalus_proto::board_copy::goal_line(active);
        let view = active.map_or(GoalView::History, |plan| GoalView::Plan(plan.id));
        let limit = if mode == FrameMode::Compact {
            w * 0.6
        } else {
            w * 0.4
        };
        // The goal is free text and may shorten; the policy chip after it keeps its label.
        let policy = panel.snapshot.as_ref().map_or(0., |snapshot| {
            label_span(
                daedalus_proto::board_copy::policy_chip(snapshot.mode),
                scale,
                f32::INFINITY,
            )
        });
        let limit = limit.min((w - policy).max(0.));
        let span = label_span(&text, scale, limit);
        b.push(
            vec![button(text, Action::OpenDrawer(Drawer::Goal(view)))],
            goal_row,
            row,
            left,
            span,
            None,
        );
        left += span;
    }
    let Some(snapshot) = panel.snapshot.as_ref() else {
        return;
    };
    let policy = daedalus_proto::board_copy::policy_chip(snapshot.mode);
    let span = label_span(policy, scale, (x + w - left).max(0.));
    b.push(
        vec![control(
            policy,
            Action::Popover(Some(Popover::Policy)),
            if panel.popover == Some(Popover::Policy) {
                Appearance::Selected
            } else {
                Appearance::Button
            },
        )],
        goal_row,
        row,
        left,
        span,
        None,
    );
    left += span;
    let mut actions = board_actions(state);
    if let Some(kept) = kept {
        actions.truncate(kept);
    }
    if actions.is_empty() {
        return;
    }
    let compact = b.compact;
    if mode == FrameMode::Compact && compact.stacked {
        // One action a row, each as wide as the header, so every label stays whole.
        let first = header.y + if compact.picker_alone { 3. } else { 2. } * row;
        for (index, cell) in actions.into_iter().enumerate() {
            b.push(vec![cell], first + index as f32 * row, row, x, w, None);
        }
        return;
    }
    let (y, start) = if mode == FrameMode::Compact {
        let (action_row, start) = if !picker {
            (2., x)
        } else if compact.picker_alone {
            (3., x)
        } else {
            (2., x + w * 0.5)
        };
        (header.y + action_row * row, start)
    } else {
        (goal_row, left)
    };
    // Label-sized, at the end of the row; a short row shrinks them alike.
    let spans: Vec<f32> = actions
        .iter()
        .map(|cell| label_span(&cell.0, scale, f32::INFINITY))
        .collect();
    let total: f32 = spans.iter().sum();
    let room = (x + w - start).max(0.);
    let fit = if total > room { room / total } else { 1. };
    let mut left = x + w - total * fit;
    for (cell, span) in actions.into_iter().zip(spans) {
        b.push(vec![cell], y, row, left, span * fit, None);
        left += span * fit;
    }
}
/// The labels and actions of the header's buttons, in order: what decides which of them fit.
pub(in crate::agent_board) fn header_buttons(state: &AppState) -> Vec<(String, Option<Action>)> {
    board_actions(state)
        .into_iter()
        .map(|(label, _, action)| (label, action))
        .collect()
}
/// The board's actions in the header, in order: "Propose task" or "Dispatch task", "New
/// goal", "Start a team" or, while a team runs, "Add agents to the team", "Add an agent"
/// while no team runs, and "Stop team" while one does.
pub(super) fn board_actions(state: &AppState) -> Vec<Cell> {
    let panel = &state.agent_board;
    let Some(snapshot) = panel.snapshot.as_ref() else {
        return Vec::new();
    };
    let editing = |kind: EditorKind| {
        panel
            .editor
            .as_ref()
            .is_some_and(|editor| editor.kind == kind)
    };
    let lead_online = snapshot
        .orchestrator
        .as_deref()
        .is_some_and(|name| snapshot.participant_online(name));
    let mut actions = Vec::new();
    // Like New goal, the dispatch button steps aside while its own form is open.
    if lead_online && !editing(EditorKind::Dispatch) {
        actions.push(control(
            snapshot.mode.submit_label(),
            Action::Edit(EditorKind::Dispatch),
            Appearance::Primary,
        ));
    }
    // With Propose task beside it, New goal is the second choice rather than a second
    // primary.
    if !editing(EditorKind::NewGoal) && plans::can_create(state) {
        actions.push(control(
            agent_team::NEW_GOAL,
            Action::Plan(PlanAction::NewGoal),
            if lead_online {
                Appearance::Button
            } else {
                Appearance::Primary
            },
        ));
    }
    if panel.supported {
        let team = |label: &str, action: TeamAction| {
            control(label, Action::Team(action), Appearance::Button)
        };
        if snapshot.team.is_some() {
            actions.push(team(
                agent_team::ADD_AGENTS_TO_THE_TEAM,
                TeamAction::Open(DraftMode::AddToTeam),
            ));
            actions.push(team(agent_team::STOP_TEAM, TeamAction::ConfirmStop(true)));
        } else {
            actions.push(team(
                agent_team::START_A_TEAM,
                TeamAction::Open(DraftMode::Team),
            ));
            actions.push(team(
                agent_team::ADD_AN_AGENT,
                TeamAction::Open(DraftMode::AddAgent),
            ));
        }
    }
    actions
}
/// Which of the header's later actions a narrow board moves into "More actions".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderMenu {
    /// How many of the board's actions stay in the header; the rest moved.
    pub kept: usize,
    /// Refresh board moved too; Back to terminals always does.
    pub refresh: bool,
}
/// The header's actions run "Propose task" or "Dispatch task", "New goal", the team
/// actions, "Refresh board", "Back to terminals". On a `narrow` board the first two that
/// show stay and the rest move into "More actions"; `None` when nothing moves.
pub fn header_menu(state: &AppState, narrow: bool) -> Option<HeaderMenu> {
    let panel = &state.agent_board;
    let workspace_picker = state.workspaces.len() > 1 && panel.workspace_picker_return.is_some();
    let current = panel.workspace == state.active_workspace_id;
    let refreshable = !workspace_picker && current && (panel.supported || panel.plans_supported);
    let primaries = header_primaries(state);
    // Back to terminals is last, so it moves whenever anything does.
    (narrow && primaries + usize::from(refreshable) >= 2).then_some(HeaderMenu {
        kept: primaries.min(2),
        refresh: refreshable && primaries >= 2,
    })
}
/// Whether `action` is one the header holds, and so one "More actions" may hold instead.
pub fn is_header_action(action: &Action) -> bool {
    matches!(
        action,
        Action::Toggle
            | Action::CheckBoard
            | Action::Edit(EditorKind::Dispatch)
            | Action::Plan(PlanAction::NewGoal)
            | Action::Team(TeamAction::Open(_) | TeamAction::ConfirmStop(true))
    )
}
/// The actions "More actions" holds on a narrow board, in order.
pub fn header_menu_actions(state: &AppState) -> Vec<Action> {
    let Some(menu) = header_menu(state, true) else {
        return Vec::new();
    };
    let mut actions: Vec<Action> = board_actions(state)
        .into_iter()
        .skip(menu.kept)
        .filter_map(|cell| cell.2)
        .collect();
    if menu.refresh {
        actions.push(Action::CheckBoard);
    }
    actions.push(Action::Toggle);
    actions
}
/// How many of the board's actions the header shows.
pub(super) fn header_primaries(state: &AppState) -> usize {
    let panel = &state.agent_board;
    let workspace_picker = state.workspaces.len() > 1 && panel.workspace_picker_return.is_some();
    if workspace_picker || panel.workspace != state.active_workspace_id {
        return 0;
    }
    board_actions(state).len()
}
