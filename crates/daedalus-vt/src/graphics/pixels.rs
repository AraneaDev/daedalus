use super::{Control, INVALID, Result, TOO_BIG, UNSUPPORTED};
use base64::prelude::*;
use daedalus_proto::{ImageAnimation, ImageFrame};
use png::{BitDepth, ColorType};
use std::time::Instant;

#[derive(Clone)]
pub(super) struct Image {
    started: Option<Instant>,
    pub animation: Option<daedalus_proto::ImageAnimation>,
    pub png: String,
    pub width: u32,
    pub height: u32,
}

impl Image {
    pub fn pixels(&self) -> usize {
        (self.width * self.height) as usize
    }
    pub fn size(&self, c: Control) -> (u16, u16) {
        // No physical cell metrics reach the VT. Estimate an 8x16 cell when
        // either placement dimension is implicit, respecting pixel aspect.
        let (cols, rows) = match (u32::from(c.cols), u32::from(c.rows)) {
            (0, 0) => (self.width.div_ceil(8), self.height.div_ceil(16)),
            (0, r) => ((2 * r * self.width).div_ceil(self.height), r),
            (n, 0) => (n, (n * self.height).div_ceil(2 * self.width)),
            pair => pair,
        };
        (cols.min(512) as u16, rows.min(512) as u16)
    }
}

fn dimensions(width: u32, height: u32) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(INVALID);
    }
    if width > 2048 || height > 2048 || width * height > 1024 * 1024 {
        return Err(TOO_BIG);
    }
    Ok(())
}

pub(super) fn normalize(c: Control, bytes: &[u8]) -> Result<Image> {
    let mut decoded;
    let (width, height, color, raw) = if c.format == 100 {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_limits(png::Limits {
            bytes: 8 * 1024 * 1024,
        });
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let header = decoder.read_header_info().map_err(|_| INVALID)?;
        dimensions(header.width, header.height)?;
        let mut reader = decoder.read_info().map_err(|_| INVALID)?;
        if reader.info().animation_control.is_some() {
            return Err(UNSUPPORTED);
        }
        decoded = vec![0; reader.output_buffer_size().ok_or(TOO_BIG)?];
        let frame = reader.next_frame(&mut decoded).map_err(|_| INVALID)?;
        reader.finish().map_err(|_| INVALID)?;
        (
            frame.width,
            frame.height,
            frame.color_type,
            &decoded[..frame.buffer_size()],
        )
    } else {
        dimensions(c.width, c.height)?;
        (
            c.width,
            c.height,
            if c.format == 24 {
                ColorType::Rgb
            } else {
                ColorType::Rgba
            },
            bytes,
        )
    };
    if raw.len() != (width * height) as usize * color.samples() {
        return Err(INVALID);
    }
    let mut rgba = Vec::with_capacity((width * height) as usize * 4);
    for pixel in raw.chunks_exact(color.samples()) {
        let p = match pixel {
            [g] => [*g, *g, *g, 255],
            [g, a] => [*g, *g, *g, *a],
            [r, g, b] => [*r, *g, *b, 255],
            [r, g, b, a] => [*r, *g, *b, *a],
            _ => return Err(INVALID),
        };
        rgba.extend_from_slice(&p);
    }
    encode(width, height, &rgba)
}

fn encode(width: u32, height: u32, rgba: &[u8]) -> Result<Image> {
    let mut encoded = Vec::new();
    let mut encoder = png::Encoder::new(&mut encoded, width, height);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|_| INVALID)?;
    writer.write_image_data(rgba).map_err(|_| INVALID)?;
    writer.finish().map_err(|_| INVALID)?;
    Ok(Image {
        animation: None,
        started: None,
        width,
        height,
        png: BASE64_STANDARD.encode(encoded),
    })
}

// Only called for PNGs written by encode. Keeping normalized PNGs as the
// backing store avoids retaining a second decoded copy for every frame.
fn unpack(png: &str, pixels: usize) -> Result<Vec<u8>> {
    let bytes = BASE64_STANDARD.decode(png).map_err(|_| INVALID)?;
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .map_err(|_| INVALID)?;
    let mut raw = vec![0; pixels * 4];
    reader.next_frame(&mut raw).map_err(|_| INVALID)?;
    Ok(raw)
}

