#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod managed;
mod named_server;
use clap::Parser;
use daedalus_proto::{
    default_events_socket_path, default_runtime_dir, default_socket_path, default_state_file_path,
};
use daedalusd::server::DaemonServer;
use daedalusd::supervisor::Supervisor;
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "daedalusd",
    about = "Daedalus persistent headless runtime daemon"
)]
struct Args {
    /// Print a new personal inbox credential and its policy entry as JSON, then exit.
    #[arg(long, conflicts_with_all = ["server", "explain_provider", "live_capabilities", "poll_provider_rules", "web_port"])]
    #[cfg_attr(any(target_os = "linux", target_os = "macos", windows), arg(conflicts_with_all = ["live_runner", "live_panes", "live_worker"]))]
    new_inbox_credential: bool,
    /// Explain prompt and recovery selection for a direct Agent command and exit.
    #[arg(long, num_args=1.., allow_hyphen_values=true)]
    explain_provider: Option<Vec<String>>,
    /// Analyze a local terminal capture (up to 1 MiB) with --explain-provider and exit.
    #[arg(long, requires = "explain_provider", conflicts_with = "server")]
    explain_screen: Option<PathBuf>,
    /// Check the local signed provider feed once per minute.
    #[arg(long, conflicts_with = "explain_provider")]
    poll_provider_rules: bool,
    /// Serve an isolated local namespace with a private generated credential.
    #[arg(long)]
    server: Option<String>,
    /// Correlate a CLI launch with the instance that acquired the lock.
    #[arg(long, hide = true, requires = "server")]
    server_instance: Option<uuid::Uuid>,
    /// Report live handoff protocol and capacity as JSON and exit.
    #[arg(long)]
    live_capabilities: bool,
    /// Supervise a JSON array of 1–64 objects with role and argv fields.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[arg(long, conflicts_with = "live_runner")]
    live_panes: Option<String>,
    /// Keep a single Runner alive across daemon upgrades in a private socket directory.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[arg(long, num_args=1.., trailing_var_arg=false, allow_hyphen_values=true)]
    live_runner: Option<Vec<String>>,
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[arg(long, hide = true)]
    live_worker: bool,
    #[arg(long, env = "DAEDALUS_SOCKET")]
    socket: Option<PathBuf>,
    #[arg(long, env = "DAEDALUS_RUNTIME_DIR")]
    runtime_dir: Option<PathBuf>,
    /// Local Unix socket or Windows named pipe for external status events.
    #[arg(long, env = "DAEDALUS_EVENTS_SOCKET")]
    events_socket: Option<PathBuf>,
    #[arg(long, env = "DAEDALUS_STATE_FILE")]
    state_file: Option<PathBuf>,
    /// Authentication token required for TCP RPC listeners.
    #[arg(long, env = "DAEDALUS_AUTH_TOKEN", hide_env_values = true)]
    auth_token: Option<String>,
    /// Credential for requests attributable to a human operator.
    #[arg(long, env = "DAEDALUS_HUMAN_TOKEN", hide_env_values = true)]
    human_token: Option<String>,
    /// Credential for requests attributable to automation.
    #[arg(long, env = "DAEDALUS_AUTOMATION_TOKEN", hide_env_values = true)]
    automation_token: Option<String>,
    /// Enable the browser workbench on loopback. Use 0 to choose a port.
    #[arg(long)]
    web_port: Option<u16>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = Args::parse();
    if args.new_inbox_credential {
        use sha2::{Digest, Sha256};
        let credential = format!("dinbox.{}", uuid::Uuid::new_v4());
        let user = uuid::Uuid::new_v4();
        use std::fmt::Write;
        let mut digest = String::with_capacity(64);
        for byte in Sha256::digest(credential.as_bytes()) {
            write!(digest, "{byte:02x}")?;
        }
        let output = serde_json::json!({
            "credential": credential,
            "policy": {user.to_string(): digest},
        });
        println!("{output}");
        return Ok(());
    }
    if args.live_capabilities {
        let mut report = serde_json::to_value(daedalusd::supervisor::LiveCapabilities::probe())?;
        report["version"] = env!("CARGO_PKG_VERSION").into();
        println!("{report}");
        return Ok(());
    }
    let mut instance = None;
    if let Some(name) = &args.server {
        let server = daedalus_proto::NamedServer::new(name)?;
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        if args.live_worker || args.live_runner.is_some() || args.live_panes.is_some() {
            return Err("named servers cannot use Live Runner".into());
        }
        if args.socket.is_some()
            || args.runtime_dir.is_some()
            || args.events_socket.is_some()
            || args.state_file.is_some()
            || args.auth_token.is_some()
            || args.human_token.is_some()
            || args.automation_token.is_some()
        {
            return Err("named servers require their own paths and credentials".into());
        }
        instance = Some(named_server::Instance::acquire(
            &server,
            args.server_instance,
        )?);
        args.auth_token = Some(server.token()?);
        args.socket = Some(server.socket_path());
        args.runtime_dir = Some(server.runtime_dir());
        args.events_socket = Some(server.events_socket_path());
        args.state_file = Some(server.state_file_path());
        // SAFETY: single-threaded startup, before any task or child sees the environment.
        unsafe {
            std::env::set_var("DAEDALUS_SOCKET", server.socket_path());
            std::env::set_var("DAEDALUS_EVENTS_SOCKET", server.events_socket_path());
        }
    }
    // SAFETY: startup is still single-threaded. Remove the inherited credential before
    // starting Tokio, tracing, or any subprocesses. Clap has already copied its value.
    unsafe {
        std::env::remove_var("DAEDALUS_AUTH_TOKEN");
        std::env::remove_var("DAEDALUS_HUMAN_TOKEN");
        std::env::remove_var("DAEDALUS_AUTOMATION_TOKEN");
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with(daedalus_proto::hosts::TOKEN_ENV_PREFIX)
            {
                std::env::remove_var(key);
            }
        }
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run(args, instance))
}

