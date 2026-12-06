use crate::accept_backoff::AcceptBackoff;
use crate::registry::Registry;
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
            _ = wait_for_stop(&mut stop) => break,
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

async fn wait_for_stop(stop: &mut watch::Receiver<bool>) {
    while !*stop.borrow() {
        if stop.changed().await.is_err() {
            break;
        }
    }
}

async fn process_line(raw: &[u8], registry: &Registry) {
    let trimmed = std::str::from_utf8(raw)
        .ok()
        .map(|s| s.trim_matches(|c: char| c.is_ascii_whitespace()));
    let Some(line) = trimmed else {
        warn!("ignoring non-UTF-8 external status line");
        return;
    };
    if line.is_empty() {
        return;
    }

    let ingest: HookEventIngest = match serde_json::from_str(line) {
        Ok(parsed) => parsed,
        Err(e) => {
            warn!(error = %e, "ignoring invalid external hook JSON line");
            return;
        }
    };

    let (action, outcome) = match ingest.kind.trim().to_ascii_lowercase().as_str() {
        "status" => {
            let Some(source) = ingest.source else {
                warn!("ignoring status hook event missing 'source'");
                return;
            };
            let Some(label) = ingest.label else {
                warn!("ignoring status hook event missing 'label'");
                return;
            };
            (
                ActionKind::PublishStatus,
                registry
                    .publish_external_status_tracked(
                        ingest.workspace_id,
                        ingest.root_dir,
                        source,
                        ingest.level,
                        label,
                        ingest.detail,
                    )
                    .await
                    .map(|(_, workspace, committed)| (workspace, committed)),
            )
        }
        "clear_status" | "clear" => {
            let Some(source) = ingest.source else {
                warn!("ignoring clear_status hook event missing 'source'");
                return;
            };
            (
                ActionKind::ClearStatus,
                registry
                    .clear_external_status_tracked(
                        ingest.workspace_id,
                        ingest.root_dir,
                        Some(source),
                    )
                    .await,
            )
        }
        "agent_state" => {
            let Some(raw_state) = ingest.state.as_deref() else {
                warn!("ignoring agent_state hook event missing 'state'");
                return;
            };
            let Some(state) = AgentState::from_cli_name(raw_state) else {
                warn!(state = %raw_state, "ignoring agent_state hook event with unknown state");
                return;
            };
            (
                ActionKind::SetAgentStatus,
                registry
                    .set_agent_state_tracked(
                        ingest.pane_id,
                        ingest.workspace_id,
                        ingest.root_dir,
                        state,
                    )
                    .await,
            )
        }
        other => {
            warn!(kind = %other, "ignoring unknown external hook event kind");
            return;
        }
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
