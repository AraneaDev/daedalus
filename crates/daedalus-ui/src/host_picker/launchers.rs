//! Saved launchers remain inert until the exact reviewed invocation is selected.
use super::{Choice, DaedalusApp, HostEdit, MachinePicker, SessionAction, row};
use daedalus_proto::hosts::SavedLauncher;
use daedalus_ui::state::LauncherChoice as Action;

fn launcher(action: Action) -> Choice {
    Choice::Launcher(Box::new(action))
}

impl DaedalusApp {
    pub(super) fn append_launcher_choices(&self, choices: &mut Vec<SessionAction>) {
        choices.push(row(launcher(Action::Add), "Add custom launcher"));
        for spec in self.machines.available_launchers() {
            for (action, label) in [
                (Action::ReviewConnect(spec.clone()), "Review and connect"),
                (Action::Edit(spec.clone()), "Edit launcher"),
                (Action::ReviewRemove(spec.clone()), "Remove launcher"),
            ] {
                choices.push(row(launcher(action), format!("{label} · {}", spec.name)));
            }
        }
    }

    fn review_launcher(&mut self, spec: &SavedLauncher, action: Action, label: &'static str) {
        let mut choices = vec![row(Choice::Refresh, "Cancel")];
        // The palette scrolls by row and clips long labels. Preserve every
        // character of the quoted invocation across short, inert rows.
        let details = format!(
            "{} · token_env {} · {}",
            spec.name,
            spec.token_env.as_deref().unwrap_or("none"),
            spec.preview()
        );
        let chars: Vec<_> = details.chars().collect();
        choices.extend(
            chars
                .chunks(24)
                .map(|part| row(Choice::Refresh, part.iter().collect::<String>())),
        );
        choices.push(row(launcher(action), label));
        self.show_machine_picker(MachinePicker {
            title: "Review custom launcher",
            hint: "Check the program and all arguments · Esc cancels",
            search: false,
            choices,
        });
    }

    fn check_launcher(&self, spec: &SavedLauncher) -> Result<(), String> {
        if self
            .machines
            .available_launchers()
            .any(|entry| entry == spec)
        {
            Ok(())
        } else {
            Err("Launcher changed. Reopen Machines and review again.".into())
        }
    }

    pub(super) fn run_launcher(&mut self, action: Action, value: String) -> Result<(), String> {
        match action {
            Action::Add | Action::Edit(_) => {
                let previous = if let Action::Edit(spec) = action {
                    self.check_launcher(&spec)?;
                    Some(spec)
                } else {
                    None
                };
                let input = previous.as_ref().map(|spec| {
                    serde_json::json!({
                        "name":spec.name, "argv":spec.argv, "token_env":spec.token_env
                    })
                    .to_string()
                });
                self.machine_field(
                    "Custom launcher JSON",
                    r#"{"name":"Lab","argv":["wsl","-d","Linux Box"]}"#,
                    launcher(Action::ReviewInput(previous)),
                    "Review · Optional token_env · Never paste credentials",
                );
                if let Some(input) = input {
                    self.state.set_palette_query(input);
                }
            }
            Action::ReviewInput(previous) => {
                let mut proposed = SavedLauncher::parse(&value)?;
                if let Some(old) = &previous {
                    self.check_launcher(old)?;
                    proposed.id = old.id;
                }
                self.review_launcher(
                    &proposed,
                    Action::Save {
                        previous,
                        proposed: proposed.clone(),
                    },
                    "Save launcher without connecting",
                );
            }
            Action::Save { previous, proposed } => {
                let edit = if let Some(old) = previous {
                    self.check_launcher(&old)?;
                    HostEdit::ReplaceLauncher(proposed)
                } else {
                    HostEdit::SaveLauncher(proposed)
                };
                self.edit_machine(edit)?;
                self.open_machines();
            }
            Action::ReviewConnect(spec) => {
                self.check_launcher(&spec)?;
                self.review_launcher(
                    &spec,
                    Action::Connect(spec.clone()),
                    "Connect and run launcher",
                );
            }
            Action::ReviewRemove(spec) => {
                self.check_launcher(&spec)?;
                self.review_launcher(&spec, Action::Remove(spec.clone()), "Remove saved launcher");
            }
            Action::Connect(spec) => self.connect_launcher(&spec)?,
            Action::Remove(spec) => {
                self.check_launcher(&spec)?;
                self.edit_machine(HostEdit::Remove { id: spec.id })?;
                self.open_machines();
            }
        }
        Ok(())
    }
}