impl Image {
    // Sample only when a client asks for a grid. The playback clock never
    // invalidates a row or schedules a daemon redraw.
    pub fn animation_at(&self, now: Instant) -> Option<ImageAnimation> {
        let mut animation = self.animation.clone()?;
        if let Some(start) = self.started {
            animation.elapsed_ms = now.saturating_duration_since(start).as_millis() as u64;
        }
        Some(animation)
    }

    pub fn cost(&self) -> (usize, usize) {
        let mut bytes = self.png.len() + 256;
        let mut pixels = self.pixels();
        if let Some(a) = &self.animation {
            for frame in &a.frames {
                bytes += frame.png.len() + 64;
                pixels += self.pixels();
            }
        }
        (bytes, pixels)
    }

    pub fn crop(&self, c: Control) -> Result<Self> {
        self.decode()?.crop(c)
    }

    pub fn decode(&self) -> Result<Decoded<'_>> {
        let frames = std::iter::once(&self.png)
            .chain(
                self.animation
                    .iter()
                    .flat_map(|a| a.frames.iter().map(|f| &f.png)),
            )
            .map(|png| unpack(png, self.pixels()))
            .collect::<Result<Vec<_>>>()?;
        Ok(Decoded {
            image: self,
            frames,
        })
    }
}

/// Temporary pixel buffer shared by crops of one placement during a render.
pub(super) struct Decoded<'a> {
    image: &'a Image,
    frames: Vec<Vec<u8>>,
}

impl Decoded<'_> {
    pub fn crop(&self, c: Control) -> Result<Image> {
        let image = self.image;
        let w = if c.w == 0 { image.width } else { c.w }.min(image.width.saturating_sub(c.x));
        let h = if c.h == 0 { image.height } else { c.h }.min(image.height.saturating_sub(c.y));
        dimensions(w, h)?;
        let crop = |raw: &[u8]| {
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for y in c.y..c.y + h {
                let start = ((y * image.width + c.x) * 4) as usize;
                out.extend_from_slice(&raw[start..start + (w * 4) as usize]);
            }
            encode(w, h, &out)
        };
        let mut view = crop(&self.frames[0])?;
        view.started = image.started;
        if let Some(a) = &image.animation {
            let mut a = a.clone();
            for (frame, raw) in a.frames.iter_mut().zip(&self.frames[1..]) {
                frame.png = crop(raw)?.png;
            }
            view.animation = Some(a);
        }
        Ok(view)
    }
}

fn frame_index(n: u16, count: usize) -> Result<usize> {
    if n == 0 || usize::from(n) > count {
        return Err("ENOENT:frame not found");
    }
    Ok(usize::from(n - 1))
}

fn blend(dst: &mut [u8], src: &[u8]) {
    let source = u32::from(src[3]) * 255;
    let background = u32::from(dst[3]) * (255 - u32::from(src[3]));
    let alpha = source + background;
    if let Some(alpha) = std::num::NonZeroU32::new(alpha) {
        for channel in 0..3 {
            let weighted = u32::from(src[channel]) * source + u32::from(dst[channel]) * background;
            dst[channel] = ((weighted + alpha.get() / 2) / alpha) as u8;
        }
        dst[3] = ((alpha.get() + 127) / 255) as u8;
    }
}

