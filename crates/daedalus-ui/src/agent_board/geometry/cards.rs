//! Where the parts of a card sit: agent cards in Team, task cards in Work and decision
//! rows in Needs you. Each function returns the rect of every cell it places, by the
//! cell's index in the row, and the card's height, so measuring a row and laying it out
//! agree.

use crate::agent_board::label_layout::{measure_board_label, wrapped_label_lines};
use crate::agent_board::{
    Action, Appearance, BOARD_CONTEXT_LINE_HEIGHT, BOARD_EXPLANATION_LINE_HEIGHT, BOARD_ITEM_GAP,
    BOARD_META_LINE_HEIGHT, BOARD_RESULT_LINE_HEIGHT, BOARD_TEXT_INSET, Cell, EditorKind,
};
use crate::geometry::Rect;
use daedalus_proto::agent_bus::Request;

/// Space inside a card's edge.
const PAD: f32 = 8.;
/// The client mark's square.
pub(crate) const MARK: f32 = 18.;
/// A button row inside a card.
const BUTTON: f32 = 28.;
/// Room a card button keeps around its label: the insets and an icon.
const BUTTON_CHROME: f32 = 2. * BOARD_TEXT_INSET + 24.;
/// A pill's padding around its label.
const PILL_PAD: f32 = 8.;
const PILL_HEIGHT: f32 = 18.;
/// One card text line: identity, role, live line.
const LINE: f32 = BOARD_META_LINE_HEIGHT + 2.;

pub(super) type Placement = Vec<(usize, Rect)>;

fn natural(text: &str, scale: f32) -> f32 {
    measure_board_label(text, f32::INFINITY, scale, Appearance::AttentionTitle)
        .1
        .ceil()
}

fn pill_width(text: &str, scale: f32) -> f32 {
    natural(text, scale) * 0.9 + 2. * PILL_PAD * scale
}

/// A card button's width: its label and icon, never wider than the card.
fn button_width(text: &str, width: f32, scale: f32) -> f32 {
    (natural(text, scale) + BUTTON_CHROME * scale).min(width)
}

pub(super) fn is_agent_card(line: &[Cell]) -> bool {
    matches!(line.first(), Some((_, Appearance::AgentCard { .. }, _)))
}

pub(super) fn is_work_card(line: &[Cell]) -> bool {
    line.len() > 1 && matches!(line.first(), Some((_, Appearance::Task { .. }, _)))
}

pub(super) fn is_result_card(line: &[Cell]) -> bool {
    matches!(line.first(), Some((_, Appearance::ResultCard { .. }, _)))
}

pub(super) fn is_attention(line: &[Cell]) -> bool {
    matches!(
        line,
        [
            (_, Appearance::AttentionTitle, None),
            (_, Appearance::AttentionReason, None),
            _,
            ..
        ]
    )
}

/// Which group of a card's buttons a cell belongs to: routine actions lead, the ones that
/// change the board follow, and removal sits apart at the end.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonGroup {
    Routine,
    Admin,
    Danger,
}

fn button_group(cell: &Cell) -> ButtonGroup {
    match cell {
        (_, Appearance::DisabledRemove(_), _)
        | (_, _, Some(Action::ConfirmLeave(_) | Action::Request(Request::Leave { .. }))) => {
            ButtonGroup::Danger
        }
        (
            _,
            _,
            Some(
                Action::Focus(_)
                | Action::Edit(EditorKind::Reconnect(_))
                | Action::OpenDrawer(crate::agent_board::Drawer::Agent(_)),
            ),
        ) => ButtonGroup::Routine,
        _ => ButtonGroup::Admin,
    }
}

fn is_button(cell: &Cell) -> bool {
    cell.2.is_some() || matches!(cell.1, Appearance::DisabledRemove(_))
}

