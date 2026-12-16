use super::{DaedalusApp, ViewportMetrics};
use daedalus_proto::WorkspaceId;
use daedalus_ui::layout::footer::WidgetFooterCellKind;
use daedalus_ui::layout::{HitTarget, Rect, WorkspaceLayout};
use daedalus_ui::state::{ActiveOverlay, TerminalTabScope};

pub(super) struct PaintedWidgetFooter {
    workspace: WorkspaceId,
    revision: u64,
    buttons: Vec<(HitTarget, Rect)>,
}

pub(super) type PaintedSettingsControls =
    PaintedControls<daedalus_ui::settings::Control, (Option<WorkspaceId>, u64)>;
pub(super) type PaintedSetupControls =
    PaintedControls<daedalus_ui::setup_review::Control, (u64, u64)>;
pub(super) type PaintedTerminalTabs = PaintedControls<HitTarget, TerminalTabScope>;

pub(super) struct PaintedControls<C, E> {
    epoch: E,
    controls: Vec<(C, Rect)>,
}

impl<C: Copy, E: Copy> PaintedControls<C, E> {
    fn hit(&self, (x, y): (f32, f32)) -> Option<(E, C)> {
        self.controls
            .iter()
            .find(|(_, bounds)| bounds.contains(x, y))
            .map(|(control, _)| (self.epoch, *control))
    }
}

impl DaedalusApp {
    pub(crate) fn record_painted_settings_controls(&mut self, metrics: ViewportMetrics) {
        self.pointer.painted_settings_controls = self.guarded_settings_controls(metrics);
    }

    fn guarded_settings_controls(
        &self,
        metrics: ViewportMetrics,
    ) -> Option<PaintedSettingsControls> {
        use daedalus_ui::settings::Control;
        let settings = &self.state.settings;
        let assignments = settings.is_assignments_page();
        let widget_editor = settings.widget_editor_page().is_some();
        if self.state.active_overlay() != Some(ActiveOverlay::Settings)
            || !(assignments
                || settings.is_status_page()
                || settings.is_preferences_page()
                || widget_editor)
        {
            return None;
        }
        let unit = metrics.scale_factor;
        let modal =
            settings.modal_rect(metrics.size.width as f32, metrics.size.height as f32, unit);
        let buttons = settings
            .layout(modal, unit)
            .controls
            .into_iter()
            .filter(|(control, _)| {
                if widget_editor {
                    // Save and Discard draft can occupy the same space during a footer transition.
                    return matches!(
                        control,
                        Control::CustomBack
                            | Control::CustomPreview
                            | Control::CustomSave
                            | Control::CustomKeepEditing
                            | Control::CustomDiscardDraft
                            | Control::CustomReloadDefinition
                            | Control::CustomApplyDefinition
                            | Control::CustomDiscardDefinition
                    );
                }
                // Focus, expansion and pagination can all shift assignment rows between frames.
                assignments
                    || control.picker().is_some()
                    || matches!(
                        control,
                        Control::ResetControls
                            | Control::RestoreControls
                            | Control::ConfirmControls
                            | Control::CancelControls
                            | Control::SetAgentStatus
                            | Control::ClearListedStatus(_)
                            | Control::ClearAllStatusSources
                    )
            })
            .collect();
        Some(PaintedControls {
            epoch: (settings.widget_workspace, settings.revision()),
            controls: buttons,
        })
    }

    pub(super) fn confirm_painted_settings_control(&self, metrics: ViewportMetrics) -> bool {
        self.confirm_painted_overlay_control(
            self.pointer.painted_settings_controls.as_ref(),
            self.guarded_settings_controls(metrics),
        )
    }

    pub(crate) fn record_painted_setup_controls(&mut self, metrics: ViewportMetrics) {
        self.pointer.painted_setup_controls = self.guarded_setup_controls(metrics);
    }

    fn guarded_setup_controls(&self, metrics: ViewportMetrics) -> Option<PaintedSetupControls> {
        if self.state.active_overlay() != Some(ActiveOverlay::SetupReview) {
            return None;
        }
        let review = &self.state.setup_review;
        let layout = review.layout(metrics.setup_review_modal(), metrics.scale_factor);
        let controls = layout
            .controls
            .iter()
            .filter_map(|&(control, rect)| {
                review
                    .enabled(control)
                    .then(|| layout.visible_control(control, rect))
                    .flatten()
                    .map(|visible| (control, visible))
            })
            .collect();
        Some(PaintedControls {
            epoch: (review.revision(), review.tool_revision()),
            controls,
        })
    }

