mod command_line;
mod controls;
mod fields;

use crate::geometry::Rect;
pub use crate::geometry::relative_rect as region;
use command_line::CommandLine;
pub use controls::{SetupReviewLayout, modal_rect};
use daedalus_proto::actions::DefaultAgent;
use daedalus_proto::{PaneRole, SetupInspection};
use fields::CommandFields;
use std::path::PathBuf;
use winit::keyboard::{Key, ModifiersState, NamedKey};

pub fn role_label(role: PaneRole) -> &'static str {
    role.setup_label()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupAction {
    None,
    Back,
    Cancel,
    Check,
    Install(Vec<String>),
    Help(String),
    Open,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Control {
    Command(usize),
    Launch(usize),
    Details,
    Agent,
    Tool,
    Install,
    Guide,
    Dependencies,
    Check,
    Back,
    Cancel,
    #[default]
    Open,
}

#[derive(Clone, Debug, Default)]
pub struct SetupReview {
    pub open: bool,
    pub name: String,
    pub folder: PathBuf,
    pub feedback: String,
    pub busy: bool,
    pub focus: Control,
    pub details_expanded: bool,
    inspection: Option<SetupInspection>,
    fields: CommandFields,
    launch: [bool; 3],
    missing_index: usize,
    checked: Vec<String>,
    tool_revision: u64,
    revision: u64,
    body_scroll: f32,
}

impl SetupReview {
    pub fn begin(&mut self, name: String, folder: PathBuf, inspection: SetupInspection) {
        let fields = PaneRole::ALL.map(|role| {
            inspection
                .commands
                .iter()
                .find(|(r, _)| *r == role)
                .map(|(_, cmd)| CommandLine::for_platform(&inspection.platform).format(cmd))
                .unwrap_or_else(|| {
                    if role == PaneRole::Agent {
                        DefaultAgent::detect(|agent| {
                            inspection.available.iter().any(|exe| exe == agent)
                        })
                        .id()
                        .to_string()
                    } else {
                        String::new()
                    }
                })
        });
        *self = Self {
            open: true,
            name,
            folder,
            fields: CommandFields::new(fields),
            launch: [true, false, false],
            inspection: Some(inspection),
            revision: self.revision.wrapping_add(1),
            ..Default::default()
        };
        self.checked = self.executables();
    }

    pub fn refresh(&mut self, inspection: SetupInspection) {
        self.checked = self.executables();
        self.inspection = Some(inspection);
        self.busy = false;
        self.revision = self.revision.wrapping_add(1);
        if !self.enabled(self.focus) {
            self.set_focus(Control::Check);
        }
    }

    /// Stops waiting and shows `message`, keeping the review as it is.
    pub fn fail(&mut self, message: impl Into<String>) {
        self.busy = false;
        self.feedback = message.into();
    }

    /// Hides the review and stops waiting.
    pub fn close(&mut self) {
        self.open = false;
        self.busy = false;
    }

    /// Hides the review while an installer that may still be running is awaited.
    pub fn wait_for_install(&mut self) {
        self.open = false;
        self.busy = true;
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn tool_revision(&self) -> u64 {
        self.tool_revision
    }
    pub fn host(&self) -> &str {
        self.inspection.as_ref().map_or("", |i| i.host.as_str())
    }

    pub fn context_label(&self) -> String {
        format!(
            "Daemon host {} · {} · {}",
            self.host(),
            self.name,
            self.folder.display()
        )
    }
    fn missing(&self) -> Vec<String> {
        self.executables()
            .into_iter()
            .filter(|e| !self.available(e))
            .collect()
    }
    fn available(&self, exe: &str) -> bool {
        self.inspection
            .as_ref()
            .is_some_and(|i| i.available.iter().any(|a| a == exe))
    }
    fn tool(&self) -> Option<String> {
        let missing = self.missing();
        missing
            .get(self.missing_index % missing.len().max(1))
            .cloned()
    }
    /// Daemons that predate setup recipes send none; the inspection then computes them locally.
    fn install(&self) -> Option<Vec<String>> {
        self.inspection.as_ref()?.install_command(&self.tool()?)
    }
    fn guide(&self) -> Option<&str> {
        self.inspection.as_ref()?.guide_url(&self.tool()?)
    }
    pub fn detail(&self) -> String {
        if let Some(command) = self.install() {
            return format!("Install command   {}", self.command_line().format(&command));
        }
        if self.tool().is_some() {
            return "Install on the daemon host, then choose Check executables.".into();
        }
        "Tools are ready. Choose which commands to start when the workspace opens.".into()
    }

    pub fn status(&self, index: usize) -> &'static str {
        match self.command_line().parse(self.command(index)) {
            Err(_) => "Incomplete command",
            Ok(args) if args.is_empty() => "Optional",
            Ok(args) if self.available(&args[0]) => "Installed",
            Ok(args)
                if DefaultAgent::DETECTION_ORDER
                    .iter()
                    .any(|agent| agent.id() == args[0])
                    || self.checked.contains(&args[0]) =>
            {
                "Missing"
            }
            _ => "Needs check",
        }
    }

    fn dependency_install(&self) -> Option<&Vec<String>> {
        self.inspection.as_ref()?.dependency_install.as_ref()
    }

    pub fn starts_on_open(&self, index: usize) -> bool {
        self.launch[index] && !self.command(index).trim().is_empty()
    }

    pub fn open_label(&self, compact: bool) -> String {
        let count = (0..PaneRole::ALL.len())
            .filter(|&index| self.starts_on_open(index))
            .count();
        if count == 0 {
            return if compact {
                "Open only"
            } else {
                "Open without starting terminals"
            }
            .into();
        }
        let action = if compact { "Start" } else { "Open and start" };
        let terminal = if count == 1 { "terminal" } else { "terminals" };
        format!("{action} {count} {terminal}")
    }

    pub fn label(&self, c: Control) -> String {
        match c {
            Control::Command(i) => self.command(i).into(),
            Control::Launch(i) => if self.starts_on_open(i) {
                "Start on open"
            } else {
                "On demand"
            }
            .into(),
            Control::Details => "Command details".into(),
            Control::Agent => "Change agent".into(),
            Control::Tool => format!(
                "{}{}",
                self.tool().unwrap_or_default(),
                if self.missing().len() > 1 {
                    "  ›"
                } else {
                    ""
                }
            ),
            Control::Install => "Install here".into(),
            Control::Guide => "Official guide".into(),
            Control::Dependencies => format!(
                "Install project dependencies   {}",
                self.dependency_install()
                    .map(|argv| self.command_line().format(argv))
                    .unwrap_or_default()
            ),
            Control::Back => "Back".into(),
            Control::Cancel => "Cancel".into(),
            Control::Check => "Check executables".into(),
            Control::Open => self.open_label(false),
        }
    }

    pub fn enabled(&self, c: Control) -> bool {
        if self.busy {
            return false;
        }
        match c {
            Control::Launch(i) => !self.command(i).trim().is_empty(),
            Control::Dependencies => self
                .dependency_install()
                .and_then(|cmd| cmd.first())
                .is_some_and(|exe| self.available(exe)),
            Control::Tool => self.missing().len() > 1,
            Control::Guide => self.guide().is_some(),
            Control::Install => self.install().is_some(),
            _ => true,
        }
    }

    pub fn activate(&mut self, c: Control) -> SetupAction {
        if !self.enabled(c) {
            return SetupAction::None;
        }
        self.set_focus(c);
        match c {
            Control::Launch(i) => self.launch[i] = !self.launch[i],
            Control::Details => {
                self.details_expanded = !self.details_expanded;
                if !self.details_expanded {
                    self.body_scroll = 0.;
                }
            }
            Control::Agent => {
                let mut choices = vec![];
                if let Some(report) = &self.inspection
                    && let Some((_, command)) = report
                        .commands
                        .iter()
                        .find(|(role, _)| *role == PaneRole::Agent)
                {
                    choices.push(self.command_line().format(command));
                }
                for agent in DefaultAgent::DETECTION_ORDER
                    .map(DefaultAgent::id)
                    .into_iter()
                    .chain(
                        ["sh", "cmd"]
                            .into_iter()
                            .filter(|shell| self.available(shell)),
                    )
                {
                    if !choices.iter().any(|choice| choice == agent) {
                        choices.push(agent.to_owned());
                    }
                }
                let index = choices
                    .iter()
                    .position(|a| *a == self.fields.values[0])
                    .map_or(0, |i| (i + 1) % choices.len());
                self.tool_revision = self.tool_revision.wrapping_add(1);
                self.fields.values[0] = choices.swap_remove(index);
                self.feedback.clear();
            }
            Control::Tool => {
                self.tool_revision = self.tool_revision.wrapping_add(1);
                self.missing_index = self.missing_index.wrapping_add(1);
            }
            Control::Install => {
                if let Some(cmd) = self.install() {
                    return SetupAction::Install(cmd);
                }
            }
            Control::Guide => {
                if let Some(url) = self.guide() {
                    return SetupAction::Help(url.into());
                }
            }
            Control::Dependencies => {
                if let Some(cmd) = self.dependency_install() {
                    return SetupAction::Install(cmd.clone());
                }
            }
            Control::Back => return SetupAction::Back,
            Control::Cancel => return SetupAction::Cancel,
            Control::Check => return SetupAction::Check,
            Control::Open => match self.commands() {
                Err(e) => {
                    self.details_expanded = true;
                    self.feedback = e;
                }
                Ok(rows) => {
                    if let Some((role, argv, _)) = rows
                        .iter()
                        .find(|(_, a, start)| *start && !self.available(&a[0]))
                    {
                        self.feedback = format!("Check {} or clear Start for {}.", argv[0], role);
                    } else {
                        return SetupAction::Open;
                    }
                }
            },
            Control::Command(_) => {}
        }
        SetupAction::None
    }

    pub fn click(&mut self, x: f32, y: f32, w: f32, h: f32, scale: f32) -> SetupAction {
        let layout = self.layout(modal_rect(w, h, scale), scale);
        layout
            .controls
            .iter()
            .copied()
            .find(|(control, rect)| {
                layout
                    .visible_control(*control, *rect)
                    .is_some_and(|visible| visible.contains(x, y))
            })
            .map_or(SetupAction::None, |(c, _)| self.activate(c))
    }

    pub fn key(&mut self, key: &Key, mods: ModifiersState) -> SetupAction {
        if self.busy {
            return SetupAction::None;
        }
        match key {
            Key::Named(NamedKey::Escape) => return SetupAction::Cancel,
            Key::Named(NamedKey::Tab) => {
                let list: Vec<_> = self
                    .ordered_controls()
                    .into_iter()
                    .filter(|c| self.enabled(*c))
                    .collect();
                let p = list.iter().position(|c| *c == self.focus).unwrap_or(0);
                self.set_focus(
                    list[(p + if mods.shift_key() { list.len() - 1 } else { 1 }) % list.len()],
                );
            }
            Key::Named(NamedKey::Enter) if matches!(self.focus, Control::Command(_)) => {
                return self.activate(Control::Check);
            }
            Key::Named(NamedKey::Enter) => return self.activate(self.focus),
            Key::Named(NamedKey::Space) if !matches!(self.focus, Control::Command(_)) => {
                return self.activate(self.focus);
            }
            _ => self.command_key(key, mods),
        }
        SetupAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inspection() -> SetupInspection {
        SetupInspection {
            commands: vec![
                (
                    PaneRole::Service,
                    vec!["npm".into(), "run".into(), "serve app".into()],
                ),
                (PaneRole::Runner, vec!["npm".into(), "test".into()]),
            ],
            available: vec!["claude".into(), "npm".into()],
            host: "development".into(),
            platform: "linux".into(),
            install_commands: None,
            guides: None,
            dependency_install: Some(vec!["npm".into(), "ci".into()]),
        }
    }

    #[test]
    fn setup_review_actions_use_two_standard_rows_in_compact_windows() {
        let mut review = SetupReview::default();
        review.begin("demo".into(), "/repo".into(), inspection());
        for (width, height, dpi) in [
            (320., 280., 1.),
            (320., 420., 1.),
            (480., 420., 1.5),
            (480., 720., 1.5),
            (480., 420., 1.),
        ] {
            let modal = modal_rect(width, height, dpi);
            let layout = review.layout(modal, dpi);
            let actions = &layout.controls[layout.controls.len() - 4..];
            assert!(layout.compact);
            assert_eq!(
                layout.header.height,
                crate::geometry::MODAL_HEADER_HEIGHT * dpi
            );
            assert_eq!(layout.context.y, layout.header.bottom());
            assert_eq!(
                actions
                    .iter()
                    .map(|(control, _)| *control)
                    .collect::<Vec<_>>(),
                [
                    Control::Back,
                    Control::Cancel,
                    Control::Check,
                    Control::Open
                ]
            );
            let [(_, back), (_, cancel), (_, check), (_, open)] = actions else {
                panic!("expected four footer actions");
            };
            for (_, rect) in actions {
                assert_eq!(rect.height, crate::geometry::BUTTON_HEIGHT * dpi);
                assert!(rect.y >= layout.feedback.bottom());
                assert!(rect.bottom() <= modal.bottom());
                assert_eq!(rect.width, back.width);
            }
            assert_eq!(back.y, cancel.y);
            assert_eq!(check.y, open.y);
            assert_eq!(back.x, check.x);
            assert_eq!(cancel.x, open.x);
            assert!(back.bottom() < check.y);
            assert_eq!(
                review.click(open.x + 1., open.y + 1., width, height, dpi),
                SetupAction::Open
            );
        }
        let wide = review.layout(modal_rect(900., 650., 1.), 1.);
        assert!(!wide.compact);
        assert!(
            wide.controls
                .iter()
                .filter(|(control, _)| !control.in_body())
                .all(|(_, rect)| rect.y == wide.footer.y)
        );
    }

    #[test]
    fn short_setup_review_scrolls_the_body_and_reveals_focused_fields() {
        let mut review = SetupReview::default();
        review.begin("demo".into(), "/repo".into(), inspection());
        let (width, height, dpi) = (320., 280., 1.);
        let modal = modal_rect(width, height, dpi);
        review.activate(Control::Details);
        let initial = review.layout(modal, dpi);
        let rect = |layout: &SetupReviewLayout, control| {
            layout
                .controls
                .iter()
                .find(|(c, _)| *c == control)
                .unwrap()
                .1
        };
        let runner = Control::Command(2);
        let first = Control::Command(0);
        assert!(initial.scrollbar.is_some());
        assert!(
            initial
                .visible_control(runner, rect(&initial, runner))
                .is_none()
        );
        assert_eq!(
            review.key(&Key::Named(NamedKey::Tab), ModifiersState::empty()),
            SetupAction::None
        );
        assert_eq!(review.focus, first);
        for _ in 0..3 {
            review.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
            let layout = review.layout(modal, dpi);
            review.reveal_control(&layout, review.focus);
            let layout = review.layout(modal, dpi);
            let bounds = rect(&layout, review.focus);
            let visible = layout.visible_control(review.focus, bounds).unwrap();
            assert!((bounds.height - visible.height).abs() < 0.001);
        }
        assert_eq!(review.focus, runner);
        let scrolled = review.layout(modal, dpi);
        assert!(
            scrolled
                .visible_control(first, rect(&scrolled, first))
                .is_none()
        );
        assert_eq!(scrolled.header, initial.header);
        assert_eq!(scrolled.feedback, initial.feedback);
        assert_eq!(scrolled.footer, initial.footer);
        assert_eq!(
            rect(&scrolled, Control::Open),
            rect(&initial, Control::Open)
        );
        let y = scrolled.body.y + 1.;
        let x = scrolled.body.x + 1.;
        review.click(x, y, width, height, dpi);
        assert_ne!(
            review.focus, first,
            "a clipped field cannot receive a click"
        );
        review.scroll_body_to_fraction(&scrolled, 1.);
        let bottom = review.layout(modal, dpi);
        let dependency = Control::Dependencies;
        let bounds = rect(&bottom, dependency);
        assert!(bottom.visible_control(dependency, bounds).is_some());
        assert_eq!(
            review.click(
                bounds.x + bounds.width / 2.,
                bounds.y + bounds.height / 2.,
                width,
                height,
                dpi
            ),
            SetupAction::Install(vec!["npm".into(), "ci".into()])
        );
        assert!(review.scroll_body(&bottom, -28.));
        assert!(rect(&review.layout(modal, dpi), dependency).y > bounds.y);
    }

    #[test]
    fn windows_daemon_paths_survive_edit_probe_and_launch() {
        let mut host = inspection();
        host.platform = "windows".into();
        let exe = r"C:\Tools\agent.exe";
        host.available.push(exe.into());
        let mut review = SetupReview::default();
        review.begin("App".into(), "C:\\App".into(), host);
        review.set_value(
            0,
            r#"C:\Tools\agent.exe --out "C:\work tree\logs" C:\tmp\data"#,
        );
        assert_eq!(review.status(0), "Installed");
        assert!(review.executables().contains(&exe.to_string()));
        assert_eq!(
            review.commands().unwrap()[0].1,
            [exe, "--out", r"C:\work tree\logs", r"C:\tmp\data"]
        );
    }

    #[test]
    fn review_round_trips_arguments_and_only_starts_the_agent_by_default() {
        let mut review = SetupReview::default();
        review.begin("App".into(), "/app".into(), inspection());
        let commands = review.commands().unwrap();
        assert_eq!(commands[0], (PaneRole::Agent, vec!["claude".into()], true));
        assert_eq!(
            commands[1],
            (
                PaneRole::Service,
                vec!["npm".into(), "run".into(), "serve app".into()],
                false
            )
        );
        assert!(!commands[2].2);
        assert_eq!(review.activate(Control::Open), SetupAction::Open);
        let deps = review.activate(Control::Dependencies);
        assert_eq!(deps, SetupAction::Install(vec!["npm".into(), "ci".into()]));
    }

    #[test]
    fn cycling_agent_presets_can_restore_the_full_project_command() {
        let mut host = inspection();
        host.commands
            .push((PaneRole::Agent, vec!["sh".into(), "-l".into()]));
        let mut review = SetupReview::default();
        review.begin("App".into(), "/app".into(), host);
        let initial = review.command(0).to_string();
        for agent in ["codex", "claude", "agy", initial.as_str()] {
            review.activate(Control::Agent);
            assert_eq!(review.command(0), agent);
        }
    }

    #[test]
    fn editable_commands_and_launch_choices_survive_host_rechecks() {
        let mut review = SetupReview::default();
        review.begin("App".into(), "/app".into(), inspection());
        review.set_value(1, "'custom executable' 'my folder'");
        review.activate(Control::Launch(1));
        assert_eq!(review.activate(Control::Open), SetupAction::None);
        assert!(review.feedback.contains("custom executable"));
        let mut result = inspection();
        result.available.push("custom executable".into());
        review.refresh(result);
        assert_eq!(
            review.commands().unwrap()[1],
            (
                PaneRole::Service,
                vec!["custom executable".into(), "my folder".into()],
                true
            )
        );
        assert_eq!(review.activate(Control::Open), SetupAction::Open);
        review.set_value(2, "npm '");
        assert_eq!(review.activate(Control::Open), SetupAction::None);
        assert!(review.feedback.contains("quote"));
    }
    #[test]
    fn missing_tool_shared_by_two_roles_has_one_installation_choice() {
        let mut review = SetupReview::default();
        let mut host = inspection();
        host.available.retain(|exe| exe != "npm");
        review.begin("App".into(), "/app".into(), host);
        assert_eq!(review.missing(), ["npm"]);
        assert!(!review.enabled(Control::Tool));
        assert!(!review.enabled(Control::Dependencies));
    }

    #[test]
    fn keyboard_edits_whole_graphemes_and_checks_the_edited_command() {
        let mut review = SetupReview::default();
        review.begin("demo".into(), "/repo".into(), inspection());
        review.set_focus(Control::Command(1));
        let named =
            |review: &mut SetupReview, key| review.key(&Key::Named(key), ModifiersState::empty());
        review.insert_text("a🇳🇱é終");
        named(&mut review, NamedKey::Home);
        named(&mut review, NamedKey::ArrowRight);
        named(&mut review, NamedKey::Delete);
        assert_eq!(review.command(1), "aé終");
        named(&mut review, NamedKey::End);
        named(&mut review, NamedKey::ArrowLeft);
        named(&mut review, NamedKey::Backspace);
        assert_eq!(review.command(1), "a終");
        named(&mut review, NamedKey::Space);
        assert_eq!(review.command(1), "a 終");
        review.key(&Key::Character("a".into()), ModifiersState::CONTROL);
        assert_eq!(review.selection(1), 0..review.command(1).len());
        review.key(&Key::Character("npm".into()), ModifiersState::empty());
        assert_eq!(review.command(1), "npm");
        assert_eq!(named(&mut review, NamedKey::Enter), SetupAction::Check);
        review.busy = true;
        assert_eq!(named(&mut review, NamedKey::Escape), SetupAction::None);
        review.busy = false;
        assert_eq!(named(&mut review, NamedKey::Escape), SetupAction::Cancel);
    }

    #[test]
    fn keyboard_traversal_skips_disabled_controls_and_can_activate_dependencies() {
        let mut review = SetupReview::default();
        review.begin("demo".into(), "/repo".into(), inspection());
        review.set_focus(Control::Dependencies);
        let deps = review.focus;
        review.key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
        assert_ne!(review.focus, deps);
        review.key(&Key::Named(NamedKey::Tab), ModifiersState::SHIFT);
        assert_eq!(review.focus, deps);
        assert_eq!(
            review.key(&Key::Named(NamedKey::Space), ModifiersState::empty()),
            SetupAction::Install(vec!["npm".into(), "ci".into()])
        );
        let m = modal_rect(1200., 800., 1.);
        for (control, expected) in [
            (Control::Back, SetupAction::Back),
            (Control::Cancel, SetupAction::Cancel),
            (Control::Check, SetupAction::Check),
        ] {
            let (_, rect) = review
                .layout(m, 1.)
                .controls
                .into_iter()
                .find(|(c, _)| *c == control)
                .unwrap();
            assert_eq!(
                review.click(
                    rect.x + rect.width / 2.,
                    rect.y + rect.height / 2.,
                    1200.,
                    800.,
                    1.
                ),
                expected
            );
        }
        assert_eq!(review.click(0., 0., 1200., 800., 1.), SetupAction::None);
    }

    #[test]
    fn missing_tools_cycle_between_installable_and_manual_choices_without_changing_commands() {
        let mut review = SetupReview::default();
        review.begin("demo".into(), "/repo".into(), inspection());
        review.set_value(0, "codex");
        review.set_value(1, "docker compose up");
        let before = review.commands().unwrap();
        assert!(review.detail().contains("npm install"));
        assert_eq!(
            review.activate(Control::Install),
            SetupAction::Install(vec![
                "npm".into(),
                "install".into(),
                "-g".into(),
                "@openai/codex".into()
            ])
        );
        let revision = review.tool_revision();
        review.activate(Control::Tool);
        assert_ne!(review.tool_revision(), revision);
        assert!(!review.enabled(Control::Install));
        assert!(review.detail().contains("daemon host"));
        assert_eq!(
            review.activate(Control::Guide),
            SetupAction::Help("https://docs.docker.com/get-started/get-docker/".into())
        );
        assert_eq!(review.commands().unwrap(), before);
    }

    #[test]
    fn setup_open_outcomes() {
        let mut host = inspection();
        host.host = "remote-build".into();
        host.commands.retain(|(role, _)| *role != PaneRole::Runner);
        host.commands
            .push((PaneRole::Runner, vec!["unavailable-command".into()]));
        let mut review = SetupReview::default();
        review.begin("App".into(), "/project".into(), host);
        let modal = modal_rect(320., 420., 1.);
        let collapsed = review.layout(modal, 1.);
        assert!(
            collapsed
                .controls
                .iter()
                .all(|(control, _)| !matches!(control, Control::Command(_)))
        );
        assert!(
            collapsed
                .controls
                .iter()
                .filter(|(control, _)| matches!(control, Control::Launch(_)))
                .all(|&(control, rect)| collapsed.visible_control(control, rect) == Some(rect))
        );
        review.activate(Control::Details);
        let expanded = review.layout(modal, 1.);
        assert_eq!(collapsed.footer, expanded.footer);
        assert!(
            expanded
                .controls
                .iter()
                .any(|(control, _)| *control == Control::Command(0))
        );
        review.activate(Control::Launch(1));
        assert_eq!(review.label(Control::Open), "Open and start 2 terminals");
        assert_eq!(review.host(), "remote-build");
        assert_eq!(review.status(2), "Missing");
        assert_eq!(
            review
                .commands()
                .unwrap()
                .iter()
                .filter(|row| row.2)
                .count(),
            2
        );
        review.activate(Control::Launch(2));
        assert_eq!(review.activate(Control::Open), SetupAction::None);
        assert!(review.feedback.contains("unavailable-command"));
        for index in 0..3 {
            review.activate(Control::Launch(index));
        }
        assert_eq!(
            review.label(Control::Open),
            "Open without starting terminals"
        );
        assert_eq!(review.activate(Control::Open), SetupAction::Open);
        assert!(review.commands().unwrap().iter().all(|row| !row.2));
    }
}
