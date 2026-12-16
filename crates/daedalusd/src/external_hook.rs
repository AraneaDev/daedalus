use crate::accept_backoff::AcceptBackoff;
use crate::registry::Registry;
use crate::watch_flag::wait_until_set;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::ActionKind;
use daedalus_proto::transport::{IpcEndpoint, IpcListener, IpcStream, parse_endpoint};
use daedalus_proto::{AgentState, PaneId, StatusLevel, WorkspaceId};
use serde::Deserialize;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tracing::{debug, info, warn};

const MAX_LINE_BYTES: usize = 65_536;
const MAX_HOOK_CONNECTIONS: usize = 32;

fn default_info_level() -> StatusLevel {
    StatusLevel::Info
}

fn default_hook_kind() -> String {
    "status".to_string()
}

#[derive(Debug, Deserialize)]
struct HookEventIngest {
    #[serde(default = "default_hook_kind")]
    kind: String,
    pane_id: Option<PaneId>,
    workspace_id: Option<WorkspaceId>,
    root_dir: Option<PathBuf>,
    source: Option<String>,
    #[serde(default = "default_info_level")]
    level: StatusLevel,
    label: Option<String>,
    detail: Option<String>,
    state: Option<String>,
}

/// NDJSON IPC listener that ingests external status updates (e.g. from
/// `phrourion` or `cassandra`) into [`Registry`].
pub struct ExternalHookServer {
    listener: IpcListener,
    registry: Arc<Registry>,
}

impl ExternalHookServer {
    pub(crate) fn validate_endpoint(socket_path: &Path) -> std::io::Result<()> {
        if matches!(parse_endpoint(socket_path), IpcEndpoint::Tcp(_)) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the external status hook requires a Unix socket or Windows named pipe",
            ));
        }
        Ok(())
    }

    /// Binds an NDJSON listener on local IPC, cleaning up any stale socket file first.
    pub async fn bind(socket_path: PathBuf, registry: Arc<Registry>) -> std::io::Result<Self> {
        Self::validate_endpoint(&socket_path)?;
        let listener = IpcListener::bind(&socket_path).await?;
        let bound_endpoint = listener.local_endpoint();
        info!(socket = %bound_endpoint.display(), "external status hook listening");

        Ok(Self { listener, registry })
    }

    /// Returns the bound local IPC endpoint path.
    pub fn socket_path(&self) -> PathBuf {
        self.listener.local_endpoint()
    }

    #[cfg(unix)]
    pub(crate) fn cleanup(&self) {
        self.listener.cleanup();
    }

    /// Serves incoming NDJSON status connections until `shutdown` resolves, then cleans up.
    pub async fn serve(mut self, shutdown: impl Future<Output = ()>) -> std::io::Result<()> {
        tokio::pin!(shutdown);
        let (stop_tx, stop_rx) = watch::channel(false);
        let mut connections = JoinSet::new();
        let mut backoff = AcceptBackoff::new("external_status_hook");

        loop {
            tokio::select! {
                biased;
                _ = &mut shutdown => {
                    debug!(socket = %self.listener.local_endpoint().display(), "shutting down external status hook");
                    break;
                }
                Some(result) = connections.join_next(), if !connections.is_empty() => {
                    if result.as_ref().is_err_and(|error| error.is_panic()) {
                        // The panic payload can include paths or data from the connection.
                        warn!(task = "external_status_hook_client", reason = "panic", "hook connection task exited unexpectedly");
                    }
                }
                _ = backoff.wait(), if backoff.is_paused() => {}
                accept_res = self.listener.accept(),
                    if connections.len() < MAX_HOOK_CONNECTIONS && !backoff.is_paused() =>
                {
                    match accept_res {
                        Ok(stream) => {
                            backoff.succeeded();
                            let reg = Arc::clone(&self.registry);
                            let stop = stop_rx.clone();
                            connections.spawn(handle_hook_client(stream, reg, stop));
                        }
                        Err(e) => backoff.failed(&e),
                    }
                }
            }
        }

        let _ = stop_tx.send(true);
        connections.abort_all();
        while connections.join_next().await.is_some() {}
        self.listener.cleanup();
        Ok(())
    }
}

