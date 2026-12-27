//! Small groups of `AppState` fields that change together.

/// Which control the pointer is over, for hover styling.
#[derive(Debug, Default)]
pub struct HoverState {
    pub workspace_control: Option<crate::layout::types::WorkspaceControl>,
    pub sidebar_sharing: bool,
    pub sidebar_activity: bool,
    pub diagnostic_action: Option<crate::settings::Control>,
    pub terminal_tool: Option<crate::layout::types::TerminalTool>,
}

/// Sidebar visibility, open panels and scroll position.
#[derive(Debug, Default)]
pub struct SidebarView {
    pub(super) workspace_ranks: std::collections::HashMap<daedalus_proto::WorkspaceId, usize>,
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

impl LocalPromptView {
    /// Shows `prompt`, resetting focus and scroll when it is a different approval.
    pub fn replace(
        &mut self,
        prompt: Option<Box<daedalus_proto::actions_v2::client_local::Prompt>>,
    ) {
        if self.prompt.as_ref().map(|value| value.approval_id)
            != prompt.as_ref().map(|value| value.approval_id)
        {
            self.approve_focused = false;
            self.scroll = 0;
            self.scroll_limit = 0;
        }
        self.prompt = prompt;
    }

    /// Scrolls the prompt by `lines`, clamped to the limit. Returns whether it moved.
    pub fn scroll_by(&mut self, lines: isize) -> bool {
        let next = self
            .scroll
            .saturating_add_signed(lines)
            .min(self.scroll_limit);
        if self.prompt.is_some() && self.scroll != next {
            self.scroll = next;
            true
        } else {
            false
        }
    }

    /// Records the measured scroll limit and clamps the scroll position to it.
    pub fn set_scroll_limit(&mut self, limit: usize) {
        self.scroll_limit = limit;
        self.scroll = self.scroll.min(self.scroll_limit);
    }

    pub fn clear(&mut self) {
        self.prompt = None;
    }
}

/// The image preview tab and the preview read still in flight.
#[derive(Debug, Default)]
pub struct ImagePreviewState {
    pub current: Option<super::WorkspaceImageTab>,
    pub pending: Option<(daedalus_proto::PaneId, uuid::Uuid, String)>,
}

/// The toast on screen and how long it stays.
#[derive(Debug, Default)]
pub struct ToastState {
    pub inbox_target: Option<super::inbox::InboxPane>,
    pub current: Option<(String, bool, std::time::Instant)>,
    pub widget_level: Option<daedalus_proto::StatusLevel>,
    pub(super) paused_at: Option<std::time::Instant>,
}

/// Optional features the connected daemon reported.
#[derive(Debug, Default)]
pub struct DaemonFeatures {
    pub image_session: Option<uuid::Uuid>,
    pub worktree_discovery: bool,
    /// Local daemon supports the parent folder saved on this device.
    pub worktree_preview: bool,
    pub close_group: bool,
    pub worktree_target: bool,
    pub workbench: bool,
    pub automation: Option<uuid::Uuid>,
    pub recovery: bool,
    pub files: bool,
    pub changes: bool,
    pub commit_all: bool,
    /// Transport session and machine ID reported by the authenticated daemon.
    pub machine_commit: Option<(uuid::Uuid, String)>,
    pub workspace_activity: bool,
}
