use super::{AppEvent, DaedalusApp, EventLoopProxySink, TOAST_TTL, WheelScroll, accessibility};
use daedalus_ui::bridge::{DaemonBridge, UiCommand};
use daedalus_ui::input::KeyRepeatGuard;
use daedalus_ui::renderer::{FrameStatus, GpuRenderer, RenderError};
use daedalus_ui::state::ActiveOverlay;
use daedalus_ui::theme::Theme;
use std::sync::Arc;
use std::time::Instant;
use tracing::{error, warn};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

const INITIAL_WINDOW_WIDTH: f64 = 1440.0;
const INITIAL_WINDOW_HEIGHT: f64 = 900.0;

impl ApplicationHandler<AppEvent> for DaedalusApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let Some(proxy) = self.proxy.as_ref() else {
            return;
        };
        let attrs = Window::default_attributes()
            .with_visible(false)
            .with_title("Daedalus Workbench")
            .with_inner_size(LogicalSize::new(
                INITIAL_WINDOW_WIDTH,
                INITIAL_WINDOW_HEIGHT,
            ));

        #[cfg(any(windows, target_os = "linux"))]
        let attrs = {
            let icon = winit::window::Icon::from_rgba(
                include_bytes!("../../../packaging/window-icon.rgba").to_vec(),
                64,
                64,
            )
            .expect("embedded 64px Daedalus window icon");
            #[cfg(windows)]
            {
                use winit::platform::windows::WindowAttributesExtWindows;
                attrs
                    .with_window_icon(Some(icon.clone()))
                    .with_taskbar_icon(Some(icon))
            }
            #[cfg(target_os = "linux")]
            {
                use winit::platform::wayland::WindowAttributesExtWayland;
                attrs
                    .with_name("daedalus", "daedalus")
                    .with_window_icon(Some(icon))
            }
        };

        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                error!(error = %err, "failed to create window");
                event_loop.exit();
                return;
            }
        };
        self.accessibility = Some(accesskit_winit::Adapter::with_event_loop_proxy(
            event_loop,
            &window,
            proxy.clone(),
        ));
        window.set_ime_allowed(true);

        self.system_theme = window.theme();
        let theme_name = self.theme_preference.resolve(self.system_theme);
        self.ui_config.theme = theme_name;
        self.state.set_theme(theme_name);
        let mut theme = Theme::from_preset(theme_name);
        let style = self.ui_config.terminal_style(self.state.zoomed());
        if let Some(palette) = style.palette {
            theme.ansi_16 = palette;
        }
        let mut renderer =
            match GpuRenderer::new(Arc::clone(&window), theme, style.size, style.family) {
                Ok(r) => r,
                Err(err) => {
                    error!(error = %err, "failed to initialize GPU renderer");
                    event_loop.exit();
                    return;
                }
            };

        #[cfg(target_os = "linux")]
        super::preferences::portal::watch_system_theme(proxy.clone());
        window.set_visible(true);
        self.focused = window.has_focus();
        self.state.recap.focus(self.focused);
        window.request_redraw();
        self.window = Some(window);
        renderer.set_spacing(style.width, style.height);
        self.applied_layout = Some(self.state.zoomed());
        self.renderer = Some(renderer);
        self.start_machine_bridge();
        self.start_monitors();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::UpdateFinished(result) => self.update_finished(result),
            AppEvent::Capture(reply) => {
                if let Some(renderer) = self.renderer.as_mut()
                    && !self.occluded
                {
                    renderer.request_capture(reply);
                    self.request_redraw();
                } else {
                    let _ = reply.try_send(Err("Make this window visible and retry.".into()));
                }
            }
            AppEvent::ActivateAlert(key) => {
                self.activate_alert(key);
            }
            AppEvent::SoundPreviewFailed(generation, revision) => {
                if self.machines.generation == generation
                    && self.state.settings.open
                    && self.state.settings.revision() == revision
                {
                    self.state
                        .settings
                        .show_error("Cannot preview WAV. Check the file and audio player.");
                    self.request_redraw();
                }
            }
            AppEvent::CustomAlertFailed(message) => self.custom_alert_feedback(message, true),
            AppEvent::NotificationTestFailed => self.show_toast(
                "Desktop notifications unavailable. Check your notification settings.",
                true,
            ),
            AppEvent::Connection(id, connection) => self.begin_machine_connection(id, connection),
            AppEvent::BindCommands(id, tx) => self.bind_machine_queue(id, tx),
            AppEvent::Daemon(id, event) => self.route_machine_event(id, event),
            AppEvent::Servers(reply) => self.servers_finished(reply),
            AppEvent::Package(ticket, host, apply, result, daemon) => {
                self.package_finished(ticket, host, apply, result, daemon, Self::test_machine);
            }
            AppEvent::Monitor(id, snapshot) => {
                self.machine_update(id, snapshot);
            }
            #[cfg(target_os = "linux")]
            AppEvent::SystemTheme(theme) => {
                self.follow_system_theme(theme);
            }
            AppEvent::Accessibility(event) => {
                self.handle_accessibility_event(event);
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        if let (Some(adapter), Some(window)) = (&mut self.accessibility, &self.window) {
            adapter.process_event(window, &event);
        }
        match event {
            WindowEvent::CloseRequested => {
                // Shut down only the client bridge; leave `daedalusd` and running PTYs alive.
                self.shutdown_machines();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    if let (Some(window), Some(renderer)) =
                        (self.window.as_ref(), self.renderer.as_mut())
                    {
                        renderer.resize(size.width, size.height, window.scale_factor() as f32);
                    }
                    self.after_surface_resize();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let mut resized = false;
                if let (Some(window), Some(renderer)) =
                    (self.window.as_ref(), self.renderer.as_mut())
                {
                    let size = window.inner_size();
                    if size.width > 0 && size.height > 0 {
                        renderer.resize(size.width, size.height, scale_factor as f32);
                        resized = true;
                    }
                }
                if resized {
                    self.after_surface_resize();
                }
            }
            WindowEvent::ModifiersChanged(new_mods) => {
                self.modifiers = new_mods.state();
            }
            WindowEvent::ThemeChanged(theme) => self.follow_system_theme(Some(theme)),
            WindowEvent::Occluded(hidden) => {
                self.occluded = hidden;
                if hidden && let Some(renderer) = &mut self.renderer {
                    renderer.clear_inline_images();
                }
                self.sync_history_visit();
                self.state.recap.focus(self.focused && !hidden);
                if !hidden {
                    self.request_redraw();
                }
            }
            WindowEvent::Focused(true) => {
                self.focused = true;
                self.sync_history_visit();
                self.state.recap.focus(!self.occluded);
                self.request_redraw();
            }
            WindowEvent::Focused(false) => {
                self.focused = false;
                self.sync_history_visit();
                self.state.recap.focus(false);
                self.wheel_scroll = WheelScroll::default();
                self.modifiers = ModifiersState::empty();
                self.chord = Default::default();
                self.key_repeats = KeyRepeatGuard::default();
                // Losing focus ends pointer capture without committing a task edit.
                if self.pointer.task_preview().is_some() {
                    self.cancel_divider_drag();
                }
                self.pointer.cancel_order_drag();
                self.handle_left_mouse_up();
                self.handle_right_mouse_up();
                self.pointer.cancel_gestures();
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                if event.state == ElementState::Released {
                    self.key_repeats.release(event.physical_key);
                } else if is_synthetic {
                    self.key_repeats.suppress(event.physical_key);
                } else {
                    let logical = &event.logical_key;
                    // Option can turn a swap letter into a symbol on macOS.
                    #[cfg(target_os = "macos")]
                    let plain = {
                        use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
                        (self.state.active_overlay().is_none()
                            && self.modifiers
                                == (ModifiersState::SHIFT
                                    | ModifiersState::SUPER
                                    | ModifiersState::ALT))
                            .then(|| event.key_without_modifiers())
                    };
                    #[cfg(target_os = "macos")]
                    let logical = plain.as_ref().unwrap_or(logical);
                    self.key_pressed(
                        event.physical_key,
                        logical,
                        event.text.as_deref(),
                        event.repeat,
                    );
                }
            }
            WindowEvent::Ime(event) => self.handle_ime(event),
            WindowEvent::CursorLeft { .. } => self.leave_pointer(),
            WindowEvent::CursorMoved { position, .. } => {
                self.handle_cursor_moved(position.x as f32, position.y as f32);
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => {
                    self.chord = Default::default();
                    self.handle_left_mouse_down()
                }
                ElementState::Released => self.handle_left_mouse_up(),
            },
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Right,
                ..
            } => match state {
                ElementState::Pressed => {
                    self.chord = Default::default();
                    if let Some(metrics) = self.viewport_metrics() {
                        self.right_click_at(metrics);
                    }
                }
                ElementState::Released => self.handle_right_mouse_up(),
            },
            WindowEvent::MouseWheel { delta, phase, .. } => {
                if phase == TouchPhase::Started {
                    self.wheel_scroll = WheelScroll::default();
                }
                if phase != TouchPhase::Cancelled {
                    self.handle_mouse_wheel(delta);
                }
                if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                    self.wheel_scroll = WheelScroll::default();
                }
            }
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Preserve the reviewed rows until the user confirms or dismisses them.
        if Instant::now() >= self.machines.reload_at
            && self.state.action_palette.machine_picker.is_none()
        {
            self.read_personalization(false);
            self.reload_machines();
        }
        if self.updates.restarting {
            event_loop.exit();
            return;
        }
        self.poll_plugins();
        self.poll_updates();
        self.poll_workbench();
        if self
            .state
            .task_views
            .refresh_at
            .is_some_and(|due| due <= Instant::now())
        {
            self.refresh_tasks();
        }
        self.poll_agent_board(Instant::now());
        self.poll_inbox(Instant::now());
        self.sync_history_visit();
        if let Some(cmd) = self.history.request(Instant::now())
            && let UiCommand::ReadActivity { token, .. } = cmd
            && !self.send_command(cmd)
        {
            self.history.failed(token);
        }

        if let Some(cmd) = self.action_feed.request(Instant::now())
            && let UiCommand::ReadActionEvents { token, .. } = cmd
            && !self.send_command(cmd)
        {
            self.action_feed
                .received(token, Err("Daemon unavailable.".into()));
        }

        let now = Instant::now();
        let review_deadline = self.expire_machine_review(now);
        self.expire_toast_if_due(now);
        self.retarget_header_focus();
        let overlay = self.state.active_overlay();
        let layout =
            if self.accessibility_active && matches!(overlay, None | Some(ActiveOverlay::Search)) {
                self.compute_current_layout()
            } else {
                None
            };
        if self.accessibility_active
            && let Some(adapter) = &mut self.accessibility
            && let Some(window) = &self.window
        {
            let size = window.inner_size();
            let scale = window.scale_factor() as f32;
            let search_bar = layout.as_ref().and_then(|layout| {
                if overlay == Some(ActiveOverlay::Search) {
                    layout.terminal_search_bar(&self.state, scale)
                } else {
                    None
                }
            });
            let recap_targets = self.renderer.as_ref().map_or(&[][..], |renderer| {
                renderer.recap_targets(self.state.active_workspace_id)
            });
            self.terminal_controls
                .register_recap(&self.state, recap_targets);
            let tree = accessibility::workbench_tree_with_layout(
                &self.state,
                size.width as f32,
                size.height as f32,
                scale,
                &mut self.terminal_controls,
                search_bar,
                layout.as_ref(),
            );
            if self.last_accessibility_tree.as_ref() != Some(&tree) {
                adapter.update_if_active(|| {
                    self.last_accessibility_tree = Some(tree.clone());
                    tree
                });
            }
        }
        self.flush_due_resizes(false);
        self.retry_due_snapshots(now);

        let background_deadline = self.poll_background_machines(now);
        let alert_deadline = self.poll_alerts(now);
        let toast_deadline = self.state.workspace_toast_deadline(TOAST_TTL);

        let next_deadline = match (self.pending_resize_flush_at, toast_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let image_deadline = if self.occluded {
            None
        } else {
            self.renderer
                .as_mut()
                .and_then(|renderer| renderer.image_deadline(now))
        };
        if image_deadline.is_some_and(|deadline| deadline <= now) {
            self.request_redraw();
        }

        if let Some(deadline) = next_deadline
            .into_iter()
            .chain(image_deadline.filter(|deadline| *deadline > now))
            .chain(review_deadline)
            .chain(alert_deadline)
            .chain(background_deadline)
            .chain(self.plugins.deadline(now))
            .chain(self.updates.next_poll)
            .chain(self.state.task_views.refresh_at)
            .chain(
                self.state
                    .action_palette
                    .machine_picker
                    .is_none()
                    .then_some(self.machines.reload_at),
            )
            .chain(self.history.deadline())
            .chain(self.action_feed.deadline())
            .chain(self.workbench_sync.widget_refresh_at)
            .chain(self.agent_board_deadline())
            .chain(self.state.inbox.refresh_at)
            .chain(self.snapshot_retry_deadline())
            .min()
        {
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

impl DaedalusApp {
    fn after_surface_resize(&mut self) {
        self.reflow_file_preview();
        self.sync_divider_layout();
        self.reveal_active_workspace();
        self.reveal_setup_focus();
        self.schedule_resize_flush();
        self.request_redraw();
    }

    fn redraw(&mut self) {
        self.sync_terminal_style();
        self.sync_history_visit();
        self.expire_toast_if_due(Instant::now());
        self.flush_due_resizes(false);

        let Some(metrics) = self.viewport_metrics() else {
            return;
        };
        self.retarget_header_focus();
        let layout = self.layout_for(metrics);
        self.refresh_pointer_feedback(&layout, metrics);
        if self.pointer.hovered_url.is_none()
            && let Some(window) = &self.window
        {
            let title = self.state.window_title();
            if self.displayed_title != title {
                window.set_title(&title);
                self.displayed_title = title;
            }
        }
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        let frame = renderer.render(&self.state, &layout);
        // Every frame result follows text preparation, so the measured limit is fresh.
        self.state
            .local_prompt
            .set_scroll_limit(renderer.local_prompt_scroll_limit());
        let presented = matches!(
            frame,
            Ok(FrameStatus::Presented | FrameStatus::PresentedSuboptimal)
        );
        if presented && renderer.recap_visible(self.state.active_workspace_id) {
            self.history.presented();
        }
        match frame {
            Ok(FrameStatus::Presented | FrameStatus::Occluded) => {}
            Ok(FrameStatus::PresentedSuboptimal) | Err(RenderError::Reconfigure) => {
                if let Some(window) = self.window.as_ref() {
                    let size = window.inner_size();
                    if size.width > 0 && size.height > 0 {
                        renderer.resize(size.width, size.height, window.scale_factor() as f32);
                        window.request_redraw();
                    }
                }
            }
            Err(RenderError::Timeout) => {
                warn!("wgpu surface frame timed out");
            }
            Err(RenderError::Validation) => {
                warn!("wgpu surface validation error");
            }
        }
        if presented {
            self.record_painted_widget_footer(&layout);
            self.record_painted_terminal_tabs(&layout);
            self.record_painted_settings_controls(metrics);
            self.record_painted_setup_controls(metrics);
            self.record_painted_inbox(metrics);
            self.pointer.awaiting_paint = false;
            self.pointer.painted_machines = layout.machine_rail_targets();
            self.pointer.painted_rail = layout.agent_rail_targets();
            self.pointer.painted_alert = layout.banner.zip(self.state.toast.inbox_target.clone());
            self.pointer.painted_agent_board = self
                .state
                .active_workspace_id
                .zip(layout.agent_board.clone());
            self.show_upgrade_notes();
        }
    }
}

impl DaedalusApp {
    pub(super) fn start_machine_bridge(&mut self) {
        let Some(proxy) = self.proxy.as_ref() else {
            return;
        };
        let sink = Arc::new(EventLoopProxySink {
            proxy: proxy.clone(),
            generation: self.machines.generation,
            connection: None,
            active_workspace: Arc::clone(&self.bridge_active_workspace),
            default_agent: Arc::clone(&self.bridge_default_agent),
        });
        self.runtime = Some(DaemonBridge::start(self.config.clone(), sink));
    }
}