async fn handle_hook_client(
    stream: IpcStream,
    registry: Arc<Registry>,
    mut stop: watch::Receiver<bool>,
) {
    let mut reader = BufReader::new(stream);
    let mut line_buf = Vec::new();
    let mut oversized = false;

    loop {
        if *stop.borrow() {
            break;
        }

        let available = tokio::select! {
            _ = wait_until_set(&mut stop) => break,
            res = reader.fill_buf() => match res {
                Ok(buf) => buf,
                Err(e) => {
                    debug!(error = %e, "external hook read failed");
                    break;
                }
            }
        };

        if available.is_empty() {
            if !oversized && !line_buf.is_empty() {
                process_line(&line_buf, &registry).await;
            }
            break;
        }

        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            if !oversized {
                if line_buf.len() + nl_pos <= MAX_LINE_BYTES {
                    line_buf.extend_from_slice(&available[..nl_pos]);
                    reader.consume(nl_pos + 1);
                    process_line(&line_buf, &registry).await;
                } else {
                    reader.consume(nl_pos + 1);
                    warn!(
                        max_bytes = MAX_LINE_BYTES,
                        "external hook line exceeded maximum length; discarding"
                    );
                }
            } else {
                reader.consume(nl_pos + 1);
                oversized = false;
            }
            line_buf.clear();
        } else {
            let chunk_len = available.len();
            if !oversized {
                if line_buf.len() + chunk_len > MAX_LINE_BYTES {
                    line_buf.clear();
                    oversized = true;
                    warn!(
                        max_bytes = MAX_LINE_BYTES,
                        "external hook line exceeded maximum length; discarding"
                    );
                } else {
                    line_buf.extend_from_slice(available);
                }
            }
            reader.consume(chunk_len);
        }
    }
}

/// One validated external hook event, ready to apply to the registry.
#[derive(Debug, PartialEq)]
enum HookCommand {
    Session {
        workspace: WorkspaceId,
        pane: PaneId,
        token: uuid::Uuid,
        session: crate::recovery::Session,
    },
    Scoped {
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
        publisher: daedalus_proto::StatusPublisher,
        content: Option<(StatusLevel, String, Option<String>)>,
    },
    Publish {
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
        level: StatusLevel,
        label: String,
        detail: Option<String>,
    },
    Clear {
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        source: String,
    },
    AgentState {
        pane_id: Option<PaneId>,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<PathBuf>,
        state: AgentState,
    },
}

/// Why an external hook line was ignored. [`HookRejection::log`] writes its warning.
#[derive(Debug)]
enum HookRejection {
    NonUtf8,
    InvalidJson(serde_json::Error),
    StatusMissingSource,
    StatusMissingLabel,
    ClearMissingSource,
    AgentStateMissingState,
    InvalidSession,
    InvalidPublisher,
    UnknownAgentState(String),
    UnknownKind(String),
}

impl HookRejection {
    fn log(&self) {
        match self {
            Self::InvalidPublisher => warn!("ignoring invalid scoped status hook"),
            Self::InvalidSession => warn!("ignoring invalid session hook"),
            Self::NonUtf8 => warn!("ignoring non-UTF-8 external status line"),
            Self::InvalidJson(e) => warn!(
                line = e.line(),
                column = e.column(),
                "ignoring invalid external hook JSON line"
            ),
            Self::StatusMissingSource => warn!("ignoring status hook event missing 'source'"),
            Self::StatusMissingLabel => warn!("ignoring status hook event missing 'label'"),
            Self::ClearMissingSource => {
                warn!("ignoring clear_status hook event missing 'source'")
            }
            Self::AgentStateMissingState => {
                warn!("ignoring agent_state hook event missing 'state'")
            }
            Self::UnknownAgentState(raw_state) => {
                warn!(state = %raw_state, "ignoring agent_state hook event with unknown state")
            }
            Self::UnknownKind(other) => {
                warn!(kind = %other, "ignoring unknown external hook event kind")
            }
        }
    }
}

