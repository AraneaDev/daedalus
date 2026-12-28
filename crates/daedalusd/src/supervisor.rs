#[cfg(unix)]
use crate::process::command::run_command_until;
#[cfg(any(target_os = "linux", windows))]
use crate::process::command::run_command_with_timeout;
#[cfg(target_os = "linux")]
use crate::process::inventory::pgid_has_non_zombie_proc;
pub use crate::process::inventory::{
    collect_descendant_pids, descendants_from_ppid_edges, parse_ps_ppid_table,
};
use crate::shell_integration::ShellLaunchSpec;
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
#[cfg(unix)]
use nix::errno::Errno;
#[cfg(unix)]
use nix::sys::signal::{Signal, killpg};
#[cfg(unix)]
use nix::unistd::Pid;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
#[cfg(unix)]
use std::process::Command;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

#[cfg(unix)]
const PANE_TEARDOWN_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(unix)]
const SYSTEMD_CALL_TIMEOUT: Duration = Duration::from_millis(200);

/// Bounded by the number of PTY actors one supervisor will retain.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct LiveCapabilities {
    pub protocol: u32,
    pub max_sessions: usize,
    pub batch_size: usize,
}

impl LiveCapabilities {
    pub fn probe() -> Self {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let available = std::os::unix::net::UnixStream::pair().is_ok();
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let available = cfg!(windows);
        if available {
            return Self {
                protocol: 3,
                max_sessions: 64,
                batch_size: 16,
            };
        }
        Self {
            protocol: 0,
            max_sessions: 0,
            batch_size: 0,
        }
    }

