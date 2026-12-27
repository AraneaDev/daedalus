//! Install commands and setup guides for tools the daemon host lacks.
//!
//! The daemon ships these in [`SetupInspection`] so every client offers the same recipes.
//! Clients fall back to computing them here when an older daemon sends none.

use crate::SetupInspection;
use std::collections::BTreeMap;

const INSTALLABLE: [&str; 4] = ["codex", "claude", "node", "npm"];

// Additional direct executables recognized for diagnostics only. A matching
// filename never enables installation, session reporting or recovery.
const DIAGNOSTIC_PROVIDERS: &[(&str, &str)] = &[
    ("pi", "https://docs.pi.dev/latest/cli"),
    ("omp", "https://omp.sh/docs/headless"),
    ("cursor-agent", "https://cursor.com/docs/hooks"),
    ("grok", "https://docs.grok.com/build/features/sessions"),
    (
        "copilot",
        "https://docs.github.com/en/copilot/reference/hooks-reference",
    ),
    ("devin", "https://docs.devin.ai/cli/reference/commands"),
    ("droid", "https://docs.factory.com/droid-cli/cli-reference"),
    (
        "kimi",
        "https://moonshotai.github.io/kimi-cli/en/guides/sessions.html",
    ),
    ("qoder", "https://docs.qoder.com/cli/cli-reference"),
    (
        "qwen",
        "https://qwenlm.github.io/qwen-code-docs/en/users/features/headless/",
    ),
    ("letta", "https://docs.letta.com/platform/cli/headless"),
    ("opencode", "https://opencode.ai/docs/cli/commands/"),
    (
        "kilo",
        "https://kilo.ai/docs/code-with-ai/platforms/cli-reference",
    ),
    (
        "hermes",
        "https://hermes-agent.nousresearch.com/docs/reference/cli-commands/",
    ),
    ("mastracode", "https://code.mastra.ai/"),
];

/// Direct executables checked for manual setup guides.
pub fn diagnostic_executables() -> impl Iterator<Item = &'static str> {
    DIAGNOSTIC_PROVIDERS.iter().map(|(name, _)| *name)
}

/// Direct provider commands in launch-editor order, then diagnostic commands.
pub fn provider_executables() -> impl Iterator<Item = &'static str> {
    use crate::actions::DefaultAgent;
    DefaultAgent::PROGRAMS
        .into_iter()
        .map(DefaultAgent::id)
        .chain(diagnostic_executables())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderRecovery {
    ExplicitOrReported,
    Explicit,
    LinuxPure,
    LinuxOffline,
    Manual,
}

/// Built-in capabilities, independent of installed tools and local prompt rules.
/// Never use these hints to authorize a reporter or resume a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderSupport {
    pub specific_prompts: bool,
    pub managed_hooks: bool,
    pub recovery: ProviderRecovery,
}

pub fn provider_support(program: &str) -> Option<ProviderSupport> {
    let name = diagnostic_provider(program)?;
    // Only canonical commands advertise session support. Paths may need
    // additional verification against the launch environment in the daemon.
    let (managed_hooks, recovery) = match program {
        "codex" | "claude" | "codex.exe" | "claude.exe" => {
            (true, ProviderRecovery::ExplicitOrReported)
        }
        "agy" | "agy.exe" => (false, ProviderRecovery::Explicit),
        "pi" => (false, ProviderRecovery::LinuxOffline),
        "opencode" => (false, ProviderRecovery::LinuxPure),
        _ => (false, ProviderRecovery::Manual),
    };
    Some(ProviderSupport {
        specific_prompts: crate::agent_launch_preset(name).is_some(),
        managed_hooks,
        recovery,
    })
}

/// Recognize a direct launch for prompt diagnostics without granting a preset.
pub fn diagnostic_provider(program: &str) -> Option<&'static str> {
    if let Some(name) = crate::agent_launch_preset(program) {
        return (name != "shell").then_some(name);
    }
    let file = program.rsplit(['/', '\\']).next()?;
    let name = file
        .rsplit_once('.')
        .filter(|(_, suffix)| {
            suffix.eq_ignore_ascii_case("exe") || suffix.eq_ignore_ascii_case("cmd")
        })
        .map_or(file, |(stem, _)| stem);
    DIAGNOSTIC_PROVIDERS
        .iter()
        .find(|(id, _)| id.eq_ignore_ascii_case(name))
        .map(|(id, _)| *id)
}

