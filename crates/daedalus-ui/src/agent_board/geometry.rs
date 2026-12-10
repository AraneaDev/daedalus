use super::{
    Action, AgentBoard, Appearance, BOARD_CONTEXT_LINE_HEIGHT, BOARD_EXPLANATION_LINE_HEIGHT,
    BOARD_ITEM_GAP, BOARD_META_LINE_HEIGHT, BOARD_RESULT_LINE_HEIGHT, BOARD_SCROLLBAR_GUTTER,
    BOARD_SECTION_SPACE, BOARD_TEXT_INSET, Board, Cell, Details, Drawer, EditorKind, GoalView,
    INBOX_MESSAGE_LINE_HEIGHT, PlanAction, PlanView, Popover, Rows, activity_rows, attention,
    button, control, details_header, details_rows, editor_rows, feedback, inbox_compose,
    inbox_header, inbox_openers, inbox_rows, label,
    label_layout::{finish_layout, measure_board_label, wrapped_label_lines},
    mission::{self, FrameMode, Region, Regions},
    participant_action_width, participant_heading, participant_refresh_rows, participants_rows,
    plans, setup_step, task_rows,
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
    pub regions: Regions,
    /// Needs you items past the first few scroll inside the band.
    pub needs_you_scroll: Option<BoardScroll>,
    pub team_scroll: Option<BoardScroll>,
    pub work_scroll: Option<BoardScroll>,
    pub conversation_scroll: Option<BoardScroll>,
    pub drawer_scroll: Option<BoardScroll>,
    /// The drawer's fixed footer, or the editor's, when one is placed.
    pub editor_footer: Option<Rect>,
    pub editor_session: Option<Uuid>,
    pub items: Vec<Item>,
}

impl BoardLayout {
    /// The drawer rect, when a drawer is open.
    pub fn drawer(&self) -> Option<Rect> {
        self.regions.drawer
    }

    /// Each region's scroll, in keyboard order.
    pub fn scrolls(&self) -> [(Region, Option<&BoardScroll>); 5] {
        [
            (Region::NeedsYou, self.needs_you_scroll.as_ref()),
            (Region::Team, self.team_scroll.as_ref()),
            (Region::Work, self.work_scroll.as_ref()),
            (Region::Conversation, self.conversation_scroll.as_ref()),
            (Region::Drawer, self.drawer_scroll.as_ref()),
        ]
    }

    /// The region an item is drawn in. The drawer covers what lies under it.
    pub fn region_of(&self, item: &Item) -> Region {
        let rect = item.visible_rect();
        let (x, y) = (rect.x + rect.width / 2., rect.y + rect.height / 2.);
        [
            Region::Drawer,
            Region::NeedsYou,
            Region::Team,
            Region::Work,
            Region::Conversation,
        ]
        .into_iter()
        .find(|region| {
            self.regions
                .rect(*region)
                .is_some_and(|bounds| bounds.contains(x, y))
        })
        .unwrap_or(Region::Header)
    }

    pub fn scroll(&self, region: Region) -> Option<&BoardScroll> {
        match region {
            Region::Team => self.team_scroll.as_ref(),
            Region::Work => self.work_scroll.as_ref(),
            Region::Conversation => self.conversation_scroll.as_ref(),
            Region::Drawer => self.drawer_scroll.as_ref(),
            Region::NeedsYou => self.needs_you_scroll.as_ref(),
            Region::Header => None,
        }
    }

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

fn text_columns(span: f32, scale: f32) -> usize {
    ((span / scale - 18.) / 7.).max(9.) as usize
}

fn workspace_label(state: &AppState, workspace: &WorkspaceView) -> String {
    crate::sidebar_content::workspace_display_label(workspace, &state.workspaces)
}

/// The items placed so far, and the region whose rows are being placed.
struct LayoutBuilder {
    bounds: Rect,
    scale: f32,
    row_height: f32,
    refresh_span: f32,
    goal_editor: bool,
    region: Region,
    /// The region of each row of the next scroll, when one scroll holds several regions.
    row_regions: Vec<Region>,
    items: Vec<Item>,
}

impl LayoutBuilder {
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
        let gap = BOARD_ITEM_GAP * scale;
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
            [_, (_, _, Some(Action::Inbox(_)))] if self.region == Region::Conversation => {
                Some(148. * scale)
            }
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
            _ => (span - refresh_column).max(0.) / other_columns.max(1) as f32,
        };
        // Participant actions are sized to their labels; when the row has room, Remove sits
        // apart at its far end.
        let participant_widths = (self.region == Region::Team)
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
                    None => cell_width,
                }
            };
            let mut rect = Rect::new(
                left + offset,
                y,
                (width - gap).max(0.),
                if height < row_height {
                    height
                } else {
                    height - 3. * scale
                },
            );
            offset += width;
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

