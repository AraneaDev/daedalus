use super::{Control, PAGE_SIZE, SettingsAction, SettingsDialog};
use crate::assignments::Assignment;
use Control::*;
use daedalus_proto::PaneRole;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetExecutable {
    Custom,
    Codex,
    Claude,
    Antigravity,
    Cargo,
}

impl PresetExecutable {
    pub(super) const ALL: [Self; 5] = [
        Self::Custom,
        Self::Codex,
        Self::Claude,
        Self::Antigravity,
        Self::Cargo,
    ];

    fn command(self) -> Option<&'static str> {
        Some(match self {
            Self::Custom => return None,
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "agy",
            Self::Cargo => "cargo",
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::Custom => "Custom executable",
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::Antigravity => "Antigravity",
            Self::Cargo => "Cargo",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct AssignmentPage {
    drafts: Vec<Draft>,
    pub(super) selected: usize,
    pub(super) argument_page: usize,
}

impl AssignmentPage {
    pub(super) fn new(entries: Vec<Assignment>) -> Self {
        Self {
            drafts: entries.into_iter().map(Draft::from).collect(),
            ..Self::default()
        }
    }

    pub(super) fn len(&self) -> usize {
        self.drafts.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.drafts.is_empty()
    }

    pub(super) fn selected_role(&self) -> Option<PaneRole> {
        self.drafts.get(self.selected).map(|draft| draft.role)
    }
}

fn role_label(role: PaneRole) -> &'static str {
    match role {
        PaneRole::Agent => "Agent",
        PaneRole::Service => "Service",
        PaneRole::Runner => "Runner",
    }
}

#[derive(Clone, Debug)]
struct Draft {
    id: String,
    name: String,
    role: PaneRole,
    launch_after_saving: bool,
    executable: String,
    args: Vec<String>,
}

impl Draft {
    fn validated_assignment(&self) -> Result<Assignment, (Control, &'static str)> {
        if self.name.trim().is_empty() {
            return Err((Name, "Enter an assignment name."));
        }
        if self.executable.trim().is_empty() || self.executable.contains('\0') {
            return Err((Executable, "Enter an executable without a null character."));
        }
        if let Some(index) = self.args.iter().position(|arg| arg.contains('\0')) {
            return Err((
                Argument(index),
                "Remove the null character from this argument.",
            ));
        }
        Ok(Assignment {
            id: self.id.clone(),
            name: self.name.clone(),
            role: self.role,
            argv: std::iter::once(&self.executable)
                .chain(&self.args)
                .cloned()
                .collect(),
        })
    }
}

impl From<Assignment> for Draft {
    fn from(assignment: Assignment) -> Self {
        let mut argv = assignment.argv.into_iter();
        Self {
            id: assignment.id,
            name: assignment.name,
            role: assignment.role,
            launch_after_saving: false,
            executable: argv.next().unwrap_or_default(),
            args: argv.collect(),
        }
    }
}

impl SettingsDialog {
    pub(super) fn assignment_rows(&self, pages: Vec<Control>) -> Vec<Vec<Control>> {
        let mut rows = vec![pages, vec![Add, Agy, Claude, Codex]];
        if self.assignments.is_empty() {
            self.preset_launch_rows(&mut rows);
            rows.push(vec![Cancel, Save, Launch]);
            return rows;
        }
        let start = self.assignments.selected / 4 * 4;
        let choices: Vec<_> = (start..(start + 4).min(self.assignments.len()))
            .map(SelectAssignment)
            .collect();
        rows.extend(choices.chunks(2).map(<[_]>::to_vec));
        if self.assignments.len() > 4 {
            rows.push(vec![Prev, Next]);
        }
        rows.extend([vec![Name], vec![Role]]);
        self.append_picker_options(&mut rows, Role);
        rows.push(vec![Executable]);
        rows.push(vec![ExecutablePreset]);
        self.append_picker_options(&mut rows, ExecutablePreset);
        let count = self
            .assignments
            .drafts
            .get(self.assignments.selected)
            .map_or(0, |d| d.args.len());
        let start = self.assignments.argument_page * PAGE_SIZE;
        for i in start..(start + PAGE_SIZE).min(count) {
            rows.push(vec![Argument(i), DropArgument(i)]);
        }
        let mut buttons = vec![AddArgument];
        if count > PAGE_SIZE {
            buttons.extend([PreviousArguments, NextArguments]);
        }
        rows.push(buttons);
        rows.push(vec![LaunchAfterSaving, Remove]);
        self.preset_launch_rows(&mut rows);
        rows.push(vec![Cancel, Save, Launch]);
        rows
    }

    pub(super) fn assignment_label(&self, c: Control) -> Option<String> {
        if let Some(label) = self.preset_launch_label(c) {
            return Some(label);
        }
        let draft = self.assignments.drafts.get(self.assignments.selected);
        Some(match c {
            SelectAssignment(index) => {
                let entry = self.assignments.drafts.get(index)?;
                let name = if entry.name.trim().is_empty() {
                    "Untitled preset"
                } else {
                    &entry.name
                };
                format!("{name} · {}", role_label(entry.role))
            }
            Name => format!("Name   {}", draft.map_or("", |d| &d.name)),
            Role => format!(
                "Role · {}",
                self.assignments.selected_role().map_or("—", role_label)
            ),
            ChooseRole(role) => role_label(role).into(),
            ExecutablePreset => format!(
                "Executable preset · {}",
                self.selected_executable_preset().label()
            ),
            ChooseExecutablePreset(preset) => preset.label().into(),
            Executable | Argument(_) => format!(
                "{}   {}",
                c.field_label().unwrap(),
                self.value(c).unwrap_or_default()
            ),
            DropArgument(i) => format!("Remove argument {}", i + 1),
            AddArgument => "Add argument".into(),
            PreviousArguments => "‹ Arguments".into(),
            NextArguments => "Arguments ›".into(),
            Prev => "Previous".into(),
            Next => "Next".into(),
            Remove => "Remove assignment".into(),
            LaunchAfterSaving => "Launch after saving".into(),
            Add => "+ Command".into(),
            Agy => "+ Agy".into(),
            Claude => "+ Claude".into(),
            Codex => "+ Codex".into(),
            Launch => "Save & launch".into(),
            _ => return None,
        })
    }

    pub(super) fn selected_executable_preset(&self) -> PresetExecutable {
        let Some(command) = self.value(Executable) else {
            return PresetExecutable::Custom;
        };
        PresetExecutable::ALL
            .into_iter()
            .find(|preset| preset.command() == Some(command))
            .unwrap_or(PresetExecutable::Custom)
    }

    pub(super) fn assignment_enabled(&self, c: Control) -> bool {
        if let Some(enabled) = self.preset_launch_enabled(c) {
            return enabled;
        }
        match c {
            Prev | Next => self.assignments.drafts.len() > 1,
            SelectAssignment(index) => index < self.assignments.len(),
            ChooseRole(_) => self.picker_trigger() == Some(Role) && !self.assignments.is_empty(),
            ChooseExecutablePreset(_) => {
                self.picker_trigger() == Some(ExecutablePreset) && !self.assignments.is_empty()
            }
            PreviousArguments => self.assignments.argument_page > 0,
            NextArguments => self
                .assignments
                .drafts
                .get(self.assignments.selected)
                .is_some_and(|d| (self.assignments.argument_page + 1) * PAGE_SIZE < d.args.len()),
            Argument(i) | DropArgument(i) => self
                .assignments
                .drafts
                .get(self.assignments.selected)
                .is_some_and(|d| i < d.args.len()),
            Remove | Name | Role | Executable | ExecutablePreset | AddArgument | Launch
            | LaunchAfterSaving => !self.assignments.drafts.is_empty(),
            _ => true,
        }
    }

    pub(super) fn clear_launch_marks(&mut self) {
        for draft in &mut self.assignments.drafts {
            draft.launch_after_saving = false;
        }
    }

    pub(super) fn assignment_launch_checked(&self) -> Option<bool> {
        self.assignments
            .drafts
            .get(self.assignments.selected)
            .map(|draft| draft.launch_after_saving)
    }

    pub(super) fn assignment_field(&mut self) -> Option<&mut String> {
        let draft = self.assignments.drafts.get_mut(self.assignments.selected)?;
        match self.focus {
            Name => Some(&mut draft.name),
            Executable => Some(&mut draft.executable),
            Argument(i) => draft.args.get_mut(i),
            _ => None,
        }
    }

    pub(super) fn assignment_value(&self, control: Control) -> Option<&str> {
        let draft = self.assignments.drafts.get(self.assignments.selected)?;
        match control {
            Name => Some(&draft.name),
            Executable => Some(&draft.executable),
            Argument(i) => draft.args.get(i).map(String::as_str),
            _ => None,
        }
    }

    pub(super) fn apply_assignment_control(&mut self, c: Control) -> SettingsAction {
        if matches!(
            c,
            Add | Agy
                | Claude
                | Codex
                | Remove
                | ChooseRole(_)
                | AddArgument
                | DropArgument(_)
                | Save
                | Launch
        ) {
            self.clear_preset_launch_success();
        }
        match c {
            SelectAssignment(index) => self.assignments.selected = index,
            Prev => {
                self.assignments.selected =
                    (self.assignments.selected + self.assignments.drafts.len() - 1)
                        % self.assignments.drafts.len()
            }
            Next => {
                self.assignments.selected =
                    (self.assignments.selected + 1) % self.assignments.drafts.len()
            }
            Add | Agy | Claude | Codex => {
                let (executable, role) = match c {
                    Agy => ("agy", PaneRole::Agent),
                    Claude => ("claude", PaneRole::Agent),
                    Codex => ("codex", PaneRole::Agent),
                    _ => ("", PaneRole::Runner),
                };
                let assignment = Assignment {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: executable.into(),
                    role,
                    argv: vec![executable.into()],
                };
                self.assignments.selected = self.assignments.drafts.len();
                self.assignments.drafts.push(Draft::from(assignment));
                self.focus = Name;
                self.select_all = true;
            }
            Remove => {
                self.assignments.drafts.remove(self.assignments.selected);
                self.assignments.selected = self
                    .assignments
                    .selected
                    .min(self.assignments.drafts.len().saturating_sub(1));
                self.focus = if self.assignments.is_empty() {
                    Add
                } else {
                    SelectAssignment(self.assignments.selected)
                };
            }
            LaunchAfterSaving => {
                let draft = &mut self.assignments.drafts[self.assignments.selected];
                draft.launch_after_saving = !draft.launch_after_saving;
            }
            Role | ExecutablePreset => self.toggle_picker(c),
            ChooseExecutablePreset(preset) => {
                if let Some(command) = preset.command() {
                    let executable =
                        &mut self.assignments.drafts[self.assignments.selected].executable;
                    if executable.as_str() != command {
                        *executable = command.into();
                        self.clear_preset_launch_success();
                    }
                    self.finish_picker_choice(ExecutablePreset);
                } else {
                    self.finish_picker_choice(Executable);
                    self.select_all = true;
                }
            }
            ChooseRole(role) => {
                self.assignments.drafts[self.assignments.selected].role = role;
                self.finish_picker_choice(Role);
            }
            Name | Executable | Argument(_) => self.select_all = true,
            AddArgument => {
                let args = &mut self.assignments.drafts[self.assignments.selected].args;
                let i = args.len();
                args.push(String::new());
                self.assignments.argument_page = i / PAGE_SIZE;
                self.focus = Argument(i);
            }
            DropArgument(i) => {
                let args = &mut self.assignments.drafts[self.assignments.selected].args;
                args.remove(i);
                let next = i.min(args.len().saturating_sub(1));
                self.assignments.argument_page = next / PAGE_SIZE;
                self.focus = if args.is_empty() {
                    AddArgument
                } else {
                    Argument(next)
                };
            }
            PreviousArguments | NextArguments => {
                if c == PreviousArguments {
                    self.assignments.argument_page -= 1;
                } else {
                    self.assignments.argument_page += 1;
                }
                self.focus = Argument(self.assignments.argument_page * PAGE_SIZE);
                self.select_all = true;
            }
            RetryPresetLaunch => return SettingsAction::RetryPresetLaunch,
            PreviousLaunchFailures | NextLaunchFailures => {
                self.page_launch_failures(c == NextLaunchFailures);
            }
            Save | Launch => {
                let mut values = Vec::new();
                for (i, d) in self.assignments.drafts.iter().enumerate() {
                    let assignment = match d.validated_assignment() {
                        Ok(assignment) => assignment,
                        Err((control, message)) => {
                            self.assignments.selected = i;
                            if let Argument(index) = control {
                                self.assignments.argument_page = index / PAGE_SIZE;
                            }
                            self.focus = control;
                            self.select_all = true;
                            self.invalid_field = Some(control);
                            self.error = Some(message.into());
                            return SettingsAction::None;
                        }
                    };
                    values.push(assignment);
                }
                return if c == Launch {
                    let mut launch: Vec<_> = self
                        .assignments
                        .drafts
                        .iter()
                        .filter(|draft| draft.launch_after_saving)
                        .map(|draft| draft.id.clone())
                        .collect();
                    if launch.is_empty() {
                        launch.push(
                            self.assignments.drafts[self.assignments.selected]
                                .id
                                .clone(),
                        );
                    }
                    SettingsAction::Launch(values, launch)
                } else {
                    SettingsAction::Save(values)
                };
            }
            _ => {}
        }
        SettingsAction::None
    }
}
