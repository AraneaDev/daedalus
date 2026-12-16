//! Launch choices are independent of the programs discovered on a particular host.
use crate::{Assignment, PaneRole, actions::DefaultAgent};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramPreset {
    pub id: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub icon: String,
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readiness: Option<ProgramReadiness>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_key: Option<SubmitKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_key: Option<StopKey>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "paste_delay"
    )]
    pub paste_delay_ms: Option<u16>,
}

fn paste_delay<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u16>, D::Error> {
    let delay = Option::<u16>::deserialize(d)?;
    if delay.is_some_and(|ms| ms > 5000) {
        return Err(serde::de::Error::custom("paste_delay_ms must be 0–5000"));
    }
    Ok(delay)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProgramReadiness {
    Status,
    Quiet,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubmitKey {
    #[default]
    Enter,
    CtrlJ,
}

impl SubmitKey {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Enter => b"\r",
            Self::CtrlJ => b"\n",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StopKey {
    Escape,
    CtrlC,
}

impl StopKey {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Self::Escape => b"\x1b",
            Self::CtrlC => b"\x03",
        }
    }
}

impl ProgramPreset {
    pub fn matches(&self, name: &str) -> bool {
        self.id.eq_ignore_ascii_case(name.trim())
            || self
                .aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(name.trim()))
    }

    /// Only an explicit readiness policy opts a custom executable into first-task delivery.
    pub fn generic_agent(&self) -> bool {
        let Some(program) = self.argv.first() else {
            return false;
        };
        let file = program
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let stem = file.strip_suffix(".exe").unwrap_or(&file);
        self.readiness.is_some()
            && crate::agent_launch_preset(program).is_none()
            && !matches!(
                stem,
                "" | "sh"
                    | "bash"
                    | "dash"
                    | "zsh"
                    | "fish"
                    | "ksh"
                    | "csh"
                    | "tcsh"
                    | "nu"
                    | "cmd"
                    | "powershell"
                    | "pwsh"
            )
    }

    pub fn assignment(&self) -> Assignment {
        Assignment {
            id: format!("program-{}", self.id),
            name: format!(
                "{} {} · {}",
                self.icon,
                self.id,
                self.argv.first().map_or("", String::as_str)
            ),
            role: PaneRole::Agent,
            argv: self.argv.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleTemplate {
    pub role: String,
    pub program: String,
    pub instructions: String,
    pub task: String,
}

impl RoleTemplate {
    pub fn builtin(name: &str) -> Option<Self> {
        let (program, instructions, task) = match name.to_ascii_lowercase().as_str() {
            "review" => (
                "codex",
                "Review changes and report findings with file paths.",
                "Check the current diff for regressions.",
            ),
            "build" => (
                "claude",
                "Work on the assigned change and verify it with targeted tests.",
                "Read the assigned task and identify the affected files.",
            ),
            _ => return None,
        };
        Some(Self {
            role: name.into(),
            program: program.into(),
            instructions: instructions.into(),
            task: task.into(),
        })
    }
}

impl DefaultAgent {
    /// Executables in the launch editor. Shell uses the host default instead.
    pub const PROGRAMS: [Self; 3] = [Self::Codex, Self::Claude, Self::Agy];

    pub const fn aliases(self) -> &'static [&'static str] {
        match self {
            Self::Agy => &["antigravity"],
            Self::Claude => &["claude-code"],
            Self::Codex => &["openai-codex"],
            Self::Shell => &["interactive-shell"],
        }
    }

    pub const fn icon(self) -> &'static str {
        match self {
            Self::Agy => "A",
            Self::Claude => "C",
            Self::Codex => "X",
            Self::Shell => ">",
        }
    }

    pub fn argv(self) -> Option<Vec<String>> {
        (self != Self::Shell).then(|| vec![self.id().to_owned()])
    }

    pub fn from_alias(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| {
            agent.id().eq_ignore_ascii_case(name.trim())
                || agent
                    .aliases()
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(name.trim()))
        })
    }
}

/// Resolve only an explicitly chosen name. Aliases never identify a running executable.
pub fn program_argv(programs: &[ProgramPreset], name: &str) -> Option<Vec<String>> {
    if let Some(agent) = DefaultAgent::from_alias(name) {
        return agent.argv();
    }
    programs
        .iter()
        .find(|program| program.matches(name))
        .map(|program| program.argv.clone())
}
