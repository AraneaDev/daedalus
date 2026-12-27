//! A read-only handshake shared by the picker, monitors and CLI host test.
use crate::{
    ClientMessage, CodecError, PongInfo, ProtoError, Request, ResponsePayload, ServerMessage,
    read_frame,
    remote::{SshTarget, SshTunnel},
    transport::IpcStream,
    write_frame,
};
use std::path::PathBuf;
use std::time::Duration;
use tokio::time::timeout;
use uuid::Uuid;

#[derive(Clone)]
pub struct MachineEndpoint {
    pub id: Uuid,
    pub endpoint: PathBuf,
    pub token: Option<String>,
}

pub struct DiagnosedHost {
    pub stream: IpcStream,
    pub version: String,
    pub membership: bool,
    pub tasks: bool,
    _tunnel: Option<SshTunnel>,
}

#[derive(Debug, thiserror::Error)]
pub enum HostDiagnostic {
    #[error("Host unreachable. Check SSH, address, port and network.")]
    Unreachable,
    #[error(
        "SSH login required. Verify the host key and sign in with {0}, then refresh credentials."
    )]
    NeedsLogin(String),
    #[error("SSH host key changed. Verify the fingerprint independently before retrying.")]
    HostKeyChanged,
    #[error(
        "Daemon unavailable. Check forwarding and socket. Install or start daedalusd (Linux package, macOS .pkg or Windows .msi)."
    )]
    MissingDaemon,
    #[error("Authentication required or token rejected. Check the host token variable.")]
    Authentication,
    #[error("Incompatible daemon protocol. Update client and daemon to matching releases{0}.")]
    Incompatible(&'static str),
}

/// Only display a command constructed from validated catalog fields.
pub fn login_command(uri: &str) -> Option<String> {
    super::endpoint_key(uri).ok()?;
    let target = SshTarget::parse(uri).ok()?;
    let port = target.port.map(|p| format!(" -p {p}")).unwrap_or_default();
    Some(format!("ssh{port} -- {}", target.display_label()))
}

fn ssh_error(uri: &str, error: &std::io::Error) -> HostDiagnostic {
    let detail = error.to_string().to_ascii_lowercase();
    if detail.contains("remote host identification has changed") {
        return HostDiagnostic::HostKeyChanged;
    }
    if [
        "permission denied",
        "host key verification failed",
        "authentication failed",
        "too many authentication failures",
        "sign_and_send_pubkey",
    ]
    .iter()
    .any(|message| detail.contains(message))
    {
        return HostDiagnostic::NeedsLogin(
            login_command(uri).unwrap_or_else(|| "system SSH".into()),
        );
    }
    HostDiagnostic::Unreachable
}

/// Legacy peers omit the optional action API. Compare an advertised protocol,
/// never package versions, which can differ even on compatible installations.
pub fn check_protocol(info: &PongInfo) -> Result<(), HostDiagnostic> {
    if info
        .action_api_version
        .is_some_and(|version| version != crate::actions::VERSION)
    {
        // Older daemons only expose a home path. Treat it as a hint and
        // never interpolate remote strings in errors.
        let home = info
            .home_dir
            .as_deref()
            .and_then(|p| p.to_str())
            .unwrap_or_default();
        let package = if home.starts_with("/Users/") {
            " (likely macOS, use .pkg)"
        } else if home.as_bytes().get(1) == Some(&b':') {
            " (likely Windows, use .msi)"
        } else if home.starts_with("/home/") {
            " (likely Linux, use the distribution package)"
        } else {
            " (Linux package, macOS .pkg or Windows .msi)"
        };
        return Err(HostDiagnostic::Incompatible(package));
    }
    Ok(())
}

