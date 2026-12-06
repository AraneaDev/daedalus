//! Small groups of `AppState` fields that change together.

/// Which control the pointer is over, for hover styling.
#[derive(Debug, Default)]
pub struct HoverState {
    pub workspace_control: Option<crate::layout::WorkspaceControl>,
    pub sidebar_sharing: bool,
    pub sidebar_activity: bool,
    pub diagnostic_action: Option<crate::settings::Control>,
    pub terminal_tool: Option<crate::layout::TerminalTool>,
}

/// Sidebar visibility, open panels and scroll position.
#[derive(Debug, Default)]
pub struct SidebarView {
    pub override_panel: Option<bool>,
    pub panels: [bool; 2],
    pub scroll: f32,
}

/// The client-local approval prompt and its scroll state.
#[derive(Debug, Default)]
pub struct LocalPromptView {
    pub prompt: Option<Box<daedalus_proto::actions_v2::client_local::Prompt>>,
    pub approve_focused: bool,
    pub scroll: usize,
    pub scroll_limit: usize,
}
