use super::{
    Action, AgentBoard, Appearance, BOARD_CONTEXT_LINE_HEIGHT, BOARD_CONTEXT_POLICY_LINE_HEIGHT,
    BOARD_EXPLANATION_LINE_HEIGHT, BOARD_ITEM_GAP, BOARD_MAX_WIDTH, BOARD_META_LINE_HEIGHT,
    BOARD_RESULT_LINE_HEIGHT, BOARD_SCROLLBAR_GUTTER, BOARD_SECTION_SPACE, BOARD_TEXT_INSET,
    BOARD_WIDE_MARGIN, Board, COMPACT_CONTEXT_WIDTH, COMPACT_TAB_STRIP_WIDTH, Cell, Details,
    Editor, EditorKind, INBOX_MESSAGE_LINE_HEIGHT, PlanAction, PlanView, Rows, Tab, activity_rows,
    attention, button, control, details_header, details_rows, editor_rows, feedback, inbox_compose,
    inbox_header, inbox_openers, inbox_rows, label,
    label_layout::{finish_layout, measure_board_label, wrapped_label_lines},
    navigation_row, participant_action_width, participant_heading, participant_refresh_rows,
    participants_rows, plans, setup_step, task_rows,
};
use crate::{
    geometry::Rect,
    state::{AppState, WorkspaceView},
};
use daedalus_proto::agent_bus::Request;
use uuid::Uuid;

const SETUP_BUTTON_SPAN: f32 = 160.;

mod scroll;

pub use scroll::BoardScroll;
use scroll::{board_scroll, focused_extent, scroll_window};

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub rect: Rect,
    pub clip: Option<Rect>,
    pub label: String,
    pub description: Option<String>,
    pub appearance: Appearance,
    pub action: Option<Action>,
}

impl Item {
    pub fn refresh_icon_only(&self, scale: f32) -> bool {
        matches!(
            self.action,
            Some(Action::CheckBoard | Action::Request(Request::List) | Action::RefreshActivity)
        ) && self.rect.width < 60. * scale
    }

    pub fn visible_rect(&self) -> Rect {
        self.clip.map_or(self.rect, |clip| {
            self.rect
                .intersection(clip)
                .unwrap_or(Rect::new(0., 0., 0., 0.))
        })
    }

    pub(crate) fn checkbox_bounds(&self, scale: f32) -> Rect {
        let inset = BOARD_TEXT_INSET * scale;
        let size = (14. * scale)
            .min(self.rect.height)
            .min((self.rect.width - 2. * inset).max(0.));
        Rect::new(
            self.rect.x + inset,
            self.rect.y + (self.rect.height - size) / 2.,
            size,
            size,
        )
    }

    pub fn task_recipient<'a>(&self, panel: &'a AgentBoard) -> Option<&'a str> {
        let Some(Action::TaskDetails(id)) = self.action else {
            return None;
        };
        panel
            .snapshot
            .as_ref()?
            .task(id)
            .map(|task| task.to.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardLayout {
    pub bounds: Rect,
    pub inspector: Option<Rect>,
    pub inspector_scroll: Option<BoardScroll>,
    pub list_scroll: Option<BoardScroll>,
    pub editor_footer: Option<Rect>,
    pub editor_session: Option<Uuid>,
    pub items: Vec<Item>,
}

impl BoardLayout {
    pub fn action_at(&self, x: f32, y: f32) -> Option<&Item> {
        self.items
            .iter()
            .find(|item| item.action.is_some() && item.visible_rect().contains(x, y))
    }
}

fn attention_button_width(label: &str, card_width: f32, scale: f32) -> f32 {
    ((label.len() as f32 * 7. + 23.).min(164.) * scale).min(card_width * 0.47)
}

fn attention_title_height(title: &str, width: f32, scale: f32) -> f32 {
    let lines = wrapped_label_lines(title, width, scale, Appearance::AttentionTitle).min(2);
    (lines as f32 * BOARD_CONTEXT_LINE_HEIGHT * scale).ceil()
}

fn setup_button_width(width: f32, scale: f32) -> f32 {
    (SETUP_BUTTON_SPAN * scale).min(width / 2.)
}

fn setup_guidance_rows(text: &str, action_label: &str, width: f32, scale: f32) -> Rows {
    let label_row = label(text, Appearance::Explanation);
    let action = button(action_label, Action::SetupNext);
    let inline_width =
        width - setup_button_width(width, scale) - (2. * BOARD_TEXT_INSET + BOARD_ITEM_GAP) * scale;
    if width >= 2. * SETUP_BUTTON_SPAN * scale
        && wrapped_label_lines(text, inline_width, scale, Appearance::Explanation) == 1
    {
        vec![vec![label_row, action]]
    } else {
        vec![vec![label_row], vec![action]]
    }
}

/// How the header states the approval policy. The policy buttons keep the mode's own label.
fn policy_status(mode: daedalus_proto::agent_bus::ApprovalMode) -> &'static str {
    match mode {
        daedalus_proto::agent_bus::ApprovalMode::RequireApproval => "Approval required",
        daedalus_proto::agent_bus::ApprovalMode::AutoStart => "Direct dispatch",
    }
}

fn context_row_geometry(
    lead: &str,
    policy: &str,
    width: f32,
    scale: f32,
    compact: bool,
) -> (f32, f32, f32) {
    let half = width / 2.;
    let gap = BOARD_ITEM_GAP * scale;
    // The policy takes only the room its words need, so it reads with the orchestrator line
    // instead of floating halfway across the board.
    let (policy_width, policy_height) = {
        let (_, natural_width) =
            measure_board_label(policy, f32::INFINITY, scale, Appearance::ContextPolicy);
        let fitted = natural_width.ceil().min(half);
        let lines = if fitted >= natural_width {
            1
        } else {
            wrapped_label_lines(policy, fitted, scale, Appearance::ContextPolicy)
        };
        let height = if compact {
            lines as f32 * BOARD_CONTEXT_POLICY_LINE_HEIGHT
        } else {
            0.
        };
        (fitted, height)
    };
    // Desktop rows end one gap short of the column like every other row; the compact header
    // runs the policy to the edge.
    let lead_width = width - policy_width - if compact { 0. } else { gap };
    let inset = if compact {
        BOARD_TEXT_INSET
    } else {
        2. * BOARD_TEXT_INSET
    };
    let text_width = lead_width - inset * scale - gap;
    let lines = wrapped_label_lines(lead, text_width, scale, Appearance::Context);
    let padding = if compact { BOARD_ITEM_GAP } else { 8. };
    let height = ((lines as f32 * BOARD_CONTEXT_LINE_HEIGHT).max(policy_height) + padding) * scale;
    // The row painter removes one gap from each column. Keep only the interior gap.
    (lead_width, policy_width + gap, height)
}

