#![cfg_attr(windows, windows_subsystem = "windows")]

mod accessibility;
mod agent_coordination;
mod daemon_events;
mod diagnostics;
mod dialog_actions;
mod local_actions;
mod pointer;
mod preferences;
mod setup;
mod terminal_commands;
mod terminal_search;
mod viewport;
mod window_events;
mod workspace_activity;
mod workspace_settings;
mod workspace_sharing;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;
use daedalus_proto::{PaneId, PaneRole, WorkspaceId, default_socket_path};
use daedalus_ui::bridge::{BridgeConfig, UiCommand, UiEvent, UiEventSink};
use daedalus_ui::config::UiConfig;
use daedalus_ui::input::{
    KeyRepeatGuard, UiAction, filter_modal_text, translate_overlay_key_with_modes,
    windows_terminal_shortcut,
};
use daedalus_ui::layout::overlays::picker_row_stride;
use daedalus_ui::layout::{HitTarget, hit_test};
use daedalus_ui::recap::RecapEntry;
use daedalus_ui::renderer::GpuRenderer;
use daedalus_ui::state::{ActiveOverlay, AgentPreset, AppState, ConnectionState, SearchControl};
use tracing_subscriber::EnvFilter;
use viewport::ViewportMetrics;
use winit::event::MouseScrollDelta;
use winit::event_loop::{EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::Window;

const TOAST_TTL: Duration = Duration::from_secs(5);
const WHEEL_SCROLL_LINES: isize = 3;
const FALLBACK_PANE_COLS: u16 = 120;
const FALLBACK_PANE_ROWS: u16 = 36;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScrollTarget {
    Presets,
    Settings,
    Recipients,
    LocalApproval,
    WorkspaceRecent,
    WorktreeCheckouts,
    Actions,
    Pane(PaneId),
    TerminalMouse(PaneId),
}

#[derive(Default)]
struct WheelScroll {
    target: Option<ScrollTarget>,
    remainder: f64,
}

fn dominant_scroll_axis(x: f32, y: f32) -> f32 {
    if x.abs() >= y.abs() { x } else { y }
}

impl WheelScroll {
    fn steps(
        &mut self,
        target: ScrollTarget,
        delta: MouseScrollDelta,
        physical_step_height: f32,
    ) -> isize {
        if self.target != Some(target) {
            self.target = Some(target);
            self.remainder = 0.0;
        }
        self.remainder += match delta {
            MouseScrollDelta::LineDelta(_, y) => match target {
                ScrollTarget::Pane(_) => f64::from(y) * WHEEL_SCROLL_LINES as f64,
                _ => f64::from(y),
            },
            MouseScrollDelta::PixelDelta(pos) => pos.y / f64::from(physical_step_height.max(1.0)),
        };
        let whole = self.remainder.trunc();
        self.remainder -= whole;
        whole as isize
    }
}

#[derive(Debug, Parser)]
#[command(name = "daedalus-ui", about = "Daedalus native GPU terminal workbench")]
struct Args {
    /// Local daemon socket path or ssh:// URI.
    #[arg(long, env = "DAEDALUS_SOCKET")]
    socket: Option<PathBuf>,

    /// Bearer token for an authenticated daemon.
    #[arg(long, env = "DAEDALUS_AUTH_TOKEN", hide_env_values = true)]
    auth_token: Option<String>,

    /// Initial workspace directory on the daemon host (defaults to its working directory for SSH).
    #[arg(long)]
    dir: Option<PathBuf>,

    /// Default Agent pane preset (overrides `config.toml` `default_agent` when set).
    #[arg(long, value_enum)]
    agent: Option<AgentPreset>,

    /// Optional path to UI `config.toml` (defaults to `$DAEDALUS_CONFIG` or `~/.config/daedalus/config.toml`).
    #[arg(long, env = "DAEDALUS_CONFIG")]
    config: Option<PathBuf>,

    /// Disable automatic `daedalusd` launch if the daemon is not running.
    #[arg(long)]
    no_auto_spawn: bool,
}

#[allow(clippy::large_enum_variant)]
enum AppEvent {
    Daemon(UiEvent),
    Accessibility(accesskit_winit::Event),
    #[cfg(target_os = "linux")]
    SystemTheme(Option<winit::window::Theme>),
}

impl From<accesskit_winit::Event> for AppEvent {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Accessibility(event)
    }
}

struct EventLoopProxySink {
    proxy: EventLoopProxy<AppEvent>,
    active_workspace: Arc<std::sync::Mutex<Option<WorkspaceId>>>,
    default_agent: Arc<std::sync::Mutex<AgentPreset>>,
}

impl UiEventSink for EventLoopProxySink {
    fn emit(&self, event: UiEvent) {
        let _ = self.proxy.send_event(AppEvent::Daemon(event));
    }

    fn active_workspace_hint(&self) -> Option<WorkspaceId> {
        *self
            .active_workspace
            .lock()
            .expect("active workspace synchronization")
    }

    fn default_agent_hint(&self) -> Option<AgentPreset> {
        self.default_agent.lock().ok().map(|value| *value)
    }
}

struct DaedalusApp {
    config: BridgeConfig,
    ui_config: UiConfig,
    default_agent_override: Option<AgentPreset>,
    theme_preference: daedalus_ui::theme::ThemePreference,
    system_theme: Option<winit::window::Theme>,
    project_setups: daedalus_ui::project_setups::ProjectSetups,
    widget_directory: PathBuf,
    watched_workbench: Option<WorkspaceId>,
    layout_saves: std::collections::HashMap<WorkspaceId, workspace_sharing::LayoutSave>,
    layout_workspace: Option<WorkspaceId>,
    seeding_workbench: std::collections::HashSet<WorkspaceId>,
    widget_refresh_at: Option<Instant>,
    daemon_home: Option<PathBuf>,
    setup: setup::SetupFlow,
    history: daedalus_ui::activity_history::ActivityHistory,
    workspace_activity: workspace_activity::WorkspaceActivity,
    action_feed: daedalus_ui::action_feed::ActionFeed,
    preferences: daedalus_ui::view_preferences::ViewPreferences,
    diagnostic_ticket: Option<(WorkspaceId, uuid::Uuid)>,
    runner_failure_ticket: Option<dialog_actions::RunnerFailureReview>,
    diagnostic_report: Option<(WorkspaceId, daedalus_ui::bridge::DiagnosticReport)>,
    diagnostic_refresh: Option<(WorkspaceId, std::time::SystemTime)>,
    focused: bool,
    occluded: bool,
    proxy: Option<EventLoopProxy<AppEvent>>,
    window: Option<Arc<Window>>,
    renderer: Option<GpuRenderer>,
    accessibility: Option<accesskit_winit::Adapter>,
    accessibility_active: bool,
    terminal_controls: accessibility::TerminalControls,
    last_accessibility_tree: Option<accesskit::TreeUpdate>,
    bridge: Option<Box<dyn Fn(UiCommand) -> bool>>,
    bridge_active_workspace: Arc<std::sync::Mutex<Option<WorkspaceId>>>,
    bridge_default_agent: Arc<std::sync::Mutex<AgentPreset>>,
    deferred_snapshot_needed: std::collections::HashSet<PaneId>,
    live_snapshot_retries: std::collections::HashMap<PaneId, daemon_events::LiveSnapshotRetry>,
    anchored_scrollback_supported: bool,
    pending_find_anchor: Option<terminal_search::FindAnchor>,
    state: AppState,
    modifiers: ModifiersState,
    key_repeats: KeyRepeatGuard,
    pointer: pointer::PointerState,
    wheel_scroll: WheelScroll,
    pending_resize_flush_at: Option<Instant>,
    resize_requests: std::collections::HashMap<PaneId, viewport::ResizeRequest>,
    next_resize_ticket: u64,
    clipboard: Option<arboard::Clipboard>,
}

