use super::DaedalusApp;
use daedalus_proto::{PaneId, PaneRole};
use daedalus_ui::{
    bridge::{TerminalResizeOutcome, UiCommand},
    layout::{
        LayoutInput, Rect, TerminalTool, WorkspaceLayout, compute_board_canvas,
        compute_terminal_layout, persistence_notice_rect,
    },
    state::ConnectionState,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RESIZE_DEBOUNCE: Duration = Duration::from_millis(32);

#[derive(Clone, Copy)]
pub(super) struct ViewportMetrics {
    pub(super) size: winit::dpi::PhysicalSize<u32>,
    pub(super) scale_factor: f32,
    pub(super) cell: (f32, f32),
}

#[derive(Clone, Copy)]
pub(super) struct ResizeRequest {
    target: (u16, u16),
    ticket: u64,
    state: ResizeState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResizeState {
    Pending { retried: bool },
    Confirmed,
    Blocked,
    Retry,
}

impl ViewportMetrics {
    pub(super) fn setup_review_modal(&self) -> Rect {
        daedalus_ui::setup_review::modal_rect(
            self.size.width as f32,
            self.size.height as f32,
            self.scale_factor,
        )
    }
}

impl DaedalusApp {
    pub(super) fn claim_focused_terminal_size(&mut self) {
        self.state.clear_divider_focus();
        if self.state.terminal_resize_ownership
            && self.state.connection == ConnectionState::Connected
            && let Some(pane_id) = self.state.focused_pane_id()
            && self.send_command(UiCommand::ClaimTerminalSize(pane_id))
        {
            self.resize_requests.remove(&pane_id);
            self.schedule_resize_flush();
        }
    }

    pub(super) fn claim_visible_terminal_sizes(&mut self) {
        if !self.state.terminal_resize_ownership
            || self.state.connection != ConnectionState::Connected
        {
            return;
        }
        for role in [PaneRole::Agent, PaneRole::Service, PaneRole::Runner] {
            if let Some(pane_id) = self.state.pane_id_at(role)
                && self.send_command(UiCommand::ClaimTerminalSize(pane_id))
            {
                self.resize_requests.remove(&pane_id);
            }
        }
    }

    pub(super) fn schedule_resize_flush(&mut self) {
        self.pending_resize_flush_at = Some(Instant::now() + RESIZE_DEBOUNCE);
    }

    pub(super) fn has_top_banner(&self) -> bool {
        self.state.workspace_banner_allowed()
            && (self.state.connection != ConnectionState::Connected
                || self.state.toast.current.is_some()
                || (!self.state.has_input_overlay() && self.state.widget_action_in_view()))
    }

    fn persistence_notice(&self, bounds: Rect, scale: f32) -> Option<Rect> {
        self.state
            .persistence_warning()
            .map(|warning| persistence_notice_rect(bounds, scale, warning))
    }

    pub(super) fn viewport_metrics(&self) -> Option<ViewportMetrics> {
        let window = self.window.as_ref()?;
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return None;
        }
        Some(ViewportMetrics {
            size,
            scale_factor: window.scale_factor() as f32,
            cell: self.renderer.as_ref()?.cell_size(),
        })
    }

    pub(super) fn compute_current_layout(&self) -> Option<WorkspaceLayout> {
        Some(self.layout_for(self.viewport_metrics()?))
    }

    pub(super) fn workbench_geometry(
        &self,
        metrics: ViewportMetrics,
    ) -> (WorkspaceLayout, LayoutInput) {
        let ViewportMetrics {
            size,
            scale_factor,
            cell: (cell_w, cell_h),
        } = metrics;
        let footer_height = daedalus_ui::layout::CARGO_BAR_LOGICAL_HEIGHT * scale_factor;
        let widget_document = self
            .state
            .workbench
            .as_ref()
            .filter(|(id, state)| self.state.active_workspace_id == Some(*id) && state.revision > 0)
            .map(|(_, state)| &state.document)
            .filter(|document| document.widgets.iter().any(|widget| widget.pinned));
        let cargo_presets = daedalus_ui::assignments::CargoPreset::ALL
            .map(|preset| self.state.cargo_preset_visible(preset));
        let cargo = cargo_presets.contains(&true);
        let board_open = daedalus_ui::agent_board::is_visible(&self.state);
        let show_footer = !board_open
            && (cargo || widget_document.is_some())
            && size.height as f32 >= footer_height * 5.;
        let width = size.width as f32;
        let full_height = size.height as f32;
        let header = (40. * scale_factor).min(full_height / 3.);
        let task_height = if !board_open && self.state.tasks().is_some() {
            (32. * scale_factor).min(full_height / 5.)
        } else {
            0.
        };
        let footer = if show_footer { footer_height } else { 0. };
        let notice_bounds = Rect::new(
            0.,
            header + task_height,
            width,
            (full_height - header - task_height - footer - 1.).max(0.),
        );
        let notice = self.persistence_notice(notice_bounds, scale_factor);
        let content_top = notice.map_or(header + task_height, |rect| rect.bottom());
        let height = (full_height - content_top - footer).max(1.);
        let input = LayoutInput {
            window_w: width,
            window_h: height,
            scale_factor,
            cell_w,
            cell_h,
            sidebar_override: self.state.sidebar.override_panel,
            has_top_banner: self.has_top_banner(),
            zoomed: self.state.zoomed() && !board_open,
            focused_role: self.state.focused_role,
            runner_has_failure: self.state.runner_has_failure(),
        };
        let mut layout = if board_open {
            let (mut layout, mut canvas) = compute_board_canvas(&input);
            canvas.y += content_top;
            layout.agent_board = Some(daedalus_ui::agent_board::layout(
                &self.state,
                canvas,
                scale_factor,
            ));
            layout
        } else {
            compute_terminal_layout(&input, &self.pointer.splits, |position| {
                self.state
                    .pane_at(position)
                    .map_or((position, false), |pane| {
                        (pane.summary.role, pane.summary.has_failure_trace)
                    })
            })
        };
        if self.ui_config.alerts.top
            && self.state.toast.inbox_target.is_some()
            && let Some(banner) = &mut layout.banner
        {
            banner.y = banner.y.min(8. * scale_factor);
        }
        if self.state.toast.current.is_none()
            && self.state.connection == ConnectionState::Connected
            && !self.state.has_input_overlay()
            && self.state.widget_action_in_view()
            && let Some(banner) = &mut layout.banner
        {
            let width = banner.width.min(208. * scale_factor);
            banner.x = banner.right() - width;
            banner.width = width;
        } else if self.state.connection == ConnectionState::Connected
            && self.state.toast.widget_level.is_some()
            && let Some((text, ..)) = &self.state.toast.current
            && let Some(banner) = &mut layout.banner
        {
            let width = ((unicode_width::UnicodeWidthStr::width(text.as_str()) as f32 * 7.8 + 41.)
                * scale_factor)
                .min(banner.width);
            banner.x = banner.right() - width;
            banner.width = width;
        }
        if task_height > 0. {
            layout.place_task_tabs(
                &self.state,
                Rect::new(0., header, width, task_height),
                scale_factor,
            );
            layout.place_task_panes(&self.state, &input, self.pointer.task_preview());
        }
        layout.persistence_notice = notice;
        if header > 0. {
            layout.workspace_header = Some(Rect::new(0., 0., width, header));
            layout.empty_workspace_header = self.state.active_workspace_id.is_none();
        }
        if content_top > 0. {
            let shift = |rect: &mut Rect| rect.y += content_top;
            for rect in [
                &mut layout.sidebar,
                &mut layout.sidebar_toggle,
                &mut layout.banner,
                &mut layout.compact_recap,
            ]
            .into_iter()
            .flatten()
            {
                shift(rect);
            }
            for handle in &mut layout.task_dividers {
                shift(&mut handle.bounds);
                if !handle.divider.is_column() {
                    handle.origin += content_top;
                    handle.center += content_top;
                }
            }
            for pane in &mut layout.panes {
                shift(&mut pane.outer);
                shift(&mut pane.header);
                shift(&mut pane.viewport);
                if let Some(rect) = &mut pane.action_pill {
                    shift(rect);
                }
            }
        }
        if show_footer {
            let bar = Rect::new(0., content_top + height, width, footer_height);
            if cargo {
                layout.cargo_bar = Some(bar);
                layout.cargo_presets = cargo_presets;
            }
            if let Some(document) = widget_document {
                layout.set_widget_footer(bar, document, &self.state.widget_results, scale_factor);
            }
        }
        (layout, input)
    }

    fn decorate_terminal_layout(&self, layout: &mut WorkspaceLayout, metrics: ViewportMetrics) {
        let scale_factor = metrics.scale_factor;
        let role = self.state.focused_role;
        let focused_pane = self.state.pane_at(role);
        let agent_badge = |layout: &WorkspaceLayout| {
            if self.state.zoomed() {
                return None;
            }
            let status =
                daedalus_ui::state::inbox::InboxStatus::from_summary(&focused_pane?.summary)?;
            daedalus_ui::presentation::pane_agent_status_rect(
                layout.pane(role)?,
                status.header_label(),
                scale_factor,
            )
        };
        if let Some(pane) = focused_pane {
            let mut tools = vec![TerminalTool::Find, TerminalTool::Older];
            if !pane.follows_live() || pane.requested_scroll_offset != 0 {
                tools.push(TerminalTool::Live);
            }
            tools.extend([TerminalTool::Actions, TerminalTool::TakeSize]);
            let badge_width = agent_badge(layout).map_or(0., |rect| rect.width + 4. * scale_factor);
            layout.set_terminal_tools(role, &tools, badge_width, scale_factor);
        }
        if self.state.workspaces.is_empty() {
            for pane in &mut layout.panes {
                pane.action_pill = None;
            }
        }
        if self.state.image_preview_tab().is_some() {
            let badge = agent_badge(layout);
            layout.place_preview_tab(role, badge, scale_factor);
        }
        if self.state.zoomed()
            && let Some(ws) = self.state.active_workspace()
        {
            let entries = self.state.visible_terminal_tabs(ws);
            layout.set_named_tabs(
                &entries,
                self.state.focused_pane_id(),
                self.state.terminal_tab_offset(),
                scale_factor,
            );
            let repeats_failed_tab =
                self.state
                    .pane_id_for_role(PaneRole::Runner)
                    .is_some_and(|runner| {
                        // Keep terminal size independent of manual tab scrolling.
                        entries.iter().enumerate().any(|(index, (id, label))| {
                            *id == runner
                                && layout.terminal_tab_visible_on_selection(index)
                                && self.state.runner_summary_duplicates_tab(runner, label)
                        })
                    });
            let roles: Vec<_> = [PaneRole::Service, PaneRole::Runner]
                .into_iter()
                .filter(|&role| {
                    self.state.widget_present(role)
                        && (role != PaneRole::Runner || !repeats_failed_tab)
                })
                .collect();
            layout.reserve_insights(&roles, scale_factor, metrics.cell.1);
        }
        if !self.state.zoomed()
            && let Some(ws) = self.state.active_workspace()
        {
            let badge = agent_badge(layout);
            layout.set_split_named_tabs(
                role,
                &self.state.visible_terminal_tabs(ws),
                self.state.focused_pane_id(),
                badge,
                self.state.terminal_tab_offset(),
                scale_factor,
            );
        }
        if self.state.image_preview_selected() {
            layout.close_tab = None;
            layout.terminal_tools.clear();
        }
        for pane in &mut layout.panes {
            if self.state.pane_at(pane.role).is_some() {
                pane.reserve_terminal_footer(scale_factor, metrics.cell);
            }
        }
    }

    pub(super) fn layout_for(&self, metrics: ViewportMetrics) -> WorkspaceLayout {
        let scale_factor = metrics.scale_factor;
        let (mut layout, _) = self.workbench_geometry(metrics);
        if layout.agent_board.is_none() {
            self.decorate_terminal_layout(&mut layout, metrics);
        }
        if let Some(sidebar) = layout.sidebar {
            use daedalus_ui::sidebar_content::{SidebarContent, SidebarPanel, SidebarRow};
            let recent = self
                .state
                .active_workspace_id
                .filter(|_| self.state.sidebar.panels[SidebarPanel::RecentActions.index()])
                .map_or_else(Vec::new, |id| self.action_feed.sidebar_rows(id));
            let mut list =
                SidebarContent::for_workbench(&self.state, sidebar, scale_factor, recent);
            if self.state.connection == ConnectionState::Connected
                && let Some(workspace) = self.state.active_workspace_id
            {
                let sharing = self.state.daemon_features.workbench;
                let activity = self.state.daemon_features.workspace_activity;
                let controls = usize::from(sharing) + usize::from(activity);
                let gap = 3. * scale_factor;
                let width = 24. * scale_factor;
                if controls > 0 && list.new_worktree.height >= 20. * scale_factor {
                    let extra = controls as f32 * (width + gap);
                    let reduction =
                        ((list.new_worktree.right() + extra - sidebar.right()).max(0.)) / 2.;
                    if reduction < list.new_worktree.width {
                        list.new_workspace.width -= reduction;
                        list.new_worktree.x -= reduction;
                        list.new_worktree.width -= reduction;
                        let button = list.new_worktree;
                        let x = button.right() + gap;
                        if sharing {
                            layout.sidebar_sharing =
                                Some((workspace, Rect::new(x, button.y, width, button.height)));
                        }
                        if activity {
                            let x = x + if sharing { width + gap } else { 0. };
                            layout.sidebar_activity =
                                Some((workspace, Rect::new(x, button.y, width, button.height)));
                        }
                    }
                }
            }
            for (row, rect) in list.rows[list.visible.clone()].iter().zip(&list.rects) {
                if let SidebarRow::Workspace(index) = row {
                    let ws = &self.state.workspaces[*index];
                    if self.state.sidebar_failed_runner(ws).is_some()
                        && let Some(bounds) =
                            daedalus_ui::layout::sidebar_failed_run_rect(*rect, scale_factor)
                                .intersection(list.viewport)
                    {
                        layout.failed_run_buttons.push((ws.id, bounds));
                    }
                }
            }
            layout.sidebar_content = Some(Arc::new(list));
        }
        if self.state.connection == ConnectionState::Connected
            && self.state.active_workspace_id.is_some()
        {
            layout.enable_launch_button(scale_factor);
        }
        if self.state.active_test_workspace().is_some() {
            layout.enable_run_tests(scale_factor);
        }
        if self.state.active_workspace_id.is_some()
            && layout.workspace_toolbar(scale_factor).is_none()
        {
            layout.enable_layout_button(scale_factor);
        }
        layout
    }

    pub(super) fn flush_due_resizes(&mut self, force: bool) {
        if !force {
            let Some(deadline) = self.pending_resize_flush_at else {
                return;
            };
            if Instant::now() < deadline {
                return;
            }
        }
        self.pending_resize_flush_at = None;
        if self.state.connection != ConnectionState::Connected {
            return;
        }

        let Some(layout) = self.compute_current_layout() else {
            return;
        };

        self.resize_panes(&layout);
    }

    pub(super) fn resize_panes(&mut self, layout: &WorkspaceLayout) {
        let mut desired = Vec::new();
        for pane_rect in &layout.panes {
            let Some(pane_id) = self.state.pane_id_at(pane_rect.role) else {
                continue;
            };
            if let Some(pane) = self.state.panes.get_mut(&pane_id) {
                pane.set_rendered_size(pane_rect.cols, pane_rect.rows);
            }
            self.request_scrollback_if_needed(pane_id);
            desired.push((pane_id, (pane_rect.cols.max(1), pane_rect.rows.max(1))));
        }

        self.resize_requests.retain(|pane_id, request| {
            request.state != ResizeState::Retry
                || desired.iter().any(|(current, _)| pane_id == current)
        });
        for (pane_id, target) in desired {
            let retried = match self.resize_requests.get(&pane_id) {
                Some(request) if matches!(request.state, ResizeState::Pending { .. }) => continue,
                Some(request) if request.target == target => {
                    if request.state != ResizeState::Retry {
                        continue;
                    }
                    true
                }
                _ => false,
            };
            self.next_resize_ticket = self.next_resize_ticket.wrapping_add(1);
            let ticket = self.next_resize_ticket;
            if self.send_command(UiCommand::ResizePane {
                pane_id,
                cols: target.0,
                rows: target.1,
                ticket,
            }) {
                self.resize_requests.insert(
                    pane_id,
                    ResizeRequest {
                        target,
                        ticket,
                        state: ResizeState::Pending { retried },
                    },
                );
            }
        }
    }

    pub(super) fn terminal_resize_finished(
        &mut self,
        pane_id: PaneId,
        ticket: u64,
        outcome: TerminalResizeOutcome,
    ) {
        let Some(request) = self
            .resize_requests
            .get_mut(&pane_id)
            .filter(|request| request.ticket == ticket)
        else {
            return;
        };
        let ResizeState::Pending { retried } = request.state else {
            return;
        };
        request.state = match outcome {
            TerminalResizeOutcome::Confirmed => ResizeState::Confirmed,
            TerminalResizeOutcome::Passive => ResizeState::Blocked,
            TerminalResizeOutcome::Failed {
                retryable: true, ..
            } if !retried => ResizeState::Retry,
            TerminalResizeOutcome::Failed { message, .. } => {
                request.state = ResizeState::Blocked;
                self.show_toast(message, true);
                self.schedule_resize_flush();
                return;
            }
        };
        // Geometry may have changed while an earlier request was pending. Read
        // the current visible layout before dispatching a retry or a new size.
        self.schedule_resize_flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::{TerminalControls, workbench_tree_with_layout};
    use crate::{BridgeConfig, UiConfig};
    use accesskit::{Action, ActionRequest, Role, TreeId};
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetDefinition, WidgetDisplay, WidgetElement, WidgetInstance,
        WidgetResult, WidgetSnapshot, WorkbenchState, WorkspaceDocument,
    };
    use daedalus_proto::{StatusLevel, WorkspaceId};
    use daedalus_ui::layout::{HitTarget, hit_test};
    use std::path::Path;

    fn app_with_composed_footer(profile: &Path) -> DaedalusApp {
        let mut app = DaedalusApp::new(
            BridgeConfig {
                socket_path: profile.join("daemon.sock"),
                auth_token: None,
                initial_dir: profile.into(),
                default_agent: Default::default(),
                bootstrap_explicit_dir: false,
                auto_spawn_daemon: false,
            },
            UiConfig::default(),
            None,
            &profile.join("profile.toml"),
            None,
        );
        let workspace = WorkspaceId::new();
        app.state.active_workspace_id = Some(workspace);
        app.state.workspace_list_loaded = true;
        let mut document = WorkspaceDocument::new("Build".into());
        document.widgets.push(WidgetInstance {
            id: "build".into(),
            name: "Build pipeline".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                display: WidgetDisplay {
                    elements: vec![
                        WidgetElement::Label {
                            text: "Build pipeline".into(),
                        },
                        WidgetElement::Button {
                            action: "test".into(),
                        },
                        WidgetElement::Status,
                        WidgetElement::Button {
                            action: "deploy".into(),
                        },
                    ],
                    ..Default::default()
                },
                actions: [("test", "Run tests"), ("deploy", "Open service results")]
                    .into_iter()
                    .map(|(id, label)| NamedAction {
                        id: id.into(),
                        label: label.into(),
                        action: WidgetAction::Terminal {
                            role: PaneRole::Runner,
                        },
                    })
                    .collect(),
                ..Default::default()
            }),
        });
        app.state.workbench = Some((
            workspace,
            WorkbenchState {
                revision: 1,
                document,
                repo_baseline: None,
            },
        ));
        app
    }

    fn layout_at(app: &DaedalusApp, width: f32, scale: f32) -> WorkspaceLayout {
        app.layout_for(ViewportMetrics {
            size: ((width * scale) as u32, (500. * scale) as u32).into(),
            scale_factor: scale,
            cell: (8. * scale, 16. * scale),
        })
    }

    #[test]
    fn composed_footer_expands_for_distinct_actions_and_collapses_to_details() {
        let profile = tempfile::tempdir().unwrap();
        let app = app_with_composed_footer(profile.path());
        for scale in [1., 2.] {
            let wide = layout_at(&app, 800., scale);
            let targets = |layout: &WorkspaceLayout| {
                let bounds = layout.widget_buttons[0].1;
                (bounds.x as u32..bounds.right() as u32)
                    .map(|x| {
                        hit_test(
                            layout,
                            0,
                            scale,
                            8. * scale,
                            16. * scale,
                            x as f32,
                            bounds.y + bounds.height * 0.5,
                        )
                    })
                    .collect::<Vec<_>>()
            };
            assert!(wide.widget_buttons[0].1.width > 190. * scale);
            let wide_hits = targets(&wide);
            let first = wide_hits.iter().position(|hit| {
                *hit == HitTarget::WidgetElementAction {
                    widget: 0,
                    element: 1,
                }
            });
            let second = wide_hits.iter().position(|hit| {
                *hit == HitTarget::WidgetElementAction {
                    widget: 0,
                    element: 3,
                }
            });
            assert!(matches!((first, second), (Some(a), Some(b)) if a < b));
            assert!(
                targets(&layout_at(&app, 240., scale))
                    .iter()
                    .all(|hit| *hit == HitTarget::CustomWidget(Some(0)))
            );
        }
    }

    #[test]
    fn composed_footer_accesskit_buttons_match_pointer_bounds_and_expire_when_collapsed() {
        use daedalus_proto::workbench::{WidgetResult, WidgetSnapshot};

        let profile = tempfile::tempdir().unwrap();
        let mut app = app_with_composed_footer(profile.path());
        app.state.widget_results.push(WidgetSnapshot {
            workbench_revision: None,
            id: "build".into(),
            result: WidgetResult {
                label: "Ready".into(),
                level: daedalus_proto::StatusLevel::Ok,
                details: Vec::new(),
                observed_keys: Default::default(),
                element_values: Default::default(),
            },
        });
        let mut controls = TerminalControls::default();
        let wide = layout_at(&app, 800., 1.);
        let tree = workbench_tree_with_layout(
            &app.state,
            800.,
            500.,
            1.,
            &mut controls,
            None,
            Some(&wide),
        );
        let buttons = [("Run tests", 1), ("Open service results", 3)].map(|(label, index)| {
            let (id, button) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label))
                .unwrap();
            assert_eq!(button.role(), Role::Button);
            let rect = wide.widget_row(Some(0)).unwrap().cells[index].bounds;
            let button_bounds = button.bounds().unwrap();
            assert_eq!(
                (button_bounds.x0, button_bounds.x1),
                (f64::from(rect.x), f64::from(rect.right()))
            );
            let click = ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: *id,
                data: None,
            };
            assert_eq!(
                controls.action_with_layout(&app.state, &click, || Some(wide.clone())),
                Some(HitTarget::WidgetElementAction {
                    widget: 0,
                    element: index
                })
            );
            click
        });

        let narrow = layout_at(&app, 240., 1.);
        for request in &buttons {
            assert_eq!(
                controls.action_with_layout(&app.state, request, || Some(narrow.clone())),
                None,
                "a click queued before the resized tree is published must not activate a hidden button",
            );
        }
        let tree = workbench_tree_with_layout(
            &app.state,
            240.,
            500.,
            1.,
            &mut controls,
            None,
            Some(&narrow),
        );
        assert!(tree.nodes.iter().any(|(_, node)| node.label()
            == Some("Open Build pipeline widget")
            && node.description() == Some("OK · Ready")));
        for request in buttons {
            assert!(!tree.nodes.iter().any(|(id, _)| *id == request.target_node));
            assert_eq!(
                controls.action_with_layout(&app.state, &request, || Some(narrow.clone())),
                None
            );
        }
    }

    #[test]
    fn composed_footer_exposes_implicit_status_without_shifting_action_indices() {
        let profile = tempfile::tempdir().unwrap();
        let mut app = app_with_composed_footer(profile.path());
        let (_, workbench) = app.state.workbench.as_mut().unwrap();
        let definition = workbench.document.widgets[0].definition.as_mut().unwrap();
        assert_eq!(definition.display.elements.remove(2), WidgetElement::Status);
        app.state.widget_results.push(WidgetSnapshot {
            workbench_revision: None,
            id: "build".into(),
            result: WidgetResult {
                label: "Needs review".into(),
                level: StatusLevel::Warn,
                details: Vec::new(),
                observed_keys: Default::default(),
                element_values: Default::default(),
            },
        });

        let mut controls = TerminalControls::default();
        for width in [800., 240.] {
            let layout = layout_at(&app, width, 1.);
            let tree = workbench_tree_with_layout(
                &app.state,
                width,
                500.,
                1.,
                &mut controls,
                None,
                Some(&layout),
            );
            if width == 800. {
                let (status_id, status) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == Role::Status
                            && node.label() == Some("Warning · Needs review")
                    })
                    .unwrap();
                let row = layout.widget_row(Some(0)).unwrap();
                let label = &row.cells[0];
                assert_eq!(label.text, "Build pipeline");
                assert!(status.bounds().unwrap().x1 <= f64::from(label.bounds.x));
                let (_, group) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == Role::Group && node.label() == Some("Build pipeline")
                    })
                    .unwrap();
                assert_eq!(group.children()[1], *status_id);
                let (id, _) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some("Open service results"))
                    .unwrap();
                let click = ActionRequest {
                    action: Action::Click,
                    target_tree: TreeId::ROOT,
                    target_node: *id,
                    data: None,
                };
                assert_eq!(
                    controls.action_with_layout(&app.state, &click, || Some(layout.clone())),
                    Some(HitTarget::WidgetElementAction {
                        widget: 0,
                        element: 2,
                    })
                );
            } else {
                assert!(tree.nodes.iter().any(|(_, node)| {
                    node.label() == Some("Open Build pipeline widget")
                        && node.description() == Some("Warning · Needs review")
                }));
            }
        }
    }

    #[test]
    fn footer_accesskit_exposes_only_visible_pinned_widgets() {
        let profile = tempfile::tempdir().unwrap();
        let mut app = app_with_composed_footer(profile.path());
        let (_, workbench) = app.state.workbench.as_mut().unwrap();
        let mut action = workbench.document.widgets[0].clone();
        action.id = "release".into();
        action.name = "Release checks".into();
        let definition = action.definition.as_mut().unwrap();
        definition.display.elements.clear();
        definition.display.primary_action = Some("test".into());
        definition.actions[0].label = "Run release checks".into();
        workbench.document.widgets.push(action.clone());
        action.id = "extra".into();
        action.name = "Extra widget".into();
        action.definition = Some(WidgetDefinition::default());
        workbench.document.widgets.push(action.clone());
        action.id = "unpinned".into();
        action.name = "Manual report".into();
        action.pinned = false;
        workbench.document.widgets.push(action);

        let mut controls = TerminalControls::default();
        let render = |width, controls: &mut TerminalControls, layout: &WorkspaceLayout| {
            workbench_tree_with_layout(&app.state, width, 500., 1., controls, None, Some(layout))
        };
        let wide = layout_at(&app, 800., 1.);
        let wide_tree = render(800., &mut controls, &wide);
        let (id, _) = wide_tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Run release checks"))
            .expect("pinned action is visible");
        let click = ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: *id,
            data: None,
        };
        assert_eq!(
            controls.action_with_layout(&app.state, &click, || Some(wide.clone())),
            Some(HitTarget::CustomWidget(Some(1)))
        );

        let narrow = layout_at(&app, 270., 1.);
        assert!(
            narrow
                .widget_buttons
                .iter()
                .any(|(index, _)| index.is_none())
        );
        assert!(
            !narrow
                .widget_buttons
                .iter()
                .any(|(index, _)| *index == Some(1))
        );
        assert_eq!(
            controls.action_with_layout(&app.state, &click, || Some(narrow.clone())),
            None,
            "a queued click must not run a primary action hidden by overflow",
        );

        let narrow_tree = render(270., &mut controls, &narrow);
        assert!(
            narrow_tree
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("More widgets"))
        );
        assert!(
            !narrow_tree
                .nodes
                .iter()
                .any(|(id, _)| *id == click.target_node)
        );
        for tree in [wide_tree, narrow_tree] {
            assert!(
                !tree
                    .nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some("Open Manual report widget"))
            );
        }
    }

    #[test]
    fn composed_footer_accesskit_buttons_expire_across_an_overlay() {
        let profile = tempfile::tempdir().unwrap();
        let mut app = app_with_composed_footer(profile.path());
        let mut controls = TerminalControls::default();
        let wide = layout_at(&app, 800., 1.);
        let tree = workbench_tree_with_layout(
            &app.state,
            800.,
            500.,
            1.,
            &mut controls,
            None,
            Some(&wide),
        );
        let old_action = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Run tests"))
            .unwrap()
            .0;
        let request = ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: old_action,
            data: None,
        };

        app.state.settings.begin(Vec::new());
        workbench_tree_with_layout(&app.state, 800., 500., 1., &mut controls, None, None);
        app.state.settings.open = false;
        assert_eq!(
            controls.action_with_layout(&app.state, &request, || Some(wide.clone())),
            None
        );
        let tree = workbench_tree_with_layout(
            &app.state,
            800.,
            500.,
            1.,
            &mut controls,
            None,
            Some(&wide),
        );
        let current_action = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Run tests"))
            .unwrap()
            .0;
        assert_ne!(current_action, old_action);
    }

    #[test]
    fn composed_footer_actions_keep_their_bounds_when_status_grows() {
        let profile = tempfile::tempdir().unwrap();
        let mut app = app_with_composed_footer(profile.path());
        let mut action_bounds = |label| {
            app.state.widget_results = vec![WidgetSnapshot {
                workbench_revision: None,
                id: "build".into(),
                result: WidgetResult {
                    label,
                    level: StatusLevel::Warn,
                    details: Vec::new(),
                    observed_keys: Default::default(),
                    element_values: Default::default(),
                },
            }];
            let layout = layout_at(&app, 800., 1.);
            let row = layout.widget_row(Some(0)).unwrap();
            [row.cells[1].bounds, row.cells[3].bounds]
        };
        assert_eq!(
            action_bounds("Pending".into()),
            action_bounds("Running a long sequence of checks. ".repeat(60)),
        );
    }
}
