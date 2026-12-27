//! Private supervised runner bridge. Only the supervisor owns the PTY and VT.
//! Each attachment has an independent stream, including during handoff.
use super::*;
use daedalus_proto::{CodecError, read_frame, write_frame};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::sync::OnceLock;
use std::time::SystemTime;
#[cfg(all(test, unix))]
use tokio::net::UnixStream;

pub trait Bridge: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static> Bridge for T {}
use tokio::task::JoinSet;

const IN_FLIGHT: usize = 32;

// Map monotonic timestamps onto a shared scale once per process. Using elapsed
// time at each RPC would break equality checks on the recovery cursor.
fn clock() -> &'static (Instant, SystemTime) {
    static CLOCK: OnceLock<(Instant, SystemTime)> = OnceLock::new();
    CLOCK.get_or_init(|| (Instant::now(), SystemTime::now()))
}

#[derive(Serialize, Deserialize)]
struct Timestamp(Option<SystemTime>);

impl From<Option<Instant>> for Timestamp {
    fn from(value: Option<Instant>) -> Self {
        let &(origin, wall) = clock();
        Self(value.and_then(|t| {
            if t >= origin {
                wall.checked_add(t - origin)
            } else {
                wall.checked_sub(origin - t)
            }
        }))
    }
}

impl From<Timestamp> for Option<Instant> {
    fn from(value: Timestamp) -> Self {
        let &(origin, wall) = clock();
        value.0.and_then(|t| match t.duration_since(wall) {
            Ok(delta) => origin.checked_add(delta),
            Err(err) => origin.checked_sub(err.duration()),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Activity {
    last_input: Timestamp,
    last_output: Timestamp,
    last_output_wall_ms: Option<u64>,
    agent_state: Option<AgentState>,
    last_line: Option<String>,
}

impl From<PaneActivity> for Activity {
    fn from(a: PaneActivity) -> Self {
        Self {
            last_input: a.last_input.into(),
            last_output: a.last_output.into(),
            last_output_wall_ms: a.last_output_wall_ms,
            agent_state: a.agent_state,
            last_line: a.last_line,
        }
    }
}

impl From<Activity> for PaneActivity {
    fn from(a: Activity) -> Self {
        Self {
            last_input: a.last_input.into(),
            last_output: a.last_output.into(),
            last_output_wall_ms: a.last_output_wall_ms,
            agent_state: a.agent_state,
            last_line: a.last_line,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Recovery {
    #[serde(default)]
    status: Option<daedalus_proto::PaneStatus>,
    failed: bool,
    cwd: Option<PathBuf>,
    history: Option<(Timestamp, String)>,
}

impl From<RecoveryUpdate> for Recovery {
    fn from(r: RecoveryUpdate) -> Self {
        Self {
            status: r.status,
            failed: r.failed,
            cwd: r.cwd,
            history: r.history.map(|(at, text)| (Some(at).into(), text)),
        }
    }
}

impl From<Recovery> for RecoveryUpdate {
    fn from(r: Recovery) -> Self {
        Self {
            status: r.status,
            failed: r.failed,
            cwd: r.cwd,
            history: r
                .history
                .and_then(|(at, text)| Option::<Instant>::from(at).map(|t| (t, text))),
        }
    }
}

// Keep both sides of each request together. Senders stay local and the wire
// has no command capable of closing the supervised job.
macro_rules! bridge {
    ($($name:ident { $($field:ident : $ty:ty),* } => $local:ty, $wire:ty;)*) => {
        #[derive(Serialize, Deserialize)]
        enum Request { $($name { $($field: $ty),* },)* }
        #[derive(Serialize, Deserialize)]
        enum Response { $($name($wire),)* }
        enum Pending { $($name(oneshot::Sender<$local>),)* }

        fn split(cmd: PaneCmd) -> Option<(Request, Pending)> {
            match cmd {
                $(PaneCmd::$name { $($field,)* reply } =>
                    Some((Request::$name { $($field: $field.into()),* }, Pending::$name(reply))),)*
                PaneCmd::Close { reply } => {
                    let _ = reply.send(false);
                    None
                }
            }
        }

        impl Request {
            async fn dispatch(self, pane: &PaneHandle, id: u64, replies: &mut JoinSet<(u64, Option<Response>)>) -> io::Result<()> {
                match self {
                    $(Request::$name { $($field),* } => {
                        let (reply, rx) = oneshot::channel();
                        pane.cmd_tx.send(PaneCmd::$name { $($field: $field.into(),)* reply })
                            .await.map_err(|_| io::ErrorKind::BrokenPipe)?;
                        replies.spawn(async move {
                            (id, rx.await.ok().map(|value| Response::$name(value.into())))
                        });
                    })*
                }
                Ok(())
            }
        }

        impl Pending {
            fn complete(self, response: Response) -> io::Result<()> {
                match (self, response) {
                    $((Pending::$name(reply), Response::$name(value)) => {
                        let _ = reply.send(value.into());
                    })*
                    _ => return Err(io::ErrorKind::InvalidData.into()),
                }
                Ok(())
            }
        }
    }
}

type InputResult = Result<(), ProtoError>;
type Change = Result<bool, ProtoError>;
type StateChange = Result<Option<bool>, ProtoError>;
type SearchResults = (usize, Vec<SearchMatch>);
type Summary = (PaneSummary, bool);

bridge! {
    Dispatch { generation:Option<Uuid>, request:Dispatch } => InputResult, InputResult;
    Generation {} => Result<Uuid,ProtoError>, Result<Uuid,ProtoError>;
    WaitingForPasteEcho {} => Change, Change;
    ShellGeneration {generation:Uuid} => Change, Change;
    ObservedTurn {turn:Uuid} => Result<ObservedTurn,ProtoError>, Result<ObservedTurn,ProtoError>;
    SendInput { data: Vec<u8> } => InputResult, InputResult;
    Paste { data: Vec<u8>, submit: bool, attended: bool } => InputResult, InputResult;
    Resize { session: Option<Uuid>, cols: u16, rows: u16 } => Change, Change;
    TakeResizeOwnership { session: Uuid } => bool, bool;
    Recovery { record: bool, captured: Timestamp } => RecoveryUpdate, Recovery;
    GetSnapshot {} => GridSnapshot, GridSnapshot;
    GetUpdates { after: Option<u64> } => TerminalUpdate, TerminalUpdate;
    GetScrollback { offset_from_bottom: usize, count: usize } => ScrollbackPage, ScrollbackPage;
    GetScrollbackAt { abs_row: u64, history_generation: u64, count: usize } => ScrollbackAt, ScrollbackAt;
    Search { query: String, case_sensitive: bool } => SearchResults, SearchResults;
    GetFailureTrace {} => Option<FailureTrace>, Option<FailureTrace>;
    SetPinned { pinned: bool } => Change, Change;
    GetSummary {} => Summary, Summary;
    GetCompletions {} => PaneCompletions, PaneCompletions;
    GetActivity {} => PaneActivity, Activity;
    SetAgentState { state: AgentState, require_live: bool } => StateChange, StateChange;
    VerifyStopped {} => bool, bool;
    GuardedInput { require_observed: bool, turn: Uuid, expected: AgentState, text: String, keys: Vec<String> } => InputResult, InputResult;
    AgentTurn { turn: Uuid, acknowledge: bool } => Change, Change;
    GetDetectionWindow {} => Option<String>, Option<String>;
    ExplainDetection {} => Option<String>, Option<String>;
}

#[derive(Serialize, Deserialize)]
enum Frame {
    Event(ServerEvent),
    Reply(u64, Option<Response>),
    Resync { retired: Vec<PaneId> },
}

impl Frame {
    // Lag can discard PaneExited. The supervisor retires its monitor before
    // publishing the exit, so no additional actor RPCs are needed here.
    fn resync(panes: &[PaneHandle]) -> Self {
        Self::Resync {
            retired: panes
                .iter()
                .filter(|pane| pane.monitor_root().is_none())
                .map(PaneHandle::id)
                .collect(),
        }
    }
}

/// Only the generation published on the public socket may mutate pane state.
/// Hold the read guard until enqueue so old and new input share one FIFO boundary.
pub type ActiveWorker = std::sync::Arc<tokio::sync::RwLock<Uuid>>;

/// Serve one daemon. The supervisor must retain its own handle across attachments.
pub async fn serve(
    stream: impl Bridge,
    panes: Vec<PaneHandle>,
    mut events: broadcast::Receiver<ServerEvent>,
    active: ActiveWorker,
    generation: Uuid,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut replies = JoinSet::new();
    let mut subscribed = true;
    loop {
        // A partial frame must survive intervening output events.
        let request = read_frame::<_, (u64, PaneId, Request)>(&mut reader);
        tokio::pin!(request);
        loop {
            let frame = tokio::select! {
                request = &mut request, if replies.len() < IN_FLIGHT => {
                    let Some((id, target, request)) = request.map_err(io::Error::other)? else {return Ok(())};
                    let pane = panes.iter().find(|p| p.id == target).ok_or(io::ErrorKind::InvalidData)?;
                    let current = active.read().await;
                    if *current != generation && !matches!(request, Request::GetSnapshot {} | Request::GetSummary {}) {
                        replies.spawn(async move { (id, None) });
                    } else {
                        request.dispatch(pane, id, &mut replies).await?;
                    }
                    break;
                }
                result = replies.join_next(), if !replies.is_empty() => {
                    let (id, response) = result.unwrap().map_err(io::Error::other)?;
                    Frame::Reply(id, response)
                }
                event = events.recv(), if subscribed => match event {
                    Ok(event) => Frame::Event(event),
                    Err(broadcast::error::RecvError::Lagged(_)) =>
                        Frame::resync(&panes),
                    Err(broadcast::error::RecvError::Closed) => {
                        subscribed = false;
                        continue;
                    }
                }
            };
            match write_frame(&mut writer, &frame).await {
                Err(CodecError::FrameTooLarge(_)) => {
                    let fallback = match frame {
                        Frame::Reply(id, _) => Frame::Reply(id, None),
                        Frame::Event(_) | Frame::Resync { .. } => Frame::resync(&panes),
                    };
                    write_frame(&mut writer, &fallback)
                        .await
                        .map_err(io::Error::other)?;
                }
                result => result.map_err(io::Error::other)?,
            }
        }
    }
}

/// Construct a proxy with no local process, PTY, or terminal parser.
pub fn attach(
    stream: impl Bridge,
    summaries: Vec<(PaneSummary, u32)>,
    events: broadcast::Sender<ServerEvent>,
) -> Vec<PaneHandle> {
    let (forward, commands) = mpsc::channel(128);
    let mut roots = HashMap::new();
    let mut handles = Vec::new();
    for (summary, pid) in summaries {
        let (cmd_tx, mut cmd_rx) = mpsc::channel(128);
        let root = MonitorRoot::new(pid);
        if matches!(summary.status, PaneStatus::Exited { .. }) {
            root.retire();
        }
        let handle = PaneHandle {
            #[cfg(windows)]
            codex_link: None,
            id: summary.id,
            owner: PaneOwner::new(summary.workspace_id, Default::default()),
            movable_shell: false,
            agent_launch_dir: None,
            exit: Default::default(),
            role: summary.role,
            monitor_root: Some(root.clone()),
            assignment: None,
            recovered: None,
            cmd_tx,
        };
        let id = summary.id;
        handles.push(handle);
        roots.insert(id, root);
        let send = forward.clone();
        tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                if send.send((id, cmd)).await.is_err() {
                    break;
                }
            }
        });
    }
    tokio::spawn(async move {
        if let Err(error) = relay(stream, commands, EventPublisher::new(events), &roots).await {
            tracing::warn!(%error, "lost supervised terminal connection");
        }
        for root in roots.values() {
            root.retire();
        }
    });
    handles
}

async fn relay(
    stream: impl Bridge,
    mut commands: mpsc::Receiver<(PaneId, PaneCmd)>,
    events: EventPublisher,
    roots: &HashMap<PaneId, MonitorRoot>,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(stream);
    // Keep draining events even while a large input frame fills the send buffer.
    // Only the two local futures share this table. Never hold it across I/O.
    let slots = tokio::sync::Semaphore::new(IN_FLIGHT);
    let pending = Mutex::new(HashMap::new());
    let send = async {
        let mut next = 0u64;
        while let Some((pane, cmd)) = commands.recv().await {
            let Some((request, reply)) = split(cmd) else {
                continue;
            };
            next = next.wrapping_add(1);
            let slot = slots.acquire().await.map_err(io::Error::other)?;
            pending.lock().unwrap().insert(next, (reply, slot));
            match write_frame(&mut writer, &(next, pane, request)).await {
                Err(CodecError::FrameTooLarge(_)) => {
                    pending.lock().unwrap().remove(&next);
                }
                result => result.map_err(io::Error::other)?,
            }
        }
        Ok(())
    };
    let receive = async {
        while let Some(frame) = read_frame::<_, Frame>(&mut reader)
            .await
            .map_err(io::Error::other)?
        {
            match frame {
                Frame::Resync { retired } => {
                    for id in retired {
                        if let Some(root) = roots.get(&id) {
                            root.retire();
                        }
                    }
                    for &pane_id in roots.keys() {
                        events.send(ServerEvent::ResyncRequired { pane_id });
                    }
                }
                Frame::Event(event) => {
                    if let ServerEvent::PaneExited { pane_id, .. } = &event
                        && let Some(root) = roots.get(pane_id)
                    {
                        root.retire();
                    }
                    events.send(event);
                }
                Frame::Reply(id, response) => {
                    let (reply, _slot) = pending
                        .lock()
                        .unwrap()
                        .remove(&id)
                        .ok_or(io::ErrorKind::InvalidData)?;
                    if let Some(response) = response {
                        reply.complete(response)?;
                    }
                }
            }
        }
        Ok(())
    };
    tokio::select! {
        result = send => result,
        result = receive => result,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::shell_integration::ShellLaunchSpec;
    use crate::supervisor::{IsolationMode, Supervisor};
    use tokio::time::{sleep, timeout};

    async fn wait_for(pane: &PaneHandle, text: &str) {
        while pane.search(text.into(), true).await.unwrap().1.is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn handoff_full_screen_attachments_share_one_runner_across_disconnect() {
        let dir = tempfile::TempDir::new().unwrap();
        let workspace = WorkspaceId::new();
        let id = PaneId::new();
        let spawned = Supervisor::with_mode(IsolationMode::PgidFallback)
            .spawn_pty(
                workspace,
                id,
                PaneRole::Runner,
                dir.path(),
                80,
                8,
                &ShellLaunchSpec {
                    direct: true,
                    program: "/bin/sh".into(),
                    args: vec![
                        "-c".into(),
                        "stty -echo && echo ready && exec /bin/cat".into(),
                    ],
                    extra_env: HashMap::new(),
                },
                &HashMap::new(),
            )
            .unwrap();
        let (events, _) = broadcast::channel(16);
        let owner = PaneHandle::spawn(
            workspace,
            id,
            PaneRole::Runner,
            80,
            8,
            spawned,
            events.clone(),
        );
        let pid = owner.root_pid().unwrap();
        let summary = owner.summary().await.unwrap();
        let active = ActiveWorker::default();
        let connect = |generation| {
            let (server, client) = UnixStream::pair().unwrap();
            let task = tokio::spawn(serve(
                server,
                vec![owner.clone()],
                events.subscribe(),
                active.clone(),
                generation,
            ));
            let (tx, rx) = broadcast::channel(16);
            (
                attach(client, vec![(summary.clone(), pid)], tx)
                    .pop()
                    .unwrap(),
                rx,
                task,
            )
        };
        let result = timeout(Duration::from_secs(10), async {
            let (first, _, old) = connect(Uuid::nil());
            wait_for(&first, "ready").await;
            first.resize(64, 5).await.unwrap();
            first.send_input(b"before\n1\n2\n3\n4\n5\n6\nend\n".to_vec()).await.unwrap();
            wait_for(&first, "end").await;
            let original = first.snapshot().await.unwrap();
            let candidate = Uuid::new_v4();
            let (second, mut rx, new) = connect(candidate);
            assert!(second.send_input(b"premature\n".to_vec()).await.is_err());
            assert_eq!(second.snapshot().await.unwrap(), original);
            *active.write().await = candidate;
            assert!(first.send_input(b"stale\n".to_vec()).await.is_err());
            assert!(!first.close_confirmed().await);
            drop(first);
            let _ = old.await.unwrap();
            assert_eq!(second.root_pid(), Some(pid));
            assert_eq!(second.summary().await.unwrap().cols, 64);
            let screen = second.snapshot().await.unwrap();
            assert_eq!(screen.pane_id, id);
            assert_eq!(screen.rows_data, original.rows_data);
            assert!(screen.scrollback_len > 0);
            let history = second.scrollback_page(1, 5).await.unwrap();
            let anchor = history.rows[0].abs_row;
            let page = second.scrollback_at(anchor, screen.history_generation, 5).await.unwrap();
            assert!(page.rows.iter().any(|r| r.abs_row == anchor));
            wait_for(&second, "before").await;
            second.paste_and_submit(b"after".to_vec()).await.unwrap();
            wait_for(&second, "after").await;
            while !matches!(rx.recv().await.unwrap(), ServerEvent::GridDelta(delta) if delta.pane_id == id) {}
            assert!(second.activity().await.unwrap().last_input.is_some());
            let saved = second.recovery(true, None).await.unwrap().history.unwrap().0;
            assert!(second.recovery(true, Some(saved)).await.unwrap().history.is_none());
            drop(second);
            let _ = new.await.unwrap();

            // Queue an exit and force it out of the ring before the next
            // bridge starts with the earlier, still-live summary.
            let (lag, queued) = broadcast::channel(1);
            owner.monitor_root().unwrap().retire();
            lag.send(ServerEvent::PaneExited { pane_id: id, exit_code: Some(0) }).unwrap();
            lag.send(ServerEvent::ResyncRequired { pane_id: id }).unwrap();
            let (server, client) = UnixStream::pair().unwrap();
            let bridge = tokio::spawn(serve(server, vec![owner.clone()], queued, active.clone(), candidate));
            let (tx, mut rx) = broadcast::channel(4);
            let proxy = attach(client, vec![(summary.clone(), pid)], tx).pop().unwrap();
            assert!(matches!(rx.recv().await.unwrap(), ServerEvent::ResyncRequired { pane_id } if pane_id == id));
            assert_eq!(proxy.root_pid(), None);
            drop(proxy);
            bridge.await.unwrap().unwrap();
        }).await;
        owner.close().await;
        result.unwrap();
    }
}
