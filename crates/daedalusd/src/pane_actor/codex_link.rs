//! A PowerShell pane explicitly offers a private Codex session. Never send
//! guarded messages over the console, even when the pipe fails mid-request.
use super::*;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;

#[derive(Debug, Clone, Default)]
pub(super) struct Link(Arc<Mutex<Option<Session>>>);

#[derive(Debug)]
struct Session {
    generation: Uuid,
    requests: mpsc::Sender<Request>,
    state: watch::Receiver<Option<(Uuid, ObservedTurn)>>,
}

struct Request {
    turn: Uuid,
    text: String,
    reply: oneshot::Sender<Result<(), ProtoError>>,
}

fn unavailable() -> ProtoError {
    ProtoError::InvalidRequest("Open Connect-DaedalusCodex in this PowerShell 7.5+ pane first. Check the pane before retrying a disconnected request.".into())
}

#[cfg(windows)]
fn connect(
    root: &MonitorRoot,
) -> Result<tokio::net::windows::named_pipe::NamedPipeClient, ProtoError> {
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::ClientOptions;
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    let pid = root.live_pid().ok_or_else(unavailable)?;
    let pipe = ClientOptions::new()
        .open(format!(
            r"\\.\pipe\daedalus-codex-{}-{pid}",
            std::process::id()
        ))
        .map_err(|_| unavailable())?;
    let mut server = 0;
    // SAFETY: pipe owns a live handle and server is a writable DWORD.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } == 0
        || server != pid
        || !root.is_current()
    {
        return Err(unavailable());
    }
    Ok(pipe)
}

impl Link {
    #[cfg(windows)]
    pub(super) async fn start(
        &self,
        root: &MonitorRoot,
        generation: Uuid,
    ) -> Result<(), ProtoError> {
        self.attach(connect(root)?, root.clone(), generation).await
    }

    async fn attach(
        &self,
        mut pipe: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
        root: MonitorRoot,
        generation: Uuid,
    ) -> Result<(), ProtoError> {
        if self
            .0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| !s.requests.is_closed())
        {
            return Err(unavailable());
        }
        pipe.write_all(b"codex-v1\n")
            .await
            .map_err(|_| unavailable())?;
        if pipe.read_u8().await.ok() != Some(b'R') || !root.is_current() {
            return Err(unavailable());
        }
        let (requests, mut incoming) = mpsc::channel::<Request>(1);
        let (progress, state) = watch::channel(None);