/// Parses and validates one NDJSON line. A blank line is `Ok(None)`.
fn parse_hook_line(raw: &[u8]) -> Result<Option<HookCommand>, HookRejection> {
    let trimmed = std::str::from_utf8(raw)
        .ok()
        .map(|s| s.trim_matches(|c: char| c.is_ascii_whitespace()));
    let Some(line) = trimmed else {
        return Err(HookRejection::NonUtf8);
    };
    if line.is_empty() {
        return Ok(None);
    }

    let ingest: HookEventIngest = serde_json::from_str(line).map_err(HookRejection::InvalidJson)?;

    let kind = ingest.kind.trim().to_ascii_lowercase();
    let command = match kind.as_str() {
        "scoped_status" | "clear_scoped_status" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Scoped {
                #[serde(rename = "kind")]
                _kind: String,
                workspace_id: Option<WorkspaceId>,
                root_dir: Option<PathBuf>,
                source: String,
                publisher: daedalus_proto::StatusPublisher,
                level: Option<StatusLevel>,
                label: Option<String>,
                detail: Option<String>,
            }
            let event: Scoped =
                serde_json::from_str(line).map_err(|_| HookRejection::InvalidPublisher)?;
            let content = if kind == "scoped_status" {
                Some((
                    event.level.unwrap_or(StatusLevel::Info),
                    event.label.ok_or(HookRejection::StatusMissingLabel)?,
                    event.detail,
                ))
            } else if event.level.is_some() || event.label.is_some() || event.detail.is_some() {
                return Err(HookRejection::InvalidPublisher);
            } else {
                None
            };
            HookCommand::Scoped {
                workspace_id: event.workspace_id,
                root_dir: event.root_dir,
                source: event.source,
                publisher: event.publisher,
                content,
            }
        }
        "status" | "clear_status" | "clear"
            if {
                let fields: serde_json::Value =
                    serde_json::from_str(line).map_err(HookRejection::InvalidJson)?;
                ["publisher", "source_token", "sequence", "ttl_ms"]
                    .iter()
                    .any(|key| fields.get(*key).is_some())
            } =>
        {
            return Err(HookRejection::InvalidPublisher);
        }
        "status" => HookCommand::Publish {
            source: ingest.source.ok_or(HookRejection::StatusMissingSource)?,
            label: ingest.label.ok_or(HookRejection::StatusMissingLabel)?,
            workspace_id: ingest.workspace_id,
            root_dir: ingest.root_dir,
            level: ingest.level,
            detail: ingest.detail,
        },
        "clear_status" | "clear" => HookCommand::Clear {
            source: ingest.source.ok_or(HookRejection::ClearMissingSource)?,
            workspace_id: ingest.workspace_id,
            root_dir: ingest.root_dir,
        },
        "agent_session" => {
            // Keep fields added by providers opaque for the legacy status hooks.
            #[derive(Deserialize)]
            struct Report {
                provider: String,
                session_id: String,
                token: uuid::Uuid,
            }
            let report: Report =
                serde_json::from_str(line).map_err(|_| HookRejection::InvalidSession)?;
            let session = crate::recovery::validated_resume(&report.provider, &report.session_id)
                .ok_or(HookRejection::InvalidSession)?;
            HookCommand::Session {
                workspace: ingest.workspace_id.ok_or(HookRejection::InvalidSession)?,
                pane: ingest.pane_id.ok_or(HookRejection::InvalidSession)?,
                token: report.token,
                session,
            }
        }
        "agent_state" => {
            let Some(raw_state) = ingest.state.as_deref() else {
                return Err(HookRejection::AgentStateMissingState);
            };
            let Some(state) = AgentState::from_cli_name(raw_state) else {
                return Err(HookRejection::UnknownAgentState(raw_state.to_owned()));
            };
            HookCommand::AgentState {
                pane_id: ingest.pane_id,
                workspace_id: ingest.workspace_id,
                root_dir: ingest.root_dir,
                state,
            }
        }
        other => return Err(HookRejection::UnknownKind(other.to_owned())),
    };
    Ok(Some(command))
}