/// What the drawer shows: its pinned header, its rows and its fixed footer.
struct DrawerContent {
    header: Vec<Cell>,
    rows: Rows,
    footer: Option<(Vec<Cell>, FooterStyle)>,
    /// Rows take the height their text needs, rather than one row each.
    variable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FooterStyle {
    /// A task decision starts under the brief it decides on.
    Decision,
    /// A goal's submit ends the form on the right.
    Submit,
    /// A revision's Approve and Send back sit at the right.
    Review,
    /// An editor's Back and Submit.
    Editor,
}

fn drawer_content(state: &AppState, span: f32, scale: f32) -> Option<DrawerContent> {
    let panel = &state.agent_board;
    let width = text_columns(span, scale);
    if let Some(editor) = panel.editor.as_ref() {
        if editor.kind.is_plan() {
            if !panel.plans_supported {
                return None;
            }
            let (header, mut rows) = plans::plan_editor_rows(state, editor, width);
            let footer = matches!(
                rows.last().map(Vec::as_slice),
                Some([(_, _, Some(Action::Submit))])
            )
            .then(|| rows.pop())
            .flatten()
            .map(|submit| (submit, FooterStyle::Submit));
            return Some(DrawerContent {
                header,
                rows,
                footer,
                variable: editor.kind == EditorKind::NewGoal,
            });
        }
        let snapshot = panel.snapshot.as_ref()?;
        let (mut body, actions) = editor_rows(editor, state, snapshot, width, span, scale);
        let header = if body.is_empty() {
            Vec::new()
        } else {
            body.remove(0)
        };
        return Some(DrawerContent {
            header,
            rows: body,
            footer: Some((actions, FooterStyle::Editor)),
            variable: false,
        });
    }
    if panel.plans_supported {
        let view = match &panel.plans.view {
            Some(view) => Some((view.clone(), true)),
            None if !panel.supported => Some((PlanView::Overview, false)),
            None => None,
        };
        if let Some((view, back_visible)) = view {
            let (header, rows) = plans::view_rows(state, &view, width, back_visible);
            return Some(DrawerContent {
                header,
                rows,
                footer: plans::revision_decisions(panel).map(|cells| (cells, FooterStyle::Review)),
                variable: false,
            });
        }
    }
    let details = panel.details?;
    let snapshot = panel.snapshot.as_ref()?;
    let mut rows = details_rows(
        state,
        panel,
        snapshot,
        details,
        width,
        (span - 10. * scale).max(0.),
        scale,
    );
    // Approve and Reject stay pinned below a long brief, like a goal revision's decision.
    let footer = rows
        .iter()
        .position(|line| {
            matches!(
                line.as_slice(),
                [
                    (_, _, Some(Action::Approve(_))),
                    (_, _, Some(Action::Reject(_)))
                ]
            )
        })
        .map(|index| (rows.remove(index), FooterStyle::Decision));
    Some(DrawerContent {
        header: details_header(details, snapshot),
        rows,
        footer,
        variable: true,
    })
}

/// The Needs you band: setup guidance and the decisions waiting on the person, under one
/// "Needs you" heading. Empty when nothing waits.
fn needs_you_rows(state: &AppState, snapshot: &Board, span: f32, scale: f32) -> Rows {
    let panel = &state.agent_board;
    let mut rows = attention::attention_rows(state, snapshot);
    let lead_online = snapshot
        .orchestrator
        .as_deref()
        .is_some_and(|name| snapshot.participant_online(name));
    if !lead_online && panel.editor.is_none() && panel.details.is_none() {
        let step = setup_step(state, snapshot, false);
        let guidance = setup_guidance_rows(step.detail(), step.label(), span, scale);
        if rows.is_empty() {
            rows.push(vec![label(Region::NeedsYou.label(), Appearance::Section)]);
        }
        rows.splice(1..1, guidance);
    }
    rows
}

/// How tall the Needs you band's rows are under its heading: every guidance line and the
/// first few decisions, measured as the band lays them out. Later decisions scroll.
fn needs_you_height(rows: &Rows, row_height: f32, scale: f32, span: f32) -> f32 {
    let mut decisions = 0;
    let mut height = 0.;
    for line in rows.iter().skip(1) {
        if matches!(line.first(), Some((_, Appearance::AttentionTitle, None))) {
            if decisions == mission::NEEDS_YOU_VISIBLE {
                break;
            }
            decisions += 1;
        }
        height += board_body_row_height(line, row_height, scale, span);
    }
    height
}

/// A label-sized span for a header button, at most `limit`. Measured at the heading size,
/// a little larger than the button's, so the label never clips.
fn label_span(text: &str, scale: f32, limit: f32) -> f32 {
    let (_, natural) = measure_board_label(text, f32::INFINITY, scale, Appearance::AttentionTitle);
    (natural.ceil() + (2. * BOARD_TEXT_INSET + 3. * BOARD_ITEM_GAP) * scale).min(limit)
}

/// Where the workspace picker sits: after the title and Refresh on a desktop board, on the
/// action row of a compact one. `title_end` is how far the title and Refresh reach.
fn picker_slot(
    header: Rect,
    mode: FrameMode,
    row_height: f32,
    title_end: f32,
    back_span: f32,
    scale: f32,
) -> Rect {
    let w = header.width;
    // A compact header with an open drawer is one row, so the picker joins the title.
    if mode == FrameMode::Compact && header.height >= 2. * row_height {
        Rect::new(header.x, header.y + 2. * row_height, w * 0.5, row_height)
    } else {
        let room = (w - back_span - title_end).max(0.);
        let span = (w * 0.32).min(240. * scale).min(room);
        Rect::new(header.x + title_end, header.y, span, row_height)
    }
}

/// The title's span: enough for "Agent Board", so Refresh sits right after it.
fn title_span(header: Rect, scale: f32, back_span: f32, refresh_span: f32) -> f32 {
    (140. * scale).min((header.width - back_span - refresh_span).max(0.))
}

fn header_spans(header: Rect, scale: f32, refresh_span: f32, show_refresh: bool) -> (f32, f32) {
    let back = (144. * scale).min(header.width * 0.55);
    let refresh = if show_refresh {
        refresh_span.min(header.width * 0.22)
    } else {
        0.
    };
    (back, refresh)
}

#[allow(clippy::too_many_arguments)]
fn layout_header(
    b: &mut LayoutBuilder,
    state: &AppState,
    header: Rect,
    mode: FrameMode,
    show_refresh: bool,
    workspace_picker: bool,
    goal_editor: bool,
    controls: bool,
) {
    let panel = &state.agent_board;
    let (scale, row) = (b.scale, b.row_height);
    let (x, w) = (header.x, header.width);
    let row_y = |index: usize| header.y + index as f32 * row;
    b.region = Region::Header;
    let (back_span, refresh_span) = header_spans(header, scale, b.refresh_span, show_refresh);
    let title = title_span(header, scale, back_span, refresh_span);
    let current_workspace = state
        .active_workspace()
        .filter(|_| state.workspaces.len() > 1);
    let picker = picker_slot(header, mode, row, title + refresh_span, back_span, scale);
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
            vec![button("Refresh board", Action::CheckBoard)],
            row_y(0),
            row,
            x + title,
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
            goal_editor,
            current_workspace.is_some(),
        );
    }
    b.push(
        vec![button("Back to terminals", Action::Toggle)],
        row_y(0),
        row,
        x + w - back_span,
        back_span,
        None,
    );
}

