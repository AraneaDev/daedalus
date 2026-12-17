//! The board's drawers, the first-run screen and the popover.

use super::*;

/// Places the drawer's pinned header, its scrolling rows and its fixed footer.
pub(super) fn layout_drawer(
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
pub(super) const FIRST_RUN_WIDTH: f32 = 720.;
/// The first-run panel in place of the regions, beside the drawer when one is open and
/// there is room.
pub(super) fn layout_first_run(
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
    // Keep every available pixel for the steps on narrow or short boards.
    let pad = 16. * scale;
    let framed =
        area.width >= FIRST_RUN_WIDTH * scale + 2. * pad && area.height >= 8. * b.row_height;
    if framed {
        area.x += (area.width - FIRST_RUN_WIDTH * scale) / 2.;
        area.y += pad;
        area.height -= 2. * pad;
    }
    area.width = area.width.min(FIRST_RUN_WIDTH * scale);
    let mut rows: Rows = feedback_row.into_iter().collect();
    let width = area.width;
    rows.extend(first_run::first_run_rows(state, |step, action| {
        label_span(step, scale, f32::INFINITY) + label_span(action, scale, f32::INFINITY) <= width
    }));
    if framed {
        // The scroll owns wrapping and row positions. Centre the short guide only when
        // it all fits, leaving longer feedback free to scroll in the same viewport.
        let height = rows
            .iter()
            .map(|line| board_body_row_height(line, b.row_height, scale, area.width))
            .sum::<f32>()
            + BOARD_SECTION_SPACE * scale;
        if height < area.height && frame.drawer.is_none() {
            area.y += (area.height - height) / 2.;
            area.height = height;
        }
        b.items.push(Item {
            rect: Rect::new(
                area.x - pad,
                area.y - pad,
                area.width + 2. * pad,
                area.height.min(height) + 2. * pad,
            ),
            clip: None,
            label: String::new(),
            description: None,
            appearance: Appearance::Card,
            action: None,
        });
    }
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
/// The open header popover, under the control that opened it: the policy popover's title,
/// choices and buttons, or the "More actions" menu. The items it covers go, so only the
/// popover reads and takes input there.
pub(super) fn layout_popover(
    b: &mut LayoutBuilder,
    state: &AppState,
    menu: Option<HeaderMenu>,
) -> Option<Rect> {
    let panel = &state.agent_board;
    let popover = panel.popover?;
    let opener = match popover {
        Popover::StopTeam => Action::Team(TeamAction::ConfirmStop(true)),
        Popover::RemoveWorktree => Action::Worktree(WorktreeAction::Remove(
            panel.worktree_removal.as_ref()?.reviewed.path.clone(),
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
        Popover::RemoveWorktree => rows = crate::agent_board::rows::removal_rows(panel)?,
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
pub(super) fn push_drawer_header(
    b: &mut LayoutBuilder,
    header: Vec<Cell>,
    rect: Rect,
    height: f32,
) {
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
pub(super) fn inspected_entry(panel: &AgentBoard) -> Option<Action> {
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
