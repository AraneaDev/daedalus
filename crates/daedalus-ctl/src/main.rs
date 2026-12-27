mod client;
mod commands;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Generator;
use client::DaemonClient;
use daedalus_proto::{
    AgentState, ClientMessage, PaneRole, ResponsePayload, StatusLevel, default_socket_path,
};
use std::collections::HashMap;
use std::path::PathBuf;
use uuid::Uuid;

const DEFAULT_LAUNCHD_LABEL: &str = "dev.aranea.daedalusd";
const DEFAULT_DAEDALUSD_BIN: &str = "/usr/local/bin/daedalusd";

#[derive(Debug, Parser)]
#[command(
    name = "daedalus-ctl",
    about = "CLI control and smoke client for daedalusd"
)]
struct Cli {
    /// Select a named daemon locally or on the saved SSH host.
    #[arg(long, global = true)]
    server: Option<String>,
    /// Use the selected server's explicitly provisioned owner credential.
    #[arg(long, global = true, requires = "server")]
    owner: bool,
    /// Saved SSH host to use instead of the default socket and auth token.
    #[arg(long, global = true)]
    host: Option<String>,
    /// Select a saved host by immutable ID for a job or pane attachment.
    #[arg(long, global = true, conflicts_with = "host")]
    host_id: Option<Uuid>,
    /// Check the saved destination and daemon instance before reopening a pane.
    #[arg(long, global = true)]
    resume_attachment: Option<String>,
    /// UI config profile used to find the saved host directory.
    #[arg(long, global = true, env = "DAEDALUS_CONFIG")]
    config: Option<PathBuf>,
    #[arg(long, global = true, env = "DAEDALUS_SOCKET")]
    socket: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        env = "DAEDALUS_AUTH_TOKEN",
        hide_env_values = true
    )]
    auth_token: Option<String>,
    #[command(subcommand)]
    command: Commands,
}

#[cfg(test)]
#[test]
fn owner_file_platform_requires_explicit_server_and_role() {
    assert!(Cli::try_parse_from(["daedalus-ctl", "--owner", "ping"]).is_err());
    let shared = Cli::try_parse_from(["daedalus-ctl", "--server", "blue", "ping"]).unwrap();
    assert!(!shared.owner);
    let owner =
        Cli::try_parse_from(["daedalus-ctl", "--server", "blue", "--owner", "ping"]).unwrap();
    assert!(owner.owner);
}

#[cfg(test)]
#[test]
fn accepts_workspace_update_and_widget_creation() {
    Cli::try_parse_from([
        "daedalus-ctl",
        "workspace",
        "update",
        "--dir",
        ".",
        "--dry-run",
        "--json",
    ])
    .unwrap();
    Cli::try_parse_from(["daedalus-ctl", "widget", "create", "branch", "--file", "-"]).unwrap();
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Print the installed agent setup guide offline.
    #[command(long_flag = "skill")]
    Skill,
    /// Print a shell completion script without connecting to a daemon.
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Capture one local Daedalus window to a new PNG.
    Screenshot(commands::screenshot::Options),
    /// Manage isolated daemons locally or on a saved SSH host.
    Server {
        #[command(subcommand)]
        action: commands::server::Action,
    },
    /// Manage saved SSH hosts for this profile.
    Host {
        #[command(subcommand)]
        action: commands::host::Action,
    },
    /// Transfer a bounded file using a daemon owner credential and an explicit folder grant.
    MachineFile {
        machine: String,
        #[command(subcommand)]
        action: commands::host::FileAction,
    },
    /// Review and confirm one command on an enabled daemon as the authenticated owner.
    MachineCommand(commands::machine_command::Options),
    /// Forward one loopback port to an owner-approved port over the private connection.
    MachineForward(commands::forward::Options),
    /// Run and follow commands retained by this daemon.
    Job {
        #[command(subcommand)]
        action: commands::job::JobAction,
    },
    Ping,
    /// Discover or run typed workbench actions.
    Rpc {
        #[command(subcommand)]
        action: commands::rpc_actions::Command,
    },
    Workspace {
        #[command(subcommand)]
        action: WorkspaceAction,
    },
    Widget {
        #[command(subcommand)]
        action: commands::widget::Action,
    },
    /// Coordinate opted-in agent panes in a workspace.
    Agent(commands::agent_bus::Agent),
    Worktree {
        #[command(subcommand)]
        action: WorktreeAction,
    },
    Status {
        #[command(subcommand)]
        action: StatusAction,
    },
    /// Deliver an alert to a selected viewer.
    Notification {
        #[command(subcommand)]
        action: commands::pane::Notification,
    },
    /// Open an editable draft for human review.
    Feedback {
        #[command(subcommand)]
        action: commands::pane::Feedback,
    },
    Pane {
        #[command(subcommand)]
        action: PaneAction,
    },
    Action {
        #[command(subcommand)]
        action: CustomActionCommand,
    },
    AgentState {
        #[command(subcommand)]
        action: AgentStateAction,
    },
    /// Inspect live agent detection and refresh local prompt rules.
    Detector {
        #[command(subcommand)]
        action: commands::diagnostics::Detector,
    },
    FailureTrace {
        pane_id: Uuid,
        #[arg(long)]
        json: bool,
    },
    Events {
        #[arg(long)]
        pane: Option<Uuid>,
        #[arg(long)]
        json: bool,
    },
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
}