    pub(super) fn confirm_painted_setup_control(&self, metrics: ViewportMetrics) -> bool {
        self.confirm_painted_overlay_control(
            self.pointer.painted_setup_controls.as_ref(),
            self.guarded_setup_controls(metrics),
        )
    }

    fn confirm_painted_overlay_control<C: Copy + PartialEq, E: Copy + PartialEq>(
        &self,
        painted: Option<&PaintedControls<C, E>>,
        current: Option<PaintedControls<C, E>>,
    ) -> bool {
        // Test rigs without a window compute a fresh layout for their synthetic clicks.
        if self.window.is_none() && painted.is_none() {
            return true;
        }
        let hit = |snapshot: &PaintedControls<C, E>| snapshot.hit(self.pointer.position);
        painted.and_then(hit) == current.as_ref().and_then(hit)
    }

    pub(crate) fn record_painted_widget_footer(&mut self, layout: &WorkspaceLayout) {
        self.pointer.painted_widget_footer =
            self.state
                .workbench
                .as_ref()
                .and_then(|(workspace, state)| {
                    if self.state.active_workspace_id != Some(*workspace)
                    || matches!(self.state.active_overlay(), Some(overlay) if overlay != ActiveOverlay::Search)
                    {
                        return None;
                    }
                    let buttons = layout
                        .widget_rows
                        .iter()
                        .flat_map(|row| {
                            row.cells
                                .iter()
                                .enumerate()
                                .filter(|(_, cell)| cell.kind == WidgetFooterCellKind::Button)
                                .map(|(element, cell)| {
                                    (
                                        HitTarget::WidgetElementAction {
                                            widget: row.widget,
                                            element,
                                        },
                                        cell.bounds,
                                    )
                                })
                        })
                        .chain(layout.widget_details.iter().map(|(widget, rect)| {
                            (HitTarget::WidgetDetails(*widget), *rect)
                        }))
                        .collect();
                    Some(PaintedWidgetFooter {
                        workspace: *workspace,
                        revision: state.revision,
                        buttons,
                    })
                });
    }

    pub(crate) fn record_painted_terminal_tabs(&mut self, layout: &WorkspaceLayout) {
        self.pointer.painted_terminal_tabs = self.state.terminal_tab_scope().and_then(|scope| {
            layout.terminal_tab_scroll?;
            let controls = layout
                .close_tab
                .into_iter()
                .map(|(pane, rect)| (HitTarget::CloseSession(pane), rect))
                .chain(layout.named_tabs.iter().filter_map(|tab| {
                    Some((tab.kind.hit_target(), layout.visible_terminal_tab(tab)?))
                }))
                .collect();
            Some(PaintedControls {
                epoch: scope,
                controls,
            })
        });
    }

    pub(super) fn confirm_painted_terminal_tab(
        &self,
        layout: &WorkspaceLayout,
        target: HitTarget,
        (x, y): (f32, f32),
    ) -> bool {
        let painted = self.pointer.painted_terminal_tabs.as_ref();
        if self.window.is_none() && painted.is_none() {
            return true;
        }
        let hit = painted.and_then(|snapshot| snapshot.hit((x, y)));
        let over_scrolling_tabs =
            layout.terminal_tab_scroll.is_some() && layout.terminal_tab_target(x, y).is_some();
        if hit.is_none() && !over_scrolling_tabs {
            return true;
        }
        hit.is_some_and(|(scope, painted_target)| {
            Some(scope) == self.state.terminal_tab_scope() && painted_target == target
        })
    }

    pub(super) fn confirm_painted_widget_target(
        &self,
        target: HitTarget,
        (x, y): (f32, f32),
    ) -> bool {
        let painted = self
            .pointer
            .painted_widget_footer
            .as_ref()
            .and_then(|footer| {
                let (hit, _) = footer
                    .buttons
                    .iter()
                    .find(|(_, bounds)| bounds.contains(x, y))?;
                Some((footer.workspace, footer.revision, *hit))
            });
        match (painted, target) {
            (
                Some((id, revision, hit)),
                HitTarget::WidgetElementAction { .. } | HitTarget::WidgetDetails(_),
            ) => {
                hit == target
                    && self
                        .state
                        .workbench
                        .as_ref()
                        .is_some_and(|(current_id, current)| {
                            id == *current_id && revision == current.revision
                        })
            }
            (None, HitTarget::WidgetElementAction { .. } | HitTarget::WidgetDetails(_))
            | (Some(_), _) => false,
            _ => true,
        }
    }
}
