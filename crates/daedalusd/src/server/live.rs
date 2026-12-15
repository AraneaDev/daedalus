use super::{DaemonServer, MAX_RPC_CONNECTIONS, RPC_HANDSHAKE_TIMEOUT, handle_client};
use crate::pane_actor::PaneHandle;
use daedalus_proto::ServerEvent;
use std::{io, path::PathBuf};
use tokio::{
    sync::{broadcast, watch},
    task::JoinSet,
    time::Instant,
};

impl DaemonServer {
    pub async fn attach_runner(&self, root: PathBuf, pane: PaneHandle) -> io::Result<()> {
        self.registry
            .attach_runner(root, pane)
            .await
            .map_err(io::Error::other)
    }

    /// The stable process alone owns the PTY and its lifetime. Each replacement
    /// provides fresh client connections, negotiation, subscriptions and dispatch.
    pub async fn serve_runner(
        mut self,
        events: &mut broadcast::Receiver<ServerEvent>,
    ) -> io::Result<()> {
        let (_stop, shutdown) = watch::channel(false);
        let mut backoff = super::AcceptBackoff::new("live rpc");
        let mut clients = JoinSet::new();
        loop {
            tokio::select! {
                event=events.recv()=>match event{
                    Ok(event)=>self.registry.relay_runner_event(event),
                    Err(broadcast::error::RecvError::Lagged(_))=>clients.abort_all(),
                    Err(broadcast::error::RecvError::Closed)=>return Err(io::Error::other("Runner supervisor disconnected")),
                },
                _=clients.join_next(),if !clients.is_empty()=>{},
                _ = backoff.wait(), if backoff.is_paused() => {}
                result = self.listener.accept(), if clients.len() < MAX_RPC_CONNECTIONS && !backoff.is_paused() => {
                    let client = match result {
                        Ok(stream) => {backoff.succeeded(); stream}
                        Err(error) => {backoff.failed(&error); continue}
                    };
                    clients.spawn(handle_client(client,self.registry.clone(),self.credentials.clone(),shutdown.clone(),Instant::now()+RPC_HANDSHAKE_TIMEOUT));
                }
            }
        }
    }
}
