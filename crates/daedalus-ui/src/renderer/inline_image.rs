use super::{QuadInstance, Rect, Rgba};
use crate::state::PaneViewState;
use base64::prelude::*;
use daedalus_proto::{GridRow, InlineImage};
use std::{
    collections::VecDeque,
    io::Cursor,
    time::{Duration, Instant},
};

struct Pixels {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Images {
    cache: VecDeque<(String, Pixels, bool)>,
    pub foreground: Vec<QuadInstance>,
    pub deadline: Option<Instant>,
}

impl Images {
    pub fn begin(&mut self) {
        self.deadline = None;
        for (_, _, used) in &mut self.cache {
            *used = false;
        }
    }

    pub fn finish(&mut self, quads: &mut Vec<QuadInstance>) {
        self.cache.retain(|(_, _, used)| *used);
        quads.append(&mut self.foreground);
    }

    // Pane IDs and image numbers can be reused. Cache only exact encoded matches.
    fn pixels(&mut self, encoded: &str) -> Option<&Pixels> {
        if encoded.len() > 2 * 1024 * 1024 {
            return None;
        }
        if let Some(i) = self.cache.iter().position(|(key, _, _)| key == encoded) {
            self.cache[i].2 = true;
            return Some(&self.cache[i].1);
        }
        let bytes = BASE64_STANDARD.decode(encoded).ok()?;
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_limits(png::Limits {
            bytes: 8 * 1024 * 1024,
        });
        decoder.set_ignore_text_chunk(true);
        let mut reader = decoder.read_info().ok()?;
        let info = reader.info();
        let (width, height) = (info.width as usize, info.height as usize);
        if width > 2048
            || height > 2048
            || width * height > 1_048_576
            || info.color_type != png::ColorType::Rgba
            || info.bit_depth != png::BitDepth::Eight
            || info.animation_control.is_some()
        {
            return None;
        }
        let mut rgba = vec![0; width * height * 4];
        reader.next_frame(&mut rgba).ok()?;
        let data = Pixels {
            width,
            height,
            rgba,
        };
        if self.cache.len() >= 4 {
            self.cache.pop_front();
        }
        self.cache.push_back((encoded.to_owned(), data, true));
        Some(&self.cache.back()?.1)
    }
}

pub(super) struct Frame<'a> {
    pub images: &'a mut Images,
    pub cell: (f32, f32),
    pub now: Instant,
}

impl Frame<'_> {
    pub fn draw(
        &mut self,
        quads: &mut Vec<QuadInstance>,
        pane: &PaneViewState,
        rows: &[GridRow],
        viewport: Rect,
        backgrounds: impl FnOnce(&mut Vec<QuadInstance>),
    ) {
        let prefix = pane.rows_above_viewport();
        let prefix = &prefix[prefix.len().saturating_sub(usize::from(u16::MAX))..];
        let mut placements = Vec::new();
        for (index, line) in prefix.iter().chain(rows).enumerate() {
            let row = index as isize - prefix.len() as isize;
            for image in &line.images {
                let rect = bounds(image, row, viewport, self.cell);
                if rect.intersection(viewport).is_some() {
                    placements.push((rect, image));
                }
            }
        }
        if placements.is_empty() {
            backgrounds(quads);
            return;
        }
        placements.sort_by_key(|(_, image)| image.z);
        // Keep the entire pane within one sampling budget across all layers.
        let budget = 65536 / placements.len();
        if budget == 0 {
            backgrounds(quads);
            return;
        }
        let mut backgrounds = Some(backgrounds);
        let mut foreground = std::mem::take(&mut self.images.foreground);
        for (rect, image) in placements {
            if image.z >= -(1 << 30)
                && let Some(draw) = backgrounds.take()
            {
                draw(quads);
            }
            let (png, deadline) = image
                .animation
                .as_ref()
                .and_then(|animation| {
                    let (start, seed) = pane.image_start(image.id, animation.revision)?;
                    let local = self.now.saturating_duration_since(start).as_millis() as u64;
                    let (index, next) = animation.frame_at(seed.saturating_add(local))?;
                    let deadline =
                        next.and_then(|ms| start.checked_add(Duration::from_millis(ms - seed)));
                    Some((animation.frames[index].png.as_str(), deadline))
                })
                .unwrap_or((&image.png, None));
            let target = if image.z >= 0 {
                &mut foreground
            } else {
                &mut *quads
            };
            if let Some(data) = self.images.pixels(png) {
                paint(target, data, rect, viewport, budget);
                if let Some(next) = deadline {
                    self.images.deadline =
                        Some(self.images.deadline.map_or(next, |old| old.min(next)));
                }
            }
        }
        self.images.foreground = foreground;
        if let Some(draw) = backgrounds {
            draw(quads);
        }
    }
}