impl Image {
    pub fn edit(&mut self, c: Control, data: &[u8], revision: u64, now: Instant) -> Result<()> {
        let mut a = self.animation.take().unwrap_or_else(|| ImageAnimation {
            frames: vec![ImageFrame {
                png: self.png.clone(),
                duration_ms: 0,
            }],
            playing: false,
            loading: false,
            loops: 0,
            elapsed_ms: 0,
            current: 0,
            revision,
        });
        // Preserve the clock during loading, but discard time spent waiting
        // past the end of the old frames before adding any new durations.
        let mut origin = now;
        if a.loading
            && let Some(start) = self.started
        {
            let available = a.frames[a.current as usize..]
                .iter()
                .map(|f| u64::from(f.duration_ms))
                .sum();
            let elapsed = now.saturating_duration_since(start);
            origin = now - elapsed.min(std::time::Duration::from_millis(available));
        }
        // Implicit pause and deletion target the frame displayed right now.
        let implicit_pause = c.action == b'a' && c.width == 1 && c.cols == 0;
        let implicit_delete = c.action == b'd' && c.rows == 0;
        if (implicit_pause || implicit_delete)
            && let Some(start) = self.started
        {
            let elapsed = now.saturating_duration_since(start).as_millis() as u64;
            a.current = a.frame_at(elapsed).ok_or(INVALID)?.0 as u32;
        }
        let count = a.frames.len();
        match c.action {
            b'a' => {
                match c.width {
                    0 => (),
                    1..=3 => {
                        a.playing = c.width != 1;
                        a.loading = c.width == 2;
                    }
                    _ => return Err(UNSUPPORTED),
                }
                if c.height != 0 {
                    a.loops = c.height - 1;
                }
                if c.cols != 0 {
                    origin = now;
                    a.current = frame_index(c.cols, count)? as u32;
                }
                if c.rows != 0 {
                    let i = frame_index(c.rows, count)?;
                    if c.z != 0 {
                        a.frames[i].duration_ms = c.z.max(0) as u32;
                    }
                }
            }
            b'd' => {
                origin = now;
                let i = if c.rows == 0 {
                    a.current as usize
                } else {
                    frame_index(c.rows, count)?
                };
                if count == 1 {
                    return Err(INVALID);
                }
                a.frames.remove(i);
                if i < a.current as usize || a.current as usize == count - 1 {
                    a.current -= 1;
                }
            }
            b'f' | b'c' => self.compose(&mut a, c, data)?,
            _ => return Err(INVALID),
        }
        self.started = a.playing.then_some(origin);
        a.revision = revision;
        self.png.clone_from(&a.frames[0].png);
        self.animation = Some(a);
        Ok(())
    }

    fn compose(&self, a: &mut ImageAnimation, c: Control, data: &[u8]) -> Result<()> {
        let count = a.frames.len();
        let (source, target, base, replace) = if c.action == b'f' {
            if c.x_offset > 1 {
                return Err(UNSUPPORTED);
            }
            let target = if c.rows == 0 {
                count
            } else {
                frame_index(c.rows, count)?
            };
            if target == count && count >= super::MAX_COUNT {
                return Err(TOO_BIG);
            }
            let base = if target < count { c.rows } else { c.cols };
            (normalize(c, data)?, target, base, c.x_offset == 1)
        } else {
            let src = frame_index(c.rows, count)?;
            let target = frame_index(c.cols, count)?;
            if src == target {
                return Err(INVALID);
            }
            let image = Image {
                width: self.width,
                height: self.height,
                png: a.frames[src].png.clone(),
                animation: None,
                started: None,
            };
            let view = image.crop(Control {
                x: c.x_offset,
                y: c.y_offset,
                ..c
            })?;
            (view, target, c.cols, c.still)
        };
        if source.width > self.width.saturating_sub(c.x)
            || source.height > self.height.saturating_sub(c.y)
        {
            return Err(INVALID);
        }
        let mut out = if base == 0 {
            c.y_offset.to_be_bytes().repeat(self.pixels())
        } else {
            unpack(&a.frames[frame_index(base, count)?].png, self.pixels())?
        };
        let src = unpack(&source.png, source.pixels())?;
        for (row, line) in src.chunks_exact((source.width * 4) as usize).enumerate() {
            let start = ((row + c.y as usize) * self.width as usize + c.x as usize) * 4;
            let dest = &mut out[start..start + line.len()];
            if replace {
                dest.copy_from_slice(line);
            } else {
                for (d, s) in dest
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(line.as_chunks::<4>().0)
                {
                    blend(d, s);
                }
            }
        }
        let png = encode(self.width, self.height, &out)?.png;
        if target == count {
            a.frames.push(ImageFrame {
                png,
                duration_ms: 40,
            });
        } else {
            a.frames[target].png = png;
        }
        if c.action == b'f' && c.z != 0 {
            a.frames[target].duration_ms = c.z.max(0) as u32;
        }
        Ok(())
    }
}

