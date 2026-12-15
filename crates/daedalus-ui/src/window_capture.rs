use super::AppEvent;
use daedalus_proto::{
    transport::{IpcListener, IpcStream},
    window_capture::{CAPTURE, MAX_PNG, Window},
};
use std::{io, sync::mpsc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    time::{sleep, timeout},
};
use winit::event_loop::EventLoopProxy;

pub(super) struct Server {
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
pub(super) fn start(proxy: EventLoopProxy<AppEvent>) -> io::Result<Server> {
    let window = Window::new_window()?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let worker = std::thread::Builder::new()
        .name("window-capture".into())
        .spawn(move || {
            let run = || -> io::Result<()> {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(async {
                        let mut listener = IpcListener::bind(&window.endpoint()).await?;
                        let result = async {
                            let _registration = window.publish()?;
                            tokio::select! {
                                _=rx=>Ok(()),
                                result=serve(&window,&mut listener,&proxy)=>result,
                            }
                        }
                        .await;
                        listener.cleanup();
                        result
                    })
            };
            if let Err(error) = run() {
                tracing::warn!(%error,"Window capture unavailable");
            }
        })?;
    Ok(Server {
        shutdown: Some(tx),
        worker: Some(worker),
    })
}

async fn serve(
    window: &Window,
    listener: &mut IpcListener,
    proxy: &EventLoopProxy<AppEvent>,
) -> io::Result<()> {
    loop {
        let mut stream = listener.accept().await?;
        let outcome = timeout(Duration::from_secs(8), respond(window, &mut stream, proxy)).await;
        if !matches!(outcome, Ok(Ok(()))) {
            #[cfg(windows)]
            if let IpcStream::NamedPipeServer(pipe) = &stream {
                let _ = pipe.disconnect();
            }
            tracing::debug!("Window capture interrupted");
        }
    }
}

async fn respond(
    window: &Window,
    stream: &mut IpcStream,
    proxy: &EventLoopProxy<AppEvent>,
) -> io::Result<()> {
    let op = timeout(Duration::from_secs(1), window.accept(stream)).await??;
    if op != CAPTURE {
        return Ok(());
    }
    let (tx, rx) = mpsc::sync_channel(1);
    proxy
        .send_event(AppEvent::Capture(tx))
        .map_err(|_| io::Error::other("Window closed"))?;
    let frame = loop {
        match rx.try_recv() {
            Ok(result) => break result,
            Err(mpsc::TryRecvError::Disconnected) => break Err("Window closed".into()),
            Err(mpsc::TryRecvError::Empty) => sleep(Duration::from_millis(10)).await,
        }
    };
    let (status, bytes) = match frame {
        Ok(data) if data.len() <= MAX_PNG => (0, data),
        Ok(_) => (1, b"Frame too large".to_vec()),
        Err(error) => (1, error.into_bytes()),
    };
    stream.write_u8(status).await?;
    stream.write_u32(bytes.len() as u32).await?;
    daedalus_proto::window_capture::send_bytes(stream, &bytes).await
}