/// Applies a validated hook event and records it as a local-hook action when it changed state.
async fn apply(command: HookCommand, registry: &Registry) {
    let (action, outcome) = match command {
        HookCommand::Scoped {
            workspace_id,
            root_dir,
            source,
            publisher,
            content,
        } => (
            if content.is_some() {
                ActionKind::PublishStatus
            } else {
                ActionKind::ClearStatus
            },
            registry
                .update_scoped_status(workspace_id, root_dir, source, publisher, content)
                .await
                .map(|id| (id, true)),
        ),
        HookCommand::Session {
            workspace,
            pane,
            token,
            session,
        } => {
            if let Err(error) = registry
                .report_session(workspace, pane, token, session)
                .await
            {
                warn!(%error, "could not save session reference");
            }
            return;
        }
        HookCommand::Publish {
            workspace_id,
            root_dir,
            source,
            level,
            label,
            detail,
        } => (
            ActionKind::PublishStatus,
            registry
                .publish_external_status_tracked(
                    workspace_id,
                    root_dir,
                    source,
                    level,
                    label,
                    detail,
                )
                .await
                .map(|(_, workspace, committed)| (workspace, committed)),
        ),
        HookCommand::Clear {
            workspace_id,
            root_dir,
            source,
        } => (
            ActionKind::ClearStatus,
            registry
                .clear_external_status_tracked(workspace_id, root_dir, Some(source))
                .await,
        ),
        HookCommand::AgentState {
            pane_id,
            workspace_id,
            root_dir,
            state,
        } => (
            ActionKind::SetAgentStatus,
            registry
                .set_agent_state_tracked(pane_id, workspace_id, root_dir, state)
                .await,
        ),
    };
    match outcome {
        Ok((workspace, true)) => {
            registry
                .record_action(Some(workspace), action, ActionOrigin::LocalHook)
                .await;
        }
        Ok((_, false)) => {}
        Err(error) => warn!(%error, "failed to apply external hook event"),
    }
}

