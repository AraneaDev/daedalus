use super::{ActiveOverlay, AppState, PaneViewState, WorkspaceView};
use crate::assignments::CargoPreset;
use crate::workspace_widgets::WorkspaceWidgetsExt;
use daedalus_proto::{PaneRole, PaneStatus, RunnerInsight, RunnerPreset, WidgetConfig};

impl AppState {
    pub fn has_widget_source(&self, role: PaneRole) -> bool {
        matches!(role, PaneRole::Service | PaneRole::Runner)
            && (self.pane_for_role(role).is_some()
                || self
                    .active_workspace_id
                    .and_then(|id| self.workspace_widgets.get(&id))
                    .and_then(|widgets| widgets.for_role(role))
                    .is_some_and(|config| config != &WidgetConfig::default()))
    }

    pub fn widget_present(&self, role: PaneRole) -> bool {
        let automatic = self.has_widget_source(role);
        self.active_workspace_id
            .and_then(|id| self.workspace_widgets.get(&id))
            .map_or(automatic, |widgets| widgets.includes(role, automatic))
    }

    fn widget_configs(&self, role: PaneRole) -> impl Iterator<Item = &WidgetConfig> + Clone {
        let workspace = self.active_workspace();
        let overrides = workspace
            .and_then(|ws| self.workspace_widgets.get(&ws.id))
            .and_then(|widgets| widgets.for_role(role));
        let defaults =
            workspace
                .and_then(|ws| ws.manifest.as_ref())
                .and_then(|manifest| match role {
                    PaneRole::Runner => manifest.runner_widget.as_ref(),
                    PaneRole::Service => manifest.service_widget.as_ref(),
                    _ => None,
                });
        [overrides, defaults].into_iter().flatten()
    }

    pub fn cargo_shortcuts_available(&self) -> bool {
        self.active_workspace().is_some_and(|ws| {
            ws.project
                .tools
                .iter()
                .any(|tool| tool.eq_ignore_ascii_case("cargo"))
        })
    }

    pub fn cargo_preset_visible(&self, preset: CargoPreset) -> bool {
        self.cargo_shortcuts_available()
            && !self
                .active_workspace_id
                .and_then(|id| self.workspace_widgets.get(&id))
                .is_some_and(|widgets| match preset {
                    CargoPreset::Test => widgets.hide_cargo_test,
                    CargoPreset::Check => widgets.hide_cargo_check,
                })
    }

    /// Single-line summary shared by terminal headers, the focused view and accessibility.
    pub fn widget_label(&self, role: PaneRole) -> Option<String> {
        self.widget_label_for(role, self.pane_for_role(role))
    }

    pub fn widget_label_for(&self, role: PaneRole, pane: Option<&PaneViewState>) -> Option<String> {
        if !self.widget_present(role) {
            return None;
        }
        let ws = self.active_workspace()?;
        let (preset, name) = self.widget_identity(role, ws, pane)?;
        let Some(pane) = pane else {
            return Some(format!("{name} · No terminal"));
        };
        let status = pane_status_word(&pane.summary.status);
        let mut text = format!("{name} · ");
        if role == PaneRole::Service {
            text.push_str(status);
            if preset != Some(RunnerPreset::Command.id())
                && !matches!(pane.summary.status, PaneStatus::Exited { .. })
                && let Some(port) = ws.bound_ports.first()
            {
                text.push_str(&format!(" · workspace :{}", port.host_port));
            }
        } else if let Some(info) = &pane.insight {
            self.runner_progress(&mut text, role, pane, info, status, preset);
        } else {
            text.push_str(status);
        }
        Some(text)
    }

