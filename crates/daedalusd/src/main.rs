#[cfg(target_os = "linux")]
mod managed;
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
    /// Explain prompt and recovery selection for a direct Agent command and exit.
    #[arg(long, num_args=1.., allow_hyphen_values=true)]
    explain_provider: Option<Vec<String>>,
    /// Linux only. Keep a single Runner alive across daemon upgrades in a private socket directory.
    #[cfg(target_os = "linux")]
    #[arg(long, num_args=1.., trailing_var_arg=false, allow_hyphen_values=true)]
    live_runner: Option<Vec<String>>,
    #[cfg(target_os = "linux")]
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
    let args = Args::parse();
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
        .block_on(run(args))
}

async fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    if let Some(argv) = args.explain_provider {
        println!("{}", daedalusd::agent_detector::explain_provider(&argv));
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    if args.live_worker {
        managed::worker().await?;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if let Some(argv) = args.live_runner {
        if args.web_port.is_some()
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
        managed::start(socket, args.auth_token.filter(|s| !s.is_empty()), argv).await?;
        return Ok(());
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
    server.configure_action_credentials(args.human_token, args.automation_token)?;
    if let Some(port) = args.web_port {
        let launch_url = server.enable_web_workbench(port).await?;
        eprintln!("Web workbench: {launch_url}");
    }
    server
        .serve(async {
            let ctrl_c = tokio::signal::ctrl_c();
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
                let _ = ctrl_c.await;
            }
        })
        .await?;

    Ok(())
}
