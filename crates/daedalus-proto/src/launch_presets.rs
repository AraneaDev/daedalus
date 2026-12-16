use crate::PaneRole;

/// Resolves built-in preset names used by project manifests and terminal launchers.
pub fn canonical_agent_preset(name: &str) -> Option<&'static str> {
    crate::actions::DefaultAgent::from_alias(name).map(crate::actions::DefaultAgent::id)
}

fn executable_name(name: &str) -> Option<&'static str> {
    crate::actions::DefaultAgent::ALL
        .into_iter()
        .map(crate::actions::DefaultAgent::id)
        .find(|preset| name.trim().eq_ignore_ascii_case(preset))
}

/// Identifies a direct agent executable, including daemon-side paths and Windows suffixes.
pub fn agent_launch_preset(program: &str) -> Option<&'static str> {
    let executable = program.rsplit(['/', '\\']).next()?;
    let name = executable
        .rsplit_once('.')
        .filter(|(_, extension)| {
            extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("cmd")
        })
        .map_or(executable, |(stem, _)| stem);
    executable_name(name)
}

#[cfg(test)]
#[test]
fn agent_launch_identity_accepts_platform_paths_and_known_executables() {
    assert_eq!(agent_launch_preset("/usr/local/bin/claude"), Some("claude"));
    assert_eq!(agent_launch_preset(r"C:\tools\Codex.EXE"), Some("codex"));
    assert_eq!(agent_launch_preset("agy.cmd"), Some("agy"));
    assert_eq!(agent_launch_preset("./claude-wrapper"), None);
}

/// A built-in widget preset for runner and service panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunnerPreset {
    CargoTest,
    CargoCheck,
    Command,
    Service,
}

impl RunnerPreset {
    pub const ALL: [Self; 4] = [
        Self::CargoTest,
        Self::CargoCheck,
        Self::Command,
        Self::Service,
    ];

    /// The id stored in widget configs, manifests and pane launch presets.
    pub const fn id(self) -> &'static str {
        match self {
            Self::CargoTest => "cargo-test",
            Self::CargoCheck => "cargo-check",
            Self::Command => "command",
            Self::Service => "service",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::CargoTest => "Cargo Test",
            Self::CargoCheck => "Cargo Check",
            Self::Command => "Command",
            Self::Service => "Service",
        }
    }

    /// The widget name used when neither the config nor the pane names one.
    pub const fn default_widget_name(self) -> Option<&'static str> {
        match self {
            Self::CargoTest => Some("Workspace tests"),
            Self::CargoCheck => Some("Compiler"),
            Self::Command | Self::Service => None,
        }
    }

    /// Whether a widget on a pane with this role may use the preset.
    pub const fn allowed_for(self, role: PaneRole) -> bool {
        match role {
            PaneRole::Runner => matches!(self, Self::CargoTest | Self::CargoCheck | Self::Command),
            PaneRole::Service => matches!(self, Self::Service | Self::Command),
            PaneRole::Agent => false,
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.id() == id)
    }

    /// Whether a runner widget shows warning counts when its config leaves `show_warnings`
    /// unset. The browser footer keeps a copy in `workbench-pane-footer.js`, checked by a
    /// daemon test.
    pub const fn shows_warnings_by_default(self) -> bool {
        !matches!(self, Self::CargoTest)
    }
}

pub const CARGO_TEST_PRESET: &str = RunnerPreset::CargoTest.id();
pub const CARGO_CHECK_PRESET: &str = RunnerPreset::CargoCheck.id();

/// Identifies an explicitly launched Cargo test or check, including executable paths.
pub fn cargo_launch_preset(program: &str, subcommand: Option<&str>) -> Option<&'static str> {
    let program = program.rsplit(['/', '\\']).next()?;
    if !program.eq_ignore_ascii_case("cargo") && !program.eq_ignore_ascii_case("cargo.exe") {
        return None;
    }
    match subcommand {
        Some("test") => Some(CARGO_TEST_PRESET),
        Some("check") => Some(CARGO_CHECK_PRESET),
        _ => None,
    }
}

/// Identifies Cargo's direct test or check invocation after an optional toolchain selector.
pub fn cargo_runner_launch_preset_for_args(program: &str, args: &[String]) -> Option<&'static str> {
    let (first, remaining) = args.split_first()?;
    let subcommand = if first.starts_with('+') && first.len() > 1 {
        remaining.first()?
    } else {
        first
    };
    cargo_launch_preset(program, Some(subcommand))
}

#[cfg(test)]
#[test]
fn runner_presets_round_trip_and_match_the_manifest_roles() {
    for preset in RunnerPreset::ALL {
        assert_eq!(RunnerPreset::from_id(preset.id()), Some(preset));
        assert!(!preset.allowed_for(PaneRole::Agent));
    }
    assert_eq!(RunnerPreset::from_id("Cargo-Test"), None);
    let allowed = |role| {
        RunnerPreset::ALL
            .into_iter()
            .filter(|preset| preset.allowed_for(role))
            .map(RunnerPreset::id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        allowed(PaneRole::Runner),
        ["cargo-test", "cargo-check", "command"]
    );
    assert_eq!(allowed(PaneRole::Service), ["command", "service"]);
}

#[cfg(test)]
#[test]
fn cargo_launch_identity_is_specific_to_test_or_check() {
    assert_eq!(
        cargo_launch_preset("/usr/bin/cargo", Some("test")),
        Some(CARGO_TEST_PRESET)
    );
    assert_eq!(
        cargo_launch_preset(r"C:\tools\Cargo.exe", Some("check")),
        Some(CARGO_CHECK_PRESET)
    );
    assert_eq!(cargo_launch_preset("cargo", Some("build")), None);
    assert_eq!(cargo_launch_preset("echo", Some("test")), None);
}

#[cfg(test)]
#[test]
fn cargo_runner_launch_identity_accepts_a_leading_toolchain() {
    for (program, args, expected) in [
        (
            "/usr/bin/cargo",
            &["+stable", "test", "--lib"][..],
            Some(CARGO_TEST_PRESET),
        ),
        (
            r"C:\tools\Cargo.exe",
            &["+nightly-2026-08-15", "check"],
            Some(CARGO_CHECK_PRESET),
        ),
        ("cargo", &["test", "--lib"], Some(CARGO_TEST_PRESET)),
        ("cargo", &["+", "test"], None),
        ("cargo", &["--version", "+stable", "test"], None),
        ("cargo", &["+stable", "build"], None),
        ("cargo", &["+stable"], None),
        ("echo", &["+stable", "test"], None),
    ] {
        let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
        assert_eq!(
            cargo_runner_launch_preset_for_args(program, &args),
            expected
        );
    }
}
