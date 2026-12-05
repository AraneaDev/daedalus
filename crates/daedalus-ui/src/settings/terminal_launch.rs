use super::{Control, SettingsAction, SettingsDialog};
use crate::agent_preset::AgentPreset;
use crate::assignments::Assignment;
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct TerminalLaunchOptions {
    pub command: Option<Vec<String>>,
    pub shell: Option<String>,
    pub env: HashMap<String, String>,
}

#[derive(Clone, Copy, Debug)]
pub enum TerminalLaunchMode {
    AddTerminal(PaneRole),
    AddAgent,
    ReplaceAgent(PaneId),
}

impl TerminalLaunchMode {
    pub fn role(self) -> PaneRole {
        match self {
            Self::AddTerminal(role) => role,
            Self::AddAgent | Self::ReplaceAgent(_) => PaneRole::Agent,
        }
    }

    pub fn replaced_pane(self) -> Option<PaneId> {
        match self {
            Self::ReplaceAgent(pane) => Some(pane),
            _ => None,
        }
    }

    pub(super) fn can_choose_role(self) -> bool {
        matches!(self, Self::AddTerminal(_))
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::AddTerminal(_) => "Add terminal",
            Self::AddAgent => "Add agent",
            Self::ReplaceAgent(_) => "Replace agent",
        }
    }

    pub(super) fn progress(self) -> &'static str {
        match self {
            Self::AddTerminal(_) => "Starting terminal…",
            Self::AddAgent => "Starting agent…",
            Self::ReplaceAgent(_) => "Replacing agent…",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalPreset {
    BuiltIn(AgentPreset),
    Custom,
    Saved(usize),
}

impl TerminalPreset {
    const BUILT_INS: [Self; 5] = [
        Self::BuiltIn(AgentPreset::Shell),
        Self::BuiltIn(AgentPreset::Codex),
        Self::BuiltIn(AgentPreset::Claude),
        Self::BuiltIn(AgentPreset::Agy),
        Self::Custom,
    ];
}

#[derive(Clone, Debug)]
pub(super) struct TerminalLaunchForm {
    pub workspace: WorkspaceId,
    pub mode: TerminalLaunchMode,
    pub navigation: u64,
    pub pending: Option<Uuid>,
    pub(super) advanced: bool,
    pub(super) preset: TerminalPreset,
    assignments: Vec<Assignment>,
    executable: String,
    arguments: String,
    shell: String,
    environment: String,
}

impl TerminalLaunchForm {
    fn new(
        workspace: WorkspaceId,
        mode: TerminalLaunchMode,
        navigation: u64,
        assignments: Vec<Assignment>,
    ) -> Self {
        Self {
            workspace,
            mode,
            navigation,
            pending: None,
            advanced: false,
            preset: if mode.can_choose_role() {
                TerminalPreset::BuiltIn(AgentPreset::Shell)
            } else {
                TerminalPreset::Custom
            },
            assignments,
            executable: String::new(),
            arguments: String::new(),
            shell: String::new(),
            environment: String::new(),
        }
    }

    pub(super) fn can_choose_role(&self) -> bool {
        self.mode.can_choose_role() && !matches!(self.preset, TerminalPreset::Saved(_))
    }

    pub(super) fn preset_options(&self) -> impl Iterator<Item = Control> {
        TerminalPreset::BUILT_INS
            .into_iter()
            .chain((0..self.assignments.len()).map(TerminalPreset::Saved))
            .map(Control::ChooseLaunchPreset)
    }

    fn selected_assignment(&self) -> Option<&Assignment> {
        match self.preset {
            TerminalPreset::Saved(index) => self.assignments.get(index),
            _ => None,
        }
    }

    fn preset_label(&self, preset: TerminalPreset) -> String {
        match preset {
            TerminalPreset::BuiltIn(AgentPreset::Shell) => "Default shell".into(),
            TerminalPreset::BuiltIn(AgentPreset::Codex) => "Codex".into(),
            TerminalPreset::BuiltIn(AgentPreset::Claude) => "Claude".into(),
            TerminalPreset::BuiltIn(AgentPreset::Agy) => "Antigravity".into(),
            TerminalPreset::Custom => "Custom command".into(),
            TerminalPreset::Saved(index) => self
                .assignments
                .get(index)
                .map(|assignment| format!("{} · Saved", assignment.name))
                .unwrap_or_default(),
        }
    }

    pub(super) fn value(&self, control: Control) -> Option<&str> {
        Some(match control {
            Control::Executable => &self.executable,
            Control::LaunchArguments => &self.arguments,
            Control::LaunchShell => &self.shell,
            Control::LaunchEnvironment => &self.environment,
            _ => return None,
        })
    }

    pub(super) fn field(&mut self, control: Control) -> Option<&mut String> {
        Some(match control {
            Control::Executable => &mut self.executable,
            Control::LaunchArguments => &mut self.arguments,
            Control::LaunchShell => &mut self.shell,
            Control::LaunchEnvironment => &mut self.environment,
            _ => return None,
        })
    }

    pub(super) fn rows(&self, dialog: &SettingsDialog) -> Vec<Vec<Control>> {
        use Control::*;
        let mut rows = vec![vec![]];
        if self.mode.can_choose_role() {
            rows.push(vec![LaunchPreset]);
            dialog.append_picker_options(&mut rows, LaunchPreset);
            rows.push(vec![Role]);
            dialog.append_picker_options(&mut rows, Role);
        }
        if self.preset == TerminalPreset::Custom {
            rows.extend([vec![Executable], vec![LaunchArguments]]);
        }
        if self.mode.replaced_pane().is_none() {
            rows.push(vec![TerminalLaunchAdvanced]);
            if self.advanced {
                rows.extend([vec![LaunchShell], vec![LaunchEnvironment]]);
            }
        }
        rows.push(vec![Cancel, LaunchCustomTerminal]);
        rows
    }

    pub(super) fn enabled(&self, control: Control, picker: Option<Control>) -> bool {
        match control {
            Control::Executable | Control::LaunchArguments => self.preset == TerminalPreset::Custom,
            Control::LaunchPreset => self.mode.can_choose_role(),
            Control::ChooseLaunchPreset(preset) => {
                picker == Some(Control::LaunchPreset)
                    && match preset {
                        TerminalPreset::Saved(index) => self.assignments.get(index).is_some(),
                        _ => true,
                    }
            }
            Control::CloseSettings | Control::Cancel | Control::LaunchCustomTerminal => true,
            Control::Role => self.can_choose_role(),
            Control::ChooseRole(_) => self.can_choose_role() && picker == Some(Control::Role),
            Control::TerminalLaunchAdvanced => self.mode.replaced_pane().is_none(),
            Control::LaunchShell | Control::LaunchEnvironment => {
                self.mode.replaced_pane().is_none() && self.advanced
            }
            _ => false,
        }
    }

    fn options(&self) -> Result<TerminalLaunchOptions, (Control, &'static str)> {
        let command = match self.preset {
            TerminalPreset::BuiltIn(agent) => agent.command(),
            TerminalPreset::Saved(_) => self.selected_assignment().and_then(|assignment| {
                (!assignment.argv.is_empty() && !assignment.uses_default_shell())
                    .then(|| assignment.argv.clone())
            }),
            TerminalPreset::Custom => {
                let executable = self.executable.trim();
                if executable.is_empty() {
                    return Err((Control::Executable, "Enter an executable."));
                }
                let mut argv = vec![executable.into()];
                if !self.arguments.is_empty() {
                    argv.extend(
                        self.arguments
                            .split('\n')
                            .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned()),
                    );
                }
                Some(argv)
            }
        };
        let mut env = HashMap::new();
        let mut shell = None;
        if self.mode.replaced_pane().is_none() {
            for line in self
                .environment
                .lines()
                .filter(|line| !line.trim().is_empty())
            {
                let pair = line.split_once('=').filter(|(key, _)| valid_env_name(key));
                let Some((key, value)) = pair else {
                    return Err((
                        Control::LaunchEnvironment,
                        "Enter each environment variable as NAME=value.",
                    ));
                };
                env.insert(key.to_owned(), value.to_owned());
            }
            let value = self.shell.trim();
            if !value.is_empty() {
                shell = Some(value.into());
            }
        }
        Ok(TerminalLaunchOptions {
            command,
            shell,
            env,
        })
    }

    pub(super) fn label(&self, control: Control) -> Option<String> {
        use super::assignments::role_label;
        Some(
            match control {
                Control::LaunchPreset => {
                    return Some(format!("Preset   {}", self.preset_label(self.preset)));
                }
                Control::ChooseLaunchPreset(preset) => return Some(self.preset_label(preset)),
                Control::Role => return Some(format!("Role   {}", role_label(self.mode.role()))),
                Control::ChooseRole(role) => role_label(role),
                Control::TerminalLaunchAdvanced if self.advanced => "Hide advanced options",
                Control::TerminalLaunchAdvanced => "Advanced launch options",
                Control::LaunchCustomTerminal => match self.mode {
                    TerminalLaunchMode::AddTerminal(_) => "Start terminal",
                    TerminalLaunchMode::AddAgent => "Start agent",
                    TerminalLaunchMode::ReplaceAgent(_) => "Replace agent",
                },
                _ => return None,
            }
            .into(),
        )
    }
}

