use super::TextRenderer;
use super::{
    AppState, CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL,
    CHROME_SUB_LINE_HEIGHT_LOGICAL, ChromeLineSpec, MODAL_TITLE_FONT_SIZE_LOGICAL,
    MODAL_TITLE_LINE_HEIGHT_LOGICAL, Rect, TextLayer, Theme, WorkspaceLayout,
    label_with_trailing_detail, truncate_left_with_ellipsis,
};
use crate::layout::overlays::{
    close_modal_cancel_rect, close_modal_compose_rect, close_modal_confirm_rect,
    close_modal_dirty_banner_rect, close_modal_force_rect, close_modal_impact_rect,
    close_modal_metrics, close_modal_worktree_rect, close_workspace_modal_rect, modal_choice_box,
    search_case_box, search_close_rect, search_controls, search_query_rect, search_submit_rect,
};
use crate::layout::picker::{
    ChoicePickerLayout, PickerRow, action_palette_choices_layout, choice_picker_layout,
};
use crate::layout::{TerminalTool, modal_header_content};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::state::{
    FailureRecipients, GlobalCommand, SearchControl, SearchState, SessionAction,
    TerminalMenuAction, WorkspaceLaunchAction,
};
use crate::theme;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(super) struct FindQueryHit {
    item: usize,
    field: Rect,
    generation: u64,
    cursor: usize,
    prefix_len: usize,
    source: Range<usize>,
}

enum PickerKind {
    Preset,
    ReplacePreset,
    Action,
    Global,
    Sessions,
    TerminalActions,
    SavedRunners,
    WorkspaceActions,
    WorkspaceActivity,
    Recipient,
    ReportRecipient,
}

fn terminal_menu_icon(action: TerminalMenuAction) -> WorkbenchIcon {
    match action {
        TerminalMenuAction::Tool(tool) => match tool {
            TerminalTool::Find => WorkbenchIcon::Search,
            TerminalTool::Older => WorkbenchIcon::History,
            TerminalTool::Live => WorkbenchIcon::LiveOutput,
            TerminalTool::TakeSize => WorkbenchIcon::TakeSize,
            TerminalTool::Actions => WorkbenchIcon::TerminalActions,
        },
        TerminalMenuAction::Interrupt => WorkbenchIcon::Interrupt,
        TerminalMenuAction::Copy => WorkbenchIcon::Copy,
        TerminalMenuAction::Paste => WorkbenchIcon::Clipboard,
        TerminalMenuAction::AgentPresets | TerminalMenuAction::ReplaceAgent => {
            WorkbenchIcon::Settings
        }
        TerminalMenuAction::InspectFailure => WorkbenchIcon::Warning,
        TerminalMenuAction::Close => WorkbenchIcon::Close,
    }
}

fn session_action_icon(action: &SessionAction) -> WorkbenchIcon {
    match action {
        SessionAction::Launch { .. }
        | SessionAction::RunSavedRunner { .. }
        | SessionAction::ReplaceAgent { .. }
        | SessionAction::ReplaceWithCustomAgent { .. } => WorkbenchIcon::Launch,
        SessionAction::Stop(..) => WorkbenchIcon::Close,
        SessionAction::ViewFailure(..) => WorkbenchIcon::Warning,
        SessionAction::Terminal { action, .. } => terminal_menu_icon(*action),
        SessionAction::Workspace { action, .. } => match action {
            WorkspaceLaunchAction::Sessions => WorkbenchIcon::Split,
            WorkspaceLaunchAction::AddTerminal => WorkbenchIcon::Add,
            WorkspaceLaunchAction::RunTests
            | WorkspaceLaunchAction::ProjectActions
            | WorkspaceLaunchAction::StartDefaultTerminals => WorkbenchIcon::Launch,
            WorkspaceLaunchAction::Settings => WorkbenchIcon::Settings,
            WorkspaceLaunchAction::Sharing => WorkbenchIcon::Sharing,
            WorkspaceLaunchAction::Worktrees => WorkbenchIcon::Branch,
            WorkspaceLaunchAction::Status
            | WorkspaceLaunchAction::Diagnostics
            | WorkspaceLaunchAction::Activity => WorkbenchIcon::Activity,
            WorkspaceLaunchAction::Close => WorkbenchIcon::Close,
        },
        SessionAction::WorkspaceActivity { row, .. } => match row {
            crate::state::WorkspaceActivityRow::Refresh { .. } => WorkbenchIcon::Refresh,
            _ => WorkbenchIcon::History,
        },
    }
}

impl PickerKind {
    fn icon(&self) -> WorkbenchIcon {
        match self {
            Self::Preset
            | Self::ReplacePreset
            | Self::Action
            | Self::SavedRunners
            | Self::WorkspaceActions => WorkbenchIcon::Launch,
            Self::Global => WorkbenchIcon::CommandSearch,
            Self::Sessions => WorkbenchIcon::Split,
            Self::TerminalActions => WorkbenchIcon::TerminalActions,
            Self::WorkspaceActivity => WorkbenchIcon::Activity,
            Self::Recipient | Self::ReportRecipient => WorkbenchIcon::Forward,
        }
    }

