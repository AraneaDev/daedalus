mod resize;

use super::{
    ActionRequest, ActionValue, Address, ClientError, DaemonClient, PaneId, ReadFormat,
    ResponsePayload, read, session_action,
};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    execute, queue,
    style::{Attribute, Print, SetAttribute},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use daedalus_proto::{CursorState, GridRow, actions_v2::TerminalUpdate};
use std::cell::Cell;
use std::io::{self, IsTerminal, Read, Write};
use tokio::{
    sync::{mpsc, oneshot},
    time::{self, Duration},
};
use uuid::Uuid;

pub(crate) fn check_tty() -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other(
            "pane attach requires a terminal on stdin and stdout",
        ));
    }
    Ok(())
}

pub(super) async fn execute(
    client: &mut DaemonClient,
    address: Address,
    read_only: bool,
    take_size: bool,
) -> Result<(), ClientError> {
    // Install signal handlers before changing terminal modes. Cancelling an
    // in-flight request ends the CLI connection, so no reply can be reused.
    let state = Session::default();
    let result = tokio::select! {
        biased;
        result = interrupted() => { result?; Err("Attach interrupted.".into()) }
        result = session(client, address, read_only, take_size, &state) => result,
    };
    result.map_err(|err: ClientError| {
        let mut message = err.to_string();
        message.retain(|c| !c.is_control());
        if state.outstanding.get() > 0 {
            message
                .push_str(" Terminal input delivery is uncertain. Check the pane before retrying.");
        }
        if let Some(id) = state.pane.get()
            && !err.is::<daedalus_proto::ProtoError>()
            && let Some(args) = &client.reconnect_args
            && let Some(destination) = client.destination
            && let Some(instance) = client.expected_instance
        {
            let mode = if read_only { " --read-only" } else { "" };
            let pin = format!("v1.{}.{instance}.{}.{}", destination.host(), id.0, destination.digest());
            message.push_str(&format!(
                "\nReconnect with\ndaedalus-ctl {args} --resume-attachment {pin} pane attach {}{mode}",
                id.0
            ));
        }
        Box::new(AttachError(message)) as ClientError
    })
}

// The CLI prints errors with Debug. Keep the command on a separate, directly
// reusable line without escaping the shell quotes or path separators.
struct AttachError(String);

impl std::fmt::Display for AttachError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::fmt::Debug for AttachError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for AttachError {}

#[derive(Default)]
struct Session {
    pane: Cell<Option<PaneId>>,
    outstanding: Cell<usize>,
    report: Cell<Option<(u16, u16)>>,
}

async fn session(
    client: &mut DaemonClient,
    address: Address,
    read_only: bool,
    take_size: bool,
    state: &Session,
) -> Result<(), ClientError> {
    let terminal = Terminal::enter()?;
    let (raw, bytes) = mpsc::channel(256);
    let (send, input) = mpsc::channel(256);
    let (stop, detached) = oneshot::channel();
    std::thread::Builder::new()
        .name("attach-input".into())
        .spawn(move || {
            let _ = stop.send(keyboard(&raw));
        })?;

    let keyboard = async {
        filter_input(bytes, send, &terminal, state, read_only).await?;
        detached.await??;
        Ok::<_, ClientError>(())
    };
    let connection = async {
        let ResponsePayload::Pong(info) =
            client.request(daedalus_proto::ClientMessage::Ping).await?
        else {
            return Err("Daemon did not answer the attachment check.".into());
        };
        let instance = info
            .daemon_epoch
            .ok_or("This daemon cannot verify attachment identity.")?;
        if client
            .expected_instance
            .is_some_and(|expected| expected != instance)
        {
            return Err("This pane belongs to another daemon instance.".into());
        }
        client.expected_instance = Some(instance);
        let (pane_id, _) = address.resolve(client).await?;
        state.pane.set(Some(pane_id));
        run(client, pane_id, take_size && !read_only, input, state).await
    };
    tokio::pin!(connection);
    tokio::select! {
        biased;
        result = keyboard => {
            result?;
            if state.outstanding.get() == 0 {
                return Ok(());
            }
            // Drain preceding keystrokes on a responsive connection. Ctrl+]
            // must still restore the terminal when a reply never arrives.
            match time::timeout(Duration::from_millis(150), connection).await {
                Ok(result) => result,
                Err(_) if state.outstanding.get() == 0 => Ok(()),
                Err(_) => Err("Detached before confirmation.".into()),
            }
        }
        result = &mut connection => result,
    }
}

