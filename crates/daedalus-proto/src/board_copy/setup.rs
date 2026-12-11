//! The setup step Needs you offers and the first-run screen.

/// The next setup step the Needs you band offers while no orchestrator is online.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStep {
    Choose,
    Register,
    Reconnect,
    Open,
}

impl SetupStep {
    /// The name the browser mirror and the fixture use.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Choose => "choose",
            Self::Register => "register",
            Self::Reconnect => "reconnect",
            Self::Open => "open",
        }
    }

    /// The step's button label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Choose => "Choose an orchestrator",
            Self::Register => "Register a terminal",
            Self::Reconnect => "Reconnect an agent",
            Self::Open => "Open an Agent",
        }
    }

    /// The line that explains the step.
    pub const fn detail(self) -> &'static str {
        match self {
            Self::Choose => "Select an online orchestrator in Team.",
            Self::Register => "Add an open Agent terminal to the board from Team.",
            Self::Reconnect => "Reconnect an agent or open an Agent terminal.",
            Self::Open => "Open an Agent terminal, then add it to the board from Team.",
        }
    }
}

/// The team column's link to the dialog that adds a running terminal, and that
/// dialog's title.
pub const ADD_AN_OPEN_TERMINAL: &str = "Add an open terminal";
/// The dialog's submit button.
pub const ADD_TO_BOARD: &str = "Add to board";
/// The Team column with no agents on the board.
pub const NO_AGENTS: &str = "No agents are on the board yet.";
/// The Team column with no agents and no terminal to add.
pub const START_AN_AGENT_TERMINAL: &str = "Start an Agent terminal to add it to the board.";
/// The first-run panel, which fills the board while it has no agents and no team.
pub const FIRST_RUN_TITLE: &str = "Set up a team for this workspace";
pub const FIRST_RUN_BODY: &str =
    "A lead plans the work and hands tasks to agents. You approve the plan; they do the rest.";
/// The first-run steps: what to do, then what it does.
pub const FIRST_RUN_STEPS: [(&str, &str); 3] = [
    (
        crate::agent_team::START_A_TEAM,
        "Opens agent terminals and makes one of them the lead",
    ),
    (
        "Give it a goal",
        "The lead proposes a plan and the agents it needs",
    ),
    ("Approve the plan", "Tasks start; you see them here"),
];
/// Above "Add an open terminal" on the first-run panel.
pub const FIRST_RUN_ALREADY: &str = "Already have agents running?";

/// First-run step `number`, counted from 1: "1 · Start a team · Opens agent terminals…".
pub fn first_run_step(number: usize) -> String {
    let (step, detail) = FIRST_RUN_STEPS[number - 1];
    format!("{number} · {step} · {detail}")
}