/// Places an agent card: the mark, name and pills on the first line, the identity and role
/// lines, the live line with its age, then the buttons. `left`/`top` is the card's corner.
pub(super) fn agent_card(
    line: &[Cell],
    left: f32,
    top: f32,
    width: f32,
    scale: f32,
) -> (Placement, f32) {
    let s = scale;
    let pad = PAD * s;
    let gap = BOARD_ITEM_GAP * s;
    let inner = (width - 2. * pad).max(1.);
    let x = left + pad;
    let mut placed = vec![(0, Rect::new(left, top, width, 0.))];
    let mut y = top + pad;

    // First line: mark, name, state pill and badges. The badges wrap under the name when
    // the card is narrow; a long name wraps beside the state.
    let mark = MARK * s;
    let pills: Vec<usize> = (1..line.len())
        .filter(|&index| matches!(line[index].1, Appearance::StatePill(_) | Appearance::Pill))
        .collect();
    let state = pills.first().copied();
    let state_width = state.map_or(0., |index| pill_width(&line[index].0, s));
    let name_left = x + mark + 2. * gap;
    let name_room = (x + inner - state_width - gap - name_left).max(1.);
    let mut first = BOARD_CONTEXT_LINE_HEIGHT * s;
    for (index, cell) in line.iter().enumerate().skip(1) {
        match cell.1 {
            Appearance::ClientMark(_) => {
                placed.push((index, Rect::new(x, y + (first - mark) / 2., mark, mark)));
            }
            Appearance::Section => {
                let lines = wrapped_label_lines(&cell.0, name_room, s, Appearance::AttentionTitle);
                let height = lines as f32 * BOARD_CONTEXT_LINE_HEIGHT * s;
                first = first.max(height);
                placed.push((index, Rect::new(name_left, y, name_room, height)));
            }
            _ => {}
        }
    }
    let pill_height = PILL_HEIGHT * s;
    if let Some(index) = state {
        placed.push((
            index,
            Rect::new(
                x + inner - state_width,
                y + (BOARD_CONTEXT_LINE_HEIGHT * s - pill_height) / 2.,
                state_width,
                pill_height,
            ),
        ));
    }
    y += first + gap;
    // The other badges, one line under the name.
    let mut pill_x = name_left;
    let mut has_badges = false;
    for &index in pills.iter().skip(1) {
        let width = pill_width(&line[index].0, s).min(inner);
        if pill_x + width > x + inner && pill_x > name_left {
            pill_x = name_left;
            y += pill_height + gap;
        }
        placed.push((index, Rect::new(pill_x, y, width, pill_height)));
        pill_x += width + gap;
        has_badges = true;
    }
    if has_badges {
        y += pill_height + gap;
    }

    // Text lines: identity and role, then the live line with its age at the end.
    let line_height = LINE * s;
    let mut index = 1;
    while index < line.len() {
        let cell = &line[index];
        match cell.1 {
            Appearance::Muted => {
                placed.push((index, Rect::new(x, y, inner, line_height)));
                y += line_height;
            }
            Appearance::LastLine => {
                let age = line
                    .get(index + 1)
                    .filter(|next| next.1 == Appearance::BoardMeta && next.2.is_none());
                let age_width = age.map_or(0., |age| natural(&age.0, s) * 0.86 + gap);
                placed.push((
                    index,
                    Rect::new(x, y, (inner - age_width).max(1.), line_height),
                ));
                if age.is_some() {
                    placed.push((
                        index + 1,
                        Rect::new(x + inner - age_width + gap, y, age_width - gap, line_height),
                    ));
                    index += 1;
                }
                y += line_height;
            }
            _ => {}
        }
        index += 1;
    }

    // Buttons: routine ones on one row, the others after them, removal at the far end.
    let buttons: Vec<usize> = (1..line.len()).filter(|&i| is_button(&line[i])).collect();
    if !buttons.is_empty() {
        y += gap;
        let button = BUTTON * s;
        let mut row_x = x;
        let mut row_used = false;
        let mut place = |index: usize, rect_x: f32, row_y: f32, width: f32| {
            placed.push((index, Rect::new(rect_x, row_y, width, button)));
        };
        for group in [ButtonGroup::Routine, ButtonGroup::Admin] {
            for &index in buttons.iter().filter(|&&i| button_group(&line[i]) == group) {
                let width = button_width(&line[index].0, inner, s);
                if row_used && row_x + width > x + inner {
                    row_x = x;
                    y += button + gap;
                }
                place(index, row_x, y, width);
                row_x += width + gap;
                row_used = true;
            }
            // Routine actions keep their own row.
            if group == ButtonGroup::Routine && row_used {
                row_x = x;
                y += button + gap;
                row_used = false;
            }
        }
        let danger: Vec<usize> = buttons
            .iter()
            .copied()
            .filter(|&i| button_group(&line[i]) == ButtonGroup::Danger)
            .collect();
        let danger_width: f32 = danger
            .iter()
            .map(|&i| button_width(&line[i].0, inner, s) + gap)
            .sum::<f32>()
            - gap;
        if !danger.is_empty() {
            if row_used && row_x + danger_width > x + inner {
                y += button + gap;
            }
            let mut right = x + inner;
            for &index in danger.iter().rev() {
                let width = button_width(&line[index].0, inner, s);
                right -= width;
                place(index, right.max(x), y, width);
                right -= gap;
            }
            row_used = true;
        }
        if row_used {
            y += button;
        } else {
            y -= gap;
        }
    }
    let height = y + pad - top;
    placed[0].1.height = height;
    (placed, height)
}

