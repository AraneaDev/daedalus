//! Branch drawing range. Use the shaped font whenever it supplies a single
//! cell glyph. Otherwise reserve a space and paint a mask in that cell.
use super::{Buffer, RowSpan};
use glyphon::{ContentType, CustomGlyph, RasterizeCustomGlyphRequest, RasterizedCustomGlyph};
use std::collections::HashSet;

const FIRST: u16 = 0xf5d0;
const LAST: u16 = 0xf60d;

pub(super) fn align_rows(rows: &mut [Vec<CustomGlyph>], origin: f32, cell_h: f32) {
    for (index, row) in rows.iter_mut().enumerate() {
        let top = origin + index as f32 * cell_h;
        let bottom = origin + (index + 1) as f32 * cell_h;
        for glyph in row {
            glyph.height = bottom.round() - top.round();
        }
    }
}

fn fallback_id(text: &str, glyph_id: u16, advance: f32, width: f32) -> Option<u16> {
    if text.len() != 3 || (glyph_id != 0 && (advance - width).abs() <= 0.001) {
        return None;
    }
    let id = text.chars().next()? as u16;
    (FIRST..=LAST).contains(&id).then_some(id)
}

pub(super) fn fallback(
    spans: &mut [RowSpan],
    buffer: &Buffer,
    (width, height): (f32, f32),
) -> Vec<CustomGlyph> {
    let mut glyphs = Vec::new();
    if !spans.iter().any(|span| {
        span.text
            .contains(|c| ('\u{f5d0}'..='\u{f60d}').contains(&c))
    }) {
        return glyphs;
    }
    let mut replace = HashSet::new();
    let mut shift = 0.;
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            let text = &run.text[glyph.start..glyph.end];
            let Some(id) = fallback_id(text, glyph.glyph_id, glyph.w, width) else {
                continue;
            };
            if !replace.insert(glyph.start) {
                continue;
            }
            let x = glyph.x + shift;
            glyphs.push(CustomGlyph {
                id,
                left: x.round(),
                top: 0.,
                width: (x + width).round() - x.round(),
                height,
                color: glyph.color_opt,
                snap_to_physical_pixel: true,
                metadata: 0,
            });
            shift += width - glyph.w;
        }
    }
    if !replace.is_empty() {
        let mut offset = 0;
        for span in spans {
            let len = span.text.len();
            span.text = span
                .text
                .char_indices()
                .map(|(i, c)| {
                    if replace.contains(&(offset + i)) {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
            offset += len;
        }
    }
    glyphs
}

// Straight lines and quarter turns, named by the edges they connect.
// 1 = down/right, 2 = down/left, 3 = up/right, 4 = up/left.
const PATHS: [&str; 24] = [
    "1", "2", "3", "4", "v3", "v1", "31", "v4", "v2", "42", "h2", "h1", "12", "h4", "h3", "34",
    "v43", "v21", "h24", "h31", "v41", "v32", "h41", "h32",
];
const ARMS: [&str; 16] = [
    "", "r", "l", "lr", "d", "u", "ud", "rd", "ld", "ur", "ul", "udr", "udl", "dlr", "ulr", "udlr",
];

fn coverage(index: usize, x: f32, y: f32, w: f32, h: f32) -> f32 {
    let half = (w * 0.08).max(0.65);
    let stroke = |distance: f32| (half + 0.5 - distance.abs()).clamp(0., 1.);
    let r = w.min(h);
    match index {
        0 => stroke(y),
        1 => stroke(x),
        2 => stroke(y) * (0.5 - x / (2. * w)),
        3 => stroke(y) * (0.5 + x / (2. * w)),
        4 => stroke(x) * (0.5 - y / (2. * h)),
        5 => stroke(x) * (0.5 + y / (2. * h)),
        6..30 => PATHS[index - 6]
            .bytes()
            .map(|path| match path {
                b'h' => stroke(y),
                b'v' => stroke(x),
                _ => {
                    let u = if matches!(path, b'1' | b'3') { x } else { -x };
                    let v = if matches!(path, b'1' | b'2') { y } else { -y };
                    stroke((r - u).max(0.).hypot((r - v).max(0.)) - r)
                }
            })
            .fold(0., f32::max),
        _ => {
            let arms = ARMS[(index - 30) / 2];
            let mut ink: f32 = 0.;
            if arms.contains(if x < 0. { 'l' } else { 'r' }) {
                ink = stroke(y);
            }
            if arms.contains(if y < 0. { 'u' } else { 'd' }) {
                ink = ink.max(stroke(x));
            }
            let d = x.hypot(y) - r * 0.68;
            if index.is_multiple_of(2) {
                ink.max((half + 0.5 - d).clamp(0., 1.))
            } else {
                stroke(d).max(ink * (d + 0.5).clamp(0., 1.))
            }
        }
    }
}

pub(super) fn rasterize(request: RasterizeCustomGlyphRequest) -> Option<RasterizedCustomGlyph> {
    if !(FIRST..=LAST).contains(&request.id) {
        return super::super::workbench_icons::rasterize(request);
    }
    let (w, h) = (request.width, request.height);
    if w == 0 || h == 0 {
        return None;
    }
    let (cx, cy) = (f32::from(w) / 2., f32::from(h) / 2.);
    let mut data = Vec::with_capacity(usize::from(w) * usize::from(h));
    for row in 0..h {
        for col in 0..w {
            let alpha = coverage(
                usize::from(request.id - FIRST),
                f32::from(col) + 0.5 - cx,
                f32::from(row) + 0.5 - cy,
                cx,
                cy,
            );
            data.push((alpha * 255.).round() as u8);
        }
    }
    Some(RasterizedCustomGlyph {
        data,
        content_type: ContentType::Mask,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn branch_glyphs_preserve_a_present_cell_compatible_font() {
        for id in FIRST..=LAST {
            let text = char::from_u32(u32::from(id)).unwrap().to_string();
            assert_eq!(fallback_id(&text, 7, 8.25, 8.25), None);
            assert_eq!(fallback_id(&text, 0, 8.25, 8.25), Some(id));
            assert_eq!(fallback_id(&text, 7, 9.0, 8.25), Some(id));
        }
        assert_eq!(fallback_id("\u{f5cf}", 0, 9., 8.), None);
        assert_eq!(fallback_id("\u{f60e}", 0, 9., 8.), None);
    }

    #[test]
    fn branch_glyphs_join_vertical_lines_across_cached_fractional_rows() {
        let height = 19.0 * 0.8;
        let mut rows: Vec<_> = (0..12)
            .map(|_| {
                vec![CustomGlyph {
                    id: 0xf5d1,
                    left: 0.,
                    top: 0.,
                    width: 8.,
                    height,
                    color: None,
                    snap_to_physical_pixel: true,
                    metadata: 0,
                }]
            })
            .collect();
        for origin in [0., 12.35, 18.8] {
            align_rows(&mut rows, origin, height);
            let mut end = origin.round();
            for (index, row) in rows.iter().enumerate() {
                let top = (origin + index as f32 * height).round();
                assert_eq!(end, top, "seam at row {index}");
                let glyph = &row[0];
                let mask = rasterize(RasterizeCustomGlyphRequest {
                    id: glyph.id,
                    width: 8,
                    height: glyph.height.round() as u16,
                    x_bin: glyphon::cosmic_text::SubpixelBin::Zero,
                    y_bin: glyphon::cosmic_text::SubpixelBin::Zero,
                    scale: 1.,
                })
                .unwrap()
                .data;
                assert!(mask.chunks(8).all(|line| line[4] > 100));
                end = top + glyph.height.round();
            }
            assert_eq!(end, (origin + rows.len() as f32 * height).round());
        }
    }

    #[test]
    fn branch_glyphs_keep_the_last_marker_at_column_63() {
        use super::super::*;
        let mut fonts = FontSystem::new();
        let family = select_mono_family(&fonts);
        let attrs = Attrs::new().family(family.as_deref().map_or(Family::Monospace, Family::Name));
        let sample = format!("|{}|", ('\u{f5d0}'..='\u{f60d}').collect::<String>());
        let row = GridRow {
            images: vec![],
            links: vec![],
            wraps: false,
            wrap_column: None,
            row_index: 0,
            abs_row: 0,
            cells: sample
                .chars()
                .map(|c| daedalus_proto::Cell {
                    text: c.to_string(),
                    ..Default::default()
                })
                .collect(),
        };
        for scale in [1., 1.25, 2.] {
            let (w, h) = measure_cell_size(&mut fonts, family.as_deref(), scale);
            let metrics = Metrics::new(FONT_SIZE_LOGICAL * scale, h);
            let mut buffer = Buffer::new(&mut fonts, metrics);
            let glyphs = shape_terminal_row(
                &mut fonts,
                &mut buffer,
                &row,
                metrics,
                (80. * w, w, h),
                &attrs,
                &Theme::dark(),
            );
            let layout = buffer.layout_runs().next().unwrap();
            assert!((layout.glyphs.last().unwrap().x - 63. * w).abs() < 0.1);
            assert!(layout.glyphs.iter().all(|g| g.glyph_id != 0));
            for glyph in glyphs {
                let col = f32::from(glyph.id - FIRST + 1);
                assert_eq!(glyph.left, (col * w).round());
                assert_eq!(glyph.left + glyph.width, ((col + 1.) * w).round());
            }
        }
    }

    #[test]
    fn branch_glyphs_have_distinct_masks_and_connect_at_cell_edges() {
        for (w, h) in [(8, 19), (11, 24), (17, 38)] {
            let mut masks = HashSet::new();
            for id in FIRST..=LAST {
                let mask = rasterize(RasterizeCustomGlyphRequest {
                    id,
                    width: w,
                    height: h,
                    x_bin: glyphon::cosmic_text::SubpixelBin::Zero,
                    y_bin: glyphon::cosmic_text::SubpixelBin::Zero,
                    scale: 1.,
                })
                .unwrap()
                .data;
                assert_eq!(mask.len(), usize::from(w * h));
                assert!(mask.iter().any(|&a| a > 100));
                if id == FIRST {
                    assert!(
                        mask.chunks(usize::from(w))
                            .any(|line| line.iter().all(|&a| a > 100))
                    );
                }
                assert!(masks.insert(mask), "duplicate {id:x}");
            }
        }
    }
}