fn valid_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

impl SettingsDialog {
    pub fn open_terminal_launch(
        &mut self,
        workspace: WorkspaceId,
        mode: TerminalLaunchMode,
        navigation: u64,
        assignments: Vec<Assignment>,
    ) {
        self.begin(Vec::new());
        self.page = super::Page::TerminalLaunch;
        self.terminal_launch = Some(TerminalLaunchForm::new(
            workspace,
            mode,
            navigation,
            assignments,
        ));
        self.focus = if mode.can_choose_role() {
            Control::LaunchPreset
        } else {
            Control::Executable
        };
    }

    pub fn is_terminal_launch(&self) -> bool {
        self.terminal_launch.is_some()
    }

    pub fn start_terminal_launch(&mut self, ticket: Uuid, navigation: u64) {
        if let Some(form) = &mut self.terminal_launch {
            form.pending = Some(ticket);
            form.navigation = navigation;
            self.error = None;
        }
    }

    pub fn finish_terminal_launch(&mut self, ticket: Uuid, result: Result<(), String>) {
        let Some(form) = self
            .terminal_launch
            .as_mut()
            .filter(|form| form.pending == Some(ticket))
        else {
            return;
        };
        form.pending = None;
        match result {
            Ok(()) => self.open = false,
            Err(error) => self.error = Some(error),
        }
    }