/// Places a task card: the title, then the agent and age with the pills at the end of that
/// line, a note such as "after task 1", and the live line.
pub(super) fn work_card(
    line: &[Cell],
    left: f32,
    top: f32,
    width: f32,
    scale: f32,
) -> (Placement, f32) {
    let s = scale;
    let pad = PAD * s;
    let inner = (width - 2. * pad).max(1.);
    let x = left + pad;
    let gap = BOARD_ITEM_GAP * s;
    let mut placed = vec![(0, Rect::new(left, top, width, 0.))];
    let title_lines = wrapped_label_lines(&line[0].0, inner, s, Appearance::AttentionTitle).min(2);
    let mut y = top + pad + title_lines as f32 * BOARD_CONTEXT_LINE_HEIGHT * s;
    let line_height = LINE * s;
    let pills: Vec<usize> = (1..line.len())
        .filter(|&i| matches!(line[i].1, Appearance::StatePill(_) | Appearance::Pill))
        .collect();
    let pills_width: f32 = pills.iter().map(|&i| pill_width(&line[i].0, s) + gap).sum();
    let meta = (1..line.len()).find(|&i| line[i].1 == Appearance::BoardMeta);
    // The pills share the meta line while the meta keeps its whole text; else they take
    // the line under it.
    let meta_width = meta.map_or(0., |index| {
        measure_board_label(&line[index].0, f32::INFINITY, s, Appearance::BoardMeta)
            .1
            .ceil()
    });
    let pills_below = meta.is_some() && !pills.is_empty() && meta_width + pills_width > inner;
    let meta_room = if pills_below {
        inner
    } else {
        (inner - pills_width).max(inner / 2.)
    };
    if let Some(index) = meta {
        placed.push((index, Rect::new(x, y, meta_room, line_height)));
    }
    if pills_below {
        y += line_height;
    }
    let mut pill_x = x + inner;
    let pill_y = y + (line_height - PILL_HEIGHT * s) / 2.;
    for &index in pills.iter().rev() {
        let width = pill_width(&line[index].0, s);
        pill_x -= width;
        placed.push((
            index,
            Rect::new(pill_x.max(x), pill_y, width, PILL_HEIGHT * s),
        ));
        pill_x -= gap;
    }
    if meta.is_some() || !pills.is_empty() {
        y += line_height;
    }
    for (index, cell) in line.iter().enumerate().skip(1) {
        if matches!(cell.1, Appearance::Muted | Appearance::LastLine) {
            placed.push((index, Rect::new(x, y, inner, line_height)));
            y += line_height;
        }
    }
    let height = y + pad - top;
    placed[0].1.height = height;
    (placed, height)
}

