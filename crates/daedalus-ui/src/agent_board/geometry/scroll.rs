use crate::agent_board::{Action, AgentBoard, PlanAction, Rows};
use crate::geometry::Rect;

#[derive(Debug, Clone, PartialEq)]
pub struct BoardScroll {
    pub viewport: Rect,
    pub offset: f32,
    pub max_offset: f32,
    scale: f32,
    focused: Option<(Action, std::ops::Range<f32>)>,
    pub actions: Vec<Action>,
    pub scrollbar: Option<(Rect, Rect)>,
    /// Where focus goes when the focused control scrolls out of view and nothing in the
    /// region takes it: the header's Back to terminals, or its "More actions".
    pub header_back: Action,
}

impl BoardScroll {
    pub fn page_step(&self) -> f32 {
        let height = self.viewport.height / self.scale;
        height - (height / 2.).min(24.)
    }

    pub fn keeps_focus(&self, action: &Action, offset: f32) -> bool {
        self.focused.as_ref().is_some_and(|(focused, extent)| {
            focused == action
                && offset >= extent.end - self.viewport.height / self.scale
                && offset <= extent.start
        })
    }
}

pub(super) fn focused_extent<'a>(
    panel: &'a AgentBoard,
    rows: &Rows,
    offsets: &[f32],
    height: f32,
) -> Option<(&'a Action, std::ops::Range<f32>)> {
    let action = panel.focused.as_ref()?;
    let row = rows
        .iter()
        .position(|line| line.iter().any(|cell| cell.2.as_ref() == Some(action)))?;
    let show_next_row = panel.editor.as_ref().is_some_and(|editor| match action {
        Action::Plan(PlanAction::GoalLeadPicker(_)) => editor.plan_lead_open,
        Action::ParticipantPicker(field, _) => editor.open_participant_picker == Some(*field),
        _ => false,
    });
    let mut start = offsets[row];
    let end = offsets
        .get(row + 2)
        .copied()
        .filter(|end| show_next_row && end - start <= height)
        .unwrap_or(offsets[row + 1]);
    // A card taller than the view keeps its buttons, at its foot, in view.
    let line = &rows[row];
    let in_card = super::cards::is_agent_card(line)
        || super::cards::is_attention(line)
        || super::cards::is_result_card(line);
    if in_card
        && end - start > height
        && line.first().and_then(|cell| cell.2.as_ref()) != Some(action)
    {
        start = end - height;
    }
    Some((action, start..end))
}

pub(super) fn scroll_window(
    offsets: &[f32],
    height: f32,
    requested: f32,
    focused: Option<&std::ops::Range<f32>>,
) -> (std::ops::Range<usize>, f32) {
    let count = offsets.len() - 1;
    let maximum = (offsets[count] - height).max(0.);
    let mut offset = requested.clamp(0., maximum);
    if let Some(extent) = focused {
        offset = offset
            .clamp((extent.end - height).min(extent.start), extent.start)
            .clamp(0., maximum);
    }
    let first = offsets
        .partition_point(|edge| *edge <= offset)
        .saturating_sub(1);
    let end = offsets.partition_point(|edge| *edge < offset + height);
    (first.min(count)..end.min(count), offset)
}

pub(super) fn board_scroll(
    viewport: Rect,
    scale: f32,
    content_height: f32,
    offset: f32,
    actions: Vec<Action>,
    focused: Option<(&Action, std::ops::Range<f32>)>,
) -> BoardScroll {
    let maximum = (content_height - viewport.height).max(0.);
    BoardScroll {
        viewport,
        offset: offset / scale,
        max_offset: maximum / scale,
        scale,
        focused: focused
            .map(|(action, extent)| (action.clone(), extent.start / scale..extent.end / scale)),
        actions,
        header_back: Action::Toggle,
        scrollbar: (maximum > 0. && viewport.height > 0.).then(|| {
            crate::geometry::vertical_scrollbar(viewport, scale, content_height, offset / maximum)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_board::Appearance;

    fn cell(
        label: &str,
        appearance: Appearance,
        action: Option<Action>,
    ) -> crate::agent_board::Cell {
        (label.into(), appearance, action)
    }

    #[test]
    fn a_result_card_taller_than_the_view_keeps_its_buttons_in_view() {
        let details = Action::ResultDetails(7);
        let rows: Rows = vec![vec![
            cell(
                "Completed · builder-1 · Patch",
                Appearance::ResultCard {
                    tone: daedalus_proto::board_copy::Tone::Working,
                },
                None,
            ),
            cell("Details", Appearance::Button, Some(details.clone())),
        ]];
        let offsets = [0., 400.];
        let panel = AgentBoard {
            focused: Some(details.clone()),
            ..AgentBoard::default()
        };
        let (action, extent) = focused_extent(&panel, &rows, &offsets, 120.).unwrap();
        assert_eq!(*action, details);
        assert_eq!(
            extent,
            280.0..400.0,
            "the foot of the card, where its buttons are"
        );
    }
}