#[cfg(unix)]
async fn interrupted() -> io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut quit = signal(SignalKind::quit())?;
    tokio::select! {
        _ = term.recv() => (),
        _ = hangup.recv() => (),
        _ = interrupt.recv() => (),
        _ = quit.recv() => (),
    }
    Ok(())
}

#[cfg(windows)]
async fn interrupted() -> io::Result<()> {
    use tokio::signal::windows;
    let mut close = windows::ctrl_close()?;
    let mut interrupt = windows::ctrl_c()?;
    let mut ctrl_break = windows::ctrl_break()?;
    tokio::select! {
        _ = close.recv() => (),
        _ = interrupt.recv() => (),
        _ = ctrl_break.recv() => (),
    }
    Ok(())
}

struct Terminal {
    reset_resize: Cell<bool>,
    query_deadline: std::time::Instant,
    #[cfg(windows)]
    _modes: [console::Mode; 2],
}

impl Terminal {
    fn enter() -> io::Result<Self> {
        #[cfg(windows)]
        let modes = [
            console::Mode::capture("CONIN$")?,
            console::Mode::capture("CONOUT$")?,
        ];
        terminal::enable_raw_mode()?;
        let guard = Self {
            reset_resize: Cell::new(false),
            query_deadline: std::time::Instant::now() + resize::TIMEOUT,
            #[cfg(windows)]
            _modes: modes,
        };
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            Hide,
            SetAttribute(Attribute::Reset)
        )?;
        execute!(io::stdout(), Print("\x1b[?2048$p"))?;
        Ok(guard)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.reset_resize.get() {
            let _ = execute!(io::stdout(), Print("\x1b[?2048l"));
        }
        #[cfg(unix)]
        let _ = terminal::disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            SetAttribute(Attribute::Reset),
            Show,
            LeaveAlternateScreen
        );
    }
}

// A Tokio stdin read can keep the runtime alive after disconnect until the
// next key. The CLI owns stdin until process exit, so use a separate thread.
fn keyboard(send: &mpsc::Sender<Vec<u8>>) -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let mut bytes = [0; 4096];
    loop {
        let n = match stdin.read(&mut bytes) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let end = bytes[..n]
            .iter()
            .position(|byte| *byte == 0x1d)
            .unwrap_or(n);
        if end != 0 {
            // Blocking here would prevent local detach during a large paste.
            send.try_send(bytes[..end].to_vec()).map_err(|_| {
                io::Error::other("Terminal input backlog exceeded. Some input was not sent.")
            })?;
        }
        if end < n {
            return Ok(());
        }
    }
}

// Filter independently of the daemon so stalled RPCs cannot delay detach,
// terminal negotiation or forwarding an ambiguous Escape key after timeout.
async fn filter_input(
    mut raw: mpsc::Receiver<Vec<u8>>,
    send: mpsc::Sender<Vec<u8>>,
    terminal: &Terminal,
    state: &Session,
    read_only: bool,
) -> io::Result<()> {
    let mut probe = resize::ResizeProbe::default();
    let mut querying = true;
    loop {
        let next = match probe.deadline {
            Some(deadline) => tokio::select! {
                biased;
                _ = time::sleep_until(deadline.into()) => Some(Vec::new()),
                chunk = raw.recv() => chunk,
            },
            None => raw.recv().await,
        };
        let keys = match next.as_deref() {
            Some(bytes) if !bytes.is_empty() => {
                let (size, keys) = probe.feed(bytes);
                if size.is_some() {
                    state.report.set(size);
                }
                if querying && let Some(mode) = probe.mode {
                    querying = false;
                    if mode == 2 && std::time::Instant::now() < terminal.query_deadline {
                        terminal.reset_resize.set(true);
                        execute!(io::stdout(), Print("\x1b[?2048h"))?;
                    }
                }
                keys
            }
            _ => probe.expire(),
        };
        if !read_only && !keys.is_empty() {
            send.try_send(keys).map_err(|_| {
                io::Error::other("Terminal input backlog exceeded. Some input was not sent.")
            })?;
            state.outstanding.set(state.outstanding.get() + 1);
        }
        if next.is_none() {
            return Ok(());
        }
    }
}