/// Sound is delegated to the desktop and respects the user's system sound settings.
fn play_notification_ping() {
    #[cfg(target_os = "linux")]
    let command = ("canberra-gtk-play", &["--id", "message-new-instant"][..]);
    #[cfg(target_os = "macos")]
    let command = ("afplay", &["/System/Library/Sounds/Ping.aiff"][..]);
    #[cfg(target_os = "windows")]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBeep(kind: u32) -> i32;
        }
        // SAFETY: MessageBeep takes a predefined sound identifier and no pointers.
        unsafe {
            MessageBeep(0x40);
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    std::thread::spawn(move || {
        if let Err(error) = std::process::Command::new(command.0)
            .args(command.1)
            .status()
        {
            tracing::debug!(%error, "notification sound unavailable");
        }
    });
}

impl DaedalusApp {
    fn new(
        mut config: BridgeConfig,
        mut ui_config: UiConfig,
        proxy: Option<EventLoopProxy<AppEvent>>,
        profile: &std::path::Path,
        default_agent_override: Option<AgentPreset>,
    ) -> Self {
        let preferences =
            daedalus_ui::view_preferences::ViewPreferences::new(profile, &config.socket_path);
        let theme_preference = preferences
            .theme()
            .unwrap_or(daedalus_ui::theme::ThemePreference::Preset(ui_config.theme));
        ui_config.theme = theme_preference.resolve(None);
        ui_config.default_agent = preferences.default_agent().unwrap_or(config.default_agent);
        config.default_agent = default_agent_override.unwrap_or(ui_config.default_agent);
        let bridge_default_agent = Arc::new(std::sync::Mutex::new(config.default_agent));
        if let Some(size) = preferences.terminal_font_size() {
            ui_config.font_size = size;
        }
        let mut state = AppState::new();
        for panel in daedalus_ui::sidebar_content::SidebarPanel::ALL {
            state.sidebar_panels[panel.index()] = preferences.sidebar_panel_default(panel);
        }
        state.reduced_motion = ui_config.reduced_motion;
        state.settings.diagnostics.theme = ui_config.theme;
        let widget_directory = profile.with_extension("widgets");
        state.workspace_widgets = daedalus_ui::workspace_widgets::load_all(&widget_directory);
        Self {
            project_setups: Default::default(),
            widget_directory,
            watched_workbench: None,
            layout_saves: Default::default(),
            layout_workspace: None,
            seeding_workbench: Default::default(),
            widget_refresh_at: None,
            daemon_home: None,
            setup: Default::default(),
            history: daedalus_ui::activity_history::ActivityHistory::new(
                profile,
                &config.socket_path,
            ),
            workspace_activity: Default::default(),
            action_feed: daedalus_ui::action_feed::ActionFeed::new(profile, &config.socket_path),
            preferences,
            diagnostic_ticket: None,
            runner_failure_ticket: None,
            diagnostic_report: None,
            diagnostic_refresh: None,
            focused: false,
            occluded: false,
            config,
            ui_config,
            default_agent_override,
            theme_preference,
            system_theme: None,
            proxy,
            window: None,
            renderer: None,
            accessibility: None,
            accessibility_active: false,
            terminal_controls: accessibility::TerminalControls::default(),
            last_accessibility_tree: None,
            bridge: None,
            bridge_active_workspace: Default::default(),
            bridge_default_agent,
            deferred_snapshot_needed: Default::default(),
            live_snapshot_retries: Default::default(),
            anchored_scrollback_supported: false,
            pending_find_anchor: None,
            state,
            modifiers: ModifiersState::empty(),
            key_repeats: KeyRepeatGuard::default(),
            pointer: pointer::PointerState::default(),
            wheel_scroll: WheelScroll::default(),
            pending_resize_flush_at: None,
            resize_requests: Default::default(),
            next_resize_ticket: 0,
            clipboard: None,
        }
    }

    fn sync_bridge_workspace(&mut self) {
        let active = self.state.active_workspace_id;
        {
            let mut hint = self
                .bridge_active_workspace
                .lock()
                .expect("active workspace synchronization");
            if *hint == active {
                return;
            }
            *hint = active;
        }
        self.retire_inactive_snapshot_retries();
        if let Some(workspace_id) = active {
            self.retry_deferred_snapshots(workspace_id);
        }
    }

    fn sync_history_visit(&mut self) {
        self.sync_bridge_workspace();
        let visible = self.focused
            && !self.occluded
            && !daedalus_ui::agent_board::is_visible(&self.state)
            && matches!(
                self.state.active_overlay(),
                None | Some(ActiveOverlay::Search)
            );
        if visible
            && !self.state.image_preview_selected()
            && let Some(id) = self.state.focused_pane_id()
            && let Some(pane) = self.state.panes.get_mut(&id)
        {
            pane.unread_attention = false;
        }
        self.history
            .visit(self.state.active_workspace_id.filter(|_| visible));
    }

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn send_command(&self, cmd: UiCommand) -> bool {
        self.bridge.as_ref().is_some_and(|bridge| bridge(cmd))
    }

    fn expire_toast_if_due(&mut self, now: Instant) {
        if self.state.update_workspace_toast(now, TOAST_TTL) {
            self.request_redraw();
        }
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.state.show_toast(message, is_error);
        self.request_redraw();
    }

    /// Where a new project starts: the `--dir` folder, else the daemon host's home, else nothing.
    /// Never this process's working directory, which means nothing on the daemon host.
    fn folder_suggestion(&self) -> PathBuf {
        if self.config.bootstrap_explicit_dir {
            self.config.initial_dir.clone()
        } else {
            self.daemon_home.clone().unwrap_or_default()
        }
    }

    /// Keeps folders that are open as a workspace out of the form's recent list.
    fn hide_open_recent_projects(&mut self) {
        let open = self
            .state
            .workspaces
            .iter()
            .map(|ws| ws.root_dir.clone())
            .collect();
        self.state.workspace_form.hide_open(open);
    }

    fn create_new_workspace(&mut self) {
        if self.setup_installer_is_running() {
            self.show_toast(
                "Finish or close the setup terminal before starting another workspace.",
                false,
            );
            return;
        }
        self.reset_setup_draft();
        let folder = self.folder_suggestion();
        self.state.workspace_form.begin(&folder);
        self.hide_open_recent_projects();
        self.refresh_recent_projects();
        self.state
            .workspace_form
            .set_focus(daedalus_ui::workspace_form::Control::Folder);
        self.state.close_search();
        self.request_redraw();
    }

