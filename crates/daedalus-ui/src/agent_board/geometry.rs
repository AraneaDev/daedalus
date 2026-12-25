use super::drawer::{DrawerContent, FooterStyle, drawer_content, is_drawer_header};
use super::{
    Action, AgentBoard, Appearance, BOARD_EXPLANATION_LINE_HEIGHT, BOARD_ITEM_GAP,
    BOARD_META_EVENT_PAD, BOARD_META_LINE_HEIGHT, BOARD_RESULT_LINE_HEIGHT, BOARD_SCROLLBAR_GUTTER,
    BOARD_SECTION_SPACE, BOARD_TEXT_INSET, Board, Cell, Details, DraftMode, Drawer, EditorKind,
    GoalView, MESSAGE_BODY_LINE_HEIGHT, PlanAction, Popover, Rows, TeamAction, WorktreeAction,
    active_plan, attention, board_events, button, compose_rows, control, conversation_feed_rows,
    feedback, first_run, label,
    label_layout::{finish_layout, measure_board_label, wrapped_label_lines},
    mission::{self, FrameMode, Region, Regions},
    plans, roster_rows, setup_step, team_heading_row, team_rows, work_rows,
};
use crate::{
    geometry::Rect,
    state::{AppState, WorkspaceView},
};
use daedalus_proto::agent_bus::Request;
use daedalus_proto::{agent_team, board_copy};
use uuid::Uuid;

const SETUP_BUTTON_SPAN: f32 = 160.;
/// From this board width the header shows every action; under it, the ones after the
/// first two move into "More actions".
pub(crate) const HEADER_MENU_FROM: f32 = 1200.;
/// The width of a header popover.
const POPOVER_WIDTH: f32 = 340.;

mod cards;
mod columns;
mod drawers;
mod header;
mod scroll;

use columns::*;
pub use columns::{needs_you_controls, needs_you_first_hidden, needs_you_neighbour};
use drawers::*;
pub(in crate::agent_board) use header::header_buttons;
use header::*;
pub use header::{HeaderMenu, header_menu, header_menu_actions, is_header_action};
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
    /// The open header popover: the policy popover or the "More actions" menu. What it
    /// covers is left out.
    pub popover: Option<Rect>,
    pub editor_session: Option<Uuid>,
    pub items: Vec<Item>,
}

impl BoardLayout {
    /// Where focus on the header's Refresh board or Back to terminals belongs when this
    /// layout keeps them in "More actions": on the menu's button. `None` while the focused
    /// control is on screen.
    pub fn header_focus(&self, focused: Option<&Action>) -> Option<Action> {
        let action = focused.filter(|action| is_header_action(action))?;
        if self
            .items
            .iter()
            .any(|item| item.action.as_ref() == Some(action))
        {
            return None;
        }
        let menu = Action::Popover(Some(Popover::MoreActions));
        self.items
            .iter()
            .any(|item| item.action.as_ref() == Some(&menu))
            .then_some(menu)
    }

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