/// The goal line and the policy chip, then the board actions at the end of the row.
fn layout_header_controls(
    b: &mut LayoutBuilder,
    state: &AppState,
    header: Rect,
    mode: FrameMode,
    goal_editor: bool,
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
    let policy = policy_status(snapshot.mode);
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
    let lead_online = snapshot
        .orchestrator
        .as_deref()
        .is_some_and(|name| snapshot.participant_online(name));
    let mut actions = Vec::new();
    // Like New goal, the dispatch button steps aside while its own form is open.
    let dispatching = panel
        .editor
        .as_ref()
        .is_some_and(|editor| editor.kind == EditorKind::Dispatch);
    if lead_online && !dispatching {
        actions.push(control(
            snapshot.mode.submit_label(),
            Action::Edit(EditorKind::Dispatch),
            Appearance::Primary,
        ));
    }
    // With Propose task beside it, New goal is the second choice rather than a second
    // primary.
    if !goal_editor && plans::can_create(state) {
        actions.push(control(
            "New goal",
            Action::Plan(PlanAction::NewGoal),
            if lead_online {
                Appearance::Button
            } else {
                Appearance::Primary
            },
        ));
    }
    if actions.is_empty() {
        return;
    }
    let count = actions.len() as f32;
    let (y, start) = if mode == FrameMode::Compact {
        let start = if picker { x + w * 0.5 } else { x };
        (header.y + 2. * row, start)
    } else {
        (goal_row, left)
    };
    let span = (134. * scale).min((x + w - start).max(0.) / count);
    let mut left = x + w - span * count;
    for cell in actions {
        b.push(vec![cell], y, row, left, span, None);
        left += span;
    }
}

