use crate::client::{ClientError, DaemonClient};
use daedalus_proto::{ClientMessage, ResponsePayload, rpc::MachineCommand};
use std::io::{self, IsTerminal, Write};

#[derive(Debug, clap::Args)]
pub(crate) struct Options {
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
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err("Machine commands require an interactive terminal for review.".into());
    }
    let requested = MachineCommand {
        machine: options.machine,
        directory: options.directory,
        argv: options.argv,
        timeout_seconds: options.timeout_seconds,
    };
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
