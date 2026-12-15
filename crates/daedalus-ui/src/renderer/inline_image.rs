use super::{QuadInstance, Rect, Rgba};
use base64::prelude::*;
use daedalus_proto::GridRow;
use std::{cell::RefCell, collections::VecDeque, io::Cursor, rc::Rc};

struct Pixels {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

type Cache = VecDeque<(String, Rc<Pixels>)>;
thread_local! {
    static CACHE: RefCell<Cache> = const { RefCell::new(VecDeque::new()) };
}

// Pane IDs and image numbers can be reused. Cache only exact encoded matches.
fn pixels(encoded: &str) -> Option<Rc<Pixels>> {
    if encoded.len() > 2 * 1024 * 1024 {
        return None;
    }
    CACHE.with_borrow_mut(|cache| {
        if let Some((_, data)) = cache.iter().find(|(key, _)| key == encoded) {
            return Some(data.clone());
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
        let data = Rc::new(Pixels {
            width,
            height,
            rgba,
        });
        if cache.len() >= 4 {
            cache.pop_front();
        }
        cache.push_back((encoded.to_owned(), data.clone()));
        Some(data)
    })
}

pub(super) fn draw(
    quads: &mut Vec<QuadInstance>,
    rows: &[GridRow],
    viewport: Rect,
    cell: (f32, f32),
) {
    let count = rows.iter().map(|row| row.images.len()).sum::<usize>();
    if count == 0 {
        return;
    }
    // Bound the frame cost even for noisy images with no adjacent matching colors.
    let budget = 65536 / count;
    for (index, row) in rows.iter().enumerate() {
        for image in &row.images {
            let rect = Rect::new(
                viewport.x + f32::from(image.col) * cell.0,
                viewport.y + (index as f32 - f32::from(image.row_offset)) * cell.1,
                f32::from(image.cols) * cell.0,
                f32::from(image.rows) * cell.1,
            );
            if rect.intersection(viewport).is_some()
                && let Some(data) = pixels(&image.png)
            {
                paint(quads, &data, rect, viewport, budget);
            }
        }
    }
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
    assert!(pixels("invalid").is_none());
}