async fn send(
    client: &mut DaemonClient,
    session: Uuid,
    request: ActionRequest,
) -> Result<(), ClientError> {
    if let ActionValue::Rpc(reply) = session_action(client, request, Some(session)).await?
        && matches!(*reply, ResponsePayload::Ok)
    {
        return Ok(());
    }
    Err("Unexpected terminal action response.".into())
}

async fn run(
    client: &mut DaemonClient,
    pane_id: PaneId,
    mut owns_size: bool,
    mut input: mpsc::Receiver<Vec<u8>>,
    state: &Session,
) -> Result<(), ClientError> {
    let session = Uuid::new_v4();

    if owns_size {
        let request = ActionRequest::TakeResizeOwnership { pane_id };
        let reply = session_action(client, request, Some(session)).await?;
        if !matches!(reply, ActionValue::ResizeOwner { owner: Some(id) } if id == session) {
            return Err("Could not take terminal size ownership.".into());
        }
    }

    let mut tick = time::interval(Duration::from_millis(40));
    tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    let mut viewport = resize::Viewport::default();
    let mut after = None;
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            chunk = input.recv(), if after.is_some() => {
                let Some(data) = chunk else { return Ok(()) };
                send(client, session, ActionRequest::TerminalBytes { pane_id, data }).await?;
                state.outstanding.set(state.outstanding.get() - 1);
                continue;
            }
        }

        if let Some((cols, rows)) = viewport.update(terminal::size()?, state.report.take()) {
            if owns_size {
                let resize = ActionRequest::TerminalResize {
                    pane_id,
                    cols,
                    rows,
                };
                send(client, session, resize).await?;
            }

            after = None;
        }
        let request = ActionRequest::TerminalUpdates { pane_id, after };
        let ActionValue::Terminal(update) = session_action(client, request, Some(session)).await?
        else {
            return Err("Unexpected terminal update response.".into());
        };
        owns_size &= update.resize_owner == Some(session);
        after = Some(draw(
            pane_id,
            viewport.current.unwrap_or((80, 24)),
            after,
            update,
        )?);
    }
}

fn draw(
    pane_id: PaneId,
    viewport: (u16, u16),
    after: Option<u64>,
    update: TerminalUpdate,
) -> Result<u64, ClientError> {
    let mut output = io::stdout().lock();
    let mut seq = after;
    if let Some(snapshot) = update.snapshot {
        if snapshot.pane_id != pane_id {
            return Err("Unexpected pane snapshot.".into());
        }
        queue!(output, Clear(ClearType::All))?;
        paint(&mut output, viewport, snapshot.rows_data, snapshot.cursor)?;
        seq = Some(snapshot.seq);
    }
    for delta in update.deltas {
        if delta.pane_id != pane_id || seq.and_then(|n| n.checked_add(1)) != Some(delta.seq) {
            return Err("Unexpected pane delta.".into());
        }
        // A different viewer may resize the pane without changing our viewport.
        // Deleted rows are absent from dirty_rows.
        if delta.rows < viewport.1 {
            queue!(
                output,
                MoveTo(0, delta.rows),
                Clear(ClearType::FromCursorDown)
            )?;
        }
        paint(&mut output, viewport, delta.dirty_rows, delta.cursor)?;
        seq = Some(delta.seq);
    }
    output.flush()?;
    seq.ok_or_else(|| "Missing initial terminal snapshot.".into())
}

