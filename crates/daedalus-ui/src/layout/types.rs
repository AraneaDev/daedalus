//! Plain layout enums that `state` stores. A leaf module: it imports nothing from the
//! rest of daedalus-ui, so `state` can name these types without depending on `layout`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Divider {
    Column,
    RightRow,
    UpperRow,
    LowerRow,
}

impl Divider {
    pub fn is_column(self) -> bool {
        self == Self::Column
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalTool {
    Find,
    Older,
    Live,
    Actions,
    TakeSize,
}

impl TerminalTool {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Find => "Find",
            Self::Older => "Older output",
            Self::Live => "Live output",
            Self::Actions => "Terminal actions",
            Self::TakeSize => "Take control of size",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceControl {
    Terminals,
    AgentBoard,
    SearchCommands,
    TerminalLayout,
    Theme,
    Settings,
}

impl WorkspaceControl {
    pub const ALL: [Self; 6] = [
        Self::Terminals,
        Self::AgentBoard,
        Self::SearchCommands,
        Self::TerminalLayout,
        Self::Theme,
        Self::Settings,
    ];

    pub fn is_view_tab(self) -> bool {
        matches!(self, Self::Terminals | Self::AgentBoard)
    }

    pub fn is_selected_view(self, board_open: bool) -> bool {
        self == if board_open {
            Self::AgentBoard
        } else {
            Self::Terminals
        }
    }
}
