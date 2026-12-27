use crate::client::{ClientError, DaemonClient, Destination};
use daedalus_proto::{
    ClientMessage, JobKey, JobPage, JobRequest, PaneId, ResponsePayload, WorkspaceId,
};
use regex::bytes::Regex;
#[cfg(unix)]
use std::os::fd::AsFd as OutputHandle;
#[cfg(windows)]
use std::os::windows::io::AsHandle as OutputHandle;
use std::{
    fmt,
    io::{self, Write},
    str::FromStr,
    time::Duration,
};
use uuid::Uuid;

#[derive(Debug)]
pub(crate) struct Exit(pub i32);

impl std::fmt::Display for Exit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Job exited with status {}", self.0)
    }
}

impl std::error::Error for Exit {}

#[derive(Debug, clap::Subcommand)]
pub(crate) enum JobAction {
    /// Stream a new command and return its exit status.
    Run {
        workspace: Uuid,
        /// Print a job ID and disconnect immediately.
        #[arg(long)]
        background: bool,
        /// Forget a foreground job after streaming all its output.
        #[arg(long, conflicts_with = "background")]
        remove: bool,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// Wait for exit or a condition. A timeout returns 124 and leaves the job alone.
    Wait {
        id: JobId,
        #[arg(long, group = "condition")]
        text: Option<String>,
        #[arg(long, group = "condition")]
        regex: Option<String>,
        /// Print the next turn number after the initial reading.
        #[arg(long, group = "condition")]
        next_turn: bool,
        #[arg(long)]
        timeout_seconds: Option<u32>,
    },
    /// Replay retained bytes and follow to exit.
    Collect {
        id: JobId,
        /// Forget the finished job after writing its output.
        #[arg(long)]
        remove: bool,
    },
    /// Stop the process and keep its output available for collection.
    Interrupt { id: JobId },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct JobId(JobKey, Destination);

impl JobAction {
    pub(crate) fn destination(&self) -> Option<Destination> {
        match self {
            Self::Run { .. } => None,
            Self::Wait { id, .. } | Self::Collect { id, .. } | Self::Interrupt { id } => Some(id.1),
        }
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let JobKey {
            instance,
            job,
            pane,
        } = self.0;
        write!(
            f,
            "v1.{}.{instance}.{job}.{}.{}",
            self.1.host(),
            pane.0,
            self.1.digest()
        )
    }
}

impl FromStr for JobId {
    type Err = &'static str;
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let mut parts = raw.split('.');
        let invalid = "expected a v1 job ID from job run";
        if parts.next() != Some("v1") {
            return Err(invalid);
        }
        let host = parts.next().ok_or(invalid)?;
        let mut uuid = || {
            parts
                .next()
                .and_then(|part| part.parse().ok())
                .ok_or(invalid)
        };
        let key = JobKey {
            instance: uuid()?,
            job: uuid()?,
            pane: PaneId(uuid()?),
        };
        let destination = Destination::parse(host, parts.next().ok_or(invalid)?).ok_or(invalid)?;
        if parts.next().is_some() {
            return Err(invalid);
        }
        Ok(Self(key, destination))
    }
}

enum Mode {
    PrintId,
    Stream,
    Exit,
    Pattern(Regex),
    NextTurn,
}

pub(crate) async fn execute(
    client: &mut DaemonClient,
    action: JobAction,
) -> Result<(), ClientError> {
    match dispatch(client, action).await {
        Err(err) if !err.is::<Exit>() => {
            let _ = diagnostic(format!("Error: {err}")).await;
            Err(Exit(1).into())
        }
        other => other,
    }
}

pub(crate) async fn timed_out() -> i32 {
    let _ = diagnostic("Timed out waiting for the job.").await;
    124
}

async fn dispatch(client: &mut DaemonClient, action: JobAction) -> Result<(), ClientError> {
    // Register before launch so a Ctrl-C while Run is in flight can still
    // report the returned ID. Never retry a launch after losing its reply.
    let interrupted = tokio::signal::ctrl_c();
    tokio::pin!(interrupted);
    let pong = tokio::select! {
        biased;
        signal = &mut interrupted => {
            signal?;
            return Err(Exit(130).into());
        }
        reply = client.request(ClientMessage::Ping) => reply?,
    };
    let ResponsePayload::Pong(info) = pong else {
        return Err("Daemon did not answer the job capability check.".into());
    };
    let Some(instance) = info.daemon_epoch.filter(|_| info.jobs_supported) else {
        return Err("This daemon does not support jobs on this connection.".into());
    };
    let destination = client.destination.ok_or("Missing job destination.")?;
    let foreground = matches!(
        action,
        JobAction::Run {
            background: false,
            ..
        }
    );
    let (id, mode, remove) = match action {
        JobAction::Run {
            workspace,
            argv,
            background,
            remove,
        } => {
            let run = JobRequest::Run {
                workspace: WorkspaceId(workspace),
                argv,
            };
            let (cancelled, reply) = {
                let launch = client.request(ClientMessage::Job(run));
                tokio::pin!(launch);
                tokio::select! {
                    biased;
                    result = &mut launch => (false, Some(result)),
                    signal = &mut interrupted => {
                        signal?;
                        (true, tokio::time::timeout(Duration::from_millis(500), launch).await.ok())
                    }
                }
            };
            if cancelled {
                if let Some(Ok(ResponsePayload::JobStarted(key))) = reply
                    && key.instance == instance
                {
                    recover(client, JobId(key, destination)).await;
                } else {
                    let _ = diagnostic("Job start outcome unknown. Verify before retrying.").await;
                }
                return Err(Exit(130).into());
            }
            let reply = reply.expect("completed launch").map_err(|err| {
                format!("Job start failed or unconfirmed. Verify before retrying. {err}")
            })?;
            let ResponsePayload::JobStarted(key) = reply else {
                return Err("Job start unconfirmed. Verify before retrying.".into());
            };
            let id = JobId(key, destination);
            if key.instance != instance {
                return Err("Job started on an unexpected daemon instance.".into());
            }
            (
                id,
                if background {
                    Mode::PrintId
                } else {
                    Mode::Stream
                },
                remove,
            )
        }
        JobAction::Collect { id, remove } => (id, Mode::Stream, remove),
        JobAction::Interrupt { id } => {
            verify(id, instance)?;
            return acknowledge(client, JobRequest::Interrupt(id.0), &mut interrupted).await;
        }
        JobAction::Wait {
            id,
            text,
            regex,
            next_turn,
            ..
        } => {
            let mode = if let Some(text) = text {
                Mode::Pattern(Regex::new(&regex::escape(&text))?)
            } else if let Some(pattern) = regex {
                Mode::Pattern(
                    Regex::new(&pattern).map_err(|error| format!("Invalid regex. {error}"))?,
                )
            } else if next_turn {
                Mode::NextTurn
            } else {
                Mode::Exit
            };
            (id, mode, false)
        }
    };
    verify(id, instance)?;
    let result = tokio::select! {
        biased;
        signal = &mut interrupted => {
            signal?;
            recover(client, id).await;
            return Err(Exit(130).into());
        }
        result = follow(client, id, mode) => result,
    };
    if result.is_err() {
        recover(client, id).await;
    }
    let (code, complete) = result?;
    if remove && (!foreground || complete) {
        if let Err(error) = acknowledge(client, JobRequest::Remove(id.0), &mut interrupted).await {
            if foreground {
                let _ = diagnostic(id).await;
            }
            return Err(error);
        }
    } else if foreground {
        let _ = diagnostic(id).await;
    }
    #[cfg(not(windows))]
    if u8::try_from(code).is_err() {
        let _ = diagnostic(format!(
            "Job exit status {code} cannot be represented here. Returning 1."
        ))
        .await;
        return Err(Exit(1).into());
    }
    if code == 0 {
        Ok(())
    } else {
        Err(Exit(code).into())
    }
}

fn verify(id: JobId, instance: Uuid) -> Result<(), ClientError> {
    if id.0.instance != instance {
        return Err("This job belongs to another daemon instance.".into());
    }
    Ok(())
}

async fn acknowledge(
    client: &mut DaemonClient,
    request: JobRequest,
    interrupted: impl Future<Output = io::Result<()>>,
) -> Result<(), ClientError> {
    let reply = tokio::select! {
        biased;
        signal = interrupted => {
            signal?;
            let _ = diagnostic("Job operation outcome unknown. Check the job before retrying.").await;
            return Err(Exit(130).into());
        }
        reply = client.request(ClientMessage::Job(request)) => reply?,
    };
    match reply {
        ResponsePayload::Ok => Ok(()),
        other => Err(crate::unexpected_response(other)),
    }
}

async fn recover(client: &DaemonClient, id: JobId) {
    let message = if let Some(args) = &client.reconnect_args {
        format!("Resume with\ndaedalus-ctl {args} job collect {id}")
    } else {
        format!("Resume on the same daemon with job collect {id}")
    };
    let _ = diagnostic(message).await;
}

// stderr can point at the same undrained pipe as stdout (2>&1).
async fn diagnostic(message: impl fmt::Display) -> io::Result<()> {
    tokio::time::timeout(
        Duration::from_millis(250),
        Output::new(io::stderr()).write(format!("{message}\n").into_bytes()),
    )
    .await?
}

// A pipe reader may stop consuming at any time. A detached thread using a
// separate handle keeps both Tokio shutdown and Rust stdout cleanup independent
// of that reader. Await each write before reading more or removing a job.
type WriteRequest = (Vec<u8>, tokio::sync::oneshot::Sender<io::Result<()>>);
struct Output<T> {
    stream: T,
    writer: Option<std::sync::mpsc::Sender<WriteRequest>>,
}

impl<T: OutputHandle> Output<T> {
    fn new(stream: T) -> Self {
        Self {
            stream,
            writer: None,
        }
    }

