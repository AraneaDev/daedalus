use super::{
    Item, SETUP_BUTTON_SPAN, attention_button_width, attention_title_height, setup_button_width,
};
use crate::agent_board::{
    Action, Appearance, BOARD_EXPLANATION_LINE_HEIGHT, BOARD_ITEM_GAP, BOARD_TEXT_INSET,
    COMPACT_TAB_STRIP_WIDTH, Cell, EditorKind, PlanAction, Tab,
};
use crate::layout::Rect;
use daedalus_proto::agent_bus::Request;

pub(super) fn row_placer(
    items: &mut Vec<Item>,
    bounds: Rect,
    row_height: f32,
    scale: f32,
    refresh_span: f32,
    tab: Tab,
    editing_goal: bool,
) -> impl FnMut(Vec<Cell>, f32, f32, f32, f32, Option<Rect>) + '_ {
    move |line: Vec<Cell>, y: f32, height: f32, left: f32, span: f32, viewport: Option<Rect>| {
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
            button,
        ] = line.as_slice()
        {
            let width = (span - BOARD_ITEM_GAP * scale).max(0.);
            let height = (height - 3. * scale).max(0.);
            let card = Rect::new(left, y, width, height);
            if !shows(card) {
                return;
            }
            items.extend(
                attention_card(card, title, reason, button, scale)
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
        let trailing_width = match line.as_slice() {
            [_, (_, _, Some(Action::GoToParticipants))] => Some(setup_button_width(span, scale)),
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
            ] => Some(88. * scale),
            [_, (_, _, Some(Action::CancelEdit))] if editing_goal => Some(88. * scale),
            [_, (_, _, Some(Action::RefreshInbox(_)))] => Some(132. * scale),
            [_, (_, _, Some(Action::Inbox(_)))] if tab == Tab::Inbox => Some(148. * scale),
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
        let standalone_setup = matches!(line.as_slice(), [(_, _, Some(Action::GoToParticipants))]);
        let setup_inset = if standalone_setup {
            BOARD_TEXT_INSET * scale
        } else {
            0.
        };
        let other_columns = line.len().saturating_sub(usize::from(refresh_column > 0.));
        let cell_width = match line.as_slice() {
            [(_, _, Some(Action::Edit(EditorKind::Message)))] => span.min(156. * scale),
            _ if standalone_setup => (span - setup_inset).min(SETUP_BUTTON_SPAN * scale),
            _ => (span - refresh_column - tab_gaps).max(0.) / (other_columns.max(1) as f32 + extra),
        };
        let mut offset = 0.;
        for (index, (label, appearance, action)) in line.into_iter().enumerate() {
            let width = match trailing_width {
                Some(trailing) if index == 0 => span - trailing,
                Some(trailing) => trailing,
                None if index == 0 && refresh_column > 0. => refresh_column,
                None if action == Some(Action::Tab(Tab::Participants)) => cell_width * (1. + extra),
                None => cell_width,
            };
            let mut rect = Rect::new(
                left + offset + setup_inset,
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
            if action == Some(Action::GoToParticipants) {
                rect = crate::layout::button_in(rect, scale);
            }
            if !label.is_empty() && shows(rect) {
                items.push(Item {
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

fn attention_card(
    card: Rect,
    title: &str,
    reason: &str,
    (button, appearance, action): &Cell,
    scale: f32,
) -> [Item; 4] {
    let Rect {
        x: left,
        y,
        width,
        height,
    } = card;
    let inset = (5. * scale).min(height * 0.15);
    let button_width = attention_button_width(button, width, scale);
    let button_height = (height - 2. * inset).min(30. * scale);
    let button_left = card.right() - inset - button_width;
    let text_width = (button_left - left).max(0.);
    let title_height =
        attention_title_height(title, text_width - 2. * BOARD_TEXT_INSET * scale, scale)
            .min((height - 2. * inset - BOARD_EXPLANATION_LINE_HEIGHT * scale).max(0.));
    let reason_y = y + inset + title_height;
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
            label: title.into(),
            description: None,
            appearance: Appearance::AttentionTitle,
            action: None,
        },
        Item {
            clip: None,
            rect: Rect::new(left, reason_y, text_width, card.bottom() - inset - reason_y),
            label: reason.into(),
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
}
