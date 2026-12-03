use super::{AppState, ChromeLineSpec, TextRenderer, Theme, WorkspaceLayout};
use crate::agent_board::{
    Action, Appearance, BOARD_CONTEXT_FONT_SIZE, BOARD_CONTEXT_LINE_HEIGHT,
    BOARD_CONTEXT_POLICY_FONT_SIZE, BOARD_CONTEXT_POLICY_LINE_HEIGHT, BOARD_EXPLANATION_FONT_SIZE,
    BOARD_EXPLANATION_LINE_HEIGHT, BOARD_META_LINE_HEIGHT, BOARD_META_SIZE,
    BOARD_RESULT_LINE_HEIGHT, BOARD_RESULT_SIZE, BOARD_TEXT_INSET, COMPACT_CONTEXT_WIDTH,
    COMPACT_NAVIGATION_WIDTH, COMPACT_TAB_STRIP_WIDTH, Editor, EditorKind, Field,
    INBOX_MESSAGE_LINE_HEIGHT, INBOX_MESSAGE_SIZE, Item, PlanAction, PlanView, Tab,
};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::renderer::{
    BOARD_ACTION_ICON_GAP, BOARD_ACTION_ICON_SIZE, QuadInstance, approval_style,
};
use crate::settings::argument_line_ranges;
use daedalus_proto::agent_bus::{Outcome, Request};
use glyphon::Family;
use glyphon::cosmic_text::{Cursor, Ellipsize};
use std::ops::Range;
use std::sync::LazyLock;

const TAB_ICON_SIZE: f32 = 12.;
const TAB_ICON_GAP: f32 = 6.;

// The browser draws these same rectangles as SVGs. Parse the bundled geometry once.
static TAB_ICONS: LazyLock<[Vec<[u8; 4]>; 4]> = LazyLock::new(|| {
    [
        include_str!("../../../../../assets/workbench-icons/tasks.svg"),
        include_str!("../../../../../assets/workbench-icons/participants.svg"),
        include_str!("../../../../../assets/workbench-icons/inbox.svg"),
        include_str!("../../../../../assets/workbench-icons/activity.svg"),
    ]
    .map(|svg| {
        svg.lines()
            .map(str::trim)
            .filter(|line| line.starts_with("<rect "))
            .map(|line| {
                let mut values = line.split('"').skip(1).step_by(2);
                std::array::from_fn(|_| {
                    values
                        .next()
                        .and_then(|value| value.parse().ok())
                        .expect("bundled tab icon must use integer x, y, width and height")
                })
            })
            .collect()
    })
});

fn tab_icon(tab: Tab) -> &'static [[u8; 4]] {
    let index = match tab {
        Tab::Tasks => 0,
        Tab::Participants => 1,
        Tab::Inbox => 2,
        Tab::Activity => 3,
    };
    &TAB_ICONS[index]
}

fn editor_icons(kind: &EditorKind) -> Option<(WorkbenchIcon, WorkbenchIcon)> {
    use WorkbenchIcon::{Add, Forward, Output, Refresh, Save};
    match kind {
        EditorKind::Dispatch | EditorKind::Message => Some((Forward, Forward)),
        EditorKind::Finish { .. } => Some((Output, Save)),
        EditorKind::Join(_) | EditorKind::NewGoal => Some((Add, Add)),
        EditorKind::Reconnect(_) | EditorKind::Rebind { .. } => Some((Refresh, Refresh)),
        _ => None,
    }
}

impl TextRenderer {
    pub(super) fn build_agent_board_items(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        self.build_workspace_toolbar(state, layout, theme);
        if let Some(board) = &layout.agent_board {
            for batch in board.items.chunk_by(|a, b| a.clip == b.clip) {
                let first_text = self.chrome_items.len();
                let first_glyph = self.toolbar_glyphs.len();
                let first_icon = self.board_icon_quads.len();
                for item in batch {
                    self.board_label(item, state, theme, board.bounds.width);
                }
                if let Some(viewport) = batch[0].clip {
                    let clip = super::rect_to_bounds(viewport);
                    for item in &mut self.chrome_items[first_text..] {
                        item.clip_to(clip);
                    }
                    if first_glyph < self.toolbar_glyphs.len() {
                        self.toolbar_glyph_clips
                            .push((first_glyph..self.toolbar_glyphs.len(), clip));
                    }
                    for quad in &mut self.board_icon_quads[first_icon..] {
                        let [x, y, width, height] = quad.rect;
                        quad.rect = crate::layout::Rect::new(x, y, width, height)
                            .intersection(viewport)
                            .map_or([0.; 4], |rect| [rect.x, rect.y, rect.width, rect.height]);
                    }
                }
            }
        }
    }

