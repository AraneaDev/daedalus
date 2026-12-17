mod accept_backoff;
mod agent_bus;
pub mod agent_detector;
mod agent_nudge;
mod agent_teams;
pub mod agent_token;
mod credential_bytes;
mod event_broadcast;
pub mod external_hook;
mod file_read;
pub mod isolation;
mod journal;
pub mod manifest;
pub mod pane_actor;
pub mod persistence;
mod preview;
mod process;
mod recovery;
pub mod registry;
#[cfg(unix)]
mod review;
pub mod runtime_monitor;
pub mod server;
mod setup;
pub mod shell_integration;
mod snapshots;
pub mod supervisor;
mod terminal_wire;
mod watch_flag;
pub mod workbench;
pub mod worktree;

/// Background probes run from a detached daemon, which has no console to inherit.
fn background_command(program: &str) -> std::process::Command {
    let command = std::process::Command::new(program);
    #[cfg(windows)]
    let command = {
        use std::os::windows::process::CommandExt;
        let mut command = command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        command
    };
    command
}