fn paint(
    output: &mut impl Write,
    (cols, rows): (u16, u16),
    data: Vec<GridRow>,
    cursor: CursorState,
) -> io::Result<()> {
    queue!(output, Hide)?;
    for mut row in data {
        if row.row_index >= rows {
            continue;
        }
        row.cells.truncate(usize::from(cols));
        if row.cells.last().is_some_and(|cell| cell.width > 1)
            && row.cells.len() == usize::from(cols)
        {
            row.cells.pop();
        }
        // Render only filtered cell text and locally generated SGR. Never
        // replay escape sequences, links or images supplied by the pane.
        let line = row.row_index;
        let text = read::render(&[row], false, ReadFormat::Ansi);
        queue!(
            output,
            MoveTo(0, line),
            Clear(ClearType::CurrentLine),
            Print(text.trim_end_matches('\n'))
        )?;
    }
    if cursor.visible && cursor.col < cols && cursor.row < rows {
        queue!(output, MoveTo(cursor.col, cursor.row), Show)?;
    }
    Ok(())
}

#[test]
#[cfg(unix)]
fn attach_filters_pane_control_sequences() {
    let row = GridRow {
        images: vec![],
        links: vec![],
        wraps: false,
        wrap_column: None,
        row_index: 0,
        abs_row: 0,
        cells: vec![daedalus_proto::Cell {
            text: "\x1b]52;c;secret\x07\u{9b}2J\n".into(),
            ..Default::default()
        }],
    };
    let mut output = Vec::new();
    paint(&mut output, (80, 24), vec![row], CursorState::default()).unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.ends_with("]52;c;secret2J"));
    assert!(!text.contains("\x1b]"));
}

// Crossterm opens these same devices and may enable ANSI processing on
// output. Its Windows raw mode reset would always enable line input and echo.
#[cfg(windows)]
mod console {
    use std::{fs::File, io, os::windows::io::AsRawHandle};
    use windows_sys::Win32::System::Console::{GetConsoleMode, SetConsoleMode};

    pub(super) struct Mode {
        device: File,
        flags: u32,
    }

    impl Mode {
        pub(super) fn capture(name: &str) -> io::Result<Self> {
            let device = File::options().read(true).write(true).open(name)?;
            let mut flags = 0;
            // SAFETY: the File owns the live handle and flags is writable.
            if unsafe { GetConsoleMode(device.as_raw_handle(), &mut flags) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { device, flags })
        }

        fn set(&self, flags: u32) -> io::Result<()> {
            // SAFETY: the device owns the handle for the duration of this call.
            if unsafe { SetConsoleMode(self.device.as_raw_handle(), flags) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    impl Drop for Mode {
        fn drop(&mut self) {
            let _ = self.set(self.flags);
        }
    }

    #[test]
    fn attach_restores_nondefault_console_modes() {
        use std::{os::windows::process::CommandExt, process::Command};
        use windows_sys::Win32::System::Console::{
            ENABLE_ECHO_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        };
        const CHILD: &str = "DAEDALUS_TEST_ATTACH_CONSOLE";
        if std::env::var_os(CHILD).is_none() {
            // Use an isolated console even when the test runner has none.
            let output = Command::new(std::env::current_exe().unwrap())
                .arg("attach_restores_nondefault_console_modes")
                .env(CHILD, "1")
                .creation_flags(0x10) // CREATE_NEW_CONSOLE
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            return;
        }
        let input = Mode::capture("CONIN$").unwrap();
        let output = Mode::capture("CONOUT$").unwrap();
        let before_input = input.flags & !ENABLE_ECHO_INPUT;
        let before_output = output.flags & !ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        input.set(before_input).unwrap();
        output.set(before_output).unwrap();
        drop(super::Terminal::enter().unwrap());
        assert_eq!(Mode::capture("CONIN$").unwrap().flags, before_input);
        assert_eq!(Mode::capture("CONOUT$").unwrap().flags, before_output);
    }
}