fn bounds(image: &InlineImage, row: isize, viewport: Rect, cell: (f32, f32)) -> Rect {
    let x = (image.x_offset as f32).min((cell.0 - 1.).max(0.));
    let y = (image.y_offset as f32).min((cell.1 - 1.).max(0.));
    Rect::new(
        viewport.x + f32::from(image.col) * cell.0 + x,
        viewport.y + (row as f32 - f32::from(image.row_offset)) * cell.1 + y,
        f32::from(image.cols) * cell.0 - x,
        f32::from(image.rows) * cell.1 - y,
    )
}

fn paint(quads: &mut Vec<QuadInstance>, data: &Pixels, rect: Rect, clip: Rect, budget: usize) {
    if budget == 0 {
        return;
    }
    let mut w = data.width.min(rect.width.ceil() as usize);
    let mut h = data.height.min(rect.height.ceil() as usize);
    while w * h > budget {
        if w >= h {
            w = w.div_ceil(2);
        } else {
            h = h.div_ceil(2);
        }
    }
    let dx = rect.width / w as f32;
    let dy = rect.height / h as f32;
    for y in 0..h {
        let start = (y * data.height / h) * data.width;
        let sample = |x: usize| {
            let offset = 4 * (start + x * data.width / w);
            &data.rgba[offset..offset + 4]
        };
        let mut x = 0;
        while x < w {
            let first = x;
            let color = sample(x);
            x += 1;
            while x < w && sample(x) == color {
                x += 1;
            }
            let run = Rect::new(
                rect.x + dx * first as f32,
                rect.y + dy * y as f32,
                dx * (x - first) as f32,
                dy,
            );
            if color[3] != 0
                && let Some(visible) = run.intersection(clip)
            {
                quads.push(QuadInstance::new(
                    visible,
                    Rgba::from_rgba_u8(color[0], color[1], color[2], color[3]),
                ));
            }
        }
    }
}