async fn process_line(raw: &[u8], registry: &Registry) {
    match parse_hook_line(raw) {
        Ok(Some(command)) => apply(command, registry).await,
        Ok(None) => {}
        Err(rejection) => rejection.log(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_integration::ShellIntegration;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::ServerEvent;
    use std::collections::HashMap;
    use std::path::Path;
    use std::time::Duration;
    use tempfile::TempDir;
    use tokio::io::AsyncWriteExt;
    use tokio::sync::{broadcast, oneshot};

    fn test_registry(runtime_dir: &Path) -> Arc<Registry> {
        #[cfg(windows)]
        let supervisor = Supervisor::with_mode(IsolationMode::WindowsProcessTree);
        #[cfg(not(windows))]
        let supervisor = Supervisor::with_mode(IsolationMode::PgidFallback);
        let shell_integration = ShellIntegration::prepare(runtime_dir).unwrap();
        let (event_tx, _) = broadcast::channel(64);
        Arc::new(Registry::new(supervisor, shell_integration, event_tx))
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cleans_stale_socket_rejects_active_and_removes_on_shutdown() {
        use std::io::ErrorKind;

        let dir = TempDir::new().unwrap();
        let reg = test_registry(dir.path());
        let sock = dir.path().join("nested").join("events.sock");

        // A stale socket (no longer listening) can be removed and rebound.
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        drop(std::os::unix::net::UnixListener::bind(&sock).unwrap());
        // Confirm that the fixture has stopped accepting connections before rebinding.
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match IpcStream::connect(&sock).await {
                    Err(error) if error.kind() == ErrorKind::ConnectionRefused => break,
                    Err(error) => panic!("checking stale socket fixture: {error}"),
                    Ok(stream) => {
                        drop(stream);
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
            }
        })
        .await
        .expect("stale socket fixture still accepts connections");

        let hook = ExternalHookServer::bind(sock.clone(), Arc::clone(&reg))
            .await
            .unwrap();
        assert_eq!(hook.socket_path(), sock);

        // Active listener must reject a second bind with AddrInUse
        let err = ExternalHookServer::bind(sock.clone(), Arc::clone(&reg))
            .await
            .err()
            .expect("second bind should fail");
        assert_eq!(err.kind(), ErrorKind::AddrInUse);

        let (tx, rx) = oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            hook.serve(async {
                let _ = rx.await;
            })
            .await
            .unwrap();
        });

        let _ = tx.send(());
        handle.await.unwrap();
        assert!(
            !sock.exists(),
            "events socket should be removed on shutdown"
        );
    }

    #[test]
    fn parses_each_hook_kind_into_its_command() {
        let workspace_id = WorkspaceId::new();
        let pane_id = PaneId::new();
        let cases = [
            (
                format!(
                    r#"{{"source":"ci","label":"red","level":"error","detail":"d","workspace_id":"{workspace_id}"}}"#
                ),
                HookCommand::Publish {
                    workspace_id: Some(workspace_id),
                    root_dir: None,
                    source: "ci".into(),
                    level: StatusLevel::Error,
                    label: "red".into(),
                    detail: Some("d".into()),
                },
            ),
            (
                r#"{"kind":" Status ","source":"ci","label":"ok","root_dir":"/w"}"#.into(),
                HookCommand::Publish {
                    workspace_id: None,
                    root_dir: Some(PathBuf::from("/w")),
                    source: "ci".into(),
                    level: StatusLevel::Info,
                    label: "ok".into(),
                    detail: None,
                },
            ),
            (
                r#"{"kind":"clear_status","source":"ci"}"#.into(),
                HookCommand::Clear {
                    workspace_id: None,
                    root_dir: None,
                    source: "ci".into(),
                },
            ),
            (
                r#"{"kind":"CLEAR","source":"ci"}"#.into(),
                HookCommand::Clear {
                    workspace_id: None,
                    root_dir: None,
                    source: "ci".into(),
                },
            ),
            (
                format!(r#"{{"kind":"agent_state","state":"waiting","pane_id":"{pane_id}"}}"#),
                HookCommand::AgentState {
                    pane_id: Some(pane_id),
                    workspace_id: None,
                    root_dir: None,
                    state: AgentState::WaitingForApproval,
                },
            ),
        ];
        for (line, expected) in cases {
            let parsed = parse_hook_line(format!("  {line}\r\n").as_bytes());
            assert_eq!(parsed.unwrap(), Some(expected), "{line}");
        }
        assert!(matches!(parse_hook_line(b" \t\r\n"), Ok(None)));
        assert!(matches!(parse_hook_line(b""), Ok(None)));
    }

    #[test]
    fn status_source_sequence_hook_requires_explicit_scope() {
        for line in [
            r#"{"source":"ci","label":"ok","sequence":1}"#,
            r#"{"kind":"clear","source":"ci","publisher":{}}"#,
            r#"{"kind":"scoped_status","source":"ci","label":"ok"}"#,
            r#"{"kind":"clear_scoped_status","source":"ci","publisher":{"source_token":"private","sequence":2,"typo":1}}"#,
        ] {
            assert!(matches!(
                parse_hook_line(line.as_bytes()),
                Err(HookRejection::InvalidPublisher)
            ));
        }
        let event = parse_hook_line(br#"{"kind":"scoped_status","source":"ci","label":"ok","root_dir":"/w","publisher":{"source_token":"private","sequence":1}}"#).unwrap().unwrap();
        assert!(!format!("{event:?}").contains("private"));
        assert!(matches!(
            event,
            HookCommand::Scoped {
                content: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn rejects_each_invalid_hook_line_with_its_reason() {
        type Reason = fn(&HookRejection) -> bool;
        let cases: [(&[u8], Reason); 8] = [
            (b"\xff\xfe", |r| matches!(r, HookRejection::NonUtf8)),
            (b"{not json", |r| matches!(r, HookRejection::InvalidJson(_))),
            (br#"{"label":"x"}"#, |r| {
                matches!(r, HookRejection::StatusMissingSource)
            }),
            (br#"{"source":"ci"}"#, |r| {
                matches!(r, HookRejection::StatusMissingLabel)
            }),
            (br#"{"kind":"clear"}"#, |r| {
                matches!(r, HookRejection::ClearMissingSource)
            }),
            (br#"{"kind":"agent_state"}"#, |r| {
                matches!(r, HookRejection::AgentStateMissingState)
            }),
            (
                br#"{"kind":"agent_state","state":"Dancing"}"#,
                |r| matches!(r, HookRejection::UnknownAgentState(state) if state == "Dancing"),
            ),
            (
                br#"{"kind":" Reboot ","source":"ci"}"#,
                |r| matches!(r, HookRejection::UnknownKind(kind) if kind == "reboot"),
            ),
        ];
        for (line, expected) in cases {
            let rejection = parse_hook_line(line).unwrap_err();
            assert!(expected(&rejection), "{line:?} gave {rejection:?}");
        }
    }

    #[tokio::test]
    async fn ingests_valid_ndjson_and_discards_invalid_and_oversized_lines() {
        let dir = TempDir::new().unwrap();
        let reg = test_registry(dir.path());
        let ws_dir = dir.path().join("app");
        std::fs::create_dir_all(&ws_dir).unwrap();

        let ws = reg
            .create_workspace("app".to_string(), ws_dir.clone(), HashMap::new())
            .await
            .unwrap();
        let mut events = reg.subscribe_events();

        let sock = dir.path().join("events.sock");
        let hook = ExternalHookServer::bind(sock.clone(), Arc::clone(&reg))
            .await
            .unwrap();
        let (tx, rx) = oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            hook.serve(async {
                let _ = rx.await;
            })
            .await
            .unwrap();
        });

        let mut client = IpcStream::connect(&sock).await.unwrap();
        // 1. Invalid JSON line
        client.write_all(b"{not json\n").await.unwrap();
        // 2. Oversized line (> 64 KiB)
        let mut huge = vec![b'a'; MAX_LINE_BYTES + 1024];
        huge.push(b'\n');
        client.write_all(&huge).await.unwrap();
        // 3. Valid line omitting level (defaults to info)
        let valid_1 = format!(
            "{}\n",
            serde_json::json!({
                "root_dir": ws_dir,
                "source": "phrourion",
                "label": "clean"
            })
        );
        client.write_all(valid_1.as_bytes()).await.unwrap();
        // 4. Valid line with explicit level and no trailing newline until EOF
        let valid_2 = serde_json::json!({
            "workspace_id": ws.id,
            "source": "cassandra",
            "level": "error",
            "label": "retry 2/5",
            "detail": "timeout"
        })
        .to_string();
        client.write_all(valid_2.as_bytes()).await.unwrap();
        client.shutdown().await.unwrap();
        drop(client);

        let mut received = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), async {
            while received.len() < 2 {
                if let Ok(ServerEvent::ExternalStatusUpdated {
                    workspace_id,
                    status,
                }) = events.recv().await
                {
                    assert_eq!(workspace_id, ws.id);
                    received.push(status);
                }
            }
        })
        .await
        .expect("timed out waiting for external status events");

        assert_eq!(received[0].source, "phrourion");
        assert_eq!(received[0].level, StatusLevel::Info);
        assert_eq!(received[0].label, "clean");
        assert_eq!(received[1].source, "cassandra");
        assert_eq!(received[1].level, StatusLevel::Error);
        assert_eq!(received[1].label, "retry 2/5");
        assert_eq!(received[1].detail.as_deref(), Some("timeout"));

        let _ = tx.send(());
        handle.await.unwrap();
    }
}

#[cfg(all(test, unix))]
mod recovery_tests;
