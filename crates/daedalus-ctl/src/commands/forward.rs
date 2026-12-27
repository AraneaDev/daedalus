use super::machine_command::{Exit, confirm_terminal};
use crate::client::{ClientError, DaemonClient, Output};
use daedalus_proto::{ClientMessage, ResponsePayload, forward};
use std::{io, net::Ipv4Addr, time::Duration};
use tokio::{net::TcpListener, sync::watch};

#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// Machine ID from the target server's private policy.
    #[arg(long)]
    machine: String,
    /// Available local loopback port.
    #[arg(long,value_parser=clap::value_parser!(u16).range(1..))]
    local: u16,
    /// Permitted loopback port on the target.
    #[arg(long,value_parser=clap::value_parser!(u16).range(1..))]
    remote: u16,
}

pub(crate) async fn execute(
    client: &mut DaemonClient,
    options: Options,
) -> Result<(), ClientError> {
    let result = tokio::select! {
        biased;
        _ = tokio::signal::ctrl_c() => return Err(Exit(130).into()),
        result = start(client, options) => result,
    };
    if let Err(error) = result {
        let mut stderr = Output::new(io::stderr());
        let diagnostic = stderr.write(format!("{error}\n").into_bytes());
        let _ = tokio::time::timeout(Duration::from_millis(250), diagnostic).await;
        return Err(Exit(1).into());
    }
    Ok(())
}

async fn start(
    client: &mut DaemonClient,
    Options {
        machine,
        local,
        remote,
    }: Options,
) -> Result<(), ClientError> {
    let review = client.request(ClientMessage::ReviewForward {
        machine: machine.clone(),local,remote,
    }).await.map_err(|_| {
        "Cannot review forward. Check daemon support, owner authentication and allowed ports."
    })?;
    let ResponsePayload::ForwardReview {
        challenge,
        local: from,
        remote: to,
    } = review
    else {
        return Err("Expected a port forward review.".into());
    };
    if (from, to) != (local, remote) {
        return Err("Port review did not match request.".into());
    }
    let pair = format!(
        "127.0.0.1:{local} -> {} 127.0.0.1:{remote}",
        machine.escape_debug()
    );
    confirm_terminal(
        format!("Forward {pair}. Other local processes can use this port."),
        machine,
    )
    .await
    .map_err(|_| "Forward cancelled. Confirm on the controlling terminal within 60 seconds.")?;
    let socket = client
        .begin_stream(ClientMessage::ConfirmForward { challenge })
        .await?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, local))
        .await
        .map_err(|error| format!("Cannot bind 127.0.0.1:{local}. {error}"))?;
    let (status, mut active) = watch::channel(0);
    let report = async {
        let mut stdout = Output::new(io::stdout());
        loop {
            let count = *active.borrow_and_update();
            stdout
                .write(format!("{pair} | {count} active | Ctrl+C to stop\n").into_bytes())
                .await?;
            active.changed().await?;
        }
    };
    tokio::select! {
        result = forward::listen(socket, listener, status) => result.map_err(|_| {
            "Port forward ended. Check the private connection and owner permission.".into()
        }),
        result = report => result,
    }
}
