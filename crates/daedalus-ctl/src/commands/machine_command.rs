use crate::client::{ClientError, DaemonClient};
use daedalus_proto::{ClientMessage, ResponsePayload, rpc::MachineCommand};
use std::io::{self, IsTerminal, Write};
use std::time::Duration;

#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// Stream binary input and output without a PTY. Review via the controlling terminal.
    #[arg(long)]
    pub(crate) stream: bool,
    /// Expected machine ID from the target server's private policy.
    #[arg(long)]
    machine: String,
    /// Absolute working directory on the target. Windows targets require a drive-qualified path.
    #[arg(long, default_value = "/")]
    directory: String,
    #[arg(long,default_value_t=15,value_parser=clap::value_parser!(u32).range(1..=60))]
    timeout_seconds: u32,
    /// Absolute executable and literal arguments after --. Use a native .exe on Windows.
    #[arg(last = true, required = true)]
    argv: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct Exit(pub u8);
impl std::fmt::Display for Exit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "command exited with status {}", self.0)
    }
}
impl std::error::Error for Exit {}

pub(crate) async fn execute(
    client: &mut DaemonClient,
    options: Options,
) -> Result<(), ClientError> {
    if !options.stream && (!io::stdin().is_terminal() || !io::stderr().is_terminal()) {
        return Err("Machine commands require an interactive terminal for review.".into());
    }
    let requested = MachineCommand {
        machine: options.machine,
        directory: options.directory,
        argv: options.argv,
        timeout_seconds: options.timeout_seconds,
    };
    if options.stream {
        return tokio::select! {
            biased;
            _ = tokio::signal::ctrl_c() => Err(Exit(130).into()),
            result = stream(client, requested) => match result {
                Err(error) if !error.is::<Exit>() => {
                    review_error(format!("{error}\n").into_bytes()).await;
                    Err(Exit(1).into())
                }
                result => result,
            },
        };
    }
    let ResponsePayload::MachineCommandReview { command, challenge } = client
        .request(ClientMessage::ReviewMachineCommand(requested.clone()))
        .await?
    else {
        return Err("Expected command review.".into());
    };
    if command != requested {
        return Err("Command review did not match request.".into());
    }
    eprintln!(
        "Run once as the daemon account on machine {:?}.\nDirectory {:?}\nTimeout {} seconds\nargv {:?}",
        command.machine, command.directory, command.timeout_seconds, command.argv
    );
    eprint!("Type {} within 60 seconds to confirm. ", command.machine);
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if answer.trim_end() != command.machine {
        return Err("Command cancelled.".into());
    }
    let ResponsePayload::MachineCommandOutput(output) = client
        .request(ClientMessage::ConfirmMachineCommand { challenge })
        .await?
    else {
        return Err("Expected command output.".into());
    };
    io::stdout().write_all(&output.stdout)?;
    io::stderr().write_all(&output.stderr)?;
    if output.stdout_truncated {
        eprintln!("\nstdout truncated at 64 KiB");
    }
    if output.stderr_truncated {
        eprintln!("\nstderr truncated at 64 KiB");
    }
    if output.timed_out {
        eprintln!("\nCommand timed out.");
        return Err(Exit(124).into());
    }
    match output.exit_code {
        Some(0) => Ok(()),
        Some(code) => Err(Exit(u8::try_from(code).unwrap_or(1)).into()),
        None => Err("Command terminated by signal.".into()),
    }
}

#[cfg(unix)]
const TTY_INPUT: &str = "/dev/tty";
#[cfg(unix)]
const TTY_OUTPUT: &str = "/dev/tty";
#[cfg(windows)]
const TTY_INPUT: &str = "CONIN$";
#[cfg(windows)]
const TTY_OUTPUT: &str = "CONOUT$";

fn terminal_output() -> io::Result<std::fs::File> {
    // Checking a Windows console handle with GetConsoleMode requires read access.
    std::fs::File::options()
        .read(cfg!(windows))
        .write(true)
        .open(TTY_OUTPUT)
}

async fn review_error(message: Vec<u8>) {
    use crate::client::Output;
    let diagnostic = async {
        if let Ok(terminal) = terminal_output()
            && terminal.is_terminal()
        {
            Output::new(terminal).write(message).await
        } else {
            Output::new(io::stderr()).write(message).await
        }
    };
    let _ = tokio::time::timeout(Duration::from_millis(250), diagnostic).await;
}

