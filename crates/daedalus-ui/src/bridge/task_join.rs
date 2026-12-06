use tokio::task::JoinError;
use tracing::warn;

/// Unwraps a finished lane task. A panic is logged with the lane name, because the
/// request it served gets no reply; a cancellation from `abort_all` stays silent.
pub(super) fn joined<T>(lane: &'static str, result: Result<T, JoinError>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            if error.is_panic() {
                warn!(lane, %error, "bridge lane task panicked");
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};
    use tokio::task::JoinSet;

    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn lane_join_warns_on_panic_but_not_on_cancellation() {
        let mut tasks = JoinSet::new();
        tasks.spawn(async { panic!("lane fixture panic") });
        let panicked = tasks.join_next().await.unwrap();
        tasks.spawn(std::future::pending::<()>());
        tasks.abort_all();
        let cancelled = tasks.join_next().await.unwrap();

        let captured = Arc::new(Mutex::new(Vec::new()));
        let buffer = Arc::clone(&captured);
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_writer(move || Capture(Arc::clone(&buffer)))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(joined::<()>("worktree discovery", panicked), None);
            assert_eq!(joined::<()>("workbench activity", cancelled), None);
            assert_eq!(joined("agent board", Ok(7)), Some(7));
        });
        let output = String::from_utf8(captured.lock().unwrap().clone()).unwrap();
        assert!(
            output.contains("WARN") && output.contains("worktree discovery"),
            "{output}"
        );
        assert!(!output.contains("workbench activity"), "{output}");
        assert!(!output.contains("agent board"), "{output}");
    }
}