/// Lays `rows` out in `view`, scrolled to `offset` logical pixels, and keeps the focused
/// control, or `reveal`, in view.
#[allow(clippy::too_many_arguments)]
fn layout_scroll(
    b: &mut LayoutBuilder,
    panel: &AgentBoard,
    rows: Rows,
    view: Rect,
    offset: f32,
    variable: bool,
    gutter_outside: bool,
    reveal: Option<&Action>,
) -> Option<BoardScroll> {
    let (scale, row_height, refresh_span) = (b.scale, b.row_height, b.refresh_span);
    let row_regions = std::mem::take(&mut b.row_regions);
    let gutter = BOARD_SCROLLBAR_GUTTER * scale;
    let viewport = Rect::new(
        view.x,
        view.y,
        view.width + if gutter_outside { gutter } else { 0. },
        view.height.max(0.),
    );
    if rows.is_empty() || viewport.height <= 0. || viewport.width <= 0. {
        return None;
    }
    let span = if gutter_outside {
        view.width
    } else {
        (view.width - gutter).max(0.)
    };
    let body_span = |line: &[Cell]| {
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
                Some(
                    Action::TaskFilter | Action::FilterWork(_) | Action::ActivityParticipantPicker
                )
            )]
        ) {
            return span.min(320. * scale);
        }
        span
    };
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
        offsets.push(offsets.last().unwrap() + (lead + height).min(viewport.height));
    }
    let actions = rows
        .iter()
        .flat_map(|line| line.iter().filter_map(|cell| cell.2.clone()))
        .collect();
    let focused = focused_extent(panel, &rows, &offsets, viewport.height);
    let revealed = reveal.filter(|_| focused.is_none()).and_then(|entry| {
        rows.iter()
            .position(|line| line.iter().any(|cell| cell.2.as_ref() == Some(entry)))
            .map(|row| offsets[row]..offsets[row + 1])
    });
    let (visible, offset) = scroll_window(
        &offsets,
        viewport.height,
        offset * scale,
        focused
            .as_ref()
            .map(|(_, extent)| extent)
            .or(revealed.as_ref()),
    );
    for (index, line) in rows
        .into_iter()
        .enumerate()
        .skip(visible.start)
        .take(visible.len())
    {
        let lead = leads[index];
        let height = offsets[index + 1] - offsets[index] - lead;
        let line_span = body_span(&line);
        if let Some(&region) = row_regions.get(index) {
            b.region = region;
        }
        b.push(
            line,
            viewport.y + offsets[index] + lead - offset,
            height,
            viewport.x,
            line_span,
            Some(viewport),
        );
    }
    Some(board_scroll(
        viewport,
        scale,
        *offsets.last().unwrap(),
        offset,
        actions,
        focused,
    ))
}

/// A region's pinned heading row, then its rows scrolling under it.
#[allow(clippy::too_many_arguments)]
fn layout_region(
    b: &mut LayoutBuilder,
    panel: &AgentBoard,
    region: Region,
    heading: Vec<Cell>,
    rows: Rows,
    rect: Rect,
    offset: f32,
    gutter_outside: bool,
    reveal: Option<&Action>,
) -> Option<BoardScroll> {
    b.region = region;
    let row = b.row_height.min(rect.height);
    if !heading.is_empty() {
        b.push(heading, rect.y, row, rect.x, rect.width, None);
    }
    let view = Rect::new(rect.x, rect.y + row, rect.width, rect.height - row);
    layout_scroll(b, panel, rows, view, offset, true, gutter_outside, reveal)
}

fn heading(region: Region) -> Vec<Cell> {
    vec![label(region.label(), Appearance::Section)]
}

