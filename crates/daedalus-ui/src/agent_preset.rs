use clap::ValueEnum;
use daedalus_proto::actions::DefaultAgent;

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
    /// Picker order, taken from `DefaultAgent::ALL`.
    pub const ALL: [Self; DefaultAgent::ALL.len()] = {
        let mut all = [Self::Agy; DefaultAgent::ALL.len()];
        let mut index = 0;
        while index < all.len() {
            all[index] = Self::from_default(DefaultAgent::ALL[index]);
            index += 1;
        }
        all
    };

    const fn from_default(agent: DefaultAgent) -> Self {
        match agent {
            DefaultAgent::Agy => Self::Agy,
            DefaultAgent::Claude => Self::Claude,
            DefaultAgent::Codex => Self::Codex,
            DefaultAgent::Shell => Self::Shell,
        }
    }

    pub const fn default_agent(self) -> DefaultAgent {
        match self {
            Self::Agy => DefaultAgent::Agy,
            Self::Claude => DefaultAgent::Claude,
            Self::Codex => DefaultAgent::Codex,
            Self::Shell => DefaultAgent::Shell,
        }
    }

    pub const fn label(&self) -> &'static str {
        match self {
            Self::Agy => "agy — Antigravity CLI",
            Self::Claude => "claude — Claude Code",
            Self::Codex => "codex — OpenAI Codex CLI",
            Self::Shell => "shell — Interactive Shell",
        }
    }

    pub const fn short_name(&self) -> &'static str {
        self.default_agent().id()
    }

    pub const fn display_name(self) -> &'static str {
        self.default_agent().display_name()
    }

    pub fn command(&self) -> Option<Vec<String>> {
        match self {
            Self::Shell => None,
            _ => Some(vec![self.short_name().to_string()]),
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

impl From<DefaultAgent> for AgentPreset {
    fn from(agent: DefaultAgent) -> Self {
        Self::from_default(agent)
    }
}

impl From<AgentPreset> for DefaultAgent {
    fn from(preset: AgentPreset) -> Self {
        preset.default_agent()
    }
}

#[cfg(test)]
#[test]
fn presets_follow_the_default_agent_list() {
    assert_eq!(AgentPreset::ALL.map(DefaultAgent::from), DefaultAgent::ALL);
    assert_eq!(
        AgentPreset::ALL.map(|preset| preset.short_name()),
        ["agy", "claude", "codex", "shell"]
    );
    assert_eq!(AgentPreset::Agy.command(), Some(vec!["agy".to_string()]));
    assert_eq!(AgentPreset::Shell.command(), None);
}