#[test]
fn clips_inline_pixels_after_scroll_and_resize() {
    let mut quads = Vec::new();
    let data = Pixels {
        width: 2,
        height: 2,
        rgba: vec![255; 16],
    };
    paint(
        &mut quads,
        &data,
        Rect::new(15., 0., 20., 20.),
        Rect::new(10., 10., 10., 8.),
        4,
    );
    assert_eq!(quads.len(), 1);
    assert_eq!(quads[0].rect, [15., 10., 5., 8.]);
    assert!(Images::default().pixels("invalid").is_none());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::test_support::{make_pane_summary, make_row};
    use daedalus_proto::{GridDelta, ImageAnimation, PaneRole, WorkspaceId};

    #[derive(serde::Deserialize)]
    struct Fixture {
        placement: InlineImage,
        animation: ImageAnimation,
        loading_samples: Vec<(u64, usize, Option<u64>)>,
        samples: Vec<(u64, usize, Option<u64>)>,
    }

    fn fixture() -> Fixture {
        serde_json::from_str(include_str!("../../../daedalus-vt/tests/graphics.json")).unwrap()
    }

    fn pane() -> PaneViewState {
        PaneViewState::from_summary(make_pane_summary(WorkspaceId::new(), PaneRole::Agent))
    }

    fn update(pane: &mut PaneViewState, images: Vec<InlineImage>) {
        let mut row = make_row(0, 0, "");
        row.images = images;
        pane.apply_delta(GridDelta {
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
            pane_id: pane.summary.id,
            seq: pane.last_seq + 1,
            cols: 5,
            rows: 2,
            cursor: Default::default(),
            history_generation: 0,
            scrollback_len: None,
            dirty_rows: vec![row, make_row(1, 1, "x")],
        });
    }

    const VIEW: Rect = Rect::new(10., 20., 50., 32.);
    const CELL: (f32, f32) = (10., 16.);

    #[test]
    fn graphics_transfer_bounds() {
        let image = fixture().placement;
        assert_eq!(bounds(&image, 0, VIEW, CELL), Rect::new(32., 7., 38., 29.));
        let mut pane = pane();
        let mut back = image.clone();
        back.z = i32::MIN;
        let mut middle = image.clone();
        middle.z = -1;
        update(&mut pane, vec![image, middle, back]);
        let mut images = Images::default();
        let mut quads = Vec::new();
        let bg = QuadInstance::new(VIEW, Rgba::from_rgba_u8(0, 0, 0, 255));
        Frame {
            images: &mut images,
            now: Instant::now(),
            cell: CELL,
        }
        .draw(&mut quads, &pane, pane.visible_rows(), VIEW, |q| q.push(bg));
        assert_eq!(quads.len(), 5);
        assert_eq!(quads[2], bg);
        images.finish(&mut quads);
        assert_eq!(quads.len(), 7);
        for layer in [0, 3, 5] {
            assert_eq!(quads[layer].rect, [32., 20., 19., 16.]);
            assert_eq!(quads[layer + 1].rect, [51., 20., 9., 16.]);
        }
        assert_eq!(images.cache.len(), 1);
    }

    #[test]
    fn graphics_transfer_bounds_reveals_earlier_anchor() {
        let mut pane = pane();
        let mut image = fixture().placement;
        // The daemon already clipped one row. Reveal another row locally.
        image.rows = 3;
        update(&mut pane, vec![image]);
        pane.set_rendered_rows(1);
        assert!(pane.reveal_live_row(1));
        assert!(pane.visible_rows()[0].images.is_empty());
        for copy in [false, true] {
            if copy {
                pane.begin_copy_mode();
            }
            let mut images = Images::default();
            let mut quads = Vec::new();
            Frame {
                images: &mut images,
                now: Instant::now(),
                cell: CELL,
            }
            .draw(&mut quads, &pane, pane.visible_rows(), VIEW, |_| {});
            images.finish(&mut quads);
            assert_eq!(quads.len(), 2);
            assert_eq!(quads[0].rect, [32., 20., 19., 16.]);
            assert_eq!(quads[1].rect, [51., 20., 9., 16.]);
        }
    }

    #[test]
    fn graphics_animation_lifetime_late_attachment() {
        let Fixture {
            mut placement,
            mut animation,
            ..
        } = fixture();
        let mut pane = pane();
        animation.elapsed_ms = 60;
        placement.animation = Some(animation.clone());
        update(&mut pane, vec![placement.clone()]);
        let (start, seed) = pane.image_start(placement.id, animation.revision).unwrap();
        assert_eq!(seed, 60);
        // Further snapshots of this revision must not reset the local timeline.
        animation.elapsed_ms = 90;
        placement.animation = Some(animation.clone());
        update(&mut pane, vec![placement.clone()]);
        assert_eq!(
            pane.image_start(placement.id, animation.revision),
            Some((start, seed))
        );
        let mut images = Images::default();
        for (elapsed, index, next) in [(0, 1, Some(65)), (65, 0, Some(115)), (190, 1, None)] {
            let at = |ms| start + Duration::from_millis(ms);
            let mut quads = Vec::new();
            images.begin();
            Frame {
                images: &mut images,
                now: at(elapsed),
                cell: CELL,
            }
            .draw(&mut quads, &pane, pane.visible_rows(), VIEW, |_| {});
            images.finish(&mut quads);
            assert_eq!(images.deadline, next.map(at));
            assert_eq!(images.cache[0].0, animation.frames[index].png);
        }
        animation.revision += 1;
        placement.animation = Some(animation.clone());
        let id = placement.id;
        update(&mut pane, vec![placement]);
        assert_eq!(pane.image_start(id, animation.revision).unwrap().1, 90);
    }

    #[test]
    fn graphics_loading_hidden_reconnect_and_late_frame() {
        let Fixture {
            mut placement,
            mut animation,
            loading_samples,
            ..
        } = fixture();
        animation.loading = true;
        animation.loops = 0;
        for frame in &mut animation.frames {
            frame.duration_ms = 100;
        }
        let mut pane = pane();
        let mut images = Images::default();
        for (elapsed, index, next) in loading_samples.into_iter().chain([(200, 2, None)]) {
            if index == 2 {
                update(&mut pane, Vec::new());
                assert!(pane.image_start(placement.id, animation.revision).is_none());
                animation.revision += 1;
                animation.elapsed_ms = elapsed;
                // Red and blue, distinct from both preceding frames.
                animation.frames.push(daedalus_proto::ImageFrame {
                    png: "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8AAQv8BD/kD/YURmXYAAAAASUVORK5CYII=".into(),
                    duration_ms: 100,
                });
            }
            placement.animation = Some(animation.clone());
            update(&mut pane, vec![placement.clone()]);
            let (start, seed) = pane.image_start(placement.id, animation.revision).unwrap();
            let at = |ms| start + Duration::from_millis(ms - seed);
            let mut quads = Vec::new();
            images.begin();
            Frame {
                images: &mut images,
                now: at(elapsed),
                cell: CELL,
            }
            .draw(&mut quads, &pane, pane.visible_rows(), VIEW, |_| {});
            images.finish(&mut quads);
            assert_eq!(images.deadline, next.map(at));
            assert_eq!(images.cache[0].0, animation.frames[index].png);
            images.begin();
            images.finish(&mut quads);
            assert!(images.deadline.is_none() && images.cache.is_empty());
        }
    }

    #[test]
    fn graphics_animation_lifetime() {
        let Fixture {
            mut placement,
            mut animation,
            samples,
            ..
        } = fixture();
        let mut pane = pane();
        placement.animation = Some(animation.clone());
        update(&mut pane, vec![placement.clone()]);
        let (start, seed) = pane.image_start(placement.id, animation.revision).unwrap();
        assert_eq!(seed, 0);
        let mut images = Images::default();
        for (elapsed, index, next) in samples {
            let at = |ms| start + Duration::from_millis(ms);
            let mut quads = Vec::new();
            // The previous frame may have been hidden, with no pending wakeup.
            images.begin();
            Frame {
                images: &mut images,
                cell: CELL,
                now: at(elapsed),
            }
            .draw(&mut quads, &pane, pane.visible_rows(), VIEW, |_| {});
            images.finish(&mut quads);
            assert_eq!(images.deadline, next.map(at));
            assert_eq!(images.cache[0].0, animation.frames[index].png);
            assert_eq!(quads.len(), 2);
            images.begin();
            images.finish(&mut quads);
            assert!(images.deadline.is_none() && images.cache.is_empty());
        }
        update(&mut pane, Vec::new());
        assert!(pane.image_start(placement.id, animation.revision).is_none());
        animation.current = 1;
        animation.playing = false;
        assert_eq!(animation.frame_at(500), Some((1, None)));
        animation.playing = true;
        animation.loops = 0;
        assert_eq!(animation.frame_at(500), Some((1, Some(575))));
        animation.frames[1].duration_ms = 0;
        assert_eq!(animation.frame_at(500), Some((0, None)));
        animation.frames[0].duration_ms = 0;
        assert_eq!(animation.frame_at(500), Some((1, None)));
    }
}