#[test]
fn provider_hook_roundtrip_catalog() {
    let mut unique = std::collections::BTreeSet::new();
    let mut managed = Vec::new();
    for program in provider_executables() {
        assert!(unique.insert(program));
        let support = provider_support(program).unwrap();
        if support.managed_hooks {
            managed.push(program);
        }
        assert_eq!(
            support.specific_prompts,
            matches!(program, "codex" | "claude" | "agy")
        );
        assert_eq!(
            support.recovery,
            match program {
                "codex" | "claude" => ProviderRecovery::ExplicitOrReported,
                "agy" => ProviderRecovery::Explicit,
                "pi" => ProviderRecovery::LinuxOffline,
                "opencode" => ProviderRecovery::LinuxPure,
                _ => ProviderRecovery::Manual,
            }
        );
    }
    assert_eq!(unique.len(), 18);
    managed.sort_unstable();
    assert_eq!(managed, ["claude", "codex"]);
    for program in ["agent", "codex-wrapper", "shell"] {
        assert!(provider_support(program).is_none());
    }
    for program in ["/other/codex", r"C:\other\claude.exe", "codex.cmd"] {
        assert!(provider_support(program).unwrap().specific_prompts);
        assert!(!provider_support(program).unwrap().managed_hooks);
    }
}

#[test]
fn diagnostic_provider_paths_do_not_grant_launch_presets() {
    for &(id, _) in DIAGNOSTIC_PROVIDERS {
        for program in [format!("/usr/bin/{id}"), format!(r"C:\tools\{id}.CMD")] {
            assert_eq!(diagnostic_provider(&program), Some(id));
            assert_eq!(crate::agent_launch_preset(&program), None);
        }
    }
    assert_eq!(diagnostic_provider("pi-wrapper"), None);
    assert_eq!(diagnostic_provider("agent"), None);
    assert_eq!(diagnostic_provider("shell"), None);
}

const GUIDES: [(&str, &str); 12] = [
    ("codex", "https://developers.openai.com/codex/cli/"),
    ("claude", "https://code.claude.com/docs/en/setup"),
    ("agy", "https://antigravity.google/docs/cli/tutorial/"),
    ("cargo", "https://rust-lang.org/install"),
    ("rustc", "https://rust-lang.org/install"),
    ("npm", "https://nodejs.org/en/download"),
    ("node", "https://nodejs.org/en/download"),
    ("docker", "https://docs.docker.com/get-started/get-docker/"),
    ("composer", "https://getcomposer.org/download/"),
    ("python", "https://www.python.org/downloads/"),
    ("python3", "https://www.python.org/downloads/"),
    ("make", "https://www.gnu.org/software/make/"),
];

/// Install recipes are literal argument lists. Custom project commands only affect tool lookup.
fn recipe(tool: &str, available: &[String], platform: &str) -> Option<Vec<String>> {
    let has = |name| available.iter().any(|candidate| candidate == name);
    if has(tool) {
        return None;
    }
    let args: &[&str] = match tool {
        "codex" if has("npm") => &["npm", "install", "-g", "@openai/codex"],
        "claude" if has("npm") => &["npm", "install", "-g", "@anthropic-ai/claude-code"],
        "npm" | "node" if has("brew") && platform == "macos" => &["brew", "install", "node"],
        _ => return None,
    };
    Some(args.iter().map(|arg| (*arg).into()).collect())
}

fn guide(tool: &str) -> Option<&'static str> {
    GUIDES
        .iter()
        .chain(DIAGNOSTIC_PROVIDERS)
        .find(|(name, _)| *name == tool)
        .map(|(_, url)| *url)
}

