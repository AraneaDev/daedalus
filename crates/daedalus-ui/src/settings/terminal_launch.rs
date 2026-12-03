use super::{Control, SettingsAction, SettingsDialog};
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

#[derive(Clone, Debug)]
pub(super) struct TerminalLaunchForm {
    pub workspace: WorkspaceId,
    pub mode: TerminalLaunchMode,
    pub navigation: u64,
    pub pending: Option<Uuid>,
    pub(super) advanced: bool,
    executable: String,
    arguments: String,
    shell: String,
    environment: String,
}

impl TerminalLaunchForm {
    fn new(workspace: WorkspaceId, mode: TerminalLaunchMode, navigation: u64) -> Self {
        Self {
            workspace,
            mode,
            navigation,
            pending: None,
            advanced: false,
            executable: String::new(),
            arguments: String::new(),
            shell: String::new(),
            environment: String::new(),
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
            rows.push(vec![Role]);
            dialog.append_picker_options(&mut rows, Role);
        }
        rows.extend([vec![Executable], vec![LaunchArguments]]);
        if self.mode.replaced_pane().is_none() {
            rows.push(vec![TerminalLaunchAdvanced]);
            if self.advanced {
                rows.extend([vec![LaunchShell], vec![LaunchEnvironment]]);
            }
        }
        rows.push(vec![Cancel, LaunchCustomTerminal]);
        rows
    }

    pub(super) fn enabled(&self, control: Control, role_picker_open: bool) -> bool {
        use Control::*;
        match control {
            CloseSettings | Cancel | Executable | LaunchArguments | LaunchCustomTerminal => true,
            Role => self.mode.can_choose_role(),
            ChooseRole(_) => self.mode.can_choose_role() && role_picker_open,
            TerminalLaunchAdvanced => self.mode.replaced_pane().is_none(),
            LaunchShell | LaunchEnvironment => self.mode.replaced_pane().is_none() && self.advanced,
            _ => false,
        }
    }

    fn options(&self) -> Result<TerminalLaunchOptions, (Control, &'static str)> {
        let executable = self.executable.trim();
        let command = if executable.is_empty() {
            if !self.mode.can_choose_role() || !self.arguments.is_empty() {
                return Err((Control::Executable, "Enter an executable."));
            }
            None
        } else {
            let mut argv = vec![executable.into()];
            if !self.arguments.is_empty() {
                argv.extend(
                    self.arguments
                        .split('\n')
                        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned()),
                );
            }
            Some(argv)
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
    ) {
        self.begin(Vec::new());
        self.page = super::Page::TerminalLaunch;
        self.terminal_launch = Some(TerminalLaunchForm::new(workspace, mode, navigation));
        self.focus = if mode.can_choose_role() {
            Control::Role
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
        settings.open_terminal_launch(WorkspaceId::new(), TerminalLaunchMode::AddAgent, 0);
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
    fn scrolling_an_input_offscreen_never_moves_focus_to_start() {
        let mut settings = SettingsDialog::default();
        settings.open_terminal_launch(WorkspaceId::new(), TerminalLaunchMode::AddAgent, 0);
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
