use tokio::sync::watch;

/// Waits until the watched flag is `true`, or until its sender is dropped.
pub(crate) async fn wait_until_set(rx: &mut watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            break;
        }
    }
}
