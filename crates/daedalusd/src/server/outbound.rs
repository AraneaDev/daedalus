use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

#[derive(Clone)]
pub(super) struct Outbound {
    tx: mpsc::Sender<OutboundFrame>,
    bytes: Arc<Semaphore>,
    limit: usize,
}

pub(super) struct OutboundFrame {
    pub(super) bytes: Box<[u8]>,
    // Keep the frame charged while the writer is awaiting the peer.
    _permit: OwnedSemaphorePermit,
}

pub(super) struct Reservation<'a> {
    slot: mpsc::Permit<'a, OutboundFrame>,
    frame: OutboundFrame,
}

impl Reservation<'_> {
    pub(super) fn send(self) {
        self.slot.send(self.frame);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AdmissionError {
    Full,
    Closed,
}

impl Outbound {
    pub(super) fn channel(messages: usize, bytes: usize) -> (Self, mpsc::Receiver<OutboundFrame>) {
        let (tx, rx) = mpsc::channel(messages);
        (
            Self {
                tx,
                bytes: Arc::new(Semaphore::new(bytes)),
                limit: bytes,
            },
            rx,
        )
    }

    pub(super) fn try_send(&self, bytes: Box<[u8]>) -> Result<(), AdmissionError> {
        if self.tx.is_closed() {
            return Err(AdmissionError::Closed);
        }
        if bytes.len() > self.limit {
            return Err(AdmissionError::Full);
        }
        let permit = Arc::clone(&self.bytes)
            .try_acquire_many_owned(bytes.len() as u32)
            .map_err(|_| AdmissionError::Full)?;
        self.tx
            .try_send(OutboundFrame {
                bytes,
                _permit: permit,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => AdmissionError::Full,
                mpsc::error::TrySendError::Closed(_) => AdmissionError::Closed,
            })
    }

    pub(super) async fn reserve(&self, bytes: Box<[u8]>) -> Option<Reservation<'_>> {
        if bytes.len() > self.limit {
            return None;
        }
        let permit = tokio::select! {
            _ = self.tx.closed() => return None,
            permit = Arc::clone(&self.bytes).acquire_many_owned(bytes.len() as u32) => permit.ok()?,
        };
        let slot = self.tx.reserve().await.ok()?;
        Some(Reservation {
            slot,
            frame: OutboundFrame {
                bytes,
                _permit: permit,
            },
        })
    }

    pub(super) async fn send(&self, bytes: Box<[u8]>) -> bool {
        let Some(reservation) = self.reserve(bytes).await else {
            return false;
        };
        reservation.send();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_dequeued_frame_remains_charged_until_the_write_releases_it() {
        let (out, mut receiver) = Outbound::channel(4, 8);
        out.try_send(vec![0; 6].into_boxed_slice()).unwrap();
        let writing = receiver.recv().await.unwrap();
        assert_eq!(
            out.try_send(vec![0; 3].into_boxed_slice()),
            Err(AdmissionError::Full)
        );
        drop(writing);
        assert!(out.try_send(vec![0; 3].into_boxed_slice()).is_ok());
    }

    #[tokio::test]
    async fn dropping_the_channel_releases_current_and_queued_frame_budgets() {
        let (out, mut receiver) = Outbound::channel(2, 8);
        out.try_send(vec![0; 4].into_boxed_slice()).unwrap();
        out.try_send(vec![0; 4].into_boxed_slice()).unwrap();
        let writing = receiver.recv().await.unwrap();
        drop(receiver);
        drop(writing);
        assert_eq!(out.bytes.available_permits(), 8);
        assert!(!out.send(vec![0; 3].into_boxed_slice()).await);
    }
}
