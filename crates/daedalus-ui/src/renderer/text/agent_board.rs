use super::{AppState, ChromeLineSpec, ChromeText, Rect, TextRenderer, Theme, WorkspaceLayout};
use crate::agent_board::{
    Action, Appearance, BOARD_CONTEXT_FONT_SIZE, BOARD_CONTEXT_LINE_HEIGHT,
    BOARD_CONTEXT_POLICY_FONT_SIZE, BOARD_CONTEXT_POLICY_LINE_HEIGHT, BOARD_EXPLANATION_FONT_SIZE,
    BOARD_EXPLANATION_LINE_HEIGHT, BOARD_META_EVENT_PAD, BOARD_META_LINE_HEIGHT, BOARD_META_SIZE,
    BOARD_RESULT_LINE_HEIGHT, BOARD_RESULT_SIZE, BOARD_TEXT_INSET, ComposeBox, Editor, EditorKind,
    Field, Item, MESSAGE_BODY_LINE_HEIGHT, MESSAGE_BODY_SIZE, PlanAction, TeamAction,
};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::renderer::{BOARD_ACTION_ICON_GAP, BOARD_ACTION_ICON_SIZE, tone_color};
use crate::text_edit::argument_line_ranges;
use crate::theme::Rgba;
use daedalus_proto::agent_bus::{Outcome, Request};
use std::ops::Range;

/// Below this board width the context line packs tighter.
const COMPACT_HEADER_WIDTH: f32 = 630.;
/// Below this board width the header actions keep a narrower inset.
const COMPACT_ACTION_WIDTH: f32 = 400.;

fn editor_icons(kind: &EditorKind) -> Option<(WorkbenchIcon, WorkbenchIcon)> {
    use WorkbenchIcon::{Add, Forward, Output, Refresh, Save};
    match kind {
        EditorKind::Dispatch => Some((Forward, Forward)),
        EditorKind::Finish { .. } => Some((Output, Save)),
        EditorKind::Join(_) | EditorKind::NewGoal => Some((Add, Add)),
        EditorKind::Reconnect(_) | EditorKind::Rebind { .. } => Some((Refresh, Refresh)),
        _ => None,
    }
}

struct LabelStyle {
    font: f32,
    fg: Rgba,
    bold: bool,
    line: f32,
}

fn label_style(item: &Item, theme: &Theme, s: f32) -> LabelStyle {
    let (font, fg, bold) = match item.appearance {
        Appearance::Title => (18., theme.text_primary, true),
        Appearance::EditorTitle => (16., theme.text_primary, true),
        Appearance::Section | Appearance::AttentionTitle => (14., theme.text_primary, false),
        Appearance::Context => (BOARD_CONTEXT_FONT_SIZE, theme.text_primary, false),
        Appearance::ColumnHeading => (13., theme.text_primary, true),
        Appearance::LastLine => (12., theme.text_muted, false),
        Appearance::DrawerTitle => (16., theme.text_primary, true),
        Appearance::Mono => (12., theme.text_primary, false),
        Appearance::TableHeading => (12., theme.text_muted, true),
        Appearance::StatePill(tone) => (11., tone_color(theme, tone), false),
        Appearance::Pill => (11., theme.text_muted, false),
        Appearance::ClientMark(_) => (11., theme.bg_window, true),
        Appearance::ContextPolicy => (BOARD_CONTEXT_POLICY_FONT_SIZE, theme.text_muted, false),
        Appearance::AttentionReason
        | Appearance::Explanation
        | Appearance::SectionStatus { failed: false } => {
            (BOARD_EXPLANATION_FONT_SIZE, theme.text_muted, false)
        }
        Appearance::BoardFeedback { failed: false } => {
            (BOARD_EXPLANATION_FONT_SIZE, theme.text_primary, false)
        }
        Appearance::SectionStatus { failed: true } | Appearance::BoardFeedback { failed: true } => {
            (BOARD_EXPLANATION_FONT_SIZE, theme.status_err, false)
        }
        Appearance::DisabledRemove(_)
        | Appearance::DisabledAttention
        | Appearance::DisabledPicker => (13., theme.text_primary.with_alpha(0.64), false),
        Appearance::BoardMeta
        | Appearance::BoardMetaWrapped { .. }
        | Appearance::BriefLine
        | Appearance::MessageMeta
        | Appearance::FoldLine => (BOARD_META_SIZE, theme.text_muted, false),
        Appearance::ResultBody => (BOARD_RESULT_SIZE, theme.text_primary, false),
        Appearance::MessageBody => (MESSAGE_BODY_SIZE, theme.text_primary, false),
        Appearance::Button if item.refresh_icon_only(s) => (13., theme.text_muted, false),
        Appearance::Muted | Appearance::EditorFeedback => (12., theme.text_muted, false),
        Appearance::Primary | Appearance::Selected | Appearance::Task { selected: true } => {
            (13., theme.border_focused, false)
        }
        Appearance::PendingChoice => (13., theme.branch_accent.unwrap_or(theme.text_muted), false),
        Appearance::Danger => (13., theme.status_err, false),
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
        Appearance::MessageBody => MESSAGE_BODY_LINE_HEIGHT,
        Appearance::BoardMeta
        | Appearance::BoardMetaWrapped { .. }
        | Appearance::BriefLine
        | Appearance::MessageMeta
        | Appearance::FoldLine => BOARD_META_LINE_HEIGHT,
        Appearance::Context | Appearance::AttentionTitle => BOARD_CONTEXT_LINE_HEIGHT,
        Appearance::LastLine | Appearance::Mono => BOARD_META_LINE_HEIGHT,
        Appearance::ContextPolicy => BOARD_CONTEXT_POLICY_LINE_HEIGHT,
        Appearance::AttentionReason
        | Appearance::Explanation
        | Appearance::SectionStatus { .. }
        | Appearance::BoardFeedback { .. } => BOARD_EXPLANATION_LINE_HEIGHT,
        _ => font * 1.35,
    };
    LabelStyle {
        font,
        fg,
        bold,
        line,
    }
}

