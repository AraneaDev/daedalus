use super::{
    Appearance, BOARD_CONTEXT_FONT_SIZE, BOARD_CONTEXT_LINE_HEIGHT, BOARD_CONTEXT_POLICY_FONT_SIZE,
    BOARD_CONTEXT_POLICY_LINE_HEIGHT, BOARD_EXPLANATION_FONT_SIZE, BOARD_EXPLANATION_LINE_HEIGHT,
    BOARD_ITEM_GAP, BOARD_META_LINE_HEIGHT, BOARD_META_SIZE, BOARD_RESULT_LINE_HEIGHT,
    BOARD_RESULT_SIZE, BOARD_TEXT_INSET, MESSAGE_BODY_LINE_HEIGHT, MESSAGE_BODY_SIZE, Rows, label,
};
use crate::text_measure::{TextMeasure, with_text_measure};
use glyphon::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;

/// Board label measurements, kept in the shared [`TextMeasure`].
#[derive(Default)]
pub(crate) struct BoardLabelCaches {
    geometry: Option<(f32, f32)>,
    labels: HashMap<String, BoardLabelLines>,
    messages: HashMap<String, BoardLabelLines>,
    result: Option<ResultLabel>,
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
    seen: bool,
}

struct BoardLabelLines {
    lines: Vec<String>,
    seen: bool,
}

struct ResultLabel {
    text: String,
    lines: Vec<String>,
}

pub(super) struct BoardLabelLayout<'a> {
    fonts: &'a mut FontSystem,
    caches: &'a mut BoardLabelCaches,
}