    pub fn negotiate(self, peer: Self, sessions: usize) -> std::io::Result<usize> {
        let batch = self.batch_size.min(peer.batch_size);
        if self.protocol == 0
            || self.protocol != peer.protocol
            || batch == 0
            || !(1..=self.max_sessions.min(peer.max_sessions)).contains(&sessions)
        {
            return Err(std::io::Error::other(
                "Live handoff incompatible or over capacity. Explicit restart required.",
            ));
        }
        Ok(batch)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationMode {
    SystemdScope,
    PgidFallback,
    WindowsProcessTree,
}

impl IsolationMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SystemdScope => "systemd-scope",
            Self::PgidFallback => "pgid-fallback",
            Self::WindowsProcessTree => "windows-process-tree",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Supervisor {
    mode: IsolationMode,
    /// Signs the workspace-scoped token each agent pane receives.
    agent_key: Option<crate::agent_token::AgentKey>,
}

pub struct ProcessHandle {
    child: Box<dyn Child + Send + Sync>,
    pid: Option<u32>,
    #[cfg_attr(not(unix), allow(dead_code))]
    systemd_unit: Option<String>,
    torn_down: bool,
    #[cfg(windows)]
    tree_stopped: bool,
}

pub struct SpawnedPty {
    #[cfg(windows)]
    pub(crate) integrated_pwsh: bool,
    pub direct: bool,
    pub launch_preset: Option<String>,
    pub master: Box<dyn MasterPty + Send>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub handle: ProcessHandle,
}

#[cfg(target_os = "linux")]
pub fn detect_isolation_mode() -> IsolationMode {
    let mut cmd = Command::new("systemd-run");
    cmd.args(["--user", "--scope", "--quiet", "--", "true"]);
    if run_command_with_timeout(&mut cmd, Duration::from_secs(2)) {
        IsolationMode::SystemdScope
    } else {
        tracing::warn!(
            "systemd user session unavailable or timed out; falling back to setsid + process-group (killpg) isolation"
        );
        IsolationMode::PgidFallback
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
pub fn detect_isolation_mode() -> IsolationMode {
    IsolationMode::PgidFallback
}

#[cfg(windows)]
pub fn detect_isolation_mode() -> IsolationMode {
    IsolationMode::WindowsProcessTree
}

impl Supervisor {
    pub fn detect() -> Self {
        Self::with_mode(detect_isolation_mode())
    }

    pub fn with_mode(mode: IsolationMode) -> Self {
        Self {
            mode,
            agent_key: None,
        }
    }

    /// The token an agent pane in `workspace_id` receives; other roles get none.
    fn agent_token(&self, workspace_id: WorkspaceId, role: PaneRole) -> Option<String> {
        self.agent_key
            .as_ref()
            .filter(|_| role == PaneRole::Agent)
            .map(|key| key.token(workspace_id))
    }

    /// Gives agent panes a token scoped to agent and plan actions in their own workspace.
    pub fn with_agent_key(mut self, agent_key: Option<crate::agent_token::AgentKey>) -> Self {
        self.agent_key = agent_key;
        self
    }

    pub fn isolation_mode(&self) -> IsolationMode {
        self.mode
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_pty(
        &self,
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        role: PaneRole,
        cwd: &Path,
        cols: u16,
        rows: u16,
        launch: &ShellLaunchSpec,
        env: &HashMap<String, String>,
    ) -> Result<SpawnedPty, String> {
        self.spawn_pty_with_writer(
            workspace_id,
            pane_id,
            role,
            cwd,
            cols,
            rows,
            launch,
            env,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn_pty_with_writer(
        &self,
        workspace_id: WorkspaceId,
        pane_id: PaneId,
        role: PaneRole,
        cwd: &Path,
        cols: u16,
        rows: u16,
        launch: &ShellLaunchSpec,
        env: &HashMap<String, String>,
        job: bool,
    ) -> Result<SpawnedPty, String> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.max(1),
                cols: cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("openpty failed: {e}"))?;

        let agent_token = self.agent_token(workspace_id, role);
        let (cmd, systemd_unit) = build_command(
            self.mode,
            CommandIdentity {
                workspace_id,
                pane_id,
                role,
                agent_token: agent_token.as_deref(),
            },
            cwd,
            launch,
            env,
        )?;

        // The Unix interactive writer submits newline and EOF on drop. A
        // job must never receive input (or its echo) just because it stops.
        #[cfg(unix)]
        let job_writer = job
            .then(|| clone_master(pair.master.as_ref()))
            .transpose()
            .map_err(|error| format!("clone job writer failed: {error}"))?;
        #[cfg(windows)]
        let job_writer = {
            let _ = job;
            None::<std::fs::File>
        };
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("spawn_command failed: {e}"))?;
        let pid = child.process_id();

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("clone master reader failed: {e}"))?;
        let writer: Box<dyn Write + Send> = match job_writer {
            Some(file) => Box::new(file),
            None => pair
                .master
                .take_writer()
                .map_err(|e| format!("take master writer failed: {e}"))?,
        };

        let launch_preset = launch_preset(role, launch);
        Ok(SpawnedPty {
            #[cfg(windows)]
            integrated_pwsh: !launch.direct
                && !job
                && role == PaneRole::Agent
                && Path::new(&launch.program)
                    .file_stem()
                    .is_some_and(|s| s.eq_ignore_ascii_case("pwsh")),
            direct: launch.direct,
            launch_preset,
            master: pair.master,
            reader,
            writer,
            handle: ProcessHandle {
                child,
                pid,
                systemd_unit,
                torn_down: false,
                #[cfg(windows)]
                tree_stopped: false,
            },
        })
    }
}

#[cfg(unix)]
pub(crate) fn clone_master(master: &dyn MasterPty) -> std::io::Result<std::fs::File> {
    use std::os::fd::BorrowedFd;
    let fd = master
        .as_raw_fd()
        .ok_or_else(|| std::io::Error::other("Missing PTY descriptor"))?;
    // SAFETY: the master stays borrowed until its descriptor is duplicated.
    let fd = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?;
    Ok(fd.into())
}

/// Who a pane is, as its environment tells it.
#[derive(Clone, Copy)]
struct CommandIdentity<'a> {
    workspace_id: WorkspaceId,
    pane_id: PaneId,
    role: PaneRole,
    /// The workspace-scoped token of an agent pane.
    agent_token: Option<&'a str>,
}

/// Builds the pane command and optional systemd unit for the isolation mode.
fn build_command(
    mode: IsolationMode,
    identity: CommandIdentity<'_>,
    cwd: &Path,
    launch: &ShellLaunchSpec,
    env: &HashMap<String, String>,
) -> Result<(CommandBuilder, Option<String>), String> {
    let CommandIdentity {
        workspace_id,
        pane_id,
        ..
    } = identity;
    let (mut cmd, systemd_unit) = match mode {
        IsolationMode::SystemdScope => {
            let unit = format!("daedalus-{}-{}", workspace_id.short(), pane_id.short());
            let mut cb = CommandBuilder::new("systemd-run");
            cb.args([
                "--user",
                "--scope",
                "--quiet",
                &format!("--unit={unit}"),
                &format!("--working-directory={}", cwd.display()),
                "--",
            ]);
            #[cfg(target_os = "linux")]
            {
                let search_path = launch
                    .extra_env
                    .get("PATH")
                    .or_else(|| env.get("PATH"))
                    .map(std::ffi::OsStr::new)
                    .or_else(|| cb.get_env("PATH"));
                cb.arg(resolve_scope_executable(&launch.program, cwd, search_path)?);
            }
            #[cfg(not(target_os = "linux"))]
            cb.arg(&launch.program);
            for arg in &launch.args {
                cb.arg(arg);
            }
            (cb, Some(format!("{unit}.scope")))
        }
        IsolationMode::PgidFallback | IsolationMode::WindowsProcessTree => {
            let mut cb = CommandBuilder::new(&launch.program);
            for arg in &launch.args {
                cb.arg(arg);
            }
            cb.cwd(cwd);
            (cb, None)
        }
    };

    configure_pane_env(&mut cmd, identity, env, &launch.extra_env);
    Ok((cmd, systemd_unit))
}

fn configure_pane_env(
    cmd: &mut CommandBuilder,
    identity: CommandIdentity<'_>,
    env: &HashMap<String, String>,
    extra_env: &HashMap<String, String>,
) {
    cmd.env("TERM", "xterm-256color");
    for (k, v) in env.iter().chain(extra_env) {
        cmd.env(k, v);
    }

    // CommandBuilder inherits the parent environment. Reserve pane identity and
    // credentials after both overlays, including case variants on Windows.
    cmd.env("DAEDALUS_WORKSPACE_ID", identity.workspace_id.to_string());
    cmd.env("DAEDALUS_PANE_ID", identity.pane_id.to_string());
    #[cfg(windows)]
    cmd.env("DAEDALUS_HOST_PID", std::process::id().to_string());
    cmd.env("DAEDALUS_PANE_ROLE", identity.role.to_string());
    if let (PaneRole::Agent, Some(token)) = (identity.role, identity.agent_token) {
        cmd.env("DAEDALUS_AUTH_TOKEN", token);
    } else {
        cmd.env_remove("DAEDALUS_AUTH_TOKEN");
    }
}

/// Names the launch preset a pane started with, for agents and direct Cargo runners.
fn launch_preset(role: PaneRole, launch: &ShellLaunchSpec) -> Option<String> {
    match role {
        PaneRole::Agent => daedalus_proto::agent_launch_preset(&launch.program)
            .or((!launch.direct).then_some("shell")),
        PaneRole::Runner if launch.direct => {
            daedalus_proto::cargo_runner_launch_preset_for_args(&launch.program, &launch.args)
        }
        _ => None,
    }
    .map(str::to_owned)
}

// portable-pty starts systemd-run here, so resolve its child on the daemon
// before acknowledging the spawn. Relative PATH entries belong to the workspace.
#[cfg(target_os = "linux")]
fn resolve_scope_executable(
    program: &str,
    cwd: &Path,
    search_path: Option<&std::ffi::OsStr>,
) -> Result<std::path::PathBuf, String> {
    use nix::unistd::{AccessFlags, access};
    let cwd = std::path::absolute(cwd).map_err(|error| error.to_string())?;
    let executable = |path: &Path| path.is_file() && access(path, AccessFlags::X_OK).is_ok();
    if program.contains('/') {
        let path = cwd.join(program);
        if executable(&path) {
            return Ok(path);
        }
    } else if let Some(search_path) = search_path {
        for dir in std::env::split_paths(search_path) {
            let path = cwd.join(dir).join(program);
            if executable(&path) {
                return Ok(path);
            }
        }
    }
    Err(format!(
        "program '{program}' not found or not executable in {}",
        cwd.display()
    ))
}

impl ProcessHandle {
    pub fn root_pid(&self) -> Option<u32> {
        self.pid
    }

    fn try_status(&mut self) -> Option<portable_pty::ExitStatus> {
        #[cfg(windows)]
        if let Some(handle) = self.child.as_raw_handle() {
            use windows_sys::Win32::{
                Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject,
            };
            // GetExitCodeProcess also returns STILL_ACTIVE for a real exit 259.
            // SAFETY: the child owns the process handle throughout this nonblocking poll.
            if unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0 {
                return self.child.wait().ok();
            }
            return None;
        }
        self.child.try_wait().ok().flatten()
    }

    /// Preserve termination by signal separately from a numeric exit code.
    pub(crate) fn job_exit(&mut self) -> Option<Option<i32>> {
        self.try_status()
            .map(|status| status.signal().is_none().then(|| status.exit_code() as i32))
    }

    pub fn try_wait_exit(&mut self) -> Option<i32> {
        self.try_status().map(|status| status.exit_code() as i32)
    }

    #[cfg(test)]
    pub fn wait_exit(&mut self) -> Option<i32> {
        self.child.wait().ok().map(|s| s.exit_code() as i32)
    }

    pub(crate) fn is_stopped(&mut self) -> bool {
        if self.try_wait_exit().is_none() {
            return false;
        }
        #[cfg(unix)]
        {
            verify_stopped_process_group(self.pid, self.systemd_unit.as_deref())
        }
        #[cfg(windows)]
        {
            self.tree_stopped
        }
    }

    pub(crate) async fn verify_natural_stop(&mut self) -> bool {
        if self.try_wait_exit().is_none() {
            return false;
        }
        #[cfg(unix)]
        {
            let pid = self.pid;
            let unit = self.systemd_unit.clone();
            tokio::task::spawn_blocking(move || verify_stopped_process_group(pid, unit.as_deref()))
                .await
                .unwrap_or(false)
        }
        #[cfg(windows)]
        {
            // A naturally exited root gives taskkill no tree to verify.
            false
        }
    }

    #[cfg(unix)]
    pub fn teardown(&mut self) {
        self.teardown_with_systemctl(Path::new("systemctl"), PANE_TEARDOWN_TIMEOUT);
    }

    #[cfg(unix)]
    fn teardown_with_systemctl(&mut self, systemctl: &Path, timeout: Duration) {
        if self.torn_down {
            return;
        }
        self.torn_down = true;

        let deadline = Instant::now() + timeout;
        // Keep time for a final KILL, stop and reset even if the liveness probe stalls.
        let grace_deadline = if self.systemd_unit.is_some() {
            deadline - (SYSTEMD_CALL_TIMEOUT * 3).min(timeout / 2)
        } else {
            deadline
        };
        if self.try_wait_exit().is_some() && !self.has_live_processes(systemctl, grace_deadline) {
            self.release_unit(systemctl, deadline);
            return;
        }

        self.send_signal(Signal::SIGTERM, systemctl, grace_deadline);
        while Instant::now() < grace_deadline {
            if self.try_wait_exit().is_some() && !self.has_live_processes(systemctl, grace_deadline)
            {
                self.release_unit(systemctl, deadline);
                return;
            }
            std::thread::sleep(
                grace_deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50)),
            );
        }

        self.send_signal(Signal::SIGKILL, systemctl, deadline);
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.release_unit(systemctl, deadline);
    }

