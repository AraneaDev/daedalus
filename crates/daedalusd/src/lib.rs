mod accept_backoff;
mod agent_bus;
pub mod agent_detector;
mod agent_nudge;
// Task 5 of the agent teams work starts teams through this module.
#[allow(dead_code)]
mod agent_teams;
pub mod agent_token;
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
pub mod registry;
pub mod runtime_monitor;
pub mod server;
mod setup;
pub mod shell_integration;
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
