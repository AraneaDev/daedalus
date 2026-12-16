use crate::client::ClientError;
use daedalus_proto::hosts::{HostBook, HostEdit, SavedHost};
use daedalus_proto::hosts::{MachineEndpoint, diagnose_host};
use std::path::{Path, PathBuf};

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Action {
    /// Show saved SSH hosts without connecting.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Add a host and enable background monitoring.
    Add {
        name: String,
        /// `ssh://[user@]host[:port][/remote/socket/path]`
        endpoint: String,
        /// Name of a DAEDALUS_HOST_TOKEN_* environment variable.
        #[arg(long)]
        token_env: Option<String>,
    },
    /// Import literal Host aliases for review, initially disabled.
    Import {
        /// Defaults to ~/.ssh/config.
        path: Option<PathBuf>,
    },
    /// Connect, authenticate if configured, and ping the daemon.
    Test {
        name: String,
    },
    Rename {
        name: String,
        new_name: String,
    },
    Remove {
        name: String,
    },
    /// Allow background monitoring for this host.
    Enable {
        name: String,
    },
    /// Stop background monitoring. Explicit --host connections still work.
    Disable {
        name: String,
    },
}

pub(super) fn lookup(profile: &Path, name: &str) -> Result<SavedHost, ClientError> {
    let name = name.to_lowercase();
    HostBook::load(profile)?
        .hosts
        .into_iter()
        .find(|h| h.name.to_lowercase() == name)
        .ok_or_else(|| "unknown saved host (see host list)".into())
}

pub(crate) fn resolve(
    profile: &Path,
    name: &str,
) -> Result<(PathBuf, Option<String>), ClientError> {
    let host = endpoint(lookup(profile, name)?)?;
    Ok((host.endpoint, host.token))
}

fn endpoint(host: SavedHost) -> Result<MachineEndpoint, ClientError> {
    let token = host
        .token_env
        .map(|key| {
            std::env::var(&key)
                .ok()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| format!("missing host token in {key}"))
        })
        .transpose()?;
    Ok(MachineEndpoint {
        id: host.id,
        endpoint: host.endpoint.into(),
        token,
    })
}

pub(crate) async fn execute(action: Action, profile: &Path) -> Result<(), ClientError> {
    let edit = match action {
        Action::List { json } => {
            let book = HostBook::load(profile)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&book.hosts)?);
            } else {
                for host in book.hosts {
                    let state = if host.enabled { "enabled" } else { "disabled" };
                    println!(
                        "{}\t{}\t{}\t{}",
                        host.name,
                        host.endpoint,
                        state,
                        host.token_env.as_deref().unwrap_or("-")
                    );
                }
            }
            return Ok(());
        }
        Action::Test { name } => {
            let host = endpoint(lookup(profile, &name)?)?;
            let info = diagnose_host(&host)
                .await
                .map_err(|error| error.to_string())?;
            println!("{name}: daedalusd v{}", info.version);
            return Ok(());
        }
        Action::Add {
            name,
            endpoint,
            token_env,
        } => HostEdit::Add {
            name,
            endpoint,
            token_env,
        },
        Action::Import { path } => HostEdit::Import {
            path: path
                .or_else(|| std::env::home_dir().map(|p| p.join(".ssh").join("config")))
                .ok_or("specify an SSH config path")?,
        },
        Action::Rename { name, new_name } => HostEdit::Rename {
            id: lookup(profile, &name)?.id,
            name: new_name,
        },
        Action::Remove { name } => HostEdit::Remove {
            id: lookup(profile, &name)?.id,
        },
        Action::Enable { name } => HostEdit::Enable {
            id: lookup(profile, &name)?.id,
            enabled: true,
        },
        Action::Disable { name } => HostEdit::Enable {
            id: lookup(profile, &name)?.id,
            enabled: false,
        },
    };
    let book = HostBook::edit(profile, edit)?;
    println!("Saved {} hosts", book.hosts.len());
    Ok(())
}
