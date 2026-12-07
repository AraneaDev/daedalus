pub mod actions;
pub mod actions_v2;
pub mod activity;
pub mod agent_bus;
pub mod agent_plan;
pub mod codec;
mod launch_presets;
pub mod project;
pub mod remote;
pub mod rpc;
mod runtime_paths;
mod setup_recipes;
pub mod transport;
pub mod types;
pub mod workbench;

pub use activity::{ActivityCursor, ActivityEntry, ActivityKind, ActivityPage};
pub use codec::{
    CodecError, MAX_FRAME_SIZE, encode_frame, read_frame, read_frame_with_limit, write_frame,
};
pub use launch_presets::{
    CARGO_CHECK_PRESET, CARGO_TEST_PRESET, RunnerPreset, agent_launch_preset,
    canonical_agent_preset, cargo_launch_preset, cargo_runner_launch_preset_for_args,
};
pub use project::{Assignment, ProjectSetupBaseline, RecentProject, validate_assignments};
pub use rpc::{
    ClientMessage, PersistenceHealth, PongInfo, ProtoError, Request, ResponsePayload, ServerEvent,
    ServerMessage, SetupInspection,
};
pub use runtime_paths::{
    default_config_file_path, default_events_socket_path, default_runtime_dir, default_socket_path,
    default_state_file_path, strip_windows_verbatim_prefix,
};
pub use types::{
    AgentState, Cell, CellFlags, Color, ContainerHealth, CursorState, CustomAction, ExternalStatus,
    FailureTrace, GitWorkspaceStatus, GitWorktreeInfo, GridDelta, GridRow, GridSnapshot,
    HistoryPageBounds, MouseTracking, PaneId, PaneRole, PaneStatus, PaneSummary, PortMapping,
    PortSource, ProjectInfo, RunnerInsight, SearchMatch, SearchSpan, SidebarWidget, StatusLevel,
    StatusProvider, TerminalModes, WidgetConfig, WorkspaceId, WorkspaceInfo, WorkspaceManifest,
    single_line_paste, wrap_bracketed_paste,
};

#[cfg(test)]
mod tests;