    fn labels(&self, compact: bool) -> (&'static str, &'static str) {
        match self {
            Self::Preset if compact => ("Add agent", "Enter · Shift+Enter replaces"),
            Self::Preset => ("Add agent", "Enter adds · Shift+Enter replaces"),
            Self::ReplacePreset => ("Replace agent", "Enter replaces · Esc"),
            Self::Action => ("Project actions", "↑↓ choose · Enter runs · Esc"),
            Self::Global => ("Command palette", "Search commands"),
            Self::Sessions => ("Workspace sessions", "↑↓ choose · Enter confirms · Esc"),
            Self::TerminalActions => ("Terminal actions", "↑↓ choose · Enter confirms · Esc"),
            Self::SavedRunners => ("Saved runners", "↑↓ choose · Enter starts · Esc"),
            Self::WorkspaceActions => ("Workspace actions", "↑↓ choose · Enter opens · Esc"),
            Self::WorkspaceActivity => ("Workspace activity", "↑↓ scroll · Enter opens · Esc"),
            Self::Recipient => (
                "Send failure to agent",
                "Command, output, Git · Enter sends",
            ),
            Self::ReportRecipient => (
                "Choose failure recipient",
                "↑↓ choose · Enter selects · Esc",
            ),
        }
    }
}

fn dialog_title_scale(height_scale: f32, text_width: f32) -> f32 {
    // Allow room for the label in very narrow windows, while keeping the
    // normal size when only the controls below the title need to shrink.
    let width_scale = (text_width / 180.).max(height_scale * 0.5);
    height_scale.min(width_scale)
}

fn picker_hint<'a>(
    text: &'a str,
    layout: &ChoicePickerLayout,
    device_scale: f32,
    theme: &Theme,
) -> ChromeLineSpec<'a> {
    let font_scale = layout.unit / device_scale;
    let header = modal_header_content(layout.title(), device_scale);
    ChromeLineSpec {
        text,
        left: header.x,
        top: layout.title().bottom() + layout.unit,
        max_w: header.width.max(1.),
        bounds: layout.modal,
        font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
        line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
        color: theme.text_muted,
        bold: false,
    }
}

impl TextRenderer {
    pub(super) fn modal_icon(
        &mut self,
        icon: WorkbenchIcon,
        rect: Rect,
        size: f32,
        color: theme::Rgba,
    ) {
        let size = size.min(rect.width).min(rect.height).round();
        if size < 4.0 {
            return;
        }
        self.modal_glyphs.push(glyphon::CustomGlyph {
            id: icon as u16,
            left: rect.x + (rect.width - size) * 0.5,
            top: rect.y + (rect.height - size) * 0.5,
            width: size,
            height: size,
            color: Some(color.to_glyphon_color()),
            snap_to_physical_pixel: true,
            metadata: 0,
        });
    }

    pub(super) fn push_dialog_title(
        &mut self,
        text: &str,
        icon: WorkbenchIcon,
        header: Rect,
        color: theme::Rgba,
        trailing_width: f32,
    ) {
        let content = modal_header_content(header, self.scale_factor);
        let height_scale = self
            .scale_factor
            .min(content.height / MODAL_TITLE_LINE_HEIGHT_LOGICAL);
        let icon_width = (14. * self.scale_factor)
            .min(content.height.floor())
            .min(content.width);
        let icon_size = icon_width.round();
        // Glyphon snaps the icon to physical pixels. Center the text on that same row.
        let icon_top = (content.y + (content.height - icon_size) / 2.).round();
        let icon_rect = Rect::new(content.x, icon_top, icon_size, icon_size);
        // Match the browser's combined icon width and gap before snapping the title.
        let left = (content.x + icon_width + 7. * self.scale_factor).round();
        let max_w = (content.right() - trailing_width - left).max(0.);
        let scale = dialog_title_scale(height_scale, max_w);
        let line_height = MODAL_TITLE_LINE_HEIGHT_LOGICAL * scale;
        self.modal_icon(icon, icon_rect, icon_size, color);
        self.push_modal_line(ChromeLineSpec {
            text,
            left,
            top: icon_rect.y + (icon_rect.height - line_height) / 2.,
            max_w,
            bounds: content,
            font_size_logical: MODAL_TITLE_FONT_SIZE_LOGICAL * scale / self.scale_factor,
            line_height_logical: line_height / self.scale_factor,
            color,
            bold: false,
        });
    }

    fn build_picker_header(
        &mut self,
        layout: &ChoicePickerLayout,
        theme: &Theme,
        kind: PickerKind,
        trailing_width: f32,
        reviewed_impact: Option<&str>,
    ) {
        let (title, hint) = kind.labels(layout.unit < self.scale_factor);
        self.push_dialog_title(
            title,
            kind.icon(),
            layout.title(),
            theme.text_primary,
            trailing_width,
        );
        self.push_modal_line(picker_hint(
            reviewed_impact.unwrap_or(hint),
            layout,
            self.scale_factor,
            theme,
        ));
    }

