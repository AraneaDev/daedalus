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

pub(crate) fn lookup(profile: &Path, name: &str) -> Result<SavedHost, ClientError> {
    let name = name.to_lowercase();
    HostBook::load(profile)?
        .hosts
        .into_iter()
        .find(|h| h.name.to_lowercase() == name)
        .ok_or_else(|| "unknown saved host (see host list)".into())
}

pub(crate) fn by_id(profile: &Path, id: uuid::Uuid) -> Result<SavedHost, ClientError> {
    HostBook::load(profile)?
        .hosts
        .into_iter()
        .find(|h| h.id == id)
        .ok_or_else(|| "unknown saved host ID (see host list --json)".into())
}

pub(crate) fn endpoint(host: SavedHost) -> Result<MachineEndpoint, ClientError> {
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
    /// Display a PNG from a locally granted folder in the current terminal.
    Display { path: String },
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
        FileAction::Display { path } => {
            use std::io::IsTerminal;
            if !client.local_graphics_import() || !std::io::stdout().is_terminal() {
                return Err("display requires a local daemon and terminal".into());
            }
            let response = client
                .request(ClientMessage::MachineFile(Request {
                    machine,
                    path,
                    operation: Operation::Read,
                }))
                .await?;
            let ResponsePayload::MachineFile(Reply::Content { bytes, revision }) = response else {
                return Err("unexpected file response".into());
            };
            if !valid_revision(&revision) {
                return Err("invalid file response".into());
            }
            return display_png(&bytes, std::io::stdout().lock());
        }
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

fn display_png(bytes: &[u8], mut out: impl std::io::Write) -> Result<(), ClientError> {
    use base64::prelude::*;
    if bytes.len() > daedalus_proto::machine_file::LIMIT || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return Err("expected a PNG up to 2 MiB".into());
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 8 * 1024 * 1024,
    });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let info = decoder.read_header_info()?;
    if info.width > 2048 || info.height > 2048 || info.width * info.height > 1_048_576 {
        return Err("unsupported image dimensions".into());
    }
    let mut reader = decoder.read_info()?;
    if reader.info().animation_control.is_some() {
        return Err("expected a static PNG".into());
    }
    let size = reader
        .output_buffer_size()
        .filter(|n| *n <= 4 * 1024 * 1024)
        .ok_or("image exceeds pixel limit")?;
    reader.next_frame(&mut vec![0; size])?;
    reader.finish()?;
    // Never forward a pathname or raw bytes to the terminal parser.
    let encoded = BASE64_STANDARD.encode(bytes);
    let mut parts = encoded.as_bytes().chunks(4096).peekable();
    let mut header = "a=T,f=100,t=d,q=2,";
    while let Some(part) = parts.next() {
        write!(out, "\x1b_G{header}m={};", u8::from(parts.peek().is_some()))?;
        out.write_all(part)?;
        out.write_all(b"\x1b\\")?;
        header = "q=2,";
    }
    out.flush()?;
    Ok(())
}

#[test]
fn graphics_transfer_bounds_only_direct_chunks_reach_the_terminal() {
    let mut output = Vec::new();
    assert!(display_png(b"\x1b_Gt=f;file", &mut output).is_err());
    assert!(output.is_empty());
    let png = |width| {
        let mut bytes = Vec::new();
        let encoder = png::Encoder::new(&mut bytes, width, 1);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&vec![0; width as usize])
            .unwrap();
        bytes
    };
    assert!(display_png(&png(2049), &mut output).is_err());
    let mut bytes = png(1);
    assert!(display_png(&bytes[..bytes.len() - 12], &mut output).is_err());
    assert!(output.is_empty());
    bytes.extend_from_slice(b"\x1b_Gt=f;file");
    bytes.resize(4000, 0);
    display_png(&bytes, &mut output).unwrap();
    let data = String::from_utf8(output).unwrap();
    assert!(data.starts_with("\x1b_Ga=T,f=100,t=d,q=2,m=1;"));
    assert!(data.contains("\x1b_Gq=2,m=0;"));
    assert!(!data.contains("t=f"));
}

fn valid_revision(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