fn team_rows(state: &AppState, span: f32, scale: f32) -> Rows {
    let panel = &state.agent_board;
    if let Some(snapshot) = panel.snapshot.as_ref() {
        return participants_rows(state, snapshot, span / scale);
    }
    if !panel.supported {
        return Vec::new();
    }
    // No snapshot yet: show the cached roster.
    let mut rows = participant_refresh_rows(panel);
    if let Some(roster) = &panel.participant_roster {
        if roster.participants.is_empty() {
            rows.push(vec![label(
                "No participants are registered.",
                Appearance::Muted,
            )]);
        }
        rows.extend(
            roster
                .participants
                .iter()
                .enumerate()
                .map(|(index, member)| {
                    participant_heading(member, roster.orchestrator.as_deref(), index > 0, None)
                }),
        );
    }
    rows
}

fn work_rows(state: &AppState, span: f32, scale: f32, columns: bool) -> Rows {
    let panel = &state.agent_board;
    let mut rows = Vec::new();
    if panel.plans_supported {
        rows.extend(plans::compact_rows(panel, text_columns(span, scale)));
    }
    if let Some(snapshot) = panel.snapshot.as_ref() {
        rows.extend(task_rows(panel, snapshot, columns));
    }
    rows
}

/// Today's Activity feed, then the inbox threads. Returns the rows and the compose
/// control that sits under them.
fn conversation_rows(panel: &AgentBoard, span: f32, scale: f32) -> (Rows, Option<Cell>) {
    let Some(snapshot) = panel.snapshot.as_ref() else {
        return (Vec::new(), None);
    };
    let text = (span - 10. * scale).max(0.);
    let mut rows = activity_rows(panel, snapshot, text, scale);
    if let Some(name) = &panel.inbox_member {
        rows.push(vec![control(
            format!("Inbox recipient · {name}"),
            Action::InboxPicker,
            Appearance::Input,
        )]);
        if panel.inbox_picker_open {
            rows.extend(inbox_openers(panel, snapshot, true));
        }
        rows.push(inbox_header(panel));
        rows.extend(inbox_rows(panel, snapshot, text, scale));
    } else {
        if !snapshot.participants.is_empty() {
            rows.push(vec![label("Inbox participants", Appearance::Section)]);
            rows.extend(inbox_openers(panel, snapshot, false));
        }
        rows.extend(inbox_rows(panel, snapshot, text, scale));
    }
    (rows, inbox_compose(snapshot))
}

/// A phone-width board: Needs you, Team, Work and Conversation stacked in one scroll under
/// the header. Each region's rect is then the part of the column it holds on screen, so
/// assistive tech and the pointer still find the regions.
fn layout_compact_column(
    b: &mut LayoutBuilder,
    layout: &mut BoardLayout,
    state: &AppState,
    needs_you: Rows,
    feedback_row: Option<Vec<Cell>>,
    gutter_outside: bool,
) {
    let panel = &state.agent_board;
    let scale = b.scale;
    let column = layout.regions.work;
    let span = if gutter_outside {
        column.width
    } else {
        (column.width - BOARD_SCROLLBAR_GUTTER * scale).max(0.)
    };
    let shows_regions = panel.supported || panel.snapshot.is_some();
    let mut rows: Rows = feedback_row.into_iter().collect();
    let mut row_regions = vec![Region::Work; rows.len()];
    let mut sections = Vec::new();
    if shows_regions && !needs_you.is_empty() {
        // The band's own heading leads its rows.
        sections.push(Region::NeedsYou);
        row_regions.extend(std::iter::repeat_n(Region::NeedsYou, needs_you.len()));
        rows.extend(needs_you);
    }
    let mut section = |rows: &mut Rows, region: Region, body: Rows| {
        sections.push(region);
        row_regions.extend(std::iter::repeat_n(region, body.len() + 1));
        rows.push(heading(region));
        rows.extend(body);
    };
    if shows_regions {
        section(&mut rows, Region::Team, team_rows(state, span, scale));
    }
    if shows_regions || panel.plans_supported {
        let work = work_rows(state, span, scale, false);
        section(&mut rows, Region::Work, work);
    }
    if shows_regions {
        let (conversation, compose) = conversation_rows(panel, span, scale);
        let conversation = conversation
            .into_iter()
            .chain(compose.map(|cell| vec![cell]))
            .collect();
        section(&mut rows, Region::Conversation, conversation);
    }
    let first = b.items.len();
    b.region = Region::Work;
    b.row_regions = row_regions;
    let reveal = inspected_entry(panel);
    layout.work_scroll = layout_scroll(
        b,
        panel,
        rows,
        column,
        panel.work_offset,
        true,
        gutter_outside,
        reveal.as_ref(),
    );
    // Each heading starts its region; the region runs to the next heading.
    let mut starts = Vec::new();
    let mut from = first;
    for region in sections {
        if let Some(index) = b.items[from..].iter().position(|item| {
            item.label == region.label()
                && item.action.is_none()
                && matches!(item.appearance, Appearance::Section)
        }) {
            starts.push((region, b.items[from + index].rect.y));
            from += index + 1;
        }
    }
    let content_end = b.items[first..]
        .iter()
        .map(|item| item.rect.bottom())
        .fold(column.y, f32::max);
    for (index, &(region, top)) in starts.iter().enumerate() {
        let end = starts.get(index + 1).map_or(content_end, |next| next.1);
        let y = top.clamp(column.y, column.bottom());
        let bottom = end.clamp(column.y, column.bottom());
        let rect = Rect::new(column.x, y, column.width, (bottom - y).max(0.));
        let frame = &mut layout.regions;
        match region {
            Region::NeedsYou => frame.needs_you = rect,
            Region::Team => frame.team = rect,
            Region::Work => frame.work = rect,
            Region::Conversation => frame.conversation = Some(rect),
            Region::Header | Region::Drawer => {}
        }
    }
}