    fn refresh_recent_projects(&mut self) {
        if !self.state.workspace_form.begin_recent_refresh() {
            return;
        }
        let session = self.state.workspace_form.session();
        if !self.send_command(UiCommand::RefreshRecentProjects { session }) {
            self.state
                .workspace_form
                .finish_recent_refresh(session, true);
        }
        self.request_redraw();
    }

    fn sidebar_list(&self) -> Option<std::sync::Arc<daedalus_ui::sidebar_content::SidebarContent>> {
        self.compute_current_layout()?.sidebar_content
    }

    fn reveal_active_workspace(&mut self) {
        use daedalus_ui::sidebar_content::SidebarRow;
        if let Some(list) = self.sidebar_list()
            && let Some(index) = list.rows.iter().position(|row| matches!(row,
                SidebarRow::Workspace(i) if Some(self.state.workspaces[*i].id) == self.state.active_workspace_id))
        {
            self.state.sidebar_scroll = list.reveal(index);
        }
    }

    fn scroll_sidebar(&mut self, list: &daedalus_ui::sidebar_content::SidebarContent, offset: f32) {
        let offset = offset.clamp(0., list.max_scroll);
        if self.state.sidebar_scroll != offset {
            self.state.sidebar_scroll = offset;
            self.request_redraw();
        }
    }

    fn toggle_sidebar_panel(&mut self, panel: daedalus_ui::sidebar_content::SidebarPanel) {
        use daedalus_ui::sidebar_content::SidebarRow;
        if self.state.active_workspace_id.is_none() {
            return;
        }
        self.state.sidebar_panels[panel.index()] = !self.state.sidebar_panels[panel.index()];
        if self
            .compute_current_layout()
            .is_some_and(|layout| layout.sidebar.is_none())
        {
            self.state.sidebar_override = Some(true);
            self.sync_divider_layout();
            self.schedule_resize_flush();
        }
        if let Some(list) = self.sidebar_list()
            && let Some(index) = list
                .rows
                .iter()
                .position(|row| matches!(row, SidebarRow::Disclosure(kind, _) if *kind == panel))
        {
            self.state.sidebar_scroll = list.reveal(index);
        }
        self.request_redraw();
    }

    fn switch_workspace_by(&mut self, delta: isize) {
        if let Some(next) = self.state.adjacent_workspace(delta) {
            if self.state.active_workspace_id == Some(next) {
                self.ensure_active_workspace_panes();
                self.request_redraw();
            } else {
                self.activate_workspace(next);
            }
        }
    }