impl SetupInspection {
    /// Fills in the install command and guide link of every known tool the host lacks.
    pub fn with_setup_recipes(mut self) -> Self {
        let missing = |tool: &&str| !self.available.iter().any(|name| name == tool);
        let install: BTreeMap<_, _> = INSTALLABLE
            .iter()
            .filter_map(|tool| {
                Some((
                    (*tool).to_owned(),
                    recipe(tool, &self.available, &self.platform)?,
                ))
            })
            .collect();
        let guides: BTreeMap<_, _> = GUIDES
            .iter()
            .chain(DIAGNOSTIC_PROVIDERS)
            .filter(|(tool, _)| missing(tool))
            .map(|(tool, url)| ((*tool).to_owned(), (*url).to_owned()))
            .collect();
        self.install_commands = Some(install);
        self.guides = Some(guides);
        self
    }

    /// The command that installs `tool` on the daemon host, if it is missing and installable.
    pub fn install_command(&self, tool: &str) -> Option<Vec<String>> {
        match &self.install_commands {
            Some(commands) => commands.get(tool).cloned(),
            None => recipe(tool, &self.available, &self.platform),
        }
    }

    /// The official setup guide for a missing `tool`.
    pub fn guide_url(&self, tool: &str) -> Option<&str> {
        match &self.guides {
            Some(guides) => guides.get(tool).map(String::as_str),
            None => guide(tool),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(available: &[&str], platform: &str) -> SetupInspection {
        SetupInspection {
            commands: vec![],
            available: available.iter().map(|tool| (*tool).into()).collect(),
            dependency_install: None,
            host: "runner".into(),
            platform: platform.into(),
            install_commands: None,
            guides: None,
        }
    }

    #[test]
    fn install_recipes_require_a_missing_tool_and_matching_host_package_manager() {
        for host in [
            host(&["npm"], "linux"),
            host(&["npm"], "linux").with_setup_recipes(),
        ] {
            for (tool, package) in [
                ("codex", "@openai/codex"),
                ("claude", "@anthropic-ai/claude-code"),
            ] {
                assert_eq!(
                    host.install_command(tool).unwrap(),
                    ["npm", "install", "-g", package]
                );
            }
            assert!(host.install_command("npm").is_none());
        }
        for host in [
            host(&["npm", "codex"], "linux"),
            host(&["npm", "codex"], "linux").with_setup_recipes(),
        ] {
            assert!(host.install_command("codex").is_none());
            assert!(host.guide_url("codex").is_none() || host.guides.is_none());
        }
        assert!(
            host(&["brew"], "linux")
                .with_setup_recipes()
                .install_command("npm")
                .is_none()
        );
        for host in [
            host(&["brew"], "macos"),
            host(&["brew"], "macos").with_setup_recipes(),
        ] {
            for exe in ["npm", "node"] {
                assert_eq!(
                    host.install_command(exe).unwrap(),
                    ["brew", "install", "node"]
                );
            }
            assert!(host.install_command("custom").is_none());
            assert!(host.guide_url("custom").is_none());
            assert_eq!(
                host.guide_url("rustc"),
                Some("https://rust-lang.org/install")
            );
        }
    }

    #[test]
    fn daemon_recipes_match_the_fallback_for_every_missing_tool() {
        for (available, platform) in [
            (&[][..], "linux"),
            (&["npm"][..], "linux"),
            (&["brew"][..], "macos"),
            (&["brew", "npm", "codex"][..], "macos"),
        ] {
            let old = host(available, platform);
            let new = old.clone().with_setup_recipes();
            for &(tool, _) in GUIDES.iter().chain(DIAGNOSTIC_PROVIDERS) {
                if available.contains(&tool) {
                    continue;
                }
                assert_eq!(
                    new.install_command(tool),
                    old.install_command(tool),
                    "{tool}"
                );
                assert_eq!(new.guide_url(tool), old.guide_url(tool), "{tool}");
            }
        }
    }

    #[test]
    fn inspection_without_recipes_still_decodes() {
        let json = r#"{"commands":[],"available":[],"host":"h","platform":"linux"}"#;
        let inspection: SetupInspection = serde_json::from_str(json).unwrap();
        assert_eq!(inspection.install_commands, None);
        assert_eq!(inspection.guides, None);
        let encoded = serde_json::to_value(&inspection).unwrap();
        assert!(encoded.get("install_commands").is_none());
    }
}