    pub(super) fn build_failure_recipient_items(
        &mut self,
        state: &AppState,
        choices: &FailureRecipients,
        theme: &Theme,
        screen_w: f32,
        screen_h: f32,
    ) {
        let s = self.scale_factor;
        let layout = choice_picker_layout(
            screen_w,
            screen_h,
            s,
            choices.agents.len(),
            choices.selected,
            false,
        );
        let kind = if choices.report_revision.is_some() {
            PickerKind::ReportRecipient
        } else {
            PickerKind::Recipient
        };
        self.build_picker_header(&layout, theme, kind, 0., None);
        let s = layout.unit;
        let font_scale = s / self.scale_factor;
        for (row, index) in layout.visible.clone().enumerate() {
            let rect = layout.row(row);
            let selected = choices.selected == index;
            let pane = choices.agents[index];
            let max_w = (rect.width - 20. * s).max(1.);
            let glyph_width =
                self.cell_w * CHROME_FONT_SIZE_LOGICAL * font_scale / self.font_size_logical;
            let label = label_with_trailing_detail(
                state.recipient_name(pane),
                &pane.short(),
                (max_w / glyph_width) as usize,
            );
            self.push_modal_line(ChromeLineSpec {
                text: &label,
                left: rect.x + 10.0 * s,
                top: rect.y + (rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w,
                bounds: rect,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
                color: if selected {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
                bold: false,
            });
        }
    }

    pub(super) fn build_picker_items(
        &mut self,
        state: &AppState,
        theme: &Theme,
        screen_w: f32,
        screen_h: f32,
    ) {
        let s = self.scale_factor;
        let palette = state.action_palette.open;
        let sessions = state.action_palette.session_actions.as_deref();
        let actions = &state.action_palette.manifest_actions;
        let global = palette && state.action_palette.global;
        let commands = &state.action_palette.commands;
        let on_board = global && crate::agent_board::is_visible(state);
        let layout = if palette {
            action_palette_choices_layout(screen_w, screen_h, s, state)
        } else {
            choice_picker_layout(
                screen_w,
                screen_h,
                s,
                state.picker.choice_count(),
                state.picker.selected_index,
                false,
            )
        };
        let kind = if global {
            PickerKind::Global
        } else if state.action_palette.is_replace_agent_picker() {
            PickerKind::ReplacePreset
        } else if state.action_palette.is_workspace_activity() {
            PickerKind::WorkspaceActivity
        } else if state.action_palette.is_saved_runner_picker() {
            PickerKind::SavedRunners
        } else if state.action_palette.is_workspace_actions_picker() {
            PickerKind::WorkspaceActions
        } else if state.action_palette.is_terminal_actions_picker() {
            PickerKind::TerminalActions
        } else if sessions.is_some() {
            PickerKind::Sessions
        } else if palette {
            PickerKind::Action
        } else {
            PickerKind::Preset
        };
        let s = layout.unit;
        let font_scale = s / self.scale_factor;
        if global {
            let (title, hint) = kind.labels(s < self.scale_factor);
            self.push_dialog_title(
                title,
                kind.icon(),
                layout.title(),
                theme.text_primary,
                layout.close().width,
            );
            let query_rect = layout.query();
            let text_x = query_rect.x + 24. * s;
            let max_w = (query_rect.right() - text_x - 8. * s).max(0.);
            let icon = Rect::new(
                query_rect.x + 5. * s,
                query_rect.y,
                14. * s,
                query_rect.height,
            );
            self.modal_icon(WorkbenchIcon::Search, icon, 14. * s, theme.text_muted);
            let query = &state.action_palette.query;
            let text = if query.is_empty() {
                hint.to_owned()
            } else if state.action_palette.query_focused {
                let glyph_width = self.cell_w * CHROME_SUB_FONT_SIZE_LOGICAL * font_scale
                    / self.font_size_logical;
                let columns = ((max_w / glyph_width) as usize).saturating_sub(1);
                format!("{}│", truncate_left_with_ellipsis(query, columns))
            } else {
                query.clone()
            };
            self.push_modal_line(ChromeLineSpec {
                text: &text,
                left: text_x,
                top: query_rect.y + (query_rect.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w,
                bounds: query_rect,
                color: if query.is_empty() {
                    theme.text_muted
                } else {
                    theme.text_primary
                },
                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
                bold: false,
            });
        } else {
            let impact = sessions.and_then(|rows| match rows.first()? {
                SessionAction::ReplaceAgent { pane, .. } => {
                    state.terminal_replacement_impact(*pane)
                }
                _ => None,
            });
            self.build_picker_header(
                &layout,
                theme,
                kind,
                layout.close().width,
                impact.as_deref(),
            );
        }
        self.modal_icon(
            WorkbenchIcon::Close,
            layout.close(),
            14. * self.scale_factor,
            theme.text_muted,
        );

        if layout.visible.is_empty() {
            let row = layout.row(0);
            self.push_modal_line(ChromeLineSpec {
                text: if global {
                    "No matching commands. Change the search."
                } else if sessions.is_some() {
                    "No sessions available. Check workspace setup."
                } else {
                    "Add actions in .daedalus.toml"
                },
                left: row.x + 10.0 * s,
                top: row.y + (row.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: (row.width - 20.0 * s).max(1.0),
                bounds: row,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
                color: theme.text_muted,
                bold: false,
            });
        }
        for (item_rect, row) in layout.visible_rows() {
            let idx = match row {
                PickerRow::Choice(index) => index,
                PickerRow::Group(group) => {
                    self.push_modal_line(ChromeLineSpec {
                        text: group.label(),
                        left: item_rect.x + 10. * s,
                        top: item_rect.y
                            + (item_rect.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
                        max_w: (item_rect.width - 20. * s).max(0.),
                        bounds: item_rect,
                        color: theme.text_muted,
                        font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
                        line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
                        bold: false,
                    });
                    continue;
                }
            };
            let command = global.then(|| commands[idx]);
            let (selected, label) = if global {
                (
                    idx == state.action_palette.selected_index,
                    commands[idx].label().into(),
                )
            } else if let Some(sessions) = sessions {
                (
                    idx == state.action_palette.selected_index,
                    sessions[idx].label(),
                )
            } else if palette {
                let action = &actions[idx];
                let shortcut = action.shortcut.as_deref().unwrap_or("");
                (
                    idx == state.action_palette.selected_index,
                    format!("{} · {:?} {}", action.label, action.target, shortcut),
                )
            } else {
                let label = match state.picker.choices().get(idx) {
                    Some(crate::state::AgentPickerChoice::ReplaceFocused { name, .. })
                        if item_rect.width < 345. * s =>
                    {
                        format!("Replace · {name}")
                    }
                    _ => state.picker.option_label(idx),
                };
                (idx == state.picker.selected_index, label)
            };
            let session_action = sessions.and_then(|rows| rows.get(idx));
            let terminal_action = match session_action {
                Some(SessionAction::Terminal { action, .. }) => Some(*action),
                _ => None,
            };
            let icon = if global {
                match commands[idx] {
                    GlobalCommand::AgentBoard => Some(WorkbenchIcon::Board),
                    GlobalCommand::Terminals => Some(WorkbenchIcon::TerminalActions),
                    GlobalCommand::NewWorkspace => Some(WorkbenchIcon::Folder),
                    GlobalCommand::NewWorktree => Some(WorkbenchIcon::Branch),
                    GlobalCommand::AddTerminal => Some(WorkbenchIcon::Add),
                    GlobalCommand::WorkspaceActions => Some(WorkbenchIcon::Launch),
                    GlobalCommand::WorkspaceActivity => Some(WorkbenchIcon::Activity),
                    GlobalCommand::WorkspaceSettings => Some(WorkbenchIcon::Settings),
                    GlobalCommand::WorkspaceSessions | GlobalCommand::ToggleTerminalLayout => {
                        Some(WorkbenchIcon::Split)
                    }
                    GlobalCommand::ResizeTerminalSplits
                    | GlobalCommand::TakeTerminalResizeOwnership => Some(WorkbenchIcon::TakeSize),
                    GlobalCommand::PreviousWorkspace => Some(WorkbenchIcon::ChevronLeft),
                    GlobalCommand::NextWorkspace => Some(WorkbenchIcon::ChevronRight),
                    GlobalCommand::ToggleWorkspaceSidebar => Some(WorkbenchIcon::Folder),
                    GlobalCommand::RunTests => Some(WorkbenchIcon::Launch),
                    GlobalCommand::ForwardControlK => Some(WorkbenchIcon::Forward),
                    GlobalCommand::SearchTerminal => Some(WorkbenchIcon::Search),
                    GlobalCommand::ShowImagePreview => Some(WorkbenchIcon::Image),
                    GlobalCommand::CloseTerminal => Some(WorkbenchIcon::Warning),
                    GlobalCommand::CloseImagePreview => Some(WorkbenchIcon::Close),
                    GlobalCommand::SwitchTheme(crate::theme::ThemeName::DaedalusDark) => {
                        Some(WorkbenchIcon::Moon)
                    }
                    GlobalCommand::SwitchTheme(_) => Some(WorkbenchIcon::Sun),
                    GlobalCommand::SidebarPanel(crate::sidebar_content::SidebarPanel::Details) => {
                        Some(WorkbenchIcon::Folder)
                    }
                    GlobalCommand::SidebarPanel(
                        crate::sidebar_content::SidebarPanel::RecentActions,
                    ) => Some(WorkbenchIcon::Activity),
                }
            } else if matches!(
                session_action,
                Some(SessionAction::WorkspaceActivity {
                    row: crate::state::WorkspaceActivityRow::Notice(_),
                    ..
                })
            ) {
                None
            } else {
                session_action.map(session_action_icon).or(Some(if palette {
                    WorkbenchIcon::Launch
                } else {
                    WorkbenchIcon::Add
                }))
            };
            let destructive = terminal_action == Some(TerminalMenuAction::Close)
                || command.is_some_and(|command| command.confirmation_description().is_some());
            let ink = if destructive {
                theme.status_err
            } else if selected {
                theme.text_primary
            } else {
                theme.text_muted
            };
            if let Some(icon) = icon {
                let area = Rect::new(
                    item_rect.x + 10.0 * s,
                    item_rect.y,
                    14.0 * s,
                    item_rect.height,
                );
                self.modal_icon(
                    icon,
                    area,
                    14.0 * s,
                    if terminal_action.is_some() || destructive {
                        ink
                    } else {
                        theme.text_muted
                    },
                );
            }
            let inset = if icon.is_some() { 30.0 } else { 10.0 } * s;
            let shortcut = command
                .and_then(|command| command.shortcut(cfg!(target_os = "macos"), on_board))
                .filter(|_| item_rect.width >= 220. * s);
            let mut label_width = item_rect.width - inset - 10. * s;
            if let Some(shortcut) = shortcut {
                let shortcut_width =
                    shortcut.len() as f32 * CHROME_SUB_FONT_SIZE_LOGICAL * 0.65 * s;
                let shortcut_left = item_rect.right() - 10. * s - shortcut_width;
                self.push_modal_line(ChromeLineSpec {
                    text: shortcut,
                    left: shortcut_left,
                    top: item_rect.y
                        + (item_rect.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
                    max_w: shortcut_width,
                    bounds: item_rect,
                    color: theme.text_muted,
                    font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
                    line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
                    bold: false,
                });
                label_width -= shortcut_width + 8. * s;
            }
            self.push_modal_line(ChromeLineSpec {
                text: &label,
                left: item_rect.x + inset,
                top: item_rect.y + (item_rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: label_width.max(1.),
                bounds: item_rect,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
                color: ink,
                bold: false,
            });
        }
    }

    pub(super) fn build_close_modal_items(
        &mut self,
        state: &AppState,
        theme: &Theme,
        screen_w: f32,
        screen_h: f32,
    ) {
        let s = self.scale_factor;
        let cm = &state.close_modal;
        let modal = close_workspace_modal_rect(screen_w, screen_h, s);

        let metrics = close_modal_metrics(modal, s);
        let dpi = s;
        let s = metrics.scale;
        let font_scale = s / dpi;
        self.push_dialog_title(
            "Close workspace?",
            WorkbenchIcon::Close,
            metrics.header(modal),
            theme.text_primary,
            0.,
        );

        let inset = if metrics.compact { 8. } else { 16. } * s;
        let line = if metrics.compact { 12. } else { 16. };
        let left = modal.x + inset;
        let top = metrics.header(modal).bottom() + if metrics.compact { 0. } else { 8. } * s;
        let width = (modal.width - 2. * inset).max(0.);
        self.push_modal_line(ChromeLineSpec {
            text: &cm.workspace_name,
            left,
            top,
            max_w: width,
            bounds: Rect::new(left, top, width, line * s),
            font_size_logical: if metrics.compact { 11. } else { 14. } * font_scale,
            line_height_logical: line * font_scale,
            color: theme.text_primary,
            bold: false,
        });
        let context = cm.target_context();
        if !context.is_empty() {
            let branch_top = top + line * s;
            if let Some(item) = self.build_chrome_text_in_family(
                ChromeLineSpec {
                    text: &context,
                    left,
                    top: branch_top,
                    max_w: width,
                    bounds: Rect::new(left, branch_top, width, line * s),
                    font_size_logical: if metrics.compact { 10. } else { 12. } * font_scale,
                    line_height_logical: line * font_scale,
                    color: theme.branch_accent.unwrap_or(theme.text_muted),
                    bold: false,
                },
                false,
                false,
                glyphon::Family::Monospace,
            ) {
                self.modal_items.push(item);
            }
        }

        let impact = close_modal_impact_rect(modal, dpi);
        self.push_modal_line(ChromeLineSpec {
            text: &cm.impact(),
            left: impact.x,
            top: impact.y,
            max_w: impact.width,
            bounds: impact,
            font_size_logical: if metrics.compact { 11. } else { 12. } * font_scale,
            line_height_logical: 16. * font_scale,
            color: theme.text_muted,
            bold: false,
        });

        if cm.is_dirty {
            let warn_rect = close_modal_dirty_banner_rect(modal, dpi);
            self.push_modal_line(ChromeLineSpec {
                text: state
                    .close_workspace_feedback()
                    .unwrap_or(if metrics.compact {
                        "Uncommitted changes"
                    } else {
                        "Worktree has uncommitted changes"
                    }),
                left: warn_rect.x + 10.0 * s,
                top: warn_rect.y + (warn_rect.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: (warn_rect.width - 20.0 * s).max(1.0),
                bounds: warn_rect,
                font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
                color: theme.status_busy,
                bold: false,
            });
        }

        let mut push_checkbox_text =
            |rect: Rect, checked: Option<bool>, label: &str, color: theme::Rgba| {
                let left = if let Some(checked) = checked {
                    let square = modal_choice_box(rect, s);
                    if checked {
                        self.push_modal_button(ChromeLineSpec {
                            text: "✓",
                            left: square.x,
                            top: square.y,
                            max_w: square.width,
                            bounds: square,
                            font_size_logical: 12. * font_scale,
                            line_height_logical: 16. * font_scale,
                            color,
                            bold: false,
                        });
                    }
                    square.right() + 8. * s
                } else {
                    rect.x
                };
                self.push_modal_line(ChromeLineSpec {
                    text: label,
                    left,
                    top: rect.y + (rect.height - 16. * s) * 0.5,
                    max_w: (rect.right() - left).max(0.),
                    bounds: rect,
                    font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * font_scale,
                    line_height_logical: 16. * font_scale,
                    color: if checked.is_some() {
                        theme.text_primary
                    } else {
                        color
                    },
                    bold: false,
                });
            };

        let compose_rect = close_modal_compose_rect(modal, cm, dpi);
        push_checkbox_text(
            compose_rect,
            (!cm.compose_teardown_unavailable).then_some(cm.compose_down),
            if !cm.compose_teardown_unavailable {
                "Stop Compose services (c)"
            } else {
                "Compose teardown unavailable"
            },
            if cm.compose_down {
                theme.text_primary
            } else {
                theme.text_muted
            },
        );

        if let Some(wt_rect) = close_modal_worktree_rect(modal, cm, dpi) {
            push_checkbox_text(
                wt_rect,
                Some(cm.remove_worktree),
                "Remove Git worktree (w)",
                if cm.remove_worktree {
                    theme.status_busy
                } else {
                    theme.text_muted
                },
            );
        }

        if let Some(force_rect) = close_modal_force_rect(modal, cm, dpi) {
            push_checkbox_text(
                force_rect,
                Some(cm.force_remove_worktree),
                if metrics.compact {
                    "Force removal (f)"
                } else {
                    "Force remove dirty worktree (f)"
                },
                if cm.force_remove_worktree {
                    theme.status_err
                } else {
                    theme.text_muted
                },
            );
        }

        let button_pad = if metrics.compact { 5.0 } else { 12.0 } * s;
        let cancel_rect = close_modal_cancel_rect(modal, dpi);
        self.push_modal_button(ChromeLineSpec {
            text: if metrics.compact {
                "Cancel (Esc)"
            } else {
                "Cancel"
            },
            left: cancel_rect.x + button_pad,
            top: cancel_rect.y + (cancel_rect.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
            max_w: (cancel_rect.width - 2.0 * button_pad).max(1.0),
            bounds: cancel_rect,
            font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * font_scale,
            line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
            color: theme.text_primary,
            bold: false,
        });

        let confirm_rect = close_modal_confirm_rect(modal, dpi);
        self.modal_icon_button(
            if cm.submitting {
                "Closing…"
            } else if state.connection != crate::state::ConnectionState::Connected {
                "Reconnect to close"
            } else if metrics.compact {
                "Close"
            } else {
                "Close workspace"
            },
            confirm_rect,
            WorkbenchIcon::Close,
            s,
            theme.status_err,
        );

        if metrics.compact || cm.submitting {
            return;
        }
        self.push_modal_line(ChromeLineSpec {
            text: "Tab to move · Enter to select · Esc to cancel",
            left: modal.x + 16.0 * s,
            top: modal.bottom() - 20.0 * s,
            max_w: (modal.width - 32.0 * s).max(1.0),
            bounds: modal,
            font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
            line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
            color: theme.text_muted,
            bold: false,
        });
    }

    pub(super) fn build_close_terminal_items(
        &mut self,
        state: &AppState,
        theme: &Theme,
        width: f32,
        height: f32,
    ) {
        let (modal, [cancel, confirm]) =
            crate::layout::overlays::confirmation_rects(width, height, self.scale_factor);
        let metrics = close_modal_metrics(modal, self.scale_factor);
        let s = metrics.scale;
        let font_scale = s / self.scale_factor;
        let inset = if metrics.compact { 8. } else { 16. } * s;
        self.push_dialog_title(
            "Close terminal?",
            WorkbenchIcon::Close,
            metrics.header(modal),
            theme.text_primary,
            0.,
        );
        let content_top = metrics.header(modal).bottom() + 8. * s;
        let content = Rect::new(
            modal.x + inset,
            content_top,
            (modal.width - 2. * inset).max(0.),
            (cancel.y - content_top - 5. * s).max(0.),
        );
        let line = 16. * s;
        let mut top = content.y;
        for (text, color) in
            std::iter::once((state.closing_terminal_notice().to_owned(), theme.text_muted))
                .chain(
                    state
                        .closing_terminal_label()
                        .map(|label| (label, theme.text_primary)),
                )
                .chain(
                    state
                        .terminal_close_modal
                        .submission_status()
                        .map(|(message, error)| {
                            (
                                message.to_owned(),
                                if error {
                                    theme.status_err
                                } else {
                                    theme.text_muted
                                },
                            )
                        }),
                )
        {
            if let Some(item) = self.build_chrome_text(
                ChromeLineSpec {
                    text: &text,
                    top,
                    left: content.x,
                    max_w: content.width,
                    bounds: Rect::new(
                        content.x,
                        top,
                        content.width,
                        (content.bottom() - top).max(0.),
                    ),
                    font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * font_scale,
                    line_height_logical: 16. * font_scale,
                    color,
                    bold: false,
                },
                false,
                true,
            ) {
                top += (item.buffer.layout_runs().count() as f32 * line) + 3. * s;
                self.modal_items.push(item);
            }
        }
        let close = &state.terminal_close_modal;
        let enabled =
            !close.submitting && close.target.is_some_and(|id| state.can_close_terminal(id));
        for (text, rect, color) in [
            ("Cancel", cancel, theme.text_primary),
            (
                "Close terminal",
                confirm,
                if enabled {
                    theme.status_err
                } else {
                    theme.text_muted
                },
            ),
        ] {
            let icon_space = if text == "Close terminal" && rect.width >= 112. * s {
                20. * s
            } else {
                0.
            };
            let label_rect = Rect::new(
                rect.x + icon_space,
                rect.y,
                rect.width - icon_space,
                rect.height,
            );
            let label = ChromeLineSpec {
                text,
                left: label_rect.x,
                top: rect.y,
                max_w: label_rect.width - 4. * s,
                bounds: label_rect,
                font_size_logical: super::MODAL_BUTTON_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
                color,
                bold: false,
            };
            if let Some(item) = self.build_chrome_item(label, true) {
                if icon_space > 0. {
                    let icon = Rect::new(item.left - icon_space, rect.y, 14. * s, rect.height);
                    self.modal_icon(WorkbenchIcon::Close, icon, 14. * s, color);
                }
                self.modal_items.push(item);
            }
        }
    }

    pub(super) fn build_local_action_items(
        &mut self,
        prompt: &daedalus_proto::actions_v2::client_local::Prompt,
        scroll_row: usize,
        theme: &Theme,
        width: f32,
        height: f32,
    ) {
        let (modal, [decline, approve]) =
            crate::layout::overlays::local_action_rects(width, height, self.scale_factor);
        let metrics = close_modal_metrics(modal, self.scale_factor);
        let s = metrics.scale;
        let pad = if metrics.compact { 10.0 } else { 16.0 } * s;
        let title = prompt.title();
        let target = prompt.target();
        let header_bottom = metrics.header(modal).bottom();
        let body_top = header_bottom + 8.0 * s;
        let target_top = body_top + 25.0 * s;
        let inner_width = modal.width - 2.0 * pad;
        let target_bounds = Rect::new(
            modal.x + pad,
            target_top,
            inner_width,
            (decline.y - target_top - 8.0 * s).max(0.0),
        );
        let font_scale = s / self.scale_factor;
        self.push_dialog_title(
            &title,
            WorkbenchIcon::Warning,
            metrics.header(modal),
            theme.text_primary,
            0.,
        );
        self.push_modal_line(ChromeLineSpec {
            text: prompt.requester_label(),
            top: body_top,
            color: theme.text_muted,
            bold: false,
            left: modal.x + pad,
            max_w: inner_width,
            bounds: modal,
            font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
            line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
        });
        let line_height = CHROME_LINE_HEIGHT_LOGICAL * s;
        let full_bounds = Rect {
            height: (target.chars().count() as f32 * line_height).max(target_bounds.height),
            ..target_bounds
        };
        if let Some(mut item) = self.build_chrome_text(
            ChromeLineSpec {
                text: &target,
                left: target_bounds.x,
                top: target_bounds.y,
                max_w: target_bounds.width,
                bounds: full_bounds,
                color: theme.text_primary,
                bold: false,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL * font_scale,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL * font_scale,
            },
            false,
            true,
        ) {
            let total_rows = item.buffer.layout_runs().count();
            let mut visible_bounds = target_bounds;
            let hint_height = CHROME_SUB_LINE_HEIGHT_LOGICAL * s;
            let fits_hint = target_bounds.height >= line_height + hint_height;
            if fits_hint && total_rows as f32 * line_height > target_bounds.height {
                visible_bounds.height -= hint_height;
            }
            let visible_rows = (visible_bounds.height / line_height).floor().max(1.) as usize;
            visible_bounds.height = visible_bounds.height.min(visible_rows as f32 * line_height);
            self.local_prompt_scroll_limit = total_rows.saturating_sub(visible_rows);
            let first_row = scroll_row.min(self.local_prompt_scroll_limit);
            item.top -= first_row as f32 * line_height;
            item.bounds = super::rect_to_bounds(visible_bounds);
            self.modal_items.push(item);
            if fits_hint && self.local_prompt_scroll_limit > 0 {
                let hint = format!(
                    "{}–{} of {} lines · ↑↓",
                    first_row + 1,
                    first_row + visible_rows,
                    total_rows
                );
                self.push_modal_line(ChromeLineSpec {
                    text: &hint,
                    left: target_bounds.x,
                    top: visible_bounds.bottom(),
                    bounds: target_bounds,
                    max_w: target_bounds.width,
                    color: theme.text_muted,
                    bold: false,
                    font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL * font_scale,
                    line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL * font_scale,
                });
            }
        }
        self.modal_icon_button(
            "Decline",
            decline,
            WorkbenchIcon::Close,
            s,
            theme.text_primary,
        );
        self.modal_icon_button(
            prompt.approval_label(),
            approve,
            WorkbenchIcon::Check,
            s,
            theme.border_focused,
        );
    }

    pub(super) fn build_search_bar_items(
        &mut self,
        search: &SearchState,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        let s = self.scale_factor;
        let Some(bar) = layout.terminal_search_bar(state, s) else {
            return;
        };
        let [prev, next, case] = search_controls(bar);
        let compact = bar.width < 260.0 * s;
        let case_label = if compact { "Aa" } else { "Match case (F4)" };
        let has_matches = !search.matches.is_empty();
        for (rect, icon) in [
            (prev, WorkbenchIcon::ChevronUp),
            (next, WorkbenchIcon::ChevronDown),
        ] {
            if rect == next && search.error.is_some() {
                continue;
            }
            let color = if has_matches {
                theme.text_primary
            } else {
                theme.text_muted
            };
            self.modal_icon(icon, rect, 14.0 * s, color);
        }
        let submit_color = if search.query.is_empty() {
            theme.text_muted
        } else {
            theme.text_primary
        };
        self.modal_icon(
            WorkbenchIcon::Search,
            search_submit_rect(bar),
            14. * s,
            submit_color,
        );
        self.modal_icon(
            WorkbenchIcon::Close,
            search_close_rect(bar),
            14. * s,
            theme.text_primary,
        );
        if search.error.is_some() {
            self.modal_icon_button("Retry", next, WorkbenchIcon::Refresh, s, theme.text_primary);
        }
        let case_box = search_case_box(case, s);
        if search.case_sensitive {
            self.modal_icon(WorkbenchIcon::Check, case_box, 10. * s, theme.bg_pane);
        }
        let case_left = case_box.right() + 6. * s;
        self.push_modal_line(ChromeLineSpec {
            text: case_label,
            left: case_left,
            top: case.y + (case.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
            max_w: (case.right() - case_left).max(0.),
            bounds: case,
            font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
            line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
            color: theme.text_primary,
            bold: false,
        });
        let bar = search_query_rect(bar);
        let columns = layout.terminal_search_pane(state).map(|pane| pane.cols);
        let counter = search.status_label(columns).unwrap_or_default();
        let pad = (8.0 * s).min(bar.width * 0.25);
        let content_width = bar.width - 2.0 * pad;
        let counter_w = (counter.chars().count() as f32 * CHROME_SUB_FONT_SIZE_LOGICAL * s * 0.65)
            .min(content_width * 0.45);
        let gap = if counter.is_empty() { 0.0 } else { pad };
        let query_max_w = (content_width - counter_w - gap).max(0.0);
        let approx_char_w = (CHROME_FONT_SIZE_LOGICAL * s * 0.62).max(1.0);
        let (prefix, query_color) = if bar.width >= 260. * s {
            ("Search: ", theme.text_primary)
        } else if search.query.is_empty() {
            ("Find ", theme.text_muted)
        } else {
            ("", theme.text_primary)
        };
        let capacity = ((query_max_w / approx_char_w).ceil() as usize).max(3) * 2;
        let cursor = search.cursor();
        // Shape only the text around the caret, with room for proportional glyph widths.
        let start = search.query[..cursor]
            .grapheme_indices(true)
            .rev()
            .nth(capacity)
            .map_or(0, |(start, _)| start);
        let end = search.query[cursor..]
            .grapheme_indices(true)
            .nth(capacity)
            .map_or(search.query.len(), |(end, _)| cursor + end);
        let query_line = format!("{prefix}{}", &search.query[start..end]);
        let selection = search.selection();
        let anchor = if selection.start == cursor {
            selection.end
        } else {
            selection.start
        };
        let local = |index: usize| prefix.len() + index.clamp(start, end) - start;

        let query_bounds = Rect::new(bar.x + pad, bar.y, query_max_w, bar.height);
        let item = self.modal_items.len();
        self.push_editable_line(
            ChromeLineSpec {
                text: &query_line,
                left: bar.x + pad,
                top: bar.y + (bar.height - CHROME_LINE_HEIGHT_LOGICAL * s) * 0.5,
                max_w: query_max_w,
                bounds: query_bounds,
                font_size_logical: CHROME_FONT_SIZE_LOGICAL,
                line_height_logical: CHROME_LINE_HEIGHT_LOGICAL,
                color: query_color,
                bold: false,
            },
            &query_line,
            local(anchor)..local(cursor),
            0..query_line.len(),
            theme,
            TextLayer::Modal {
                caret_visible: search.focused_control() == SearchControl::Query,
            },
        );
        if self.modal_items.len() > item {
            self.find_query_hit = Some(FindQueryHit {
                item,
                field: bar,
                generation: search.generation,
                cursor,
                prefix_len: prefix.len(),
                source: start..end,
            });
        }

        if counter.is_empty() {
            return;
        }
        let counter_left = bar.right() - pad - counter_w;
        let counter_bounds = Rect::new(counter_left, bar.y, counter_w, bar.height);
        self.push_modal_line(ChromeLineSpec {
            text: &counter,
            left: counter_left,
            top: bar.y + (bar.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
            max_w: counter_bounds.width,
            bounds: counter_bounds,
            font_size_logical: CHROME_SUB_FONT_SIZE_LOGICAL,
            line_height_logical: CHROME_SUB_LINE_HEIGHT_LOGICAL,
            color: theme.text_muted,
            bold: false,
        });
    }

    pub(in crate::renderer) fn find_query_index_at(
        &self,
        field: Rect,
        search: &SearchState,
        x: f32,
    ) -> Option<usize> {
        let hit = self.find_query_hit.as_ref().filter(|hit| {
            hit.field == field
                && hit.generation == search.generation
                && hit.cursor == search.cursor()
        })?;
        let item = &self.modal_items[hit.item];
        let x = x.clamp(item.bounds.left as f32, item.bounds.right as f32) - item.left;
        let cursor = item
            .buffer
            .hit(x, item.buffer.metrics().line_height * 0.5)?;
        Some(
            hit.source.start
                + cursor
                    .index
                    .saturating_sub(hit.prefix_len)
                    .min(hit.source.len()),
        )
    }
}

#[cfg(test)]
mod picker_tests {
    use super::*;
    use crate::agent_preset::AgentPreset;
    use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};

    #[test]
    fn picker_shortcuts_fit_the_compact_header_above_the_first_row() {
        let mut fonts = FontSystem::new();
        let mut text_width = |text, size, line_height| {
            let mut buffer = Buffer::new(&mut fonts, Metrics::new(size, line_height));
            buffer.set_text(
                text,
                &Attrs::new().family(Family::SansSerif),
                Shaping::Advanced,
                None,
            );
            buffer.shape_until_scroll(&mut fonts, false);
            buffer.layout_runs().next().unwrap().line_w
        };
        for (width, height, scale) in [(320., 144., 1.), (640., 288., 2.), (300., 96., 2.)] {
            let layout =
                choice_picker_layout(width, height, scale, AgentPreset::ALL.len(), 3, false);
            let row = layout.row(0);
            let unit = layout.unit;
            for kind in [
                PickerKind::Preset,
                PickerKind::ReplacePreset,
                PickerKind::Action,
                PickerKind::Sessions,
                PickerKind::TerminalActions,
                PickerKind::SavedRunners,
                PickerKind::WorkspaceActions,
                PickerKind::WorkspaceActivity,
                PickerKind::Recipient,
                PickerKind::ReportRecipient,
            ] {
                let (title, hint) = kind.labels(unit < scale);
                let hint = picker_hint(hint, &layout, scale, &Theme::dark());
                assert!(layout.title().bottom() <= hint.top);
                assert!(hint.top + hint.line_height_logical * scale <= row.y);
                let content = modal_header_content(layout.title(), scale);
                let height_scale = scale.min(content.height / MODAL_TITLE_LINE_HEIGHT_LOGICAL);
                let trailing = match kind {
                    PickerKind::Recipient | PickerKind::ReportRecipient => 0.,
                    _ => layout.close().width,
                };
                let header_text_width = content.width
                    - (14. * scale).min(content.height).round()
                    - (7. * scale).round()
                    - trailing;
                let title_scale = dialog_title_scale(height_scale, header_text_width);
                let width = text_width(
                    title,
                    MODAL_TITLE_FONT_SIZE_LOGICAL * title_scale,
                    MODAL_TITLE_LINE_HEIGHT_LOGICAL * title_scale,
                );
                assert!(
                    width <= header_text_width,
                    "{title}: {width} > {header_text_width}"
                );
                let width = text_width(
                    hint.text,
                    hint.font_size_logical * scale,
                    hint.line_height_logical * scale,
                );
                assert!(
                    width <= hint.max_w,
                    "{}: {width} > {}",
                    hint.text,
                    hint.max_w
                );
            }
            assert!(
                PickerKind::Preset
                    .labels(unit < scale)
                    .1
                    .contains("Shift+Enter")
            );
        }
    }
}
