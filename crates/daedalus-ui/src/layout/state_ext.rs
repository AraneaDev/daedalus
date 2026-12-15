//! `AppState` queries that need layout geometry. They live on the view side so `state`
//! does not import `layout`.

use super::{
    HitTarget, Rect, WorkspaceLayout,
    footer::{WidgetFooterCellKind, widget_footer_action},
};
use crate::state::{AppState, ConnectionState, OutputOpener, WidgetActionOrigin};
use daedalus_proto::WorkspaceId;

impl AppState {
    pub fn widget_footer_action_pending(&self, widget: usize, element: Option<usize>) -> bool {
        self.widget_actions_pending()
            && self.workbench.as_ref().is_some_and(|(workspace, state)| {
                self.active_workspace_id == Some(*workspace)
                    && state.revision != 0
                    && state
                        .document
                        .widgets
                        .get(widget)
                        .filter(|widget| widget.pinned)
                        .and_then(|widget| state.document.widget_definition(widget))
                        .and_then(|definition| widget_footer_action(definition, element))
                        .is_some()
            })
    }

    pub fn widget_action_origin(
        &self,
        widget: usize,
        element: Option<usize>,
    ) -> Option<WidgetActionOrigin> {
        let (workspace, state) = self.workbench.as_ref()?;
        if self.active_workspace_id != Some(*workspace) {
            return None;
        }
        let instance = state
            .document
            .widgets
            .get(widget)
            .filter(|instance| instance.pinned)?;
        let (action, _) =
            widget_footer_action(state.document.widget_definition(instance)?, element)?;
        Some(WidgetActionOrigin {
            workspace: *workspace,
            widget: instance.id.clone(),
            element,
            action: action.clone(),
        })
    }

    pub fn widget_focus_target(&self, layout: &WorkspaceLayout) -> Option<(HitTarget, Rect)> {
        let OutputOpener::Widget(origin) = self.focused_output_opener.as_ref()? else {
            return None;
        };
        let (workspace, state) = self.workbench.as_ref()?;
        if self.has_input_overlay()
            || crate::agent_board::is_visible(self)
            || self.connection != ConnectionState::Connected
            || self.active_workspace_id != Some(origin.workspace)
            || *workspace != origin.workspace
            || state.revision == 0
        {
            return None;
        }
        let (widget, instance) = state
            .document
            .widgets
            .iter()
            .enumerate()
            .find(|(_, instance)| instance.id == origin.widget && instance.pinned)?;
        if widget_footer_action(state.document.widget_definition(instance)?, origin.element)?.0
            != &origin.action
        {
            return None;
        }
        let button = layout
            .widget_buttons
            .iter()
            .find(|(index, _)| *index == Some(widget));
        if let Some((_, rect)) = button {
            match origin.element {
                None => {
                    let mut rect = *rect;
                    if let Some(details) = layout.widget_details_rect(widget) {
                        rect.width = details.x - rect.x;
                    }
                    return Some((HitTarget::CustomWidget(Some(widget)), rect));
                }
                Some(element) => {
                    if let Some(cell) = layout
                        .widget_row(Some(widget))
                        .and_then(|row| row.cells.get(element))
                        && cell.kind == WidgetFooterCellKind::Button
                    {
                        return Some((
                            HitTarget::WidgetElementAction { widget, element },
                            cell.bounds,
                        ));
                    }
                    if layout.widget_row(Some(widget)).is_none() {
                        return Some((HitTarget::CustomWidget(Some(widget)), *rect));
                    }
                    return None;
                }
            }
        }
        layout
            .widget_buttons
            .iter()
            .find(|(index, _)| index.is_none())
            .map(|(_, rect)| (HitTarget::CustomWidget(None), *rect))
    }

    pub(super) fn widget_details_focus_target(
        &self,
        layout: &WorkspaceLayout,
        workspace: WorkspaceId,
        widget: Option<&str>,
    ) -> Option<(HitTarget, Rect)> {
        let (stored_workspace, state) = self.workbench.as_ref()?;
        if self.has_input_overlay()
            || crate::agent_board::is_visible(self)
            || self.active_workspace_id != Some(workspace)
            || *stored_workspace != workspace
            || state.revision == 0
        {
            return None;
        }
        if let Some(widget) = widget {
            let (index, instance) = state
                .document
                .widgets
                .iter()
                .enumerate()
                .find(|(_, instance)| instance.id == widget && instance.pinned)?;
            if let Some(rect) = layout.widget_details_rect(index) {
                return Some((HitTarget::WidgetDetails(index), rect));
            }
            if let Some((_, rect)) = layout
                .widget_buttons
                .iter()
                .find(|(slot, _)| *slot == Some(index))
            {
                let runs_primary_action = state
                    .document
                    .widget_definition(instance)
                    .is_some_and(|definition| widget_footer_action(definition, None).is_some());
                return (!runs_primary_action)
                    .then_some((HitTarget::CustomWidget(Some(index)), *rect));
            }
        }
        layout
            .widget_buttons
            .iter()
            .find(|(slot, _)| slot.is_none())
            .map(|(_, rect)| (HitTarget::CustomWidget(None), *rect))
    }

    pub fn output_focus_target(
        &self,
        layout: &crate::layout::WorkspaceLayout,
    ) -> Option<(crate::layout::HitTarget, crate::layout::Rect)> {
        use crate::layout::HitTarget;
        match self.focused_output_opener.as_ref()? {
            OutputOpener::Widget(_) => self.widget_focus_target(layout),
            OutputOpener::WidgetDetails { workspace, widget } => {
                self.widget_details_focus_target(layout, *workspace, widget.as_deref())
            }
            OutputOpener::FailedRun {
                workspace,
                pane,
                navigation,
            } => {
                if self.has_input_overlay()
                    || crate::agent_board::is_visible(self)
                    || self.connection != ConnectionState::Connected
                    || !self.launch_selection_is_current(*workspace, *navigation)
                    || self
                        .active_workspace()
                        .and_then(|ws| self.sidebar_failed_runner(ws))
                        != Some(*pane)
                    || !self.panes.get(pane)?.summary.has_failure_trace
                {
                    return None;
                }
                layout
                    .failed_run_buttons
                    .iter()
                    .find(|(id, _)| id == workspace)
                    .map(|(_, rect)| (HitTarget::SidebarFailedRun(*workspace), *rect))
            }
        }
    }

    /// Keeps the focused divider on the matching handle after the layout stacks or unstacks,
    /// and drops it when the layout no longer shows three panes.
    pub fn reconcile_divider_focus(&mut self, layout: &crate::layout::WorkspaceLayout) {
        use crate::layout::types::Divider;
        self.focused_divider = self
            .focused_divider
            .filter(|d| match d {
                Divider::Task { .. } => layout.task_dividers.iter().any(|h| h.divider == *d),
                _ => !layout.task_split && layout.panes.len() == 3,
            })
            .map(|divider| match (layout.stacked, divider) {
                (true, Divider::Column) => Divider::UpperRow,
                (true, Divider::RightRow) => Divider::LowerRow,
                (false, Divider::UpperRow) => Divider::Column,
                (false, Divider::LowerRow) => Divider::RightRow,
                _ => divider,
            });
    }
}
