use std::io::Write;
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::{Duration, Instant};

use daedalus_proto::window_capture::MAX_PNG;
use wgpu::{ErrorFilter, TextureFormat};

type Reply = mpsc::SyncSender<Result<Vec<u8>, String>>;
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Capture {
    pending: Option<(Reply, Instant)>,
    // The encoder owns this slot until its bounded readback finishes. A host
    // switch can withdraw the reply without waiting for the worker.
    active: Weak<Mutex<Option<Reply>>>,
}

impl Capture {
    pub(super) fn request(&mut self, reply: Reply) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= TIMEOUT)
        {
            self.fail_pending("window capture expired");
        }
        if self.pending.is_some() || self.active.upgrade().is_some() {
            let _ = reply.try_send(Err("window capture already in progress".into()));
        } else {
            self.pending = Some((reply, Instant::now()));
        }
    }

    pub(super) fn fail_pending(&mut self, message: &str) {
        if let Some((reply, _)) = self.pending.take() {
            let _ = reply.try_send(Err(message.into()));
        }
    }

    pub(super) fn cancel(&mut self) {
        self.fail_pending("window capture cancelled");
        if let Some(slot) = self.active.upgrade()
            && let Some(reply) = slot.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            let _ = reply.try_send(Err("window capture cancelled".into()));
        }
    }

    pub(super) fn draw_pending(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        config: &wgpu::SurfaceConfiguration,
        draw: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView),
    ) {
        let Some((reply, at)) = self.pending.take() else {
            return;
        };
        if at.elapsed() >= TIMEOUT {
            let _ = reply.try_send(Err("window capture expired".into()));
            return;
        }
        let readback = match Readback::submit(device, queue, config, draw) {
            Ok(readback) => readback,
            Err(error) => {
                let _ = reply.try_send(Err(error));
                return;
            }
        };
        let slot = Arc::new(Mutex::new(Some(reply)));
        self.active = Arc::downgrade(&slot);
        let device = device.clone();
        let worker = slot.clone();
        if std::thread::Builder::new()
            .name("window-capture".into())
            .spawn(move || {
                let result = readback.png(&device);
                if let Some(reply) = worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = reply.try_send(result);
                }
            })
            .is_err()
        {
            self.cancel();
        }
    }
}

struct Pixels {
    width: u32,
    height: u32,
    stride: u32,
    bgra: bool,
}

impl Pixels {
    fn new(width: u32, height: u32, format: TextureFormat) -> Result<Self, String> {
        let bgra = match format {
            TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb => true,
            TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => false,
            _ => return Err(format!("unsupported window capture format {format:?}")),
        };
        let stride = width
            .checked_mul(4)
            .and_then(|bytes| bytes.checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT))
            .ok_or("window capture too large")?;
        if stride == 0 || height == 0 || u64::from(stride) * u64::from(height) > MAX_PNG as u64 {
            return Err("invalid or oversized window capture".into());
        }
        Ok(Self {
            width,
            height,
            stride,
            bgra,
        })
    }

    fn encode(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        let mut stream = writer.stream_writer().map_err(|e| e.to_string())?;
        let mut row = vec![0; self.width as usize * 4];
        for padded in bytes.chunks_exact(self.stride as usize) {
            let pixels = &padded[..row.len()];
            let rgba = if self.bgra {
                row.copy_from_slice(pixels);
                for pixel in row.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                &row[..]
            } else {
                pixels
            };
            stream.write_all(rgba).map_err(|e| e.to_string())?;
        }
        stream.finish().map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
        if png.len() > MAX_PNG {
            return Err("encoded window capture too large".into());
        }
        Ok(png)
    }
}

struct Readback {
    pixels: Pixels,
    buffer: wgpu::Buffer,
    submission: wgpu::SubmissionIndex,
    mapped: mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
}