pub(super) fn with_board_label_layout<R>(f: impl FnOnce(&mut BoardLabelLayout<'_>) -> R) -> R {
    with_text_measure(|measure| {
        let TextMeasure {
            fonts,
            board_labels,
            ..
        } = measure;
        f(&mut BoardLabelLayout {
            fonts,
            caches: board_labels,
        })
    })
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

    with_text_measure(|measure| {
        let TextMeasure {
            fonts,
            board_labels:
                BoardLabelCaches {
                    context,
                    context_policy,
                    section_status,
                    explanations,
                    ..
                },
            ..
        } = measure;
        let (cached, font, line_height) = match appearance {
            Appearance::Context => (context, BOARD_CONTEXT_FONT_SIZE, BOARD_CONTEXT_LINE_HEIGHT),
            Appearance::ContextPolicy => (
                context_policy,
                BOARD_CONTEXT_POLICY_FONT_SIZE,
                BOARD_CONTEXT_POLICY_LINE_HEIGHT,
            ),
            Appearance::AttentionTitle => (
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
            label.seen = true;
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
            seen: true,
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
            MESSAGE_BODY_SIZE,
            MESSAGE_BODY_LINE_HEIGHT,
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

impl BoardLabelLayout<'_> {
    pub(super) fn prepare(&mut self, width: f32, scale: f32) {
        let geometry = Some((width, scale));
        let caches = &mut *self.caches;
        if caches.geometry != geometry {
            caches.geometry = geometry;
            caches.labels.clear();
            caches.messages.clear();
            caches.result = None;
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
        let lines = if appearance == Appearance::ResultBody {
            let cached = match self.caches.result.as_ref() {
                Some(cached) if cached.text == text => cached,
                _ => self.caches.result.insert(ResultLabel {
                    text: text.into(),
                    lines: board_label_lines(self.fonts, text, width, scale, appearance),
                }),
            };
            &cached.lines
        } else {
            let labels = if appearance == Appearance::MessageBody {
                &mut self.caches.messages
            } else {
                &mut self.caches.labels
            };
            let cached = if let Some(cached) = labels.get_mut(text) {
                cached
            } else {
                let lines = board_label_lines(self.fonts, text, width, scale, appearance);
                labels
                    .entry(text.into())
                    .or_insert(BoardLabelLines { lines, seen: false })
            };
            cached.seen = true;
            &cached.lines
        };
        // A wrapped event's lines sit one under the other, not a padded row each.
        let wrapped = appearance == Appearance::BoardMeta && lines.len() > 1;
        let count = lines.len();
        rows.extend(lines.iter().enumerate().map(|(index, line)| {
            let appearance = if wrapped {
                Appearance::BoardMetaWrapped {
                    first: index == 0,
                    last: index + 1 == count,
                }
            } else {
                appearance
            };
            vec![label(line, appearance)]
        }));
    }

    pub(super) fn retain_visible_labels(&mut self) {
        for labels in [&mut self.caches.labels, &mut self.caches.messages] {
            labels.retain(|_, cached| std::mem::take(&mut cached.seen));
        }
    }
}

pub(super) fn finish_layout() {
    // Both the list and the inspector can measure labels during one layout.
    with_text_measure(|measure| {
        measure.board_labels.explanations.retain(|_, entry| {
            entry
                .as_mut()
                .is_some_and(|label| std::mem::take(&mut label.seen))
        });
    });
}

pub(super) fn board_label_width(span: f32, scale: f32) -> f32 {
    (span - (BOARD_ITEM_GAP + 2. * BOARD_TEXT_INSET) * scale).max(1.)
}

#[cfg(test)]
mod label_cache_tests {
    use super::super::{AgentBoard, Details, layout};
    use super::*;
    use crate::{layout::Rect, state::AppState};
    use daedalus_proto::{
        WorkspaceId,
        agent_bus::{Board, Event, EventKind, Outcome, Task},
    };
    use uuid::Uuid;

    const BOUNDS: Rect = Rect::new(0., 0., 600., 720.);

    fn state() -> AppState {
        let workspace = Some(WorkspaceId::new());
        let mut state = AppState::new();
        state.active_workspace_id = workspace;
        state.agent_board = AgentBoard {
            workspace,
            supported: true,
            snapshot: Some(Board::default()),
            ..AgentBoard::default()
        };
        state
    }

    #[test]
    fn layout_releases_measurements_for_rejected_proposal_titles() {
        let mut state = state();
        let goals = ["Review the logs", "Inspect the trace", "Verify the build"];
        for goal in goals {
            let proposals = &mut state.agent_board.snapshot.as_mut().unwrap().proposals;
            proposals.push(Task {
                id: Uuid::new_v4(),
                from: "lead".into(),
                to: "worker".into(),
                goal: goal.into(),
                done_when: String::new(),
                artifacts: Vec::new(),
                claimed: false,
                claimed_at_ms: None,
                created_at_ms: 0,
            });

            let board = layout(&state, BOUNDS, 1.);
            assert!(
                board.items.iter().any(|item| {
                    item.appearance == Appearance::AttentionTitle && item.label == goal
                }),
                "proposal title must be visible"
            );
            assert_eq!(board, layout(&state, BOUNDS, 1.));
            with_text_measure(|measure| {
                assert!(measure.board_labels.explanations.contains_key(goal));
            });
            state
                .agent_board
                .snapshot
                .as_mut()
                .unwrap()
                .proposals
                .clear();
            assert!(
                layout(&state, BOUNDS, 1.)
                    .items
                    .iter()
                    .all(|item| item.appearance != Appearance::AttentionTitle
                        || item.label != goal)
            );
        }

        with_text_measure(|measure| {
            let retained: Vec<_> = goals
                .iter()
                .filter(|&&goal| measure.board_labels.explanations.contains_key(goal))
                .collect();
            assert!(
                retained.is_empty(),
                "retained rejected titles: {retained:?}"
            );
        });
    }

    #[test]
    fn compact_activity_layout_keeps_only_the_latest_wrapped_result() {
        let mut state = state();
        for sequence in 1..=4 {
            state.agent_board.timeline.push(Event {
                sequence,
                kind: EventKind::TaskFinished {
                    name: "worker".into(),
                    task: Uuid::new_v4(),
                    outcome: Outcome::Completed,
                    result: format!("Run {sequence} finished\n{}", "Build log ".repeat(20)),
                },
                at_ms: 0,
            });
        }
        for sequence in [1, 2, 3, 4, 1] {
            state.agent_board.details = Some(Details::Result(sequence));
            let board = layout(&state, BOUNDS, 1.);
            let result: Vec<_> = board
                .items
                .iter()
                .filter(|item| item.appearance == Appearance::ResultBody)
                .map(|item| item.label.as_str())
                .collect();
            assert!(result.len() > 2, "result must wrap across several lines");
            assert_eq!(
                result.concat(),
                format!("Run {sequence} finished{}", "Build log ".repeat(20))
            );
            assert_eq!(board, layout(&state, BOUNDS, 1.));
            state.agent_board.details = None;
            let _ = layout(&state, BOUNDS, 1.);
        }

        with_text_measure(|measure| {
            assert_eq!(
                measure
                    .board_labels
                    .result
                    .as_ref()
                    .map(|result| result.text.as_str()),
                Some(format!("Run 1 finished\n{}", "Build log ".repeat(20)).as_str())
            );
        });
    }

    /// The top and bottom of the text of each event line, in the order drawn, with whether the
    /// line starts and ends its event.
    fn event_lines(board: &super::super::BoardLayout) -> Vec<(f32, f32, bool, bool)> {
        use super::super::{BOARD_META_EVENT_PAD, BOARD_META_LINE_HEIGHT};
        board
            .items
            .iter()
            .filter_map(|item| match item.appearance {
                Appearance::BoardMeta => Some((
                    item.rect.y + BOARD_META_EVENT_PAD,
                    item.rect.y + BOARD_META_EVENT_PAD + BOARD_META_LINE_HEIGHT,
                    true,
                    true,
                )),
                Appearance::BoardMetaWrapped { first, last } => {
                    let top = item.rect.y + if first { BOARD_META_EVENT_PAD } else { 0. };
                    Some((top, top + BOARD_META_LINE_HEIGHT, first, last))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn wrapped_events_keep_their_lines_tight_and_the_gap_between_events() {
        let mut state = state();
        let long = "builder with a rather long name ".repeat(6);
        let events = [long.clone(), long, "short".to_string()];
        for (sequence, by) in events.into_iter().enumerate() {
            state.agent_board.timeline.push(Event {
                sequence: sequence as u64 + 1,
                kind: EventKind::TaskCancelled {
                    by,
                    task: Uuid::new_v4(),
                    to: "worker".into(),
                },
                at_ms: 0,
            });
        }
        let board = layout(&state, Rect::new(0., 0., 390., 1400.), 1.);
        let lines = event_lines(&board);
        // The line count depends on the platform font, so only that two events wrap is checked.
        assert!(
            lines.iter().filter(|line| line.2 && !line.3).count() >= 2,
            "two events wrap at 390 px: {lines:?}"
        );
        assert!(lines.last().is_some_and(|line| line.2 && line.3));
        for pair in lines.windows(2) {
            let gap = pair[1].0 - pair[0].1;
            if pair[0].3 {
                // Between events: what two single-line events keep apart.
                assert!((gap - 8.).abs() < 0.01, "events sit {gap} apart: {lines:?}");
            } else {
                // Within one event the lines follow each other.
                assert!(gap.abs() < 0.01, "wrapped lines sit {gap} apart: {lines:?}");
            }
        }
    }

    #[test]
    fn reset_drops_cached_board_measurements() {
        let mut state = state();
        state
            .agent_board
            .snapshot
            .as_mut()
            .unwrap()
            .proposals
            .push(Task {
                id: Uuid::new_v4(),
                from: "lead".into(),
                to: "worker".into(),
                goal: "Review the logs".into(),
                done_when: String::new(),
                artifacts: Vec::new(),
                claimed: false,
                claimed_at_ms: None,
                created_at_ms: 0,
            });
        let board = layout(&state, BOUNDS, 1.);

        with_text_measure(|measure| {
            assert!(!measure.board_labels.explanations.is_empty());
            measure.reset();
            assert!(measure.board_labels.explanations.is_empty());
        });
        assert_eq!(board, layout(&state, BOUNDS, 1.));
    }
}

#[cfg(test)]
#[test]
fn message_label_wrap_keeps_all_source_characters() {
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
