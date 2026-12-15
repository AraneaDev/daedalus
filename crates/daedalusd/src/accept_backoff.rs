//! Backoff for listener accept loops.
//!
//! A failed `accept` (EMFILE, ENFILE, ECONNABORTED, ENOBUFS, ENOMEM) is transient: the
//! listener itself stays usable. Retrying at once spins the loop hot while the pending
//! connection stays in the backlog, and giving up loses the listener for good. Instead
//! the loop logs the failure and pauses accepting for a short, capped, doubling delay that
//! resets on the next successful accept.
//!
//! The pause is a `select!` arm rather than an inline sleep, so the shutdown arm of the
//! same loop can still win while the loop backs off:
//!
//! ```ignore
//! tokio::select! {
//!     _ = &mut shutdown => break,
//!     _ = backoff.wait(), if backoff.is_paused() => {}
//!     incoming = listener.accept(), if !backoff.is_paused() => match incoming {
//!         Ok(stream) => { backoff.succeeded(); /* serve */ }
//!         Err(error) => backoff.failed(&error),
//!     },
//! }
//! ```

use std::time::Duration;
use tokio::time::Instant;
use tracing::error;

const INITIAL_DELAY: Duration = Duration::from_millis(100);
const MAX_DELAY: Duration = Duration::from_secs(1);

pub(crate) struct AcceptBackoff {
    name: &'static str,
    initial: Duration,
    max: Duration,
    next_delay: Duration,
    paused_until: Option<Instant>,
}

impl AcceptBackoff {
    /// Creates a backoff for the accept loop called `name` in log output.
    pub(crate) fn new(name: &'static str) -> Self {
        Self::with_delays(name, INITIAL_DELAY, MAX_DELAY)
    }

    fn with_delays(name: &'static str, initial: Duration, max: Duration) -> Self {
        Self {
            name,
            initial,
            max,
            next_delay: initial,
            paused_until: None,
        }
    }

    /// Whether the loop must hold off on `accept` until [`Self::wait`] completes.
    pub(crate) fn is_paused(&self) -> bool {
        self.paused_until.is_some()
    }

    /// Logs an accept failure and pauses accepting for the current delay.
    pub(crate) fn failed(&mut self, failure: &std::io::Error) {
        let delay = self.next_delay;
        error!(
            listener = self.name,
            error = %failure,
            retry_in_ms = delay.as_millis() as u64,
            "accept failed"
        );
        self.paused_until = Some(Instant::now() + delay);
        self.next_delay = delay.saturating_mul(2).min(self.max);
    }

    /// Resets the delay after a successful accept.
    pub(crate) fn succeeded(&mut self) {
        self.next_delay = self.initial;
    }

    /// Completes when the current pause is over and clears it; pending when not paused.
    ///
    /// Cancel-safe: dropping the future before it completes keeps the same deadline.
    pub(crate) async fn wait(&mut self) {
        match self.paused_until {
            Some(deadline) => {
                tokio::time::sleep_until(deadline).await;
                self.paused_until = None;
            }
            None => std::future::pending().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    fn failure() -> Error {
        Error::new(ErrorKind::ConnectionAborted, "test accept failure")
    }

    fn backoff() -> AcceptBackoff {
        AcceptBackoff::with_delays("test", Duration::from_millis(20), Duration::from_millis(50))
    }

    #[test]
    fn starts_ready_and_pauses_after_a_failure() {
        let mut backoff = backoff();
        assert!(!backoff.is_paused());
        backoff.failed(&failure());
        assert!(backoff.is_paused());
    }

    #[tokio::test]
    async fn wait_returns_after_the_delay_and_clears_the_pause() {
        let mut backoff = backoff();
        let started = Instant::now();
        backoff.failed(&failure());
        tokio::time::timeout(Duration::from_secs(5), backoff.wait())
            .await
            .expect("backoff wait must finish");
        assert!(started.elapsed() >= Duration::from_millis(20));
        assert!(!backoff.is_paused());
    }

    #[tokio::test]
    async fn wait_stays_pending_when_not_paused() {
        let mut backoff = backoff();
        let waited = tokio::time::timeout(Duration::from_millis(30), backoff.wait()).await;
        assert!(waited.is_err());
    }

    #[test]
    fn delay_doubles_up_to_the_cap_and_resets_on_success() {
        let mut backoff = backoff();
        let mut delays = Vec::new();
        for _ in 0..4 {
            backoff.failed(&failure());
            delays.push(backoff.next_delay);
            backoff.paused_until = None;
        }
        assert_eq!(delays, [40, 50, 50, 50].map(Duration::from_millis).to_vec());
        backoff.succeeded();
        assert_eq!(backoff.next_delay, Duration::from_millis(20));
    }

    #[tokio::test]
    async fn shutdown_wins_while_backing_off() {
        let mut backoff =
            AcceptBackoff::with_delays("test", Duration::from_secs(60), Duration::from_secs(60));
        backoff.failed(&failure());
        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        stop_tx.send(true).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                _ = stop_rx.wait_for(|stop| *stop) => "shutdown",
                _ = backoff.wait(), if backoff.is_paused() => "backoff",
            }
        })
        .await
        .expect("shutdown must not wait for the backoff");
        assert_eq!(outcome, "shutdown");
        assert!(backoff.is_paused());
    }

    #[tokio::test]
    async fn cancelled_wait_keeps_its_deadline() {
        let mut backoff = backoff();
        backoff.failed(&failure());
        let deadline = backoff.paused_until;
        // Poll once and cancel immediately, without racing a second timer
        // against the backoff when a busy executor wakes both at once.
        tokio::select! {
            biased;
            _ = backoff.wait() => panic!("backoff completed on its first poll"),
            _ = std::future::ready(()) => {}
        }
        assert_eq!(backoff.paused_until, deadline);
        tokio::time::timeout(Duration::from_secs(5), backoff.wait())
            .await
            .expect("resumed wait must finish");
        assert!(!backoff.is_paused());
    }
}