/// Places a result card in the conversation: the outcome pill with the time at the end of
/// its line, the task's goal, the first lines of the result, then the buttons.
pub(super) fn result_card(
    line: &[Cell],
    left: f32,
    top: f32,
    width: f32,
    scale: f32,
) -> (Placement, f32) {
    let s = scale;
    let pad = PAD * s;
    let gap = BOARD_ITEM_GAP * s;
    let inner = (width - 2. * pad).max(1.);
    let x = left + pad;
    let mut placed = vec![(0, Rect::new(left, top, width, 0.))];
    let mut y = top + pad;
    let line_height = LINE * s;
    let mut first_line = false;
    for (index, cell) in line.iter().enumerate().skip(1) {
        match cell.1 {
            Appearance::StatePill(_) => {
                let pill = pill_width(&cell.0, s).min(inner);
                let pill_y = y + (line_height - PILL_HEIGHT * s) / 2.;
                placed.push((index, Rect::new(x, pill_y, pill, PILL_HEIGHT * s)));
                first_line = true;
            }
            Appearance::BoardMeta => {
                let time = (natural(&cell.0, s) + 2. * BOARD_TEXT_INSET * s).min(inner / 2.);
                placed.push((index, Rect::new(x + inner - time, y, time, line_height)));
                first_line = true;
            }
            _ => {}
        }
    }
    if first_line {
        y += line_height + gap;
    }
    let mut buttons = Vec::new();
    for (index, cell) in line.iter().enumerate().skip(1) {
        match cell.1 {
            Appearance::Section => {
                let lines =
                    wrapped_label_lines(&cell.0, inner, s, Appearance::AttentionTitle).min(2);
                let height = lines as f32 * BOARD_CONTEXT_LINE_HEIGHT * s;
                placed.push((index, Rect::new(x, y, inner, height)));
                y += height;
            }
            Appearance::ResultBody => {
                let height = BOARD_RESULT_LINE_HEIGHT * s;
                placed.push((index, Rect::new(x, y, inner, height)));
                y += height;
            }
            _ if is_button(cell) => buttons.push(index),
            _ => {}
        }
    }
    if !buttons.is_empty() {
        y += gap;
        let button = BUTTON * s;
        let mut row_x = x;
        for index in buttons {
            let width = button_width(&line[index].0, inner, s);
            if row_x > x && row_x + width > x + inner {
                row_x = x;
                y += button + gap;
            }
            placed.push((index, Rect::new(row_x, y, width, button)));
            row_x += width + gap;
        }
        y += button;
    }
    let height = y + pad - top;
    placed[0].1.height = height;
    (placed, height)
}

pub(super) fn attention_button_width(label: &str, card_width: f32, scale: f32) -> f32 {
    ((label.len() as f32 * 7. + 23.).min(164.) * scale).min(card_width * 0.47)
}

fn attention_title_height(title: &str, width: f32, scale: f32) -> f32 {
    let lines = wrapped_label_lines(title, width, scale, Appearance::AttentionTitle).min(2);
    (lines as f32 * BOARD_CONTEXT_LINE_HEIGHT * scale).ceil()
}

