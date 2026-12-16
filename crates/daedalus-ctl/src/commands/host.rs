use super::document_io::read_limited;
use crate::client::ClientError;
use daedalus_proto::hosts::{HostBook, HostEdit, SavedHost};
use daedalus_proto::hosts::{MachineEndpoint, diagnose_host};
use daedalus_proto::machine_file::{CHUNK, LIMIT, MAX_EDITS, Operation, Reply, Request};
use daedalus_proto::{ClientMessage, PaneId, ResponsePayload};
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

#[derive(Debug, clap::Subcommand)]
pub(crate) enum FileAction {
    /// Save to a new local file and print the SHA-256 revision.
    Read { remote: String, local: PathBuf },
    /// Upload to a new remote file.
    Upload {
        local: PathBuf,
        #[arg(required_unless_present = "pane")]
        remote: Option<String>,
        /// Use the local filename in this live pane's current directory.
        #[arg(long, conflicts_with_all = ["remote", "parents"])]
        pane: Option<uuid::Uuid>,
        /// Create missing directories inside the write grant.
        #[arg(long)]
        parents: bool,
    },
    /// Read up to 2 MiB from stdin and create a new remote file.
    Write {
        remote: String,
        /// Create missing directories inside the write grant.
        #[arg(long)]
        parents: bool,
    },
    /// Apply ordered, unique text replacements in one atomic edit.
    Replace {
        remote: String,
        #[arg(long)]
        revision: String,
        /// JSON array of {old, new} objects. Use - for stdin.
        #[arg(long)]
        edits: PathBuf,
    },
    /// Replace a remote file at the revision returned by read.
    Edit {
        local: PathBuf,
        remote: String,
        #[arg(long)]
        revision: String,
    },
}

pub(crate) async fn transfer(
    client: &mut crate::client::DaemonClient,
    machine: String,
    action: FileAction,
) -> Result<(), ClientError> {
    use std::io::Write;

    let (path, begin, bytes) = match action {
        FileAction::Read { remote, local } => {
            let response = client
                .request(ClientMessage::MachineFile(Request {
                    machine,
                    path: remote,
                    operation: Operation::Read,
                }))
                .await?;
            let ResponsePayload::MachineFile(Reply::Content { bytes, revision }) = response else {
                return Err("unexpected file response".into());
            };
            if bytes.len() > LIMIT || !valid_revision(&revision) {
                return Err("invalid file response".into());
            }
            let mut output =
                tempfile::NamedTempFile::new_in(local.parent().unwrap_or(Path::new(".")))?;
            output.write_all(&bytes)?;
            output.persist_noclobber(local)?;
            println!("{revision}");
            return Ok(());
        }
        FileAction::Replace {
            remote,
            revision,
            edits,
        } => {
            if !valid_revision(&revision) {
                return Err("expected a SHA-256 revision".into());
            }
            let input = if edits == Path::new("-") {
                read_limited(std::io::stdin().lock(), LIMIT)?
            } else {
                local_bytes(&edits)?
            };
            let edits: Vec<daedalus_proto::machine_file::Replacement> =
                serde_json::from_slice(&input)?;
            if !(1..=MAX_EDITS).contains(&edits.len())
                || edits.iter().any(|edit| edit.old.is_empty())
            {
                return Err(format!(
                    "expected 1 to {MAX_EDITS} replacements with nonempty old strings"
                )
                .into());
            }
            let response = client
                .request(ClientMessage::MachineFile(Request {
                    machine,
                    path: remote,
                    operation: Operation::Replace { revision, edits },
                }))
                .await?;
            return print_written(response);
        }
        FileAction::Write { remote, parents } => (
            remote,
            Operation::BeginCreate { parents },
            read_limited(std::io::stdin().lock(), LIMIT)?,
        ),
        FileAction::Upload {
            local,
            remote,
            pane,
            parents,
        } => {
            let (path, begin) = match (remote, pane, parents) {
                (Some(path), None, false) => (path, Operation::Begin { revision: None }),
                (Some(path), None, true) => (path, Operation::BeginCreate { parents: true }),
                (None, Some(id), false) => (
                    local
                        .file_name()
                        .and_then(|name| name.to_str())
                        .ok_or("expected a UTF-8 filename")?
                        .to_owned(),
                    Operation::BeginPaneUpload {
                        pane_id: PaneId(id),
                    },
                ),
                _ => return Err("specify a remote path or --pane".into()),
            };
            (path, begin, local_bytes(&local)?)
        }
        FileAction::Edit {
            local,
            remote,
            revision,
        } => (
            remote,
            Operation::Begin {
                revision: Some(revision),
            },
            local_bytes(&local)?,
        ),
    };
    let request = |operation| {
        ClientMessage::MachineFile(Request {
            machine: machine.clone(),
            path: path.clone(),
            operation,
        })
    };
    let steps = std::iter::once(begin).chain(bytes.chunks(CHUNK).enumerate().map(|(i, part)| {
        Operation::Append {
            offset: (i * CHUNK) as u64,
            bytes: part.to_vec(),
        }
    }));
    for operation in steps {
        if !matches!(
            client.request(request(operation)).await?,
            ResponsePayload::MachineFile(Reply::Ready)
        ) {
            return Err("upload refused".into());
        }
    }
    let response = client
        .request(request(Operation::Commit {
            length: bytes.len() as u64,
        }))
        .await?;
    print_written(response)
}

fn local_bytes(path: &Path) -> Result<Vec<u8>, ClientError> {
    if !path.metadata()?.is_file() {
        return Err("expected a regular file".into());
    }
    Ok(read_limited(std::fs::File::open(path)?, LIMIT)?)
}

fn print_written(response: ResponsePayload) -> Result<(), ClientError> {
    match response {
        ResponsePayload::MachineFile(Reply::Written { revision }) if valid_revision(&revision) => {
            println!("{revision}");
            Ok(())
        }
        _ => Err("unexpected file response".into()),
    }
}

fn valid_revision(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