    /// The widget's preset id and display name. `None` for a role that has no widget.
    fn widget_identity<'a>(
        &'a self,
        role: PaneRole,
        ws: &'a WorkspaceView,
        pane: Option<&'a PaneViewState>,
    ) -> Option<(Option<&'a str>, &'a str)> {
        let manifest = ws.manifest.as_ref();
        let command = match role {
            PaneRole::Runner => manifest.and_then(|m| m.runner_command.as_ref()),
            PaneRole::Service => manifest.and_then(|m| m.service_command.as_ref()),
            _ => return None,
        };
        let configs = self.widget_configs(role);
        let preset = configs
            .clone()
            .find_map(|c| c.preset.as_deref())
            .or_else(|| {
                if let Some(preset) = pane.and_then(|pane| pane.cargo_preset) {
                    return Some(preset.launch_tag());
                }
                let (program, args) = command?.split_first()?;
                daedalus_proto::cargo_runner_launch_preset_for_args(program, args)
            });
        let name = configs
            .clone()
            .find_map(|c| c.label.as_deref().filter(|s| !s.trim().is_empty()))
            .or_else(|| pane.and_then(|pane| self.session_name(pane.summary.id)))
            .or_else(|| {
                pane.and_then(|pane| pane.cargo_preset)
                    .map(crate::assignments::CargoPreset::label)
            })
            .or_else(|| {
                preset
                    .and_then(RunnerPreset::from_id)
                    .and_then(RunnerPreset::default_widget_name)
            })
            .unwrap_or(match role {
                PaneRole::Service => "Service",
                _ => "Runner",
            });
        Some((preset, name))
    }

    /// Appends the runner's phase, test counts, warnings and duration.
    fn runner_progress(
        &self,
        text: &mut String,
        role: PaneRole,
        pane: &PaneViewState,
        info: &RunnerInsight,
        status: &str,
        preset: Option<&str>,
    ) {
        let configs = self.widget_configs(role);
        let phase = if matches!(pane.summary.status, PaneStatus::Exited { .. })
            || info.phase.is_empty()
            || (preset == Some(RunnerPreset::Command.id())
                && !matches!(info.phase.as_str(), "Failed" | "Passed" | "Stopped"))
        {
            status
        } else {
            &info.phase
        };
        text.push_str(phase);
        if preset != Some(RunnerPreset::Command.id()) {
            if info.passed > 0 {
                text.push_str(&format!(" · {} passed", info.passed));
            }
            if info.failed > 0 {
                text.push_str(&format!(" · {} failed", info.failed));
            }
            if configs
                .clone()
                .find_map(|c| c.show_warnings)
                .unwrap_or_else(|| {
                    preset
                        .and_then(RunnerPreset::from_id)
                        .is_none_or(RunnerPreset::shows_warnings_by_default)
                })
                && info.warnings > 0
            {
                text.push_str(&format!(" · {} warnings", info.warnings));
            }
        }
        if configs
            .clone()
            .find_map(|c| c.show_duration)
            .unwrap_or(true)
            && info.elapsed_secs > 0
        {
            text.push_str(&format!(" · {}s", info.elapsed_secs));
        }
    }

    pub fn widget_diagnostic(&self) -> Option<&str> {
        if !self.widget_present(PaneRole::Runner)
            || self
                .widget_configs(PaneRole::Runner)
                .find_map(|w| w.preset.as_deref())
                == Some(RunnerPreset::Command.id())
        {
            return None;
        }
        let runner = self.pane_for_role(PaneRole::Runner)?;
        let info = runner.insight.as_ref()?;
        (info.phase == "Failed")
            .then_some(info.diagnostic.as_deref())
            .flatten()
    }

    pub fn focused_widget_label(&self, role: PaneRole) -> Option<String> {
        let mut text = self.widget_label(role)?;
        if role == PaneRole::Runner
            && let Some(detail) = self.widget_diagnostic()
        {
            if self.pane_for_role(role)?.show_diagnostic {
                return Some(format!("‹  {detail}"));
            }
            text.push_str(" · View failure ›");
        }
        Some(text)
    }

    pub fn runner_summary_duplicates_tab(
        &self,
        pane: daedalus_proto::PaneId,
        tab_label: &str,
    ) -> bool {
        let role = PaneRole::Runner;
        if self
            .widget_configs(role)
            .any(|config| config != &WidgetConfig::default())
            || self
                .active_workspace_id
                .and_then(|id| self.workspace_widgets.get(&id))
                .is_some_and(|widgets| widgets.runner_enabled == Some(true))
        {
            return false;
        }
        let Some(runner) = self
            .pane_for_role(role)
            .filter(|runner| runner.summary.id == pane)
        else {
            return false;
        };
        let status = runner.summary.status;
        if !matches!(status, PaneStatus::Exited { code: Some(code) } if code != 0) {
            return false;
        }
        self.focused_widget_label(role)
            .and_then(|label| label.strip_suffix(" · Failed").map(str::to_owned))
            .is_some_and(|name| super::terminal_title(name, status) == tab_label)
    }

    pub fn widget_actions_pending(&self) -> bool {
        self.active_workspace_id
            .is_some_and(|workspace| self.pending_widget_actions.contains_key(&workspace))
    }

    pub fn settings_widget_action_pending(&self, control: crate::settings::Control) -> bool {
        matches!(control, crate::settings::Control::CustomViewAction(_))
            && self.widget_actions_pending()
    }

    pub fn widget_action_in_view(&self) -> bool {
        use crate::workbench_operation::WorkbenchOperation::{WidgetAction, WidgetButton};
        let Some(workspace) = self.active_workspace_id else {
            return false;
        };
        let Some(operation) = self.pending_widget_actions.get(&workspace) else {
            return false;
        };
        match operation {
            WidgetButton { navigation, .. } => {
                !self.has_input_overlay()
                    && self.launch_selection_is_current(workspace, *navigation)
            }
            WidgetAction {
                widget,
                detail_session,
                navigation,
                ..
            } => {
                self.active_overlay() == Some(ActiveOverlay::Settings)
                    && self
                        .settings
                        .custom
                        .matches_detail_session(widget, *detail_session)
                    && self.launch_selection_is_current(workspace, *navigation)
            }
            _ => false,
        }
    }

    pub fn show_widget_outcome(&mut self, result: &daedalus_proto::workbench::WidgetResult) {
        self.show_toast(
            result.status_text(),
            result.level == daedalus_proto::StatusLevel::Error,
        );
        self.toast.widget_level = Some(result.level);
    }
}

/// The word a widget shows for a terminal's lifecycle status.
fn pane_status_word(status: &PaneStatus) -> &'static str {
    match status {
        PaneStatus::Exited { code: Some(0) } => "Completed",
        PaneStatus::Exited { code: Some(_) } => "Failed",
        PaneStatus::Exited { code: None } => "Stopped",
        PaneStatus::Starting => "Starting",
        PaneStatus::Busy => "Running",
        PaneStatus::Idle => "Idle",
    }
}