    fn activate_workspace(&mut self, id: WorkspaceId) {
        self.state.focused_divider = None;
        if self.state.active_workspace_id == Some(id) {
            self.resume_setup_installer_review(id);
            return;
        }
        if !self
            .state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == id)
        {
            return;
        }
        let keep_board = daedalus_ui::agent_board::is_visible(&self.state);
        self.cancel_divider_drag();
        self.state.select_workspace(id);
        self.pointer.retire_selection_gestures(&self.state);
        if keep_board {
            self.open_agent_board();
            self.state.agent_board.focused =
                Some(daedalus_ui::agent_board::Action::WorkspacePicker);
        }
        self.resume_setup_installer_review(id);
        self.sync_bridge_workspace();
        self.prepare_active_workbench_layout();
        self.state.close_search();
        self.ensure_active_workspace_panes();
        self.reveal_active_workspace();
        self.schedule_resize_flush();
        self.request_redraw();
    }

    fn forward_runner_failure_to_agent(&mut self) {
        match self.state.failure_recipient_choices() {
            Err(message) => self.show_toast(message, true),
            Ok(choices) => self.offer_failure_recipients(choices),
        }
    }

    fn offer_failure_recipients(&mut self, choices: daedalus_ui::state::FailureRecipients) {
        self.state.failure_recipients = Some(choices);
        self.request_redraw();
    }

    fn send_failure_to_recipient(&mut self, choices: daedalus_ui::state::FailureRecipients) {
        let agent_pane_id = match self.state.validate_failure_recipient(&choices) {
            Ok(id) => id,
            Err(message) => {
                self.show_toast(message, true);
                return;
            }
        };
        self.send_command(UiCommand::ForwardRunnerFailureToAgent {
            runner_pane_id: choices.runner,
            agent_pane_id,
        });
        self.state
            .select_session(choices.workspace, PaneRole::Agent, agent_pane_id);
        if self.state.zoomed {
            self.schedule_resize_flush();
        }
        self.request_redraw();
    }

    fn ensure_active_workspace_panes(&mut self) {
        let Some(ws) = self.state.active_dormant_workspace() else {
            return;
        };
        let workspace_id = ws.id;
        let manifest = ws.manifest.clone();
        if self.state.connection == ConnectionState::Connected
            && self.send_command(UiCommand::EnsureWorkspacePanes {
                workspace_id,
                default_agent: self.config.default_agent,
                manifest,
            })
        {
            self.state.mark_workspace_spawning(workspace_id);
        }
    }

    fn apply_font_size_delta(&mut self, delta: f32) {
        let current = self
            .renderer
            .as_ref()
            .map_or(self.ui_config.font_size, GpuRenderer::font_size);
        self.set_font_size(current + delta);
    }

    fn set_font_size(&mut self, size: f32) {
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        let prev = renderer.font_size();
        let metrics_changed = renderer.set_font_size(size);
        let next = renderer.font_size();
        if (next - prev).abs() > 1e-4 {
            for pane in self.state.panes.values_mut() {
                pane.mark_all_visible_dirty();
            }
            if metrics_changed {
                self.schedule_resize_flush();
            }
            self.request_redraw();
        }
    }

    fn handle_ui_action(&mut self, action: UiAction) {
        match action {
            UiAction::DecideLocalAction(approved) => {
                if let Some(prompt) = &self.state.local_prompt {
                    self.decide_local_action(prompt.approval_id, approved);
                }
            }
            UiAction::FocusLocalAction(approve) => {
                if self.state.local_prompt.is_some() {
                    self.state.local_prompt_approve_focused =
                        approve.unwrap_or(!self.state.local_prompt_approve_focused);
                    self.request_redraw();
                }
            }
            UiAction::ActivateLocalAction => {
                if let Some(prompt) = &self.state.local_prompt {
                    self.decide_local_action(
                        prompt.approval_id,
                        self.state.local_prompt_approve_focused,
                    );
                }
            }
            UiAction::ScrollLocalAction(lines) => self.scroll_local_prompt(lines),
            UiAction::FocusRole(role) => {
                self.state.focus_role_shortcut(role);
                self.claim_focused_terminal_size();
                if self.state.zoomed {
                    self.schedule_resize_flush();
                }
                self.request_redraw();
            }
            UiAction::FocusDir(dir) => {
                let stacked = self
                    .compute_current_layout()
                    .is_some_and(|layout| layout.stacked);
                self.state.focus_direction(dir, stacked);
                self.claim_focused_terminal_size();
                if self.state.zoomed {
                    self.schedule_resize_flush();
                }
                self.request_redraw();
            }
            UiAction::FocusDivider(divider) => self.focus_divider(Some(divider)),
            UiAction::FocusFirstDivider => {
                if let Some(metrics) = self.viewport_metrics()
                    && let Some(handle) = self
                        .layout_for(metrics)
                        .dividers(metrics.scale_factor)
                        .first()
                {
                    self.focus_divider(Some(handle.divider));
                }
            }
            UiAction::TakeResizeOwnership => self.claim_focused_terminal_size(),
            UiAction::ResizeDivider { divider, change } => self.resize_divider(divider, change),
            UiAction::ToggleZoom => {
                if daedalus_ui::agent_board::is_visible(&self.state) {
                    self.activate_agent_board(daedalus_ui::agent_board::Action::Toggle);
                }
                self.prepare_active_workbench_layout();
                self.state.zoomed = !self.state.zoomed;
                self.sync_divider_layout();
                self.save_workbench_layout();
                self.schedule_resize_flush();
                self.request_redraw();
            }
            UiAction::ToggleSidebar => {
                if let Some(layout) = self.compute_current_layout() {
                    let visible = layout.sidebar.is_none();
                    self.state.sidebar_override = Some(visible);
                    self.sync_divider_layout();
                    self.save_workspace_view(|view| view.sidebar = Some(visible));
                    self.reveal_active_workspace();
                }
                self.schedule_resize_flush();
                self.request_redraw();
            }
            UiAction::ToggleSidebarPanel(panel) => self.toggle_sidebar_panel(panel),
            UiAction::RunTests => self.run_saved_tests(),
            UiAction::OpenWorkspaceActions => self.open_workspace_actions(),
            UiAction::OpenTerminalLaunch => self.open_terminal_form(),
            UiAction::ToggleAgentBoard => {
                self.activate_agent_board(daedalus_ui::agent_board::Action::Toggle)
            }
            UiAction::OpenWorkspaceActivity => {
                if let Some(workspace) = self.state.active_workspace_id {
                    self.open_workspace_activity(workspace);
                }
            }
            UiAction::OpenSessions => self.open_sessions(),
            UiAction::RunCargo(preset) => self.run_cargo_preset(preset),
            UiAction::WorkspaceSettings => self.open_workspace_settings(),
            UiAction::OpenWorkspaceSharing(workspace) => self.open_workspace_sharing(workspace),
            UiAction::ToggleStandardTheme => self.toggle_standard_theme(),
            UiAction::NewWorkspace => self.create_new_workspace(),
            UiAction::OpenFailedRun(workspace) => self.open_sidebar_failure(workspace),
            UiAction::OpenNextFailedRun => {
                if let Some(workspace) = self.state.next_failed_workspace() {
                    self.open_failed_run(workspace);
                } else {
                    self.show_toast("No failed runs in open workspaces", false);
                }
            }
            UiAction::SwitchWorkspaceNext => self.switch_workspace_by(1),
            UiAction::SwitchWorkspacePrev => self.switch_workspace_by(-1),
            UiAction::SelectWorkspace(id) => self.activate_workspace(id),
            UiAction::CloseWorkspaceFromSidebar(id) => self.open_close_modal_for_workspace(id),
            UiAction::ShowImagePreview => self.activate_session(HitTarget::SelectImageTab),
            UiAction::CopySelection => self.copy_focused_selection(),
            UiAction::PasteClipboard => self.paste_clipboard_to_focused(),
            UiAction::ForwardFailureToAgent => self.forward_runner_failure_to_agent(),
            UiAction::FailureRecipientConfirm => {
                if let Some(choices) = self.state.failure_recipients.take() {
                    if let Some(revision) = choices.report_revision {
                        if !self.state.settings.open
                            || self.state.settings.revision() != revision
                            || self.state.settings.runner_output_source()
                                != Some((choices.workspace, choices.runner))
                        {
                            self.request_redraw();
                            return;
                        }
                        match self.state.validate_failure_recipient(&choices) {
                            Ok(agent) => self.state.settings.select_runner_recipient(
                                choices.workspace,
                                choices.runner,
                                agent,
                            ),
                            Err(message) => self.state.settings.error = Some(message.into()),
                        }
                    } else {
                        self.send_failure_to_recipient(choices);
                    }
                }
                self.request_redraw();
            }
            UiAction::FailureRecipientCancel => {
                self.state.failure_recipients = None;
                self.request_redraw();
            }
            UiAction::FontZoomIn => self.apply_font_size_delta(1.0),
            UiAction::FontZoomOut => self.apply_font_size_delta(-1.0),
            UiAction::FontZoomReset => self.set_font_size(self.ui_config.font_size),
            UiAction::ToggleActionPalette
            | UiAction::ToggleCommandPalette
            | UiAction::CommandPaletteText(_)
            | UiAction::CommandPaletteBackspace
            | UiAction::CommandPaletteSetQuery(_)
            | UiAction::CommandPaletteFocusQuery
            | UiAction::CommandPaletteCycleFocus
            | UiAction::ActionPaletteUp
            | UiAction::ActionPaletteDown
            | UiAction::ActionPaletteBoundary { .. }
            | UiAction::ActionPaletteConfirm
            | UiAction::ActionPaletteCancel
            | UiAction::ToggleAgentPicker
            | UiAction::ToggleWorktreeModal
            | UiAction::OpenCloseWorkspaceModal
            | UiAction::PickerUp
            | UiAction::PickerDown
            | UiAction::PickerConfirm
            | UiAction::PickerAdd
            | UiAction::PickerCancel
            | UiAction::WorktreeModalText(_)
            | UiAction::WorktreeModalSetText(_)
            | UiAction::WorktreeModalBackspace
            | UiAction::WorktreeSelectBranch(_)
            | UiAction::WorktreeCycleFocus(_)
            | UiAction::WorktreeFocus(_)
            | UiAction::WorktreeFocusCheckout(_)
            | UiAction::WorktreeActivateFocus
            | UiAction::WorktreeMoveBranch(_)
            | UiAction::WorktreeModalConfirm
            | UiAction::WorktreeModalCancel
            | UiAction::WorktreeCycle(_)
            | UiAction::WorktreeOpenExisting
            | UiAction::WorktreeOpenCheckout(_)
            | UiAction::WorktreeRefresh
            | UiAction::CloseModalToggleCompose
            | UiAction::CloseModalToggleWorktree
            | UiAction::CloseModalToggleForce
            | UiAction::CloseModalConfirm
            | UiAction::CloseModalActivate
            | UiAction::CloseModalCycleFocus(_)
            | UiAction::CloseModalFocus(_)
            | UiAction::CloseModalCancel => self.handle_dialog_action(action),
            UiAction::ToggleSearch
            | UiAction::PasteSearchQuery
            | UiAction::CopySearchQuery
            | UiAction::CutSearchQuery
            | UiAction::SearchSetQuery(_)
            | UiAction::SearchText(_)
            | UiAction::SearchBackspace
            | UiAction::SearchDelete
            | UiAction::SearchMove(..)
            | UiAction::SearchSelectAll
            | UiAction::SearchFocusControl(_)
            | UiAction::SearchCycleControl(_)
            | UiAction::SearchActivateControl
            | UiAction::SearchToggleCase
            | UiAction::SearchNext
            | UiAction::SearchSubmit
            | UiAction::SearchPrev
            | UiAction::SearchCancel => self.handle_search_action(action),
            UiAction::CloseTerminal
            | UiAction::TerminalClose(_)
            | UiAction::ScrollPageUp
            | UiAction::ScrollPageDown
            | UiAction::ScrollToBottom
            | UiAction::SendBytes(_) => self.handle_terminal_action(action),
            UiAction::Ignore => {}
        }
        self.pointer.retire_selection_gestures(&self.state);
    }

    fn key_pressed(
        &mut self,
        physical_key: winit::keyboard::PhysicalKey,
        logical_key: &winit::keyboard::Key,
        text: Option<&str>,
        repeat: bool,
    ) {
        let overlay = self.state.active_overlay();
        if overlay.is_none()
            && self.state.image_preview_selected()
            && logical_key == &winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)
        {
            self.key_repeats.suppress(physical_key);
            self.activate_session(HitTarget::CloseImageTab);
            return;
        }
        if overlay.is_none() {
            self.retire_unpainted_recap_focus();
            if self.state.focused_output_opener.is_some()
                && self.handle_output_opener_key(
                    self.viewport_metrics(),
                    physical_key,
                    logical_key,
                    repeat,
                )
            {
                return;
            }
        }
        if overlay.is_none() && self.handle_divider_key(physical_key, logical_key, repeat) {
            return;
        }
        if matches!(overlay, None | Some(ActiveOverlay::ActionPalette))
            && daedalus_ui::input::is_command_palette_shortcut(
                logical_key,
                self.modifiers,
                cfg!(target_os = "macos"),
            )
        {
            let action =
                self.key_repeats
                    .press(physical_key, repeat, UiAction::ToggleCommandPalette);
            self.handle_ui_action(action);
            return;
        }
        if overlay == Some(ActiveOverlay::FailureRecipients)
            && let Some(choices) = &mut self.state.failure_recipients
        {
            self.key_repeats.suppress(physical_key);
            use winit::keyboard::{Key, NamedKey};
            match logical_key {
                Key::Named(NamedKey::ArrowUp) => choices.advance(-1),
                Key::Named(NamedKey::ArrowDown) => choices.advance(1),
                Key::Named(NamedKey::Escape) => {
                    self.handle_ui_action(UiAction::FailureRecipientCancel)
                }
                Key::Named(NamedKey::Enter) if !repeat => {
                    self.handle_ui_action(UiAction::FailureRecipientConfirm);
                }
                _ => {}
            }
            self.request_redraw();
            return;
        }
        if matches!(
            overlay,
            Some(
                ActiveOverlay::SetupReview | ActiveOverlay::WorkspaceForm | ActiveOverlay::Settings
            )
        ) {
            if overlay == Some(ActiveOverlay::Settings)
                && self.modifiers.is_empty()
                && let Some(viewport) = self.viewport_metrics()
                && self.state.settings.scroll_output_key(
                    logical_key,
                    viewport.size.width as f32,
                    viewport.size.height as f32,
                    viewport.scale_factor,
                )
            {
                self.key_repeats.suppress(physical_key);
                self.request_redraw();
                return;
            }
            if self
                .key_repeats
                .form_press(physical_key, logical_key, repeat)
            {
                if overlay == Some(ActiveOverlay::SetupReview) {
                    self.setup_key(logical_key);
                } else if overlay == Some(ActiveOverlay::WorkspaceForm) {
                    self.workspace_form_key(logical_key);
                } else {
                    self.settings_key(logical_key);
                }
            }
            return;
        }
        if overlay.is_none()
            && (self.agent_board_key(logical_key, text, repeat)
                || self.handle_recap_key(logical_key, repeat))
        {
            self.key_repeats.suppress(physical_key);
            return;
        }
        let terminal_shortcut = if cfg!(target_os = "windows") && overlay.is_none() {
            windows_terminal_shortcut(logical_key, self.modifiers)
        } else {
            None
        };
        let activate_find_control = overlay == Some(ActiveOverlay::Search)
            && self
                .state
                .search
                .as_ref()
                .is_some_and(|search| search.focused_control() != SearchControl::Query)
            && self.modifiers.difference(ModifiersState::SHIFT).is_empty()
            && (matches!(
                logical_key,
                winit::keyboard::Key::Named(
                    winit::keyboard::NamedKey::Enter | winit::keyboard::NamedKey::Space
                )
            ) || matches!(logical_key, winit::keyboard::Key::Character(text) if text == " "));
        let shortcut = if activate_find_control {
            Some(UiAction::SearchActivateControl)
        } else {
            terminal_shortcut
        };
        let action = shortcut.unwrap_or_else(|| {
            let modes = self
                .state
                .focused_pane_id()
                .and_then(|id| self.state.panes.get(&id))
                .map_or_else(Default::default, |pane| pane.terminal_modes);
            translate_overlay_key_with_modes(
                logical_key,
                text,
                self.modifiers,
                overlay,
                cfg!(target_os = "macos"),
                modes,
            )
        });
        let action = self.key_repeats.press(physical_key, repeat, action);
        self.handle_ui_action(action);
    }

    fn commit_text(&mut self, text: String) {
        if self.state.active_overlay().is_none() {
            self.retire_unpainted_recap_focus();
            if self.state.focused_output_opener.take().is_some() {
                self.request_redraw();
            }
        }
        if self.state.active_overlay().is_none() && self.agent_board_text(&text) {
            return;
        }
        match self.state.active_overlay() {
            Some(ActiveOverlay::SetupReview) => {
                self.state.setup_review.insert_text(&text);
                self.request_redraw();
            }
            Some(ActiveOverlay::WorkspaceForm) => {
                self.state.workspace_form.insert_text(&text);
                self.request_redraw();
            }
            Some(ActiveOverlay::Settings) => {
                self.state.settings.insert_text(&text);
                self.request_redraw();
            }
            Some(ActiveOverlay::Worktree) => {
                if let Some(cleaned) = filter_modal_text(&text, false) {
                    self.handle_ui_action(UiAction::WorktreeModalText(cleaned));
                }
            }
            Some(ActiveOverlay::Search) => {
                if let Some(cleaned) = filter_modal_text(&text, true) {
                    self.handle_ui_action(UiAction::SearchText(cleaned));
                }
            }
            Some(ActiveOverlay::ActionPalette) => {
                if let Some(cleaned) = filter_modal_text(&text, true) {
                    self.handle_ui_action(UiAction::CommandPaletteText(cleaned));
                }
            }
            Some(
                ActiveOverlay::FailureRecipients
                | ActiveOverlay::AgentPicker
                | ActiveOverlay::CloseWorkspace
                | ActiveOverlay::CloseTerminal
                | ActiveOverlay::LocalAction,
            ) => {}
            None if self.state.recap.keyboard_row.is_none()
                && self.state.agent_board.focused.is_none()
                && self.state.focused_divider.is_none()
                && !text.is_empty()
                && !text.chars().all(char::is_control) =>
            {
                if text.chars().any(char::is_control) {
                    self.handle_terminal_action(UiAction::SendBytes(text.into_bytes()));
                } else {
                    self.send_focused_terminal_input(|pane_id| UiCommand::SendTerminalText {
                        pane_id,
                        text,
                    });
                }
            }
            None => {}
        }
    }

    fn handle_output_opener_key(
        &mut self,
        metrics: Option<ViewportMetrics>,
        physical_key: winit::keyboard::PhysicalKey,
        key: &winit::keyboard::Key,
        repeat: bool,
    ) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.state.focused_output_opener.is_none() {
            return false;
        }
        let target = metrics.and_then(|metrics| {
            self.state
                .output_focus_target(&self.layout_for(metrics))
                .map(|(target, _)| target)
        });
        if let Some(target) = target
            && self.modifiers.is_empty()
        {
            let activate = matches!(key, Key::Named(NamedKey::Enter | NamedKey::Space))
                || matches!(key, Key::Character(text) if text == " ");
            if activate || matches!(key, Key::Named(NamedKey::Escape)) {
                self.key_repeats.suppress(physical_key);
                if !repeat {
                    self.state.focused_output_opener = None;
                    if activate {
                        match target {
                            HitTarget::SidebarFailedRun(workspace) => {
                                self.open_sidebar_failure(workspace)
                            }
                            _ => self.activate_session(target),
                        }
                    }
                    self.request_redraw();
                }
                return true;
            }
        }
        self.state.focused_output_opener = None;
        self.request_redraw();
        false
    }

    fn focus_recap(&mut self, row: Option<RecapEntry>) {
        let mut changed = self.state.recap.keyboard_row != row;
        if row.is_some() {
            changed |= self.state.focused_divider.take().is_some();
            changed |= self.state.agent_board.focused.take().is_some();
        }
        self.state.recap.keyboard_row = row;
        if changed {
            self.request_redraw();
        }
    }

    fn activate_recap(&mut self, row: RecapEntry) -> bool {
        if self.state.recap_row_target(&row).is_none() {
            return false;
        }
        self.focus_recap(Some(row.clone()));
        if self.state.focus_recap_row(&row) {
            self.schedule_resize_flush();
            self.request_redraw();
        }
        true
    }

    fn retire_unpainted_recap_focus(&mut self) {
        if let Some(row) = self.state.recap.keyboard_row.as_ref()
            && (self.state.recap_row_target(row).is_none()
                || !self.renderer.as_ref().is_some_and(|renderer| {
                    renderer
                        .recap_targets(self.state.active_workspace_id)
                        .iter()
                        .any(|(_, painted)| painted == row)
                }))
        {
            self.focus_recap(None);
        }
    }

    fn handle_recap_accessibility(&mut self, request: &accesskit::ActionRequest) -> bool {
        let Some(row) = self.terminal_controls.recap_action(&self.state, request) else {
            return false;
        };
        if request.action == accesskit::Action::Focus {
            self.focus_recap(Some(row));
        } else {
            self.activate_recap(row);
        }
        true
    }

    fn handle_recap_key(&mut self, key: &winit::keyboard::Key, repeat: bool) -> bool {
        use winit::keyboard::{Key, NamedKey};
        let open = daedalus_ui::input::is_primary_shift_char(
            key,
            self.modifiers,
            "y",
            cfg!(target_os = "macos"),
        );
        if !open && self.state.recap.keyboard_row.is_none() {
            return false;
        }
        let targets: Vec<&RecapEntry> = self
            .renderer
            .as_ref()
            .into_iter()
            .flat_map(|renderer| renderer.recap_targets(self.state.active_workspace_id))
            .map(|(_, row)| row)
            .filter(|row| self.state.recap_row_target(row).is_some())
            .collect();
        let selected = self
            .state
            .recap
            .keyboard_row
            .as_ref()
            .and_then(|current| targets.iter().position(|row| *row == current));
        if !repeat {
            let next = match key {
                _ if open => targets.first().map(|row| (*row).clone()),
                Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp) if !targets.is_empty() => {
                    let index = selected.unwrap_or(0);
                    let next = if matches!(key, Key::Named(NamedKey::ArrowUp)) {
                        index.checked_sub(1).unwrap_or(targets.len() - 1)
                    } else {
                        (index + 1) % targets.len()
                    };
                    Some(targets[next].clone())
                }
                Key::Named(NamedKey::Enter) => {
                    if let Some(index) = selected {
                        self.activate_recap(targets[index].clone());
                    }
                    None
                }
                Key::Named(NamedKey::Escape) => None,
                _ => self.state.recap.keyboard_row.clone(),
            };
            self.focus_recap(next);
        }
        true
    }

    fn open_failed_run(&mut self, workspace: WorkspaceId) {
        let Some(pane) = self
            .state
            .workspaces
            .iter()
            .find(|ws| ws.id == workspace)
            .and_then(|ws| self.state.failed_runner(ws))
        else {
            return;
        };
        self.select_failed_runner(workspace, pane);
    }

    fn open_sidebar_failure(&mut self, workspace: WorkspaceId) {
        let Some(pane) = self
            .state
            .workspaces
            .iter()
            .find(|ws| ws.id == workspace)
            .and_then(|ws| self.state.sidebar_failed_runner(ws))
        else {
            return;
        };
        if daedalus_ui::agent_board::is_visible(&self.state) {
            self.activate_agent_board(daedalus_ui::agent_board::Action::Toggle);
        }
        self.select_failed_runner(workspace, pane);
        if !self.has_runner_failure(workspace, pane) {
            self.show_toast("There is no recorded failure in this Runner.", false);
        } else if self.state.connection != ConnectionState::Connected
            || !self.request_runner_failure_review(
                workspace,
                pane,
                dialog_actions::FailureReviewOrigin::WorkspaceRail,
            )
        {
            self.show_toast("Reconnect to inspect failed runs.", true);
        }
    }

    fn select_failed_runner(&mut self, workspace: WorkspaceId, pane: PaneId) {
        self.state.select_workspace(workspace);
        self.state.select_session(workspace, PaneRole::Runner, pane);
        self.state.recap.keyboard_row = None;
        self.reveal_active_workspace();
        self.schedule_resize_flush();
        self.request_redraw();
    }

    fn activate_session(&mut self, target: HitTarget) {
        match target {
            HitTarget::ScrollTerminalTabsLeft | HitTarget::ScrollTerminalTabsRight => {
                if let Some(scroll) = self
                    .compute_current_layout()
                    .and_then(|layout| layout.terminal_tab_scroll)
                {
                    self.step_terminal_tabs(scroll, target == HitTarget::ScrollTerminalTabsRight);
                }
            }
            HitTarget::SelectImageTab => {
                self.state.advance_terminal_navigation();
                self.state.close_search();
                if let Some(tab) = &mut self.state.image_preview {
                    tab.selected = true;
                }
                self.request_redraw();
            }
            HitTarget::CloseImageTab => {
                self.state.image_preview = None;
                self.state.pending_image_preview = None;
                self.request_redraw();
            }
            HitTarget::TerminalTool(tool) => self.activate_terminal_tool(tool),
            HitTarget::PaneHeaderAction(PaneRole::Agent) => {
                self.state.focus_clicked_pane(PaneRole::Agent);
                self.open_agent_picker();
            }
            HitTarget::CustomWidget(index) => self.activate_widget(index),
            HitTarget::WidgetDetails(widget) => self.open_widget_details(Some(widget)),
            HitTarget::WidgetElementAction { widget, element } => {
                self.activate_widget_element(widget, element)
            }
            HitTarget::Widget(role) => {
                if let Some(id) = self.state.pane_id_for_role(role) {
                    if role == PaneRole::Runner && self.state.widget_diagnostic().is_some() {
                        if let Some(pane) = self.state.panes.get_mut(&id) {
                            pane.show_diagnostic = !pane.show_diagnostic;
                        }
                        self.request_redraw();
                    } else {
                        self.activate_session(HitTarget::SelectSession(id));
                    }
                }
            }
            HitTarget::CloseSession(id) => {
                self.open_terminal_close(id);
            }
            HitTarget::SelectSession(id) => {
                if let Some(pane) = self.state.panes.get(&id) {
                    self.state
                        .select_session(pane.summary.workspace_id, pane.summary.role, id);
                    self.pointer.retire_selection_gestures(&self.state);
                    self.claim_focused_terminal_size();
                    self.schedule_resize_flush();
                    self.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn handle_mouse_wheel(&mut self, delta: MouseScrollDelta) {
        self.scroll_at(self.viewport_metrics(), delta);
    }

    fn scroll_overlay(
        &mut self,
        overlay: ActiveOverlay,
        metrics: Option<ViewportMetrics>,
        delta: MouseScrollDelta,
    ) {
        let scale = metrics.map_or(1., |metrics| metrics.scale_factor);
        match overlay {
            ActiveOverlay::LocalAction => {
                let steps =
                    self.wheel_scroll
                        .steps(ScrollTarget::LocalApproval, delta, 19. * scale);
                self.scroll_local_prompt(steps.saturating_neg());
            }
            ActiveOverlay::FailureRecipients => {
                if let Some(choices) = &mut self.state.failure_recipients {
                    let steps = self.wheel_scroll.steps(
                        ScrollTarget::Recipients,
                        delta,
                        picker_row_stride(scale),
                    );
                    choices.advance(steps.saturating_neg());
                    self.request_redraw();
                }
            }
            ActiveOverlay::Worktree => {
                let Some(metrics) = metrics else { return };
                let (x, y) = self.pointer.position;
                let list = self.worktree_list_layout(metrics);
                if list.viewport.contains(x, y) {
                    let steps = self.wheel_scroll.steps(
                        ScrollTarget::WorktreeCheckouts,
                        delta,
                        list.row_stride,
                    );
                    if self
                        .state
                        .worktree_modal
                        .scroll_checkouts(steps.saturating_neg(), list.capacity)
                    {
                        self.request_redraw();
                    }
                } else {
                    self.wheel_scroll = WheelScroll::default();
                }
            }
            ActiveOverlay::SetupReview => {
                let Some(metrics) = metrics else { return };
                let (x, y) = self.pointer.position;
                let review = &mut self.state.setup_review;
                let layout = review.layout(metrics.setup_review_modal(), scale);
                let delta = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y * 36. * scale,
                    MouseScrollDelta::PixelDelta(position) => -position.y as f32,
                };
                if layout.body.contains(x, y) && review.scroll_body(&layout, delta) {
                    self.request_redraw();
                }
            }
            ActiveOverlay::WorkspaceForm => {
                let Some(metrics) = metrics else { return };
                let (x, y) = self.pointer.position;
                let form = &mut self.state.workspace_form;
                let modal =
                    form.modal_rect(metrics.size.width as f32, metrics.size.height as f32, scale);
                if form
                    .recent_viewport(modal)
                    .is_some_and(|viewport| viewport.contains(x, y))
                {
                    let steps = self.wheel_scroll.steps(
                        ScrollTarget::WorkspaceRecent,
                        delta,
                        form.recent_row_height(modal),
                    );
                    if form.scroll_recent(steps.saturating_neg()) {
                        self.request_redraw();
                    }
                } else {
                    self.wheel_scroll = WheelScroll::default();
                }
            }
            ActiveOverlay::Settings => {
                let steps = self
                    .wheel_scroll
                    .steps(ScrollTarget::Settings, delta, 30. * scale);
                if steps != 0
                    && let Some(metrics) = metrics
                {
                    self.state.settings.scroll_at_with_pointer(
                        steps,
                        metrics.size.width as f32,
                        metrics.size.height as f32,
                        scale,
                        Some(self.pointer.position),
                    );
                    self.request_redraw();
                }
            }
            ActiveOverlay::ActionPalette | ActiveOverlay::AgentPicker if metrics.is_some() => {
                let (target, count, selected) = if overlay == ActiveOverlay::AgentPicker {
                    (
                        ScrollTarget::Presets,
                        self.state.picker.choice_count(),
                        &mut self.state.picker.selected_index,
                    )
                } else {
                    (
                        ScrollTarget::Actions,
                        self.state.palette_len(),
                        &mut self.state.action_palette.selected_index,
                    )
                };
                let steps = self
                    .wheel_scroll
                    .steps(target, delta, picker_row_stride(scale));
                let next = selected
                    .saturating_add_signed(steps.saturating_neg())
                    .min(count.saturating_sub(1));
                if next != *selected {
                    *selected = next;
                    self.request_redraw();
                }
            }
            _ => self.wheel_scroll = WheelScroll::default(),
        }
    }

    fn step_terminal_tabs(
        &mut self,
        scroll: daedalus_ui::layout::TerminalTabScroll,
        forward: bool,
    ) {
        let step = if forward { scroll.step } else { -scroll.step };
        self.scroll_terminal_tabs(scroll, scroll.offset + step);
    }

    fn scroll_terminal_tabs(
        &mut self,
        scroll: daedalus_ui::layout::TerminalTabScroll,
        requested: f32,
    ) {
        let offset = requested.clamp(0., scroll.max_offset);
        if offset != scroll.offset {
            self.state.set_terminal_tab_offset(offset);
            self.request_redraw();
        }
    }

    fn scroll_at(&mut self, metrics: Option<ViewportMetrics>, delta: MouseScrollDelta) {
        if let Some(overlay) = self
            .state
            .active_overlay()
            .filter(|overlay| *overlay != ActiveOverlay::Search)
        {
            self.scroll_overlay(overlay, metrics, delta);
            return;
        }
        let Some(metrics) = metrics else {
            return;
        };
        let scale_factor = metrics.scale_factor;
        let (cell_w, cell_h) = metrics.cell;
        let layout = self.layout_for(metrics);
        if let Some(board) = &layout.agent_board
            && board
                .bounds
                .contains(self.pointer.position.0, self.pointer.position.1)
        {
            use agent_coordination::BoardScrollRegion;
            let inspector = board.inspector_scroll.as_ref().filter(|_| {
                board.inspector.is_some_and(|bounds| {
                    bounds.contains(self.pointer.position.0, self.pointer.position.1)
                })
            });
            let (region, scroll) = if let Some(scroll) = inspector {
                (BoardScrollRegion::Inspector, Some(scroll))
            } else {
                (BoardScrollRegion::List, board.list_scroll.as_ref())
            };
            self.wheel_scroll = WheelScroll::default();
            if let Some(scroll) = scroll {
                let distance = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 24.,
                    MouseScrollDelta::PixelDelta(position) => position.y as f32 / scale_factor,
                };
                self.scroll_agent_board(region, scroll, scroll.offset - distance);
            }
            return;
        }

        if let Some(scroll) = layout.terminal_tab_scroll
            && scroll
                .viewport
                .contains(self.pointer.position.0, self.pointer.position.1)
        {
            let distance = match delta {
                MouseScrollDelta::LineDelta(x, y) => dominant_scroll_axis(x, y) * 32.,
                MouseScrollDelta::PixelDelta(position) => {
                    dominant_scroll_axis(position.x as f32, position.y as f32) / scale_factor
                }
            };
            self.wheel_scroll = WheelScroll::default();
            self.scroll_terminal_tabs(scroll, scroll.offset - distance);
            return;
        }
        if pointer::preview_at(&layout, &self.state, self.pointer.position) {
            return;
        }
        if let Some(list) = layout.sidebar_content.as_ref()
            && layout.sidebar.is_some_and(|sidebar| {
                sidebar.contains(self.pointer.position.0, self.pointer.position.1)
            })
        {
            use daedalus_ui::layout::{SIDEBAR_ROW_LOGICAL_GAP, SIDEBAR_ROW_LOGICAL_HEIGHT};
            let distance = match delta {
                MouseScrollDelta::LineDelta(_, y) => {
                    y * (SIDEBAR_ROW_LOGICAL_HEIGHT + SIDEBAR_ROW_LOGICAL_GAP)
                }
                MouseScrollDelta::PixelDelta(position) => position.y as f32 / scale_factor,
            };
            self.wheel_scroll = WheelScroll::default();
            self.scroll_sidebar(list, list.scroll_offset - distance);
            return;
        }

        let target = hit_test(
            &layout,
            self.state.workspaces.len(),
            scale_factor,
            cell_w,
            cell_h,
            self.pointer.position.0,
            self.pointer.position.1,
        );
        if let HitTarget::PaneViewport { role, col, row } = target
            && self.report_terminal_wheel(role, (col, row), delta, cell_h)
        {
            return;
        }
        let target_role = match target {
            HitTarget::PaneViewport { role, .. }
            | HitTarget::PaneHeader(role)
            | HitTarget::PaneHeaderAction(role) => Some(role),
            _ => None,
        };

        if let Some(role) = target_role
            && let Some(pane_id) = self.state.pane_id_for_role(role)
        {
            let steps = self
                .wheel_scroll
                .steps(ScrollTarget::Pane(pane_id), delta, cell_h);
            self.scroll_pane(pane_id, steps, layout.pane(role).map(|pane| pane.rows));
        } else {
            self.wheel_scroll = WheelScroll::default();
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    // SAFETY: startup is still single-threaded. Clap has copied the credential for
    // RPC authentication and the daemon launch before any desktop helpers start.
    unsafe {
        std::env::remove_var("DAEDALUS_AUTH_TOKEN");
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info"))
                // A native dialog backend can include a selected file URI in a diagnostic.
                .add_directive("rfd=off".parse().expect("static tracing directive")),
        )
        .init();

    let ui_config = UiConfig::load(args.config.as_deref());
    let default_agent = ui_config.default_agent;
    let socket_path = args.socket.unwrap_or_else(default_socket_path);
    let remote_host = socket_path
        .to_str()
        .filter(|path| path.starts_with("ssh://"))
        .map(daedalus_proto::remote::SshTarget::parse)
        .transpose()?
        .map(|target| target.host);
    let bootstrap_explicit_dir = args.dir.is_some();
    // Without --dir the folder suggestion comes from the daemon (see `folder_suggestion`).
    let initial_dir = args.dir.unwrap_or_default();

    let config = BridgeConfig {
        bootstrap_explicit_dir,
        socket_path,
        auth_token: args.auth_token,
        initial_dir,
        default_agent,
        auto_spawn_daemon: !args.no_auto_spawn,
    };

    let event_loop: EventLoop<AppEvent> = EventLoop::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut app = DaedalusApp::new(
        config,
        ui_config,
        Some(proxy),
        &args
            .config
            .unwrap_or_else(daedalus_proto::default_config_file_path),
        args.agent,
    );
    app.state.remote_host = remote_host;
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_targets_only_the_frontmost_overlay() {
        let profile = tempfile::tempdir().unwrap();
        let mut app = DaedalusApp::new(
            BridgeConfig {
                socket_path: profile.path().join("daemon.sock"),
                auth_token: None,
                initial_dir: PathBuf::new(),
                bootstrap_explicit_dir: false,
                default_agent: AgentPreset::Shell,
                auto_spawn_daemon: false,
            },
            UiConfig::default(),
            None,
            &profile.path().join("config.toml"),
            None,
        );
        let metrics = ViewportMetrics {
            size: (1200, 720).into(),
            scale_factor: 1.,
            cell: (8., 16.),
        };
        let scroll = MouseScrollDelta::LineDelta(0., -1.);
        app.state.settings.open = true;
        app.state.workspace_form.open = true;
        app.scroll_at(Some(metrics), scroll);
        assert!(app.wheel_scroll.target.is_none());

        app.state.workspace_form.open = false;
        app.state.settings.open = false;
        app.state.picker.open = true;
        app.state.action_palette.open = true;
        app.scroll_at(Some(metrics), scroll);
        assert!(app.wheel_scroll.target == Some(ScrollTarget::Actions));
        assert_eq!(app.state.picker.selected_index, 0);
    }

    #[test]
    fn precision_scrolling_moves_by_rendered_rows_and_keeps_fractional_remainders_local() {
        let pane = ScrollTarget::Pane(PaneId::new());
        let other = ScrollTarget::Pane(PaneId::new());
        let pixels = |y| MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(0.0, y));
        let mut wheel = WheelScroll::default();

        assert_eq!(wheel.steps(pane, pixels(1.0), 20.0), 0);
        assert_eq!(wheel.steps(pane, pixels(49.0), 20.0), 2);
        assert_eq!(wheel.steps(pane, pixels(-30.0), 20.0), -1);
        assert_eq!(wheel.steps(pane, pixels(19.0), 20.0), 0);
        assert_eq!(wheel.steps(other, pixels(1.0), 20.0), 0);
        assert_eq!(wheel.steps(ScrollTarget::Settings, pixels(60.0), 120.0), 0);
        assert_eq!(wheel.steps(ScrollTarget::Settings, pixels(60.0), 120.0), 1);

        let stride = picker_row_stride(2.0);
        assert_eq!(
            wheel.steps(ScrollTarget::Presets, pixels(stride as f64 / 2.0), stride),
            0
        );
        assert_eq!(
            wheel.steps(ScrollTarget::Actions, pixels(stride as f64 / 2.0), stride),
            0
        );
        assert_eq!(
            wheel.steps(ScrollTarget::Actions, pixels(stride as f64 / 2.0), stride),
            1
        );

        // These independent dialogs must each accumulate their own first complete step.
        for target in [
            ScrollTarget::Settings,
            ScrollTarget::Recipients,
            ScrollTarget::Actions,
        ] {
            assert_eq!(wheel.steps(target, pixels(stride as f64 * 0.75), stride), 0);
        }

        let lines = |y| MouseScrollDelta::LineDelta(0.0, y);
        assert_eq!(wheel.steps(pane, lines(0.25), 20.0), 0);
        assert_eq!(wheel.steps(pane, lines(0.25), 20.0), 1);
        assert_eq!(wheel.steps(other, lines(-1.0), 40.0), -3);
    }
}

#[cfg(test)]
mod controller_tests;
