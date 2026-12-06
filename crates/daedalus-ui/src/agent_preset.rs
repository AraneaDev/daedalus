use clap::ValueEnum;

/// First-class Agent pane CLI presets selectable via `--agent` or the in-app picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, ValueEnum)]
pub enum AgentPreset {
    #[default]
    Agy,
    Claude,
    Codex,
    Shell,
}

impl AgentPreset {
    pub const ALL: [Self; 4] = [Self::Agy, Self::Claude, Self::Codex, Self::Shell];

    pub const fn label(&self) -> &'static str {
        match self {
            Self::Agy => "agy — Antigravity CLI",
            Self::Claude => "claude — Claude Code",
            Self::Codex => "codex — OpenAI Codex CLI",
            Self::Shell => "shell — Interactive Shell",
        }
    }

    pub const fn short_name(&self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Shell => "shell",
        }
    }

    pub fn command(&self) -> Option<Vec<String>> {
        match self {
            Self::Agy => Some(vec!["agy".to_string()]),
            Self::Claude => Some(vec!["claude".to_string()]),
            Self::Codex => Some(vec!["codex".to_string()]),
            Self::Shell => None,
        }
    }

    pub fn from_cli_name(name: &str) -> Option<Self> {
        let canonical = daedalus_proto::canonical_agent_preset(name)?;
        Self::ALL
            .into_iter()
            .find(|preset| preset.short_name() == canonical)
    }

    pub(crate) fn from_executable(program: &str) -> Option<Self> {
        daedalus_proto::agent_launch_preset(program).and_then(Self::from_cli_name)
    }
}
