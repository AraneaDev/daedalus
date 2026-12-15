use super::{Control, INVALID, Result, TOO_BIG, UNSUPPORTED};
use base64::prelude::*;
use png::{BitDepth, ColorType};

pub(super) struct Image {
    pub png: String,
    width: u32,
    height: u32,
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
    let mut encoded = Vec::new();
    let mut encoder = png::Encoder::new(&mut encoded, width, height);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|_| INVALID)?;
    writer.write_image_data(&rgba).map_err(|_| INVALID)?;
    writer.finish().map_err(|_| INVALID)?;
    Ok(Image {
        width,
        height,
        png: BASE64_STANDARD.encode(encoded),
    })
}

#[test]
fn repeated_placements_charge_full_encoded_and_decoded_sizes() {
    use super::{Graphics, MAX_BYTES, Placement};
    let mut store = Graphics::default();
    store.images.insert(
        7,
        Image {
            width: 1024,
            height: 1024,
            png: "x".repeat(MAX_BYTES / 2),
        },
    );
    let place = || Placement {
        id: 7,
        top: 0,
        col: 0,
        cols: 1,
        rows: 1,
        alternate: false,
    };
    store.placements.push(place());
    assert_eq!(store.check_placement(&store.images[&7], None), Err(TOO_BIG));
    store.images.get_mut(&7).unwrap().png.clear();
    store.placements.extend([place(), place()]);
    assert!(store.check_placement(&store.images[&7], None).is_ok());
    store.placements.push(place());
    assert_eq!(store.check_placement(&store.images[&7], None), Err(TOO_BIG));
}
