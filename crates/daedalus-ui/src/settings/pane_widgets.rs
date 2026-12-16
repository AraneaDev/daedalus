use super::{Control, SettingsAction, SettingsDialog};
use crate::workspace_widgets::{WorkspaceWidgets, WorkspaceWidgetsExt};
use Control::*;
use daedalus_proto::{PaneRole, RunnerPreset};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneWidgetGroup {
    Cargo,
    Service,
    Runner,
}

impl PaneWidgetGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cargo => "Cargo shortcuts",
            Self::Service => "Service",
            Self::Runner => "Runner",
        }
    }
}

impl Control {
    pub fn pane_widget_group(self) -> Option<PaneWidgetGroup> {
        let role = match self {
            CargoTestShortcut | CargoCheckShortcut => return Some(PaneWidgetGroup::Cargo),
            PaneWidgetVisibility(role)
            | ChoosePaneWidgetVisibility(role, _)
            | ChoosePaneWidgetPreset(role, _)
            | CustomPaneWidgetPreset(role) => role,
            ServicePreset | ServiceLabel | ServiceWidget => PaneRole::Service,
            RunnerPreset
            | RunnerLabel
            | RunnerWidget
            | RunnerDuration
            | RunnerWarnings
            | ChooseRunnerDuration(_)
            | ChooseRunnerWarnings(_) => PaneRole::Runner,
            _ => return None,
        };
        match role {
            PaneRole::Agent => None,
            PaneRole::Service => Some(PaneWidgetGroup::Service),
            PaneRole::Runner => Some(PaneWidgetGroup::Runner),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneWidgetPreset {
    ProjectDefault,
    Service,
    Command,
    CargoTest,
    CargoCheck,
    Custom,
}

impl PaneWidgetPreset {
    pub(super) fn choices(role: PaneRole) -> &'static [Self] {
        use PaneWidgetPreset::*;
        match role {
            PaneRole::Service => &[ProjectDefault, Service, Command, Custom],
            PaneRole::Runner => &[ProjectDefault, CargoTest, CargoCheck, Command, Custom],
            PaneRole::Agent => &[],
        }
    }

    pub(super) fn trigger(role: PaneRole) -> Option<Control> {
        match role {
            PaneRole::Service => Some(ServicePreset),
            PaneRole::Runner => Some(RunnerPreset),
            PaneRole::Agent => None,
        }
    }

    const fn runner_preset(self) -> Option<RunnerPreset> {
        Some(match self {
            Self::Service => RunnerPreset::Service,
            Self::Command => RunnerPreset::Command,
            Self::CargoTest => RunnerPreset::CargoTest,
            Self::CargoCheck => RunnerPreset::CargoCheck,
            Self::ProjectDefault | Self::Custom => return None,
        })
    }

    fn key(self) -> Option<&'static str> {
        self.runner_preset().map(RunnerPreset::id)
    }

    fn label(self) -> &'static str {
        match self.runner_preset() {
            Some(preset) => preset.label(),
            None if self == Self::Custom => "Custom",
            None => "Project default",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct CustomPresetDraft {
    active: bool,
    previous: Option<String>,
}

impl SettingsDialog {
    pub fn set_automatic_widgets(&mut self, service: bool, runner: bool) {
        self.automatic_service_widget = service;
        self.automatic_runner_widget = runner;
    }

    pub fn widgets_saved(&self) -> bool {
        self.widgets_saved
    }

    pub fn mark_pane_widgets_saved(&mut self, widgets: WorkspaceWidgets) {
        self.reset_pane_widget_draft(widgets);
        self.widgets_saved = true;
    }

    pub fn reset_pane_widget_draft(&mut self, widgets: WorkspaceWidgets) {
        let controls = self
            .is_pane_widgets_page()
            .then(|| self.control_order().collect::<Vec<_>>());
        if controls.is_some() && self.widgets != widgets {
            self.from_end = 0;
        }
        self.pane_widget_baseline.clone_from(&widgets);
        self.widgets = widgets;
        self.custom_pane_presets.clear();
        if let Some(controls) = controls {
            self.reconcile_controls(&controls);
        }
    }

    pub fn receive_pane_widget_snapshot(&mut self, widgets: WorkspaceWidgets) {
        if self.widgets == self.pane_widget_baseline && self.custom_pane_presets.is_empty() {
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
        self.append_pane_widget_preset_rows(&mut rows, PaneRole::Service, ServicePreset);
        rows.extend([vec![ServiceLabel], vec![ServiceWidget]]);

        let runner = PaneWidgetVisibility(PaneRole::Runner);
        rows.push(vec![runner, RunnerPreset]);
        self.append_picker_options(&mut rows, runner);
        self.append_pane_widget_preset_rows(&mut rows, PaneRole::Runner, RunnerPreset);
        rows.push(vec![RunnerLabel]);
        if matches!(self.picker_trigger(), Some(RunnerDuration | RunnerWarnings)) {
            for trigger in [RunnerDuration, RunnerWarnings] {
                rows.push(vec![trigger]);
                self.append_picker_options(&mut rows, trigger);
            }
        } else {
            rows.push(vec![RunnerDuration, RunnerWarnings]);
        }
        rows.push(vec![RunnerWidget]);
        rows.push(vec![Cancel, Save]);
        rows
    }

    fn append_pane_widget_preset_rows(
        &self,
        rows: &mut Vec<Vec<Control>>,
        role: PaneRole,
        trigger: Control,
    ) {
        self.append_picker_options(rows, trigger);
        if self.selected_pane_widget_preset(role) == Some(PaneWidgetPreset::Custom) {
            rows.push(vec![CustomPaneWidgetPreset(role)]);
        }
    }

    pub(super) fn selected_pane_widget_preset(&self, role: PaneRole) -> Option<PaneWidgetPreset> {
        let config = self.widgets.for_role(role)?;
        if self
            .custom_pane_presets
            .get(&role)
            .is_some_and(|draft| draft.active)
        {
            return Some(PaneWidgetPreset::Custom);
        }
        let Some(key) = config.preset.as_deref() else {
            return Some(PaneWidgetPreset::ProjectDefault);
        };
        Some(
            PaneWidgetPreset::choices(role)
                .iter()
                .copied()
                .find(|preset| preset.key() == Some(key))
                .unwrap_or(PaneWidgetPreset::Custom),
        )
    }

    pub fn checkbox_checked(&self, control: Control) -> Option<bool> {
        match control {
            Control::AlertPreference(super::AlertControl::Desktop)
                if self.is_preferences_page() =>
            {
                Some(self.profile_preferences.desktop_enabled)
            }
            Control::AlertPreference(super::AlertControl::Terminal)
                if self.is_preferences_page() =>
            {
                Some(self.profile_preferences.alerts.terminal)
            }
            Control::PreferenceSidebarPanel(panel) if self.is_preferences_page() => {
                Some(self.profile_preferences.sidebar_panels[panel.index()])
            }
            Control::WorkspaceSplit if self.is_workspace_page() => Some(self.workspace_draft.split),
            Control::CustomPin if self.widget_editor_page() == Some(CustomEditorDefinition) => {
                self.custom.draft.as_ref().map(|draft| draft.widget.pinned)
            }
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
                    PaneRole::Service | PaneRole::Runner => role.label(),
                    PaneRole::Agent => return None,
                };
                format!(
                    "{name} visibility · {}",
                    pane_widget_choice_label(self.pane_widget_visibility(role))
                )
            }
            ChoosePaneWidgetVisibility(_, value) => pane_widget_choice_label(value).into(),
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
            ServicePreset | RunnerPreset => {
                let (role, label) = if c == ServicePreset {
                    (PaneRole::Service, "Service preset")
                } else {
                    (PaneRole::Runner, "Runner preset")
                };
                format!(
                    "{label} · {}",
                    self.selected_pane_widget_preset(role)?.label()
                )
            }
            ChoosePaneWidgetPreset(_, choice) => choice.label().into(),
            ServiceLabel | RunnerLabel | CustomPaneWidgetPreset(_) => format!(
                "{}   {}",
                c.field_label()?,
                self.value(c).unwrap_or_default()
            ),
            RunnerDuration => format!(
                "Show duration · {}",
                pane_widget_choice_label(self.widgets.runner.show_duration)
            ),
            RunnerWarnings => format!(
                "Show warnings · {}",
                pane_widget_choice_label(self.widgets.runner.show_warnings)
            ),
            ChooseRunnerDuration(value) | ChooseRunnerWarnings(value) => {
                pane_widget_choice_label(value).into()
            }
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
            ChooseRunnerDuration(_) | ChooseRunnerWarnings(_) => {
                self.picker_trigger() == c.picker()
            }
            ChoosePaneWidgetPreset(role, choice) => {
                PaneWidgetPreset::trigger(role)
                    .is_some_and(|trigger| self.picker_trigger() == Some(trigger))
                    && PaneWidgetPreset::choices(role).contains(&choice)
            }
            CustomPaneWidgetPreset(role) => {
                self.selected_pane_widget_preset(role) == Some(PaneWidgetPreset::Custom)
            }
            _ => true,
        }
    }

    pub(super) fn pane_widget_field(&mut self) -> Option<&mut String> {
        self.widgets_saved = false;
        match self.focus {
            ServiceLabel => Some(self.widgets.service.label.get_or_insert_with(String::new)),
            RunnerLabel => Some(self.widgets.runner.label.get_or_insert_with(String::new)),
            CustomPaneWidgetPreset(role)
                if self.selected_pane_widget_preset(role) == Some(PaneWidgetPreset::Custom) =>
            {
                self.custom_pane_presets.entry(role).or_default().active = true;
                match role {
                    PaneRole::Service => {
                        Some(self.widgets.service.preset.get_or_insert_with(String::new))
                    }
                    PaneRole::Runner => {
                        Some(self.widgets.runner.preset.get_or_insert_with(String::new))
                    }
                    PaneRole::Agent => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn pane_widget_value(&self, control: Control) -> Option<&str> {
        match control {
            ServiceLabel => Some(self.widgets.service.label.as_deref().unwrap_or_default()),
            RunnerLabel => Some(self.widgets.runner.label.as_deref().unwrap_or_default()),
            CustomPaneWidgetPreset(role)
                if self.selected_pane_widget_preset(role) == Some(PaneWidgetPreset::Custom) =>
            {
                Some(
                    self.widgets
                        .for_role(role)?
                        .preset
                        .as_deref()
                        .unwrap_or_default(),
                )
            }
            _ => None,
        }
    }

    pub(super) fn step_runner_detail(&mut self, forward: bool) {
        let value = match self.focus {
            RunnerDuration => &mut self.widgets.runner.show_duration,
            RunnerWarnings => &mut self.widgets.runner.show_warnings,
            _ => return,
        };
        *value = match (*value, forward) {
            (None, true) | (Some(false), false) => Some(true),
            (None, false) | (Some(true), true) => Some(false),
            _ => None,
        };
        self.widgets_saved = false;
    }

    pub(super) fn apply_pane_widget_control(&mut self, c: Control) -> SettingsAction {
        if matches!(
            c,
            ServiceWidget
                | RunnerWidget
                | ChoosePaneWidgetVisibility(_, _)
                | ChoosePaneWidgetPreset(_, _)
                | ChooseRunnerDuration(_)
                | ChooseRunnerWarnings(_)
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
                    self.custom_pane_presets.remove(&PaneRole::Service);
                }
            }
            RunnerWidget => {
                let add = !self.widget_present(PaneRole::Runner);
                self.widgets.runner_enabled = Some(add);
                if !add {
                    self.widgets.runner = Default::default();
                    self.custom_pane_presets.remove(&PaneRole::Runner);
                }
            }
            ServicePreset | RunnerPreset => self.toggle_picker(c),
            ChoosePaneWidgetPreset(role, choice) => {
                let Some(trigger) = PaneWidgetPreset::trigger(role) else {
                    return SettingsAction::None;
                };
                self.choose_pane_widget_preset(role, choice);
                self.finish_picker_choice(trigger);
            }
            RunnerDuration | RunnerWarnings => self.toggle_picker(c),
            ChooseRunnerDuration(value) => {
                self.widgets.runner.show_duration = value;
                self.finish_picker_choice(RunnerDuration);
            }
            ChooseRunnerWarnings(value) => {
                self.widgets.runner.show_warnings = value;
                self.finish_picker_choice(RunnerWarnings);
            }
            CargoTestShortcut => self.widgets.hide_cargo_test = !self.widgets.hide_cargo_test,
            CargoCheckShortcut => self.widgets.hide_cargo_check = !self.widgets.hide_cargo_check,
            ServiceLabel | RunnerLabel | CustomPaneWidgetPreset(_) => self.select_all = true,
            Save => {
                let mut widgets = self.widgets.clone();
                for (config, baseline) in [
                    (&mut widgets.service, &self.pane_widget_baseline.service),
                    (&mut widgets.runner, &self.pane_widget_baseline.runner),
                ] {
                    if config.preset != baseline.preset {
                        config.preset = config
                            .preset
                            .as_deref()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(str::to_owned);
                    }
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

    fn choose_pane_widget_preset(&mut self, role: PaneRole, choice: PaneWidgetPreset) {
        let current = self.selected_pane_widget_preset(role);
        if current == Some(choice) {
            return;
        }
        let value = match role {
            PaneRole::Service => &mut self.widgets.service.preset,
            PaneRole::Runner => &mut self.widgets.runner.preset,
            PaneRole::Agent => return,
        };
        if current == Some(PaneWidgetPreset::Custom) || choice == PaneWidgetPreset::Custom {
            let custom = self.custom_pane_presets.entry(role).or_default();
            custom.active = choice == PaneWidgetPreset::Custom;
            if custom.active {
                *value = Some(custom.previous.take().unwrap_or_default());
                return;
            }
            custom.previous = value.take();
        }
        *value = choice.key().map(str::to_owned);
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

fn pane_widget_choice_label(value: Option<bool>) -> &'static str {
    match value {
        None => "Project default",
        Some(true) => "Show",
        Some(false) => "Hide",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_detail_options_change_only_after_selection() {
        use winit::keyboard::{Key, ModifiersState, NamedKey};

        let mut dialog = SettingsDialog::default();
        let press = |dialog: &mut SettingsDialog, key| {
            dialog.key(&Key::Named(key), ModifiersState::empty())
        };
        dialog.begin(Vec::new());
        dialog.activate(WidgetsPage);
        dialog.widgets_saved = true;
        dialog.activate(RunnerDuration);
        assert_eq!(dialog.picker_expanded(RunnerDuration), Some(true));
        assert_eq!(dialog.widgets.runner.show_duration, None);
        assert!(dialog.widgets_saved);
        press(&mut dialog, NamedKey::Tab);
        assert_eq!(dialog.focus, ChooseRunnerDuration(None));
        press(&mut dialog, NamedKey::ArrowDown);
        press(&mut dialog, NamedKey::ArrowDown);
        press(&mut dialog, NamedKey::Enter);
        assert_eq!(dialog.focus, RunnerDuration);
        assert_eq!(dialog.picker_expanded(RunnerDuration), Some(false));
        assert_eq!(dialog.widgets.runner.show_duration, Some(false));
        assert!(!dialog.widgets_saved);

        dialog.activate(RunnerWarnings);
        press(&mut dialog, NamedKey::ArrowDown);
        press(&mut dialog, NamedKey::ArrowDown);
        press(&mut dialog, NamedKey::Escape);
        assert_eq!(dialog.focus, RunnerWarnings);
        assert_eq!(dialog.widgets.runner.show_warnings, None);
        press(&mut dialog, NamedKey::ArrowRight);
        assert_eq!(dialog.widgets.runner.show_warnings, Some(true));

        let SettingsAction::SaveWidgets(saved) = dialog.activate(Save) else {
            panic!("expected a pane widget save");
        };
        assert_eq!(saved.runner.show_duration, Some(false));
        assert_eq!(saved.runner.show_warnings, Some(true));
        dialog.activate(RunnerWarnings);
        assert_eq!(
            dialog.picker_option_selected(ChooseRunnerWarnings(Some(true))),
            Some(true)
        );
        dialog.activate(ChooseRunnerWarnings(None));
        assert_eq!(dialog.widgets.runner.show_warnings, None);
    }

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
    fn custom_preset_drafts_survive_named_choices_and_clean_snapshots() {
        use PaneWidgetPreset::{CargoCheck, Command, Custom, ProjectDefault};

        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        dialog.set_automatic_widgets(true, true);
        let mut baseline = WorkspaceWidgets::default();
        baseline.service.preset = Some("command".into());
        baseline.runner.preset = Some("  imported  ".into());
        dialog.reset_pane_widget_draft(baseline.clone());
        dialog.activate(WidgetsPage);

        let choose = |dialog: &mut SettingsDialog, role, preset| {
            let trigger = PaneWidgetPreset::trigger(role).unwrap();
            dialog.activate(trigger);
            assert_eq!(dialog.picker_expanded(trigger), Some(true));
            dialog.activate(ChoosePaneWidgetPreset(role, preset));
            assert_eq!(dialog.focus, trigger);
        };

        let service = CustomPaneWidgetPreset(PaneRole::Service);
        let runner = CustomPaneWidgetPreset(PaneRole::Runner);
        choose(&mut dialog, PaneRole::Service, Custom);
        dialog.set_value(service, "preview");
        choose(&mut dialog, PaneRole::Service, Command);
        assert!(dialog.value(service).is_none());
        dialog.receive_pane_widget_snapshot(baseline);
        choose(&mut dialog, PaneRole::Service, Custom);
        assert_eq!(dialog.value(service), Some("preview"));
        dialog.set_value(service, "command");
        assert_eq!(dialog.value(service), Some("command"));
        assert_eq!(
            dialog.selected_pane_widget_preset(PaneRole::Service),
            Some(Custom)
        );

        assert_eq!(dialog.value(runner), Some("  imported  "));
        let SettingsAction::SaveWidgets(saved) = dialog.activate(Save) else {
            panic!("expected a pane widget save");
        };
        assert_eq!(saved.runner.preset.as_deref(), Some("  imported  "));
        dialog.set_value(runner, "  checker  ");
        choose(&mut dialog, PaneRole::Runner, CargoCheck);
        choose(&mut dialog, PaneRole::Runner, ProjectDefault);
        let SettingsAction::SaveWidgets(saved) = dialog.activate(Save) else {
            panic!("expected a pane widget save");
        };
        assert_eq!(saved.runner.preset, None);
        choose(&mut dialog, PaneRole::Runner, Custom);
        assert_eq!(dialog.value(runner), Some("  checker  "));
        let SettingsAction::SaveWidgets(saved) = dialog.activate(Save) else {
            panic!("expected a pane widget save");
        };
        assert_eq!(saved.runner.preset.as_deref(), Some("checker"));

        dialog.set_value(runner, " ");
        let SettingsAction::SaveWidgets(saved) = dialog.activate(Save) else {
            panic!("expected a pane widget save");
        };
        assert_eq!(saved.runner.preset, None);
        dialog.activate(RunnerWidget);
        choose(&mut dialog, PaneRole::Runner, Custom);
        assert_eq!(dialog.value(runner), Some(""));
    }

    #[test]
    fn legacy_custom_presets_are_shown_as_editable_values() {
        let mut dialog = SettingsDialog::default();
        dialog.begin(Vec::new());
        let mut widgets = WorkspaceWidgets::default();
        widgets.service.preset = Some("custom".into());
        widgets.runner.preset = Some("service".into());
        dialog.reset_pane_widget_draft(widgets);
        dialog.activate(WidgetsPage);
        assert!(dialog.label(ServicePreset).contains("Custom"));
        assert!(dialog.label(RunnerPreset).contains("Custom"));
        for value in ["custom", "service"] {
            assert!(
                dialog
                    .control_order()
                    .any(|control| dialog.value(control) == Some(value))
            );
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
