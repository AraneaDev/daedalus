//! The board's columns: Needs you, Team, Work and Conversation.

use super::*;

/// The Needs you band: setup guidance and the decisions waiting on the person, under its
/// "Needs you · {n}" heading. The first few show, then "Show all {n}"; with nothing waiting,
/// one line says so.
pub(super) fn needs_you_rows(state: &AppState, snapshot: &Board, span: f32, scale: f32) -> Rows {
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
pub(super) const WORK_COLUMNS_MIN: f32 = 400.;
/// Whether Needs you leads with the setup step: no orchestrator is online and no drawer
/// is open.
pub(super) fn shows_setup_step(state: &AppState, snapshot: &Board) -> bool {
    let panel = &state.agent_board;
    let lead_online = snapshot
        .orchestrator
        .as_deref()
        .is_some_and(|name| snapshot.participant_online(name));
    !lead_online && panel.drawer().is_none()
}
/// How many of `decisions` the band shows: all once expanded, else what fits in its first
/// few rows beside the setup step.
pub(super) fn decisions_shown(state: &AppState, snapshot: &Board, decisions: usize) -> usize {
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
pub(super) fn needs_you_height(rows: &Rows, row_height: f32, scale: f32, span: f32) -> f32 {
    rows.iter()
        .skip(1)
        .map(|line| board_body_row_height(line, row_height, scale, span))
        .sum()
}
/// A label-sized span for a header button, at most `limit`. Measured at the heading size,
/// a little larger than the button's, so the label never clips.
pub(super) fn label_span(text: &str, scale: f32, limit: f32) -> f32 {
    let (_, natural) = measure_board_label(text, f32::INFINITY, scale, Appearance::AttentionTitle);
    (natural.ceil() + (2. * BOARD_TEXT_INSET + 3. * BOARD_ITEM_GAP) * scale).min(limit)
}
/// The widths of a drawer's decisions, one list per footer row from the bottom up. The
/// bottom row ends with the last (primary) decision; each row keeps the decisions' order
/// and fits in `available`.
pub(super) fn decision_lines(cells: &[Cell], scale: f32, available: f32) -> Vec<Vec<f32>> {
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
/// Lays `rows` out in `view`, scrolled to `offset` logical pixels, and keeps the focused
/// control, or `reveal`, in view.
#[allow(clippy::too_many_arguments)]
pub(super) fn layout_scroll(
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
pub(super) fn layout_region(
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
pub(super) fn heading(region: Region) -> Vec<Cell> {
    vec![label(region.label(), Appearance::Section)]
}
/// The Team column's heading: the running team, or how many agents there are.
pub(super) fn team_heading(panel: &AgentBoard) -> Vec<Cell> {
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
pub(super) fn team_region_rows(state: &AppState) -> Rows {
    let panel = &state.agent_board;
    let now = panel.now_ms();
    if let Some(snapshot) = panel.snapshot.as_ref() {
        let events = board_events(panel, snapshot);
        let mut rows = team_rows(state, snapshot, events, active_plan(panel), now);
        // The team's worktrees close the column.
        rows.extend(crate::agent_board::rows::worktree_rows(panel));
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
pub(super) fn work_region_rows(state: &AppState, columns: bool) -> Rows {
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
pub(super) fn conversation_heading() -> Vec<Cell> {
    vec![
        label(Region::Conversation.label(), Appearance::Section),
        button(
            crate::agent_board::ACTIVITY_REFRESH_LABEL,
            Action::RefreshActivity,
        ),
    ]
}
/// The conversation's filters, its feed, and the box that sits under it.
pub(super) fn conversation_rows(panel: &AgentBoard, span: f32, scale: f32) -> (Rows, Rows, Rows) {
    let Some(snapshot) = panel.snapshot.as_ref() else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let text = (span - 10. * scale).max(0.);
    let (filters, feed) = conversation_feed_rows(panel, snapshot, text, scale);
    (filters, feed, compose_rows(panel))
}
/// Whether `label` is the region's heading: its name, or its name with a count ("Needs you
/// · 3"); Team's reads "Agents · 3" until a team runs.
pub(super) fn is_region_heading(region: Region, label: &str) -> bool {
    let name = region.label();
    label == name
        || label.starts_with(&format!("{name} · "))
        || region == Region::Team && label.starts_with("Agents · ")
}
/// A phone-width board: Needs you, Team, Work and Conversation stacked in one scroll under
/// the header. Each region's rect is then the part of the column it holds on screen, so
/// assistive tech and the pointer still find the regions.
pub(super) fn layout_compact_column(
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
