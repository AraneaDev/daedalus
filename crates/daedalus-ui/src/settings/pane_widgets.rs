use super::{Control, SettingsAction, SettingsDialog};
use crate::workspace_widgets::WorkspaceWidgets;
use Control::*;
use daedalus_proto::PaneRole;

impl SettingsDialog {
    pub fn set_automatic_widgets(&mut self, service: bool, runner: bool) {
        self.automatic_service_widget = service;
        self.automatic_runner_widget = runner;
    }

    pub fn reset_pane_widget_draft(&mut self, widgets: WorkspaceWidgets) {
        if self.is_pane_widgets_page() && self.widgets != widgets {
            self.from_end = 0;
        }
        self.pane_widget_baseline.clone_from(&widgets);
        self.widgets = widgets;
    }

    pub fn receive_pane_widget_snapshot(&mut self, widgets: WorkspaceWidgets) {
        if self.widgets == self.pane_widget_baseline {
            self.reset_pane_widget_draft(widgets);
        }
    }

    pub fn reconcile_pane_widget_draft(
        &self,
        requested: WorkspaceWidgets,
        saved: WorkspaceWidgets,
    ) -> Result<WorkspaceWidgets, &'static str> {
        let baseline = &self.pane_widget_baseline;
        // Treat enablement and its configuration as one edit. Removing a widget
        // clears its configuration and must conflict with a concurrent edit to it.
        let (service, service_enabled) = merge_role(
            (&baseline.service, baseline.service_enabled),
            (&self.widgets.service, self.widgets.service_enabled),
            (&requested.service, requested.service_enabled),
            (&saved.service, saved.service_enabled),
        )
        .ok_or("Service widget settings changed. Reopen Settings to review the saved values.")?;
        let (runner, runner_enabled) = merge_role(
            (&baseline.runner, baseline.runner_enabled),
            (&self.widgets.runner, self.widgets.runner_enabled),
            (&requested.runner, requested.runner_enabled),
            (&saved.runner, saved.runner_enabled),
        )
        .ok_or("Runner widget settings changed. Reopen Settings to review the saved values.")?;
        Ok(WorkspaceWidgets {
            service: service.clone(),
            runner: runner.clone(),
            service_enabled,
            runner_enabled,
            hide_cargo_test: if requested.hide_cargo_test == baseline.hide_cargo_test {
                saved.hide_cargo_test
            } else {
                requested.hide_cargo_test
            },
            hide_cargo_check: if requested.hide_cargo_check == baseline.hide_cargo_check {
                saved.hide_cargo_check
            } else {
                requested.hide_cargo_check
            },
        })
    }

    fn widget_present(&self, role: PaneRole) -> bool {
        let automatic = match role {
            PaneRole::Service => self.automatic_service_widget,
            PaneRole::Runner => self.automatic_runner_widget,
            PaneRole::Agent => false,
        };
        self.widgets.includes(role, automatic)
    }

    pub(super) fn pane_widget_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        let mut rows = vec![pages];
        if self.cargo_shortcuts_available {
            rows.push(vec![CargoTestShortcut, CargoCheckShortcut]);
        }
        let service = PaneWidgetVisibility(PaneRole::Service);
        rows.push(vec![service, ServicePreset]);
        self.append_picker_options(&mut rows, service);
        rows.extend([vec![ServiceLabel], vec![ServiceWidget]]);

        let runner = PaneWidgetVisibility(PaneRole::Runner);
        rows.push(vec![runner, RunnerPreset]);
        self.append_picker_options(&mut rows, runner);
        rows.extend([
            vec![RunnerLabel],
            vec![RunnerDuration, RunnerWarnings],
            vec![RunnerWidget],
        ]);
        rows.push(vec![Cancel, Save]);
        rows
    }

    pub fn checkbox_checked(&self, control: Control) -> Option<bool> {
        match control {
            Control::LaunchAfterSaving if self.is_assignments_page() => {
                self.assignment_launch_checked()
            }
            CargoTestShortcut => Some(!self.widgets.hide_cargo_test),
            CargoCheckShortcut => Some(!self.widgets.hide_cargo_check),
            _ => None,
        }
    }

    pub(super) fn pane_widget_visibility(&self, role: PaneRole) -> Option<bool> {
        match role {
            PaneRole::Service => self.widgets.service_enabled,
            PaneRole::Runner => self.widgets.runner_enabled,
            PaneRole::Agent => None,
        }
    }

    pub(super) fn pane_widget_label(&self, c: Control) -> Option<String> {
        Some(match c {
            PaneWidgetVisibility(role) => {
                let name = match role {
                    PaneRole::Service => "Service",
                    PaneRole::Runner => "Runner",
                    PaneRole::Agent => return None,
                };
                format!(
                    "{name} visibility · {}",
                    visibility_label(self.pane_widget_visibility(role))
                )
            }
            ChoosePaneWidgetVisibility(_, value) => visibility_label(value).into(),
            ServiceWidget | RunnerWidget => {
                let (role, name) = if c == ServiceWidget {
                    (PaneRole::Service, "service")
                } else {
                    (PaneRole::Runner, "runner")
                };
                let action = if self.widget_present(role) {
                    "Remove"
                } else {
                    "+ Add"
                };
                format!("{action} {name} widget")
            }
            ServicePreset => format!(
                "Service preset   {}   ↻",
                preset_label(self.widgets.service.preset.as_deref())
            ),
            RunnerPreset => format!(
                "Runner preset   {}   ↻",
                preset_label(self.widgets.runner.preset.as_deref())
            ),
            ServiceLabel | RunnerLabel => format!(
                "{}   {}",
                c.field_label().unwrap(),
                self.value(c).unwrap_or_default()
            ),
            RunnerDuration => format!(
                "Duration · {}",
                detail_label(self.widgets.runner.show_duration)
            ),
            RunnerWarnings => format!(
                "Warnings · {}",
                detail_label(self.widgets.runner.show_warnings)
            ),
            CargoTestShortcut => "Show Cargo Test".into(),
            CargoCheckShortcut => "Show Cargo Check".into(),
            Cancel if self.is_pane_widgets_page() && self.widgets_saved => "Done".into(),
            Save if self.is_pane_widgets_page() => "Save widgets".into(),
            _ => return None,
        })
    }

    pub(super) fn pane_widget_enabled(&self, c: Control) -> bool {
        match c {
            PaneWidgetVisibility(role) => role != PaneRole::Agent,
            ChoosePaneWidgetVisibility(role, _) => {
                self.picker_trigger() == Some(PaneWidgetVisibility(role))
            }
            _ => true,
        }
    }

    pub(super) fn pane_widget_field(&mut self) -> Option<&mut String> {
        self.widgets_saved = false;
        match self.focus {
            ServiceLabel => Some(self.widgets.service.label.get_or_insert_with(String::new)),
            RunnerLabel => Some(self.widgets.runner.label.get_or_insert_with(String::new)),
            _ => None,
        }
    }

    pub(super) fn pane_widget_value(&self, control: Control) -> Option<&str> {
        match control {
            ServiceLabel => Some(self.widgets.service.label.as_deref().unwrap_or_default()),
            RunnerLabel => Some(self.widgets.runner.label.as_deref().unwrap_or_default()),
            _ => None,
        }
    }

    pub(super) fn apply_pane_widget_control(&mut self, c: Control) -> SettingsAction {
        if matches!(
            c,
            ServiceWidget
                | RunnerWidget
                | ChoosePaneWidgetVisibility(_, _)
                | ServicePreset
                | RunnerPreset
                | RunnerDuration
                | RunnerWarnings
                | CargoTestShortcut
                | CargoCheckShortcut
        ) {
            self.widgets_saved = false;
        }
        match c {
            PaneWidgetVisibility(_) => self.toggle_picker(c),
            ChoosePaneWidgetVisibility(role, value) => {
                match role {
                    PaneRole::Service => self.widgets.service_enabled = value,
                    PaneRole::Runner => self.widgets.runner_enabled = value,
                    PaneRole::Agent => return SettingsAction::None,
                }
                self.finish_picker_choice(PaneWidgetVisibility(role));
            }
            ServiceWidget => {
                let add = !self.widget_present(PaneRole::Service);
                self.widgets.service_enabled = Some(add);
                if !add {
                    self.widgets.service = Default::default();
                }
            }
            RunnerWidget => {
                let add = !self.widget_present(PaneRole::Runner);
                self.widgets.runner_enabled = Some(add);
                if !add {
                    self.widgets.runner = Default::default();
                }
            }
            ServicePreset => {
                cycle_preset(&mut self.widgets.service.preset, &["service", "command"])
            }
            RunnerPreset => cycle_preset(
                &mut self.widgets.runner.preset,
                &["cargo-test", "cargo-check", "command"],
            ),
            RunnerDuration => cycle_detail(&mut self.widgets.runner.show_duration),
            RunnerWarnings => cycle_detail(&mut self.widgets.runner.show_warnings),
            CargoTestShortcut => self.widgets.hide_cargo_test = !self.widgets.hide_cargo_test,
            CargoCheckShortcut => self.widgets.hide_cargo_check = !self.widgets.hide_cargo_check,
            ServiceLabel | RunnerLabel => self.select_all = true,
            Save => {
                let mut widgets = self.widgets.clone();
                for config in [&mut widgets.service, &mut widgets.runner] {
                    config.label = config
                        .label
                        .as_deref()
                        .map(str::trim)
                        .filter(|label| !label.is_empty())
                        .map(str::to_owned);
                }
                return SettingsAction::SaveWidgets(widgets);
            }
            _ => {}
        }
        SettingsAction::None
    }
}