    fn board_label(&mut self, item: &Item, state: &AppState, theme: &Theme, board_width: f32) {
        if item.appearance == Appearance::AttentionSurface {
            return;
        }
        let s = self.scale_factor;
        let approval = approval_style(item, state, s);
        let rect = approval.as_ref().map_or(item.rect, |style| style.rect);
        let is_navigation = matches!(item.action, Some(Action::Tab(_)));
        let compact_navigation = is_navigation && board_width <= COMPACT_TAB_STRIP_WIDTH * s;
        let compact_context =
            item.appearance == Appearance::Context && board_width <= COMPACT_CONTEXT_WIDTH * s;
        let context_policy = item.appearance == Appearance::ContextPolicy;
        let (font, fg, bold) = match item.appearance {
            Appearance::Title => (18., theme.text_primary, false),
            Appearance::EditorTitle => (16., theme.text_primary, false),
            Appearance::Section | Appearance::AttentionTitle => (14., theme.text_primary, false),
            Appearance::Context | Appearance::ParticipantHeading { .. } => {
                (BOARD_CONTEXT_FONT_SIZE, theme.text_primary, false)
            }
            Appearance::ContextPolicy => (BOARD_CONTEXT_POLICY_FONT_SIZE, theme.text_muted, false),
            Appearance::AttentionReason
            | Appearance::Explanation
            | Appearance::SectionStatus { failed: false } => {
                (BOARD_EXPLANATION_FONT_SIZE, theme.text_muted, false)
            }
            Appearance::BoardFeedback { failed: false } => {
                (BOARD_EXPLANATION_FONT_SIZE, theme.text_primary, false)
            }
            Appearance::SectionStatus { failed: true }
            | Appearance::BoardFeedback { failed: true } => {
                (BOARD_EXPLANATION_FONT_SIZE, theme.status_err, false)
            }
            Appearance::DisabledRemove(_)
            | Appearance::DisabledAttention
            | Appearance::DisabledPicker => (13., theme.text_primary.with_alpha(0.64), false),
            Appearance::BoardMeta | Appearance::BriefLine => {
                (BOARD_META_SIZE, theme.text_muted, false)
            }
            Appearance::ResultBody => (BOARD_RESULT_SIZE, theme.text_primary, false),
            Appearance::MessageBody => (INBOX_MESSAGE_SIZE, theme.text_primary, false),
            Appearance::Button if item.refresh_icon_only(s) => (13., theme.text_muted, false),
            Appearance::Muted | Appearance::EditorFeedback => (12., theme.text_muted, false),
            Appearance::Selected if compact_navigation => (12., theme.border_focused, false),
            Appearance::Button if compact_navigation => (12., theme.text_primary, false),
            Appearance::Primary | Appearance::Selected | Appearance::Task { selected: true } => {
                (13., theme.border_focused, false)
            }
            Appearance::PendingChoice => {
                (13., theme.branch_accent.unwrap_or(theme.text_muted), false)
            }
            Appearance::Approval if approval.is_some_and(|style| style.hovered) => {
                (13., theme.border_focused, false)
            }
            _ => (13., theme.text_primary, false),
        };
        let font = if matches!(
            item.action,
            Some(Action::Mode(_) | Action::SaveMode | Action::Toggle)
        ) {
            12.
        } else {
            font
        };
        let line = match item.appearance {
            Appearance::ResultBody => BOARD_RESULT_LINE_HEIGHT,
            Appearance::MessageBody => INBOX_MESSAGE_LINE_HEIGHT,
            Appearance::BoardMeta | Appearance::BriefLine => BOARD_META_LINE_HEIGHT,
            Appearance::Context
            | Appearance::AttentionTitle
            | Appearance::ParticipantHeading { .. } => BOARD_CONTEXT_LINE_HEIGHT,
            Appearance::ContextPolicy => BOARD_CONTEXT_POLICY_LINE_HEIGHT,
            Appearance::AttentionReason
            | Appearance::Explanation
            | Appearance::SectionStatus { .. }
            | Appearance::BoardFeedback { .. } => BOARD_EXPLANATION_LINE_HEIGHT,
            _ => font * 1.35,
        };
        let compact_header_action = board_width <= COMPACT_NAVIGATION_WIDTH * s
            && matches!(
                item.action,
                Some(Action::Edit(EditorKind::Dispatch) | Action::Plan(PlanAction::NewGoal))
            );
        let goal_submit = matches!(item.action, Some(Action::Submit))
            && state
                .agent_board
                .editor
                .as_ref()
                .is_some_and(|editor| editor.kind == EditorKind::NewGoal);
        let participant_action = state.agent_board.tab == Tab::Participants
            && state.agent_board.editor.is_none()
            && (matches!(item.appearance, Appearance::DisabledRemove(_))
                || matches!(
                    item.action,
                    Some(
                        Action::Inbox(_)
                            | Action::ParticipantTasks(_)
                            | Action::Lead(_)
                            | Action::Focus(_)
                            | Action::Edit(EditorKind::Reconnect(_))
                            | Action::Request(Request::Leave { .. })
                    )
                ));
        let padding = if context_policy {
            0.
        } else if compact_navigation {
            1.
        } else if is_navigation
            || compact_header_action
            || goal_submit
            || participant_action
            || matches!(
                item.action,
                Some(Action::Mode(_) | Action::SaveMode | Action::Toggle)
            )
        {
            4.
        } else if matches!(item.action, Some(Action::Attention(_)))
            || item.appearance == Appearance::DisabledAttention
        {
            5.
        } else {
            BOARD_TEXT_INSET
        } * s;
        let trailing_padding = if compact_context { 0. } else { padding };
        let spec = ChromeLineSpec {
            text: &item.label,
            left: rect.x + padding,
            top: rect.y + ((rect.height - line * s) / 2.).max(0.),
            max_w: (rect.width - padding - trailing_padding).max(1.),
            bounds: rect,
            font_size_logical: font,
            line_height_logical: line,
            color: fg,
            bold,
        };
        if let Appearance::ParticipantHeading { name_len, .. } = item.appearance {
            let (name, status) = item.label.split_at(name_len);
            let heading = self.build_chrome_text_with(
                ChromeLineSpec {
                    top: rect.y + 3. * s,
                    ..spec
                },
                false,
                true,
                glyphon::Family::SansSerif,
                |buffer, attrs, shaping| {
                    buffer.set_rich_text(
                        [
                            (name, attrs.clone()),
                            (
                                status,
                                attrs.clone().color(theme.text_muted.to_glyphon_color()),
                            ),
                        ],
                        attrs,
                        shaping,
                        None,
                    );
                },
            );
            self.chrome_items.extend(heading);
            return;
        }
        if let Appearance::Checkbox { checked } = item.appearance {
            let square = item.checkbox_bounds(s);
            if checked && square.width >= 6. * s {
                self.workspace_glyph(
                    WorkbenchIcon::Check,
                    square.x + 2. * s,
                    square.y + 2. * s,
                    square.width - 4. * s,
                    theme.border_focused,
                );
            }
            let left = square.right() + 7. * s;
            self.push_chrome_line(ChromeLineSpec {
                text: item
                    .label
                    .strip_prefix("Teammate · ")
                    .unwrap_or(&item.label),
                left,
                max_w: (rect.right() - padding - left).max(1.),
                ..spec
            });
            return;
        }
        if let Some((heading, submit)) = state
            .agent_board
            .editor
            .as_ref()
            .and_then(|editor| editor_icons(&editor.kind))
        {
            let decoration = match item.action {
                None if item.appearance == Appearance::EditorTitle => Some((heading, false)),
                Some(Action::SetOutcome(Outcome::Completed)) => Some((WorkbenchIcon::Check, true)),
                Some(Action::SetOutcome(Outcome::Blocked)) => Some((WorkbenchIcon::Warning, true)),
                Some(Action::Submit) => Some((submit, true)),
                _ => None,
            };
            if let Some((icon, centered)) = decoration {
                self.board_editor_label(spec, icon, centered);
                return;
            }
        }
        if matches!(item.action, Some(Action::Request(Request::Leave { .. })))
            || matches!(item.appearance, Appearance::DisabledRemove(_))
        {
            self.board_editor_label(
                ChromeLineSpec {
                    text: "Remove",
                    ..spec
                },
                WorkbenchIcon::Close,
                true,
            );
            return;
        }
        match item.action {
            Some(Action::CancelEdit) => {
                let icon = if item.label == "Cancel" {
                    WorkbenchIcon::Close
                } else {
                    WorkbenchIcon::ChevronLeft
                };
                self.board_editor_label(spec, icon, true);
            }
            Some(Action::Tab(tab)) => self.board_icon_label(spec, tab, theme, compact_navigation),
            Some(Action::ParticipantTasks(_)) => {
                self.board_icon_label(spec, Tab::Tasks, theme, false)
            }
            Some(Action::GoToParticipants) => {
                self.board_icon_label(spec, Tab::Participants, theme, false)
            }
            Some(Action::Lead(_)) => self.board_editor_label(spec, WorkbenchIcon::Check, true),
            Some(Action::Plan(PlanAction::Open(PlanView::Overview)))
                if item.label == "Workspace plans" =>
            {
                self.board_editor_label(spec, WorkbenchIcon::Board, true);
            }
            Some(Action::Approve(_)) => self.board_editor_label(spec, WorkbenchIcon::Check, false),
            Some(Action::ConfirmCancel {
                redispatch: true, ..
            }) => {
                self.board_editor_label(spec, WorkbenchIcon::Forward, true);
            }
            Some(Action::Reject(_) | Action::ConfirmCancel { .. } | Action::CancelTask { .. }) => {
                self.board_editor_label(spec, WorkbenchIcon::Close, true);
            }
            Some(Action::Edit(EditorKind::Finish { .. })) => {
                self.board_editor_label(spec, WorkbenchIcon::Output, true);
            }
            Some(Action::CloseDetails | Action::Plan(PlanAction::Close)) => {
                self.board_editor_label(spec, WorkbenchIcon::ChevronLeft, true);
            }
            Some(Action::Focus(_)) if state.agent_board.tab == Tab::Participants => {
                self.board_editor_label(spec, WorkbenchIcon::Launch, true);
            }
            Some(Action::Edit(EditorKind::Reconnect(_)))
                if state.agent_board.tab == Tab::Participants =>
            {
                self.board_editor_label(
                    ChromeLineSpec {
                        text: "Reconnect",
                        ..spec
                    },
                    WorkbenchIcon::Refresh,
                    true,
                );
            }
            Some(Action::CheckBoard | Action::Request(Request::List) | Action::RefreshActivity)
                if item.refresh_icon_only(s) =>
            {
                let size = (14. * s).min(rect.width).min(rect.height);
                self.workspace_glyph(
                    WorkbenchIcon::Refresh,
                    rect.x + (rect.width - size) / 2.,
                    rect.y + (rect.height - size) / 2.,
                    size,
                    fg,
                );
            }
            Some(Action::CheckBoard | Action::Request(Request::List)) => {
                self.board_editor_label(spec, WorkbenchIcon::Refresh, true);
            }
            Some(
                Action::FollowUp(_) | Action::Edit(EditorKind::Dispatch | EditorKind::Message),
            ) => {
                self.board_editor_label(spec, WorkbenchIcon::Forward, true);
            }
            Some(Action::Edit(EditorKind::Join(_)) | Action::Plan(PlanAction::NewGoal)) => {
                self.board_editor_label(spec, WorkbenchIcon::Add, true);
            }
            Some(Action::Inbox(_)) => {
                self.board_editor_label(spec, WorkbenchIcon::ChevronRight, true);
            }
            Some(Action::ResultDetails(_)) => {
                self.board_editor_label(spec, WorkbenchIcon::ChevronRight, false);
            }
            Some(Action::Mode(daedalus_proto::agent_bus::ApprovalMode::RequireApproval)) => {
                self.board_editor_label(spec, WorkbenchIcon::Check, true);
            }
            Some(Action::Mode(daedalus_proto::agent_bus::ApprovalMode::AutoStart)) => {
                self.board_editor_label(spec, WorkbenchIcon::Forward, true);
            }
            Some(Action::SaveMode) => self.board_editor_label(spec, WorkbenchIcon::Save, true),
            Some(Action::Toggle) => self.board_editor_label(spec, WorkbenchIcon::ChevronLeft, true),
            Some(Action::RefreshInbox(_) | Action::RefreshActivity) => {
                self.board_editor_label(spec, WorkbenchIcon::Refresh, true);
            }
            None if matches!(
                item.appearance,
                Appearance::AttentionTitle | Appearance::AttentionReason
            ) =>
            {
                let text = self.build_chrome_text(
                    ChromeLineSpec {
                        top: rect.y,
                        ..spec
                    },
                    false,
                    true,
                );
                self.chrome_items.extend(text);
            }
            None if compact_context || context_policy => {
                if let Some(mut item) = self.build_chrome_text(spec, false, true) {
                    let (rows, width) = item
                        .buffer
                        .layout_runs()
                        .fold((0, 0_f32), |(rows, width), run| {
                            (rows + 1, width.max(run.line_w))
                        });
                    item.top = rect.y + ((rect.height - rows as f32 * line * s) / 2.).max(0.);
                    if context_policy {
                        item.left = (rect.right() - width).max(rect.x);
                    }
                    self.chrome_items.push(item);
                }
            }
            None if matches!(
                item.appearance,
                Appearance::Context
                    | Appearance::Explanation
                    | Appearance::SectionStatus { .. }
                    | Appearance::BoardFeedback { .. }
            ) =>
            {
                let spec = ChromeLineSpec {
                    top: rect.y + 3. * s,
                    ..spec
                };
                let text = self.build_chrome_text(spec, false, true);
                self.chrome_items.extend(text);
            }
            None if item.appearance == Appearance::MessageBody => {
                if let Some(item) =
                    self.build_chrome_text_in_family(spec, false, false, glyphon::Family::Monospace)
                {
                    self.chrome_items.push(item);
                }
            }
            None if item.appearance == Appearance::DisabledPicker => {
                let (_, value) = item
                    .label
                    .split_once(" · ")
                    .unwrap_or(("Lead", &item.label));
                let trailing = self.board_picker_indicator(rect, padding, false, fg);
                self.board_field_text(spec, "Lead", value, trailing, theme);
            }
            Some(
                Action::TaskFilter
                | Action::ParticipantPicker(..)
                | Action::Plan(PlanAction::GoalLeadPicker(_)),
            ) => {
                let (caption, expanded) =
                    match item.action {
                        Some(Action::ParticipantPicker(field, _)) => (
                            field.picker_label(),
                            state.agent_board.editor.as_ref().is_some_and(|editor| {
                                editor.open_participant_picker == Some(field)
                            }),
                        ),
                        Some(Action::Plan(PlanAction::GoalLeadPicker(_))) => (
                            "Lead",
                            state
                                .agent_board
                                .editor
                                .as_ref()
                                .is_some_and(|editor| editor.plan_lead_open),
                        ),
                        _ => ("Participant filter", state.agent_board.task_filter_open),
                    };
                let trailing =
                    self.board_picker_indicator(rect, padding, expanded, theme.text_muted);
                let (_, value) = item
                    .label
                    .split_once(" · ")
                    .unwrap_or((caption, &item.label));
                self.board_field_text(spec, caption, value, trailing, theme);
            }
            Some(Action::WorkspacePicker) => {
                let expanded = state.agent_board.workspace_picker_return.is_some();
                let trailing =
                    self.board_picker_indicator(rect, padding, expanded, theme.text_muted);
                self.push_chrome_line(ChromeLineSpec {
                    max_w: (spec.max_w - trailing).max(1.),
                    ..spec
                });
            }
            Some(Action::Field(field, session)) => {
                if let Some(editor) = state
                    .agent_board
                    .editor
                    .as_ref()
                    .filter(|editor| editor.session == session)
                {
                    let selection = (state.agent_board.focused == item.action
                        && !state.agent_board.editor_submitting())
                    .then(|| editor.selection_endpoints(field));
                    if field.is_multiline() {
                        self.board_multiline_field(spec, field, editor, selection, theme);
                    } else {
                        let spec = self.board_field_value_spec(spec, field.label(), 0., theme);
                        let value = editor.value(field);
                        self.board_editable_line(spec, value, selection, 0..value.len(), theme);
                    }
                } else {
                    self.push_chrome_line(spec);
                }
            }
            Some(Action::TaskDetails(_)) => {
                let caption = item
                    .task_recipient(&state.agent_board)
                    .map(|recipient| format!("To {recipient}"));
                if let Some(caption) = caption.as_deref()
                    && let Some(mut label) = self.build_chrome_item(
                        ChromeLineSpec {
                            text: caption,
                            max_w: (rect.width * 0.36).min(150. * s).max(1.),
                            font_size_logical: 12.,
                            color: theme.text_muted,
                            ..spec
                        },
                        false,
                    )
                {
                    let width = label
                        .buffer
                        .layout_runs()
                        .next()
                        .map_or(0., |run| run.line_w);
                    label.left = rect.right() - padding - width;
                    self.push_chrome_line(ChromeLineSpec {
                        max_w: (label.left - spec.left - padding).max(1.),
                        ..spec
                    });
                    self.chrome_items.push(label);
                } else {
                    self.push_chrome_line(spec);
                }
            }
            None if item.appearance == Appearance::DisabledAttention => {
                self.push_chrome_button(spec)
            }
            Some(Action::Filter(_) | Action::SelectParticipant(..)) | None => {
                self.push_chrome_line(spec)
            }
            Some(_) => self.push_chrome_button(spec),
        }
    }