        let mut slot = self.0.lock().unwrap();
        if slot.as_ref().is_some_and(|s| !s.requests.is_closed()) {
            return Err(unavailable());
        }
        *slot = Some(Session {
            generation,
            requests,
            state,
        });
        tokio::spawn(async move {
            let mut active = None;
            loop {
                tokio::select! {
                    biased;
                    result = pipe.read_u8() => {
                        let Some(id) = active.take() else { break };
                        match result {
                            Ok(b'C') => progress.send_replace(Some((id, ObservedTurn::Complete))),
                            Ok(b'B') => progress.send_replace(Some((id, ObservedTurn::Blocked))),
                            _ => break,
                        };
                    }
                    next = incoming.recv() => {
                        let Some(Request { turn, text, reply }) = next else {break};
                        if !root.is_current() { break; }
                        if active.is_some() || reply.is_closed() {
                            let _ = reply.send(Err(unavailable()));
                            continue;
                        }
                        let mut data = serde_json::to_vec(&text).expect("JSON string");
                        data.push(b'\n');
                        let accepted = async {
                            pipe.write_all(&data).await?;
                            pipe.read_u8().await
                        };
                        if !matches!(tokio::time::timeout(Duration::from_secs(10), accepted).await, Ok(Ok(b'A'))) {
                            break;
                        }
                        active = Some(turn);
                        progress.send_replace(Some((turn, ObservedTurn::Pending)));
                        let _ = reply.send(Ok(()));
                    }
                }
            }
        });
        Ok(())
    }

    pub(super) fn live(&self, generation: Uuid) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.generation == generation && !s.requests.is_closed())
    }

    pub(super) async fn send(
        &self,
        generation: Uuid,
        turn: Uuid,
        expected: AgentState,
        text: String,
        keys: &[String],
    ) -> Result<(), ProtoError> {
        if expected != AgentState::Idle || !(keys.is_empty() || matches!(keys,[k] if k == "enter"))
        {
            return Err(ProtoError::InvalidRequest(
                "Use idle and plain text for a linked Codex session.".into(),
            ));
        }
        crate::agent_nudge::guard::checked_prompt(&text, keys, true)?;
        let (reply, result) = oneshot::channel();
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .filter(|s| s.generation == generation)
            .ok_or_else(unavailable)?
            .requests
            .try_send(Request { turn, text, reply })
            .map_err(|_| unavailable())?;
        result.await.map_err(|_| unavailable())?
    }

    pub(super) fn observed(&self, turn: Uuid) -> ObservedTurn {
        let slot = self.0.lock().unwrap();
        if let Some(session) = slot.as_ref()
            && let Some((id, state)) = *session.state.borrow()
            && id == turn
            && (state != ObservedTurn::Pending || !session.requests.is_closed())
        {
            return state;
        }
        ObservedTurn::Replaced
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, BufReader, duplex};

    #[tokio::test]
    async fn codex_link_rejects_stale_busy_and_disconnected_requests() {
        tokio::time::timeout(Duration::from_secs(5), async {
            let root = MonitorRoot::new(std::process::id());
            let link = Link::default();
            let id = Uuid::new_v4();
            let turn = Uuid::new_v4();
            let (client, peer) = duplex(1024);
            let mut reader = BufReader::new(peer);
            let mut line = String::new();
            let hello = async {
                reader.read_line(&mut line).await.unwrap();
                assert_eq!(line, "codex-v1\n");
                reader.write_all(b"R").await.unwrap();
            };
            let (start, ()) = tokio::join!(link.attach(client, root.clone(), id), hello);
            start.unwrap();
            assert!(link.live(id));
            let send = |session, turn| {
                link.send(session, turn, AgentState::Idle, "literal\nλ".into(), &[])
            };
            assert!(send(Uuid::new_v4(), turn).await.is_err());
            assert!(
                link.send(id, turn, AgentState::Thinking, "busy".into(), &[])
                    .await
                    .is_err()
            );
            assert!(
                link.send(id, turn, AgentState::Idle, "key".into(), &["left".into()])
                    .await
                    .is_err()
            );
            let accept = async {
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                assert_eq!(serde_json::from_str::<String>(&line).unwrap(), "literal\nλ");
                reader.write_all(b"A").await.unwrap();
            };
            let (sent, ()) = tokio::join!(send(id, turn), accept);
            sent.unwrap();
            assert_eq!(link.observed(turn), ObservedTurn::Pending);
            assert!(send(id, Uuid::new_v4()).await.is_err());
            reader.write_all(b"C").await.unwrap();
            while link.observed(turn) == ObservedTurn::Pending {
                tokio::task::yield_now().await;
            }
            assert_eq!(link.observed(turn), ObservedTurn::Complete);
            assert_eq!(link.observed(Uuid::new_v4()), ObservedTurn::Replaced);
            drop(reader);
            while link.live(id) {
                tokio::task::yield_now().await;
            }
            assert!(send(id, Uuid::new_v4()).await.is_err());
            assert_eq!(link.observed(turn), ObservedTurn::Complete);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn codex_link_retired_pane_cannot_publish_or_send() {
        let root = MonitorRoot::new(std::process::id());
        let link = Link::default();
        let id = Uuid::new_v4();
        let (client, mut peer) = duplex(64);
        peer.write_all(b"R").await.unwrap();
        link.attach(client, root.clone(), id).await.unwrap();
        root.retire();
        assert!(
            link.send(id, Uuid::new_v4(), AgentState::Idle, "removed".into(), &[])
                .await
                .is_err()
        );
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes, b"codex-v1\n");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn codex_link_native_powershell_handshake_and_turn() {
        use std::{path::Path, process::Stdio};
        use tokio::process::Command;

        tokio::time::timeout(Duration::from_secs(45), async {
            let fixture =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/tests/codex-link.ps1");
            let mut child = Command::new("pwsh")
                .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
                .arg(fixture)
                .arg("-Serve")
                .env("DAEDALUS_HOST_PID", std::process::id().to_string())
                .kill_on_drop(true)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let root = MonitorRoot::new(child.id().unwrap());
            let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
            while !lines
                .next_line()
                .await
                .unwrap()
                .expect("PowerShell closed before offering the link")
                .contains("Waiting for a Codex alias")
            {}
            let link = Link::default();
            let id = Uuid::new_v4();
            link.start(&root, id).await.unwrap();
            let turn = Uuid::new_v4();
            link.send(id, turn, AgentState::Idle, "literal $(exit 1)".into(), &[])
                .await
                .unwrap();
            while link.observed(turn) == ObservedTurn::Pending {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(link.observed(turn), ObservedTurn::Complete);
            drop(link);
            assert!(child.wait().await.unwrap().success());
            let mut rendered = false;
            while let Some(line) = lines.next_line().await.unwrap() {
                rendered |= line.contains("answer");
            }
            assert!(rendered);
        })
        .await
        .unwrap();
    }
}