async fn run(
    args: Args,
    instance: Option<named_server::Instance>,
) -> Result<(), Box<dyn std::error::Error>> {
    let logging = tracing_subscriber::fmt().with_env_filter(
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
    );
    // Only the Windows worker uses stdout for its private protocol.
    #[cfg(windows)]
    if args.live_worker {
        logging.with_writer(std::io::stderr).init();
    } else {
        logging.init();
    }
    #[cfg(not(windows))]
    logging.init();

    if let Some(argv) = args.explain_provider {
        if let Some(path) = args.explain_screen {
            use std::io::Read;
            const MAX_SCREEN: u64 = 1024 * 1024;
            if !path.is_file() {
                return Err("Supply a local screen capture file.".into());
            }
            let mut screen = Vec::new();
            std::fs::File::open(path)?
                .take(MAX_SCREEN + 1)
                .read_to_end(&mut screen)?;
            if screen.len() as u64 > MAX_SCREEN {
                return Err("Screen capture exceeds 1 MiB.".into());
            }
            println!(
                "{}",
                daedalusd::agent_detector::explain_screen(&argv, &screen)
            );
        } else {
            println!("{}", daedalusd::agent_detector::explain_provider(&argv));
        }
        return Ok(());
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    if args.live_worker {
        managed::worker().await?;
        return Ok(());
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    if args.live_runner.is_some() || args.live_panes.is_some() {
        if args.poll_provider_rules
            || args.web_port.is_some()
            || args.human_token.is_some()
            || args.automation_token.is_some()
            || args.events_socket.is_some()
            || args.state_file.is_some()
            || args.runtime_dir.is_some()
        {
            return Err("Live Runner supports only --socket and a shared token".into());
        }
        let socket = args
            .socket
            .ok_or("Specify a private --socket for this Runner")?;
        let jobs = if let Some(argv) = args.live_runner {
            vec![managed::Job {
                role: daedalus_proto::PaneRole::Runner,
                argv,
            }]
        } else {
            serde_json::from_str(args.live_panes.as_deref().unwrap_or_default())?
        };
        managed::start(socket, args.auth_token.filter(|s| !s.is_empty()), jobs).await?;
        return Ok(());
    }
    if args.poll_provider_rules {
        tokio::spawn(async {
            loop {
                match tokio::task::spawn_blocking(daedalusd::agent_detector::fetch_rules).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(reason)) => tracing::warn!(%reason, "Provider update rejected"),
                    Err(_) => tracing::warn!("Provider update worker failed"),
                }
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
        });
    }
    let socket = args.socket.unwrap_or_else(default_socket_path);
    let runtime_dir = args.runtime_dir.unwrap_or_else(default_runtime_dir);
    let events_socket = args
        .events_socket
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(default_events_socket_path);
    let state_file = args
        .state_file
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(default_state_file_path);
    let mut server = DaemonServer::bind_with_auth(
        socket,
        runtime_dir,
        Some(events_socket),
        Some(state_file),
        Supervisor::detect(),
        args.auth_token,
    )
    .await?;
    if let Some(name) = args.server {
        server.configure_named_owner(daedalus_proto::NamedServer::new(&name)?)?;
    } else {
        server.configure_action_credentials(args.human_token, args.automation_token)?;
    }
    if let Some(port) = args.web_port {
        let launch_url = server.enable_web_workbench(port).await?;
        eprintln!("Web workbench: {launch_url}");
    }
    server
        .serve(async {
            let ctrl_c = async {
                let stop = async {
                    match &instance {
                        Some(instance) => instance.wait().await,
                        None => std::future::pending::<()>().await,
                    }
                };
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {},
                    _ = stop => {},
                }
            };
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let mut sigterm =
                    signal(SignalKind::terminate()).expect("failed to install SIGTERM handler");
                tokio::select! {
                    _ = ctrl_c => {}
                    _ = sigterm.recv() => {}
                }
            }
            #[cfg(not(unix))]
            {
                ctrl_c.await;
            }
        })
        .await?;

    Ok(())
}