#[derive(Debug, Subcommand)]
enum CustomActionCommand {
    List {
        #[arg(long, conflicts_with = "dir")]
        workspace: Option<Uuid>,
        #[arg(long, conflicts_with = "workspace")]
        dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    Run {
        action_id: String,
        #[arg(long, conflicts_with = "dir")]
        workspace: Option<Uuid>,
        #[arg(long, conflicts_with = "workspace")]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum ServiceAction {
    /// Print a macOS launchd user agent plist (~/Library/LaunchAgents/dev.aranea.daedalusd.plist)
    PrintLaunchd {
        #[arg(long)]
        binary: Option<PathBuf>,
        #[arg(long)]
        label: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum WorkspaceAction {
    Create {
        name: String,
        #[arg(long)]
        dir: PathBuf,
        #[arg(long = "env")]
        env: Vec<String>,
        /// Start default terminals using the reviewed project manifest.
        #[arg(long)]
        provision: bool,
    },
    List {
        /// Print workspace identity and pane IDs as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List recently used projects, newest first
    Recent,
    /// Inspect the current workbench configuration.
    Configure(commands::workspace_config::Configure),
    /// Preview or apply a portable workspace document.
    Import(commands::workspace_config::Import),
    /// Export the workspace and its embedded widget templates.
    Export(commands::workspace_config::Export),
    /// Preview or apply the shared configuration from the checkout.
    Update(commands::workspace_config::Update),
    Close {
        id: Uuid,
        /// Review the primary and linked workspaces, then confirm closing them together.
        #[arg(long, conflicts_with_all = ["compose_down", "remove_worktree", "force"])]
        group: bool,
        /// List the affected workspaces and terminals without closing anything.
        #[arg(long, requires = "group")]
        preview: bool,
        #[arg(long)]
        compose_down: bool,
        #[arg(long)]
        remove_worktree: bool,
        #[arg(long, requires = "remove_worktree")]
        force: bool,
    },
}

#[derive(Debug, Subcommand)]
enum WorktreeAction {
    List {
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    Create {
        branch: String,
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        existing: bool,
        /// Starting Git revision for a new branch (defaults to HEAD).
        #[arg(long, conflicts_with = "existing")]
        base: Option<String>,
        /// Absolute checkout path on the daemon host, including the final folder name.
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long = "env")]
        env: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum LevelArg {
    Info,
    Ok,
    Warn,
    Error,
}

impl From<LevelArg> for StatusLevel {
    fn from(level: LevelArg) -> Self {
        match level {
            LevelArg::Info => StatusLevel::Info,
            LevelArg::Ok => StatusLevel::Ok,
            LevelArg::Warn => StatusLevel::Warn,
            LevelArg::Error => StatusLevel::Error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum StatusPreset {
    Phrourion,
    Cassandra,
}

impl StatusPreset {
    fn canonical_source(self) -> &'static str {
        match self {
            Self::Phrourion => "phrourion",
            Self::Cassandra => "cassandra",
        }
    }
}

fn resolve_status_source(
    preset: Option<StatusPreset>,
    source: Option<String>,
) -> Result<String, String> {
    match (source, preset) {
        (Some(s), _) if !s.trim().is_empty() => Ok(s),
        (Some(_), Some(p)) => Ok(p.canonical_source().to_string()),
        (Some(_), None) => Err("status source cannot be empty".to_string()),
        (None, Some(p)) => Ok(p.canonical_source().to_string()),
        (None, None) => Err("either --preset or source must be provided".to_string()),
    }
}

fn parse_agent_state(s: &str) -> Result<AgentState, String> {
    AgentState::from_cli_name(s).ok_or_else(|| {
        let names: Vec<&str> = AgentState::CLI_NAMES
            .iter()
            .map(|&(name, _)| name)
            .collect();
        format!(
            "invalid agent state '{s}'; expected one of: {}",
            names.join(", ")
        )
    })
}

#[derive(Debug, Subcommand)]
enum AgentStateAction {
    Set {
        #[arg(value_parser = parse_agent_state)]
        state: AgentState,
        #[arg(long, conflicts_with_all = ["workspace", "dir"])]
        pane: Option<Uuid>,
        #[arg(long, conflicts_with_all = ["pane", "dir"])]
        workspace: Option<Uuid>,
        #[arg(long, conflicts_with_all = ["pane", "workspace"])]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum StatusAction {
    #[command(visible_alias = "set")]
    Publish {
        #[command(flatten)]
        scope: commands::status::Scope,
        /// Expire a sequenced report after this many milliseconds.
        #[arg(long, requires = "sequence", value_parser = clap::value_parser!(u64).range(1..=86_400_000))]
        ttl_ms: Option<u64>,
        #[arg(long, value_enum)]
        preset: Option<StatusPreset>,
        #[arg(long, required_unless_present = "preset")]
        source: Option<String>,
        #[arg(long)]
        label: String,
        #[arg(long, value_enum, default_value_t = LevelArg::Info)]
        level: LevelArg,
        #[arg(long, conflicts_with = "dir")]
        workspace: Option<Uuid>,
        #[arg(long, conflicts_with = "workspace")]
        dir: Option<PathBuf>,
        #[arg(long)]
        detail: Option<String>,
    },
    #[command(visible_alias = "remove")]
    Clear {
        #[command(flatten)]
        scope: commands::status::Scope,
        #[arg(required_unless_present = "preset")]
        source: Option<String>,
        #[arg(long, value_enum)]
        preset: Option<StatusPreset>,
        #[arg(long, conflicts_with = "dir")]
        workspace: Option<Uuid>,
        #[arg(long, conflicts_with = "workspace")]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum RoleArg {
    Agent,
    Service,
    Runner,
}

impl From<RoleArg> for PaneRole {
    fn from(r: RoleArg) -> Self {
        match r {
            RoleArg::Agent => PaneRole::Agent,
            RoleArg::Service => PaneRole::Service,
            RoleArg::Runner => PaneRole::Runner,
        }
    }
}

#[derive(Debug, Subcommand)]
enum PaneAction {
    /// View and type in a running pane. Press Ctrl+] to detach.
    Attach {
        /// Pane UUID or @alias of a running named agent.
        pane_id: commands::pane::Address,
        /// Discard local input and leave the pane size unchanged.
        #[arg(long, conflicts_with = "take_size")]
        read_only: bool,
        /// Take over resizing the pane to match this terminal.
        #[arg(long)]
        take_size: bool,
    },
    /// List live and finished terminals matching every label across workspaces.
    List {
        #[arg(long)]
        workspace: Option<Uuid>,
        #[arg(long = "label")]
        labels: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Set one key=value or remove a key, preserving unrelated labels.
    Label {
        workspace_id: Uuid,
        pane_id: Uuid,
        #[arg(required_unless_present = "remove", conflicts_with = "remove")]
        assignment: Option<String>,
        #[arg(long)]
        remove: Option<String>,
    },
    Spawn {
        /// Attach key=value metadata. Repeat for multiple keys.
        #[arg(long = "label")]
        labels: Vec<String>,
        /// Select a built-in or project program by name or alias.
        #[arg(long, conflicts_with_all = ["command", "shell"])]
        program: Option<String>,
        workspace_id: Uuid,
        #[arg(long, value_enum, default_value_t = RoleArg::Agent)]
        role: RoleArg,
        #[arg(long)]
        shell: Option<String>,
        #[arg(long, env = "DAEDALUS_HEADLESS_COLS", default_value_t = 120)]
        cols: u16,
        #[arg(long, env = "DAEDALUS_HEADLESS_ROWS", default_value_t = 40)]
        rows: u16,
        #[arg(long = "env")]
        env: Vec<String>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    Close {
        pane_id: Uuid,
    },
    Send {
        /// Pane UUID or @alias of a running named agent.
        pane_id: commands::pane::Address,
        text: String,
        #[arg(long)]
        newline: bool,
        #[arg(long)]
        bracketed_paste: bool,
        /// Wait up to this many seconds for fresh activity followed by idle.
        #[arg(long, requires = "expect", value_parser = clap::value_parser!(u64).range(1..=86400))]
        wait_observed: Option<u64>,
        /// Submit only when idle or working and without a draft. Print the turn UUID.
        #[arg(long, value_parser = commands::pane::condition, conflicts_with_all = ["newline","bracketed_paste"])]
        expect: Option<AgentState>,
        /// Ordered cursor keys before submission. Enter is implicit.
        #[arg(long = "key", requires = "expect", value_parser = ["left","right","home","end","enter"])]
        keys: Vec<String>,
    },
    /// Wait for an explicit acknowledgement of this exact guarded send.
    WaitTurn {
        pane_id: Uuid,
        turn: Uuid,
        #[arg(long, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..=86400))]
        timeout: u64,
    },
    /// Acknowledge a guarded send once the requested work is complete.
    CompleteTurn {
        pane_id: Uuid,
        turn: Uuid,
    },
    Resize {
        pane_id: Uuid,
        cols: u16,
        rows: u16,
    },
    /// Print the live terminal dimensions, cursor and retained history length.
    Geometry {
        pane_id: Uuid,
        #[arg(long)]
        json: bool,
    },
    /// Print terminal text without resizing the pane.
    Read {
        /// Pane UUID or @alias of a running named agent.
        pane_id: commands::pane::Address,
        /// Recent includes up to 256 history rows. Detection reads the agent's plain prompt window.
        #[arg(long, value_enum, default_value_t = commands::pane::ReadSource::Visible, conflicts_with_all = ["visible", "scrollback"])]
        source: commands::pane::ReadSource,
        /// ANSI reconstructs cell styling only.
        #[arg(long, value_enum, default_value_t = commands::pane::ReadFormat::Plain)]
        format: commands::pane::ReadFormat,
        #[arg(long, conflicts_with = "scrollback")]
        visible: bool,
        /// Number of history rows to read, newest page first.
        #[arg(long, value_parser = clap::value_parser!(u16).range(1..=256))]
        scrollback: Option<u16>,
        /// Skip this many history rows immediately above the viewport.
        #[arg(long, requires = "scrollback")]
        offset: Option<usize>,
    },
    /// Print the neighboring pane ID, optionally focusing it in one viewer.
    Focus {
        #[command(flatten)]
        target: commands::pane::Target,
        /// Connected session ID from client.sessions.list.
        #[arg(long)]
        viewer: Option<Uuid>,
    },
    /// Focus a task pane and set zoom in one connected viewer.
    Zoom {
        workspace_id: Uuid,
        pane_id: Uuid,
        #[arg(long)]
        viewer: Uuid,
        #[arg(long)]
        off: bool,
        #[arg(long)]
        revision: Option<u64>,
    },
    /// Move an independent live shell and print the destination workspace ID.
    Move(commands::pane::Move),
    /// Exchange two neighboring panes in a shared task.
    Swap(commands::pane::Target),
    /// Set the left or top share of the specified divider (15–85 percent).
    Divider {
        #[command(flatten)]
        target: commands::pane::Target,
        #[arg(value_parser = clap::value_parser!(u16).range(15..=85))]
        percent: u16,
    },
    Snapshot {
        pane_id: Uuid,
    },
    Trace {
        pane_id: Uuid,
    },
}

fn parse_env_pairs(pairs: &[String]) -> Result<HashMap<String, String>, String> {
    let mut map = HashMap::new();
    for pair in pairs {
        let (k, v) = pair
            .split_once('=')
            .ok_or_else(|| format!("invalid --env '{pair}', expected KEY=VALUE"))?;
        map.insert(k.to_string(), v.to_string());
    }
    Ok(map)
}

fn unexpected_response(payload: ResponsePayload) -> Box<dyn std::error::Error> {
    format!("unexpected response payload: {payload:?}").into()
}

/// Format unix seconds as `YYYY-MM-DD HH:MM` in UTC.
fn format_utc_minute(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil-from-days (Howard Hinnant), valid for the proleptic Gregorian calendar.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rem / 3_600,
        rem % 3_600 / 60
    )
}

fn format_recent_project(project: &daedalus_proto::RecentProject) -> String {
    format!(
        "{}\t{}\t{}",
        project.name,
        project.root_dir.display(),
        format_utc_minute(project.last_used)
    )
}

fn expect_ok(payload: ResponsePayload) -> Result<(), Box<dyn std::error::Error>> {
    match payload {
        ResponsePayload::Ok => Ok(()),
        other => Err(unexpected_response(other)),
    }
}

/// The clap command tree and the command futures need more than the 1 MiB main-thread stack
/// Windows gives a debug build, so the CLI runs on a thread with a stack of its own.
const CLI_STACK_BYTES: usize = 8 * 1024 * 1024;

fn main() -> std::process::ExitCode {
    let status = std::thread::Builder::new()
        .name("daedalus-ctl".into())
        .stack_size(CLI_STACK_BYTES)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("build the tokio runtime")
                .block_on(cli_main())
        })
        .expect("spawn the CLI thread")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    // Windows can return the full process status. ExitCode only accepts u8.
    match u8::try_from(status) {
        Ok(code) => std::process::ExitCode::from(code),
        #[cfg(windows)]
        Err(_) => std::process::exit(status),
        #[cfg(not(windows))]
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

async fn cli_main() -> i32 {
    let mut args: Vec<_> = std::env::args_os().collect();
    let dae = args
        .first()
        .is_some_and(|program| commands::agent_bus::invoked_as_dae(program));
    if dae {
        args = commands::agent_bus::dae_args(args);
    }
    let cli = Cli::parse_from(args);
    let result = if let Commands::Job {
        action:
            commands::job::JobAction::Wait {
                timeout_seconds: Some(seconds),
                ..
            },
    } = cli.command
    {
        // One deadline covers destination resolution, connection, authentication and polling.
        match tokio::time::timeout(
            std::time::Duration::from_secs(seconds.into()),
            run(cli, dae),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => return commands::job::timed_out().await,
        }
    } else {
        run(cli, dae).await
    };
    match result {
        Ok(()) => 0,
        Err(error) if error.is::<commands::machine_command::Exit>() => i32::from(
            error
                .downcast_ref::<commands::machine_command::Exit>()
                .unwrap()
                .0,
        ),
        Err(error) if error.is::<commands::job::Exit>() => {
            error.downcast_ref::<commands::job::Exit>().unwrap().0
        }
        // `dae` is typed by agents, so it prints the message alone, not a Debug dump.
        Err(error) if dae => {
            eprintln!("{error}");
            1
        }
        Err(error) => {
            eprintln!("Error: {error:?}");
            1
        }
    }
}

fn has_ambient_agent_identity() -> bool {
    ["DAEDALUS_PANE_ID", "DAEDALUS_WORKSPACE_ID"]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
}

fn reconnect_args(
    profile: &std::path::Path,
    host: Option<Uuid>,
    socket: &std::path::Path,
    server: Option<&str>,
    owner: bool,
) -> Option<String> {
    fn quote(path: &std::path::Path) -> Option<String> {
        let s = path.to_str().filter(|s| !s.chars().any(char::is_control))?;
        #[cfg(not(windows))]
        return Some(shell_words::quote(s).into_owned());
        #[cfg(windows)]
        return Some(format!("'{}'", s.replace('\'', "''")));
    }
    let mut args = Vec::new();
    if let Some(id) = host {
        args.push(format!(
            "--config {} --host-id {id}",
            quote(&std::path::absolute(profile).ok()?)?
        ));
    } else if server.is_none() {
        args.push(format!("--socket {}", quote(socket)?));
    }
    if let Some(name) = server {
        args.push(format!("--server {name}"));
        if owner {
            args.push("--owner".into());
        }
    }
    Some(args.join(" "))
}

/// Check the destination before SSH or authentication. An attachment also
/// needs to check the returned instance in its cancellable terminal session.
fn verify_destination(
    command: &Commands,
    resume: Option<&str>,
    selected: client::Destination,
) -> Result<Option<Uuid>, client::ClientError> {
    let (expected, instance) = match (command, resume) {
        (Commands::Job { action }, None) => (action.destination(), None),
        (_, None) => return Ok(None),
        (
            Commands::Pane {
                action:
                    PaneAction::Attach {
                        pane_id: commands::pane::Address::Pane(id),
                        ..
                    },
            },
            Some(pin),
        ) => {
            let parts: Vec<_> = pin.split('.').collect();
            let ["v1", host, instance, pane, digest] = parts.as_slice() else {
                return Err("invalid attachment ID".into());
            };
            if id.0 != pane.parse::<Uuid>()? {
                return Err("Wrong pane for attachment recovery.".into());
            }
            let target = client::Destination::parse(host, digest).ok_or("invalid attachment ID")?;
            (Some(target), Some(instance.parse()?))
        }
        _ => return Err("Attachment recovery requires the original pane UUID.".into()),
    };
    if expected.is_some_and(|target| target != selected) {
        return Err(
            "Wrong host or changed destination. Select the original host and server.".into(),
        );
    }
    Ok(instance)
}

async fn run(mut cli: Cli, dae: bool) -> Result<(), Box<dyn std::error::Error>> {
    let attaching = matches!(
        cli.command,
        Commands::Pane {
            action: PaneAction::Attach { .. }
        }
    );
    let tracked = attaching || matches!(cli.command, Commands::Job { .. });
    if cli.host_id.is_some() && !tracked {
        return Err("--host-id requires job or pane attach".into());
    }
    if cli.resume_attachment.is_some() && !attaching {
        return Err("--resume-attachment requires pane attach".into());
    }
    if attaching {
        commands::pane::check_tty()?;
    }
    if dae {
        commands::agent_bus::pane_from_env()?;
    }
    if let Commands::Detector {
        action: commands::diagnostics::Detector::Providers,
    } = cli.command
    {
        commands::diagnostics::print_providers();
        return Ok(());
    }
    if let Commands::Skill = cli.command {
        use std::io::Write;
        let guide = format!(include_str!("agent-guide.md"), env!("CARGO_PKG_VERSION"));
        std::io::stdout().lock().write_all(guide.as_bytes())?;
        return Ok(());
    }
    if let Commands::Completions { shell } = cli.command {
        let mut command = Cli::command().bin_name("daedalus-ctl");
        command.build();
        let mut stdout = std::io::stdout().lock();
        if shell == clap_complete::Shell::Bash {
            use std::io::Write;
            // clap_complete 4.6.12 encodes the binary's hyphen differently
            // in Bash case labels and in the matching command variable.
            let mut script = Vec::new();
            shell.try_generate(&command, &mut script)?;
            let bash = String::from_utf8(script)?.replace("daedalus__subcmd__ctl", "daedalus__ctl");
            stdout.write_all(bash.as_bytes())?;
        } else {
            shell.try_generate(&command, &mut stdout)?;
        }
        return Ok(());
    }
    let profile = cli
        .config
        .unwrap_or_else(daedalus_proto::default_config_file_path);
    if (cli.server.is_some() || matches!(cli.command, Commands::Server { .. }))
        && (cli
            .auth_token
            .as_deref()
            .is_some_and(|token| token.starts_with("dagent."))
            || std::env::var_os("DAEDALUS_AUTH_TOKEN")
                .is_some_and(|token| token.as_encoded_bytes().starts_with(b"dagent.")))
    {
        return Err("named server management requires an unscoped shell".into());
    }
    if cli.server.is_some()
        && (dae
            || matches!(
                cli.command,
                Commands::Service { .. }
                    | Commands::Host { .. }
                    | Commands::Server { .. }
                    | Commands::Screenshot(_)
            ))
    {
        return Err("this command does not accept --server".into());
    }
    if let Commands::Server { action } = cli.command {
        return commands::server::execute(action, cli.host.as_deref(), &profile).await;
    }
    if let Commands::Screenshot(options) = cli.command {
        if cli.host.is_some() || dae {
            return Err("Screenshots require the local desktop CLI.".into());
        }
        return commands::screenshot::execute(options).await;
    }
    if let Commands::Rpc {
        action: commands::rpc_actions::Command::Openrpc,
    } = cli.command
    {
        println!(
            "{}",
            serde_json::to_string_pretty(&daedalus_proto::actions_v2::openrpc())?
        );
        return Ok(());
    }
    if let Commands::Host { action } = cli.command {
        if cli.host.is_some() {
            return Err("host management does not accept --host".into());
        }
        return commands::host::execute(action, &profile).await;
    }
    if cli.server.is_some() {
        if matches!(cli.command, Commands::Agent(_)) && has_ambient_agent_identity() {
            return Err("agent --server requires an unscoped shell".into());
        }
        cli.auth_token = None;
    } else if cli.host.is_some() || cli.host_id.is_some() {
        if dae || matches!(cli.command, Commands::Service { .. }) {
            return Err("this command does not accept --host".into());
        }
        // Agent join gets its pane from clap, while helper, "me" and workspace
        // resolution read these variables at runtime. Reject both sources before
        // opening a tunnel. A matching UUID on another daemon is unrelated.
        if matches!(cli.command, Commands::Agent(_)) && has_ambient_agent_identity() {
            return Err(
                "agent --host requires a shell without DAEDALUS_PANE_ID or DAEDALUS_WORKSPACE_ID"
                    .into(),
            );
        }
    }
    // Resolve only once, including for named servers. A catalog edit during
    // connection must never redirect a validated operation by display name.
    let saved = match (cli.host_id, cli.host.as_deref()) {
        (Some(id), _) => Some(commands::host::by_id(&profile, id)?),
        (_, Some(name)) => Some(commands::host::lookup(&profile, name)?),
        _ => None,
    };
    if cli.server.is_none()
        && let Some(host) = &saved
    {
        let endpoint = commands::host::endpoint(host.clone())?;
        cli.socket = Some(endpoint.endpoint);
        cli.auth_token = endpoint.token;
    }
    let caller = commands::agent_bus::Caller {
        dae,
        agent_token: cli
            .auth_token
            .as_deref()
            .is_some_and(|token| token.starts_with("dagent.")),
    };
    let socket = cli.socket.unwrap_or_else(default_socket_path);

    if let Commands::Service { action } = cli.command {
        commands::service::execute(action, &socket);
        return Ok(());
    }

    if let Commands::Rpc {
        action: commands::rpc_actions::Command::List { version },
    } = cli.command
    {
        return commands::rpc_actions::print_catalog(version);
    }

    let mut expected_instance = None;
    let mut destination = None;
    if tracked {
        // Keep relative Unix sockets short for connect and recovery. Only
        // their identity includes the original working directory.
        let identity_path = if let Some(host) = &saved {
            PathBuf::from(&host.endpoint)
        } else if let Some(name) = &cli.server {
            daedalus_proto::NamedServer::new(name)?.socket_path()
        } else if cfg!(unix)
            && !socket
                .to_str()
                .is_some_and(|p| p.starts_with("ssh://") || p.starts_with("tcp://"))
            && socket.is_relative()
        {
            std::path::absolute(&socket)?
        } else {
            socket.clone()
        };
        let selected = client::Destination::new(
            saved.as_ref(),
            &identity_path,
            cli.server.as_deref(),
            cli.owner,
        );
        expected_instance =
            verify_destination(&cli.command, cli.resume_attachment.as_deref(), selected)?;
        destination = Some(selected);
    }
    let mut client = if let Some(name) = &cli.server {
        let binary_stream = matches!(&cli.command, Commands::MachineCommand(options) if options.stream)
            || matches!(&cli.command, Commands::MachineForward(_));
        commands::server::connect(name, saved.as_ref(), cli.owner, binary_stream).await?
    } else {
        DaemonClient::connect_with_auth(&socket, cli.auth_token.as_deref()).await?
    };
    if tracked {
        client.destination = destination;
        client.expected_instance = expected_instance;
        client.reconnect_args = reconnect_args(
            &profile,
            saved.as_ref().map(|h| h.id),
            &socket,
            cli.server.as_deref(),
            cli.owner,
        );
    }

    match cli.command {
        Commands::Rpc {
            action: commands::rpc_actions::Command::Run { file },
        } => {
            if !commands::rpc_actions::run(&mut client, file).await? {
                return Err("action failed".into());
            }
        }
        Commands::Rpc {
            action: commands::rpc_actions::Command::Events { after, v2, epoch },
        } => {
            commands::rpc_actions::events(&mut client, after, v2, epoch).await?;
        }
        Commands::Rpc {
            action: commands::rpc_actions::Command::List { .. },
        } => {
            unreachable!("catalog listing exits before daemon connect")
        }
        Commands::MachineFile { machine, action } => {
            commands::host::transfer(&mut client, machine, action).await?
        }
        Commands::MachineForward(options) => {
            commands::forward::execute(&mut client, options).await?
        }
        Commands::MachineCommand(options) => {
            commands::machine_command::execute(&mut client, options).await?
        }
        Commands::Job { action } => commands::job::execute(&mut client, action).await?,
        Commands::Ping => match client.request(ClientMessage::Ping).await? {
            ResponsePayload::Pong(daedalus_proto::PongInfo {
                version,
                vt_backend,
                isolation_mode,
                ..
            }) => {
                println!("daedalusd v{version} (vt={vt_backend}, isolation={isolation_mode})");
            }
            other => return Err(unexpected_response(other)),
        },
        Commands::Workspace { action } => commands::workspace::execute(&mut client, action).await?,
        Commands::Widget { action } => action.run(&mut client).await?,
        Commands::Agent(agent) => agent.run(&mut client, caller).await?,
        Commands::Worktree { action } => commands::worktree::execute(&mut client, action).await?,
        Commands::Status { action } => commands::status::execute(&mut client, action).await?,
        Commands::Notification { action } => {
            commands::pane::notification(&mut client, action).await?
        }
        Commands::Feedback { action } => commands::pane::feedback(&mut client, action).await?,
        Commands::Pane { action } => commands::pane::execute(&mut client, action).await?,
        Commands::Action { action } => commands::action::execute(&mut client, action).await?,
        Commands::AgentState { action } => {
            commands::status::set_agent_state(&mut client, action).await?
        }
        Commands::Detector { action } => action.run(&mut client).await?,
        Commands::FailureTrace { pane_id, json } => {
            commands::diagnostics::failure_trace(&mut client, pane_id, json).await?
        }
        Commands::Events { pane, json } => {
            commands::diagnostics::events(&mut client, pane, json).await?
        }
        Commands::Skill
        | Commands::Completions { .. }
        | Commands::Screenshot(_)
        | Commands::Rpc {
            action: commands::rpc_actions::Command::Openrpc,
        } => unreachable!("local commands exit before daemon connect"),
        Commands::Rpc {
            action: commands::rpc_actions::Command::Stdio,
        } => commands::stdio::run(&mut client).await?,
        Commands::Server { .. } | Commands::Host { .. } => {
            unreachable!("host commands exit before daemon connect")
        }
        Commands::Service { .. } => unreachable!("service commands exit before daemon connect"),
    }

    Ok(())
}

/// Helpers for tests that check a clap mirror of a protocol enum covers every variant.
#[cfg(test)]
mod enum_names {
    use clap::ValueEnum;
    use std::collections::BTreeSet;

    /// The value names the CLI accepts for `T`, hidden ones included.
    pub(crate) fn cli<T: ValueEnum>() -> BTreeSet<String> {
        T::value_variants()
            .iter()
            .filter_map(|variant| variant.to_possible_value())
            .map(|value| value.get_name().to_string())
            .collect()
    }

    /// The serde wire names of already-serialized protocol values.
    pub(crate) fn wire(values: impl IntoIterator<Item = serde_json::Value>) -> BTreeSet<String> {
        values
            .into_iter()
            .map(|value| value.as_str().expect("unit variant").to_string())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::service::{render_launchd_plist, resolve_daedalusd_binary};
    use std::path::Path;

    #[cfg(unix)]
    #[test]
    fn attachment_recovery_keeps_named_server_and_owner() {
        let host = daedalus_proto::hosts::SavedHost {
            id: Uuid::new_v4(),
            name: "Lab".into(),
            endpoint: "ssh://worker".into(),
            enabled: true,
            token_env: Some("DAEDALUS_HOST_TOKEN_LAB".into()),
        };
        let profile = Path::new("/tmp/a b's profile.toml");
        let socket = Path::new(&host.endpoint);
        let target = |name, owner| client::Destination::new(Some(&host), socket, Some(name), owner);
        let original = target("blue", true);
        let pane = Uuid::new_v4();
        let epoch = Uuid::new_v4();
        let flags = reconnect_args(profile, Some(host.id), socket, Some("blue"), true).unwrap();
        let pin = format!("v1.{}.{epoch}.{pane}.{}", host.id, original.digest());
        let line = format!(
            "daedalus-ctl {flags} --resume-attachment {pin} pane attach {pane} --read-only"
        );
        let cli = Cli::try_parse_from(shell_words::split(&line).unwrap()).unwrap();
        assert_eq!(cli.config.as_deref(), Some(profile));
        assert_eq!(cli.host_id, Some(host.id));
        assert_eq!(cli.server.as_deref(), Some("blue"));
        assert!(cli.owner);
        let verify =
            |selected| verify_destination(&cli.command, cli.resume_attachment.as_deref(), selected);
        assert_eq!(verify(original).unwrap(), Some(epoch));
        assert!(verify(target("green", true)).is_err());
        assert!(verify(target("blue", false)).is_err());
    }

    #[test]
    fn close_linked_group_disallows_cleanup() {
        let id = Uuid::new_v4().to_string();
        let parse = |flags: &[&str]| {
            Cli::try_parse_from(
                ["daedalus-ctl", "workspace", "close", &id]
                    .into_iter()
                    .chain(flags.iter().copied()),
            )
        };
        assert!(parse(&["--group"]).is_ok());
        assert!(parse(&["--group", "--preview"]).is_ok());
        assert!(parse(&["--preview"]).is_err());
        for cleanup in ["--compose-down", "--remove-worktree", "--force"] {
            assert!(parse(&["--group", cleanup]).is_err());
        }
    }

    #[test]
    fn level_arg_covers_every_status_level() {
        let ids = StatusLevel::ALL.iter().map(|level| level.id().to_string());
        assert_eq!(enum_names::cli::<LevelArg>(), ids.collect());
        assert_eq!(
            enum_names::cli::<LevelArg>(),
            enum_names::wire(StatusLevel::ALL.map(|level| serde_json::to_value(level).unwrap()))
        );
    }

    #[test]
    fn role_arg_covers_every_pane_role() {
        assert_eq!(
            enum_names::cli::<RoleArg>(),
            enum_names::wire(PaneRole::ALL.map(|role| serde_json::to_value(role).unwrap()))
        );
    }

    #[test]
    fn guarded_input_keys_require_an_expected_state() {
        let id = Uuid::nil().to_string();
        let parse = |args: &[&str]| {
            Cli::try_parse_from(
                ["daedalus-ctl", "pane", "send", &id, "prompt"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
        };
        assert!(parse(&["--expect", "idle", "--key", "left", "--key", "enter"]).is_ok());
        assert!(parse(&["--key", "left"]).is_err());
        assert!(parse(&["--expect", "idle", "--newline"]).is_err());
        assert!(parse(&["--expect", "idle", "--key", "unknown"]).is_err());
        assert!(parse(&["--newline"]).is_ok());
    }

    #[test]
    fn agent_state_hint_lists_the_cli_names() {
        assert_eq!(
            parse_agent_state("bogus").unwrap_err(),
            "invalid agent state 'bogus'; expected one of: idle, thinking, waiting, approval, waiting_for_approval, error"
        );
    }

    #[test]
    fn agent_bridge_accepts_dispatch_flags() {
        Cli::try_parse_from([
            "daedalus-ctl",
            "agent",
            "dispatch",
            "lead",
            "reviewer",
            "Review the patch",
            "--done-when",
            "Review findings are posted",
            "--artifact",
            "abc123",
            "--artifact",
            "Cargo.toml",
            "--dir",
            ".",
        ])
        .expect("parse agent dispatch");
    }

    #[test]
    fn worktree_exact_target_cli_rejects_base_for_existing_branch() {
        assert!(
            Cli::try_parse_from([
                "daedalus-ctl",
                "worktree",
                "create",
                "topic",
                "--existing",
                "--base",
                "HEAD"
            ])
            .is_err()
        );
        let path = r"C:\projects\my checkout";
        let cli = Cli::try_parse_from([
            "daedalus-ctl",
            "worktree",
            "create",
            "topic",
            "--existing",
            "--path",
            path,
        ])
        .unwrap();
        assert!(
            matches!(cli.command, Commands::Worktree { action: WorktreeAction::Create {existing: true, path: Some(value), ..} } if value == std::path::Path::new(path))
        );
    }

    #[test]
    fn parses_phase3_cli_subcommands_and_flags() {
        let wt_list = Cli::try_parse_from(["daedalus-ctl", "worktree", "list", "--dir", "/repo"])
            .expect("parse worktree list");
        assert!(matches!(
            wt_list.command,
            Commands::Worktree {
                action: WorktreeAction::List { dir: Some(_) }
            }
        ));

        let wt_create = Cli::try_parse_from([
            "daedalus-ctl",
            "worktree",
            "create",
            "feat/auth",
            "--dir",
            "/repo",
            "--existing",
            "--env",
            "FOO=bar",
        ])
        .expect("parse worktree create");
        match wt_create.command {
            Commands::Worktree {
                action:
                    WorktreeAction::Create {
                        branch,
                        dir,
                        existing,
                        env,
                        ..
                    },
            } => {
                assert_eq!(branch, "feat/auth");
                assert_eq!(dir, Some(PathBuf::from("/repo")));
                assert!(existing);
                assert_eq!(env, vec!["FOO=bar"]);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let id = Uuid::new_v4();
        let id_str = id.to_string();
        let ws_close = Cli::try_parse_from([
            "daedalus-ctl",
            "workspace",
            "close",
            &id_str,
            "--compose-down",
        ])
        .expect("parse workspace close --compose-down");
        assert!(matches!(
            ws_close.command,
            Commands::Workspace {
                action: WorkspaceAction::Close {
                    compose_down: true,
                    ..
                }
            }
        ));

        let recent = Cli::try_parse_from(["daedalus-ctl", "workspace", "recent"])
            .expect("parse workspace recent");
        assert!(matches!(
            recent.command,
            Commands::Workspace {
                action: WorkspaceAction::Recent
            }
        ));

        let status = Cli::try_parse_from([
            "daedalus-ctl",
            "status",
            "publish",
            "--source",
            "phrourion",
            "--label",
            "2 dirty",
            "--level",
            "warn",
            "--dir",
            "/repo",
            "--detail",
            "2 modified",
        ])
        .expect("parse status publish");
        match status.command {
            Commands::Status {
                action:
                    StatusAction::Publish {
                        preset,
                        source,
                        label,
                        level,
                        workspace,
                        dir,
                        detail,
                        ..
                    },
            } => {
                assert!(preset.is_none());
                assert_eq!(source.as_deref(), Some("phrourion"));
                assert_eq!(label, "2 dirty");
                assert_eq!(StatusLevel::from(level), StatusLevel::Warn);
                assert!(workspace.is_none());
                assert_eq!(dir, Some(PathBuf::from("/repo")));
                assert_eq!(detail.as_deref(), Some("2 modified"));
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let conflict = Cli::try_parse_from([
            "daedalus-ctl",
            "status",
            "publish",
            "--source",
            "phrourion",
            "--label",
            "ok",
            "--workspace",
            &id_str,
            "--dir",
            "/repo",
        ]);
        assert!(conflict.is_err());
    }

    #[test]
    fn force_close_requires_worktree_removal() {
        let id_str = Uuid::new_v4().to_string();
        let invalid =
            Cli::try_parse_from(["daedalus-ctl", "workspace", "close", &id_str, "--force"])
                .unwrap_err();
        assert_eq!(
            invalid.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn parses_v0_0_3_cli_subcommands_and_presets() {
        let id = Uuid::new_v4();
        let id_str = id.to_string();
        let ws_close = Cli::try_parse_from([
            "daedalus-ctl",
            "workspace",
            "close",
            &id_str,
            "--compose-down",
            "--remove-worktree",
            "--force",
        ])
        .expect("parse workspace close with worktree flags");
        assert!(matches!(
            ws_close.command,
            Commands::Workspace {
                action: WorkspaceAction::Close {
                    id: parsed_id,
                    group: false,
                    preview: false,
                    compose_down: true,
                    remove_worktree: true,
                    force: true,
                }
            } if parsed_id == id
        ));

        for (raw, expected) in [
            ("idle", AgentState::Idle),
            ("thinking", AgentState::Thinking),
            ("waiting", AgentState::WaitingForApproval),
            ("approval", AgentState::WaitingForApproval),
            ("waiting_for_approval", AgentState::WaitingForApproval),
            ("error", AgentState::Error),
        ] {
            let parsed =
                Cli::try_parse_from(["daedalus-ctl", "agent-state", "set", raw, "--pane", &id_str])
                    .unwrap_or_else(|e| panic!("parse agent-state set {raw}: {e}"));
            match parsed.command {
                Commands::AgentState {
                    action:
                        AgentStateAction::Set {
                            state,
                            pane,
                            workspace,
                            dir,
                        },
                } => {
                    assert_eq!(state, expected);
                    assert_eq!(pane, Some(id));
                    assert!(workspace.is_none());
                    assert!(dir.is_none());
                }
                other => panic!("unexpected command: {other:?}"),
            }
        }

        assert!(
            Cli::try_parse_from(["daedalus-ctl", "agent-state", "set", "bogus"]).is_err(),
            "invalid agent state should fail CLI parsing"
        );
        assert!(
            Cli::try_parse_from([
                "daedalus-ctl",
                "agent-state",
                "set",
                "idle",
                "--pane",
                &id_str,
                "--workspace",
                &id_str,
            ])
            .is_err(),
            "--pane and --workspace should conflict"
        );

        let ft_json = Cli::try_parse_from(["daedalus-ctl", "failure-trace", &id_str, "--json"])
            .expect("parse failure-trace --json");
        assert!(matches!(
            ft_json.command,
            Commands::FailureTrace {
                pane_id,
                json: true
            } if pane_id == id
        ));

        let ft_plain = Cli::try_parse_from(["daedalus-ctl", "failure-trace", &id_str])
            .expect("parse failure-trace without --json");
        assert!(matches!(
            ft_plain.command,
            Commands::FailureTrace {
                pane_id,
                json: false
            } if pane_id == id
        ));

        let pub_preset = Cli::try_parse_from([
            "daedalus-ctl",
            "status",
            "publish",
            "--preset",
            "cassandra",
            "--label",
            "retrying",
        ])
        .expect("parse status publish --preset");
        match pub_preset.command {
            Commands::Status {
                action: StatusAction::Publish { preset, source, .. },
            } => {
                assert_eq!(preset, Some(StatusPreset::Cassandra));
                assert!(source.is_none());
                assert_eq!(
                    resolve_status_source(preset, source).expect("preset resolves source"),
                    "cassandra"
                );
            }
            other => panic!("unexpected command: {other:?}"),
        }

        assert!(
            Cli::try_parse_from(["daedalus-ctl", "status", "publish", "--label", "missing"])
                .is_err(),
            "status publish without --source or --preset should fail"
        );

        let clear_pos = Cli::try_parse_from([
            "daedalus-ctl",
            "status",
            "clear",
            "phrourion",
            "--dir",
            "/repo",
        ])
        .expect("parse status clear positional");
        match clear_pos.command {
            Commands::Status {
                action:
                    StatusAction::Clear {
                        source,
                        preset,
                        workspace,
                        dir,
                        ..
                    },
            } => {
                assert_eq!(
                    resolve_status_source(preset, source).expect("positional source"),
                    "phrourion"
                );
                assert!(workspace.is_none());
                assert_eq!(dir, Some(PathBuf::from("/repo")));
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let clear_preset = Cli::try_parse_from([
            "daedalus-ctl",
            "status",
            "clear",
            "--preset",
            "phrourion",
            "--workspace",
            &id_str,
        ])
        .expect("parse status clear --preset");
        match clear_preset.command {
            Commands::Status {
                action:
                    StatusAction::Clear {
                        source,
                        preset,
                        workspace,
                        dir,
                        ..
                    },
            } => {
                assert_eq!(
                    resolve_status_source(preset, source).expect("preset resolves clear source"),
                    "phrourion"
                );
                assert_eq!(workspace, Some(id));
                assert!(dir.is_none());
            }
            other => panic!("unexpected command: {other:?}"),
        }

        assert!(
            Cli::try_parse_from(["daedalus-ctl", "status", "clear"]).is_err(),
            "status clear without source or --preset should fail"
        );

        assert!(resolve_status_source(None, None).is_err());
        assert!(resolve_status_source(None, Some("   ".to_string())).is_err());
        assert_eq!(
            resolve_status_source(Some(StatusPreset::Phrourion), Some("custom".to_string()))
                .unwrap(),
            "custom"
        );
    }

    #[test]
    fn parses_service_print_launchd_cli_flags() {
        let default_cmd = Cli::try_parse_from(["daedalus-ctl", "service", "print-launchd"])
            .expect("parse service print-launchd");
        assert_eq!(
            default_cmd.socket,
            std::env::var_os("DAEDALUS_SOCKET").map(PathBuf::from)
        );
        assert!(matches!(
            default_cmd.command,
            Commands::Service {
                action: ServiceAction::PrintLaunchd {
                    binary: None,
                    label: None
                }
            }
        ));

        let custom_cmd = Cli::try_parse_from([
            "daedalus-ctl",
            "service",
            "print-launchd",
            "--socket",
            "/tmp/custom.sock",
            "--binary",
            "/opt/homebrew/bin/daedalusd",
            "--label",
            "com.example.daedalus",
        ])
        .expect("parse service print-launchd with flags");
        assert_eq!(custom_cmd.socket, Some(PathBuf::from("/tmp/custom.sock")));
        match custom_cmd.command {
            Commands::Service {
                action: ServiceAction::PrintLaunchd { binary, label },
            } => {
                assert_eq!(binary, Some(PathBuf::from("/opt/homebrew/bin/daedalusd")));
                assert_eq!(label.as_deref(), Some("com.example.daedalus"));
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn resolve_daedalusd_binary_prefers_explicit_then_sibling_then_default() {
        let dir = tempfile::tempdir().unwrap();
        let ctl_exe = dir.path().join("daedalus-ctl");
        let sibling_daemon = dir.path().join("daedalusd");

        assert_eq!(
            resolve_daedalusd_binary(None, Some(&ctl_exe)),
            PathBuf::from(DEFAULT_DAEDALUSD_BIN)
        );

        std::fs::write(&sibling_daemon, b"").unwrap();
        assert_eq!(
            resolve_daedalusd_binary(None, Some(&ctl_exe)),
            sibling_daemon
        );

        let explicit = PathBuf::from("/custom/bin/daedalusd");
        assert_eq!(
            resolve_daedalusd_binary(Some(explicit.clone()), Some(&ctl_exe)),
            explicit
        );
    }

    #[test]
    fn render_launchd_plist_outputs_valid_structure_and_escapes_xml() {
        let plist = render_launchd_plist(
            DEFAULT_LAUNCHD_LABEL,
            Path::new("/opt/homebrew/bin/daedalusd"),
            Path::new("/tmp/daedalus-501/daedalusd.sock"),
            Path::new("/Users/tim/Library/Logs"),
        );

        assert!(plist.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(plist.contains("<plist version=\"1.0\">"));
        assert!(plist.contains("<key>Label</key>\n  <string>dev.aranea.daedalusd</string>"));
        assert!(plist.contains("<string>/opt/homebrew/bin/daedalusd</string>"));
        assert!(plist.contains("<string>--socket</string>"));
        assert!(plist.contains("<string>/tmp/daedalus-501/daedalusd.sock</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
        assert!(plist.contains("<key>KeepAlive</key>\n  <true/>"));
        assert!(
            plist.contains(
                "<key>StandardOutPath</key>\n  <string>/Users/tim/Library/Logs/daedalusd.out.log</string>"
            )
        );
        assert!(
            plist.contains(
                "<key>StandardErrorPath</key>\n  <string>/Users/tim/Library/Logs/daedalusd.err.log</string>"
            )
        );
        assert!(plist.trim_end().ends_with("</plist>"));

        let escaped = render_launchd_plist(
            "dev.test&<\"'>",
            Path::new("/tmp/bin&<\"'>/daedalusd"),
            Path::new("/tmp/sock&<\"'>.sock"),
            Path::new("/tmp/log&<\"'>"),
        );
        assert!(escaped.contains("<string>dev.test&amp;&lt;&quot;&apos;&gt;</string>"));
        assert!(escaped.contains("<string>/tmp/bin&amp;&lt;&quot;&apos;&gt;/daedalusd</string>"));
        assert!(escaped.contains("<string>/tmp/sock&amp;&lt;&quot;&apos;&gt;.sock</string>"));
        assert!(
            escaped
                .contains("<string>/tmp/log&amp;&lt;&quot;&apos;&gt;/daedalusd.out.log</string>")
        );
        assert!(
            escaped
                .contains("<string>/tmp/log&amp;&lt;&quot;&apos;&gt;/daedalusd.err.log</string>")
        );
    }

    #[test]
    fn formats_recent_project_line_in_utc() {
        let project = daedalus_proto::RecentProject {
            name: "demo".into(),
            root_dir: PathBuf::from("/work/demo"),
            last_used: 0,
            has_setup: false,
        };
        assert_eq!(
            format_recent_project(&project),
            "demo\t/work/demo\t1970-01-01 00:00"
        );
        assert_eq!(format_utc_minute(951_782_400 + 3_661), "2000-02-29 01:01");
    }

    #[test]
    fn parses_v0_0_6_auth_token_and_action_subcommands() {
        let id = Uuid::new_v4();
        let id_str = id.to_string();

        let ping = Cli::try_parse_from([
            "daedalus-ctl",
            "--auth-token",
            "secret-token",
            "--socket",
            "ssh://devbox:2222/tmp/daedalusd.sock",
            "ping",
        ])
        .expect("parse global --auth-token and --socket");
        assert_eq!(ping.auth_token.as_deref(), Some("secret-token"));
        assert_eq!(
            ping.socket,
            Some(PathBuf::from("ssh://devbox:2222/tmp/daedalusd.sock"))
        );
        assert!(matches!(ping.command, Commands::Ping));

        let list_json = Cli::try_parse_from([
            "daedalus-ctl",
            "action",
            "list",
            "--workspace",
            &id_str,
            "--json",
            "--auth-token",
            "trailing-global-token",
        ])
        .expect("parse action list --workspace --json");
        assert_eq!(
            list_json.auth_token.as_deref(),
            Some("trailing-global-token")
        );
        assert!(matches!(
            list_json.command,
            Commands::Action {
                action: CustomActionCommand::List {
                    workspace: Some(parsed_id),
                    dir: None,
                    json: true,
                }
            } if parsed_id == id
        ));

        let run_dir = Cli::try_parse_from([
            "daedalus-ctl",
            "action",
            "run",
            "test-all",
            "--dir",
            "/repo",
        ])
        .expect("parse action run --dir");
        match run_dir.command {
            Commands::Action {
                action:
                    CustomActionCommand::Run {
                        action_id,
                        workspace,
                        dir,
                    },
            } => {
                assert_eq!(action_id, "test-all");
                assert!(workspace.is_none());
                assert_eq!(dir, Some(PathBuf::from("/repo")));
            }
            other => panic!("unexpected command: {other:?}"),
        }

        assert!(
            Cli::try_parse_from([
                "daedalus-ctl",
                "action",
                "list",
                "--workspace",
                &id_str,
                "--dir",
                "/repo",
            ])
            .is_err(),
            "--workspace and --dir should conflict on action list"
        );
        assert!(
            Cli::try_parse_from([
                "daedalus-ctl",
                "action",
                "run",
                "test-all",
                "--workspace",
                &id_str,
                "--dir",
                "/repo",
            ])
            .is_err(),
            "--workspace and --dir should conflict on action run"
        );
    }
}

#[cfg(not(windows))]
#[test]
fn embedded_agent_examples_parse() {
    let mut count = 0;
    for block in include_str!("agent-guide.md").split("```sh\n").skip(1) {
        for line in block.split_once("```").unwrap().0.lines() {
            let mut args: Vec<std::ffi::OsString> = shell_words::split(line)
                .unwrap()
                .into_iter()
                .map(Into::into)
                .collect();
            if args[0] == "dae" {
                args = commands::agent_bus::dae_args(args);
            }
            Cli::try_parse_from(args).unwrap_or_else(|err| panic!("{line}: {err}"));
            count += 1;
        }
    }
    assert!(count >= 7);
}
