pub mod actions;
pub mod actions_v2;
pub mod activity;
pub mod agent_bus;
pub mod agent_plan;
pub mod agent_team;
pub mod board_copy;
pub mod codec;
pub mod forward;
pub mod hosts;
pub mod job;
pub use job::{JobKey, JobPage, JobRequest};
mod launch_presets;
pub mod machine_file;
mod paste;
pub mod programs;
pub mod project;
pub mod remote;
pub mod rpc;
mod runtime_paths;
mod setup_recipes;
pub use setup_recipes::{
    ProviderRecovery, ProviderSupport, diagnostic_executables, diagnostic_provider,
    provider_executables, provider_support,
};
pub mod task_tree;
pub mod terminal_grid;
mod terminal_labels;
pub mod transport;
pub mod types;
pub mod window_capture;
pub mod workbench;

pub use activity::{ActivityCursor, ActivityEntry, ActivityKind, ActivityPage};
pub use codec::{
    CodecError, MAX_FRAME_SIZE, encode_frame, read_frame, read_frame_with_limit, write_frame,
};
pub use launch_presets::{
    CARGO_CHECK_PRESET, CARGO_TEST_PRESET, RunnerPreset, agent_launch_preset,
    canonical_agent_preset, cargo_launch_preset, cargo_runner_launch_preset_for_args,
};
pub use paste::{single_line_paste, wrap_bracketed_paste};
pub use project::{Assignment, ProjectSetupBaseline, RecentProject, validate_assignments};
pub use rpc::{
    ClientMessage, ObservedTurn, PersistenceHealth, PongInfo, ProtoError, Request, ResponsePayload,
    ServerEvent, ServerMessage, SetupInspection, StatusPublisher, WorktreeDestination,
    WorktreeTarget, WorktreeTargetPreview,
};
pub use rpc::{CloseGroupMember, CloseGroupPane, CloseGroupPreview};
pub use runtime_paths::{
    NamedServer, NamedServerPreview, default_config_file_path, default_events_socket_path,
    default_runtime_dir, default_socket_path, default_state_file_path,
    strip_windows_verbatim_prefix,
};
pub use terminal_grid::{
    Cell, CellFlags, Color, CursorState, GridDelta, GridRow, GridSnapshot, HistoryPageBounds,
    ImageAnimation, ImageFrame, InlineImage, MouseTracking, SearchMatch, SearchSpan, TerminalModes,
};
pub use terminal_labels::{
    edit_terminal_label, matches_terminal_labels, normalize_terminal_labels, terminal_labels,
};
pub use types::{
    AgentState, ContainerHealth, CustomAction, ExternalStatus, FailureTrace, GitWorkspaceStatus,
    GitWorktreeInfo, PaneId, PaneRole, PaneStatus, PaneSummary, PortMapping, PortSource,
    ProgramState, ProgramStatus, ProjectInfo, RunnerInsight, SidebarWidget, StatusLevel,
    StatusProvider, WidgetConfig, WorkspaceId, WorkspaceInfo, WorkspaceManifest,
};

#[cfg(test)]
mod tests;
