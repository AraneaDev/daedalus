use super::modal::PickerKind;
use super::{
    AppState, CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL, CHROME_SUB_FONT_SIZE_LOGICAL,
    CHROME_SUB_LINE_HEIGHT_LOGICAL, ChromeLineSpec, Rect, TextRenderer, Theme,
    truncate_left_with_ellipsis,
};
use crate::layout::TerminalTool;
use crate::layout::picker::{PickerRow, action_palette_choices_layout, choice_picker_layout};
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::state::{GlobalCommand, SessionAction, TerminalMenuAction, WorkspaceLaunchAction};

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
        TerminalMenuAction::PasteImage => WorkbenchIcon::Image,
        TerminalMenuAction::AgentPresets | TerminalMenuAction::ReplaceAgent => {
            WorkbenchIcon::Settings
        }
        TerminalMenuAction::InspectFailure => WorkbenchIcon::Warning,
        TerminalMenuAction::RightClickProgram | TerminalMenuAction::RightClickMenu => {
            WorkbenchIcon::TerminalActions
        }
        TerminalMenuAction::Close => WorkbenchIcon::Close,
    }
}

fn session_action_icon(action: &SessionAction) -> WorkbenchIcon {
    match action {
        SessionAction::ImageReview { .. } => WorkbenchIcon::Image,
        SessionAction::Machine { .. } | SessionAction::Task { .. } => WorkbenchIcon::Split,
        SessionAction::Launch { .. }
        | SessionAction::RunSavedRunner { .. }
        | SessionAction::ReplaceAgent { .. }
        | SessionAction::ReplaceWithCustomAgent { .. } => WorkbenchIcon::Launch,
        SessionAction::Stop(..) => WorkbenchIcon::Close,
        SessionAction::ViewFailure(..) => WorkbenchIcon::Warning,
        SessionAction::Terminal { action, .. } => terminal_menu_icon(*action),
        SessionAction::Workspace { action, .. } => match action {
            WorkspaceLaunchAction::Automation => WorkbenchIcon::Branch,
            WorkspaceLaunchAction::Recovery => WorkbenchIcon::History,
            WorkspaceLaunchAction::Tasks | WorkspaceLaunchAction::Sessions => WorkbenchIcon::Split,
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
        SessionAction::Plugin { .. } => WorkbenchIcon::Settings,
        SessionAction::Automation { .. } => WorkbenchIcon::Branch,
        SessionAction::Recovery { .. } => WorkbenchIcon::History,
        SessionAction::Files { .. } => WorkbenchIcon::Folder,
        SessionAction::WorkspaceActivity { row, .. } => match row {
            crate::state::WorkspaceActivityRow::Refresh { .. } => WorkbenchIcon::Refresh,
            _ => WorkbenchIcon::History,
        },
    }
}

fn global_command_icon(command: GlobalCommand) -> Option<WorkbenchIcon> {
    match command {
        GlobalCommand::AgentInbox
        | GlobalCommand::JumpAgent(_)
        | GlobalCommand::InboxRow(_)
        | GlobalCommand::AgentBoard => Some(WorkbenchIcon::Board),
        GlobalCommand::Terminals => Some(WorkbenchIcon::TerminalActions),
        GlobalCommand::NewWorkspace => Some(WorkbenchIcon::Folder),
        GlobalCommand::NewWorktree => Some(WorkbenchIcon::Branch),
        GlobalCommand::AddTerminal => Some(WorkbenchIcon::Add),
        GlobalCommand::WorkspaceActions => Some(WorkbenchIcon::Launch),
        GlobalCommand::Recovery => Some(WorkbenchIcon::History),
        GlobalCommand::Changes => Some(WorkbenchIcon::Branch),
        GlobalCommand::Files => Some(WorkbenchIcon::Folder),
        GlobalCommand::WorkspaceActivity => Some(WorkbenchIcon::Activity),
        GlobalCommand::ClientUpdate(_) => Some(WorkbenchIcon::Refresh),
        GlobalCommand::TestDesktopNotification
        | GlobalCommand::LocalPlugins
        | GlobalCommand::ReloadPersonalization
        | GlobalCommand::WorkspaceSettings => Some(WorkbenchIcon::Settings),
        GlobalCommand::Machines
        | GlobalCommand::WorkspaceSessions
        | GlobalCommand::ToggleTerminalLayout => Some(WorkbenchIcon::Split),
        GlobalCommand::ResizeTerminalSplits | GlobalCommand::TakeTerminalResizeOwnership => {
            Some(WorkbenchIcon::TakeSize)
        }
        GlobalCommand::PreviousWorkspace => Some(WorkbenchIcon::ChevronLeft),
        GlobalCommand::NextWorkspace => Some(WorkbenchIcon::ChevronRight),
        GlobalCommand::StopWorkspace | GlobalCommand::StopTeam => Some(WorkbenchIcon::Interrupt),
        GlobalCommand::StartTeam(_) | GlobalCommand::AddAgent => Some(WorkbenchIcon::Add),
        GlobalCommand::StartWorkspace => Some(WorkbenchIcon::Launch),
        GlobalCommand::MoveProjectUp => Some(WorkbenchIcon::ChevronUp),
        GlobalCommand::MoveProjectDown => Some(WorkbenchIcon::ChevronDown),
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
        GlobalCommand::SidebarPanel(crate::sidebar_content::SidebarPanel::RecentActions) => {
            Some(WorkbenchIcon::Activity)
        }
    }
}

fn picker_kind(state: &AppState, global: bool, palette: bool) -> PickerKind {
    if global {
        PickerKind::Global
    } else if state.action_palette.image_upload.is_some() {
        PickerKind::PasteImage
    } else if state.action_palette.is_replace_agent_picker() {
        PickerKind::ReplacePreset
    } else if state.action_palette.is_plugins() {
        PickerKind::Plugins
    } else if state.action_palette.is_automation() {
        PickerKind::Automation
    } else if state.action_palette.is_recovery() {
        PickerKind::Recovery
    } else if state.action_palette.is_files() {
        PickerKind::Files
    } else if state.action_palette.is_workspace_activity() {
        PickerKind::WorkspaceActivity
    } else if state.action_palette.is_saved_runner_picker() {
        PickerKind::SavedRunners
    } else if state.action_palette.is_workspace_actions_picker() {
        PickerKind::WorkspaceActions
    } else if state.action_palette.is_terminal_actions_picker() {
        PickerKind::TerminalActions
    } else if state.action_palette.session_actions.is_some() {
        PickerKind::Sessions
    } else if palette {
        PickerKind::Action
    } else {
        PickerKind::Preset
    }
}

impl TextRenderer {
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
        let kind = picker_kind(state, global, palette);
        let s = layout.unit;
        let font_scale = s / self.scale_factor;
        if palette && state.action_palette.has_query() {
            let (title, hint) = if state.action_palette.is_commit_message() {
                ("Commit all", "Enter a commit message")
            } else if let Some(machine) = &state.action_palette.machine_picker {
                (machine.title, machine.hint)
            } else if let Some(task) = &state.action_palette.task_picker {
                task.labels()
            } else if state.action_palette.inbox {
                if state.action_palette.inbox_sign_in_cancelled {
                    ("Sign-in cancelled", "Connection lost · Esc to dismiss")
                } else if state.action_palette.inbox_password.is_some() {
                    (
                        "Personal inbox credential",
                        "Enter to sign in · Esc to cancel",
                    )
                } else {
                    (state.inbox.heading(), state.inbox_hint())
                }
            } else {
                kind.labels(s < self.scale_factor)
            };
            self.push_dialog_title(
                title,
                kind.icon(),
                layout.title(),
                theme.text_primary,
                layout.close().width,
            );
            self.push_palette_query(state, theme, layout.query(), hint, s, font_scale);
        } else {
            let impact = sessions.and_then(|rows| match rows.first()? {
                SessionAction::Recovery {
                    choice: crate::state::RecoveryChoice::HistoryBack(_),
                    ..
                } => Some("Read-only history · ↑↓ scroll · Esc".into()),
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
                text: if state.action_palette.machine_picker.is_some() {
                    "No matching machines, workspaces or terminals."
                } else if state.action_palette.task_picker.is_some() {
                    "No matching tasks or terminals."
                } else if state.action_palette.inbox {
                    "No agents need you"
                } else if global {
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
                    state.inbox.label(commands[idx]),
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
                global_command_icon(commands[idx])
            } else if matches!(
                session_action,
                Some(
                    SessionAction::Files {
                        choice: crate::state::FileChoice::Notice
                            | crate::state::FileChoice::Preview(..)
                            | crate::state::FileChoice::Diff { .. },
                        ..
                    } | SessionAction::ImageReview { confirm: None, .. }
                        | SessionAction::Task {
                            choice: crate::state::tasks::TaskChoice::Output,
                            ..
                        }
                ) | Some(SessionAction::Automation {
                    choice: crate::state::AutomationChoice::Notice,
                    ..
                }) | Some(SessionAction::Recovery {
                    choice: crate::state::RecoveryChoice::Notice,
                    ..
                }) | Some(SessionAction::WorkspaceActivity {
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
                || matches!(
                    session_action,
                    Some(SessionAction::Automation {
                        choice: crate::state::AutomationChoice::Lifetime(_, true),
                        ..
                    }) | Some(SessionAction::Recovery {
                        choice: crate::state::RecoveryChoice::ConfirmClear
                            | crate::state::RecoveryChoice::ConfirmOpen { .. }
                            | crate::state::RecoveryChoice::ConfirmDiscard(_)
                            | crate::state::RecoveryChoice::ConfirmRecord(false),
                        ..
                    })
                )
                || command.is_some_and(|command| command.confirmation_description().is_some());
            let ink = if destructive {
                theme.status_err
            } else if selected {
                theme.text_primary
            } else {
                theme.text_muted
            };
            // Reserve room for the pane ID even when a long title is clipped.
            let (label, pane_id) = match session_action {
                Some(SessionAction::Machine {
                    choice: crate::state::MachineChoice::Open { pane: Some(id), .. },
                    label,
                }) => (label.as_str(), Some(id.short())),
                _ => (label.as_str(), None),
            };
            let shortcut = command
                .and_then(|command| command.shortcut(cfg!(target_os = "macos"), on_board))
                .or(pane_id.as_deref())
                .filter(|_| item_rect.width >= 220. * s);
            let icon = icon.map(|icon| {
                (
                    icon,
                    if terminal_action.is_some() || destructive {
                        ink
                    } else {
                        theme.text_muted
                    },
                )
            });
            self.push_picker_row(theme, item_rect, label, icon, ink, shortcut, s);
        }
    }

    fn push_palette_query(
        &mut self,
        state: &AppState,
        theme: &Theme,
        query_rect: Rect,
        hint: &str,
        s: f32,
        font_scale: f32,
    ) {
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
        let text = if let Some(key) = &state.action_palette.inbox_password {
            if key.0.is_empty() {
                hint.to_owned()
            } else {
                format!("{}│", "•".repeat(key.0.len()))
            }
        } else if query.is_empty() {
            hint.to_owned()
        } else if state.action_palette.query_focused {
            let glyph_width =
                self.cell_w * CHROME_SUB_FONT_SIZE_LOGICAL * font_scale / self.font_size_logical;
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
    }

    #[allow(clippy::too_many_arguments)]
    fn push_picker_row(
        &mut self,
        theme: &Theme,
        item_rect: Rect,
        label: &str,
        icon: Option<(WorkbenchIcon, crate::theme::Rgba)>,
        ink: crate::theme::Rgba,
        shortcut: Option<&str>,
        s: f32,
    ) {
        let font_scale = s / self.scale_factor;
        if let Some((icon, icon_color)) = icon {
            let area = Rect::new(
                item_rect.x + 10.0 * s,
                item_rect.y,
                14.0 * s,
                item_rect.height,
            );
            self.modal_icon(icon, area, 14.0 * s, icon_color);
        }
        let inset = if icon.is_some() { 30.0 } else { 10.0 } * s;
        let mut label_width = item_rect.width - inset - 10. * s;
        if let Some(shortcut) = shortcut {
            let shortcut_width = shortcut.len() as f32 * CHROME_SUB_FONT_SIZE_LOGICAL * 0.65 * s;
            let shortcut_left = item_rect.right() - 10. * s - shortcut_width;
            self.push_modal_line(ChromeLineSpec {
                text: shortcut,
                left: shortcut_left,
                top: item_rect.y + (item_rect.height - CHROME_SUB_LINE_HEIGHT_LOGICAL * s) * 0.5,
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
            text: label,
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
