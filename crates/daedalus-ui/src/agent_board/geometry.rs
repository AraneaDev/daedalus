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

/// The width of each of `count` columns across `span`, gaps included.
fn column_width(span: f32, count: usize, scale: f32) -> f32 {
    (span + BOARD_ITEM_GAP * scale) / count.max(1) as f32
}

fn board_body_row_height(line: &[Cell], standard: f32, scale: f32, width: f32) -> f32 {
    let card = (width - BOARD_ITEM_GAP * scale).max(0.);
    if let Some(groups) = column_groups(line) {
        let column = column_width(width, groups.len(), scale);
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
            let column = column_width(span, groups.len(), scale);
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

/// The Needs you band: setup guidance and the decisions waiting on the person, under its
/// "Needs you · {n}" heading. The first few show, then "Show all {n}"; with nothing waiting,
/// one line says so.
fn needs_you_rows(state: &AppState, snapshot: &Board, span: f32, scale: f32) -> Rows {
    use daedalus_proto::board_copy;
    let mut decisions = attention::attention_rows(state, snapshot);
    let mut rows = Vec::new();
    let mut count = decisions.len();
    if shows_setup_step(state, snapshot) {
        let step = setup_step(state, snapshot, false);
        rows.extend(setup_guidance_rows(
            step.detail(),
            step.label(),
            span,
            scale,
        ));
        count += 1;
    }
    let heading = if count == 0 {
        Region::NeedsYou.label().to_string()
    } else {
        board_copy::needs_heading(count)
    };
    rows.insert(0, vec![label(heading, Appearance::Section)]);
    if count == 0 {
        rows.push(vec![label(
            board_copy::NOTHING_NEEDS_YOU,
            Appearance::Muted,
        )]);
        return rows;
    }
    let shown = decisions_shown(state, snapshot, decisions.len());
    let hidden = decisions.len() > shown;
    decisions.truncate(shown);
    rows.extend(decisions);
    if hidden {
        rows.push(vec![button(
            board_copy::show_all_needs(count),
            Action::ExpandNeedsYou,
        )]);
    }
    rows
}

/// The narrowest Work region, in logical pixels, that lays Queued, In progress and Done
/// side by side: a Wide board's 1100 px minimum leaves Work 420 px. Narrower, they stack.
const WORK_COLUMNS_MIN: f32 = 400.;

/// Whether Needs you leads with the setup step: no orchestrator is online and no drawer
/// is open.
fn shows_setup_step(state: &AppState, snapshot: &Board) -> bool {
    let panel = &state.agent_board;
    let lead_online = snapshot
        .orchestrator
        .as_deref()
        .is_some_and(|name| snapshot.participant_online(name));
    !lead_online && panel.drawer().is_none()
}

/// How many of `decisions` the band shows: all once expanded, else what fits in its first
/// few rows beside the setup step.
fn decisions_shown(state: &AppState, snapshot: &Board, decisions: usize) -> usize {
    if state.agent_board.needs_you_expanded {
        decisions
    } else {
        let setup = usize::from(shows_setup_step(state, snapshot));
        mission::NEEDS_YOU_VISIBLE
            .saturating_sub(setup)
            .min(decisions)
    }
}

/// Each decision row's first control, in band order.
pub fn needs_you_controls(state: &AppState) -> Vec<Action> {
    let Some(snapshot) = state.agent_board.snapshot.as_ref() else {
        return Vec::new();
    };
    attention::attention_rows(state, snapshot)
        .into_iter()
        .filter_map(|row| row.into_iter().find_map(|cell| cell.2))
        .collect()
}

/// The first decision Show all reveals, for focus to land on.
pub fn needs_you_first_hidden(state: &AppState) -> Option<Action> {
    let snapshot = state.agent_board.snapshot.as_ref()?;
    let controls = needs_you_controls(state);
    let collapsed =
        mission::NEEDS_YOU_VISIBLE.saturating_sub(usize::from(shows_setup_step(state, snapshot)));
    controls.into_iter().nth(collapsed)
}

/// Where focus goes once the row led by `control` leaves the band: the next row, else the
/// one before it.
pub fn needs_you_neighbour(state: &AppState, control: &Action) -> Option<Action> {
    let controls = needs_you_controls(state);
    let index = controls.iter().position(|action| action == control)?;
    controls
        .get(index + 1)
        .or_else(|| index.checked_sub(1).and_then(|before| controls.get(before)))
        .cloned()
}

/// How tall the Needs you band's rows are under its heading.
fn needs_you_height(rows: &Rows, row_height: f32, scale: f32, span: f32) -> f32 {
    rows.iter()
        .skip(1)
        .map(|line| board_body_row_height(line, row_height, scale, span))
        .sum()
}

/// A label-sized span for a header button, at most `limit`. Measured at the heading size,
/// a little larger than the button's, so the label never clips.
fn label_span(text: &str, scale: f32, limit: f32) -> f32 {
    let (_, natural) = measure_board_label(text, f32::INFINITY, scale, Appearance::AttentionTitle);
    (natural.ceil() + (2. * BOARD_TEXT_INSET + 3. * BOARD_ITEM_GAP) * scale).min(limit)
}

/// The widths of a drawer's decisions, one list per footer row from the bottom up. The
/// bottom row ends with the last (primary) decision; each row keeps the decisions' order
/// and fits in `available`.
fn decision_lines(cells: &[Cell], scale: f32, available: f32) -> Vec<Vec<f32>> {
    let mut lines: Vec<Vec<f32>> = Vec::new();
    let mut used = f32::INFINITY;
    for cell in cells.iter().rev() {
        let width = label_span(&cell.0, scale, available);
        if used + width > available {
            lines.push(Vec::new());
            used = 0.;
        }
        used += width;
        lines.last_mut().expect("a line").insert(0, width);
    }
    lines
}

/// Where the workspace picker sits: after the title on a desktop board, on the action row of
/// a compact one. `title_end` is how far the title reaches; `trailing` is the room kept at
/// the end of the row for Refresh and Back.
fn picker_slot(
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
struct CompactActions {
    picker_alone: bool,
    stacked: bool,
    count: usize,
}

impl CompactActions {
    /// The compact header's rows: title, goal, then the picker and action rows.
    fn rows(self) -> usize {
        let picker = usize::from(self.picker_alone);
        2 + picker + if self.stacked { self.count.max(1) } else { 1 }
    }
}

fn compact_actions(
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
fn title_span(header: Rect, scale: f32, back_span: f32, refresh_span: f32) -> f32 {
    (140. * scale).min((header.width - back_span - refresh_span).max(0.))
}

fn header_spans(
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
fn layout_header(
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
fn layout_header_controls(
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
pub(super) fn header_buttons(state: &AppState) -> Vec<(String, Option<Action>)> {
    board_actions(state)
        .into_iter()
        .map(|(label, _, action)| (label, action))
        .collect()
}

/// The board's actions in the header, in order: "Propose task" or "Dispatch task", "New
/// goal", "Start a team" or, while a team runs, "Add agents to the team", "Add an agent"
/// while no team runs, and "Stop team" while one does.
fn board_actions(state: &AppState) -> Vec<Cell> {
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
        if matches!(line, [(_, _, Some(Action::ConversationAgentPicker))]) {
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
        // A card scrolls through whole, so its buttons stay reachable in a short view;
        // other rows are capped at the view.
        let card =
            cards::is_agent_card(line) || cards::is_attention(line) || cards::is_result_card(line);
        let extent = if card {
            lead + height
        } else {
            (lead + height).min(viewport.height)
        };
        offsets.push(offsets.last().unwrap() + extent);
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
    // A heading too long for a narrow column takes a second line.
    let row = if heading.is_empty() {
        b.row_height
    } else {
        board_body_row_height(&heading, b.row_height, b.scale, rect.width)
    }
    .min(rect.height);
    if !heading.is_empty() {
        b.push(heading, rect.y, row, rect.x, rect.width, None);
    }
    let view = Rect::new(rect.x, rect.y + row, rect.width, rect.height - row);
    layout_scroll(b, panel, rows, view, offset, true, gutter_outside, reveal)
}

fn heading(region: Region) -> Vec<Cell> {
    vec![label(region.label(), Appearance::Section)]
}

/// The Team column's heading: the running team, or how many agents there are.
fn team_heading(panel: &AgentBoard) -> Vec<Cell> {
    let heading = match (&panel.snapshot, &panel.participant_roster) {
        (Some(board), _) => daedalus_proto::board_copy::team_heading(board),
        (None, Some(roster)) => daedalus_proto::board_copy::team_heading(&Board {
            participants: roster.participants.clone(),
            ..Board::default()
        }),
        (None, None) => Region::Team.label().to_string(),
    };
    team_heading_row(heading)
}

fn team_region_rows(state: &AppState) -> Rows {
    let panel = &state.agent_board;
    let now = panel.now_ms();
    if let Some(snapshot) = panel.snapshot.as_ref() {
        let events = board_events(panel, snapshot);
        let mut rows = team_rows(state, snapshot, events, active_plan(panel), now);
        // The team's worktrees close the column.
        rows.extend(super::rows::worktree_rows(panel));
        return rows;
    }
    if !panel.supported {
        return Vec::new();
    }
    // No snapshot yet: show the cached roster, or how reading it went.
    let (participants, orchestrator) = panel
        .participant_roster
        .as_ref()
        .map_or((&[][..], None), |roster| {
            (&roster.participants[..], roster.orchestrator.as_deref())
        });
    roster_rows(state, participants, orchestrator, now)
}

fn work_region_rows(state: &AppState, columns: bool) -> Rows {
    let panel = &state.agent_board;
    let mut rows = Vec::new();
    if panel.plans_supported {
        rows.extend(plans::status_rows(panel));
    }
    if let Some(snapshot) = panel.snapshot.as_ref() {
        let events = board_events(panel, snapshot);
        rows.extend(work_rows(
            panel,
            snapshot,
            events,
            active_plan(panel),
            panel.now_ms(),
            columns,
        ));
    }
    rows
}

/// The conversation's heading, with its refresh at the end of the row.
fn conversation_heading() -> Vec<Cell> {
    vec![
        label(Region::Conversation.label(), Appearance::Section),
        button(super::ACTIVITY_REFRESH_LABEL, Action::RefreshActivity),
    ]
}

/// The conversation's filters, its feed, and the box that sits under it.
fn conversation_rows(panel: &AgentBoard, span: f32, scale: f32) -> (Rows, Rows, Rows) {
    let Some(snapshot) = panel.snapshot.as_ref() else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let text = (span - 10. * scale).max(0.);
    let (filters, feed) = conversation_feed_rows(panel, snapshot, text, scale);
    (filters, feed, compose_rows(panel))
}

/// Whether `label` is the region's heading: its name, or its name with a count ("Needs you
/// · 3"); Team's reads "Agents · 3" until a team runs.
fn is_region_heading(region: Region, label: &str) -> bool {
    let name = region.label();
    label == name
        || label.starts_with(&format!("{name} · "))
        || region == Region::Team && label.starts_with("Agents · ")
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
    let mut section = |rows: &mut Rows, region: Region, title: Vec<Cell>, body: Rows| {
        sections.push(region);
        row_regions.extend(std::iter::repeat_n(region, body.len() + 1));
        rows.push(title);
        rows.extend(body);
    };
    if shows_regions {
        let team = team_region_rows(state);
        section(&mut rows, Region::Team, team_heading(panel), team);
    }
    if shows_regions || panel.plans_supported {
        let work = work_region_rows(state, false);
        section(&mut rows, Region::Work, heading(Region::Work), work);
    }
    if shows_regions {
        let (mut conversation, feed, compose) = conversation_rows(panel, span, scale);
        conversation.extend(feed);
        conversation.extend(compose);
        section(
            &mut rows,
            Region::Conversation,
            conversation_heading(),
            conversation,
        );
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
    let mut found = Vec::new();
    let mut from = first;
    for region in sections {
        let index = b.items[from..].iter().position(|item| {
            is_region_heading(region, &item.label)
                && item.action.is_none()
                && matches!(item.appearance, Appearance::Section)
        });
        found.push((region, index.map(|index| b.items[from + index].rect.y)));
        if let Some(index) = index {
            from += index + 1;
        }
    }
    // A heading off screen is above the view when a later one shows, else below it.
    let mut starts = Vec::new();
    for (index, &(region, top)) in found.iter().enumerate() {
        let later = found[index + 1..].iter().any(|(_, top)| top.is_some());
        let top = top.unwrap_or(if later { column.y } else { column.bottom() });
        starts.push((region, top));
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
    if is_drawer_header(&header) {
        push_drawer_header(b, header, rect, header_height);
    } else if !header.is_empty() {
        b.push(header, rect.y, header_height, rect.x, rect.width, None);
    }
    let inset = 4. * scale;
    // Decisions wrap onto more footer rows when one row cannot hold them all.
    let decision_lines = match &footer {
        Some((cells, FooterStyle::Decisions)) => {
            decision_lines(cells, scale, (rect.width - 2. * inset).max(0.))
        }
        _ => Vec::new(),
    };
    let footer_lines = decision_lines.len().max(1) as f32;
    let footer = footer.and_then(|(cells, style)| {
        // The footer stays pinned while any of the scroll above it is left.
        if rect.height > (1. + footer_lines) * row + 8. * scale {
            Some((cells, style))
        } else {
            rows.push(cells);
            None
        }
    });
    let footer_height = if footer.is_some() {
        footer_lines * row
    } else {
        0.
    };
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
            FooterStyle::Decisions => {
                // Label-sized, at the end of the row, the primary decision last on the
                // bottom row; earlier ones wrap upward.
                let mut cells = cells.into_iter();
                for (line, widths) in decision_lines.iter().enumerate().rev() {
                    let y = footer.bottom() - (line + 1) as f32 * row;
                    let mut x = rect.right() - inset - widths.iter().sum::<f32>();
                    let line_cells: Vec<Cell> = cells.by_ref().take(widths.len()).collect();
                    for (cell, width) in line_cells.into_iter().zip(widths) {
                        b.push(vec![cell], y, row, x, *width, None);
                        x += width;
                    }
                }
            }
            FooterStyle::Submit => {
                let span = ((112. * scale) + gap).min(rect.width);
                b.push(cells, footer.y, row, rect.right() - span, span, None);
            }
            FooterStyle::Compose => {
                b.push(cells, footer.y, row, rect.x, rect.width - 4. * scale, None);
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

/// The widest the first-run panel's text runs, in logical pixels.
const FIRST_RUN_WIDTH: f32 = 720.;

/// The first-run panel in place of the regions, beside the drawer when one is open and
/// there is room.
fn layout_first_run(
    b: &mut LayoutBuilder,
    layout: &mut BoardLayout,
    state: &AppState,
    feedback_row: Option<Vec<Cell>>,
    gutter_outside: bool,
) {
    let panel = &state.agent_board;
    let (scale, frame) = (b.scale, layout.regions);
    let mut area = frame.team;
    for rect in [Some(frame.needs_you), Some(frame.work), frame.conversation]
        .into_iter()
        .flatten()
        .filter(|rect| rect.width > 0. && rect.height > 0.)
    {
        let right = area.right().max(rect.right());
        let bottom = area.bottom().max(rect.bottom());
        area.x = area.x.min(rect.x);
        area.y = area.y.min(rect.y);
        area.width = right - area.x;
        area.height = bottom - area.y;
    }
    if let Some(drawer) = frame.drawer {
        let width = drawer.x - mission::GUTTER * scale - area.x;
        if width < 200. * scale
            || layout.regions.drawer.is_some_and(|_| {
                mission::frame_mode(layout.bounds.width, scale) == FrameMode::Compact
            })
        {
            return;
        }
        area.width = area.width.min(width);
    }
    area.width = area.width.min(FIRST_RUN_WIDTH * scale);
    let mut rows: Rows = feedback_row.into_iter().collect();
    let width = area.width;
    rows.extend(first_run::first_run_rows(state, |step, action| {
        label_span(step, scale, f32::INFINITY) + label_span(action, scale, f32::INFINITY) <= width
    }));
    b.region = Region::Work;
    layout.work_scroll = layout_scroll(
        b,
        panel,
        rows,
        area,
        panel.work_offset,
        true,
        gutter_outside,
        None,
    );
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
fn header_primaries(state: &AppState) -> usize {
    let panel = &state.agent_board;
    let workspace_picker = state.workspaces.len() > 1 && panel.workspace_picker_return.is_some();
    if workspace_picker || panel.workspace != state.active_workspace_id {
        return 0;
    }
    board_actions(state).len()
}

/// The open header popover, under the control that opened it: the policy popover's title,
/// choices and buttons, or the "More actions" menu. The items it covers go, so only the
/// popover reads and takes input there.
fn layout_popover(
    b: &mut LayoutBuilder,
    state: &AppState,
    menu: Option<HeaderMenu>,
) -> Option<Rect> {
    let panel = &state.agent_board;
    let popover = panel.popover?;
    let opener = match popover {
        Popover::StopTeam => Action::Team(TeamAction::ConfirmStop(true)),
        Popover::RemoveWorktree => Action::Worktree(WorktreeAction::Remove(
            panel.worktree_removal.as_ref()?.path.clone(),
        )),
        _ => Action::Popover(Some(popover)),
    };
    // Stop team asked from "More actions" sits under that menu's button.
    let more = Action::Popover(Some(Popover::MoreActions));
    let anchor = b
        .items
        .iter()
        .find(|item| item.action.as_ref() == Some(&opener))
        .or_else(|| {
            b.items
                .iter()
                .find(|item| item.action.as_ref() == Some(&more))
        })?
        .rect;
    let (scale, row) = (b.scale, b.row_height);
    let pad = 8. * scale;
    let mut rows: Rows = Vec::new();
    match popover {
        Popover::Policy => {
            let board = panel.snapshot.as_ref()?;
            rows.push(vec![label(board_copy::POLICY_TITLE, Appearance::Section)]);
            for mode in daedalus_proto::agent_bus::ApprovalMode::ALL {
                rows.push(vec![control(
                    mode.label(),
                    Action::Mode(mode),
                    if board.mode == mode {
                        Appearance::Selected
                    } else if panel.approval_draft.is_some_and(|draft| draft.mode == mode) {
                        Appearance::PendingChoice
                    } else {
                        Appearance::Button
                    },
                )]);
                rows.push(vec![label(
                    board_copy::policy_description(mode),
                    Appearance::Explanation,
                )]);
            }
            rows.push(vec![
                label("", Appearance::LabelSized),
                button(board_copy::CANCEL, Action::Popover(None)),
                control(
                    board_copy::SAVE_APPROVAL_MODE,
                    Action::SaveMode,
                    Appearance::Primary,
                ),
            ]);
        }
        Popover::StopTeam => {
            let team = panel.running_team()?;
            let plan_active = panel
                .plans
                .board
                .as_ref()
                .is_some_and(|board| board.active.is_some());
            rows.push(vec![label(
                agent_team::STOP_TEAM_TITLE,
                Appearance::Section,
            )]);
            rows.push(vec![label(
                agent_team::stop_confirmation(team, plan_active),
                Appearance::Explanation,
            )]);
            rows.push(vec![
                label("", Appearance::LabelSized),
                button(
                    agent_team::CANCEL,
                    Action::Team(TeamAction::ConfirmStop(false)),
                ),
                control(
                    agent_team::STOP_TEAM,
                    Action::Team(TeamAction::Stop),
                    Appearance::Danger,
                ),
            ]);
        }
        Popover::RemoveWorktree => rows = super::rows::removal_rows(panel)?,
        Popover::MoreActions => {
            let kept = menu.map_or(usize::MAX, |menu| menu.kept);
            for cell in board_actions(state).into_iter().skip(kept) {
                rows.push(vec![(cell.0, Appearance::Menu, cell.2)]);
            }
            if menu.is_some_and(|menu| menu.refresh) {
                rows.push(vec![control(
                    board_copy::REFRESH_BOARD,
                    Action::CheckBoard,
                    Appearance::Menu,
                )]);
            }
            rows.push(vec![control(
                board_copy::BACK_TO_TERMINALS,
                Action::Toggle,
                Appearance::Menu,
            )]);
        }
    }
    let board = b.bounds;
    let width = (POPOVER_WIDTH * scale).min(board.width - 2. * pad);
    let inner = width - 2. * pad;
    let heights: Vec<f32> = rows
        .iter()
        .map(|line| board_body_row_height(line, row, scale, inner))
        .collect();
    let height = heights.iter().sum::<f32>() + 2. * pad;
    // Under its opener, or over it when the board ends first, kept inside the board.
    let x = anchor.x.min(board.right() - pad - width).max(board.x + pad);
    let below = anchor.bottom() + 4. * scale;
    let above = anchor.y - 4. * scale - height;
    let y = if below + height > board.bottom() && above >= board.y {
        above
    } else {
        below
    };
    let rect = Rect::new(x, y, width, height.min((board.bottom() - y).max(0.)));
    b.items
        .retain(|item| item.visible_rect().intersection(rect).is_none());
    b.items.push(Item {
        rect,
        clip: None,
        label: String::new(),
        description: None,
        appearance: Appearance::Popover,
        action: None,
    });
    let mut top = rect.y + pad;
    for (line, height) in rows.into_iter().zip(heights) {
        b.push(line, top, height, rect.x + pad, inner, None);
        top += height;
    }
    Some(rect)
}

/// The drawer's header: its status pill, its title, and its buttons at the end of the row.
fn push_drawer_header(b: &mut LayoutBuilder, header: Vec<Cell>, rect: Rect, height: f32) {
    let scale = b.scale;
    let gap = BOARD_ITEM_GAP * scale;
    let (buttons, labels): (Vec<Cell>, Vec<Cell>) =
        header.into_iter().partition(|cell| cell.2.is_some());
    let mut right = rect.right() - 4. * scale;
    for cell in buttons.into_iter().rev() {
        let width = label_span(&cell.0, scale, rect.width / 3.);
        right -= width;
        b.push(vec![cell], rect.y, height, right, width, None);
    }
    let mut left = rect.x;
    for cell in labels {
        if matches!(cell.1, Appearance::StatePill(_)) {
            let width = (label_span(&cell.0, scale, (right - left) / 2.) - 2. * gap).max(0.);
            let pill_height = (20. * scale).min(height);
            b.push_item(
                cell,
                Rect::new(
                    left,
                    rect.y + (height - pill_height) / 2.,
                    width,
                    pill_height,
                ),
                None,
            );
            left += width + 2. * gap;
        } else {
            b.push(
                vec![cell],
                rect.y,
                height,
                left,
                (right - left).max(0.),
                None,
            );
        }
    }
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
