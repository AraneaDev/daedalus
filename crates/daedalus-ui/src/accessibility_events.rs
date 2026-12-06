use super::{DaedalusApp, accessibility};
use accesskit::ActionRequest;
use daedalus_ui::input::UiAction;

impl DaedalusApp {
    pub(super) fn handle_accessibility_event(&mut self, event: accesskit_winit::Event) {
        if self
            .window
            .as_ref()
            .is_some_and(|window| window.id() == event.window_id)
        {
            match event.window_event {
                accesskit_winit::WindowEvent::InitialTreeRequested => {
                    self.accessibility_active = true;
                    self.last_accessibility_tree = None;
                    self.terminal_controls.retire_widget_cells();
                }
                accesskit_winit::WindowEvent::AccessibilityDeactivated => {
                    self.accessibility_active = false;
                    self.last_accessibility_tree = None;
                    self.terminal_controls.retire_widget_cells();
                }
                accesskit_winit::WindowEvent::ActionRequested(request) => {
                    if self.accessibility_active {
                        self.route_accessibility_request(&request);
                    }
                }
            }
        }
    }

    fn route_accessibility_request(&mut self, request: &ActionRequest) {
        if self.handle_recap_accessibility(request) {
            return;
        }
        if self.state.active_overlay().is_none()
            && self
                .compute_current_layout()
                .is_some_and(|layout| self.handle_agent_board_accessibility(&layout, request))
        {
            return;
        }
        if let Some(action) = self.compute_current_layout().as_ref().and_then(|layout| {
            accessibility::divider_action(&self.state, layout, request, &self.terminal_controls)
        }) {
            self.handle_ui_action(action);
            return;
        }
        let geometry = self
            .viewport_metrics()
            .map(|metrics| (metrics.setup_review_modal(), metrics.scale_factor));
        if let Some(action) = accessibility::setup_action(&mut self.state, request, geometry) {
            self.handle_setup_action(action);
            return;
        }
        if let Some(target) =
            self.terminal_controls
                .action_with_layout(&self.state, request, || self.compute_current_layout())
        {
            self.activate_session(target);
            return;
        }
        if let Some(action) = accessibility::settings_action(&mut self.state, request) {
            self.handle_settings_action(action);
            return;
        }
        if self.viewport_metrics().is_some_and(|metrics| {
            accessibility::settings_scroll_action(
                &mut self.state,
                request,
                (
                    metrics.size.width as f32,
                    metrics.size.height as f32,
                    metrics.scale_factor,
                ),
            )
        }) {
            self.request_redraw();
            return;
        }
        if let Some(action) = accessibility::workspace_action(&mut self.state, request) {
            self.handle_workspace_form(action);
            return;
        }
        if let Some(action) = self
            .terminal_controls
            .choice_action(&mut self.state, request)
        {
            if action == UiAction::Ignore {
                self.request_redraw();
            } else {
                self.handle_ui_action(action);
            }
            return;
        }
        if let Some(action) = accessibility::action(&self.state, request, &self.terminal_controls) {
            self.handle_ui_action(action);
        }
    }
}