    async fn write(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        if self.writer.is_none() {
            #[cfg(unix)]
            let handle = self.stream.as_fd().try_clone_to_owned()?;
            #[cfg(windows)]
            let handle = self.stream.as_handle().try_clone_to_owned()?;
            let mut file = std::fs::File::from(handle);
            let (tx, rx) = std::sync::mpsc::channel::<WriteRequest>();
            std::thread::Builder::new().spawn(move || {
                for (bytes, done) in rx {
                    let result = file.write_all(&bytes).and_then(|_| file.flush());
                    if done.send(result).is_err() {
                        break;
                    }
                }
            })?;
            self.writer = Some(tx);
        }
        let (done, result) = tokio::sync::oneshot::channel();
        self.writer
            .as_ref()
            .unwrap()
            .send((bytes, done))
            .map_err(|_| io::Error::other("Output writer stopped."))?;
        result.await.map_err(io::Error::other)?
    }
}

async fn follow(
    client: &mut DaemonClient,
    id: JobId,
    mode: Mode,
) -> Result<(i32, bool), ClientError> {
    let mut output = Output::new(io::stdout());
    if matches!(mode, Mode::PrintId) {
        output.write(format!("{id}\n").into_bytes()).await?;
        return Ok((0, true));
    }
    let key = id.0;
    const WINDOW: usize = 1 << 20;
    let mut window = Vec::new();
    let mut initial_turn = None;
    let mut after = 0;
    let mut complete = true;
    loop {
        let reply = client
            .request(ClientMessage::Job(JobRequest::Read { key, after }))
            .await?;
        let ResponsePayload::JobPage(JobPage {
            next,
            bytes,
            truncated,
            exit,
            turn,
        }) = reply
        else {
            return Err(crate::unexpected_response(reply));
        };
        let expected = after
            .checked_add(bytes.len() as u64)
            .ok_or("Invalid job offset.")?;
        if next < expected || (next > expected) != truncated {
            return Err("Invalid job offset.".into());
        }
        if truncated {
            complete = false;
            diagnostic(format!(
                "Job output truncated. Missing {} bytes.",
                next - expected
            ))
            .await?;
            window.clear();
        }
        let empty = bytes.is_empty();
        match &mode {
            Mode::Stream if !bytes.is_empty() => {
                output.write(bytes).await?;
            }
            Mode::Pattern(pattern) if !bytes.is_empty() || after == 0 => {
                window.extend_from_slice(&bytes);
                window.drain(..window.len().saturating_sub(WINDOW));
                if pattern.is_match(&window) {
                    return Ok((0, true));
                }
            }
            Mode::NextTurn if turn > *initial_turn.get_or_insert(turn) => {
                let next_turn = initial_turn.unwrap() + 1;
                output.write(format!("{next_turn}\n").into_bytes()).await?;
                return Ok((0, true));
            }
            _ => {}
        }
        if let Some(status) = exit {
            if matches!(mode, Mode::NextTurn | Mode::Pattern(_)) {
                return Err("Job ended before the wait condition was met.".into());
            }
            return Ok((status.unwrap_or(1), complete));
        }
        after = next;
        if empty {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}
