#![cfg_attr(windows, windows_subsystem = "windows")]

mod accessibility;
mod accessibility_events;
mod agent_coordination;
mod agent_picker;
mod automation;
mod clipboard;
mod daemon_events;
mod diagnostics;
mod dialog_actions;
mod feedback;
mod host_picker;
mod host_runtime;
mod inbox;
mod keyboard;
mod local_actions;
mod notifications;
mod plugin_controls;
mod pointer;
mod preferences;
mod recap_navigation;
mod recovery;
mod review;
mod runner_failure;
mod session_actions;
mod setup;
mod ssh_package;
mod terminal_commands;
mod terminal_history;
mod terminal_image;
mod terminal_search;
mod terminal_tasks;
mod updates;
mod viewport;
mod widget_actions;
mod window_capture;
mod window_events;
mod workbench_sync;
mod workspace_activity;
mod workspace_navigation;
mod workspace_settings;
mod worktree_dialog;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;
use daedalus_proto::{PaneId, PaneRole, WorkspaceId, default_socket_path};
use daedalus_ui::bridge::{BridgeConfig, UiCommand, UiEvent, UiEventSink};
use daedalus_ui::config::UiConfig;
use daedalus_ui::input::{KeyRepeatGuard, UiAction};
use daedalus_ui::layout::HitTarget;
use daedalus_ui::renderer::GpuRenderer;
use daedalus_ui::state::{ActiveOverlay, AgentPreset, AppState, ConnectionState};
use pointer::WheelScroll;
use tracing_subscriber::EnvFilter;
use viewport::ViewportMetrics;
use winit::event_loop::{EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::Window;

const TOAST_TTL: Duration = Duration::from_secs(5);
const FALLBACK_PANE_COLS: u16 = 120;
const FALLBACK_PANE_ROWS: u16 = 36;

#[derive(Debug, Parser)]
#[command(name = "daedalus-ui", about = "Daedalus native GPU terminal workbench")]
struct Args {
    #[arg(long, hide = true)]
    update_protocol: bool,

    /// Local daemon socket path or ssh:// URI.
    #[arg(long, env = "DAEDALUS_SOCKET")]
    socket: Option<PathBuf>,

    /// Add a session-only machine from JSON containing name, argv and optional token_env. Repeatable.
    #[arg(long, value_name = "JSON")]
    temporary_profile: Vec<String>,

    /// Bearer token for an authenticated daemon.
    #[arg(long, env = "DAEDALUS_AUTH_TOKEN", hide_env_values = true)]
    auth_token: Option<String>,

    /// Initial workspace directory on the daemon host (defaults to its working directory for SSH).
    #[arg(long)]
    dir: Option<PathBuf>,

    /// Default Agent pane preset (overrides `config.toml` `default_agent` when set).
    #[arg(long, value_enum, ignore_case = true)]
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
    UpdateFinished(Result<Option<updates::Outcome>, String>),
    Capture(std::sync::mpsc::SyncSender<Result<Vec<u8>, String>>),
    Connection(uuid::Uuid, uuid::Uuid),
    BindCommands(uuid::Uuid, tokio::sync::mpsc::UnboundedSender<UiCommand>),
    Daemon(uuid::Uuid, UiEvent),
    ActivateAlert(notifications::AlertKey),
    CustomAlertFailed(&'static str),
    NotificationTestFailed,
    SoundPreviewFailed(uuid::Uuid, u64),
    Servers(host_picker::servers::Reply),
    Package(
        uuid::Uuid,
        daedalus_proto::hosts::SavedHost,
        bool,
        Result<String, String>,
        Option<Result<String, String>>,
    ),
    Monitor(uuid::Uuid, daedalus_ui::machines::HostSnapshot),
    Accessibility(accesskit_winit::Event),
    #[cfg(target_os = "linux")]
    SystemTheme(Option<winit::window::Theme>),
}

impl From<accesskit_winit::Event> for AppEvent {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Accessibility(event)
    }
}

#[derive(Clone)]
struct EventLoopProxySink {
    generation: uuid::Uuid,
    connection: Option<uuid::Uuid>,
    proxy: EventLoopProxy<AppEvent>,
    active_workspace: Arc<std::sync::Mutex<Option<WorkspaceId>>>,
    default_agent: Arc<std::sync::Mutex<AgentPreset>>,
}

impl UiEventSink for EventLoopProxySink {
    fn connection_sink(&self) -> Option<Arc<dyn UiEventSink>> {
        let connection = uuid::Uuid::new_v4();
        let _ = self
            .proxy
            .send_event(AppEvent::Connection(self.generation, connection));
        Some(Arc::new(Self {
            connection: Some(connection),
            ..self.clone()
        }))
    }

    fn bind_commands(&self, queue: tokio::sync::mpsc::UnboundedSender<UiCommand>) {
        let _ = self.proxy.send_event(AppEvent::BindCommands(
            self.connection.unwrap_or(self.generation),
            queue,
        ));
    }

    fn emit(&self, event: UiEvent) {
        let _ = self.proxy.send_event(AppEvent::Daemon(
            self.connection.unwrap_or(self.generation),
            event,
        ));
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
    custom_alerts: notifications::CustomAlerts,
    notify: notifications::Delivery,
    pending_alerts: notifications::Pending<notifications::AlertKey>,
    updates: updates::Controller,
    machines: host_runtime::Machines,
    config: BridgeConfig,
    ui_config: UiConfig,
    default_agent_override: Option<AgentPreset>,
    theme_preference: daedalus_ui::theme::ThemePreference,
    system_theme: Option<winit::window::Theme>,
    project_setups: daedalus_ui::project_setups::ProjectSetups,
    plugins: plugin_controls::Plugins,
    widget_directory: PathBuf,
    workbench_sync: workbench_sync::WorkbenchSync,
    daemon_home: Option<PathBuf>,
    setup: setup::SetupFlow,
    history: daedalus_ui::activity_history::ActivityHistory,
    files: Option<review::Read>,
    workspace_activity: workspace_activity::WorkspaceActivity,
    action_feed: daedalus_ui::action_feed::ActionFeed,
    preferences: daedalus_ui::view_preferences::ViewPreferences,
    diagnostics: diagnostics::DiagnosticRequests,
    runner_failure_ticket: Option<runner_failure::RunnerFailureReview>,
    focused: bool,
    occluded: bool,
    proxy: Option<EventLoopProxy<AppEvent>>,
    window: Option<Arc<Window>>,
    displayed_title: String,
    renderer: Option<GpuRenderer>,
    accessibility: Option<accesskit_winit::Adapter>,
    accessibility_active: bool,
    terminal_controls: accessibility::TerminalControls,
    last_accessibility_tree: Option<accesskit::TreeUpdate>,
    runtime: Option<daedalus_ui::bridge::DaemonBridge>,
    bridge: Option<Box<dyn Fn(UiCommand) -> bool>>,
    bridge_active_workspace: Arc<std::sync::Mutex<Option<WorkspaceId>>>,
    bridge_default_agent: Arc<std::sync::Mutex<AgentPreset>>,
    deferred_snapshot_needed: std::collections::HashSet<PaneId>,
    live_snapshot_retries: std::collections::HashMap<PaneId, daemon_events::LiveSnapshotRetry>,
    anchored_scrollback_supported: bool,
    pending_find_anchor: Option<terminal_search::FindAnchor>,
    state: AppState,
    modifiers: ModifiersState,
    applied_layout: Option<bool>,
    personalization_hash: Option<u64>,
    chord: daedalus_ui::personalization::ChordState,
    key_repeats: KeyRepeatGuard,
    composition: Option<keyboard::Composition>,
    pointer: pointer::PointerState,
    wheel_scroll: WheelScroll,
    pending_resize_flush_at: Option<Instant>,
    resize_requests: std::collections::HashMap<PaneId, viewport::ResizeRequest>,
    next_resize_ticket: u64,
    clipboard: Option<arboard::Clipboard>,
    #[cfg(test)]
    captured_clipboard: Option<String>,
}

/// Sound is delegated to the desktop and respects the user's system sound settings.
fn play_notification_ping(sound: daedalus_ui::personalization::Sound) {
    use daedalus_ui::personalization::Sound;
    if sound == Sound::Silent {
        return;
    }
    let alert = sound == Sound::Alert;
    #[cfg(target_os = "linux")]
    let command = (
        "canberra-gtk-play",
        if alert {
            &["--id", "dialog-warning"][..]
        } else {
            &["--id", "message-new-instant"][..]
        },
    );
    #[cfg(target_os = "macos")]
    let command = (
        "afplay",
        if alert {
            &["/System/Library/Sounds/Sosumi.aiff"][..]
        } else {
            &["/System/Library/Sounds/Ping.aiff"][..]
        },
    );
    #[cfg(target_os = "windows")]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBeep(kind: u32) -> i32;
        }
        // SAFETY: MessageBeep takes a predefined sound identifier and no pointers.
        unsafe {
            MessageBeep(if alert { 0x30 } else { 0x40 });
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
        let machines = host_runtime::Machines::new(profile, config.clone());
        let preferences =
            daedalus_ui::view_preferences::ViewPreferences::new(profile, &config.socket_path);
        let theme_preference = preferences
            .theme()
            .unwrap_or(daedalus_ui::theme::ThemePreference::Preset(ui_config.theme));
        ui_config.theme = theme_preference.resolve(None);
        ui_config.default_agent = preferences.default_agent().unwrap_or(config.default_agent);
        config.default_agent = default_agent_override.unwrap_or(ui_config.default_agent);
        let bridge_default_agent = Arc::new(std::sync::Mutex::new(config.default_agent));
        ui_config.alerts = preferences.alerts();
        if let Some(size) = preferences.terminal_font_size() {
            ui_config.font_size = size;
        }
        let mut state = AppState::new();
        for panel in daedalus_ui::sidebar_content::SidebarPanel::ALL {
            state.sidebar.panels[panel.index()] = preferences.sidebar_panel_default(panel);
        }
        state.labels = ui_config.labels.clone();
        state.reduced_motion = ui_config.reduced_motion;
        state.set_theme(ui_config.theme);
        let widget_directory = profile.with_extension("widgets");
        state.workspace_widgets = daedalus_ui::workspace_widgets::load_all(&widget_directory);
        Self {
            machines,
            pending_alerts: notifications::Pending::new(),
            custom_alerts: notifications::CustomAlerts::default(),
            notify: notifications::delivery(proxy.clone()),
            project_setups: Default::default(),
            plugins: Default::default(),
            widget_directory,
            workbench_sync: Default::default(),
            daemon_home: None,
            setup: Default::default(),
            history: daedalus_ui::activity_history::ActivityHistory::new(
                profile,
                &config.socket_path,
            ),
            files: None,
            workspace_activity: Default::default(),
            action_feed: daedalus_ui::action_feed::ActionFeed::new(profile, &config.socket_path),
            preferences,
            diagnostics: Default::default(),
            runner_failure_ticket: None,
            focused: false,
            occluded: false,
            config,
            ui_config,
            default_agent_override,
            theme_preference,
            system_theme: None,
            updates: Default::default(),
            proxy,
            window: None,
            displayed_title: String::new(),
            renderer: None,
            accessibility: None,
            accessibility_active: false,
            terminal_controls: accessibility::TerminalControls::default(),
            last_accessibility_tree: None,
            runtime: None,
            bridge: None,
            bridge_active_workspace: Default::default(),
            bridge_default_agent,
            deferred_snapshot_needed: Default::default(),
            live_snapshot_retries: Default::default(),
            anchored_scrollback_supported: false,
            pending_find_anchor: None,
            state,
            modifiers: ModifiersState::empty(),
            applied_layout: None,
            personalization_hash: None,
            chord: Default::default(),
            key_repeats: KeyRepeatGuard::default(),
            composition: None,
            pointer: pointer::PointerState::default(),
            wheel_scroll: WheelScroll::default(),
            pending_resize_flush_at: None,
            resize_requests: Default::default(),
            next_resize_ticket: 0,
            clipboard: None,
            #[cfg(test)]
            captured_clipboard: None,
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
        self.refresh_tasks();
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
        // Mouse reports, IME, clipboard and direct input share the same gate.
        let target = match &cmd {
            UiCommand::SendInput { pane_id, .. }
            | UiCommand::SendTerminalText { pane_id, .. }
            | UiCommand::Paste { pane_id, .. } => Some(pane_id),
            UiCommand::PasteImage(upload) => Some(&upload.pane),
            _ => None,
        };
        if let Some(id) = target
            && (self.state.connection != ConnectionState::Connected
                || self.machines.input_blocked()
                || self.state.terminal_input_notice().is_some()
                || self
                    .state
                    .panes
                    .get(id)
                    .is_some_and(|pane| pane.in_copy_mode()))
        {
            return false;
        }
        self.bridge.as_ref().is_some_and(|bridge| bridge(cmd))
    }

    fn expire_toast_if_due(&mut self, now: Instant) {
        let changed = self.state.update_workspace_toast(now, TOAST_TTL);
        if self.state.show_next_inbox_alert() || changed {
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

    fn sidebar_list(&self) -> Option<std::sync::Arc<daedalus_ui::sidebar_content::SidebarContent>> {
        self.compute_current_layout()?.sidebar_content
    }

    fn reveal_active_workspace(&mut self) {
        use daedalus_ui::sidebar_content::SidebarRow;
        if let Some(list) = self.sidebar_list()
            && let Some(index) = list.rows.iter().position(|row| matches!(row,
                SidebarRow::Workspace(i) if Some(self.state.workspaces[*i].id) == self.state.active_workspace_id))
        {
            self.state.sidebar.scroll = list.reveal(index);
        }
    }

    fn ensure_active_workspace_panes(&mut self) {
        // Selecting a workspace after a restart must leave its offers dormant.
        if !self.state.daemon_features.recovery && self.state.remote_host.is_none() {
            self.start_default_panes();
        }
    }

    fn start_default_panes(&mut self) {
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
                if let Some(prompt) = &self.state.local_prompt.prompt {
                    self.decide_local_action(prompt.approval_id, approved);
                }
            }
            UiAction::FocusLocalAction(approve) => {
                if self.state.local_prompt.prompt.is_some() {
                    self.state.local_prompt.approve_focused =
                        approve.unwrap_or(!self.state.local_prompt.approve_focused);
                    self.request_redraw();
                }
            }
            UiAction::ActivateLocalAction => {
                if let Some(prompt) = &self.state.local_prompt.prompt {
                    self.decide_local_action(
                        prompt.approval_id,
                        self.state.local_prompt.approve_focused,
                    );
                }
            }
            UiAction::ScrollLocalAction(lines) => self.scroll_local_prompt(lines),
            UiAction::FocusRole(role) => {
                self.state.focus_role_shortcut(role);
                self.claim_focused_terminal_size();
                if self.state.zoomed() {
                    self.schedule_resize_flush();
                }
                self.request_redraw();
            }
            UiAction::SwapDir(dir) => self.swap_direction(dir),
            UiAction::FocusDir(dir) => {
                if self.state.task().is_some() && self.state.zoomed() {
                    return;
                }
                let stacked = self
                    .compute_current_layout()
                    .is_some_and(|layout| layout.stacked);
                self.state.focus_direction(dir, stacked);
                self.claim_focused_terminal_size();
                if self.state.zoomed() {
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
                self.state.toggle_zoom();
                self.sync_divider_layout();
                if self.state.task().is_none() {
                    self.save_workbench_layout();
                }
                self.schedule_resize_flush();
                self.request_redraw();
            }
            UiAction::ToggleSidebar => {
                if let Some(layout) = self.compute_current_layout() {
                    let visible = layout.sidebar.is_none();
                    self.state.sidebar.override_panel = Some(visible);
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
            UiAction::OpenInbox => self.open_inbox(),
            UiAction::JumpAgent(jump) => self.jump_agent(jump),
            UiAction::OpenInboxRow(key) => self.open_inbox_row(key),
            UiAction::PinInbox => self.inbox_shortcut(true),
            UiAction::ReadInbox => self.inbox_shortcut(false),
            UiAction::ToggleAgentBoard => {
                self.activate_agent_board(daedalus_ui::agent_board::Action::Toggle)
            }
            UiAction::AgentBoard(action) => {
                if !daedalus_ui::agent_board::is_visible(&self.state) {
                    self.activate_agent_board(daedalus_ui::agent_board::Action::Toggle);
                }
                self.activate_agent_board(action);
            }
            UiAction::OpenFiles => self.open_review(daedalus_ui::state::FileChoice::List(None, 0)),
            UiAction::OpenChanges => self.open_review(daedalus_ui::state::FileChoice::Changes),
            UiAction::OpenWorkspaceActivity => {
                if let Some(workspace) = self.state.active_workspace_id {
                    self.open_workspace_activity(workspace);
                }
            }
            UiAction::OpenSessions => self.open_sessions(),
            UiAction::RunCargo(preset) => self.run_cargo_preset(preset),
            UiAction::WorkspaceSettings => self.open_workspace_settings(),
            UiAction::OpenWorkspaceSharing(workspace) => self.open_workspace_sharing(workspace),
            UiAction::OpenMachines => self.open_machines(),
            UiAction::ClientUpdate(command) => self.update_command(command),
            UiAction::ReleaseNotes(lines) => self.navigate_release_notes(lines),
            UiAction::TestDesktopNotification => self.test_notification(),
            UiAction::LocalPlugins => self.open_plugins(),
            UiAction::ReloadPersonalization => self.reload_personalization(),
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
            UiAction::StopWorkspace => self.stop_active_workspace(),
            UiAction::WorkspaceStop(action) => self.stop_workspace_action(action),
            UiAction::OpenRecovery => self.open_recovery(),
            UiAction::StartWorkspace => self.start_active_workspace(),
            UiAction::ToggleWorkspaceRunning => {
                if self.state.active_startable_workspace().is_some() {
                    self.start_active_workspace();
                } else {
                    self.stop_active_workspace();
                }
            }
            UiAction::MoveProject { up } => self.move_project(up),
            UiAction::SelectWorkspace(id) => self.activate_workspace(id),
            UiAction::CloseWorkspaceFromSidebar(id) => self.open_close_modal_for_workspace(id),
            UiAction::ShowImagePreview => self.activate_session(HitTarget::SelectImageTab),
            UiAction::CopySelection => self.copy_focused_selection(),
            UiAction::PasteClipboard => self.paste_clipboard_to_focused(),
            UiAction::ForwardFailureToAgent => self.forward_runner_failure_to_agent(),
            UiAction::FailureRecipientConfirm => {
                if let Some(choices) = self.state.take_failure_recipients() {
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
                            Err(message) => self.state.settings.show_error(message),
                        }
                    } else if let Err(message) = self.send_failure_to_recipient(choices) {
                        self.show_toast(message, true);
                    }
                }
                self.request_redraw();
            }
            UiAction::FailureRecipientCancel => {
                self.state.close_failure_recipients();
                self.request_redraw();
            }
            UiAction::FontZoomIn => self.apply_font_size_delta(1.0),
            UiAction::FontZoomOut => self.apply_font_size_delta(-1.0),
            UiAction::FontZoomReset => {
                self.set_font_size(self.ui_config.terminal_style(self.state.zoomed()).size)
            }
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
            | UiAction::WorktreeTargetSetText(_, _)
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
            | UiAction::CloseModalToggleTeamWorktrees
            | UiAction::CloseModalMember(_)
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
                if let Some(tab) = &mut self.state.image_preview.current {
                    tab.selected = true;
                }
                self.request_redraw();
            }
            HitTarget::CloseImageTab => {
                self.state.image_preview.current = None;
                self.state.image_preview.pending = None;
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
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if args.update_protocol {
        println!("{}", daedalus_proto::actions::VERSION);
        return Ok(());
    }
    let tokens = host_runtime::take_tokens();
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
    let _capture_server = window_capture::start(proxy.clone())
        .map_err(|error| tracing::warn!(%error,"Window capture unavailable"))
        .ok();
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
    app.machines.tokens = tokens;
    for spec in args.temporary_profile {
        app.machines.add_temporary(&spec)?;
    }
    app.poll_updates();
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod controller_tests;
