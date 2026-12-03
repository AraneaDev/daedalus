use super::{Appearance, BOARD_ITEM_GAP, Rows, label};
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use std::cell::RefCell;
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) const BOARD_TEXT_INSET: f32 = 9.;
pub(crate) const BOARD_CONTEXT_FONT_SIZE: f32 = 14.;
pub(crate) const BOARD_CONTEXT_LINE_HEIGHT: f32 = 19.6;
pub(crate) const BOARD_CONTEXT_POLICY_FONT_SIZE: f32 = 13.;
pub(crate) const BOARD_CONTEXT_POLICY_LINE_HEIGHT: f32 = 18.2;
pub(crate) const BOARD_EXPLANATION_FONT_SIZE: f32 = 12.;
pub(crate) const BOARD_EXPLANATION_LINE_HEIGHT: f32 = 16.;
pub(crate) const BOARD_META_SIZE: f32 = 12.;
pub(crate) const BOARD_META_LINE_HEIGHT: f32 = 16.;
pub(crate) const BOARD_RESULT_SIZE: f32 = 13.;
pub(crate) const BOARD_RESULT_LINE_HEIGHT: f32 = 18.;
pub(crate) const INBOX_MESSAGE_SIZE: f32 = 13.;
pub(crate) const INBOX_MESSAGE_LINE_HEIGHT: f32 = 18.;
pub(super) struct BoardLabelLayout {
    fonts: FontSystem,
    geometry: Option<(f32, f32)>,
    labels: HashMap<String, BoardLabelLines>,
    messages: HashMap<String, BoardLabelLines>,
    results: HashMap<String, BoardLabelLines>,
    context: Option<WrappedLabel>,
    context_policy: Option<WrappedLabel>,
    section_status: Option<WrappedLabel>,
    explanations: HashMap<String, Option<WrappedLabel>>,
}

struct WrappedLabel {
    text: String,
    width: f32,
    scale: f32,
    font: f32,
    lines: usize,
    line_width: f32,
}

struct BoardLabelLines {
    lines: Vec<String>,
    seen: bool,
}

thread_local! {
    pub(super) static BOARD_LABEL_LAYOUT: RefCell<BoardLabelLayout> = RefCell::new(BoardLabelLayout {
        fonts: FontSystem::new(),
        geometry: None,
        labels: HashMap::new(),
        messages: HashMap::new(),
        results: HashMap::new(),
        context: None,
        context_policy: None,
        section_status: None,
        explanations: HashMap::new(),
    });
}

pub(super) fn wrapped_label_lines(
    text: &str,
    width: f32,
    scale: f32,
    appearance: Appearance,
) -> usize {
    measure_board_label(text, width, scale, appearance).0
}

pub(super) fn measure_board_label(
    text: &str,
    width: f32,
    scale: f32,
    appearance: Appearance,
) -> (usize, f32) {
    use glyphon::cosmic_text::Wrap;

    BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
        let BoardLabelLayout {
            fonts,
            context,
            context_policy,
            section_status,
            explanations,
            ..
        } = layout;
        let (cached, font, line_height) = match appearance {
            Appearance::Context => (context, BOARD_CONTEXT_FONT_SIZE, BOARD_CONTEXT_LINE_HEIGHT),
            Appearance::ContextPolicy => (
                context_policy,
                BOARD_CONTEXT_POLICY_FONT_SIZE,
                BOARD_CONTEXT_POLICY_LINE_HEIGHT,
            ),
            Appearance::AttentionTitle | Appearance::ParticipantHeading { .. } => (
                explanations.entry(text.into()).or_default(),
                BOARD_CONTEXT_FONT_SIZE,
                BOARD_CONTEXT_LINE_HEIGHT,
            ),
            Appearance::SectionStatus { .. } | Appearance::BoardFeedback { .. } => (
                section_status,
                BOARD_EXPLANATION_FONT_SIZE,
                BOARD_EXPLANATION_LINE_HEIGHT,
            ),
            _ => (
                explanations.entry(text.into()).or_default(),
                BOARD_EXPLANATION_FONT_SIZE,
                BOARD_EXPLANATION_LINE_HEIGHT,
            ),
        };
        if let Some(label) = cached
            && label.text == text
            && label.width == width
            && label.scale == scale
            && label.font == font
        {
            return (label.lines, label.line_width);
        }
        let mut buffer = Buffer::new(fonts, Metrics::new(font * scale, line_height * scale));
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_size(width.is_finite().then_some(width.max(1.)), None);
        buffer.set_text(
            text,
            &Attrs::new().family(Family::SansSerif),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(fonts, false);
        let (lines, line_width) = buffer
            .layout_runs()
            .fold((0, 0_f32), |(lines, width), run| {
                (lines + 1, width.max(run.line_w))
            });
        let lines = lines.max(1);
        *cached = Some(WrappedLabel {
            text: text.into(),
            width,
            scale,
            font,
            lines,
            line_width,
        });
        (lines, line_width)
    })
}

