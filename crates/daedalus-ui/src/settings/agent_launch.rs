use super::{Control, SettingsAction, SettingsDialog};
use daedalus_proto::{PaneId, WorkspaceId};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct AgentLaunchOptions {
    pub argv: Vec<String>,
    pub shell: Option<String>,
    pub env: HashMap<String, String>,
}

#[derive(Clone, Debug)]
pub(super) struct AgentLaunchForm {
    pub workspace: WorkspaceId,
    pub replace: Option<PaneId>,
    pub navigation: u64,
    pub pending: Option<Uuid>,
    pub(super) advanced: bool,
    executable: String,
    arguments: String,
    shell: String,
    environment: String,
}

impl AgentLaunchForm {
    fn new(workspace: WorkspaceId, replace: Option<PaneId>, navigation: u64) -> Self {
        Self {
            workspace,
            replace,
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
            Control::AgentArguments => &self.arguments,
            Control::AgentShell => &self.shell,
            Control::AgentEnvironment => &self.environment,
            _ => return None,
        })
    }

    pub(super) fn field(&mut self, control: Control) -> Option<&mut String> {
        Some(match control {
            Control::Executable => &mut self.executable,
            Control::AgentArguments => &mut self.arguments,
            Control::AgentShell => &mut self.shell,
            Control::AgentEnvironment => &mut self.environment,
            _ => return None,
        })
    }

    pub(super) fn rows(&self) -> Vec<Vec<Control>> {
        use Control::*;
        let mut rows = vec![vec![], vec![Executable], vec![AgentArguments]];
        if self.replace.is_none() {
            rows.push(vec![AgentLaunchAdvanced]);
            if self.advanced {
                rows.extend([vec![AgentShell], vec![AgentEnvironment]]);
            }
        }
        rows.push(vec![Cancel, LaunchCustomAgent]);
        rows
    }

    pub(super) fn enabled(&self, control: Control) -> bool {
        use Control::*;
        match control {
            CloseSettings | Cancel | Executable | AgentArguments | LaunchCustomAgent => true,
            AgentLaunchAdvanced => self.replace.is_none(),
            AgentShell | AgentEnvironment => self.replace.is_none() && self.advanced,
            _ => false,
        }
    }

    fn options(&self) -> Result<AgentLaunchOptions, (Control, &'static str)> {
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
        let mut env = HashMap::new();
        let mut shell = None;
        if self.replace.is_none() {
            for line in self
                .environment
                .lines()
                .filter(|line| !line.trim().is_empty())
            {
                let pair = line.split_once('=').filter(|(key, _)| valid_env_name(key));
                let Some((key, value)) = pair else {
                    return Err((
                        Control::AgentEnvironment,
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
        Ok(AgentLaunchOptions { argv, shell, env })
    }

    pub(super) fn label(&self, control: Control) -> Option<&'static str> {
        match control {
            Control::AgentLaunchAdvanced if self.advanced => Some("Hide advanced options"),
            Control::AgentLaunchAdvanced => Some("Advanced launch options"),
            Control::LaunchCustomAgent if self.replace.is_some() => Some("Replace agent"),
            Control::LaunchCustomAgent => Some("Start agent"),
            _ => None,
        }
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
    pub fn open_agent_launch(
        &mut self,
        workspace: WorkspaceId,
        replace: Option<PaneId>,
        navigation: u64,
    ) {
        self.begin(Vec::new());
        self.page = super::Page::AgentLaunch;
        self.agent_launch = Some(AgentLaunchForm::new(workspace, replace, navigation));
        self.focus = Control::Executable;
    }

    pub fn is_agent_launch(&self) -> bool {
        self.agent_launch.is_some()
    }

    pub fn start_agent_launch(&mut self, ticket: Uuid, navigation: u64) {
        if let Some(form) = &mut self.agent_launch {
            form.pending = Some(ticket);
            form.navigation = navigation;
            self.error = None;
        }
    }

    pub fn finish_agent_launch(&mut self, ticket: Uuid, result: Result<(), String>) {
        let Some(form) = self
            .agent_launch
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

    pub fn interrupt_agent_launch(&mut self) {
        if let Some(ticket) = self.agent_launch.as_ref().and_then(|form| form.pending) {
            self.finish_agent_launch(
                ticket,
                Err("Connection lost. Check the terminals before trying again.".into()),
            );
        }
    }

    pub(super) fn agent_launch_control(&mut self, control: Control) -> SettingsAction {
        let Some(form) = &mut self.agent_launch else {
            return SettingsAction::None;
        };
        match control {
            Control::CloseSettings | Control::Cancel => SettingsAction::Cancel,
            Control::AgentLaunchAdvanced => {
                form.advanced = !form.advanced;
                self.revision = self.revision.wrapping_add(1);
                SettingsAction::None
            }
            Control::LaunchCustomAgent => match form.options() {
                Ok(options) => SettingsAction::LaunchAgent {
                    workspace: form.workspace,
                    replace: form.replace,
                    navigation: form.navigation,
                    options,
                },
                Err((control, error)) => {
                    if control == Control::AgentEnvironment && !form.advanced {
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
        settings.open_agent_launch(WorkspaceId::new(), None, 0);
        let modal = settings.modal_rect(520., 350., 1.);
        let layout = settings.layout(modal, 1.);
        for control in [
            Control::Executable,
            Control::AgentArguments,
            Control::LaunchCustomAgent,
        ] {
            let bounds = layout
                .controls
                .iter()
                .find_map(|(visible, bounds)| (*visible == control).then_some(bounds))
                .expect("command fields and launch action are visible");
            assert!(bounds.bottom() <= modal.bottom());
            if control == Control::AgentArguments {
                assert!(bounds.height >= 75. * layout.unit);
            }
        }
    }

    #[test]
    fn scrolling_an_input_offscreen_never_moves_focus_to_start() {
        let mut settings = SettingsDialog::default();
        settings.open_agent_launch(WorkspaceId::new(), None, 0);
        settings.set_value(Control::Executable, "local-agent");
        settings.activate(Control::AgentLaunchAdvanced);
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
