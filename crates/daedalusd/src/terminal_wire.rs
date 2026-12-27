use daedalus_proto::{
    Cell, GridDelta, GridRow, MAX_FRAME_SIZE, ServerEvent, terminal_grid::LinkSpan,
};

// Leave space for the response, terminal state, and update batch headers.
pub(crate) const MAX_GRID_ROW_BYTES: usize = MAX_FRAME_SIZE - 256 * 1024;
// Conservative MessagePack bounds for record headers and compact Cell fields,
// exclusive of cell text and URL bytes.
const IMAGE_BYTES: usize = 2 * 1024 * 1024;
const ROW_BYTES: usize = 96;
const CELL_BYTES: usize = 33;
const LINK_BYTES: usize = 24;
const FRAME_BYTES: usize = 8 * 1024;

pub(crate) fn retained_delta_bytes(delta: &GridDelta) -> usize {
    let rows = delta.dirty_rows.iter().map(|row| {
        row.cells.capacity() * size_of::<Cell>()
            + row
                .cells
                .iter()
                .map(|cell| cell.text.capacity())
                .sum::<usize>()
            + row.images.capacity() * size_of::<daedalus_proto::InlineImage>()
            + row
                .images
                .iter()
                .map(|image| {
                    image.png.capacity()
                        + image.animation.as_ref().map_or(0, |a| {
                            a.frames.capacity() * size_of::<daedalus_proto::ImageFrame>()
                                + a.frames.iter().map(|f| f.png.capacity()).sum::<usize>()
                        })
                })
                .sum::<usize>()
            + row.links.capacity() * size_of::<LinkSpan>()
            + row
                .links
                .iter()
                .map(|link| link.url.capacity())
                .sum::<usize>()
    });
    let insight = delta.insight.as_ref().map_or(0, |insight| {
        insight.phase.capacity() + insight.diagnostic.as_ref().map_or(0, String::capacity)
    });
    size_of::<ServerEvent>()
        + delta.dirty_rows.capacity() * size_of::<GridRow>()
        + rows.sum::<usize>()
        + insight
        + delta
            .activity
            .as_ref()
            .map_or(0, |activity| activity.title.capacity())
}

// A placement may span many rows but its PNG travels on a single row.
fn bound_images(rows: &mut [GridRow]) -> usize {
    let mut remaining = IMAGE_BYTES;
    for row in rows {
        row.images.retain(|image| {
            let frames = image.animation.as_ref().map_or(0, |a| {
                a.frames.iter().map(|f| f.png.len() + 64).sum::<usize>()
            });
            let Some(left) = remaining.checked_sub(image.png.len() + 256 + frames) else {
                return false;
            };
            remaining = left;
            true
        });
    }
    IMAGE_BYTES - remaining
}

/// A fixed budget by viewport dimensions keeps snapshots and deltas consistent
/// even if long text or hyperlinks on a different row change.
pub(crate) fn bound_viewport(rows: &mut [GridRow], cols: u16, height: u16) -> usize {
    let per_row = (MAX_GRID_ROW_BYTES - IMAGE_BYTES) / usize::from(height.max(1));
    let available = per_row.saturating_sub(ROW_BYTES + usize::from(cols) * CELL_BYTES);
    FRAME_BYTES
        + bound_images(rows)
        + rows
            .iter_mut()
            .map(|row| bound_row(row, available))
            .sum::<usize>()
}

/// A history page can mix rows from different terminal widths. Its cell count
/// is already bounded by the terminal engine before rows are copied.
pub(crate) fn bound_history(rows: &mut [GridRow]) {
    bound_images(rows);
    let cells = rows.iter().map(|row| row.cells.len()).sum::<usize>();
    let available = (MAX_GRID_ROW_BYTES - IMAGE_BYTES)
        .saturating_sub(rows.len() * ROW_BYTES + cells * CELL_BYTES);
    if cells > 0 {
        for row in rows {
            let budget = (available as u64 * row.cells.len() as u64 / cells as u64) as usize;
            bound_row(row, budget);
        }
    }
}

fn bound_row(row: &mut GridRow, available: usize) -> usize {
    let cells = row.cells.len();
    let mut text = row.cells.iter().map(|cell| cell.text.len()).sum::<usize>();
    if text > available {
        // Keep the entire cell array and its base glyphs. The backend retains
        // full text for search and transcript operations.
        let per_cell = available / cells;
        for cell in &mut row.cells {
            cell.text.truncate(cell.text.floor_char_boundary(per_cell));
        }
        text = row.cells.iter().map(|cell| cell.text.len()).sum();
    }
    let mut remaining = available.saturating_sub(text);
    let keep_link = |link: &LinkSpan| {
        let size = LINK_BYTES + link.url.len();
        if size <= remaining {
            remaining -= size;
            true
        } else {
            false
        }
    };
    row.links.retain(keep_link);
    ROW_BYTES + cells * CELL_BYTES + available - remaining
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::{CellFlags, Color, write_frame};

    #[test]
    fn inline_placements_share_a_frame_budget() {
        let image = daedalus_proto::InlineImage {
            id: 1,
            col: 0,
            cols: 1,
            rows: 1,
            row_offset: 0,
            png: "A".repeat(IMAGE_BYTES / 2),
            x_offset: 0,
            y_offset: 0,
            z: 0,
            animation: None,
        };
        let row = GridRow {
            images: vec![image],
            links: vec![],
            wraps: false,
            wrap_column: None,
            row_index: 0,
            abs_row: 0,
            cells: vec![Cell::default()],
        };
        let mut rows = vec![row.clone(), row];
        let bytes = bound_viewport(&mut rows, 1, 2);
        assert!(bytes > IMAGE_BYTES / 2);
        assert_eq!(rows[0].images.len(), 1);
        assert!(rows[1].images.is_empty());
    }

    #[tokio::test]
    async fn a_dense_viewport_row_fits_its_encoded_budget() {
        let cols = 512;
        let height = 512;
        let mut row = GridRow {
            images: Vec::new(),
            links: vec![LinkSpan {
                start: 5,
                end: 9,
                url: "https://example.test/guide".into(),
            }],
            wraps: true,
            wrap_column: Some(cols),
            row_index: height - 1,
            abs_row: u64::MAX,
            cells: vec![
                Cell {
                    text: format!("é{}", "\u{301}".repeat(125)),
                    fg: Color::Rgb(232, 173, 221),
                    underline: Color::Default,
                    bg: Color::Rgb(155, 198, 250),
                    flags: CellFlags::all(),
                    width: 1,
                };
                usize::from(cols)
            ],
        };
        let bytes = bound_viewport(std::slice::from_mut(&mut row), cols, height);
        assert_eq!(row.cells.len(), usize::from(cols));
        assert!(row.cells.iter().all(|cell| cell.text.starts_with('é')));
        let mut encoded = Vec::new();
        write_frame(&mut encoded, &row).await.unwrap();
        assert!(encoded.len() - 4 <= bytes - FRAME_BYTES);
        assert!(bytes - FRAME_BYTES <= MAX_GRID_ROW_BYTES / usize::from(height));
    }
}
