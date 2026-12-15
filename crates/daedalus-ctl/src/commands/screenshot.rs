use crate::client::ClientError;
use daedalus_proto::window_capture::{CAPTURE, MAX_PNG, PROBE, Window, windows};
use std::{
    io::{self, Write},
    path::PathBuf,
    time::Duration,
};
use tokio::{io::AsyncReadExt, time::timeout};
use uuid::Uuid;

#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// New PNG file to create. Existing files are never overwritten.
    #[arg(required_unless_present = "list", conflicts_with = "list")]
    output: Option<PathBuf>,
    /// Show local window IDs and process IDs.
    #[arg(long, conflicts_with = "window")]
    list: bool,
    /// Window ID from --list.
    #[arg(long)]
    window: Option<Uuid>,
}

fn select(mut live: Vec<Window>) -> Result<Window, ClientError> {
    match live.len() {
        0 => Err("No matching live Daedalus window. Try screenshot --list.".into()),
        1 => Ok(live.remove(0)),
        _ => {
            Err("Multiple Daedalus windows. Use screenshot --list and specify --window ID.".into())
        }
    }
}
pub(crate) async fn execute(options: Options) -> Result<(), ClientError> {
    let mut live = Vec::new();
    for window in windows()?
        .into_iter()
        .filter(|w| options.window.is_none_or(|id| id == w.id))
    {
        match timeout(Duration::from_secs(2), window.request(PROBE)).await {
            Ok(Ok(_)) => live.push(window),
            Ok(Err(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                ) =>
            {
                continue;
            }
            _ => {
                return Err(format!(
                    "Window {} did not respond. Select a window explicitly or retry.",
                    window.id
                )
                .into());
            }
        }
    }
    if options.list {
        for window in live {
            println!("{}\tpid {}", window.id, window.pid);
        }
        return Ok(());
    }
    let output = options.output.ok_or("Specify an output PNG path.")?;
    let window = select(live)?;
    let bytes = timeout(Duration::from_secs(10), capture(&window))
        .await
        .map_err(|_| "Window did not draw a frame. Make it visible and retry.")??;
    save(output, &bytes)?;
    Ok(())
}

async fn capture(window: &Window) -> Result<Vec<u8>, ClientError> {
    let mut stream = window.request(CAPTURE).await?;
    let status = stream.read_u8().await?;
    let len = stream.read_u32().await? as usize;
    if len > MAX_PNG {
        return Err("Window frame too large".into());
    }
    let mut data = vec![0; len];
    daedalus_proto::window_capture::receive_bytes(&mut stream, &mut data)
        .await
        .map_err(|_| "Incomplete frame. Make the window visible and retry.")?;
    if status != 0 {
        let message = String::from_utf8_lossy(&data)
            .chars()
            .filter(|ch| !ch.is_control())
            .take(240)
            .collect::<String>();
        return Err(format!("Capture failed: {message}").into());
    }
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Invalid frame format".into());
    }
    Ok(data)
}

fn save(output: PathBuf, bytes: &[u8]) -> io::Result<()> {
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.persist_noclobber(output)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn screenshot_refuses_missing_or_ambiguous_window() {
        assert!(select(vec![]).is_err());
        assert!(
            select(vec![
                Window::new_window().unwrap(),
                Window::new_window().unwrap()
            ])
            .is_err()
        );
    }
    #[test]
    fn screenshot_preserves_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("frame.png");
        save(file.clone(), b"one").unwrap();
        assert!(save(file.clone(), b"two").is_err());
        assert_eq!(std::fs::read(file).unwrap(), b"one");
    }
}