fn board_label_lines(
    fonts: &mut FontSystem,
    text: &str,
    width: f32,
    scale: f32,
    appearance: Appearance,
) -> Vec<String> {
    use glyphon::cosmic_text::{LineIter, Wrap};

    let (size, line, family) = match appearance {
        Appearance::MessageBody => (
            INBOX_MESSAGE_SIZE,
            INBOX_MESSAGE_LINE_HEIGHT,
            Family::Monospace,
        ),
        Appearance::ResultBody => (
            BOARD_RESULT_SIZE,
            BOARD_RESULT_LINE_HEIGHT,
            Family::SansSerif,
        ),
        _ => (BOARD_META_SIZE, BOARD_META_LINE_HEIGHT, Family::SansSerif),
    };
    let mut buffer = Buffer::new(fonts, Metrics::new(size * scale, line * scale));
    let attrs = Attrs::new().family(family);
    buffer.set_wrap(Wrap::None);
    let mut fits = |candidate: &str| {
        buffer.set_text(candidate, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        buffer.layout_runs().all(|run| run.line_w <= width)
    };

    let mut lines = Vec::new();
    for (range, _) in LineIter::new(text) {
        let authored = &text[range];
        if authored.is_empty() {
            lines.push(String::new());
            continue;
        }
        let ends: Vec<_> = authored
            .grapheme_indices(true)
            .skip(1)
            .map(|(index, _)| index)
            .chain(std::iter::once(authored.len()))
            .collect();
        let mut start = 0;
        let mut remaining = ends.as_slice();
        while !remaining.is_empty() {
            // Search near the visible line before probing longer prefixes.
            let mut probe = 32.min(remaining.len());
            let mut known_fit = 0;
            while fits(&authored[start..remaining[probe - 1]]) {
                known_fit = probe;
                if probe == remaining.len() {
                    break;
                }
                probe = (probe * 2).min(remaining.len());
            }
            let fitting = known_fit
                + remaining[known_fit..probe].partition_point(|end| fits(&authored[start..*end]));
            let last = remaining[fitting.saturating_sub(1)];
            let word_end = (last < authored.len())
                .then(|| {
                    authored[start..last]
                        .grapheme_indices(true)
                        .rev()
                        .find(|(_, grapheme)| grapheme.chars().all(char::is_whitespace))
                        .map(|(index, grapheme)| start + index + grapheme.len())
                        .filter(|&end| {
                            !authored[start..end].trim().is_empty() && fits(&authored[start..end])
                        })
                })
                .flatten();
            let end = word_end.unwrap_or(last);
            lines.push(authored[start..end].to_owned());
            remaining = &remaining[remaining.partition_point(|offset| *offset <= end)..];
            start = end;
        }
    }
    if text.is_empty() || text.ends_with(['\r', '\n']) {
        lines.push(String::new());
    }
    lines
}

impl BoardLabelLayout {
    pub(super) fn prepare(&mut self, width: f32, scale: f32) {
        let geometry = Some((width, scale));
        if self.geometry != geometry {
            self.geometry = geometry;
            self.labels.clear();
            self.messages.clear();
            self.results.clear();
        }
    }

    pub(super) fn append(
        &mut self,
        rows: &mut Rows,
        text: &str,
        width: f32,
        scale: f32,
        appearance: Appearance,
    ) {
        let labels = match appearance {
            Appearance::MessageBody => &mut self.messages,
            Appearance::ResultBody => &mut self.results,
            _ => &mut self.labels,
        };
        let cached = if let Some(cached) = labels.get_mut(text) {
            cached
        } else {
            let lines = board_label_lines(&mut self.fonts, text, width, scale, appearance);
            labels
                .entry(text.into())
                .or_insert(BoardLabelLines { lines, seen: false })
        };
        cached.seen = true;
        rows.extend(
            cached
                .lines
                .iter()
                .map(|line| vec![label(line, appearance)]),
        );
    }

    pub(super) fn retain_visible_labels(&mut self) {
        for labels in [&mut self.labels, &mut self.messages] {
            labels.retain(|_, cached| std::mem::take(&mut cached.seen));
        }
    }
}

pub(super) fn board_label_width(span: f32, scale: f32) -> f32 {
    (span - (BOARD_ITEM_GAP + 2. * BOARD_TEXT_INSET) * scale).max(1.)
}

pub(super) fn append_brief_lines(
    rows: &mut Rows,
    fields: impl IntoIterator<Item = String>,
    result: Option<&str>,
    span: f32,
    scale: f32,
) {
    let width = board_label_width(span, scale);
    BOARD_LABEL_LAYOUT.with_borrow_mut(|layout| {
        layout.prepare(width, scale);
        for field in fields {
            layout.append(rows, &field, width, scale, Appearance::BriefLine);
        }
        if let Some(result) = result {
            layout.append(rows, result, width, scale, Appearance::ResultBody);
        }
        layout.retain_visible_labels();
    });
}

#[cfg(test)]
#[test]
fn inbox_label_wrap_keeps_all_source_characters() {
    let mut fonts = FontSystem::new();
    let width = 112.;
    let text = format!(
        "Queued · Review the build\r\n\n  Verify\tthe logs\r{} שלום 🌏",
        "W".repeat(96)
    );
    let lines = board_label_lines(&mut fonts, &text, width, 1., Appearance::BoardMeta);
    assert!(lines.iter().any(String::is_empty));
    assert!(lines.iter().any(|line| line.starts_with("  Verify")));
    assert_eq!(lines.concat(), text.replace(['\r', '\n'], ""));
    for line in &lines {
        assert_eq!(
            board_label_lines(&mut fonts, line, width, 1., Appearance::BoardMeta),
            std::slice::from_ref(line)
        );
    }
}
