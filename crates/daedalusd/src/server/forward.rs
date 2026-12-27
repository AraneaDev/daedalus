use super::{
    action_auth::{Credentials, Grant},
    machine_policy::{Permission, authorize},
};
use crate::registry::Registry;
use daedalus_proto::{
    ClientMessage, CodecError, ProtoError, Request, ResponsePayload, ServerMessage, forward,
    read_frame_with_limit, transport::IpcStream, write_frame,
};
use std::time::Duration;
use uuid::Uuid;

/// Only the next request on this same authenticated socket can consume the review.
pub(super) async fn stream(
    socket: &mut IpcStream,
    registry: &Registry,
    credentials: &Credentials,
    grant: Grant,
    id: u64,
    machine: String,
    ports: (u16, u16),
) -> Result<(), CodecError> {
    let (local, remote) = ports;
    let check = || {
        credentials.revalidate(grant)?;
        if local == 0 {
            return Err(ProtoError::Unauthorized("Invalid local port.".into()));
        }
        authorize(registry, grant, &machine, Permission::Forward(remote))
    };
    let challenge = Uuid::new_v4();
    let review = check().map(|_| ResponsePayload::ForwardReview {
        challenge,
        local,
        remote,
    });
    let denied = review.is_err();
    let confirm = async {
        write_frame(socket, &ServerMessage::Response { id, result: review }).await?;
        if denied {
            return Ok(None);
        }
        read_frame_with_limit::<_, Request>(socket, 1024).await
    };
    let Ok(Ok(Some(Request {
        id,
        payload: ClientMessage::ConfirmForward { challenge: answer },
    }))) = tokio::time::timeout(Duration::from_secs(60), confirm).await
    else {
        return Ok(());
    };
    if challenge != answer {
        return Ok(());
    }
    let allowed = || check().is_ok();
    let revoked = async {
        while allowed() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    tokio::select! {
        biased;
        _ = revoked => Ok(()),
        result = async {
            write_frame(socket, &ServerMessage::Response { id, result: Ok(ResponsePayload::Ok) }).await?;
            forward::serve(socket, remote, allowed).await
        } => result,
    }
}
