//! View-model row builders for the Agent Board regions, plus the helpers they share.

mod conversation;
mod details;
mod editor;
mod participants;
mod team;
mod team_dialog;
mod work;
mod worktrees;

pub(super) use conversation::{compose_rows, conversation_feed_rows};
pub(super) use details::task_drawer;
pub(super) use editor::editor_rows;
pub(super) use participants::agent_drawer;
pub(super) use team::{roster_rows, team_heading_row, team_rows};
pub(super) use team_dialog::{TEAM_DIALOG_THREE_FIELDS, mode_switch, team_dialog};
pub(super) use work::{result_row_shown, work_rows};
pub use worktrees::removable_worktrees;
pub(super) use worktrees::{listed_worktrees, removal_rows, worktree_rows};

use super::label_layout::{board_label_width, with_board_label_layout};
use super::{AgentBoard, Appearance, Rows, label};
use daedalus_proto::agent_bus::{Board, Event, Task};
use daedalus_proto::agent_plan::Plan;
use std::time::{SystemTime, UNIX_EPOCH};

/// Now, in Unix milliseconds, for ages on the board.
pub(in crate::agent_board) fn wall_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// The board's events, oldest first: the loaded conversation, or the board's recent ones
/// until it loads.
pub(in crate::agent_board) fn board_events<'a>(
    panel: &'a AgentBoard,
    board: &'a Board,
) -> &'a [Event] {
    if panel.timeline.is_empty() {
        &board.recent
    } else {
        &panel.timeline
    }
}

/// The active plan, when the board reads plans.
pub(in crate::agent_board) fn active_plan(panel: &AgentBoard) -> Option<&Plan> {
    panel
        .plans
        .board
        .as_ref()
        .filter(|_| panel.plans_supported)
        .and_then(|board| board.active.as_ref())
}
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(in crate::agent_board) fn append_wrapped(rows: &mut Rows, text: &str, width: usize) {
    append_wrapped_as(rows, text, width, Appearance::Muted);
}

pub(in crate::agent_board) fn append_wrapped_as(
    rows: &mut Rows,
    text: &str,
    width: usize,
    appearance: Appearance,
) {
    let mut line = String::new();
    let mut columns = 0;
    for part in text.graphemes(true) {
        let part_width = part.width();
        if part.contains('\n') {
            rows.push(vec![label(std::mem::take(&mut line), appearance)]);
            columns = 0;
        } else if columns + part_width > width && !line.is_empty() {
            // Break at the last space when the line has one after its start, so a word moves
            // down whole and no line is left empty.
            let carried = match line.rfind(' ') {
                Some(space) if part != " " && space > 0 => {
                    let word = line.split_off(space + 1);
                    line.truncate(space);
                    word
                }
                _ => String::new(),
            };
            rows.push(vec![label(std::mem::take(&mut line), appearance)]);
            columns = carried.width();
            line = carried;
            if part == " " {
                continue;
            }
        }
        if !part.contains('\n') {
            line.push_str(part);
            columns += part_width;
        }
    }
    if !line.is_empty() {
        rows.push(vec![label(line, appearance)]);
    }
}

pub(in crate::agent_board) fn brief_fields(task: &Task) -> [String; 4] {
    let artifacts = if task.artifacts.is_empty() {
        "None".into()
    } else {
        task.artifacts.join(", ")
    };
    [
        format!("Goal · {}", task.goal),
        format!("Done when · {}", task.done_when),
        format!("Artifacts · {artifacts}"),
        format!("From {} to {}", task.from, task.to),
    ]
}

pub(in crate::agent_board) fn append_brief_lines(
    rows: &mut Rows,
    fields: impl IntoIterator<Item = String>,
    result: Option<&str>,
    span: f32,
    scale: f32,
) {
    let width = board_label_width(span, scale);
    with_board_label_layout(|layout| {
        layout.prepare(width, scale);
        for field in fields {
            layout.append(rows, &field, width, scale, Appearance::BriefLine);
        }
        if let Some(result) = result {
            layout.append(rows, result, width, scale, Appearance::ResultBody);
        }
        layout.retain_visible_labels();
    });
}

#[cfg(test)]
mod wrap_tests {
    use super::*;

    fn wrapped(text: &str, width: usize) -> Vec<String> {
        let mut rows = Rows::new();
        append_wrapped_as(&mut rows, text, width, Appearance::Muted);
        rows.into_iter().map(|row| row[0].0.clone()).collect()
    }

    #[test]
    fn wrapping_breaks_at_words() {
        assert_eq!(
            wrapped("Next · You review revision 2", 22),
            ["Next · You review", "revision 2"]
        );
    }

    #[test]
    fn a_wrapped_line_never_starts_with_a_space() {
        for width in 4..30 {
            for line in wrapped("Team · Release crew · 4 agents · 0 of 2 extra used", width) {
                assert!(!line.starts_with(' '), "{line:?} at width {width}");
            }
        }
    }

    #[test]
    fn a_word_longer_than_the_line_breaks_inside_it() {
        assert_eq!(wrapped("abcdefgh", 3), ["abc", "def", "gh"]);
    }

    #[test]
    fn a_space_at_the_start_never_leaves_an_empty_row() {
        let lines = wrapped(" abcdef", 4);
        assert!(lines.iter().all(|line| !line.is_empty()), "{lines:?}");
        assert_eq!(lines.concat(), " abcdef");
    }
}
