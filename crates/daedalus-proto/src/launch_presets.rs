/// Resolves built-in preset names used by project manifests and terminal launchers.
pub fn canonical_agent_preset(name: &str) -> Option<&'static str> {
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
    canonical_agent_preset(name)
}

#[cfg(test)]
#[test]
fn agent_launch_identity_accepts_platform_paths_and_known_executables() {
    assert_eq!(agent_launch_preset("/usr/local/bin/claude"), Some("claude"));
    assert_eq!(agent_launch_preset(r"C:\tools\Codex.EXE"), Some("codex"));
    assert_eq!(agent_launch_preset("agy.cmd"), Some("agy"));
    assert_eq!(agent_launch_preset("./claude-wrapper"), None);
}

pub const CARGO_TEST_PRESET: &str = "cargo-test";
pub const CARGO_CHECK_PRESET: &str = "cargo-check";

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