/// Places a Needs you row: its title and detail, and its decision buttons on the row, or
/// under the text when they would leave it too little room.
pub(super) fn attention(
    line: &[Cell],
    left: f32,
    top: f32,
    width: f32,
    scale: f32,
) -> (Placement, f32) {
    let s = scale;
    let gap = BOARD_ITEM_GAP * s;
    let inset = 5. * s;
    let button_height = 30. * s;
    let widths: Vec<f32> = line[2..]
        .iter()
        .map(|cell| attention_button_width(&cell.0, width, s))
        .collect();
    let buttons: f32 = widths.iter().sum::<f32>() + gap * (widths.len() as f32 - 1.);
    let inline = buttons <= width * 0.55;
    // Under the text the buttons keep their labels whole, a row of their own each when the
    // card cannot hold them side by side.
    let room = (width - 2. * inset).max(1.);
    let widths: Vec<f32> = if inline {
        widths
    } else {
        line[2..]
            .iter()
            .map(|cell| button_width(&cell.0, room, s))
            .collect()
    };
    let mut button_rows: Vec<Vec<(usize, f32)>> = Vec::new();
    for (offset, width) in widths.iter().enumerate().rev() {
        match button_rows.last_mut() {
            Some(row)
                if inline
                    || row.iter().map(|(_, width)| width + gap).sum::<f32>() + width <= room =>
            {
                row.push((offset, *width));
            }
            _ => button_rows.push(vec![(offset, *width)]),
        }
    }
    let stacked = button_rows.len().max(1) as f32;
    let text_width = if inline {
        (width - buttons - inset - gap).max(1.)
    } else {
        width
    };
    let wrap = text_width - 2. * BOARD_TEXT_INSET * s;
    let title_height = attention_title_height(&line[0].0, wrap, s);
    let reason_lines = wrapped_label_lines(&line[1].0, wrap, s, Appearance::AttentionReason).min(2);
    let reason_height = reason_lines as f32 * BOARD_EXPLANATION_LINE_HEIGHT * s;
    let text_height = 2. * inset + title_height + reason_height;
    let height = if inline {
        text_height.max(button_height + 2. * inset)
    } else {
        text_height + stacked * button_height + (stacked - 1.) * gap + inset
    };
    let mut placed = vec![
        (0, Rect::new(left, top + inset, text_width, title_height)),
        (
            1,
            Rect::new(left, top + inset + title_height, text_width, reason_height),
        ),
    ];
    let row_y = if inline {
        top + (height - button_height) / 2.
    } else {
        top + text_height
    };
    // The last decision ends the bottom row; earlier ones fill rows upward from it.
    for (row, cells) in button_rows.iter().enumerate() {
        let y = row_y + (stacked - 1. - row as f32) * (button_height + gap);
        let mut right = left + width - inset;
        for (offset, width) in cells {
            right -= width;
            placed.push((2 + offset, Rect::new(right, y, *width, button_height)));
            right -= gap;
        }
    }
    (placed, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decision(buttons: &[&str]) -> Vec<Cell> {
        let mut line = vec![
            (
                "Plan revision 2 · 4 tasks from lead".to_string(),
                Appearance::AttentionTitle,
                None,
            ),
            ("Ship 0.0.49".to_string(), Appearance::AttentionReason, None),
        ];
        line.extend(buttons.iter().map(|text| {
            (
                text.to_string(),
                Appearance::Button,
                Some(Action::CheckBoard),
            )
        }));
        line
    }

    #[test]
    fn a_narrow_decision_keeps_its_button_labels_whole() {
        let line = decision(&["Review", "Approve revision 2"]);
        let (placed, height) = attention(&line, 0., 0., 240., 1.);
        let mut buttons: Vec<(usize, Rect)> = placed
            .into_iter()
            .filter(|(index, _)| *index >= 2)
            .collect();
        buttons.sort_by_key(|(index, _)| *index);
        let buttons: Vec<Rect> = buttons.into_iter().map(|(_, rect)| rect).collect();
        for (rect, cell) in buttons.iter().zip(&line[2..]) {
            assert!(rect.width >= natural(&cell.0, 1.), "{} at {rect:?}", cell.0);
            assert!(rect.x >= 0. && rect.right() <= 240. && rect.bottom() <= height);
        }
        // Two rows: the first decision above the last.
        assert!(buttons[0].bottom() <= buttons[1].y, "{buttons:?}");
    }

    #[test]
    fn a_wide_decision_keeps_its_buttons_on_the_text_row() {
        let line = decision(&["Review", "Approve revision 2"]);
        let (placed, _) = attention(&line, 0., 0., 900., 1.);
        let ys: Vec<f32> = placed
            .iter()
            .filter(|(index, _)| *index >= 2)
            .map(|(_, rect)| rect.y)
            .collect();
        assert_eq!(ys[0], ys[1]);
    }
}