fn merge_role<T: Eq>(baseline: T, draft: T, requested: T, saved: T) -> Option<T> {
    if draft == baseline || requested == baseline {
        Some(saved)
    } else if saved == baseline || saved == requested {
        Some(requested)
    } else {
        None
    }
}

fn preset_label(preset: Option<&str>) -> &'static str {
    match preset {
        Some("service") => "Service",
        Some("command") => "Command",
        Some("cargo-test") => "Cargo Test",
        Some("cargo-check") => "Cargo Check",
        _ => "Default",
    }
}

fn cycle_preset(preset: &mut Option<String>, choices: &[&str]) {
    let next = preset
        .as_deref()
        .and_then(|current| choices.iter().position(|&choice| choice == current))
        .map_or(0, |index| index + 1);
    *preset = choices.get(next).map(|choice| (*choice).to_owned());
}

fn visibility_label(value: Option<bool>) -> &'static str {
    if value.is_none() {
        "Project default"
    } else {
        detail_label(value)
    }
}

fn detail_label(value: Option<bool>) -> &'static str {
    match value {
        None => "Default",
        Some(true) => "Show",
        Some(false) => "Hide",
    }
}

fn cycle_detail(value: &mut Option<bool>) {
    *value = match *value {
        None => Some(true),
        Some(true) => Some(false),
        Some(false) => None,
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_picker_keeps_hidden_configuration_and_remove_clears_it() {
        use winit::keyboard::{Key, ModifiersState, NamedKey};

        for (role, label, action) in [
            (PaneRole::Service, ServiceLabel, ServiceWidget),
            (PaneRole::Runner, RunnerLabel, RunnerWidget),
        ] {
            let mut dialog = SettingsDialog::default();
            dialog.begin(Vec::new());
            dialog.set_automatic_widgets(true, true);
            dialog.activate(WidgetsPage);
            dialog.set_value(label, "Preview label");
            let trigger = PaneWidgetVisibility(role);
            let default = ChoosePaneWidgetVisibility(role, None);
            let show = ChoosePaneWidgetVisibility(role, Some(true));
            let hide = ChoosePaneWidgetVisibility(role, Some(false));

            dialog.activate(trigger);
            assert_eq!(dialog.picker_expanded(trigger), Some(true));
            for option in [default, show, hide] {
                dialog.key(&Key::Named(NamedKey::ArrowDown), ModifiersState::empty());
                assert_eq!(dialog.focus, option);
            }
            dialog.key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
            assert_eq!(dialog.focus, trigger);
            assert_eq!(dialog.picker_expanded(trigger), Some(false));
            assert!(!dialog.widget_present(role));
            assert!(dialog.enabled(label));
            assert_eq!(dialog.value(label), Some("Preview label"));
            let SettingsAction::SaveWidgets(saved) = dialog.activate(Save) else {
                panic!("expected a pane widget save");
            };
            assert!(!saved.includes(role, true));
            assert_eq!(
                saved.for_role(role).unwrap().label.as_deref(),
                Some("Preview label")
            );

            dialog.activate(trigger);
            assert_eq!(dialog.picker_option_selected(hide), Some(true));
            dialog.activate(show);
            assert!(dialog.widget_present(role));
            dialog.activate(trigger);
            dialog.activate(default);
            assert_eq!(dialog.pane_widget_visibility(role), None);
            assert!(dialog.widget_present(role));
            assert_eq!(dialog.value(label), Some("Preview label"));

            dialog.activate(action);
            assert_eq!(dialog.pane_widget_visibility(role), Some(false));
            assert_eq!(dialog.value(label), Some(""));
        }
    }

    #[test]
    fn visibility_controls_are_available_without_a_running_pane() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.activate(WidgetsPage);
        for expected in [
            "Service visibility · Project default",
            "Runner visibility · Project default",
        ] {
            assert!(
                dialog
                    .control_order()
                    .any(|control| dialog.label(control) == expected),
                "{expected}"
            );
        }
    }
}