impl Readback {
    fn submit(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        config: &wgpu::SurfaceConfiguration,
        draw: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView),
    ) -> Result<Self, String> {
        let pixels = Pixels::new(config.width, config.height, config.format)?;
        let size = wgpu::Extent3d {
            width: config.width,
            height: config.height,
            depth_or_array_layers: 1,
        };
        let oom = device.push_error_scope(ErrorFilter::OutOfMemory);
        let internal = device.push_error_scope(ErrorFilter::Internal);
        let validation = device.push_error_scope(ErrorFilter::Validation);
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("window capture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("window readback"),
            size: u64::from(pixels.stride) * u64::from(pixels.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        draw(&mut encoder, &target.create_view(&Default::default()));
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pixels.stride),
                    rows_per_image: None,
                },
            },
            size,
        );
        let submission = queue.submit([encoder.finish()]);
        let (tx, mapped) = mpsc::sync_channel(1);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.try_send(result);
            });
        // Native wgpu error scopes resolve immediately. Never block the UI if
        // a backend defers an error.
        for scope in [validation, internal, oom] {
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            match std::pin::pin!(scope.pop()).poll(&mut context) {
                std::task::Poll::Ready(None) => {}
                _ => return Err("GPU window capture failed".into()),
            }
        }
        Ok(Self {
            pixels,
            buffer,
            submission: submission.ok_or("GPU window capture submission failed")?,
            mapped,
        })
    }

    fn png(self, device: &wgpu::Device) -> Result<Vec<u8>, String> {
        // Native wgpu reports some fatal device errors by unwinding from poll.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            device.poll(wgpu::PollType::Wait {
                submission_index: Some(self.submission),
                timeout: Some(TIMEOUT),
            })
        }))
        .map_err(|_| "window capture device failure")?
        .map_err(|e| e.to_string())?;
        self.mapped
            .recv_timeout(TIMEOUT)
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let bytes = self
            .buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| e.to_string())?;
        self.pixels.encode(&bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_skips_padding_and_preserves_rgba() {
        for format in [
            TextureFormat::Bgra8Unorm,
            TextureFormat::Bgra8UnormSrgb,
            TextureFormat::Rgba8Unorm,
            TextureFormat::Rgba8UnormSrgb,
        ] {
            let pixels = Pixels::new(1, 2, format).unwrap();
            assert_eq!(pixels.stride, 256);
            let mut input = [99; 512];
            input[..4].copy_from_slice(&[1, 2, 3, 4]);
            input[256..260].copy_from_slice(&[5, 6, 7, 8]);
            let png = pixels.encode(&input).unwrap();
            let mut reader = png::Decoder::new(std::io::Cursor::new(png))
                .read_info()
                .unwrap();
            let mut output = [0; 8];
            let info = reader.next_frame(&mut output).unwrap();
            assert_eq!((info.width, info.height), (1, 2));
            match format {
                TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb => {
                    assert_eq!(output, [3, 2, 1, 4, 7, 6, 5, 8])
                }
                _ => assert_eq!(output, [1, 2, 3, 4, 5, 6, 7, 8]),
            }
        }
    }

    #[test]
    fn rejects_unsupported_or_oversized_targets_before_allocation() {
        assert!(Pixels::new(1, 1, TextureFormat::Rgba16Float).is_err());
        for (width, height) in [(0, 1), (1, 0), (u32::MAX, 1), (1, u32::MAX), (4097, 4096)] {
            assert!(Pixels::new(width, height, TextureFormat::Rgba8Unorm).is_err());
        }
        assert_eq!(
            Pixels::new(64, 1, TextureFormat::Rgba8Unorm)
                .unwrap()
                .stride,
            256
        );
    }

    #[test]
    fn busy_and_cancelled_requests_never_receive_another_hosts_frame() {
        let mut capture = Capture::default();
        let (first, rx) = mpsc::sync_channel(1);
        capture.request(first);
        let (second, busy) = mpsc::sync_channel(1);
        capture.request(second);
        assert!(
            busy.try_recv()
                .unwrap()
                .unwrap_err()
                .contains("in progress")
        );
        capture.cancel();
        assert!(rx.try_recv().unwrap().unwrap_err().contains("cancelled"));
        assert!(capture.pending.is_none());
        let (active, rx) = mpsc::sync_channel(1);
        let slot = Arc::new(Mutex::new(Some(active)));
        capture.active = Arc::downgrade(&slot);
        capture.cancel();
        assert!(rx.try_recv().unwrap().is_err());
        assert!(slot.lock().unwrap().is_none());
    }

    #[test]
    fn gpu_validation_failure_does_not_break_later_captures() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: TextureFormat::Bgra8UnormSrgb,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: device.limits().max_texture_dimension_2d + 1,
            height: 1,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        let mut capture = Capture::default();
        capture.draw_pending(&device, &queue, &config, |_, _| {
            panic!("idle frame replayed")
        });
        let (reply, errors) = mpsc::sync_channel(1);
        capture.request(reply);
        capture.draw_pending(&device, &queue, &config, |_, _| {});
        assert!(errors.try_recv().unwrap().is_err());

        config.width = 3;
        let (reply, results) = mpsc::sync_channel(1);
        capture.request(reply);
        capture.draw_pending(&device, &queue, &config, |_, _| {});
        let png = results
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        assert_eq!(reader.info().size(), (3, 1));
    }
}
