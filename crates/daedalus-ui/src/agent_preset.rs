use clap::ValueEnum;
use daedalus_proto::actions::DefaultAgent;

/// First-class Agent pane CLI presets selectable via `--agent` or the in-app picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AgentPreset {
    #[default]
    Agy,
    Claude,
    Codex,
    Shell,
}

impl ValueEnum for AgentPreset {
    fn value_variants<'a>() -> &'a [Self] {
        &Self::ALL
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        Some(
            clap::builder::PossibleValue::new(self.short_name())
                .aliases(self.default_agent().aliases().iter().copied()),
        )
    }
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
            Self::Agy => "A · agy — Antigravity CLI",
            Self::Claude => "C · claude — Claude Code",
            Self::Codex => "X · codex — OpenAI Codex CLI",
            Self::Shell => "> · shell — Interactive Shell",
        }
    }

    pub const fn short_name(&self) -> &'static str {
        self.default_agent().id()
    }

    pub const fn display_name(self) -> &'static str {
        self.default_agent().display_name()
    }

    pub fn command(&self) -> Option<Vec<String>> {
        self.default_agent().argv()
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
    for preset in AgentPreset::ALL {
        let agent = preset.default_agent();
        assert!(preset.label().starts_with(agent.icon()));
        for alias in agent.aliases() {
            assert_eq!(AgentPreset::from_str(alias, true), Ok(preset));
            assert_eq!(AgentPreset::from_executable(alias), None);
        }
    }
}