/// Places the drawer's pinned header, its scrolling rows and its fixed footer.
fn layout_drawer(
    b: &mut LayoutBuilder,
    panel: &AgentBoard,
    content: DrawerContent,
    rect: Rect,
    gutter_outside: bool,
) -> (Option<BoardScroll>, Option<Rect>) {
    let (scale, row) = (b.scale, b.row_height);
    b.region = Region::Drawer;
    let DrawerContent {
        header,
        mut rows,
        footer,
        variable,
    } = content;
    let header_height = row.min(rect.height);
    if !header.is_empty() {
        b.push(header, rect.y, header_height, rect.x, rect.width, None);
    }
    let inset = 4. * scale;
    let footer = footer.and_then(|(cells, style)| {
        // The footer stays pinned while any of the scroll above it is left.
        if rect.height > 2. * row + 8. * scale {
            Some((cells, style))
        } else {
            rows.push(cells);
            None
        }
    });
    let footer_height = if footer.is_some() { row } else { 0. };
    let view = Rect::new(
        rect.x,
        rect.y + header_height + inset,
        rect.width,
        (rect.height - header_height - footer_height - 2. * inset).max(0.),
    );
    let scroll = layout_scroll(
        b,
        panel,
        rows,
        view,
        panel.drawer_offset,
        variable,
        gutter_outside,
        None,
    );
    let footer_rect = footer.map(|(cells, style)| {
        let footer = Rect::new(
            rect.x,
            rect.bottom() - footer_height,
            (rect.width - 4. * scale).max(0.),
            footer_height,
        );
        let gap = BOARD_ITEM_GAP * scale;
        match style {
            FooterStyle::Decision => {
                let span = (280. * scale).min(rect.width);
                b.push(cells, footer.y, row, rect.x, span, None);
            }
            FooterStyle::Submit => {
                let span = ((112. * scale) + gap).min(rect.width);
                b.push(cells, footer.y, row, rect.right() - span, span, None);
            }
            FooterStyle::Review => {
                let span = (322. * scale).min(rect.width);
                b.push(cells, footer.y, row, rect.right() - span, span, None);
            }
            FooterStyle::Editor => {
                let back_width = 88.;
                let submit_width = 176.;
                let desired = back_width + if cells.len() > 1 { submit_width } else { 0. };
                let fit = scale.min(rect.width / desired);
                let mut left = rect.right() - desired * fit;
                for cell in cells {
                    let span = if cell.2 == Some(Action::Submit) {
                        submit_width
                    } else {
                        back_width
                    } * fit;
                    b.push(vec![cell], footer.y, row, left, span, None);
                    left += span;
                }
            }
        }
        footer
    });
    (scroll, footer_rect)
}

/// The entry the open drawer came from, kept in view while the work beside it reflows.
fn inspected_entry(panel: &AgentBoard) -> Option<Action> {
    if !panel.reveal_inspected_entry {
        return None;
    }
    panel.details.map(|details| match details {
        Details::Task(task) | Details::Cancel { task, .. } => panel
            .attention_return
            .as_ref()
            .filter(|target| target.opens_task(task))
            .map_or(Action::TaskDetails(task), |target| {
                Action::Attention(target.clone())
            }),
        Details::Result(sequence) => Action::ResultDetails(sequence),
    })
}