fn board_body_row_height(line: &[Cell], standard: f32, scale: f32, width: f32) -> f32 {
    match line {
        [
            (_, Appearance::Input | Appearance::DisabledPicker, _)
            | (_, _, Some(Action::ParticipantPicker(_, _))),
        ] => (crate::geometry::FIELD_HEIGHT + 3.) * scale,
        [
            (title, Appearance::AttentionTitle, None),
            (reason, Appearance::AttentionReason, None),
            (label, _, _),
        ] => {
            let card = (width - BOARD_ITEM_GAP * scale).max(0.);
            let text = card
                - attention_button_width(label, card, scale)
                - (5. + 2. * BOARD_TEXT_INSET) * scale;
            let lines =
                wrapped_label_lines(reason, text, scale, Appearance::AttentionReason).min(2);
            (13. + lines as f32 * BOARD_EXPLANATION_LINE_HEIGHT) * scale
                + attention_title_height(title, text, scale)
        }
        [
            (text, Appearance::Explanation, None),
            (_, _, Some(Action::SetupNext)),
        ] => {
            let available = width
                - setup_button_width(width, scale)
                - (2. * BOARD_TEXT_INSET + BOARD_ITEM_GAP) * scale;
            let lines = wrapped_label_lines(text, available, scale, Appearance::Explanation);
            standard.max((lines as f32 * BOARD_EXPLANATION_LINE_HEIGHT + 8.) * scale)
        }
        [(text, appearance @ Appearance::ParticipantHeading { .. }, None)] => {
            let available = width - (2. * BOARD_TEXT_INSET + BOARD_ITEM_GAP) * scale;
            let lines = wrapped_label_lines(text, available, scale, *appearance);
            standard.max((lines as f32 * BOARD_CONTEXT_LINE_HEIGHT + 8.) * scale)
        }
        [(_, Appearance::ResultBody, None)] => standard.min(BOARD_RESULT_LINE_HEIGHT * scale),
        [(_, Appearance::MessageBody, None)] => standard.min(INBOX_MESSAGE_LINE_HEIGHT * scale),
        [(_, Appearance::BoardMeta, None)] => standard.min((BOARD_META_LINE_HEIGHT + 8.) * scale),
        [(_, Appearance::BriefLine, None)] => standard.min(21. * scale),
        [
            (
                text,
                appearance @ (Appearance::Explanation
                | Appearance::SectionStatus { .. }
                | Appearance::BoardFeedback { .. }),
                None,
            ),
        ] => {
            let available = width - (2. * BOARD_TEXT_INSET + BOARD_ITEM_GAP) * scale;
            let lines = wrapped_label_lines(text, available, scale, *appearance);
            (lines as f32 * BOARD_EXPLANATION_LINE_HEIGHT + 8.) * scale
        }
        _ => standard,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_inspector(
    panel: &AgentBoard,
    header: Vec<Cell>,
    rows: Rows,
    bounds: Rect,
    header_height: f32,
    scale: f32,
    gutter_outside: bool,
    push: &mut impl FnMut(Vec<Cell>, f32, f32, f32, f32, Option<Rect>),
) -> BoardScroll {
    let gutter = BOARD_SCROLLBAR_GUTTER * scale;
    push(
        header,
        bounds.y,
        header_height,
        bounds.x,
        bounds.width,
        None,
    );
    let inset = 4. * scale;
    let viewport = Rect::new(
        bounds.x,
        bounds.y + header_height + inset,
        bounds.width + if gutter_outside { gutter } else { 0. },
        (bounds.height - header_height - 2. * inset).max(0.),
    );
    let actions = rows
        .iter()
        .flat_map(|line| line.iter().filter_map(|cell| cell.2.clone()))
        .collect();
    if viewport.height <= 0. {
        return board_scroll(viewport, scale, 0., 0., actions, None);
    }
    let span = if gutter_outside {
        bounds.width
    } else {
        (viewport.width - gutter).max(0.)
    };
    let mut offsets = Vec::with_capacity(rows.len() + 1);
    offsets.push(0.);
    for line in &rows {
        let height = board_body_row_height(line, header_height, scale, span).min(viewport.height);
        offsets.push(offsets.last().unwrap() + height);
    }
    let focused = focused_extent(panel, &rows, &offsets, viewport.height);
    let (visible, offset) = scroll_window(
        &offsets,
        viewport.height,
        panel.inspector_offset * scale,
        focused.as_ref().map(|(_, extent)| extent),
    );
    for (index, line) in rows
        .into_iter()
        .enumerate()
        .skip(visible.start)
        .take(visible.len())
    {
        push(
            line,
            viewport.y + offsets[index] - offset,
            offsets[index + 1] - offsets[index],
            viewport.x,
            span,
            Some(viewport),
        );
    }
    board_scroll(
        viewport,
        scale,
        *offsets.last().unwrap(),
        offset,
        actions,
        focused,
    )
}

/// Breakpoints and derived spans that every section of the board layout reads.
struct BoardFlags<'a> {
    scale: f32,
    wide: bool,
    refresh_span: f32,
    current: bool,
    workspace_picker: bool,
    current_workspace: Option<&'a WorkspaceView>,
    goal_editor: Option<&'a Editor>,
    split_goal: bool,
    board_editor: Option<&'a Editor>,
    pad: f32,
    w: f32,
    x: f32,
    width: usize,
    gap: f32,
    split_inbox: bool,
    list_span: f32,
    inspector_span: f32,
    row_height: f32,
    capacity: usize,
    compact_details: bool,
    roomy_context: bool,
    title_refresh: bool,
    context_refresh: bool,
    header_refresh: bool,
    stacked_refresh: bool,
    inline_refresh_span: f32,
    back_span: f32,
    stacked_picker: bool,
    title_span: f32,
    picker_row: usize,
    picker_left: f32,
    picker_width: f32,
}

impl<'a> BoardFlags<'a> {
    fn compute(state: &'a AppState, bounds: Rect, scale: f32) -> Self {
        let panel = &state.agent_board;
        let wide = bounds.width >= 860. * scale;
        let wide_header = bounds.width > COMPACT_CONTEXT_WIDTH * scale;
        let refresh_span = (if wide_header { 36. } else { 44. } + BOARD_ITEM_GAP) * scale;
        let current = panel.workspace == state.active_workspace_id;
        let workspace_picker =
            state.workspaces.len() > 1 && panel.workspace_picker_return.is_some();
        let current_workspace = state
            .active_workspace()
            .filter(|_| state.workspaces.len() > 1);
        let goal_editor = panel.editor.as_ref().filter(|editor| {
            !workspace_picker
                && current
                && panel.plans_supported
                && editor.kind == EditorKind::NewGoal
        });
        let split_goal = wide
            && goal_editor.is_some()
            && panel.supported
            && panel.snapshot.is_some()
            && panel.plans.view.is_none();
        let board_editor = panel
            .editor
            .as_ref()
            .filter(|_| !workspace_picker && goal_editor.is_none());

        // Desktop layouts get a real margin; phone-width layouts keep every pixel.
        let pad = if wide {
            BOARD_WIDE_MARGIN
        } else if bounds.width >= 480. * scale {
            16.
        } else {
            8.
        } * scale;
        let w = (bounds.width - 2. * pad).clamp(0., BOARD_MAX_WIDTH * scale);
        let x = bounds.x + (bounds.width - w) / 2.;
        let width = text_columns(w, scale);
        let gap = 24. * scale;
        let split_inbox = wide
            && current
            && panel.tab == Tab::Inbox
            && panel.details.is_none()
            && panel.plans.view.is_none()
            && panel.editor.is_none()
            && panel.inbox_member.is_some()
            && panel.snapshot.is_some();
        // The list keeps a readable measure on wide screens; the inspector takes the rest.
        let list_span = if split_inbox {
            (w - gap) * 0.30
        } else {
            let room = (w - gap).max(0.);
            (room * 0.45).clamp((360. * scale).min(room), 640. * scale)
        };
        let inspector_span = w - gap - list_span;
        let minimum_rows = if panel
            .editor
            .as_ref()
            .is_some_and(|editor| !editor.kind.is_plan())
        {
            4.
        } else {
            3.
        };
        let row_height = ((crate::geometry::BUTTON_HEIGHT + 3.) * scale)
            .min((bounds.height - pad * 2.) / minimum_rows)
            .max(1.);
        let capacity = ((bounds.height - pad * 2.) / row_height).floor().max(1.) as usize;
        let compact_details =
            !wide && panel.details.is_some() && board_editor.is_none() && goal_editor.is_none();
        let roomy_context = capacity >= if compact_details { 9 } else { 7 };
        let show_refresh =
            !workspace_picker && current && (panel.supported || panel.plans_supported);
        let title_refresh = show_refresh && wide_header;
        let context_refresh = show_refresh
            && !title_refresh
            && roomy_context
            && panel.supported
            && panel.snapshot.is_some()
            && (panel.editor.is_none() || split_goal)
            && panel.plans.view.is_none()
            && (panel.details.is_none() || wide || compact_details);
        let header_refresh = show_refresh && !context_refresh;
        let stacked_refresh = header_refresh && w < 460. * scale && capacity >= 7;
        let inline_refresh_span = if header_refresh && !stacked_refresh {
            if w < 460. * scale {
                refresh_span.min(w * 0.22)
            } else {
                refresh_span
            }
        } else {
            0.
        };
        let back_span = (144. * scale).min(w * 0.55);
        // Leave room for an editor heading, field, and footer when stacking the header.
        let stacked_picker = current_workspace.is_some() && w < 520. * scale && capacity >= 5;
        let title_space = (w - back_span - inline_refresh_span).max(0.);
        let picker_span = if current_workspace.is_some() && !stacked_picker {
            (w * 0.32).min(240. * scale).min(title_space * 0.55)
        } else {
            0.
        };
        let title_span = if title_refresh {
            (140. * scale).min(title_space - picker_span)
        } else {
            title_space - picker_span
        };
        let (picker_row, picker_left, picker_width) = if stacked_picker {
            let start = if stacked_refresh {
                w.min(refresh_span)
            } else {
                0.
            };
            (1, x + start, w - start)
        } else {
            (
                0,
                x + w
                    - back_span
                    - picker_span
                    - if title_refresh {
                        0.
                    } else {
                        inline_refresh_span
                    },
                picker_span,
            )
        };
        Self {
            scale,
            wide,
            refresh_span,
            current,
            workspace_picker,
            current_workspace,
            goal_editor,
            split_goal,
            board_editor,
            pad,
            w,
            x,
            width,
            gap,
            split_inbox,
            list_span,
            inspector_span,
            row_height,
            capacity,
            compact_details,
            roomy_context,
            title_refresh,
            context_refresh,
            header_refresh,
            stacked_refresh,
            inline_refresh_span,
            back_span,
            stacked_picker,
            title_span,
            picker_row,
            picker_left,
            picker_width,
        }
    }

    fn text_columns(&self, span: f32) -> usize {
        text_columns(span, self.scale)
    }
}

fn text_columns(span: f32, scale: f32) -> usize {
    ((span / scale - 18.) / 7.).max(9.) as usize
}

fn workspace_label(state: &AppState, workspace: &WorkspaceView) -> String {
    crate::sidebar_content::workspace_display_label(workspace, &state.workspaces)
}

/// The items placed so far and the body state the layout sections hand on to each other.
struct LayoutBuilder {
    bounds: Rect,
    scale: f32,
    pad: f32,
    row_height: f32,
    refresh_span: f32,
    goal_editor: bool,
    tab: Tab,
    items: Vec<Item>,
    rows: Rows,
    top: usize,
    context_extra: f32,
    inspector: Option<(Vec<Cell>, Rows, f32)>,
    inspector_footer: Option<Vec<Cell>>,
    editor_actions: Option<Vec<Cell>>,
}

impl LayoutBuilder {
    fn new(flags: &BoardFlags, tab: Tab, bounds: Rect) -> Self {
        Self {
            bounds,
            scale: flags.scale,
            pad: flags.pad,
            row_height: flags.row_height,
            refresh_span: flags.refresh_span,
            goal_editor: flags.goal_editor.is_some(),
            tab,
            items: Vec::new(),
            rows: Vec::new(),
            top: 0,
            context_extra: 0.,
            inspector: None,
            inspector_footer: None,
            editor_actions: None,
        }
    }

    fn row_y(&self, row: usize) -> f32 {
        self.bounds.y + self.pad + row as f32 * self.row_height
    }

    /// Row position once the context rows have grown past their standard height.
    fn body_row_y(&self, row: usize) -> f32 {
        self.row_y(row) + self.context_extra
    }

    fn push(
        &mut self,
        line: Vec<Cell>,
        y: f32,
        height: f32,
        left: f32,
        span: f32,
        viewport: Option<Rect>,
    ) {
        let (bounds, scale, row_height, refresh_span) =
            (self.bounds, self.scale, self.row_height, self.refresh_span);
        let clip_for =
            |rect: Rect| viewport.filter(|view| rect.y < view.y || rect.bottom() > view.bottom());
        let shows = |rect: Rect| {
            rect.width > 0.
                && rect.height > 0.
                && viewport.map_or(rect.bottom() <= bounds.bottom(), |view| {
                    rect.intersection(view).is_some()
                })
        };
        if let [
            (title, Appearance::AttentionTitle, None),
            (reason, Appearance::AttentionReason, None),
            (button, appearance, action),
        ] = line.as_slice()
        {
            let width = (span - BOARD_ITEM_GAP * scale).max(0.);
            let height = (height - 3. * scale).max(0.);
            let card = Rect::new(left, y, width, height);
            if !shows(card) {
                return;
            }
            let inset = (5. * scale).min(height * 0.15);
            let button_width = attention_button_width(button, width, scale);
            let button_height = (height - 2. * inset).min(30. * scale);
            let button_left = card.right() - inset - button_width;
            let text_width = (button_left - left).max(0.);
            let title_height =
                attention_title_height(title, text_width - 2. * BOARD_TEXT_INSET * scale, scale)
                    .min((height - 2. * inset - BOARD_EXPLANATION_LINE_HEIGHT * scale).max(0.));
            let reason_y = y + inset + title_height;
            self.items.extend(
                [
                    Item {
                        clip: None,
                        rect: card,
                        label: String::new(),
                        description: None,
                        appearance: Appearance::AttentionSurface,
                        action: None,
                    },
                    Item {
                        clip: None,
                        rect: Rect::new(left, y + inset, text_width, title_height),
                        label: title.clone(),
                        description: None,
                        appearance: Appearance::AttentionTitle,
                        action: None,
                    },
                    Item {
                        clip: None,
                        rect: Rect::new(
                            left,
                            reason_y,
                            text_width,
                            card.bottom() - inset - reason_y,
                        ),
                        label: reason.clone(),
                        description: None,
                        appearance: Appearance::AttentionReason,
                        action: None,
                    },
                    Item {
                        clip: None,
                        rect: Rect::new(
                            button_left,
                            y + (height - button_height) / 2.,
                            button_width,
                            button_height,
                        ),
                        label: button.clone(),
                        description: Some(format!("{title}. {reason}")),
                        appearance: *appearance,
                        action: action.clone(),
                    },
                ]
                .into_iter()
                .filter_map(|mut item| {
                    item.clip = clip_for(item.rect);
                    shows(item.rect).then_some(item)
                }),
            );
            return;
        }
        let navigation = matches!(line.as_slice(), [(_, _, Some(Action::Tab(Tab::Tasks))), ..]);
        let span = if navigation {
            span.min(504. * scale)
        } else {
            span
        };
        let extra = if navigation && bounds.width <= COMPACT_TAB_STRIP_WIDTH * scale {
            0.3
        } else {
            0.
        };
        let gap = BOARD_ITEM_GAP * scale;
        let tab_gaps = if navigation {
            line.len().saturating_sub(1) as f32 * gap
        } else {
            0.
        };
        let inbox_header_widths = match line.as_slice() {
            [
                _,
                (_, _, Some(Action::RefreshInbox(_))),
                (_, _, Some(Action::Edit(EditorKind::Message))),
            ] => {
                let refresh = (132. * scale).min(span / 3.);
                let compose = (156. * scale).min(span / 3.);
                Some([span - refresh - compose, refresh, compose])
            }
            _ => None,
        };
        let trailing_width = match line.as_slice() {
            [_, (_, _, Some(Action::SetupNext))] => Some(setup_button_width(span, scale)),
            [_, (_, _, Some(Action::CloseDetails))] => Some(112. * scale),
            [
                (_, Appearance::Title, None),
                (
                    _,
                    _,
                    Some(
                        Action::Plan(PlanAction::Close | PlanAction::Open(_))
                        | Action::AttentionBack,
                    ),
                ),
            ] => Some(
                if matches!(
                    line.as_slice(),
                    [_, (_, _, Some(Action::Plan(PlanAction::Close)))]
                ) {
                    128.
                } else {
                    88.
                } * scale,
            ),
            [_, (_, _, Some(Action::CancelEdit))] if self.goal_editor => Some(88. * scale),
            [_, (_, _, Some(Action::RefreshInbox(_)))] => Some(132. * scale),
            [_, (_, _, Some(Action::Inbox(_)))] if self.tab == Tab::Inbox => Some(148. * scale),
            // A section heading with one control keeps the control at the end of the row,
            // sized to the control rather than stretched across the board.
            [
                (_, Appearance::Section, None),
                (
                    _,
                    _,
                    Some(
                        Action::CheckBoard
                        | Action::Request(Request::List)
                        | Action::RefreshActivity,
                    ),
                ),
            ] => Some(refresh_span),
            [
                (_, Appearance::Section, None),
                (_, _, Some(Action::FocusApprovals)),
            ] => Some(176. * scale),
            [
                (_, Appearance::Section, None),
                (_, _, Some(Action::Plan(PlanAction::Open(_)))),
            ] => Some(136. * scale),
            _ => None,
        }
        .map(|width| width.min(span / 2.))
        .or_else(|| {
            matches!(
                line.as_slice(),
                [_, (_, _, Some(Action::Edit(EditorKind::Join(_))))]
            )
            .then(|| (172. * scale).min(span * 0.65))
        });
        let refresh_column = match line.as_slice() {
            [(_, _, Some(Action::CheckBoard | Action::Request(Request::List)))] => {
                refresh_span.min(span)
            }
            [(_, _, Some(Action::CheckBoard)), _, ..] => refresh_span.min(span / 2.),
            _ => 0.,
        };
        let standalone_setup = matches!(line.as_slice(), [(_, _, Some(Action::SetupNext))]);
        let other_columns = line.len().saturating_sub(usize::from(refresh_column > 0.));
        let cell_width = match line.as_slice() {
            [(_, _, Some(Action::Edit(EditorKind::Message)))] => span.min(156. * scale),
            _ if standalone_setup => span.min(SETUP_BUTTON_SPAN * scale),
            _ => (span - refresh_column - tab_gaps).max(0.) / (other_columns.max(1) as f32 + extra),
        };
        // Participant actions are sized to their labels; when the row has room, Remove sits
        // apart at its far end.
        let participant_widths = (self.tab == Tab::Participants)
            .then(|| {
                line.iter()
                    .map(participant_action_width)
                    .collect::<Option<Vec<_>>>()
            })
            .flatten()
            .map(|widths: Vec<f32>| {
                let total: f32 = widths.iter().sum::<f32>() * scale;
                let fit = if total > span { span / total } else { 1. };
                widths
                    .into_iter()
                    .map(|width| width * scale * fit)
                    .collect::<Vec<_>>()
            });
        // Admin actions (Set orchestrator, Remove) gather at the far end of the row, away
        // from the routine ones.
        let is_admin = |cell: &Cell| {
            matches!(
                cell,
                (_, Appearance::DisabledRemove(_), _)
                    | (
                        _,
                        _,
                        Some(
                            Action::ConfirmLeave(Some(_))
                                | Action::Lead(_)
                                | Action::SetNudges { .. }
                        )
                    )
            )
        };
        let admin_from = participant_widths
            .as_ref()
            .and_then(|_| line.iter().position(is_admin))
            .filter(|&first| first > 0 && line[first..].iter().all(is_admin));
        let mut offset: f32 = 0.;
        for (index, (label, appearance, action)) in line.into_iter().enumerate() {
            let width = if let Some(widths) = &participant_widths {
                if admin_from == Some(index) {
                    offset = offset.max(span - widths[index..].iter().sum::<f32>());
                }
                widths[index]
            } else if let Some(widths) = inbox_header_widths {
                widths[index]
            } else {
                match trailing_width {
                    Some(trailing) if index == 0 => span - trailing,
                    Some(trailing) => trailing,
                    None if index == 0 && refresh_column > 0. => refresh_column,
                    None if action == Some(Action::Tab(Tab::Participants)) => {
                        cell_width * (1. + extra)
                    }
                    None => cell_width,
                }
            };
            let mut rect = Rect::new(
                left + offset,
                y,
                if navigation {
                    width
                } else {
                    (width - gap).max(0.)
                },
                if height < row_height {
                    height
                } else {
                    height - 3. * scale
                },
            );
            offset += width + if navigation { gap } else { 0. };
            if action == Some(Action::SetupNext) {
                rect = crate::geometry::button_in(rect, scale);
            }
            if !label.is_empty() && shows(rect) {
                self.items.push(Item {
                    rect,
                    clip: clip_for(rect),
                    label,
                    description: None,
                    appearance,
                    action,
                });
            }
        }
    }
}

pub fn layout(state: &AppState, bounds: Rect, scale: f32) -> BoardLayout {
    let panel = &state.agent_board;
    let flags = BoardFlags::compute(state, bounds, scale);
    let mut b = LayoutBuilder::new(&flags, panel.tab, bounds);
    layout_header(&flags, &mut b, state);
    let review_actions = if flags.current && !flags.workspace_picker && flags.board_editor.is_none()
    {
        plans::revision_decisions(panel)
    } else {
        None
    };
    b.top = if flags.stacked_refresh || flags.stacked_picker {
        2
    } else {
        1
    };
    layout_feedback(&flags, &mut b, state);
    layout_body(&flags, &mut b, state);
    layout_goal_editor(&flags, &mut b, state);
    let capacity = ((bounds.height - flags.pad * 2. - b.context_extra) / flags.row_height)
        .floor()
        .max(1.) as usize;
    let body_y = b.body_row_y(b.top);
    let split =
        flags.split_goal || (flags.goal_editor.is_none() && b.inspector.is_some() && flags.wide);
    let list_y = if split {
        body_y - flags.row_height
    } else {
        body_y
    };
    let inspector_bounds = b.inspector.as_ref().map(|(_, _, y)| {
        let (left, span) = if split {
            (flags.x + flags.list_span + flags.gap, flags.inspector_span)
        } else {
            (flags.x, flags.w)
        };
        Rect::new(left, *y, span, (bounds.bottom() - flags.pad - y).max(0.))
    });
    let editor_footer_y = b.body_row_y(capacity - 1) - 1.5 * scale;
    let list_bottom = if b.editor_actions.is_some() || review_actions.is_some() {
        editor_footer_y
    } else {
        bounds.bottom() - flags.pad
    };
    let list_scroll = layout_body_rows(&flags, &mut b, state, split, list_y, list_bottom);
    let (inspector_scroll, goal_footer) = layout_inspector_pane(state, &mut b, inspector_bounds);
    let editor_footer = layout_footer(
        &flags,
        &mut b,
        review_actions,
        goal_footer,
        capacity,
        editor_footer_y,
    );
    finish_layout();
    BoardLayout {
        bounds,
        inspector: inspector_bounds,
        inspector_scroll,
        editor_footer,
        items: b.items,
        list_scroll,
        editor_session: panel.editor.as_ref().map(|editor| editor.session),
    }
}

fn layout_header(flags: &BoardFlags, b: &mut LayoutBuilder, state: &AppState) {
    let (x, w, row_height) = (flags.x, flags.w, flags.row_height);
    b.push(
        vec![button("Back to terminals", Action::Toggle)],
        b.row_y(0),
        row_height,
        x + w - flags.back_span,
        flags.back_span,
        None,
    );
    b.push(
        vec![label("Agent Board", Appearance::Title)],
        b.row_y(0),
        row_height,
        x,
        flags.title_span,
        None,
    );
    if let Some(workspace) = flags.current_workspace {
        b.push(
            vec![button(
                workspace_label(state, workspace),
                Action::WorkspacePicker,
            )],
            b.row_y(flags.picker_row),
            row_height,
            flags.picker_left,
            flags.picker_width,
            None,
        );
    }
    if flags.header_refresh {
        let (row, left, span) = if flags.title_refresh {
            (0, x + flags.title_span, flags.inline_refresh_span)
        } else if flags.stacked_refresh {
            (1, x, w.min(flags.refresh_span))
        } else {
            (
                0,
                x + w - flags.back_span - flags.inline_refresh_span,
                flags.inline_refresh_span,
            )
        };
        b.push(
            vec![button("Refresh board", Action::CheckBoard)],
            b.row_y(row),
            row_height,
            left,
            span,
            None,
        );
    }
}

fn layout_feedback(flags: &BoardFlags, b: &mut LayoutBuilder, state: &AppState) {
    let (x, w, row_height, scale) = (flags.x, flags.w, flags.row_height, flags.scale);
    if !flags.workspace_picker
        && let Some((message, failed)) = feedback(state)
    {
        let row = vec![label(message, Appearance::BoardFeedback { failed })];
        let height = board_body_row_height(&row, row_height, scale, w);
        let count = (height / row_height).ceil() as usize;
        if b.top + count + 4 <= flags.capacity {
            b.push(row, b.row_y(b.top), count as f32 * row_height, x, w, None);
            b.top += count;
        } else {
            b.rows.push(row);
        }
    }
}

fn layout_body(flags: &BoardFlags, b: &mut LayoutBuilder, state: &AppState) {
    let panel = &state.agent_board;
    let plan_page = if !flags.workspace_picker
        && flags.current
        && panel.plans_supported
        && flags.goal_editor.is_none()
    {
        if let Some(editor) = flags.board_editor {
            editor
                .kind
                .is_plan()
                .then(|| plans::plan_editor_rows(state, editor, flags.width))
        } else if let Some(view) = &panel.plans.view {
            Some(plans::view_rows(state, view, flags.width, true))
        } else if !panel.supported {
            Some(plans::view_rows(
                state,
                &PlanView::Overview,
                flags.width,
                false,
            ))
        } else {
            None
        }
    } else {
        None
    };
    if flags.workspace_picker {
        layout_workspace_picker(b, state);
    } else if let Some((header, plan_rows)) = plan_page {
        if flags.capacity >= 4 {
            b.push(
                header,
                b.row_y(b.top),
                flags.row_height,
                flags.x,
                flags.w,
                None,
            );
            b.top += 1;
        } else {
            b.rows.push(header);
        }
        b.rows.extend(plan_rows);
    } else if let Some(snapshot) = panel
        .snapshot
        .as_ref()
        .filter(|_| flags.current && (flags.goal_editor.is_none() || flags.split_goal))
    {
        layout_snapshot_body(flags, b, state, snapshot);
    } else if flags.current && panel.supported && flags.goal_editor.is_none() {
        layout_board_without_snapshot(flags, b, state);
    }
}

fn layout_workspace_picker(b: &mut LayoutBuilder, state: &AppState) {
    b.rows.extend(
        state
            .workspaces_in_sidebar_order()
            .into_iter()
            .map(|workspace| {
                vec![control(
                    workspace_label(state, workspace),
                    Action::ChooseWorkspace(workspace.id),
                    if Some(workspace.id) == state.active_workspace_id {
                        Appearance::Selected
                    } else {
                        Appearance::Button
                    },
                )]
            }),
    );
}

fn layout_snapshot_body(
    flags: &BoardFlags,
    b: &mut LayoutBuilder,
    state: &AppState,
    snapshot: &Board,
) {
    let (x, w, row_height) = (flags.x, flags.w, flags.row_height);
    let guidance = layout_board_context(flags, b, state, snapshot);
    if let Some(guidance) = guidance {
        b.rows.extend(guidance);
    }
    if let Some(editor) = flags.board_editor {
        let (mut body, actions) = editor_rows(editor, state, snapshot, flags.width, w, flags.scale);
        if flags.capacity >= 4 {
            b.push(
                body.remove(0),
                b.row_y(b.top) + b.context_extra,
                row_height,
                x,
                w,
                None,
            );
            b.top += 1;
            b.editor_actions = Some(actions);
        } else {
            body.push(actions);
        }
        b.rows.extend(body);
    } else {
        layout_board_lists(flags, b, state, snapshot);
    }
}

/// Places the orchestrator context, setup guidance and tab navigation above the list.
/// Returns the guidance rows that did not fit above it.
fn layout_board_context(
    flags: &BoardFlags,
    b: &mut LayoutBuilder,
    state: &AppState,
    snapshot: &Board,
) -> Option<Rows> {
    let panel = &state.agent_board;
    let (x, w, row_height, scale, capacity) = (
        flags.x,
        flags.w,
        flags.row_height,
        flags.scale,
        flags.capacity,
    );
    let (compact_details, refresh_span) = (flags.compact_details, flags.refresh_span);
    let lead_name = snapshot.orchestrator.as_deref();
    let lead_online = lead_name.is_some_and(|name| snapshot.participant_online(name));
    let lead = lead_name.map_or_else(
        || "No orchestrator selected".into(),
        |name| {
            format!(
                "Orchestrator · {name} · {}",
                if lead_online { "Online" } else { "Offline" }
            )
        },
    );
    let mut status = vec![
        label(lead, Appearance::Section),
        label(policy_status(snapshot.mode), Appearance::Muted),
    ];
    if flags.context_refresh {
        status.push(button("Refresh board", Action::CheckBoard));
    }
    if lead_online {
        status.push(control(
            snapshot.mode.submit_label(),
            Action::Edit(EditorKind::Dispatch),
            Appearance::Primary,
        ));
    }
    // Keep the action bar the same on every tab so it does not shift as tabs change. With
    // Propose task beside it, New goal is the second choice rather than a second primary.
    if flags.goal_editor.is_none() && plans::can_create(state) {
        status.push(control(
            "New goal",
            Action::Plan(PlanAction::NewGoal),
            if lead_online {
                Appearance::Button
            } else {
                Appearance::Primary
            },
        ));
    }
    let navigation = navigation_row(panel.tab);
    let guidance_span = w.min(540. * scale);
    let mut guidance = (!lead_online
        && panel.tab != Tab::Participants
        && panel.editor.is_none()
        && panel.details.is_none())
    .then(|| {
        let step = setup_step(state, snapshot, false);
        setup_guidance_rows(step.detail(), step.label(), guidance_span, scale)
    });
    let actions = status.split_off(2);
    let narrow_context = b.bounds.width <= COMPACT_CONTEXT_WIDTH * scale;
    let actions_span: f32 = actions
        .iter()
        .map(|(_, _, action)| match action {
            Some(Action::CheckBoard) => refresh_span,
            _ => 134. * scale,
        })
        .sum();
    let stacked_actions =
        !actions.is_empty() && (narrow_context || w < 380. * scale + actions_span);
    let context_fits = flags.roomy_context
        && (!compact_details || capacity.saturating_sub(b.top) >= 4 + usize::from(stacked_actions));
    if flags.board_editor.is_none() && context_fits {
        // Desktop widths put the actions at the end of the tab row, which saves a row and
        // keeps the orchestrator line free to read.
        let inline_actions = flags.wide && !actions.is_empty() && !stacked_actions;
        let status_span = if stacked_actions || inline_actions {
            w
        } else {
            w - actions_span
        };
        let mut policy = status.pop().unwrap();
        if narrow_context {
            policy.1 = Appearance::ContextPolicy;
        }
        let (lead_span, policy_span, required) =
            context_row_geometry(&status[0].0, &policy.0, status_span, scale, narrow_context);
        let downstream = 3 + usize::from(stacked_actions);
        let limit = capacity.saturating_sub(b.top + downstream).max(1) as f32 * row_height;
        let min = if narrow_context && stacked_actions {
            ((crate::geometry::BUTTON_HEIGHT - BOARD_ITEM_GAP) * scale).min(row_height)
        } else {
            row_height
        };
        let height = required.clamp(min, limit);
        status[0].1 = Appearance::Context;
        b.push(status, b.row_y(b.top), height, x, lead_span, None);
        b.push(
            vec![policy],
            b.row_y(b.top),
            height,
            x + lead_span,
            policy_span,
            None,
        );
        b.context_extra = height - row_height;
        if stacked_actions {
            b.top += 1;
            b.push(
                actions.clone(),
                b.row_y(b.top) + b.context_extra,
                row_height,
                x,
                actions_span.min(w),
                None,
            );
        } else if !inline_actions {
            b.push(
                actions.clone(),
                b.row_y(b.top),
                row_height,
                x + status_span,
                actions_span,
                None,
            );
        }
        b.top += 1;
        if let Some(lines) = guidance.as_ref() {
            let height =
                |line: &[Cell]| board_body_row_height(line, row_height, scale, guidance_span);
            let total: f32 = lines.iter().map(|line| height(line)).sum();
            let needed = (total / row_height).ceil() as usize;
            if capacity.saturating_sub(b.top) >= needed + 3 {
                let mut y = b.row_y(b.top) + b.context_extra;
                for line in guidance.take().unwrap() {
                    let height = height(&line);
                    b.push(line, y, height, x, guidance_span, None);
                    y += height;
                }
                b.top += needed;
                b.context_extra += total - needed as f32 * row_height;
            }
        }
        let navigation_y = b.row_y(b.top) + b.context_extra;
        if inline_actions {
            let gap = BOARD_ITEM_GAP * scale;
            b.push(
                navigation,
                navigation_y,
                row_height,
                x,
                (w - actions_span - gap).max(0.),
                None,
            );
            b.push(
                actions,
                navigation_y,
                row_height,
                x + w - actions_span,
                actions_span,
                None,
            );
        } else {
            b.push(navigation, navigation_y, row_height, x, w, None);
        }
        b.top += 1;
    } else if flags.board_editor.is_none() && (panel.details.is_none() || compact_details) {
        if compact_details && capacity.saturating_sub(b.top) >= 3 {
            b.push(navigation, b.row_y(b.top), row_height, x, w, None);
            b.top += 1;
        } else {
            b.rows.push(navigation);
        }
        b.rows.push(status);
        if !actions.is_empty() {
            b.rows.push(actions);
        }
    }
    guidance
}

/// Fills the list with the active tab's rows and opens the details inspector.
fn layout_board_lists(
    flags: &BoardFlags,
    b: &mut LayoutBuilder,
    state: &AppState,
    snapshot: &Board,
) {
    let panel = &state.agent_board;
    let (x, w, row_height, scale, wide) =
        (flags.x, flags.w, flags.row_height, flags.scale, flags.wide);
    let (width, list_span, inspector_span) = (flags.width, flags.list_span, flags.inspector_span);
    if panel.details.is_none() || wide {
        let tab_rows = match panel.tab {
            Tab::Tasks => {
                let mut tasks = attention::attention_rows(state, snapshot);
                if panel.plans_supported {
                    let list_width = if wide && (panel.details.is_some() || flags.split_goal) {
                        flags.text_columns(list_span)
                    } else {
                        width
                    };
                    tasks.extend(plans::compact_rows(panel, list_width));
                }
                tasks.extend(task_rows(
                    panel,
                    snapshot,
                    wide && panel.details.is_none() && !flags.split_goal,
                ));
                tasks
            }
            Tab::Participants => {
                // Pack against the width rows actually get, which loses the scrollbar gutter
                // when the margin is too narrow to hold it.
                let gutter = BOARD_SCROLLBAR_GUTTER * scale;
                let span = if flags.pad >= gutter {
                    w
                } else {
                    (w - gutter).max(0.)
                };
                participants_rows(state, snapshot, span / scale)
            }
            Tab::Inbox if flags.split_inbox => {
                let mut header = inbox_header(panel);
                header.extend(inbox_compose(snapshot));
                b.inspector = Some((
                    header,
                    inbox_rows(panel, snapshot, inspector_span - 10. * scale, scale),
                    b.row_y(b.top) + b.context_extra,
                ));
                b.top += 1;
                let mut roster = vec![vec![label("Inbox participants", Appearance::Section)]];
                roster.extend(inbox_openers(panel, snapshot, false));
                roster
            }
            Tab::Inbox => {
                let mut inbox = Vec::new();
                if let Some(name) = &panel.inbox_member {
                    let mut toolbar = vec![control(
                        format!("Inbox recipient · {name}"),
                        Action::InboxPicker,
                        Appearance::Input,
                    )];
                    toolbar.extend(inbox_compose(snapshot));
                    let header = inbox_header(panel);
                    if flags.capacity.saturating_sub(b.top) >= 3 && b.rows.is_empty() {
                        for controls in [toolbar, header] {
                            b.push(
                                controls,
                                b.row_y(b.top) + b.context_extra,
                                row_height,
                                x,
                                w,
                                None,
                            );
                            b.top += 1;
                        }
                    } else {
                        inbox.extend([toolbar, header]);
                    }
                    if panel.inbox_picker_open {
                        inbox.extend(inbox_openers(panel, snapshot, true));
                    }
                }
                inbox.extend(inbox_rows(panel, snapshot, w - 10. * scale, scale));
                inbox
            }
            Tab::Activity => {
                let span = if wide && panel.details.is_some() {
                    list_span
                } else {
                    w
                };
                activity_rows(panel, snapshot, span - 10. * scale, scale)
            }
        };
        b.rows.extend(tab_rows);
    }
    if let Some(selection) = panel.details {
        let header_y = b.row_y(b.top) + b.context_extra;
        b.top += 1;
        let span = if wide { inspector_span } else { w };
        let mut detail_rows = details_rows(
            state,
            panel,
            snapshot,
            selection,
            if wide {
                flags.text_columns(inspector_span)
            } else {
                width
            },
            (span - 10. * scale).max(0.),
            scale,
        );
        // Approve and Reject stay pinned below a long brief, like a goal revision's decision.
        if let Some(index) = detail_rows.iter().position(|line| {
            matches!(
                line.as_slice(),
                [
                    (_, _, Some(Action::Approve(_))),
                    (_, _, Some(Action::Reject(_)))
                ]
            )
        }) {
            b.inspector_footer = Some(detail_rows.remove(index));
        }
        if wide {
            b.inspector = Some((details_header(selection, snapshot), detail_rows, header_y));
        } else {
            b.rows.extend(detail_rows);
            b.inspector = Some((
                details_header(selection, snapshot),
                std::mem::take(&mut b.rows),
                header_y,
            ));
        }
    }
}

/// The board is supported but no snapshot has arrived: show navigation and the cached roster.
fn layout_board_without_snapshot(flags: &BoardFlags, b: &mut LayoutBuilder, state: &AppState) {
    let panel = &state.agent_board;
    if flags.capacity.saturating_sub(b.top) >= 3 {
        b.push(
            navigation_row(panel.tab),
            b.row_y(b.top),
            flags.row_height,
            flags.x,
            flags.w,
            None,
        );
        b.top += 1;
    } else {
        b.rows.push(navigation_row(panel.tab));
    }
    if panel.tab == Tab::Participants {
        b.rows.extend(participant_refresh_rows(panel));
        if let Some(roster) = &panel.participant_roster {
            if roster.participants.is_empty() {
                b.rows.push(vec![label(
                    "No participants are registered.",
                    Appearance::Muted,
                )]);
            }
            b.rows.extend(
                roster
                    .participants
                    .iter()
                    .enumerate()
                    .map(|(index, member)| {
                        participant_heading(member, roster.orchestrator.as_deref(), index > 0, None)
                    }),
            );
        }
    }
}

fn layout_goal_editor(flags: &BoardFlags, b: &mut LayoutBuilder, state: &AppState) {
    let Some(editor) = flags.goal_editor else {
        return;
    };
    let span = if flags.split_goal {
        flags.inspector_span
    } else {
        flags.w
    };
    let (header, mut draft) = plans::plan_editor_rows(state, editor, flags.text_columns(span));
    if !flags.split_goal && !b.rows.is_empty() {
        b.rows.append(&mut draft);
        draft = std::mem::take(&mut b.rows);
    }
    if matches!(
        draft.last().map(Vec::as_slice),
        Some([(_, _, Some(Action::Submit))])
    ) {
        b.inspector_footer = draft.pop();
    }
    let header_y = b.row_y(b.top) + b.context_extra;
    b.top += 1;
    b.inspector = Some((header, draft, header_y));
}

/// Places the scrolling list of body rows and returns its scroll state.
fn layout_body_rows(
    flags: &BoardFlags,
    b: &mut LayoutBuilder,
    state: &AppState,
    split: bool,
    list_y: f32,
    list_bottom: f32,
) -> Option<BoardScroll> {
    let panel = &state.agent_board;
    let (scale, row_height, refresh_span) = (flags.scale, flags.row_height, flags.refresh_span);
    let rows = std::mem::take(&mut b.rows);
    let body_span = |line: &[Cell], span: f32| {
        if matches!(line, [(_, _, Some(Action::RefreshActivity))]) {
            return span.min(refresh_span);
        }
        if matches!(line.first(), Some((_, _, Some(Action::Mode(_))))) {
            return span.min(line.len() as f32 * (136. + BOARD_ITEM_GAP) * scale);
        }
        if matches!(line, [(_, _, Some(Action::SaveMode))]) {
            return span.min((160. + BOARD_ITEM_GAP) * scale);
        }
        if matches!(
            line,
            [(
                _,
                _,
                Some(Action::TaskFilter | Action::Filter(_) | Action::ActivityParticipantPicker)
            )]
        ) {
            return span.min(320. * scale);
        }
        span
    };
    let (list_x, body_width) = if flags.workspace_picker {
        (flags.picker_left, flags.picker_width)
    } else {
        (flags.x, if split { flags.list_span } else { flags.w })
    };
    // With a desktop margin the scrollbar sits in it, so rows keep the column's full width
    // and line up with the header above.
    let gutter = BOARD_SCROLLBAR_GUTTER * scale;
    let outside = flags.pad >= gutter;
    let list_view = Rect::new(
        list_x,
        list_y,
        body_width + if outside { gutter } else { 0. },
        (list_bottom - list_y).max(0.),
    );
    if rows.is_empty() || list_view.height <= 0. {
        return None;
    }
    let span = if outside {
        body_width
    } else {
        (body_width - gutter).max(0.)
    };
    let variable = flags.board_editor.is_none() && panel.plans.view.is_none();
    let mut offsets = Vec::with_capacity(rows.len() + 1);
    offsets.push(0.);
    // Space above each section heading after the first, so sections read as groups.
    let mut leads = Vec::with_capacity(rows.len());
    for (index, line) in rows.iter().enumerate() {
        let lead = if variable
            && index > 0
            && matches!(line.first(), Some((_, Appearance::Section, None)))
        {
            BOARD_SECTION_SPACE * scale
        } else {
            0.
        };
        let height = if variable
            || matches!(
                line.as_slice(),
                [(_, Appearance::BoardFeedback { .. }, None)]
            ) {
            board_body_row_height(line, row_height, scale, span)
        } else {
            row_height
        };
        leads.push(lead);
        offsets.push(offsets.last().unwrap() + (lead + height).min(list_view.height));
    }
    let actions = rows
        .iter()
        .flat_map(|line| line.iter().filter_map(|cell| cell.2.clone()))
        .collect();
    let focused = focused_extent(panel, &rows, &offsets, list_view.height);
    // Opening an inspector reflows the list. Keep the entry visible until
    // the user scrolls the list or focuses another list control.
    let inspected = if split && panel.reveal_inspected_entry && focused.is_none() {
        let entry = panel.details.map(|details| match details {
            Details::Task(task) | Details::Cancel { task, .. } => panel
                .attention_return
                .as_ref()
                .filter(|target| target.opens_task(task))
                .map_or(Action::TaskDetails(task), |target| {
                    Action::Attention(target.clone())
                }),
            Details::Result(sequence) => Action::ResultDetails(sequence),
        });
        entry.and_then(|entry| {
            rows.iter()
                .position(|line| line.iter().any(|cell| cell.2.as_ref() == Some(&entry)))
                .map(|row| offsets[row]..offsets[row + 1])
        })
    } else {
        None
    };
    let (visible, offset) = scroll_window(
        &offsets,
        list_view.height,
        panel.list_offset * scale,
        focused
            .as_ref()
            .map(|(_, extent)| extent)
            .or(inspected.as_ref()),
    );
    for (index, line) in rows
        .into_iter()
        .enumerate()
        .skip(visible.start)
        .take(visible.len())
    {
        let lead = leads[index];
        let height = offsets[index + 1] - offsets[index] - lead;
        let line_span = body_span(&line, span);
        b.push(
            line,
            list_y + offsets[index] + lead - offset,
            height,
            list_x,
            line_span,
            Some(list_view),
        );
    }
    Some(board_scroll(
        list_view,
        scale,
        *offsets.last().unwrap(),
        offset,
        actions,
        focused,
    ))
}

/// Places the inspector and the goal editor's submit footer.
/// Returns the inspector's scroll state and the footer rect, if one was placed.
fn layout_inspector_pane(
    state: &AppState,
    b: &mut LayoutBuilder,
    inspector_bounds: Option<Rect>,
) -> (Option<BoardScroll>, Option<Rect>) {
    let panel = &state.agent_board;
    let (row_height, scale) = (b.row_height, b.scale);
    let gutter_outside = b.pad >= BOARD_SCROLLBAR_GUTTER * scale;
    let inspector_footer = b.inspector_footer.take();
    let mut goal_footer = None;
    let inspector_scroll =
        b.inspector
            .take()
            .zip(inspector_bounds)
            .map(|((header, mut rows, _), bounds)| {
                let (content, footer) = if let Some(submit) = inspector_footer {
                    if bounds.height >= 2. * row_height + 8. * scale {
                        let height = bounds.height - row_height;
                        let content = Rect::new(bounds.x, bounds.y, bounds.width, height);
                        let footer =
                            Rect::new(bounds.x, content.bottom(), bounds.width, row_height);
                        (content, Some((submit, footer)))
                    } else {
                        rows.push(submit);
                        (bounds, None)
                    }
                } else {
                    (bounds, None)
                };
                let scroll = layout_inspector(
                    panel,
                    header,
                    rows,
                    content,
                    row_height,
                    scale,
                    gutter_outside,
                    &mut |line, y, height, left, span, viewport| {
                        b.push(line, y, height, left, span, viewport)
                    },
                );
                if let Some((submit, footer)) = footer {
                    // A task decision starts under the brief it decides on; a goal's submit
                    // ends the form on the right.
                    let decision = submit.len() > 1;
                    let span = (if decision {
                        280.
                    } else {
                        112. + BOARD_ITEM_GAP
                    } * scale)
                        .min(footer.width);
                    let left = if decision {
                        footer.x
                    } else {
                        footer.right() - span
                    };
                    b.push(submit, footer.y, row_height, left, span, None);
                    goal_footer = Some(footer);
                }
                scroll
            });
    (inspector_scroll, goal_footer)
}

/// Places the review decisions or the editor actions in the footer row.
fn layout_footer(
    flags: &BoardFlags,
    b: &mut LayoutBuilder,
    review_actions: Option<Vec<Cell>>,
    goal_footer: Option<Rect>,
    capacity: usize,
    editor_footer_y: f32,
) -> Option<Rect> {
    let (x, w, scale, row_height) = (flags.x, flags.w, flags.scale, flags.row_height);
    let bounds = b.bounds;
    let pad = flags.pad;
    let review_footer = review_actions.map(|actions| {
        let span = w.min(322. * scale);
        b.push(
            actions,
            b.body_row_y(capacity - 1),
            row_height,
            x + w - span,
            span,
            None,
        );
        Rect::new(
            x,
            editor_footer_y,
            (w - 4. * scale).max(0.),
            (bounds.bottom() - pad - editor_footer_y).max(0.),
        )
    });
    let editor_actions = b.editor_actions.take();
    goal_footer.or(review_footer).or_else(|| {
        editor_actions.map(|actions| {
            let back_width = 88.;
            let submit_width = 176.;
            let desired = back_width + if actions.len() > 1 { submit_width } else { 0. };
            let fit = scale.min(w / desired);
            let row = capacity - 1;
            let mut left = x + w - desired * fit;
            for cell in actions {
                let span = if cell.2 == Some(Action::Submit) {
                    submit_width
                } else {
                    back_width
                } * fit;
                b.push(vec![cell], b.body_row_y(row), row_height, left, span, None);
                left += span;
            }
            Rect::new(
                x,
                editor_footer_y,
                (w - 4. * scale).max(0.),
                (bounds.bottom() - pad - editor_footer_y).max(0.),
            )
        })
    })
}