async fn request(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    writer: &mut (impl tokio::io::AsyncWrite + Unpin),
    id: u64,
    payload: ClientMessage,
) -> Result<ResponsePayload, HostDiagnostic> {
    use HostDiagnostic::*;
    write_frame(writer, &Request { id, payload })
        .await
        .map_err(|_| MissingDaemon)?;
    match read_frame::<_, ServerMessage>(reader).await {
        Ok(Some(ServerMessage::Response { id: reply, result })) if reply == id => {
            result.map_err(|error| match error {
                ProtoError::Unauthorized(_) => Authentication,
                _ => Incompatible(""),
            })
        }
        Ok(None) | Err(CodecError::Io(_) | CodecError::Eof) => Err(MissingDaemon),
        _ => Err(Incompatible("")),
    }
}

/// Authenticate and ping an already connected, private transport.
/// The caller bounds the lifetime of the handshake.
pub async fn diagnose_stream(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    mut writer: impl tokio::io::AsyncWrite + Unpin,
    token: Option<&str>,
) -> Result<PongInfo, HostDiagnostic> {
    use HostDiagnostic::*;
    if let Some(token) = token.filter(|token| !token.is_empty()) {
        let auth = ClientMessage::Authenticate {
            token: token.to_owned(),
        };
        if !matches!(
            request(&mut reader, &mut writer, 1, auth).await?,
            ResponsePayload::Ok
        ) {
            return Err(Authentication);
        }
    }
    let ResponsePayload::Pong(mut info) =
        request(&mut reader, &mut writer, 2, ClientMessage::Ping).await?
    else {
        return Err(Incompatible(""));
    };
    check_protocol(&info)?;
    info.version = if info.version.len() <= 32
        && info
            .version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
        && token.is_none_or(|t| !info.version.contains(t))
    {
        info.version
    } else {
        "unknown".into()
    };
    Ok(info)
}

pub async fn diagnose_host(host: &MachineEndpoint) -> Result<DiagnosedHost, HostDiagnostic> {
    probe(host, true).await
}

/// Passive observers respect the user's SSH multiplexing settings.
pub async fn monitor_host(host: &MachineEndpoint) -> Result<DiagnosedHost, HostDiagnostic> {
    probe(host, false).await
}

async fn probe(host: &MachineEndpoint, fresh_login: bool) -> Result<DiagnosedHost, HostDiagnostic> {
    use HostDiagnostic::*;
    let tunnel = if let Some(uri) = host
        .endpoint
        .to_str()
        .filter(|uri| uri.starts_with("ssh://"))
    {
        let target = SshTarget::parse(uri).map_err(|_| Unreachable)?;
        Some(
            SshTunnel::start_batch(target, fresh_login)
                .await
                .map_err(|e| ssh_error(uri, &e))?,
        )
    } else {
        None
    };
    let address = tunnel
        .as_ref()
        .map_or(host.endpoint.as_path(), |ssh| ssh.local_endpoint());
    timeout(Duration::from_secs(5), async {
        let mut stream = IpcStream::connect(address)
            .await
            .map_err(|_| MissingDaemon)?;
        let (reader, writer) = tokio::io::split(&mut stream);
        let info = diagnose_stream(reader, writer, host.token.as_deref()).await?;
        Ok((
            stream,
            info.version,
            info.workspace_membership_supported,
            info.action_v2_ids.iter().any(|id| id == "terminal.tasks"),
        ))
    })
    .await
    .map_err(|_| MissingDaemon)?
    .map(|(stream, version, membership, tasks)| DiagnosedHost {
        stream,
        version,
        membership,
        tasks,
        _tunnel: tunnel,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_host_key_never_suggests_retrying_credentials() {
        let diagnostic = ssh_error(
            "ssh://dev",
            &std::io::Error::other(
                "REMOTE HOST IDENTIFICATION HAS CHANGED! Host key verification failed. private diagnostic",
            ),
        );
        assert!(matches!(diagnostic, HostDiagnostic::HostKeyChanged));
        assert!(!diagnostic.to_string().contains("private diagnostic"));
    }
}