    pub fn interrupt_terminal_launch(&mut self) {
        if let Some(ticket) = self.terminal_launch.as_ref().and_then(|form| form.pending) {
            self.finish_terminal_launch(
                ticket,
                Err("Connection lost. Check the terminals before trying again.".into()),
            );
        }
    }

    pub(super) fn terminal_launch_control(&mut self, control: Control) -> SettingsAction {
        let Some(form) = &mut self.terminal_launch else {
            return SettingsAction::None;
        };
        match control {
            Control::CloseSettings | Control::Cancel => SettingsAction::Cancel,
            Control::LaunchPreset => {
                self.toggle_picker(Control::LaunchPreset);
                SettingsAction::None
            }
            Control::ChooseLaunchPreset(preset) => {
                form.preset = preset;
                if let Some(assignment) = form.selected_assignment() {
                    form.mode = TerminalLaunchMode::AddTerminal(assignment.role);
                }
                self.finish_picker_choice(Control::LaunchPreset);
                SettingsAction::None
            }
            Control::Role => {
                self.toggle_picker(Control::Role);
                SettingsAction::None
            }
            Control::ChooseRole(role) => {
                form.mode = TerminalLaunchMode::AddTerminal(role);
                self.finish_picker_choice(Control::Role);
                SettingsAction::None
            }
            Control::TerminalLaunchAdvanced => {
                form.advanced = !form.advanced;
                self.revision = self.revision.wrapping_add(1);
                SettingsAction::None
            }
            Control::LaunchCustomTerminal => match form.options() {
                Ok(options) => SettingsAction::LaunchTerminal {
                    workspace: form.workspace,
                    mode: form.mode,
                    navigation: form.navigation,
                    options,
                    assignment: form.selected_assignment().cloned(),
                },
                Err((control, error)) => {
                    if control == Control::LaunchEnvironment && !form.advanced {
                        form.advanced = true;
                        self.revision = self.revision.wrapping_add(1);
                    }
                    self.error = Some(error.into());
                    self.invalid_field = Some(control);
                    self.set_focus(control);
                    SettingsAction::None
                }
            },
            _ => SettingsAction::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::{Key, ModifiersState, NamedKey};

    #[test]
    fn a_short_agent_form_shows_both_command_fields_and_the_footer() {
        let mut settings = SettingsDialog::default();
        settings.open_terminal_launch(
            WorkspaceId::new(),
            TerminalLaunchMode::AddAgent,
            0,
            Vec::new(),
        );
        let modal = settings.modal_rect(520., 350., 1.);
        let layout = settings.layout(modal, 1.);
        for control in [
            Control::Executable,
            Control::LaunchArguments,
            Control::LaunchCustomTerminal,
        ] {
            let bounds = layout
                .controls
                .iter()
                .find_map(|(visible, bounds)| (*visible == control).then_some(bounds))
                .expect("command fields and launch action are visible");
            assert!(bounds.bottom() <= modal.bottom());
            if control == Control::LaunchArguments {
                assert!(bounds.height >= 75. * layout.unit);
            }
        }
    }

    #[test]
    fn compact_terminal_presets_keep_keyboard_focus_visible_and_preserve_custom_arguments() {
        let mut settings = SettingsDialog::default();
        settings.open_terminal_launch(
            WorkspaceId::new(),
            TerminalLaunchMode::AddTerminal(PaneRole::Service),
            0,
            Vec::new(),
        );
        let preset = settings
            .control_order()
            .find(|&control| settings.label(control).starts_with("Preset   "))
            .expect("Add terminal offers a preset picker");
        let modal = settings.modal_rect(320., 262., 1.);
        let press = |settings: &mut SettingsDialog, key| {
            settings.key(&Key::Named(key), ModifiersState::empty())
        };
        let visible = |settings: &SettingsDialog, control| {
            settings
                .layout(modal, 1.)
                .controls
                .iter()
                .any(|(item, bounds)| *item == control && bounds.bottom() <= modal.bottom())
        };
        let choose = |settings: &mut SettingsDialog, arrows, label| {
            settings.set_focus(preset);
            assert!(visible(settings, preset));
            press(settings, NamedKey::Enter);
            for _ in 0..arrows {
                press(settings, NamedKey::ArrowDown);
                assert!(visible(settings, settings.focus));
                assert!(visible(settings, Control::LaunchCustomTerminal));
            }
            assert_eq!(settings.label(settings.focus), label);
            press(settings, NamedKey::Enter);
            assert_eq!(settings.focus, preset);
            assert!(visible(settings, preset));
        };
        choose(&mut settings, 5, "Custom command");
        settings.set_value(Control::Executable, "local-check");
        settings.set_value(Control::LaunchArguments, "--flag\n\n  with spaces  \n");
        for (label, argv) in [
            ("Codex", vec!["codex"]),
            ("Claude", vec!["claude"]),
            ("Antigravity", vec!["agy"]),
        ] {
            settings.activate(preset);
            let option = settings
                .control_order()
                .find(|&control| settings.label(control) == label)
                .unwrap();
            settings.activate(option);
            let SettingsAction::LaunchTerminal { options, .. } =
                settings.activate(Control::LaunchCustomTerminal)
            else {
                panic!("a built-in preset should launch");
            };
            assert_eq!(options.command.unwrap(), argv);
        }
        choose(&mut settings, 2, "Custom command");
        let SettingsAction::LaunchTerminal { options, .. } =
            settings.activate(Control::LaunchCustomTerminal)
        else {
            panic!("the restored custom preset should launch");
        };
        assert_eq!(
            options.command.unwrap(),
            ["local-check", "--flag", "", "  with spaces  ", ""]
        );
    }

    #[test]
    fn scrolling_an_input_offscreen_never_moves_focus_to_start() {
        let mut settings = SettingsDialog::default();
        settings.open_terminal_launch(
            WorkspaceId::new(),
            TerminalLaunchMode::AddAgent,
            0,
            Vec::new(),
        );
        settings.set_value(Control::Executable, "local-agent");
        settings.activate(Control::TerminalLaunchAdvanced);
        settings.set_focus(Control::Executable);
        let modal = settings.modal_rect(320., 262., 1.);
        let layout = settings.layout(modal, 1.);
        settings.scroll_to_fraction(1., &layout, 1.);
        assert_eq!(settings.focus, Control::CloseSettings);
        assert!(matches!(
            settings.key(&Key::Named(NamedKey::Enter), ModifiersState::empty()),
            SettingsAction::Cancel
        ));
    }
}