pub fn layout(state: &AppState, bounds: Rect, scale: f32) -> BoardLayout {
    let panel = &state.agent_board;
    let mode = mission::frame_mode(bounds.width, scale);
    let margin = Regions::margin(mode, bounds.width, scale);
    let current = panel.workspace == state.active_workspace_id;
    let workspace_picker = state.workspaces.len() > 1 && panel.workspace_picker_return.is_some();
    let show_refresh = !workspace_picker && current && (panel.supported || panel.plans_supported);
    let goal_editor = panel
        .editor
        .as_ref()
        .is_some_and(|editor| editor.kind == EditorKind::NewGoal);
    let row_height = Regions::row_height(bounds, scale);
    let refresh_span = (if bounds.width > 630. * scale {
        36.
    } else {
        44.
    } + BOARD_ITEM_GAP)
        * scale;
    let mut b = LayoutBuilder {
        bounds,
        scale,
        row_height,
        refresh_span,
        goal_editor,
        region: Region::Header,
        row_regions: Vec::new(),
        items: Vec::new(),
    };
    let gutter_outside = margin >= BOARD_SCROLLBAR_GUTTER * scale;
    // Size the band and the drawer from a first frame, then fill the real one.
    let probe = mission::regions(bounds, scale, 0., true);
    let shows_board = current && !workspace_picker;
    let drawer = shows_board
        .then(|| drawer_content(state, probe.drawer.map_or(0., |rect| rect.width), scale))
        .flatten();
    let snapshot = panel.snapshot.as_ref().filter(|_| shows_board);
    let needs_you = snapshot.map_or_else(Vec::new, |snapshot| {
        needs_you_rows(state, snapshot, probe.work.width.min(540. * scale), scale)
    });
    let band_span = if probe.needs_you.width > 0. {
        probe.needs_you.width
    } else {
        probe.work.width
    };
    let frame = mission::regions(
        bounds,
        scale,
        needs_you_height(&needs_you, row_height, scale, band_span),
        drawer.is_some(),
    );
    layout_header(
        &mut b,
        state,
        frame.header,
        mode,
        show_refresh,
        workspace_picker,
        goal_editor,
        // A compact drawer covers the goal and action rows.
        !(mode == FrameMode::Compact && frame.drawer.is_some()),
    );
    let mut layout = BoardLayout {
        bounds,
        regions: frame,
        needs_you_scroll: None,
        team_scroll: None,
        work_scroll: None,
        conversation_scroll: None,
        drawer_scroll: None,
        editor_footer: None,
        editor_session: panel.editor.as_ref().map(|editor| editor.session),
        items: Vec::new(),
    };
    if workspace_picker {
        let (back_span, refresh_span) =
            header_spans(frame.header, scale, b.refresh_span, show_refresh);
        let title = title_span(frame.header, scale, back_span, refresh_span);
        let picker = picker_slot(
            frame.header,
            mode,
            row_height,
            title + refresh_span,
            back_span,
            scale,
        );
        let top = frame.header.bottom() + mission::GUTTER * scale;
        let view = Rect::new(
            picker.x,
            top,
            picker.width,
            (bounds.bottom() - margin - top).max(0.),
        );
        let rows = state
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
            })
            .collect();
        b.region = Region::Work;
        layout.work_scroll = layout_scroll(
            &mut b,
            panel,
            rows,
            view,
            panel.work_offset,
            false,
            gutter_outside,
            None,
        );
        finish_layout();
        layout.items = b.items;
        return layout;
    }
    if !current {
        finish_layout();
        layout.items = b.items;
        return layout;
    }
    let feedback_row = feedback(state)
        .map(|(message, failed)| vec![label(message, Appearance::BoardFeedback { failed })]);
    let gutter = mission::GUTTER * scale;
    // An open drawer covers the work and the conversation; on a compact board, everything
    // under the header. The work keeps the part the drawer leaves when there is room.
    let covered = |rect: Rect| match frame.drawer {
        None => Some(rect),
        Some(_) if mode == FrameMode::Compact => None,
        Some(drawer) => {
            let width = (drawer.x - gutter - rect.x).min(rect.width);
            (width >= 200. * scale).then(|| Rect::new(rect.x, rect.y, width, rect.height))
        }
    };
    let shows_regions = panel.supported || panel.snapshot.is_some();
    if mode == FrameMode::Compact && frame.drawer.is_none() {
        layout_compact_column(
            &mut b,
            &mut layout,
            state,
            needs_you,
            feedback_row,
            gutter_outside,
        );
        finish_layout();
        layout.items = b.items;
        return layout;
    }
    if shows_regions && let Some(band) = covered(frame.needs_you) {
        let mut rows = needs_you;
        if !rows.is_empty() && band.height > 0. {
            let heading = rows.remove(0);
            b.region = Region::NeedsYou;
            let row = row_height.min(band.height);
            b.push(heading, band.y, row, band.x, band.width, None);
            let view = Rect::new(band.x, band.y + row, band.width, band.height - row);
            layout.needs_you_scroll = layout_scroll(
                &mut b,
                panel,
                rows,
                view,
                panel.needs_you_offset,
                true,
                gutter_outside,
                None,
            );
        }
    }
    if shows_regions && (mode != FrameMode::Compact || frame.drawer.is_none()) {
        let rows = team_rows(
            state,
            if gutter_outside {
                frame.team.width
            } else {
                (frame.team.width - BOARD_SCROLLBAR_GUTTER * scale).max(0.)
            },
            scale,
        );
        layout.team_scroll = layout_region(
            &mut b,
            panel,
            Region::Team,
            heading(Region::Team),
            rows,
            frame.team,
            panel.team_offset,
            gutter_outside,
            None,
        );
    }
    let mut feedback_row = feedback_row;
    if let Some(work) = covered(frame.work).filter(|_| shows_regions || panel.plans_supported) {
        let mut rows: Rows = feedback_row.take().into_iter().collect();
        let columns = work.width >= 560. * scale;
        rows.extend(work_rows(state, work.width, scale, columns));
        let stacked = frame.conversation.is_none() && frame.drawer.is_none();
        let mut pinned = None;
        if stacked {
            let (conversation, compose) = conversation_rows(panel, work.width, scale);
            if !conversation.is_empty() || compose.is_some() {
                rows.push(heading(Region::Conversation));
                rows.extend(conversation);
                // The compose control stays pinned under the column, as beside it.
                if compose.is_some() && work.height >= 4. * row_height {
                    pinned = compose;
                } else {
                    rows.extend(compose.map(|cell| vec![cell]));
                }
            }
        }
        let footer = if pinned.is_some() { row_height } else { 0. };
        let reveal = inspected_entry(panel);
        let first = b.items.len();
        layout.work_scroll = layout_region(
            &mut b,
            panel,
            Region::Work,
            heading(Region::Work),
            rows,
            Rect::new(work.x, work.y, work.width, work.height - footer),
            panel.work_offset,
            gutter_outside,
            reveal.as_ref(),
        );
        if let Some(cell) = pinned {
            let span = work.width.min(156. * scale);
            b.push(
                vec![cell],
                work.bottom() - footer,
                footer,
                work.x,
                span,
                None,
            );
        }
        if stacked {
            // The stacked conversation is still its own region below its heading.
            let top = b.items[first..]
                .iter()
                .find(|item| {
                    item.label == Region::Conversation.label()
                        && item.action.is_none()
                        && item.appearance == Appearance::Section
                })
                .map_or(work.bottom(), |item| {
                    item.rect.y.clamp(work.y, work.bottom())
                });
            let frame = &mut layout.regions;
            frame.work = Rect::new(work.x, work.y, work.width, top - work.y);
            frame.conversation = Some(Rect::new(work.x, top, work.width, work.bottom() - top));
        }
    }
    if let Some(rect) = frame
        .conversation
        .filter(|_| frame.drawer.is_none() && shows_regions)
    {
        let (rows, compose) = conversation_rows(panel, rect.width, scale);
        let footer = if compose.is_some() && rect.height >= 3. * row_height {
            row_height
        } else {
            0.
        };
        layout.conversation_scroll = layout_region(
            &mut b,
            panel,
            Region::Conversation,
            heading(Region::Conversation),
            if footer > 0. {
                rows
            } else {
                rows.into_iter()
                    .chain(compose.clone().map(|cell| vec![cell]))
                    .collect()
            },
            Rect::new(rect.x, rect.y, rect.width, rect.height - footer),
            panel.conversation_offset,
            gutter_outside,
            None,
        );
        if footer > 0.
            && let Some(cell) = compose
        {
            let span = rect.width.min(156. * scale);
            b.push(
                vec![cell],
                rect.bottom() - footer,
                footer,
                rect.x,
                span,
                None,
            );
        }
    }
    if let (Some(mut content), Some(rect)) = (drawer, frame.drawer) {
        if let Some(row) = feedback_row.take() {
            content.rows.insert(0, row);
        }
        let (scroll, footer) = layout_drawer(&mut b, panel, content, rect, gutter_outside);
        layout.drawer_scroll = scroll;
        layout.editor_footer = footer;
    }
    finish_layout();
    layout.items = b.items;
    layout
}
