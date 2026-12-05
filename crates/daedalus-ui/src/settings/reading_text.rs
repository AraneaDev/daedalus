use super::OutputRow;
use glyphon::Family;
use std::collections::HashMap;

pub(crate) const OUTPUT_ROW: f32 = 22.;
pub(crate) const OUTPUT_INSET: f32 = 11.;
const OUTPUT_CODE_FONT: f32 = 13.;
const OUTPUT_CAPTION_FONT: f32 = 12.;
const OUTPUT_VALUE_FONT: f32 = 14.;
pub(crate) const REPORT_FONT: f32 = 13.;
pub(crate) const REPORT_LINE: f32 = 18.;
pub(crate) const REPORT_INSET: f32 = 11.;

type WrappedTextStyle = (u32, u32, u32, bool);

struct WrappedTextMeasure {
    fonts: glyphon::FontSystem,
    lines: HashMap<WrappedTextStyle, HashMap<String, usize>>,
    cached_lines: usize,
    cached_bytes: usize,
}

thread_local! {
    static WRAPPED_TEXT: std::cell::RefCell<WrappedTextMeasure> = std::cell::RefCell::new(WrappedTextMeasure {
        fonts: glyphon::FontSystem::new(),
        lines: Default::default(),
        cached_lines: 0,
        cached_bytes: 0,
    });
}

pub(super) fn wrapped_lines(
    text: &str,
    width: f32,
    font: f32,
    line_height: f32,
    monospace: bool,
) -> usize {
    use glyphon::{Attrs, Buffer, Metrics, Shaping, cosmic_text::Wrap};

    WRAPPED_TEXT.with_borrow_mut(|cache| {
        let style = (
            width.to_bits(),
            font.to_bits(),
            line_height.to_bits(),
            monospace,
        );
        if let Some(lines) = cache.lines.get(&style).and_then(|lines| lines.get(text)) {
            return *lines;
        }
        let mut buffer = Buffer::new(&mut cache.fonts, Metrics::new(font, line_height));
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_size(Some(width.max(1.)), None);
        let family = if monospace {
            Family::Monospace
        } else {
            Family::SansSerif
        };
        buffer.set_text(text, &Attrs::new().family(family), Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut cache.fonts, false);
        let lines = buffer.layout_runs().count().max(1);
        const CACHE_BYTES: usize = 1024 * 1024;
        if cache.cached_lines == 65_536 || cache.cached_bytes + text.len() > CACHE_BYTES {
            cache.lines.clear();
            cache.cached_lines = 0;
            cache.cached_bytes = 0;
        }
        if text.len() <= CACHE_BYTES {
            cache
                .lines
                .entry(style)
                .or_default()
                .insert(text.to_owned(), lines);
            cache.cached_lines += 1;
            cache.cached_bytes += text.len();
        }
        lines
    })
}

pub(crate) struct OutputColumn<'a> {
    pub(crate) text: &'a str,
    pub(crate) width: f32,
    pub(crate) font_size: f32,
    pub(crate) family: Family<'static>,
    pub(crate) muted: bool,
}

impl OutputColumn<'_> {
    pub(crate) fn text_width(&self, unit: f32) -> f32 {
        self.width - 2. * OUTPUT_INSET * unit
    }

    pub(crate) fn line_count(&self, unit: f32) -> usize {
        wrapped_lines(
            self.text,
            self.text_width(unit),
            self.font_size * unit,
            OUTPUT_ROW * unit,
            self.family == Family::Monospace,
        )
    }
}

pub(crate) fn output_columns(
    row: OutputRow<'_>,
    width: f32,
    unit: f32,
) -> impl Iterator<Item = OutputColumn<'_>> {
    let primary = |text, width, font_size, family| OutputColumn {
        text,
        width,
        font_size,
        family,
        muted: false,
    };
    let (first, second) = match row {
        OutputRow::Metadata(caption, value) => {
            let caption_width = (152. * unit).min(width * 0.42);
            (
                OutputColumn {
                    text: caption,
                    width: caption_width,
                    font_size: OUTPUT_CAPTION_FONT,
                    family: Family::SansSerif,
                    muted: true,
                },
                Some(primary(
                    value,
                    width - caption_width,
                    OUTPUT_VALUE_FONT,
                    Family::SansSerif,
                )),
            )
        }
        OutputRow::Heading(text) => (
            primary(text, width, OUTPUT_VALUE_FONT, Family::SansSerif),
            None,
        ),
        OutputRow::Code(text) => (
            primary(text, width, OUTPUT_CODE_FONT, Family::Monospace),
            None,
        ),
    };
    std::iter::once(first).chain(second)
}

pub(super) fn output_line_count(row: OutputRow<'_>, width: f32, unit: f32) -> usize {
    output_columns(row, width, unit)
        .map(|column| column.line_count(unit))
        .fold(1, usize::max)
}