    fn board_editor_label(
        &mut self,
        spec: ChromeLineSpec<'_>,
        icon: WorkbenchIcon,
        centered: bool,
    ) {
        let scale = self.scale_factor;
        let size = BOARD_ACTION_ICON_SIZE * scale;
        let span = size + BOARD_ACTION_ICON_GAP * scale;
        let icon_top = spec.bounds.y + (spec.bounds.height - size) / 2.;
        if !centered && spec.max_w > span + 1. && size <= spec.bounds.height {
            self.workspace_glyph(icon, spec.left, icon_top, size, spec.color);
            self.push_chrome_line(ChromeLineSpec {
                left: spec.left + span,
                max_w: spec.max_w - span,
                ..spec
            });
            return;
        }
        let Some(mut item) = self.build_chrome_item(spec, centered) else {
            return;
        };
        let text_width = item
            .buffer
            .layout_runs()
            .next()
            .map_or(0., |run| run.line_w);
        if text_width > 0. && text_width + span <= spec.max_w && size <= spec.bounds.height {
            let left = item.left - if centered { span / 2. } else { 0. };
            self.workspace_glyph(icon, left, icon_top, size, spec.color);
            item.left = left + span;
        } else if centered && size <= spec.bounds.width && size <= spec.bounds.height {
            self.workspace_glyph(
                icon,
                spec.bounds.x + (spec.bounds.width - size) / 2.,
                icon_top,
                size,
                spec.color,
            );
            return;
        }
        self.chrome_items.push(item);
    }