    #[cfg(windows)]
    pub fn teardown(&mut self) {
        if self.torn_down {
            return;
        }
        self.torn_down = true;

        if self.try_wait_exit().is_some() {
            return;
        }

        if let Some(pid) = self.pid {
            let mut cmd = crate::background_command("taskkill");
            cmd.args(["/F", "/T", "/PID", &pid.to_string()]);
            self.tree_stopped = run_command_with_timeout(&mut cmd, Duration::from_secs(3));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    #[cfg(unix)]
    fn has_live_processes(&self, systemctl: &Path, deadline: Instant) -> bool {
        has_live_pgid_processes(self.pid)
            || self.systemd_unit.as_deref().is_some_and(|unit| {
                // An unavailable status leaves the scope's liveness unknown.
                // Try the final signal before treating it as closed.
                run_systemctl_quiet(systemctl, &["is-active", "--quiet", unit], deadline)
                    .is_none_or(|status| status.success())
            })
    }

    #[cfg(unix)]
    fn send_signal(&self, sig: Signal, systemctl: &Path, deadline: Instant) {
        if let Some(pid) = self.pid {
            let _ = killpg(Pid::from_raw(pid as i32), sig);
        }
        let sig_name = match sig {
            Signal::SIGTERM => "SIGTERM",
            Signal::SIGKILL => "SIGKILL",
            _ => "SIGTERM",
        };
        if let Some(unit) = &self.systemd_unit {
            let _ = run_systemctl_quiet(systemctl, &["kill", "-s", sig_name, unit], deadline);
        }
    }

    /// Stop the scope before clearing a failed state. A scope whose process was
    /// killed while `systemd-run` was still registering it stays active without
    /// processes, and systemd never collects it on its own.
    #[cfg(unix)]
    fn release_unit(&self, systemctl: &Path, deadline: Instant) {
        if let Some(unit) = &self.systemd_unit {
            let _ = run_systemctl_quiet(systemctl, &["stop", unit], deadline);
            let _ = run_systemctl_quiet(systemctl, &["reset-failed", unit], deadline);
        }
    }
}

#[cfg(unix)]
fn verify_stopped_process_group(pid: Option<u32>, unit: Option<&str>) -> bool {
    if has_live_pgid_processes(pid) {
        return false;
    }
    match unit {
        None => pid.is_some(),
        Some(unit) => {
            let deadline = Instant::now() + SYSTEMD_CALL_TIMEOUT;
            run_systemctl_quiet(
                Path::new("systemctl"),
                &["is-active", "--quiet", unit],
                deadline,
            )
            .is_some_and(|status| matches!(status.code(), Some(3 | 4)))
        }
    }
}

#[cfg(unix)]
fn has_live_pgid_processes(pid: Option<u32>) -> bool {
    let Some(pid) = pid else {
        return false;
    };
    let pgid = pid as i32;
    match killpg(Pid::from_raw(pgid), None) {
        Err(Errno::ESRCH) => return false,
        Err(_) => return true,
        Ok(()) => {}
    }
    #[cfg(target_os = "linux")]
    {
        // PID 1 in a container may leave reparented zombies in the group.
        pgid_has_non_zombie_proc(pgid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

#[cfg(unix)]
fn run_systemctl_quiet(
    systemctl: &Path,
    args: &[&str],
    deadline: Instant,
) -> Option<std::process::ExitStatus> {
    let deadline = deadline.min(Instant::now() + SYSTEMD_CALL_TIMEOUT);
    run_command_until(Command::new(systemctl).arg("--user").args(args), deadline)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use crate::process::inventory::parse_proc_stat;
    #[cfg(unix)]
    use nix::sys::signal::kill;
    #[cfg(unix)]
    use std::io::BufRead;
    #[cfg(unix)]
    use tempfile::TempDir;

    #[test]
    fn handoff_incompatible_peer() {
        let local = LiveCapabilities::probe();
        let incompatible = LiveCapabilities {
            protocol: local.protocol + 1,
            ..local
        };
        assert!(local.negotiate(incompatible, 1).is_err());
        assert!(local.negotiate(local, 65).is_err());
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        assert_eq!(local.negotiate(local, 64).unwrap(), 16);
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        assert!(
            local
                .negotiate(local, 1)
                .unwrap_err()
                .to_string()
                .contains("Explicit restart")
        );
    }

    #[test]
    fn only_agent_panes_receive_a_token_for_their_own_workspace() {
        use crate::agent_token::AgentKey;

        let key = AgentKey::from_daemon_token(Some("daemon secret")).unwrap();
        let supervisor =
            Supervisor::with_mode(IsolationMode::PgidFallback).with_agent_key(Some(key.clone()));
        let workspace_id = WorkspaceId::new();
        let launch = ShellLaunchSpec {
            direct: true,
            program: "claude".into(),
            args: Vec::new(),
            extra_env: HashMap::new(),
        };
        let env_for = |role| {
            let token = supervisor.agent_token(workspace_id, role);
            let (command, _) = build_command(
                IsolationMode::PgidFallback,
                CommandIdentity {
                    workspace_id,
                    pane_id: PaneId::new(),
                    role,
                    agent_token: token.as_deref(),
                },
                Path::new("."),
                &launch,
                &HashMap::new(),
            )
            .unwrap();
            command
                .get_env("DAEDALUS_AUTH_TOKEN")
                .map(|value| value.to_string_lossy().into_owned())
        };
        let token = env_for(PaneRole::Agent).expect("an agent pane gets a token");
        assert_eq!(key.verify(&token), Some(workspace_id));
        assert!(!token.contains("daemon secret"));
        for role in [PaneRole::Service, PaneRole::Runner] {
            assert!(env_for(role).is_none(), "{role:?}");
        }
        assert_eq!(
            Supervisor::with_mode(IsolationMode::PgidFallback)
                .agent_token(workspace_id, PaneRole::Agent),
            None,
            "a daemon without a token has nothing to scope"
        );
    }

    #[test]
    fn pane_identity_and_token_override_inherited_and_launch_environment() {
        use std::ffi::OsStr;

        let workspace_id = WorkspaceId::new();
        let pane_id = PaneId::new();
        let token_key = if cfg!(windows) {
            "Daedalus_Auth_Token"
        } else {
            "DAEDALUS_AUTH_TOKEN"
        };
        let empty = HashMap::new();
        let caller = HashMap::from([
            (token_key.into(), "caller".into()),
            ("DAEDALUS_WORKSPACE_ID".into(), "other".into()),
            ("CUSTOM_ENV".into(), "caller".into()),
        ]);
        let launch = HashMap::from([
            (token_key.into(), "launch".into()),
            ("DAEDALUS_PANE_ID".into(), "other".into()),
            ("DAEDALUS_PANE_ROLE".into(), "other".into()),
            ("CUSTOM_ENV".into(), "launch".into()),
        ]);
        for (role, token, expected) in [
            (PaneRole::Service, None, None),
            (PaneRole::Runner, None, None),
            (PaneRole::Service, Some("scoped"), None),
            (PaneRole::Runner, Some("scoped"), None),
            (PaneRole::Agent, None, None),
            (PaneRole::Agent, Some("scoped"), Some("scoped")),
        ] {
            let identity = CommandIdentity {
                workspace_id,
                pane_id,
                role,
                agent_token: token,
            };
            for (env, extra) in [(&empty, &empty), (&caller, &empty), (&caller, &launch)] {
                let mut cmd = CommandBuilder::new("shell");
                cmd.env_clear();
                cmd.env(token_key, "parent");
                configure_pane_env(&mut cmd, identity, env, extra);
                assert_eq!(cmd.get_env("DAEDALUS_AUTH_TOKEN"), expected.map(OsStr::new));
                #[cfg(windows)]
                assert_eq!(cmd.get_env(token_key), expected.map(OsStr::new));
                for (key, value) in [
                    ("DAEDALUS_WORKSPACE_ID", workspace_id.to_string()),
                    ("DAEDALUS_PANE_ID", pane_id.to_string()),
                    ("DAEDALUS_PANE_ROLE", role.to_string()),
                ] {
                    assert_eq!(cmd.get_env(key), Some(OsStr::new(&value)));
                }
                assert_eq!(
                    cmd.get_env("CUSTOM_ENV"),
                    extra
                        .get("CUSTOM_ENV")
                        .or_else(|| env.get("CUSTOM_ENV"))
                        .map(OsStr::new)
                );
            }
        }
    }

    #[test]
    fn launch_preset_names_agents_shells_and_direct_cargo_runners() {
        let spec = |direct: bool, program: &str, args: &[&str]| ShellLaunchSpec {
            direct,
            program: program.to_owned(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            extra_env: HashMap::new(),
        };
        assert_eq!(
            launch_preset(PaneRole::Agent, &spec(true, "/usr/bin/claude", &[])).as_deref(),
            Some("claude")
        );
        assert_eq!(
            launch_preset(PaneRole::Agent, &spec(false, "/bin/bash", &[])).as_deref(),
            Some("shell")
        );
        assert_eq!(
            launch_preset(PaneRole::Agent, &spec(true, "/bin/bash", &[])),
            None
        );
        assert_eq!(
            launch_preset(
                PaneRole::Runner,
                &spec(true, "cargo", &["+nightly", "test"])
            )
            .as_deref(),
            daedalus_proto::cargo_launch_preset("cargo", Some("test"))
        );
        assert!(launch_preset(PaneRole::Runner, &spec(true, "cargo", &["test"])).is_some());
        assert_eq!(
            launch_preset(PaneRole::Runner, &spec(false, "cargo", &["test"])),
            None
        );
        assert_eq!(
            launch_preset(PaneRole::Service, &spec(true, "cargo", &["test"])),
            None
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn systemd_resolves_program_using_workspace_path_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let program = bin.join("workspace-agent");
        let path = std::ffi::OsStr::new("bin");
        assert!(resolve_scope_executable("workspace-agent", dir.path(), Some(path)).is_err());
        std::fs::write(&program, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(resolve_scope_executable("workspace-agent", dir.path(), Some(path)).is_err());
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            resolve_scope_executable("workspace-agent", dir.path(), Some(path)).unwrap(),
            program
        );
        assert_eq!(
            resolve_scope_executable("./bin/workspace-agent", dir.path(), None).unwrap(),
            program
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn scope_launcher_preserves_project_command_arguments_and_launch_environment() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let runner = dir.path().join("systemd-run");
        let marker = dir.path().join("args");
        std::fs::write(
            &runner,
            r#"#!/bin/sh
printf '%s\n' "$@" "$CUSTOM_ENV" "$DAEDALUS_PANE_ID" > "$MARKER"
exit 17
"#,
        )
        .unwrap();
        std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ws = WorkspaceId::new();
        let pane = PaneId::new();
        let mut spawned = Supervisor::with_mode(IsolationMode::SystemdScope)
            .spawn_pty(
                ws,
                pane,
                PaneRole::Agent,
                dir.path(),
                0,
                0,
                &ShellLaunchSpec {
                    direct: false,
                    program: "/bin/sh".into(),
                    args: vec!["argument with spaces".into()],
                    extra_env: HashMap::from([("CUSTOM_ENV".into(), "launch-specific".into())]),
                },
                &HashMap::from([
                    ("MARKER".into(), marker.to_str().unwrap().into()),
                    ("PATH".into(), dir.path().to_str().unwrap().into()),
                    ("CUSTOM_ENV".into(), "workspace".into()),
                ]),
            )
            .unwrap();
        assert_eq!(spawned.handle.wait_exit(), Some(17));
        let args = std::fs::read_to_string(marker).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "--user",
                "--scope",
                "--quiet",
                &format!("--unit=daedalus-{}-{}", ws.short(), pane.short()),
                &format!("--working-directory={}", dir.path().display()),
                "--",
                "/bin/sh",
                "argument with spaces",
                "launch-specific",
                &pane.to_string(),
            ]
        );
    }

    #[cfg(target_os = "linux")]
    fn is_process_alive(pid: i32) -> bool {
        if kill(Pid::from_raw(pid), None).is_err() {
            return false;
        }
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some((state, _)) = parse_proc_stat(&stat)
        {
            return !matches!(state, 'Z' | 'X');
        }
        true
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn is_process_alive(pid: i32) -> bool {
        kill(Pid::from_raw(pid), None).is_ok()
    }

    #[cfg(unix)]
    fn assert_orphan_killed(script: &str) {
        let dir = TempDir::new().unwrap();
        let supervisor = Supervisor::with_mode(IsolationMode::PgidFallback);
        let launch = ShellLaunchSpec {
            direct: false,
            program: "/bin/sh".to_string(),
            args: vec!["-c".to_string(), script.to_string()],
            extra_env: HashMap::new(),
        };

        let mut spawned = supervisor
            .spawn_pty(
                WorkspaceId::new(),
                PaneId::new(),
                PaneRole::Service,
                dir.path(),
                80,
                24,
                &launch,
                &HashMap::new(),
            )
            .unwrap();

        let mut reader = std::io::BufReader::new(spawned.reader);
        let mut line = String::new();
        let child_pid: i32 = loop {
            line.clear();
            let n = reader.read_line(&mut line).unwrap();
            assert!(n > 0, "PTY closed before emitting CHILD_PID");
            if let Some(rest) = line.trim().strip_prefix("CHILD_PID=") {
                break rest.trim().parse().unwrap();
            }
        };

        // Verify background sleep is alive
        assert!(is_process_alive(child_pid));

        drop(spawned.writer);
        drop(reader);
        drop(spawned.master);
        spawned.handle.teardown();

        // Background sleep must be dead (ESRCH or unreaped zombie in container PID ns)
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if !is_process_alive(child_pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("orphan child process {child_pid} survived teardown");
    }

    #[cfg(unix)]
    #[test]
    fn teardown_kills_background_orphan_descendants() {
        assert_orphan_killed("sleep 60 & echo CHILD_PID=$!; wait");
    }

    #[cfg(unix)]
    #[test]
    fn teardown_kills_sighup_immune_orphan_descendants() {
        assert_orphan_killed("(trap '' HUP; exec sleep 60) & echo CHILD_PID=$!; wait");
    }

    #[cfg(target_os = "linux")]
    const SLOW_SYSTEMCTL_SIGNAL: &str =
        "[ \"$2\" != kill ] || exec /bin/sleep 4\n[ \"$2\" != is-active ]\n";

    #[cfg(target_os = "linux")]
    fn teardown_against_fake_systemctl(script: &str, systemctl_script: &str) -> String {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new().unwrap();
        let systemctl = dir.path().join("systemctl");
        std::fs::write(
            &systemctl,
            format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"${{0%/*}}/trace\"\n{systemctl_script}"),
        )
        .unwrap();
        std::fs::set_permissions(&systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut pane = Supervisor::with_mode(IsolationMode::PgidFallback)
            .spawn_pty(
                WorkspaceId::new(),
                PaneId::new(),
                PaneRole::Service,
                dir.path(),
                80,
                24,
                &ShellLaunchSpec {
                    direct: true,
                    program: "/bin/sh".into(),
                    args: vec!["-c".into(), script.into()],
                    extra_env: HashMap::new(),
                },
                &HashMap::new(),
            )
            .unwrap();
        const UNIT: &str = "daedalus-test.scope";
        pane.handle.systemd_unit = Some(UNIT.into());
        let mut ready = String::new();
        std::io::BufReader::new(pane.reader)
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "ready");
        let pid = pane.handle.root_pid().unwrap() as i32;
        let start = Instant::now();
        pane.handle
            .teardown_with_systemctl(&systemctl, Duration::from_secs(1));
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "systemctl exceeded the shared teardown budget: {:?}",
            start.elapsed()
        );
        assert!(!is_process_alive(pid));
        std::fs::read_to_string(dir.path().join("trace")).unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn systemd_teardown_bounds_slow_helpers_on_normal_exit() {
        let trace = teardown_against_fake_systemctl(
            "echo ready; exec /bin/sleep 30",
            SLOW_SYSTEMCTL_SIGNAL,
        );
        assert!(trace.contains("--user kill -s SIGTERM"));
        assert!(trace.contains("--user is-active --quiet"));
        assert!(trace.contains("--user reset-failed"));
        assert!(!trace.contains("SIGKILL"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn systemd_teardown_reserves_time_to_escalate_a_term_resistant_pane() {
        let trace = teardown_against_fake_systemctl(
            "trap '' TERM; echo ready; exec /bin/sleep 30",
            SLOW_SYSTEMCTL_SIGNAL,
        );
        assert!(trace.contains("--user kill -s SIGTERM"));
        assert!(trace.contains("--user kill -s SIGKILL"));
        assert!(trace.contains("--user reset-failed"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn systemd_teardown_escalates_when_scope_status_is_unavailable() {
        let trace = teardown_against_fake_systemctl(
            "echo ready; exec /bin/sleep 30",
            "[ \"$2\" = kill ] || exec /bin/sleep 4\n",
        );
        assert!(trace.contains("--user kill -s SIGTERM"));
        assert!(trace.contains("--user is-active --quiet"));
        assert!(trace.contains("--user kill -s SIGKILL"));
        assert!(trace.contains("--user reset-failed"));
    }

    /// A pane killed while `systemd-run` is still registering its scope leaves the
    /// scope active without processes. systemd never sees it empty, so only an
    /// explicit stop removes it.
    #[cfg(target_os = "linux")]
    #[test]
    fn systemd_teardown_stops_a_scope_left_active_without_processes() {
        let trace = teardown_against_fake_systemctl("echo ready; exec /bin/sleep 30", "");
        let calls: Vec<&str> = trace.lines().collect();
        let stop = calls
            .iter()
            .position(|call| *call == "--user stop daedalus-test.scope");
        let reset = calls
            .iter()
            .position(|call| *call == "--user reset-failed daedalus-test.scope");
        assert!(stop.is_some(), "teardown never stopped the scope: {trace}");
        assert!(stop < reset, "stop must come before reset-failed: {trace}");
    }

    #[test]
    fn isolation_mode_as_str_matches_expected_names() {
        assert_eq!(IsolationMode::SystemdScope.as_str(), "systemd-scope");
        assert_eq!(IsolationMode::PgidFallback.as_str(), "pgid-fallback");
        assert_eq!(
            IsolationMode::WindowsProcessTree.as_str(),
            "windows-process-tree"
        );
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    #[test]
    fn detect_isolation_mode_uses_pgid_fallback_on_non_linux() {
        assert_eq!(detect_isolation_mode(), IsolationMode::PgidFallback);
        assert_eq!(
            Supervisor::detect().isolation_mode(),
            IsolationMode::PgidFallback
        );
    }

    #[cfg(windows)]
    #[test]
    fn detect_isolation_mode_uses_windows_process_tree_on_windows() {
        assert_eq!(detect_isolation_mode(), IsolationMode::WindowsProcessTree);
        assert_eq!(
            Supervisor::detect().isolation_mode(),
            IsolationMode::WindowsProcessTree
        );
    }
}
