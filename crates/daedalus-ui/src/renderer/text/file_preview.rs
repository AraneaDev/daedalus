use super::{CHROME_FONT_SIZE_LOGICAL, CHROME_LINE_HEIGHT_LOGICAL};
use crate::layout::picker::ChoicePickerLayout;
use crate::text_measure::with_text_measure;
use glyphon::{Attrs, Buffer, Family, Metrics, Shaping, cosmic_text::Wrap};

/// Shape in the same family, size and scale as the picker. Use source order
/// for the cuts even when a bidirectional paragraph draws in visual order.
pub fn file_preview_rows(page: &str, layout: &ChoicePickerLayout) -> Vec<String> {
    let unit = layout.unit;
    let available = (layout.row(0).width - 24. * unit).max(1.);
    let metrics = Metrics::new(
        CHROME_FONT_SIZE_LOGICAL * unit,
        CHROME_LINE_HEIGHT_LOGICAL * unit,
    );
    let attrs = Attrs::new().family(Family::SansSerif);
    with_text_measure(|measure| {
        let fonts = &mut measure.fonts;
        let mut buffer = Buffer::new(fonts, metrics);
        buffer.set_wrap(Wrap::None);
        buffer.set_size(None, None);
        let mut rows = Vec::new();
        for line in page.lines() {
            let line = line.replace('\t', "    ").replace(char::is_control, "�");
            buffer.set_text(&line, &attrs, Shaping::Advanced, None);
            buffer.shape_until_scroll(fonts, false);
            let mut glyphs: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs).collect();
            glyphs.sort_by_key(|g| g.start);
            let mut start = 0;
            let mut width = 0.;
            for cluster in glyphs.chunk_by(|a, b| a.start == b.start) {
                let advance = cluster.iter().map(|g| g.w).sum::<f32>();
                let at = cluster[0].start;
                if width + advance > available && at > start {
                    rows.push(line[start..at].to_owned());
                    start = at;
                    width = 0.;
                }
                width += advance;
            }
            rows.push(line[start..].to_owned());
        }
        rows
    })
}