fn label_padding(
    item: &Item,
    state: &AppState,
    s: f32,
    board_width: f32,
    context_policy: bool,
) -> f32 {
    let compact_header_action = board_width <= COMPACT_ACTION_WIDTH * s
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
    let participant_action = state.agent_board.editor.is_none()
        && (matches!(item.appearance, Appearance::DisabledRemove(_))
            || matches!(
                item.action,
                Some(
                    Action::Lead(_)
                        | Action::SetNudges { .. }
                        | Action::Focus(_)
                        | Action::Edit(EditorKind::Reconnect(_))
                        | Action::ConfirmLeave(_)
                        | Action::Request(Request::Leave { .. })
                )
            ));
    (if context_policy || item.appearance.is_bare_text() {
        0.
    } else if compact_header_action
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
    }) * s
}

/// The narrowest caption column of a board field, wide enough for "Permissions", so the
/// fields of a form keep their values in line.
const FIELD_CAPTION_SPAN: f32 = 104.;

fn action_icon(item: &Item) -> Option<(WorkbenchIcon, bool)> {
    let icon = match item.action {
        Some(Action::Lead(_)) => (WorkbenchIcon::Check, true),
        Some(Action::Approve(_)) => (WorkbenchIcon::Check, false),
        Some(Action::ConfirmCancel {
            redispatch: true, ..
        }) => (WorkbenchIcon::Forward, true),
        Some(Action::Reject(_) | Action::ConfirmCancel { .. } | Action::CancelTask { .. }) => {
            (WorkbenchIcon::Close, true)
        }
        Some(Action::Edit(EditorKind::Finish { .. })) => (WorkbenchIcon::Output, true),
        Some(Action::CloseDetails | Action::Plan(PlanAction::Close)) => {
            (WorkbenchIcon::ChevronLeft, true)
        }
        Some(Action::Focus(_)) => (WorkbenchIcon::Launch, true),
        Some(Action::CheckBoard | Action::Request(Request::List)) => (WorkbenchIcon::Refresh, true),
        Some(
            Action::FollowUp(_)
            | Action::Edit(EditorKind::Dispatch)
            | Action::SendConversation
            | Action::SendThread,
        ) => (WorkbenchIcon::Forward, true),
        Some(Action::Edit(EditorKind::Join(_)) | Action::Plan(PlanAction::NewGoal)) => {
            (WorkbenchIcon::Add, true)
        }
        Some(Action::OpenDrawer(crate::agent_board::Drawer::Agent(_))) => {
            (WorkbenchIcon::ChevronRight, true)
        }
        Some(Action::ResultDetails(_)) => (WorkbenchIcon::ChevronRight, false),
        Some(Action::Mode(daedalus_proto::agent_bus::ApprovalMode::RequireApproval)) => {
            (WorkbenchIcon::Check, true)
        }
        Some(Action::Mode(daedalus_proto::agent_bus::ApprovalMode::AutoStart)) => {
            (WorkbenchIcon::Forward, true)
        }
        Some(Action::SaveMode) => (WorkbenchIcon::Save, true),
        Some(Action::Toggle) => (WorkbenchIcon::ChevronLeft, true),
        Some(Action::RefreshActivity) => (WorkbenchIcon::Refresh, true),
        _ => return None,
    };
    Some(icon)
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
        if matches!(
            item.appearance,
            Appearance::Card
                | Appearance::AttentionSurface
                | Appearance::AgentCard { .. }
                | Appearance::ResultCard { .. }
                | Appearance::ColumnBreak
                | Appearance::LabelSized
                | Appearance::Popover
        ) {
            return;
        }
        let s = self.scale_factor;
        let rect = item.rect;
        let compact_context =
            item.appearance == Appearance::Context && board_width <= COMPACT_HEADER_WIDTH * s;
        let context_policy = item.appearance == Appearance::ContextPolicy;
        let LabelStyle {
            font,
            fg,
            bold,
            line,
        } = label_style(item, theme, s);
        // An editor's failure reads in the error colour; its progress stays muted.
        let fg = if item.appearance == Appearance::EditorFeedback
            && state
                .agent_board
                .editor_feedback()
                .is_some_and(|(_, failed)| failed)
        {
            theme.status_err
        } else {
            fg
        };
        let padding = label_padding(item, state, s, board_width, context_policy);
        let trailing_padding = if compact_context { 0. } else { padding };
        let spec = ChromeLineSpec {
            text: &item.label,
            left: rect.x + padding,
            top: match item.appearance {
                // A wrapped event's lines sit at the top of their row, under the room its first
                // line keeps above.
                Appearance::BoardMetaWrapped { first, .. } => {
                    rect.y + if first { BOARD_META_EVENT_PAD * s } else { 0. }
                }
                _ => rect.y + ((rect.height - line * s) / 2.).max(0.),
            },
            max_w: (rect.width - padding - trailing_padding).max(1.),
            bounds: rect,
            font_size_logical: font,
            line_height_logical: line,
            color: fg,
            bold,
        };
        if self.emit_appearance_label(item, state, theme, spec, rect, padding) {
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
            Some(Action::Edit(EditorKind::Reconnect(_))) => {
                self.board_editor_label(
                    ChromeLineSpec {
                        text: daedalus_proto::board_copy::RECONNECT,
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
                    ChromeText::WRAP_TRIMMED,
                );
                self.chrome_items.extend(text);
            }
            // A section heading too long for its column wraps onto a second line.
            None if item.appearance == Appearance::Section && rect.height >= 2. * line * s => {
                if let Some(mut item) = self.build_chrome_text(spec, ChromeText::WRAP) {
                    let rows = item.buffer.layout_runs().count();
                    item.top = rect.y + ((rect.height - rows as f32 * line * s) / 2.).max(0.);
                    self.chrome_items.push(item);
                }
            }
            None if compact_context || context_policy => {
                if let Some(mut item) = self.build_chrome_text(spec, ChromeText::WRAP) {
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
                    | Appearance::FoldLine
            ) =>
            {
                let spec = ChromeLineSpec {
                    top: rect.y + 3. * s,
                    ..spec
                };
                let text = self.build_chrome_text(spec, ChromeText::WRAP);
                self.chrome_items.extend(text);
            }
            None if item.appearance == Appearance::MessageBody => {
                if let Some(item) = self.build_chrome_text_in_family(
                    spec,
                    ChromeText::START,
                    glyphon::Family::Monospace,
                ) {
                    self.chrome_items.push(item);
                }
            }
            None if item.appearance == Appearance::DisabledPicker => {
                let (_, value) = item
                    .label
                    .split_once(" · ")
                    .unwrap_or(("Lead", &item.label));
                let trailing = self.board_picker_indicator(rect, padding, false, fg);
                self.board_field_text(spec, "Lead", value, trailing, false, theme);
            }
            Some(
                Action::ConversationAgentPicker
                | Action::ParticipantPicker(..)
                | Action::Plan(PlanAction::GoalLeadPicker(_))
                | Action::Team(TeamAction::Picker(_)),
            ) => {
                self.board_picker_field_label(item, state, theme, spec, rect, padding);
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
                        let spec =
                            self.board_field_value_spec(spec, field.label(), 0., false, theme);
                        let value = editor.value(field);
                        self.board_editable_line(spec, value, selection, 0..value.len(), theme);
                    }
                } else {
                    self.push_chrome_line(spec);
                }
            }
            Some(Action::ComposeField) => {
                self.board_compose_field(state, theme, spec, ComposeBox::Conversation)
            }
            Some(Action::ThreadField) => {
                self.board_compose_field(state, theme, spec, ComposeBox::Thread)
            }
            Some(Action::Team(TeamAction::Field(field))) => {
                self.board_compose_field(state, theme, spec, ComposeBox::Team(field))
            }
            Some(Action::AgentRequest(crate::agent_board::RequestAction::ReasonField)) => {
                self.board_compose_field(state, theme, spec, ComposeBox::Decline)
            }
            Some(Action::TaskDetails(_)) => {
                self.board_task_details_label(item, state, theme, spec, rect, padding);
            }
            None if item.appearance == Appearance::DisabledAttention => {
                self.push_chrome_button(spec)
            }
            Some(Action::FilterWork(_) | Action::SelectParticipant(..)) | None => {
                self.push_chrome_line(spec)
            }
            Some(_) => {
                if let Some((icon, centered)) = action_icon(item) {
                    self.board_editor_label(spec, icon, centered);
                } else {
                    self.push_chrome_button(spec);
                }
            }
        }
    }

    fn board_picker_field_label(
        &mut self,
        item: &Item,
        state: &AppState,
        theme: &Theme,
        spec: ChromeLineSpec<'_>,
        rect: Rect,
        padding: f32,
    ) {
        let (caption, expanded) = match item.action {
            Some(Action::ParticipantPicker(field, _)) => (
                field.picker_label(),
                state
                    .agent_board
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.open_participant_picker == Some(field)),
            ),
            Some(Action::Plan(PlanAction::GoalLeadPicker(_))) => (
                "Lead",
                state
                    .agent_board
                    .editor
                    .as_ref()
                    .is_some_and(|editor| editor.plan_lead_open),
            ),
            Some(Action::ConversationAgentPicker) => (
                daedalus_proto::board_copy::AGENT_PICKER,
                state.agent_board.agent_picker_open,
            ),
            Some(Action::Team(TeamAction::Picker(which))) => (
                item.label
                    .split_once(" · ")
                    .map_or("", |(caption, _)| caption),
                state
                    .agent_board
                    .team_draft
                    .as_ref()
                    .is_some_and(|draft| draft.picker == Some(which)),
            ),
            _ => ("", false),
        };
        let trailing = self.board_picker_indicator(rect, padding, expanded, theme.text_muted);
        let (_, value) = item
            .label
            .split_once(" · ")
            .unwrap_or((caption, &item.label));
        // The Start dialog's fields size their captions to the words, so its narrow pickers
        // keep room for their values.
        let fit = matches!(item.action, Some(Action::Team(_)));
        self.board_field_text(spec, caption, value, trailing, fit, theme);
    }

    /// The conversation box: what the person wrote, with its caret while focused, or the
    /// placeholder while it is empty.
    fn board_compose_field(
        &mut self,
        state: &AppState,
        theme: &Theme,
        spec: ChromeLineSpec<'_>,
        which: ComposeBox,
    ) {
        let panel = &state.agent_board;
        let value = panel.compose_value(which);
        let focused = panel.focused == Some(which.field());
        // A team field keeps its caption before what it holds, like the editors' fields.
        if let ComposeBox::Team(field) = which {
            let spec = self.board_field_value_spec(spec, field.label(), 0., true, theme);
            let selection = focused.then(|| panel.compose_selection(which));
            self.board_editable_line(spec, value, selection, 0..value.len(), theme);
            return;
        }
        if value.is_empty() && !focused {
            self.push_chrome_line(ChromeLineSpec {
                color: theme.text_muted,
                ..spec
            });
            return;
        }
        let selection = focused.then(|| panel.compose_selection(which));
        self.board_editable_line(spec, value, selection, 0..value.len(), theme);
    }

    fn board_task_details_label(
        &mut self,
        item: &Item,
        state: &AppState,
        theme: &Theme,
        spec: ChromeLineSpec<'_>,
        rect: Rect,
        padding: f32,
    ) {
        let s = self.scale_factor;
        let caption = item
            .task_recipient(&state.agent_board)
            .map(|recipient| format!("To {recipient}"));
        if let Some(caption) = caption.as_deref()
            && let Some(mut label) = self.build_chrome_text(
                ChromeLineSpec {
                    text: caption,
                    max_w: (rect.width * 0.36).min(150. * s).max(1.),
                    font_size_logical: 12.,
                    color: theme.text_muted,
                    ..spec
                },
                ChromeText::START,
            )
        {
            let width = label
                .buffer
                .layout_runs()
                .next()
                .map_or(0., |run| run.line_w);
            label.left = rect.right() - padding - width;
            let room = (label.left - spec.left - padding).max(1.);
            let natural = self
                .build_chrome_text(
                    ChromeLineSpec {
                        max_w: f32::from(u16::MAX),
                        ..spec
                    },
                    ChromeText::line(false),
                )
                .and_then(|item| item.buffer.layout_runs().next().map(|run| run.line_w))
                .unwrap_or(0.);
            // The task keeps its whole label; the recipient shows only in the room left.
            if natural <= room {
                self.push_chrome_line(ChromeLineSpec {
                    max_w: room,
                    ..spec
                });
                self.chrome_items.push(label);
            } else {
                self.push_chrome_line(spec);
            }
        } else {
            self.push_chrome_line(spec);
        }
    }

    fn emit_appearance_label(
        &mut self,
        item: &Item,
        state: &AppState,
        theme: &Theme,
        spec: ChromeLineSpec<'_>,
        rect: Rect,
        padding: f32,
    ) -> bool {
        let s = self.scale_factor;
        match item.appearance {
            // Marks and pills centre their label on their shape.
            Appearance::ClientMark(letter) => {
                let letter = letter.to_string();
                self.push_chrome_button(ChromeLineSpec {
                    text: &letter,
                    left: rect.x,
                    max_w: rect.width.max(1.),
                    ..spec
                });
                return true;
            }
            Appearance::StatePill(_) | Appearance::Pill => {
                self.push_chrome_button(ChromeLineSpec {
                    left: rect.x,
                    max_w: rect.width.max(1.),
                    ..spec
                });
                return true;
            }
            Appearance::LastLine | Appearance::Mono => {
                if let Some(item) = self.build_chrome_text_in_family(
                    spec,
                    ChromeText::START,
                    glyphon::Family::Monospace,
                ) {
                    self.chrome_items.push(item);
                }
                return true;
            }
            // A task card's title sits at its top; the card's other lines are their own
            // items.
            Appearance::Task { .. } if rect.height > 40. * s => {
                self.push_chrome_line(ChromeLineSpec {
                    top: rect.y + 8. * s,
                    left: rect.x + 8. * s,
                    max_w: (rect.width - 16. * s).max(1.),
                    ..spec
                });
                return true;
            }
            _ => {}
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
            return true;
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
                return true;
            }
        }
        if matches!(
            item.action,
            Some(Action::ConfirmLeave(Some(_)) | Action::Request(Request::Leave { .. }))
        ) || matches!(item.appearance, Appearance::DisabledRemove(_))
        {
            self.board_editor_label(spec, WorkbenchIcon::Close, true);
            return true;
        }
        false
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
        // The label wins over its icon: a button too narrow for both keeps its words whole,
        // and only words that would clip anyway give way to the icon.
        let natural = self
            .build_chrome_text(
                ChromeLineSpec {
                    max_w: f32::from(u16::MAX),
                    ..spec
                },
                ChromeText::line(false),
            )
            .and_then(|item| item.buffer.layout_runs().next().map(|run| run.line_w))
            .unwrap_or(0.);
        if natural > 0. && natural + span > spec.max_w && natural <= spec.max_w {
            if let Some(item) = self.build_chrome_text(spec, ChromeText::line(centered)) {
                self.chrome_items.push(item);
            }
            return;
        }
        if !centered && spec.max_w > span + 1. && size <= spec.bounds.height {
            self.workspace_glyph(icon, spec.left, icon_top, size, spec.color);
            self.push_chrome_line(ChromeLineSpec {
                left: spec.left + span,
                max_w: spec.max_w - span,
                ..spec
            });
            return;
        }
        let Some(mut item) = self.build_chrome_text(spec, ChromeText::line(centered)) else {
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
        fit: bool,
        theme: &Theme,
    ) {
        let spec = self.board_field_value_spec(spec, caption, trailing_space, fit, theme);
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
        fit: bool,
        theme: &Theme,
    ) -> ChromeLineSpec<'a> {
        let scale = self.scale_factor;
        // Captions share one column so a form's values line up. With `fit`, the column is
        // narrower and a longer caption widens its own field's, up to half the field. A field
        // without a caption gives its value the room.
        let limit = spec.max_w * 0.50;
        let caption_width = if caption.is_empty() {
            0.
        } else if !fit {
            let caption_width = (190. * scale).min(limit);
            self.push_chrome_line(ChromeLineSpec {
                text: caption,
                max_w: (caption_width - 12. * scale).max(1.),
                font_size_logical: 12.,
                color: theme.text_muted,
                ..spec
            });
            caption_width
        } else {
            let caption_spec = ChromeLineSpec {
                text: caption,
                max_w: (limit - 12. * scale).max(1.),
                font_size_logical: 12.,
                color: theme.text_muted,
                ..spec
            };
            let text = self.build_chrome_text(caption_spec, ChromeText::START);
            let natural = text
                .as_ref()
                .and_then(|item| item.buffer.layout_runs().next().map(|run| run.line_w))
                .unwrap_or(0.);
            self.chrome_items.extend(text);
            (natural + 12. * scale)
                .max(FIELD_CAPTION_SPAN * scale)
                .min(limit)
        };
        ChromeLineSpec {
            left: spec.left + caption_width,
            max_w: (spec.max_w - caption_width - trailing_space).max(1.),
            ..spec
        }
    }

    fn board_editable_line(
        &mut self,
        spec: ChromeLineSpec<'_>,
        value: &str,
        selection: Option<Range<usize>>,
        line: Range<usize>,
        theme: &Theme,
    ) {
        if let Some(selection) = selection {
            self.push_editable_line(
                spec,
                value,
                selection,
                line,
                theme,
                super::TextLayer::Chrome,
            );
        } else if !value.is_empty() {
            self.push_chrome_line(ChromeLineSpec {
                text: value,
                ..spec
            });
        }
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
            let spec = self.board_field_value_spec(spec, caption, 0., false, theme);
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
        let spec = self.board_field_value_spec(spec, &caption, 0., false, theme);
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
    fn a_wrapped_heading_starts_its_second_line_with_a_word() {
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
        let text = "Team · Release crew · 4 agents · 0 of 2 extra used";
        let bounds = Rect::new(0., 0., 250., 60.);
        let item = renderer
            .build_chrome_text(
                ChromeLineSpec {
                    text,
                    left: 0.,
                    top: 0.,
                    max_w: 250.,
                    bounds,
                    font_size_logical: 14.,
                    line_height_logical: 19.,
                    color: Theme::dark().text_primary,
                    bold: false,
                },
                ChromeText::WRAP,
            )
            .expect("the heading lays out");
        let starts: Vec<char> = item
            .buffer
            .layout_runs()
            .filter_map(|run| {
                run.glyphs
                    .first()
                    .map(|glyph| text[glyph.start..].chars().next())
            })
            .flatten()
            .collect();
        assert!(starts.len() > 1, "the heading should wrap at 250 px");
        assert!(starts.iter().all(|start| *start != ' '), "{starts:?}");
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
                Appearance::Primary,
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
                184.,
                "Add an open terminal",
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
                "Add an open terminal",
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
        let state = AppState::new();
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
            rect: Rect::new(0., 0., 180., 80.),
            label: daedalus_proto::board_copy::REMOVE_BLOCKED_BY_TASKS.into(),
            description: None,
            appearance: Appearance::Explanation,
            action: None,
        };
        renderer.board_label(&explanation, &state, &theme, 320.);
        let lines: Vec<_> = renderer.chrome_items[0].buffer.layout_runs().collect();
        // The line count depends on the platform font, so check every break instead of a count.
        assert!(lines.len() > 1);
        for line in &lines[..lines.len() - 1] {
            let end = line.glyphs.last().unwrap().end;
            assert!(
                explanation.label[..end].ends_with(char::is_whitespace)
                    || explanation.label[end..].starts_with(char::is_whitespace)
            );
        }
        assert_eq!(
            lines.last().unwrap().glyphs.last().unwrap().end,
            explanation.label.len()
        );
    }

    #[test]
    fn a_wrapped_attention_title_never_starts_a_line_with_a_space() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            390,
            100,
            1.,
            14.,
            None,
        );
        let theme = Theme::dark();
        let state = AppState::new();
        // Longer than its two lines, so the title is cut with an ellipsis.
        let title = "lead wants another agent: Claude haiku as documentation reviewer \
                     for the compact layout and the long tail of follow-up work items";
        for width in [150., 180., 210., 240., 270.] {
            renderer.chrome_items.clear();
            let item = Item {
                clip: None,
                rect: Rect::new(0., 0., width, 2. * BOARD_CONTEXT_LINE_HEIGHT),
                label: title.into(),
                description: None,
                appearance: Appearance::AttentionTitle,
                action: None,
            };
            renderer.board_label(&item, &state, &theme, 390.);
            let text = &renderer.chrome_items[0];
            let runs: Vec<_> = text.buffer.layout_runs().collect();
            assert!(runs.len() > 1, "the title wraps at {width}");
            for run in runs {
                let first = run.glyphs.first().unwrap();
                assert!(
                    !run.text[first.start..first.end].starts_with(char::is_whitespace),
                    "a line leads with a space at {width}: {:?}",
                    &run.text[first.start..]
                );
            }
        }
    }

    #[test]
    fn compact_board_policy_chip_shows_its_whole_label() {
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
        for (scale, mode, policy) in [
            (1., ApprovalMode::RequireApproval, "Approval required"),
            (1.25, ApprovalMode::AutoStart, "Direct dispatch"),
            (1.5, ApprovalMode::RequireApproval, "Approval required"),
        ] {
            state.agent_board.snapshot = Some(daedalus_proto::agent_bus::Board {
                mode,
                orchestrator: Some("release-coordination-lead".into()),
                ..Default::default()
            });
            let (width, height) = (320. * scale, 640. * scale);
            renderer.resize(&queue, width as u32, height as u32, scale);
            renderer.chrome_items.clear();
            let layout =
                crate::agent_board::layout(&state, Rect::new(0., 0., width, height), scale);
            let chip = layout
                .items
                .iter()
                .find(|item| item.label == policy)
                .unwrap();
            assert_eq!(
                chip.action,
                Some(Action::Popover(Some(crate::agent_board::Popover::Policy)))
            );
            assert!(chip.rect.right() <= width - 8. * scale);
            renderer.board_label(chip, &state, &theme, width);
            let text = &renderer.chrome_items[0];
            let run = text.buffer.layout_runs().next().unwrap();
            assert_eq!(text.buffer.layout_runs().count(), 1);
            assert_eq!(run.glyphs.last().unwrap().end, policy.len());
        }
    }

    #[test]
    fn agent_board_setup_keeps_a_labeled_button_below_the_phone_width_guidance() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let theme = Theme::dark();
        let mut state = AppState::new();
        state.agent_board.supported = true;
        // Nobody is on the board but a task is still open, so the board keeps its regions
        // and the setup guidance rather than the first-run panel.
        state.agent_board.snapshot = Some(daedalus_proto::agent_bus::Board {
            tasks: vec![daedalus_proto::agent_bus::Task {
                id: uuid::Uuid::new_v4(),
                from: "lead".into(),
                to: "builder".into(),
                goal: "Left behind".into(),
                done_when: String::new(),
                artifacts: Vec::new(),
                claimed: false,
                claimed_at_ms: None,
                created_at_ms: 0,
            }],
            ..Default::default()
        });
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
            .find(|item| item.action == Some(Action::SetupNext))
            .unwrap();
        renderer.board_label(button, &state, &theme, 320.);
        assert_eq!(
            renderer
                .chrome_items
                .first()
                .map(|item| item.buffer.lines[0].text()),
            Some("Open an Agent")
        );
        assert_eq!(button.rect.height, crate::layout::BUTTON_HEIGHT);
        assert!(guidance.rect.bottom() <= button.rect.y);
        // Bare guidance text starts at the column edge, so the button lines up under it.
        assert_eq!(guidance.rect.x, button.rect.x);

        // The Team region below says how to add one.
        let empty = crate::agent_board::layout(&state, Rect::new(0., 0., 320., 1000.), 1.);
        assert!(
            empty
                .items
                .iter()
                .any(|item| item.label == daedalus_proto::board_copy::START_AN_AGENT_TERMINAL)
        );
        assert!(
            empty
                .items
                .iter()
                .all(|item| item.label != daedalus_proto::board_copy::ADD_AN_OPEN_TERMINAL)
        );
    }

    #[test]
    fn phone_width_board_keeps_every_region_heading_visible() {
        use daedalus_proto::agent_bus::{Board, Participant, Task};
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let theme = Theme::dark();
        let workspace = Some(daedalus_proto::WorkspaceId::new());
        let mut state = AppState::new();
        state.active_workspace_id = workspace;
        state.agent_board.workspace = workspace;
        state.agent_board.supported = true;
        let member = |name: &str| Participant {
            name: name.into(),
            pane: daedalus_proto::PaneId::new(),
            online: true,
            client: None,
            model: None,
            nudges: true,
            last_output_at: None,
            role: None,
            auto_approve: false,
            branch: None,
            agent_state: None,
            last_line: None,
        };
        state.agent_board.snapshot = Some(Board {
            orchestrator: Some("lead".into()),
            participants: vec![member("lead"), member("worker")],
            proposals: vec![Task {
                id: uuid::Uuid::new_v4(),
                from: "lead".into(),
                to: "worker".into(),
                goal: "Review the release notes".into(),
                done_when: String::new(),
                artifacts: Vec::new(),
                claimed: false,
                claimed_at_ms: None,
                created_at_ms: 0,
            }],
            ..Board::default()
        });
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            390,
            780,
            1.,
            14.,
            None,
        );
        // The phone column scrolls as one; a tall phone shows every heading at once.
        for scale in [1., 1.25] {
            let (width, height) = (390. * scale, 1400. * scale);
            renderer.resize(&queue, width as u32, height as u32, scale);
            let layout =
                crate::agent_board::layout(&state, Rect::new(0., 0., width, height), scale);
            let headings = ["Needs you", "Team", "Work", "Conversation"].map(|name| {
                layout
                    .items
                    .iter()
                    .find(|item| {
                        item.appearance == Appearance::Section
                            && (item.label == name
                                || item.label.starts_with(&format!("{name} · "))
                                || name == "Team" && item.label.starts_with("Agents · "))
                    })
                    .unwrap_or_else(|| panic!("{name} heading at {scale} scale"))
            });
            assert!(
                headings
                    .windows(2)
                    .all(|pair| pair[0].rect.y < pair[1].rect.y),
                "regions stack in order at {scale} scale"
            );
            for heading in headings {
                assert_eq!(heading.visible_rect(), heading.rect);
                assert!(heading.rect.right() <= width && heading.rect.bottom() <= height);
                renderer.chrome_items.clear();
                renderer.board_label(heading, &state, &theme, width);
                let shown: Vec<_> = renderer
                    .chrome_items
                    .iter()
                    .map(|item| item.buffer.lines[0].text().to_owned())
                    .collect();
                assert_eq!(shown, std::slice::from_ref(&heading.label), "{scale} scale");
            }
        }
    }
}
