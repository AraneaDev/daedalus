use super::{
    Action, AgentBoard, Appearance, BOARD_CONTEXT_LINE_HEIGHT, BOARD_CONTEXT_POLICY_LINE_HEIGHT,
    BOARD_EXPLANATION_LINE_HEIGHT, BOARD_ITEM_GAP, BOARD_META_LINE_HEIGHT,
    BOARD_RESULT_LINE_HEIGHT, BOARD_TEXT_INSET, COMPACT_CONTEXT_WIDTH, COMPACT_TAB_STRIP_WIDTH,
    Cell, Details, EditorKind, INBOX_MESSAGE_LINE_HEIGHT, PARTICIPANT_ACTION_SPAN, PlanAction,
    PlanView, Rows, Tab, activity_rows, attention, button, control, details_header, details_rows,
    editor_rows, feedback, inbox_compose, inbox_header, inbox_openers, inbox_rows, label,
    label_layout::{finish_layout, measure_board_label, wrapped_label_lines},
    navigation_row, participant_heading, participant_refresh_rows, participants_rows, plans,
    policy_label, setup_step, submit_label, task_rows,
};
use crate::{geometry::Rect, state::AppState};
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

fn context_row_geometry(
    lead: &str,
    policy: &str,
    width: f32,
    scale: f32,
    compact: bool,
) -> (f32, f32, f32) {
    let half = width / 2.;
    let gap = BOARD_ITEM_GAP * scale;
    let (policy_width, policy_height) = if compact {
        let (_, natural_width) =
            measure_board_label(policy, f32::INFINITY, scale, Appearance::ContextPolicy);
        let fitted = natural_width.ceil().min(half);
        let lines = if fitted >= natural_width {
            1
        } else {
            wrapped_label_lines(policy, fitted, scale, Appearance::ContextPolicy)
        };
        (fitted, lines as f32 * BOARD_CONTEXT_POLICY_LINE_HEIGHT)
    } else {
        (half, 0.)
    };
    let lead_width = width - policy_width;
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
    let policy_span = if compact {
        policy_width + gap
    } else {
        policy_width
    };
    (lead_width, policy_span, height)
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

fn layout_inspector(
    panel: &AgentBoard,
    header: Vec<Cell>,
    rows: Rows,
    bounds: Rect,
    header_height: f32,
    scale: f32,
    push: &mut impl FnMut(Vec<Cell>, f32, f32, f32, f32, Option<Rect>),
) -> BoardScroll {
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
        bounds.width,
        (bounds.height - header_height - 2. * inset).max(0.),
    );
    let actions = rows
        .iter()
        .flat_map(|line| line.iter().filter_map(|cell| cell.2.clone()))
        .collect();
    if viewport.height <= 0. {
        return board_scroll(viewport, scale, 0., 0., actions, None);
    }
    let span = (viewport.width - 10. * scale).max(0.);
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

pub fn layout(state: &AppState, bounds: Rect, scale: f32) -> BoardLayout {
    let panel = &state.agent_board;
    let wide = bounds.width >= 860. * scale;
    let wide_header = bounds.width > COMPACT_CONTEXT_WIDTH * scale;
    let refresh_span = (if wide_header { 36. } else { 44. } + BOARD_ITEM_GAP) * scale;
    let current = panel.workspace == state.active_workspace_id;
    let workspace_picker = state.workspaces.len() > 1 && panel.workspace_picker_return.is_some();
    let current_workspace = state
        .active_workspace()
        .filter(|_| state.workspaces.len() > 1);
    let workspace_label =
        |workspace| crate::sidebar_content::workspace_display_label(workspace, &state.workspaces);
    let goal_editor = panel.editor.as_ref().filter(|editor| {
        !workspace_picker && current && panel.plans_supported && editor.kind == EditorKind::NewGoal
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

    let pad = 8. * scale;
    let w = (bounds.width - 2. * pad).clamp(0., 1120. * scale);
    let x = bounds.x + (bounds.width - w) / 2.;
    let text_columns = |span: f32| ((span / scale - 18.) / 7.).max(9.) as usize;
    let width = text_columns(w);
    let gap = 24. * scale;
    let split_inbox = wide
        && current
        && panel.tab == Tab::Inbox
        && panel.details.is_none()
        && panel.plans.view.is_none()
        && panel.editor.is_none()
        && panel.inbox_member.is_some()
        && panel.snapshot.is_some();
    let list_span = (w - gap) * if split_inbox { 0.30 } else { 0.53 };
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
    let mut items = Vec::new();
    let row_y = |row: usize| bounds.y + pad + row as f32 * row_height;
    let mut push = |line: Vec<Cell>,
                    y: f32,
                    height: f32,
                    left: f32,
                    span: f32,
                    viewport: Option<Rect>| {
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
            items.extend(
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
            ] => Some(88. * scale),
            [_, (_, _, Some(Action::CancelEdit))] if goal_editor.is_some() => Some(88. * scale),
            [_, (_, _, Some(Action::RefreshInbox(_)))] => Some(132. * scale),
            [_, (_, _, Some(Action::Inbox(_)))] if panel.tab == Tab::Inbox => Some(148. * scale),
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
            let width = if let Some(widths) = inbox_header_widths {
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
            if action == Some(Action::SetupNext) {
                rect = crate::geometry::button_in(rect, scale);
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
    };
    let compact_details =
        !wide && panel.details.is_some() && board_editor.is_none() && goal_editor.is_none();
    let roomy_context = capacity >= if compact_details { 9 } else { 7 };
    let show_refresh = !workspace_picker && current && (panel.supported || panel.plans_supported);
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
    push(
        vec![button("Back to terminals", Action::Toggle)],
        row_y(0),
        row_height,
        x + w - back_span,
        back_span,
        None,
    );
    let title_span = if title_refresh {
        (140. * scale).min(title_space - picker_span)
    } else {
        title_space - picker_span
    };
    push(
        vec![label("Agent Board", Appearance::Title)],
        row_y(0),
        row_height,
        x,
        title_span,
        None,
    );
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
    if let Some(workspace) = current_workspace {
        push(
            vec![button(workspace_label(workspace), Action::WorkspacePicker)],
            row_y(picker_row),
            row_height,
            picker_left,
            picker_width,
            None,
        );
    }
    if header_refresh {
        let (row, left, span) = if title_refresh {
            (0, x + title_span, inline_refresh_span)
        } else if stacked_refresh {
            (1, x, w.min(refresh_span))
        } else {
            (
                0,
                x + w - back_span - inline_refresh_span,
                inline_refresh_span,
            )
        };
        push(
            vec![button("Refresh board", Action::CheckBoard)],
            row_y(row),
            row_height,
            left,
            span,
            None,
        );
    }
    let mut rows = Vec::new();
    let mut inspector = None;
    let mut goal_submit = None;
    let mut editor_actions = None;
    let review_actions = if current && !workspace_picker && board_editor.is_none() {
        plans::revision_decisions(panel)
    } else {
        None
    };
    let mut top = if stacked_refresh || stacked_picker {
        2
    } else {
        1
    };
    if !workspace_picker && let Some((message, failed)) = feedback(state) {
        let row = vec![label(message, Appearance::BoardFeedback { failed })];
        let height = board_body_row_height(&row, row_height, scale, w);
        let count = (height / row_height).ceil() as usize;
        if top + count + 4 <= capacity {
            push(row, row_y(top), count as f32 * row_height, x, w, None);
            top += count;
        } else {
            rows.push(row);
        }
    }
    let mut context_extra = 0.;
    let plan_page =
        if !workspace_picker && current && panel.plans_supported && goal_editor.is_none() {
            if let Some(editor) = board_editor {
                editor
                    .kind
                    .is_plan()
                    .then(|| plans::editor_rows(state, editor, width))
            } else if let Some(view) = &panel.plans.view {
                Some(plans::view_rows(state, view, width, true))
            } else if !panel.supported {
                Some(plans::view_rows(state, &PlanView::Overview, width, false))
            } else {
                None
            }
        } else {
            None
        };
    if workspace_picker {
        rows.extend(
            state
                .workspaces_in_sidebar_order()
                .into_iter()
                .map(|workspace| {
                    vec![control(
                        workspace_label(workspace),
                        Action::ChooseWorkspace(workspace.id),
                        if Some(workspace.id) == state.active_workspace_id {
                            Appearance::Selected
                        } else {
                            Appearance::Button
                        },
                    )]
                }),
        );
    } else if let Some((header, plan_rows)) = plan_page {
        if capacity >= 4 {
            push(header, row_y(top), row_height, x, w, None);
            top += 1;
        } else {
            rows.push(header);
        }
        rows.extend(plan_rows);
    } else if let Some(snapshot) = panel
        .snapshot
        .as_ref()
        .filter(|_| current && (goal_editor.is_none() || split_goal))
    {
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
            label(policy_label(snapshot.mode), Appearance::Muted),
        ];
        if context_refresh {
            status.push(button("Refresh board", Action::CheckBoard));
        }
        if lead_online {
            status.push(control(
                submit_label(snapshot.mode),
                Action::Edit(EditorKind::Dispatch),
                Appearance::Primary,
            ));
        }
        if panel.tab == Tab::Tasks && goal_editor.is_none() && plans::can_create(state) {
            status.push(control(
                "New goal",
                Action::Plan(PlanAction::NewGoal),
                Appearance::Primary,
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
        let narrow_context = bounds.width <= COMPACT_CONTEXT_WIDTH * scale;
        let actions_span: f32 = actions
            .iter()
            .map(|(_, _, action)| match action {
                Some(Action::CheckBoard) => refresh_span,
                _ => 134. * scale,
            })
            .sum();
        let stacked_actions =
            !actions.is_empty() && (narrow_context || w < 380. * scale + actions_span);
        let context_fits = roomy_context
            && (!compact_details
                || capacity.saturating_sub(top) >= 4 + usize::from(stacked_actions));
        if board_editor.is_none() && context_fits {
            let status_span = if stacked_actions { w } else { w - actions_span };
            let mut policy = status.pop().unwrap();
            if narrow_context {
                policy.1 = Appearance::ContextPolicy;
            }
            let (lead_span, policy_span, required) =
                context_row_geometry(&status[0].0, &policy.0, status_span, scale, narrow_context);
            let downstream = 3 + usize::from(stacked_actions);
            let limit = capacity.saturating_sub(top + downstream).max(1) as f32 * row_height;
            let min = if narrow_context && stacked_actions {
                ((crate::geometry::BUTTON_HEIGHT - BOARD_ITEM_GAP) * scale).min(row_height)
            } else {
                row_height
            };
            let height = required.clamp(min, limit);
            status[0].1 = Appearance::Context;
            push(status, row_y(top), height, x, lead_span, None);
            push(
                vec![policy],
                row_y(top),
                height,
                x + lead_span,
                policy_span,
                None,
            );
            context_extra = height - row_height;
            if stacked_actions {
                top += 1;
                push(
                    actions,
                    row_y(top) + context_extra,
                    row_height,
                    x,
                    actions_span.min(w),
                    None,
                );
            } else {
                push(
                    actions,
                    row_y(top),
                    row_height,
                    x + status_span,
                    actions_span,
                    None,
                );
            }
            top += 1;
            if let Some(lines) = guidance.as_ref() {
                let height =
                    |line: &[Cell]| board_body_row_height(line, row_height, scale, guidance_span);
                let total: f32 = lines.iter().map(|line| height(line)).sum();
                let needed = (total / row_height).ceil() as usize;
                if capacity.saturating_sub(top) >= needed + 3 {
                    let mut y = row_y(top) + context_extra;
                    for line in guidance.take().unwrap() {
                        let height = height(&line);
                        push(line, y, height, x, guidance_span, None);
                        y += height;
                    }
                    top += needed;
                    context_extra += total - needed as f32 * row_height;
                }
            }
            push(
                navigation,
                row_y(top) + context_extra,
                row_height,
                x,
                w,
                None,
            );
            top += 1;
        } else if board_editor.is_none() && (panel.details.is_none() || compact_details) {
            if compact_details && capacity.saturating_sub(top) >= 3 {
                push(navigation, row_y(top), row_height, x, w, None);
                top += 1;
            } else {
                rows.push(navigation);
            }
            rows.push(status);
            if !actions.is_empty() {
                rows.push(actions);
            }
        }
        if let Some(guidance) = guidance {
            rows.extend(guidance);
        }
        if let Some(editor) = board_editor {
            let (mut body, actions) = editor_rows(editor, state, snapshot, width, w, scale);
            if capacity >= 4 {
                push(
                    body.remove(0),
                    row_y(top) + context_extra,
                    row_height,
                    x,
                    w,
                    None,
                );
                top += 1;
                editor_actions = Some(actions);
            } else {
                body.push(actions);
            }
            rows.extend(body);
        } else {
            if panel.details.is_none() || wide {
                rows.extend(match panel.tab {
                    Tab::Tasks => {
                        let mut tasks = attention::attention_rows(state, snapshot);
                        if panel.plans_supported {
                            let list_width = if wide && (panel.details.is_some() || split_goal) {
                                text_columns(list_span)
                            } else {
                                width
                            };
                            tasks.extend(plans::compact_rows(panel, list_width));
                        }
                        tasks.extend(task_rows(
                            panel,
                            snapshot,
                            wide && panel.details.is_none() && !split_goal,
                        ));
                        tasks
                    }
                    Tab::Participants => {
                        let columns = (w / (PARTICIPANT_ACTION_SPAN * scale)).floor().max(1.);
                        participants_rows(state, snapshot, columns as usize)
                    }
                    Tab::Inbox if split_inbox => {
                        let mut header = inbox_header(panel);
                        header.extend(inbox_compose(snapshot));
                        inspector = Some((
                            header,
                            inbox_rows(panel, snapshot, inspector_span - 10. * scale, scale),
                            row_y(top) + context_extra,
                        ));
                        top += 1;
                        let mut roster =
                            vec![vec![label("Inbox participants", Appearance::Section)]];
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
                            if capacity.saturating_sub(top) >= 3 && rows.is_empty() {
                                for controls in [toolbar, header] {
                                    push(
                                        controls,
                                        row_y(top) + context_extra,
                                        row_height,
                                        x,
                                        w,
                                        None,
                                    );
                                    top += 1;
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
                });
            }
            if let Some(selection) = panel.details {
                let header_y = row_y(top) + context_extra;
                top += 1;
                let span = if wide { inspector_span } else { w };
                let detail_rows = details_rows(
                    state,
                    panel,
                    snapshot,
                    selection,
                    if wide {
                        text_columns(inspector_span)
                    } else {
                        width
                    },
                    (span - 10. * scale).max(0.),
                    scale,
                );
                if wide {
                    inspector = Some((details_header(selection), detail_rows, header_y));
                } else {
                    rows.extend(detail_rows);
                    inspector = Some((
                        details_header(selection),
                        std::mem::take(&mut rows),
                        header_y,
                    ));
                }
            }
        }
    } else if current && panel.supported && goal_editor.is_none() {
        if capacity.saturating_sub(top) >= 3 {
            push(
                navigation_row(panel.tab),
                row_y(top),
                row_height,
                x,
                w,
                None,
            );
            top += 1;
        } else {
            rows.push(navigation_row(panel.tab));
        }
        if panel.tab == Tab::Participants {
            rows.extend(participant_refresh_rows(panel));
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
                            participant_heading(
                                member,
                                roster.orchestrator.as_deref(),
                                index > 0,
                                None,
                            )
                        }),
                );
            }
        }
    }
    if let Some(editor) = goal_editor {
        let span = if split_goal { inspector_span } else { w };
        let (header, mut draft) = plans::editor_rows(state, editor, text_columns(span));
        if !split_goal && !rows.is_empty() {
            rows.append(&mut draft);
            draft = std::mem::take(&mut rows);
        }
        if matches!(
            draft.last().map(Vec::as_slice),
            Some([(_, _, Some(Action::Submit))])
        ) {
            goal_submit = draft.pop();
        }
        let header_y = row_y(top) + context_extra;
        top += 1;
        inspector = Some((header, draft, header_y));
    }
    let row_y = |row| row_y(row) + context_extra;
    let capacity = ((bounds.height - pad * 2. - context_extra) / row_height)
        .floor()
        .max(1.) as usize;
    let body_y = row_y(top);
    let split = split_goal || (goal_editor.is_none() && inspector.is_some() && wide);
    let list_y = if split { body_y - row_height } else { body_y };
    let inspector_bounds = inspector.as_ref().map(|(_, _, y)| {
        let (left, span) = if split {
            (x + list_span + gap, inspector_span)
        } else {
            (x, w)
        };
        Rect::new(left, *y, span, (bounds.bottom() - pad - y).max(0.))
    });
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
        if matches!(line, [(_, _, Some(Action::TaskFilter | Action::Filter(_)))]) {
            return span.min(320. * scale);
        }
        if panel.tab == Tab::Participants
            && panel.editor.is_none()
            && panel.plans.view.is_none()
            && matches!(
                line.first(),
                Some((_, Appearance::DisabledRemove(_), _))
                    | Some((
                        _,
                        _,
                        Some(
                            Action::Request(Request::List | Request::Leave { .. })
                                | Action::Inbox(_)
                                | Action::ParticipantTasks(_)
                                | Action::Lead(_)
                                | Action::Focus(_)
                                | Action::Edit(EditorKind::Reconnect(_))
                        )
                    ))
            )
        {
            span.min(line.len() as f32 * PARTICIPANT_ACTION_SPAN * scale)
        } else {
            span
        }
    };
    let (list_x, body_width) = if workspace_picker {
        (picker_left, picker_width)
    } else {
        (x, if split { list_span } else { w })
    };
    let editor_footer_y = row_y(capacity - 1) - 1.5 * scale;
    let list_bottom = if editor_actions.is_some() || review_actions.is_some() {
        editor_footer_y
    } else {
        bounds.bottom() - pad
    };
    let list_view = Rect::new(list_x, list_y, body_width, (list_bottom - list_y).max(0.));
    let list_scroll = if rows.is_empty() || list_view.height <= 0. {
        None
    } else {
        let span = (body_width - 10. * scale).max(0.);
        let variable = board_editor.is_none() && panel.plans.view.is_none();
        let mut offsets = Vec::with_capacity(rows.len() + 1);
        offsets.push(0.);
        for line in &rows {
            let height = if variable
                || matches!(
                    line.as_slice(),
                    [(_, Appearance::BoardFeedback { .. }, None)]
                ) {
                board_body_row_height(line, row_height, scale, span)
            } else {
                row_height
            };
            offsets.push(offsets.last().unwrap() + height.min(list_view.height));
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
            let height = offsets[index + 1] - offsets[index];
            let line_span = body_span(&line, span);
            push(
                line,
                list_y + offsets[index] - offset,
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
    };
    let mut goal_footer = None;
    let inspector_scroll =
        inspector
            .zip(inspector_bounds)
            .map(|((header, mut rows, _), bounds)| {
                let (content, footer) = if let Some(submit) = goal_submit {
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
                let scroll =
                    layout_inspector(panel, header, rows, content, row_height, scale, &mut push);
                if let Some((submit, footer)) = footer {
                    let span = ((112. + BOARD_ITEM_GAP) * scale).min(footer.width);
                    push(
                        submit,
                        footer.y,
                        row_height,
                        footer.right() - span,
                        span,
                        None,
                    );
                    goal_footer = Some(footer);
                }
                scroll
            });
    let review_footer = review_actions.map(|actions| {
        let span = w.min(322. * scale);
        push(
            actions,
            row_y(capacity - 1),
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
    let editor_footer = goal_footer.or(review_footer).or_else(|| {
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
                push(vec![cell], row_y(row), row_height, left, span, None);
                left += span;
            }
            Rect::new(
                x,
                editor_footer_y,
                (w - 4. * scale).max(0.),
                (bounds.bottom() - pad - editor_footer_y).max(0.),
            )
        })
    });
    finish_layout();
    BoardLayout {
        bounds,
        inspector: inspector_bounds,
        inspector_scroll,
        editor_footer,
        items,
        list_scroll,
        editor_session: panel.editor.as_ref().map(|editor| editor.session),
    }
}