#[test]
fn graphics_animation_lifetime_pause_uses_elapsed_time() {
    let c = Control {
        width: 2,
        height: 1,
        format: 24,
        ..Control::default()
    };
    let mut image = normalize(c, &[255, 0, 0, 0, 255, 0]).unwrap();
    let now = Instant::now();
    image
        .edit(
            Control {
                action: b'f',
                width: 1,
                height: 1,
                format: 32,
                x: 1,
                cols: 1,
                z: 75,
                ..Control::default()
            },
            &[0, 0, 255, 128],
            1,
            now,
        )
        .unwrap();
    image
        .edit(
            Control {
                action: b'a',
                width: 3,
                height: 3,
                rows: 1,
                z: 50,
                ..Control::default()
            },
            &[],
            2,
            now,
        )
        .unwrap();
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../tests/graphics.json")).unwrap();
    for sample in fixture["samples"].as_array().unwrap() {
        let mut paused = image.clone();
        let elapsed = std::time::Duration::from_millis(sample[0].as_u64().unwrap());
        let attached = image.animation_at(now + elapsed).unwrap();
        assert_eq!(attached.elapsed_ms, sample[0].as_u64().unwrap());
        let visible = sample[1].as_u64().unwrap() as usize;
        assert_eq!(attached.frame_at(attached.elapsed_ms).unwrap().0, visible);
        let mut deleted = image.clone();
        deleted
            .edit(
                Control {
                    action: b'd',
                    delete: b'F',
                    ..Control::default()
                },
                &[],
                3,
                now + elapsed,
            )
            .unwrap();
        assert_eq!(deleted.png, attached.frames[1 - visible].png);
        assert_eq!(deleted.animation.as_ref().unwrap().frames.len(), 1);
        paused
            .edit(
                Control {
                    action: b'a',
                    width: 1,
                    ..Control::default()
                },
                &[],
                3,
                now + elapsed,
            )
            .unwrap();
        let a = paused.animation.unwrap();
        assert!(!a.playing);
        assert_eq!(a.current, sample[1].as_u64().unwrap() as u32);
        assert_eq!(a.frame_at(u64::MAX), Some((a.current as usize, None)));
    }
}

#[test]
fn graphics_loading_preserves_progress_and_excludes_wait_time() {
    use std::time::Duration;
    let pixel = Control {
        width: 1,
        height: 1,
        format: 24,
        ..Control::default()
    };
    let mut image = normalize(pixel, &[255, 0, 0]).unwrap();
    let now = Instant::now();
    let at = |ms| now + Duration::from_millis(ms);
    image
        .edit(
            Control {
                action: b'a',
                width: 2,
                rows: 1,
                z: 100,
                ..Control::default()
            },
            &[],
            1,
            now,
        )
        .unwrap();
    let append = Control {
        action: b'f',
        z: 100,
        ..pixel
    };
    image.edit(append, &[0, 255, 0], 2, at(60)).unwrap();
    let early = image.animation_at(at(60)).unwrap();
    assert_eq!(early.elapsed_ms, 60);
    assert_eq!(early.frame_at(early.elapsed_ms), Some((0, Some(100))));
    let waiting = image.animation_at(at(900)).unwrap();
    assert_eq!(waiting.frame_at(waiting.elapsed_ms), Some((1, None)));
    image.edit(append, &[0, 0, 255], 3, at(900)).unwrap();
    let late = image.animation_at(at(900)).unwrap();
    assert_eq!(late.elapsed_ms, 200);
    assert_eq!(late.frame_at(late.elapsed_ms), Some((2, None)));
    image
        .edit(
            Control {
                action: b'a',
                width: 1,
                ..Control::default()
            },
            &[],
            4,
            at(1000),
        )
        .unwrap();
    let paused = image.animation_at(at(1100)).unwrap();
    assert!(!paused.playing && !paused.loading);
    assert_eq!(paused.frame_at(0), Some((2, None)));
}