    fn board_picker_indicator(
        &mut self,
        rect: super::Rect,
        padding: f32,
        expanded: bool,
        color: crate::theme::Rgba,
    ) -> f32 {
        let icon = if expanded {
            WorkbenchIcon::ChevronUp
        } else {
            WorkbenchIcon::ChevronDown
        };
        let size = (14. * self.scale_factor).min(rect.height);
        self.workspace_glyph(
            icon,
            rect.right() - padding - size,
            rect.y + (rect.height - size) / 2.,
            size,
            color,
        );
        size + padding
    }

    fn board_field_text(
        &mut self,
        spec: ChromeLineSpec<'_>,
        caption: &str,
        value: &str,
        trailing_space: f32,
        theme: &Theme,
    ) {
        let spec = self.board_field_value_spec(spec, caption, trailing_space, theme);
        if !value.is_empty() {
            self.push_chrome_line(ChromeLineSpec {
                text: value,
                ..spec
            });
        }
    }

    fn board_field_value_spec<'a>(
        &mut self,
        spec: ChromeLineSpec<'a>,
        caption: &str,
        trailing_space: f32,
        theme: &Theme,
    ) -> ChromeLineSpec<'a> {
        let scale = self.scale_factor;
        let caption_width = (190. * scale).min(spec.max_w * 0.50);
        self.push_chrome_line(ChromeLineSpec {
            text: caption,
            max_w: (caption_width - 12. * scale).max(1.),
            font_size_logical: 12.,
            color: theme.text_muted,
            ..spec
        });
        ChromeLineSpec {
            left: spec.left + caption_width,
            max_w: (spec.max_w - caption_width - trailing_space).max(1.),
            ..spec
        }
    }

    fn board_editable_line(
        &mut self,
        mut spec: ChromeLineSpec<'_>,
        value: &str,
        selection: Option<Range<usize>>,
        line: Range<usize>,
        theme: &Theme,
    ) {
        let Some(selection) = selection else {
            if !value.is_empty() {
                self.push_chrome_line(ChromeLineSpec {
                    text: value,
                    ..spec
                });
            }
            return;
        };
        let viewport = spec.max_w;
        let caret_width = self.scale_factor.max(1.);
        spec.bounds.x = spec.left;
        spec.bounds.width = viewport;
        let line_height = spec.line_height_logical * self.scale_factor;
        let Some(mut item) = self.build_chrome_text_with(
            spec,
            false,
            false,
            Family::SansSerif,
            |buffer, attrs, shaping| {
                buffer.set_ellipsize(Ellipsize::None);
                buffer.set_size(None, Some(line_height * 1.5));
                buffer.set_text(value, attrs, shaping, None);
            },
        ) else {
            return;
        };
        let offset = line.start;
        let line_end = offset + value.len();
        let caret = (offset..=line_end)
            .contains(&selection.end)
            .then(|| Cursor::new(0, selection.end - offset));
        let local = |index: usize| Cursor::new(0, index.clamp(offset, line_end) - offset);
        let start = local(selection.start.min(selection.end));
        let end = local(selection.start.max(selection.end));
        let top = spec.top.max(spec.bounds.y);
        let height = ((spec.top + line_height).min(spec.bounds.bottom()) - top).max(0.);
        let run = item.buffer.layout_runs().next();
        let caret_x = caret.map(|cursor| {
            run.as_ref()
                .and_then(|run| run.cursor_position(&cursor))
                .unwrap_or_default()
        });
        let shift = caret_x.map_or(0., |x| (x - (viewport - caret_width).max(0.)).max(0.));
        let mut highlight = |x: f32, width: f32| {
            let left = (x - shift).clamp(0., viewport);
            let right = (x + width - shift).clamp(0., viewport);
            if right > left {
                self.board_icon_quads.push(QuadInstance::from_xywh(
                    spec.left + left,
                    top,
                    right - left,
                    height,
                    theme.text_muted.with_alpha(0.24),
                ));
            }
        };
        if start != end
            && let Some(run) = run.as_ref()
        {
            for (x, width) in run.highlight(start, end) {
                highlight(x, width);
            }
        }
        if line_end < line.end
            && selection.start.min(selection.end) < line.end
            && selection.start.max(selection.end) > line_end
        {
            let x = run
                .as_ref()
                .and_then(|run| run.cursor_position(&Cursor::new(0, value.len())))
                .unwrap_or_default();
            highlight(x, 4. * caret_width);
        }
        if let Some(x) = caret_x {
            self.board_icon_quads.push(QuadInstance::from_xywh(
                spec.left + (x - shift).max(0.),
                top,
                caret_width.min(viewport),
                height,
                theme.text_primary,
            ));
        }
        item.left -= shift;
        self.chrome_items.push(item);
    }

    fn board_multiline_field(
        &mut self,
        spec: ChromeLineSpec<'_>,
        field: Field,
        editor: &Editor,
        selection: Option<Range<usize>>,
        theme: &Theme,
    ) {
        let value = editor.value(field);
        let caption = if field == Field::Artifacts {
            "Artifact references"
        } else {
            field.label()
        };
        if !value.contains(['\r', '\n']) {
            let spec = self.board_field_value_spec(spec, caption, 0., theme);
            self.board_editable_line(spec, value, selection, 0..value.len(), theme);
            return;
        }
        let lines: Vec<_> = argument_line_ranges(value).collect();
        let count = lines.len();
        let end = count
            .saturating_sub(editor.preview_lines_from_end(field))
            .max(1);
        let scale = self.scale_factor;
        let line_height = 14. * scale;
        let visible = ((spec.bounds.height / line_height).floor() as usize).clamp(1, 2);
        let caption = if count > visible {
            let short_label = if field == Field::Artifacts {
                "Artifacts"
            } else {
                caption
            };
            format!("{short_label} · {end}/{count}")
        } else {
            caption.into()
        };
        let spec = self.board_field_value_spec(spec, &caption, 0., theme);
        let first = end.saturating_sub(visible);
        let shown = &lines[first..end];
        let top =
            spec.bounds.y + ((spec.bounds.height - shown.len() as f32 * line_height) / 2.).max(0.);
        for (index, line) in shown.iter().enumerate() {
            self.board_editable_line(
                ChromeLineSpec {
                    top: top + index as f32 * line_height,
                    font_size_logical: 12.,
                    line_height_logical: 14.,
                    ..spec
                },
                value[line.clone()].trim_end_matches(['\r', '\n']),
                selection.clone(),
                line.clone(),
                theme,
            );
        }
    }

    fn board_icon_label(
        &mut self,
        spec: ChromeLineSpec<'_>,
        tab: Tab,
        theme: &Theme,
        compact: bool,
    ) {
        let scale = self.scale_factor;
        let (size, gap) = if compact {
            (10., 2.)
        } else {
            (TAB_ICON_SIZE, TAB_ICON_GAP)
        };
        let icon_size = size * scale;
        let icon_span = (size + gap) * scale;
        let icon_scale = icon_size / TAB_ICON_SIZE;
        // Shape without clipping to measure the full label before reserving icon space.
        let full_spec = ChromeLineSpec {
            max_w: spec.max_w.max(128. * scale),
            ..spec
        };
        let Some(mut item) = self.build_chrome_item(full_spec, true) else {
            return;
        };
        let label_width = item
            .buffer
            .layout_runs()
            .next()
            .map_or(0., |run| run.line_w);
        let show_label = label_width > 0. && label_width + icon_span <= spec.max_w;
        if icon_size > spec.bounds.height || icon_size > spec.bounds.width {
            return;
        }
        let content_width = if show_label {
            label_width + icon_span
        } else {
            icon_size
        };
        let icon_x = (spec.bounds.x + (spec.bounds.width - content_width) / 2.).round();
        let icon_y = (spec.bounds.y + (spec.bounds.height - icon_size) / 2.).round();
        self.board_icon_quads
            .extend(tab_icon(tab).iter().map(|&[x, y, width, height]| {
                QuadInstance::from_xywh(
                    icon_x + f32::from(x) * icon_scale,
                    icon_y + f32::from(y) * icon_scale,
                    f32::from(width) * icon_scale,
                    f32::from(height) * icon_scale,
                    theme.text_muted,
                )
            }));
        item.left = (icon_x + icon_span).round();
        if show_label {
            self.chrome_items.push(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Rect;

    #[test]
    fn a_selected_line_break_is_visible_even_without_selected_letters() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            300,
            180,
            1.,
            14.,
            None,
        );
        let theme = Theme::dark();
        renderer.board_editable_line(
            ChromeLineSpec {
                text: "",
                left: 20.,
                top: 20.,
                max_w: 200.,
                bounds: Rect::new(20., 20., 200., 20.),
                font_size_logical: 13.,
                line_height_logical: 17.,
                color: theme.text_primary,
                bold: false,
            },
            "one",
            Some(3..4),
            0..4,
            &theme,
        );
        assert_eq!(renderer.board_icon_quads.len(), 1);
        assert!(renderer.board_icon_quads[0].rect[2] > 0.);
    }

    #[test]
    fn agent_board_draft_values_align_with_the_recipient_picker() {
        use crate::agent_board::EditorKind;
        use daedalus_proto::agent_bus::Board;

        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            500,
            300,
            1.,
            14.,
            None,
        );
        let theme = Theme::dark();
        let mut state = AppState::new();
        let mut draft = Editor::new(EditorKind::Dispatch, &Board::default());
        draft.set_value(
            Field::Goal,
            "Verify workspace checks\nCollect logs\nPost the report".into(),
        );
        draft.scroll_lines(Field::Goal, true);
        draft.set_value(Field::DoneWhen, "The release checks pass".into());
        draft.set_value(Field::Artifacts, "report.txt\nnotes.md".into());
        let session = draft.session;
        state.agent_board.editor = Some(draft);
        for width in [1100., 430.] {
            renderer.chrome_items.clear();
            for (index, (label, action, appearance)) in [
                (
                    "Recipient · worker",
                    Action::ParticipantPicker(Field::To, session),
                    Appearance::Button,
                ),
                (
                    "Goal · Verify workspace checks",
                    Action::Field(Field::Goal, session),
                    Appearance::Input,
                ),
                (
                    "Done when · The release checks pass",
                    Action::Field(Field::DoneWhen, session),
                    Appearance::Input,
                ),
                (
                    "Artifact references, one per line · report.txt",
                    Action::Field(Field::Artifacts, session),
                    Appearance::Input,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                renderer.board_label(
                    &Item {
                        clip: None,
                        rect: Rect::new(8., index as f32 * 32., width, 29.),
                        label: label.into(),
                        description: None,
                        appearance,
                        action: Some(action),
                    },
                    &state,
                    &theme,
                    500.,
                );
            }
            let text = |value| {
                renderer
                    .chrome_items
                    .iter()
                    .find(|item| item.buffer.lines[0].text() == value)
                    .unwrap_or_else(|| panic!("missing separate draft text for {value}"))
            };
            let recipient = text("worker");
            let goal = text("Verify workspace checks");
            let done = text("The release checks pass");
            assert_eq!(recipient.left, goal.left);
            assert_eq!(recipient.left, done.left);
            assert_eq!(goal.left, text("Collect logs").left);
            assert!(goal.top < text("Collect logs").top);
            assert_eq!(recipient.left, text("report.txt").left);
            assert_eq!(recipient.left, text("notes.md").left);
            assert_eq!(
                text("Artifact references").default_color,
                theme.text_muted.to_glyphon_color()
            );
            assert_eq!(
                text("Goal · 2/3").default_color,
                theme.text_muted.to_glyphon_color()
            );
            assert_eq!(goal.default_color, theme.text_primary.to_glyphon_color());
        }
    }

    #[test]
    fn report_buttons_keep_their_icons_when_the_labels_do_not_fit() {
        use daedalus_proto::agent_bus::Board;

        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            500,
            300,
            1.,
            14.,
            None,
        );
        let theme = Theme::dark();
        let mut state = AppState::new();
        state.agent_board.editor = Some(Editor::new(
            EditorKind::Finish {
                name: "worker".into(),
                task: uuid::Uuid::new_v4(),
            },
            &Board::default(),
        ));
        let mut label = |width, text: &str, action, appearance| {
            renderer.board_label(
                &Item {
                    clip: None,
                    rect: Rect::new(8., 0., width, 29.),
                    label: text.into(),
                    description: None,
                    appearance,
                    action,
                },
                &state,
                &theme,
                500.,
            );
        };
        label(160., "Report result", None, Appearance::EditorTitle);
        label(160., "Back", Some(Action::CancelEdit), Appearance::Button);
        label(
            172.,
            "Save task outcome",
            Some(Action::Submit),
            Appearance::Primary,
        );
        label(
            50.,
            "Save task outcome",
            Some(Action::Submit),
            Appearance::Primary,
        );
        assert_eq!(
            renderer
                .toolbar_glyphs
                .iter()
                .map(|glyph| glyph.id)
                .collect::<Vec<_>>(),
            [
                WorkbenchIcon::Output as u16,
                WorkbenchIcon::ChevronLeft as u16,
                WorkbenchIcon::Save as u16,
                WorkbenchIcon::Save as u16,
            ]
        );
        assert_eq!(renderer.chrome_items.len(), 3);
    }

    #[test]
    fn new_goal_keeps_the_create_caption_beside_its_icon() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            480,
            960,
            1.5,
            14.,
            None,
        );
        let mut state = AppState::new();
        state.agent_board.editor = Some(Editor::new(
            EditorKind::NewGoal,
            &daedalus_proto::agent_bus::Board::default(),
        ));
        for (caption, action, appearance) in [
            ("New goal", None, Appearance::EditorTitle),
            ("Back", Some(Action::CancelEdit), Appearance::Button),
            ("Create goal", Some(Action::Submit), Appearance::Primary),
        ] {
            renderer.board_label(
                &Item {
                    clip: None,
                    rect: Rect::new(0., 0., 112. * 1.5, 29. * 1.5),
                    label: caption.into(),
                    description: None,
                    appearance,
                    action,
                },
                &state,
                &Theme::dark(),
                480.,
            );
        }
        assert_eq!(renderer.chrome_items.len(), 3);
        assert_eq!(
            renderer.chrome_items[2].buffer.lines[0].text(),
            "Create goal"
        );
        assert_eq!(
            renderer
                .toolbar_glyphs
                .iter()
                .map(|glyph| glyph.id)
                .collect::<Vec<_>>(),
            [
                WorkbenchIcon::Add as u16,
                WorkbenchIcon::ChevronLeft as u16,
                WorkbenchIcon::Add as u16
            ]
        );
    }

    #[test]
    fn compact_board_keeps_the_shared_icons_and_primary_labels() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            564,
            720,
            1.5,
            14.,
            None,
        );
        let theme = Theme::dark();
        let state = AppState::new();
        for (width, label, action, appearance) in [
            (44., "Refresh board", Action::CheckBoard, Appearance::Button),
            (112., "Back", Action::CloseDetails, Appearance::Button),
            (
                142.,
                "Approve task",
                Action::Approve(uuid::Uuid::nil()),
                Appearance::Approval,
            ),
            (
                142.,
                "Reject task",
                Action::Reject(uuid::Uuid::nil()),
                Appearance::Button,
            ),
            (
                288.,
                "Report result",
                Action::Edit(EditorKind::Finish {
                    name: "reviewer".into(),
                    task: uuid::Uuid::nil(),
                }),
                Appearance::Primary,
            ),
            (
                288.,
                "Cancel task",
                Action::ConfirmCancel {
                    task: uuid::Uuid::nil(),
                    redispatch: false,
                },
                Appearance::Button,
            ),
            (
                288.,
                "Cancel and redispatch",
                Action::ConfirmCancel {
                    task: uuid::Uuid::nil(),
                    redispatch: true,
                },
                Appearance::Button,
            ),
            (
                288.,
                "Confirm cancellation",
                Action::CancelTask {
                    task: uuid::Uuid::nil(),
                    redispatch: true,
                },
                Appearance::Primary,
            ),
            (
                200.,
                "Create follow-up",
                Action::FollowUp(1),
                Appearance::Button,
            ),
            (
                140.,
                "Blocked · reviewer-with-a-long-name",
                Action::ResultDetails(1),
                Appearance::Button,
            ),
            (
                130.,
                "Propose task",
                Action::Edit(EditorKind::Dispatch),
                Appearance::Primary,
            ),
            (
                130.,
                "New goal",
                Action::Plan(PlanAction::NewGoal),
                Appearance::Primary,
            ),
            (
                172.,
                "Register participant",
                Action::Edit(EditorKind::Join(daedalus_proto::PaneId::new())),
                Appearance::Button,
            ),
            (
                136.,
                "Require approval",
                Action::Mode(daedalus_proto::agent_bus::ApprovalMode::RequireApproval),
                Appearance::Selected,
            ),
            (
                160.,
                "Save approval mode",
                Action::SaveMode,
                Appearance::Button,
            ),
        ] {
            renderer.board_label(
                &Item {
                    clip: None,
                    rect: Rect::new(0., 0., width * 1.5, 29. * 1.5),
                    label: label.into(),
                    description: None,
                    appearance,
                    action: Some(action),
                },
                &state,
                &theme,
                564.,
            );
        }
        assert_eq!(
            renderer
                .toolbar_glyphs
                .iter()
                .map(|glyph| glyph.id)
                .collect::<Vec<_>>(),
            [
                WorkbenchIcon::Refresh as u16,
                WorkbenchIcon::ChevronLeft as u16,
                WorkbenchIcon::Check as u16,
                WorkbenchIcon::Close as u16,
                WorkbenchIcon::Output as u16,
                WorkbenchIcon::Close as u16,
                WorkbenchIcon::Forward as u16,
                WorkbenchIcon::Close as u16,
                WorkbenchIcon::Forward as u16,
                WorkbenchIcon::ChevronRight as u16,
                WorkbenchIcon::Forward as u16,
                WorkbenchIcon::Add as u16,
                WorkbenchIcon::Add as u16,
                WorkbenchIcon::Check as u16,
                WorkbenchIcon::Save as u16,
            ]
        );
        let outcome_icon = &renderer.toolbar_glyphs[9];
        assert!((outcome_icon.left - BOARD_TEXT_INSET * 1.5).abs() <= 0.5);
        assert!((outcome_icon.top + outcome_icon.height / 2. - 29. * 1.5 / 2.).abs() <= 0.5);
        let labels: Vec<_> = renderer
            .chrome_items
            .iter()
            .map(|item| item.buffer.layout_runs().next().unwrap().text)
            .collect();
        assert_eq!(
            labels,
            [
                "Back",
                "Approve task",
                "Reject task",
                "Report result",
                "Cancel task",
                "Cancel and redispatch",
                "Confirm cancellation",
                "Create follow-up",
                "Blocked · reviewer-with-a-long-name",
                "Propose task",
                "New goal",
                "Register participant",
                "Require approval",
                "Save approval mode"
            ]
        );
    }

    #[test]
    fn phone_width_participant_actions_keep_the_orchestrator_caption_and_icon() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let scale = 1.5;
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            480,
            960,
            scale,
            14.,
            None,
        );
        let mut state = AppState::new();
        state.agent_board.tab = Tab::Participants;
        let control = Item {
            clip: None,
            rect: Rect::new(0., 0., 142. * scale, 29. * scale),
            label: "Set orchestrator".into(),
            description: None,
            appearance: Appearance::Button,
            action: Some(Action::Lead("reviewer".into())),
        };
        renderer.board_label(&control, &state, &Theme::dark(), 480.);
        let item = renderer
            .chrome_items
            .first()
            .expect("visible orchestrator caption");
        let run = item.buffer.layout_runs().next().unwrap();
        let last = run.glyphs.last().unwrap();
        assert_eq!(last.end, control.label.len());
        assert_ne!(last.start, last.end, "the caption must not be ellipsized");
        let glyph = renderer
            .toolbar_glyphs
            .first()
            .expect("visible orchestrator icon");
        assert_eq!(glyph.id, WorkbenchIcon::Check as u16);
        assert!(glyph.left + glyph.width < item.left);
        assert!((item.left + run.line_w) <= control.rect.right());
    }

    #[test]
    fn compact_board_renders_the_complete_orchestrator_context() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            320,
            100,
            1.,
            14.,
            None,
        );
        let theme = Theme::dark();
        let state = AppState::new();
        let context = Item {
            clip: None,
            rect: Rect::new(0., 0., 172., 88.),
            label: "Orchestrator · release-coordination-lead · Online".into(),
            description: None,
            appearance: Appearance::Context,
            action: None,
        };
        renderer.board_label(&context, &state, &theme, 320.);
        let text = &renderer.chrome_items[0];
        let lines: Vec<_> = text.buffer.layout_runs().collect();
        assert!(lines.len() > 1);
        assert_eq!(
            lines.last().unwrap().glyphs.last().unwrap().end,
            context.label.len()
        );
        assert!(
            lines
                .iter()
                .all(|line| line.line_w <= context.rect.width - BOARD_TEXT_INSET)
        );
    }

    #[test]
    fn participant_explanation_wraps_at_word_boundaries() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            320,
            100,
            1.,
            14.,
            None,
        );
        let theme = Theme::dark();
        let state = AppState::new();
        let explanation = Item {
            clip: None,
            rect: Rect::new(0., 0., 300., 40.),
            label: "Finish or cancel this participant’s assignments before removing them.".into(),
            description: None,
            appearance: Appearance::Explanation,
            action: None,
        };
        renderer.board_label(&explanation, &state, &theme, 320.);
        let lines: Vec<_> = renderer.chrome_items[0].buffer.layout_runs().collect();
        assert_eq!(lines.len(), 2);
        let end = lines[0].glyphs.last().unwrap().end;
        assert!(
            explanation.label[..end].ends_with(char::is_whitespace)
                || explanation.label[end..].starts_with(char::is_whitespace)
        );
        assert_eq!(lines[1].glyphs.last().unwrap().end, explanation.label.len());
    }

    #[test]
    fn compact_board_status_reserves_only_the_width_the_policy_needs() {
        use daedalus_proto::agent_bus::ApprovalMode;

        let (device, queue) = wgpu::Device::noop(&Default::default());
        let theme = Theme::dark();
        let mut state = AppState::new();
        state.agent_board.supported = true;
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            320,
            640,
            1.,
            14.,
            None,
        );
        for (scale, mode, policy, orchestrator) in [
            (1., ApprovalMode::RequireApproval, "Require approval", None),
            (1.25, ApprovalMode::AutoStart, "Direct dispatch", None),
            (
                1.,
                ApprovalMode::RequireApproval,
                "Require approval",
                Some("an orchestrator with a long display name"),
            ),
            (
                1.5,
                ApprovalMode::RequireApproval,
                "Require approval",
                Some("release-coordination-lead"),
            ),
        ] {
            state.agent_board.snapshot = Some(daedalus_proto::agent_bus::Board {
                mode,
                orchestrator: orchestrator.map(str::to_owned),
                ..Default::default()
            });
            let (width, height) = (320. * scale, 640. * scale);
            renderer.resize(&queue, width as u32, height as u32, scale);
            renderer.chrome_items.clear();
            let layout =
                crate::agent_board::layout(&state, Rect::new(0., 0., width, height), scale);
            let lead = layout
                .items
                .iter()
                .find(|item| item.appearance == Appearance::Context)
                .unwrap();
            let policy = layout
                .items
                .iter()
                .find(|item| item.label == policy)
                .unwrap();
            renderer.board_label(lead, &state, &theme, width);
            renderer.board_label(policy, &state, &theme, width);
            let runs: Vec<_> = renderer.chrome_items[0].buffer.layout_runs().collect();
            if orchestrator.is_some() {
                assert!(runs.len() > 1, "a long orchestrator label can wrap");
            } else {
                assert_eq!(
                    runs.len(),
                    1,
                    "the empty orchestrator status fits on one line"
                );
                assert!(lead.rect.height <= crate::layout::BUTTON_HEIGHT * scale);
            }
            assert_eq!(
                runs.last().unwrap().glyphs.last().unwrap().end,
                lead.label.len()
            );
            assert!(lead.rect.right() <= policy.rect.x);
            assert_eq!(lead.rect.y, policy.rect.y);
            assert!((policy.rect.right() - (width - 8. * scale)).abs() < 0.01);
            let policy = &renderer.chrome_items[1];
            let run = policy.buffer.layout_runs().next().unwrap();
            assert_eq!(
                run.glyphs.last().unwrap().end,
                policy.buffer.lines[0].text().len()
            );
        }
    }

    #[test]
    fn agent_board_setup_keeps_a_labeled_button_below_the_phone_width_guidance() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let theme = Theme::dark();
        let mut state = AppState::new();
        state.agent_board.supported = true;
        state.agent_board.snapshot = Some(Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            320,
            640,
            1.,
            14.,
            None,
        );
        let layout = crate::agent_board::layout(&state, Rect::new(0., 0., 320., 640.), 1.);
        let guidance = layout
            .items
            .iter()
            .find(|item| item.label.starts_with("Open an Agent terminal,"))
            .unwrap();
        let button = layout
            .items
            .iter()
            .find(|item| item.action == Some(Action::GoToParticipants))
            .unwrap();
        renderer.board_label(button, &state, &theme, 320.);
        assert_eq!(
            renderer
                .chrome_items
                .first()
                .map(|item| item.buffer.lines[0].text()),
            Some("Go to Participants")
        );
        assert_eq!(button.rect.height, crate::layout::BUTTON_HEIGHT);
        assert!(guidance.rect.bottom() <= button.rect.y);
        assert_eq!(guidance.rect.x + BOARD_TEXT_INSET, button.rect.x);

        state.agent_board.tab = Tab::Participants;
        let empty = crate::agent_board::layout(&state, Rect::new(0., 0., 320., 640.), 1.);
        assert!(
            empty
                .items
                .iter()
                .any(|item| item.label == "Start an Agent terminal to register a participant.")
        );
        assert!(
            empty
                .items
                .iter()
                .all(|item| item.label != "Register participant")
        );
    }

    #[test]
    fn agent_board_keeps_all_four_tab_labels_visible_at_phone_width() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let theme = Theme::dark();
        let mut state = AppState::new();
        state.agent_board.supported = true;
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            460,
            640,
            1.,
            14.,
            None,
        );
        for (logical_width, scale) in [(320., 1.), (320., 1.25), (460., 1.), (461., 1.)] {
            let width = logical_width * scale;
            let height = 640. * scale;
            renderer.resize(&queue, width as u32, height as u32, scale);
            let layout =
                crate::agent_board::layout(&state, Rect::new(0., 0., width, height), scale);
            let tabs: Vec<_> = layout
                .items
                .iter()
                .filter(|item| matches!(item.action, Some(Action::Tab(_))))
                .collect();
            assert_eq!(tabs.len(), 4);
            assert!((tabs[0].rect.x - 8. * scale).abs() < 0.01);
            assert!((tabs[3].rect.right() - (width - 8. * scale)).abs() < 0.01);
            assert!(
                tabs.windows(2).all(|pair| {
                    (pair[1].rect.x - pair[0].rect.right() - 4. * scale).abs() < 0.01
                })
            );
            renderer.chrome_items.clear();
            renderer.board_icon_quads.clear();
            for tab in tabs {
                renderer.board_label(tab, &state, &theme, width);
            }
            let visible: Vec<_> = renderer
                .chrome_items
                .iter()
                .map(|item| item.buffer.lines[0].text())
                .collect();
            assert_eq!(
                visible,
                ["Tasks", "Participants", "Inbox", "Activity"],
                "{logical_width}px at {scale} scale"
            );
        }
    }

    #[test]
    fn agent_board_tab_keeps_its_centered_icon_when_the_label_does_not_fit() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            500,
            100,
            1.,
            14.,
            None,
        );
        let theme = Theme::dark();
        let state = AppState::new();
        let mut tab = Item {
            clip: None,
            rect: Rect::new(0., 0., 200., 29.),
            label: "Participants".into(),
            description: None,
            appearance: Appearance::Selected,
            action: Some(Action::Tab(Tab::Participants)),
        };

        renderer.board_label(&tab, &state, &theme, 500.);
        let label = &renderer.chrome_items[0];
        let width = label.buffer.layout_runs().next().unwrap().line_w;
        assert_eq!(label.default_color, theme.border_focused.to_glyphon_color());
        assert_eq!(renderer.board_icon_quads.len(), 6);
        for quad in &renderer.board_icon_quads {
            assert_eq!(quad.color, theme.text_muted.to_array());
        }
        let [first_x, _, first_width, first_height] = renderer.board_icon_quads[0].rect;
        assert_eq!((first_width, first_height), (3., 3.));
        let icon_left = first_x - 3.;
        assert!(((icon_left + label.left + width) / 2. - tab.rect.width / 2.).abs() <= 1.);

        for (tab_width, board_width, icon_size) in
            [((width + 12.).ceil(), 500., 12.), (64., 320., 10.)]
        {
            renderer.board_icon_quads.clear();
            tab.rect.width = tab_width;
            renderer.board_label(&tab, &state, &theme, board_width);
            assert_eq!(renderer.chrome_items.len(), 1);
            assert_eq!(renderer.board_icon_quads.len(), 6);
            let [first_x, _, first_width, _] = renderer.board_icon_quads[0].rect;
            assert_eq!(first_width, icon_size / 4.);
            let icon_left = first_x - first_width;
            assert!((icon_left + icon_size / 2. - tab_width / 2.).abs() <= 1.);
        }
    }
}