/// Read only from the controlling terminal. Keep standard input untouched
/// until the server accepts the exact review.
pub(super) async fn confirm_terminal(prompt: String, machine: String) -> Result<(), ClientError> {
    use std::{
        fs::File,
        io::{BufRead, BufReader, Read},
    };
    let (answer, result) = tokio::sync::oneshot::channel();
    std::thread::Builder::new().spawn(move || {
        let confirm = || -> io::Result<bool> {
            let input = File::open(TTY_INPUT)?;
            let mut output = terminal_output()?;
            if !input.is_terminal() || !output.is_terminal() {
                return Ok(false);
            }
            writeln!(output, "{prompt}")?;
            write!(
                output,
                "Type {} within 60 seconds to confirm. ",
                machine.escape_debug()
            )?;
            output.flush()?;
            let mut line = String::new();
            BufReader::new(input.take(132)).read_line(&mut line)?;
            Ok(line.ends_with('\n') && line.trim_end_matches(['\r', '\n']) == machine)
        };
        let _ = answer.send(confirm());
    })?;
    match tokio::time::timeout(Duration::from_secs(60), result).await {
        Ok(Ok(Ok(true))) => Ok(()),
        _ => Err(
            "Machine command cancelled. Confirm on the controlling terminal within 60 seconds."
                .into(),
        ),
    }
}

async fn stream(client: &mut DaemonClient, requested: MachineCommand) -> Result<(), ClientError> {
    let ResponsePayload::MachineCommandReview { command, challenge } = client
        .request(ClientMessage::ReviewMachineStream(requested.clone()))
        .await
        .map_err(|_| "Cannot review command stream. Check daemon support and owner permission.")?
    else {
        return Err("Daemon did not return a command stream review.".into());
    };
    if command != requested {
        return Err("Command review did not match request.".into());
    }
    confirm_terminal(format!(
        "Stream once as the daemon account on machine {:?}.\nDirectory {:?}\nTimeout {} seconds\nargv {:?}",
        command.machine, command.directory, command.timeout_seconds, command.argv
    ), command.machine).await?;
    let socket = client
        .begin_stream(ClientMessage::ConfirmMachineStream { challenge })
        .await?;
    // Give the daemon time to reap the tree and send its final frame. A
    // downstream pipe may block forever, even after the daemon has exited.
    let deadline = Duration::from_secs(u64::from(command.timeout_seconds) + 2);
    match tokio::time::timeout(deadline, transfer(socket)).await {
        Ok(Ok(0)) => Ok(()),
        Ok(Ok(code)) => Err(Exit(code).into()),
        Ok(Err(_)) => Err(Exit(1).into()),
        Err(_) => Err(Exit(124).into()),
    }
}

async fn transfer(socket: &mut daedalus_proto::transport::IpcStream) -> Result<u8, ClientError> {
    use crate::client::Output;
    use daedalus_proto::{
        read_frame_with_limit,
        rpc::{STREAM_CHUNK, STREAM_FRAME_LIMIT, StreamInput, StreamOutput},
        write_frame,
    };
    use std::io::Read;
    use tokio::sync::mpsc;
    let (mut reader, mut writer) = tokio::io::split(socket);
    let (tx, mut input) = mpsc::channel(1);
    // Detached so an upstream pipe left open cannot hold up runtime shutdown.
    std::thread::Builder::new().spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut bytes = vec![0; STREAM_CHUNK];
        loop {
            let n = match stdin.read(&mut bytes) {
                Ok(n) => n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if tx.blocking_send(bytes[..n].to_vec()).is_err() || n == 0 {
                break;
            }
        }
    })?;
    let (ready, mut credit) = mpsc::channel(1);
    let send = async {
        while let Some(bytes) = input.recv().await {
            let frame = if bytes.is_empty() {
                StreamInput::Eof
            } else {
                StreamInput::Data(bytes)
            };
            // A command can exit before consuming all input. The peer may
            // already have sent both outputs and Exit before closing. Leave
            // the receive loop running under the transfer deadline.
            if write_frame(&mut writer, &frame).await.is_err() || matches!(frame, StreamInput::Eof)
            {
                return std::future::pending().await;
            }
            credit.recv().await.ok_or("Stream closed")?;
        }
        Err("Could not read command input.".into())
    };
    let receive = async {
        let mut stdout = Output::new(io::stdout());
        let mut stderr = Output::new(io::stderr());
        while let Some(frame) =
            read_frame_with_limit::<_, StreamOutput>(&mut reader, STREAM_FRAME_LIMIT).await?
        {
            match frame {
                StreamOutput::InputReady => ready.try_send(())?,
                StreamOutput::Stdout(data) => stdout.write(data).await?,
                StreamOutput::Stderr(data) => stderr.write(data).await?,
                StreamOutput::Exit { code, timed_out } => {
                    return Ok(if timed_out {
                        124
                    } else {
                        code.and_then(|n| n.try_into().ok()).unwrap_or(1)
                    });
                }
            }
        }
        Err("Stream closed without a final status.".into())
    };
    tokio::select! {
        result = send => result,
        result = receive => result,
    }
}