    /// The topmost control under the point: a card's buttons sit on its surface, which
    /// is a control of its own.
    pub fn action_at(&self, x: f32, y: f32) -> Option<&Item> {
        self.items
            .iter()
            .rfind(|item| item.action.is_some() && item.visible_rect().contains(x, y))
    }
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
/// What assistive tech calls an agent card row: its name, state and identity.
fn description_for(line: &[Cell]) -> Option<String> {
    if !cards::is_agent_card(line) {
        return None;
    }
    let find = |test: fn(&Appearance) -> bool| {
        line.iter()
            .find(|cell| cell.2.is_none() && test(&cell.1))
            .map_or("", |cell| cell.0.as_str())
    };
    Some(daedalus_proto::board_copy::card_label(
        find(|appearance| *appearance == Appearance::Section),
        find(|appearance| matches!(appearance, Appearance::StatePill(_))),
        find(|appearance| *appearance == Appearance::Muted),
    ))
}

/// The cells of each column of a row split by `Appearance::ColumnBreak`.
fn column_groups(line: &[Cell]) -> Option<Vec<&[Cell]>> {
    matches!(line.first(), Some((_, Appearance::ColumnBreak, _))).then(|| {
        line.split(|cell| cell.1 == Appearance::ColumnBreak)
            .skip(1)
            .collect()
    })
}

/// The width of each of `count` columns across `span`, the gap after each included, so the
/// last column ends where a card across the whole span ends.
fn column_width(span: f32, count: usize) -> f32 {
    span / count.max(1) as f32
}

fn board_body_row_height(line: &[Cell], standard: f32, scale: f32, width: f32) -> f32 {
    let card = (width - BOARD_ITEM_GAP * scale).max(0.);
    if let Some(groups) = column_groups(line) {
        let column = column_width(width, groups.len());
        return groups
            .iter()
            .filter(|group| !group.is_empty())
            .map(|group| board_body_row_height(group, standard, scale, column))
            .fold(0., f32::max);
    }
    if cards::is_agent_card(line) {
        return cards::agent_card(line, 0., 0., card, scale).1 + 6. * scale;
    }
    if cards::is_work_card(line) {
        return cards::work_card(line, 0., 0., card, scale).1 + 6. * scale;
    }
    if cards::is_attention(line) {
        return cards::attention(line, 0., 0., card, scale).1 + 3. * scale;
    }
    if cards::is_result_card(line) {
        return cards::result_card(line, 0., 0., card, scale).1 + 6. * scale;
    }
    match line {
        [
            (_, Appearance::Input | Appearance::DisabledPicker, _)
            | (_, _, Some(Action::ParticipantPicker(_, _))),
        ] => (crate::geometry::FIELD_HEIGHT + 3.) * scale,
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
        [(_, Appearance::ResultBody, None)] => standard.min(BOARD_RESULT_LINE_HEIGHT * scale),
        [(_, Appearance::MessageBody, None)] => standard.min(MESSAGE_BODY_LINE_HEIGHT * scale),
        [(_, Appearance::BoardMeta | Appearance::MessageMeta, None)] => {
            standard.min((BOARD_META_LINE_HEIGHT + 2. * BOARD_META_EVENT_PAD) * scale)
        }
        [(text, Appearance::FoldLine, None), rest @ ..] => {
            let toggle = match rest {
                [(toggle, _, Some(Action::ToggleFold(_)))] => {
                    fold_toggle_span(toggle, scale).min(width / 2.)
                }
                _ => 0.,
            };
            let available = width - toggle - (2. * BOARD_TEXT_INSET + BOARD_ITEM_GAP) * scale;
            let lines = wrapped_label_lines(text, available, scale, Appearance::BoardMeta);
            (lines as f32 * BOARD_META_LINE_HEIGHT + 8.) * scale
        }
        // The lines of a wrapped event follow each other at the line height; its first line has
        // the room above that a single line has, its last the room below.
        [(_, Appearance::BoardMetaWrapped { first, last }, None)] => {
            let lead = f32::from(u8::from(*first)) + f32::from(u8::from(*last));
            (BOARD_META_LINE_HEIGHT + lead * BOARD_META_EVENT_PAD) * scale
        }
        [(_, Appearance::BriefLine, None)] => standard.min(21. * scale),
        // A heading too long for its column takes a second line rather than clip.
        [(text, Appearance::Section, None)] => {
            let available = width - (2. * BOARD_TEXT_INSET + BOARD_ITEM_GAP) * scale;
            // Headings and decision titles share a size.
            let lines = wrapped_label_lines(text, available, scale, Appearance::AttentionTitle);
            if lines > 1 {
                standard.max((lines as f32 * super::BOARD_CONTEXT_LINE_HEIGHT + 8.) * scale)
            } else {
                standard
            }
        }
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

/// A fold toggle's span: its label, a little room either side.
fn fold_toggle_span(text: &str, scale: f32) -> f32 {
    label_span(text, scale, f32::INFINITY) + 8. * scale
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
    /// How a compact header places the workspace picker and the actions.
    compact: CompactActions,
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
        if let Some(groups) = column_groups(&line) {
            let column = column_width(span, groups.len());
            let groups: Vec<Vec<Cell>> = groups.into_iter().map(<[Cell]>::to_vec).collect();
            for (index, group) in groups.into_iter().enumerate() {
                if !group.is_empty() {
                    let x = left + index as f32 * column;
                    let width = column - BOARD_ITEM_GAP * scale;
                    self.push(
                        group,
                        y,
                        height,
                        x,
                        width + BOARD_ITEM_GAP * scale,
                        viewport,
                    );
                }
            }
            return;
        }
        if matches!(line.first(), Some((_, Appearance::LabelSized, _))) {
            self.push_label_sized(line, y, height, left, span, viewport);
            return;
        }
        if matches!(
            line.first(),
            Some((_, Appearance::TableHeading | Appearance::TableCell, _))
        ) {
            self.push_table_row(line, y, height, left, span, viewport);
            return;
        }
        let card_width = (span - BOARD_ITEM_GAP * scale).max(0.);
        let placement = if cards::is_agent_card(&line) {
            Some(cards::agent_card(&line, left, y, card_width, scale).0)
        } else if cards::is_work_card(&line) {
            Some(cards::work_card(&line, left, y, card_width, scale).0)
        } else if cards::is_result_card(&line) {
            Some(cards::result_card(&line, left, y, card_width, scale).0)
        } else if cards::is_attention(&line) {
            let (mut placed, card_height) = cards::attention(&line, left, y, card_width, scale);
            // The decision row sits on a surface of its own.
            placed.insert(0, (usize::MAX, Rect::new(left, y, card_width, card_height)));
            Some(placed)
        } else {
            None
        };
        if let Some(placement) = placement {
            if !placement.first().is_some_and(|(_, rect)| {
                shows(Rect {
                    height: rect.height.max(1.),
                    ..*rect
                })
            }) {
                return;
            }
            let attention = cards::is_attention(&line);
            let card_label = description_for(&line);
            for (index, rect) in placement {
                let item = if index == usize::MAX {
                    Item {
                        clip: None,
                        rect,
                        label: String::new(),
                        description: None,
                        appearance: Appearance::AttentionSurface,
                        action: None,
                    }
                } else {
                    let (label, appearance, action) = line[index].clone();
                    let description = match appearance {
                        Appearance::AgentCard { .. } => card_label.clone(),
                        _ if attention
                            && (action.is_some()
                                || appearance == Appearance::DisabledAttention) =>
                        {
                            Some(format!("{}. {}", line[0].0, line[1].0))
                        }
                        _ => None,
                    };
                    Item {
                        clip: None,
                        rect,
                        label,
                        description,
                        appearance,
                        action,
                    }
                };
                let mut item = item;
                item.clip = clip_for(item.rect);
                if shows(item.rect) {
                    self.items.push(item);
                }
            }
            return;
        }
        let gap = BOARD_ITEM_GAP * scale;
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
            // Send message keeps its label's width; the box takes the rest of the row.
            [
                _,
                (text, _, Some(Action::SendConversation | Action::SendThread)),
            ] => Some(label_span(text, scale, f32::INFINITY) + 40. * scale),
            // A folded run's toggle keeps its label's width; the summary takes the rest.
            [
                (_, Appearance::FoldLine, None),
                (text, _, Some(Action::ToggleFold(_))),
            ] => Some(fold_toggle_span(text, scale)),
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
                _,
                (_, _, Some(Action::FilterWork(None) | Action::Request(Request::Claim { .. }))),
            ] => Some(112. * scale),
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
            // Links under a list are sized to their labels.
            [
                (
                    text,
                    Appearance::Button,
                    Some(
                        Action::Edit(EditorKind::Join(_))
                        | Action::ExpandNeedsYou
                        | Action::Conversation(_)
                        | Action::CopyBrief(_)
                        | Action::ToggleFold(_),
                    ),
                ),
            ] => (label_span(text, scale, f32::INFINITY) + 40. * scale).min(span),
            _ if standalone_setup => span.min(SETUP_BUTTON_SPAN * scale),
            _ => (span - refresh_column).max(0.) / other_columns.max(1) as f32,
        };
        let mut offset: f32 = 0.;
        for (index, (label, appearance, action)) in line.into_iter().enumerate() {
            let width = match trailing_width {
                Some(trailing) if index == 0 => span - trailing,
                Some(trailing) => trailing,
                None if index == 0 && refresh_column > 0. => refresh_column,
                None => cell_width,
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
            // A fold toggle beside a summary that wraps keeps a button's height.
            if action == Some(Action::SetupNext)
                || matches!(action, Some(Action::ToggleFold(_))) && rect.height > row_height
            {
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

    /// Pushes one item at `rect`, kept when it shows in `viewport`.
    fn push_item(&mut self, cell: Cell, rect: Rect, viewport: Option<Rect>) {
        let (label, appearance, action) = cell;
        let shows = rect.width > 0.
            && rect.height > 0.
            && viewport.map_or(rect.bottom() <= self.bounds.bottom(), |view| {
                rect.intersection(view).is_some()
            });
        if label.is_empty() || !shows {
            return;
        }
        let clip = viewport.filter(|view| rect.y < view.y || rect.bottom() > view.bottom());
        self.items.push(Item {
            rect,
            clip,
            label,
            description: None,
            appearance,
            action,
        });
    }

    /// A row of controls that keep their labels' width, side by side from `left`.
    fn push_label_sized(
        &mut self,
        line: Vec<Cell>,
        y: f32,
        height: f32,
        left: f32,
        span: f32,
        viewport: Option<Rect>,
    ) {
        let scale = self.scale;
        let gap = BOARD_ITEM_GAP * scale;
        let height = if height < self.row_height {
            height
        } else {
            height - 3. * scale
        };
        let mut x = left;
        for cell in line.into_iter().skip(1) {
            let room = (left + span - x).max(0.);
            let width = label_span(&cell.0, scale, room);
            self.push_item(
                cell,
                Rect::new(x, y, (width - gap).max(0.), height),
                viewport,
            );
            x += width;
        }
    }

    /// A row of the goal drawer's plan table: "#", "Task", "Agent", "Access" and "After"
    /// share the row in fixed parts, and a mark sits at the end of the task's cell.
    fn push_table_row(
        &mut self,
        line: Vec<Cell>,
        y: f32,
        height: f32,
        left: f32,
        span: f32,
        viewport: Option<Rect>,
    ) {
        const PARTS: [f32; 5] = [0.07, 0.43, 0.2, 0.14, 0.16];
        let scale = self.scale;
        let gap = BOARD_ITEM_GAP * scale;
        let height = if height < self.row_height {
            height
        } else {
            height - 3. * scale
        };
        let (cells, marks): (Vec<Cell>, Vec<Cell>) = line
            .into_iter()
            .partition(|cell| matches!(cell.1, Appearance::TableHeading | Appearance::TableCell));
        let mut x = left;
        for (index, cell) in cells.into_iter().enumerate() {
            let width = span * PARTS.get(index).copied().unwrap_or(0.);
            let mut cell_width = width;
            if index == 1 {
                // The mark ends the task's cell.
                let mut end = x + width - gap;
                for mark in marks.iter().rev() {
                    let mark_width = (label_span(&mark.0, scale, width / 2.) - 2. * gap).max(0.);
                    end -= mark_width;
                    let pill_height = (18. * scale).min(height);
                    self.push_item(
                        mark.clone(),
                        Rect::new(
                            end,
                            y + (height - pill_height) / 2.,
                            mark_width,
                            pill_height,
                        ),
                        viewport,
                    );
                    end -= gap;
                }
                cell_width = end - x + gap;
            }
            self.push_item(
                cell,
                Rect::new(x, y, (cell_width - gap).max(0.), height),
                viewport,
            );
            x += width;
        }
    }
}

pub fn layout(state: &AppState, bounds: Rect, scale: f32) -> BoardLayout {
    let mut layout = layout_board(state, bounds, scale);
    // A control scrolled out of view hands focus to the header's way out: Back to
    // terminals, or the "More actions" menu that holds it on a narrow board.
    if header_menu(state, bounds.width < HEADER_MENU_FROM * scale).is_some() {
        for scroll in [
            &mut layout.needs_you_scroll,
            &mut layout.team_scroll,
            &mut layout.work_scroll,
            &mut layout.conversation_scroll,
            &mut layout.drawer_scroll,
        ]
        .into_iter()
        .flatten()
        {
            scroll.header_back = Action::Popover(Some(Popover::MoreActions));
        }
    }
    layout
}

fn layout_board(state: &AppState, bounds: Rect, scale: f32) -> BoardLayout {
    let panel = &state.agent_board;
    let mode = mission::frame_mode(bounds.width, scale);
    let margin = Regions::margin(mode, bounds.width, scale);
    let current = panel.workspace == state.active_workspace_id;
    let workspace_picker = state.workspaces.len() > 1 && panel.workspace_picker_return.is_some();
    let refreshable = !workspace_picker && current && (panel.supported || panel.plans_supported);
    // Under this width the header's actions after the first two move into "More actions".
    let moved = header_menu(state, bounds.width < HEADER_MENU_FROM * scale);
    let refresh_in_menu = refreshable && moved.is_some_and(|moved| moved.refresh);
    let show_refresh = refreshable && !refresh_in_menu;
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
        compact: compact_actions(
            state,
            mode,
            (bounds.width - 2. * margin).max(0.),
            scale,
            moved.map(|menu| menu.kept),
        ),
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
    let probe = mission::regions(bounds, scale, 0., true, b.compact.rows());
    let shows_board = current && !workspace_picker;
    let drawer = shows_board
        .then(|| {
            let span = probe.drawer.map_or(0., |rect| rect.width);
            drawer_content(state, text_columns(span, scale), span, scale)
        })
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
        b.compact.rows(),
    );
    layout_header(
        &mut b,
        state,
        frame.header,
        mode,
        show_refresh,
        workspace_picker,
        // A compact drawer covers the goal and action rows.
        !(mode == FrameMode::Compact && frame.drawer.is_some()),
        moved,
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
        popover: None,
        editor_session: panel.editor.as_ref().map(|editor| editor.session),
        items: Vec::new(),
    };
    if workspace_picker {
        let (back_span, refresh_span) = header_spans(
            frame.header,
            scale,
            b.refresh_span,
            show_refresh,
            mode,
            moved.is_some(),
        );
        let title = title_span(frame.header, scale, back_span, refresh_span);
        let picker = picker_slot(
            frame.header,
            mode,
            row_height,
            title,
            back_span + refresh_span,
            scale,
            b.compact.picker_alone,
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
    if first_run::shows_first_run(panel) {
        layout_first_run(&mut b, &mut layout, state, feedback_row, gutter_outside);
        if let (Some(content), Some(rect)) = (drawer, frame.drawer) {
            let (scroll, footer) = layout_drawer(&mut b, panel, content, rect, gutter_outside);
            layout.drawer_scroll = scroll;
            layout.editor_footer = footer;
        }
        layout.popover = layout_popover(&mut b, state, moved);
        finish_layout();
        layout.items = b.items;
        return layout;
    }
    if mode == FrameMode::Compact && frame.drawer.is_none() {
        layout_compact_column(
            &mut b,
            &mut layout,
            state,
            needs_you,
            feedback_row,
            gutter_outside,
        );
        layout.popover = layout_popover(&mut b, state, moved);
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
        let rows = team_region_rows(state);
        layout.team_scroll = layout_region(
            &mut b,
            panel,
            Region::Team,
            team_heading(panel),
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
        let columns = work.width >= WORK_COLUMNS_MIN * scale;
        rows.extend(work_region_rows(state, columns));
        let stacked = frame.conversation.is_none() && frame.drawer.is_none();
        let mut pinned = Vec::new();
        if stacked {
            let (filters, feed, compose) = conversation_rows(panel, work.width, scale);
            if !filters.is_empty() || !compose.is_empty() {
                rows.push(conversation_heading());
                rows.extend(filters);
                rows.extend(feed);
                // The box stays pinned under the column, as beside it.
                if work.height >= (compose.len() + 3) as f32 * row_height {
                    pinned = compose;
                } else {
                    rows.extend(compose);
                }
            }
        }
        let footer = pinned.len() as f32 * row_height;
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
        b.region = Region::Conversation;
        for (index, line) in pinned.into_iter().enumerate() {
            let y = work.bottom() - footer + index as f32 * row_height;
            b.push(line, y, row_height, work.x, work.width, None);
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
        let (mut filters, feed, compose) = conversation_rows(panel, rect.width, scale);
        // The filters stay pinned above the feed and the box under it while the column
        // has room for all three; a short column scrolls them with the feed.
        let pinned = rect.height >= (filters.len() + compose.len() + 3) as f32 * row_height;
        let (header, footer) = if pinned {
            (
                filters.len() as f32 * row_height,
                compose.len() as f32 * row_height,
            )
        } else {
            (0., 0.)
        };
        let (rows, footer_rows) = if pinned {
            (feed, compose)
        } else {
            filters.extend(feed);
            filters.extend(compose);
            (std::mem::take(&mut filters), Vec::new())
        };
        b.region = Region::Conversation;
        let heading_height = row_height.min(rect.height);
        b.push(
            conversation_heading(),
            rect.y,
            heading_height,
            rect.x,
            rect.width,
            None,
        );
        for (index, line) in filters.into_iter().enumerate() {
            let y = rect.y + heading_height + index as f32 * row_height;
            b.push(line, y, row_height, rect.x, rect.width, None);
        }
        // The heading row is already placed; the region lays out under the filters.
        layout.conversation_scroll = layout_region(
            &mut b,
            panel,
            Region::Conversation,
            Vec::new(),
            rows,
            Rect::new(
                rect.x,
                rect.y + header,
                rect.width,
                rect.height - header - footer,
            ),
            panel.conversation_offset,
            gutter_outside,
            None,
        );
        b.region = Region::Conversation;
        for (index, line) in footer_rows.into_iter().enumerate() {
            let y = rect.bottom() - footer + index as f32 * row_height;
            b.push(line, y, row_height, rect.x, rect.width, None);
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
    layout.popover = layout_popover(&mut b, state, moved);
    finish_layout();
    layout.items = b.items;
    layout
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_work_column_ends_where_the_cards_above_it_end() {
        for scale in [1., 1.5, 2.] {
            let (span, gap) = (602. * scale, BOARD_ITEM_GAP * scale);
            let column = column_width(span, 3);
            let last_card = 2. * column + (column - gap);
            assert!((last_card - (span - gap)).abs() < 0.01, "{last_card}");
        }
    }
}
