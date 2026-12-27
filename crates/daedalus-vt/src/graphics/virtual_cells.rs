//! Resolve placeholder graphemes against the current window, never a saved
//! cursor position. Only outgoing cells are blanked, preserving scrollback.
use super::{Control, MAX_BYTES, MAX_COUNT, MAX_PIXELS, Store, pixels::Image, store::Placement};
use daedalus_proto::{Cell, Color, GridRow, InlineImage};
use std::time::Instant;

fn number(color: Color) -> u32 {
    match color {
        Color::Default => 0,
        Color::Indexed(index) => index.into(),
        Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
    }
}

#[derive(Clone, Copy)]
struct Source {
    foreground: Color,
    underline: Color,
    row: u16,
    col: u16,
    high: u8,
}

impl Source {
    fn read(cell: &Cell, left: Option<Self>) -> Option<Self> {
        let mut marks = cell.text.chars().skip(1);
        let mut mark = || {
            marks
                .next()
                .and_then(|ch| DIACRITICS.binary_search(&(ch as u32)).ok())
                .map(|n| n as u16)
        };
        let left =
            left.filter(|prev| prev.foreground == cell.fg && prev.underline == cell.underline);
        let row = mark().or_else(|| left.map(|prev| prev.row)).unwrap_or(0);
        let left = left.filter(|prev| prev.row == row);
        let col = mark()
            .or_else(|| left.map(|prev| prev.col.saturating_add(1)))
            .unwrap_or(0);
        let left = left.filter(|prev| prev.col.checked_add(1) == Some(col));
        let high = match mark() {
            Some(value) => u8::try_from(value).ok()?,
            None => left.map_or(0, |prev| prev.high),
        };
        Some(Self {
            foreground: cell.fg,
            underline: cell.underline,
            row,
            col,
            high,
        })
    }

    fn template(self, store: &Store, alternate: bool) -> Option<usize> {
        let id = number(self.foreground) | (u32::from(self.high) << 24);
        let placement = number(self.underline);
        store.placements.iter().position(|p| {
            p.alternate == alternate
                && p.control.virtual_placement
                && p.control.id == id
                && (placement == 0 || p.control.placement == placement)
                && self.row < p.rows
                && self.col < p.cols
        })
    }
}

struct Fragment {
    template: usize,
    row: usize,
    col: u16,
    source: Source,
    cols: u16,
    rows: u16,
}

impl Fragment {
    fn append(&mut self, row: usize, col: u16, template: usize, source: Source) -> bool {
        if self.template == template
            && self.row == row
            && self.col + self.cols == col
            && self.source.row == source.row
            && self.source.col + self.cols == source.col
        {
            self.cols += 1;
            return true;
        }
        false
    }

    fn merge(&mut self, other: &Self) -> bool {
        if self.template == other.template
            && self.row + usize::from(self.rows) == other.row
            && self.col == other.col
            && self.cols == other.cols
            && self.source.col == other.source.col
            && self.source.row + self.rows == other.source.row
        {
            self.rows += 1;
            return true;
        }
        false
    }

    fn crop(&self, p: &Placement) -> Control {
        // Round both edges consistently. A single source pixel may span
        // multiple terminal cells when the image is enlarged.
        let slice = |start: u16, count: u16, total: u16, pixels: u32| {
            let edge = |n: u16| u32::from(n) * pixels / u32::from(total);
            let origin = edge(start);
            (origin, (edge(start + count) - origin).max(1))
        };
        let (x, w) = slice(self.source.col, self.cols, p.cols, p.view.width);
        let (y, h) = slice(self.source.row, self.rows, p.rows, p.view.height);
        Control {
            x,
            y,
            w,
            h,
            ..Control::default()
        }
    }
}

fn fragments(rows: &mut [GridRow], store: &Store, alternate: bool) -> Vec<Fragment> {
    let mut fragments: Vec<Fragment> = Vec::new();
    let mut runs: Vec<Fragment> = Vec::new();
    for (row, line) in rows.iter_mut().enumerate() {
        let mut left = None;
        for (x, cell) in line.cells.iter_mut().enumerate() {
            if !cell.text.starts_with('\u{10eeee}') {
                left = None;
                cell.underline = Color::Default;
                continue;
            }
            left = Source::read(cell, left);
            *cell = Cell {
                bg: cell.bg,
                ..Cell::default()
            };
            let Some(source) = left else { continue };
            let Some(template) = source.template(store, alternate) else {
                continue;
            };
            let col = x as u16;
            if runs
                .last_mut()
                .is_some_and(|run| run.append(row, col, template, source))
            {
                continue;
            }
            if runs.len() < MAX_COUNT {
                runs.push(Fragment {
                    template,
                    row,
                    col,
                    source,
                    cols: 1,
                    rows: 1,
                });
            }
        }
        for run in runs.drain(..) {
            if !fragments.iter_mut().any(|f| f.merge(&run)) && fragments.len() < MAX_COUNT {
                fragments.push(run);
            }
        }
    }
    fragments
}

impl Placement {
    fn position(
        &self,
        rows: &[GridRow],
        parts: &[Fragment],
        store: &Store,
    ) -> Option<(usize, u16, u16)> {
        if let Some((id, placement, dx, dy)) = self.virtual_parent {
            let origins = parts.iter().filter(|part| {
                let c = store.placements[part.template].control;
                c.id == id && c.placement == placement
            });
            let x = origins.clone().map(|f| f.col).min()?;
            let y = origins.map(|f| f.row).min()?;
            let col = u16::try_from(i64::from(x) + dx).ok()?;
            let row = i64::try_from(y).ok()?.checked_add(dy)?;
            let offset = u16::try_from((-row).max(0)).ok()?;
            let index = usize::try_from(row.max(0)).ok()?;
            return (offset < self.rows).then_some((index, col, offset));
        }
        let (anchor, offset) = self.anchor(rows.first()?.abs_row, self.alternate)?;
        Some((
            rows.iter().position(|row| row.abs_row == anchor)?,
            self.col,
            offset,
        ))
    }

    fn inline(
        &self,
        view: &Image,
        now: Instant,
        col: u16,
        cols: u16,
        rows: u16,
        row_offset: u16,
    ) -> InlineImage {
        InlineImage {
            id: self.control.id,
            col,
            cols,
            rows,
            row_offset,
            png: view.png.clone(),
            x_offset: self.control.x_offset,
            y_offset: self.control.y_offset,
            z: self.control.z,
            animation: view.animation_at(now),
        }
    }
}

#[derive(Default)]
struct Budget {
    count: usize,
    bytes: usize,
    pixels: usize,
}

impl Budget {
    fn admit(&mut self, view: &Image) -> bool {
        let (bytes, pixels) = view.cost();
        if self.count >= MAX_COUNT
            || self.bytes + bytes > MAX_BYTES
            || self.pixels + pixels > MAX_PIXELS
        {
            return false;
        }
        self.count += 1;
        self.bytes += bytes;
        self.pixels += pixels;
        true
    }
}

// Walk the acyclic placement chain before charging a visible descendant.
// Offscreen ancestors still provide coordinates, but use no render budget.
fn admit_chain(
    index: usize,
    store: &Store,
    positions: &[Option<(usize, u16, u16)>],
    budget: &mut Budget,
    decisions: &mut [Option<bool>],
) -> bool {
    if let Some(admitted) = decisions[index] {
        return admitted;
    }
    // Reject re-entry while walking ancestors, even if a later removal
    // changes which default placement matches the parent.
    decisions[index] = Some(false);
    let p = &store.placements[index];
    let parent_ok = p.virtual_parent.is_none()
        || store.parent(p.control).is_some_and(|parent| {
            store.placements[parent].control.virtual_placement
                || admit_chain(parent, store, positions, budget, decisions)
        });
    let admitted = parent_ok && (positions[index].is_none() || budget.admit(&p.view));
    decisions[index] = Some(admitted);
    admitted
}

pub(super) fn resolve(rows: &mut [GridRow], store: &Store, alternate: bool) {
    let parts = fragments(rows, store, alternate);
    let now = Instant::now();
    let mut budget = Budget::default();
    let positioned = |rows: &mut [GridRow], budget: &mut Budget, parents: Option<&[Fragment]>| {
        let mut positions = [None; MAX_COUNT];
        let mut decisions = [None; MAX_COUNT];
        for (i, p) in store.placements.iter().enumerate() {
            if p.alternate == alternate
                && !p.control.virtual_placement
                && p.virtual_parent.is_some() == parents.is_some()
            {
                positions[i] = p.position(rows, parents.unwrap_or_default(), store).filter(
                    |&(index, col, _)| {
                        rows.get(index)
                            .is_some_and(|row| usize::from(col) < row.cells.len())
                    },
                );
            }
        }
        // Keep stable paint order independent of the order of budget reservations.
        for (i, p) in store.placements.iter().enumerate() {
            if let Some((index, col, offset)) = positions[i]
                && admit_chain(i, store, &positions, budget, &mut decisions)
            {
                rows[index]
                    .images
                    .push(p.inline(&p.view, now, col, p.cols, p.rows, offset));
            }
        }
    };
    positioned(rows, &mut budget, None);
    if parts.is_empty() {
        return;
    }
    let mut admitted = Vec::new();
    // Decode at most once per template. The placement pixel budget also
    // bounds all temporary decoded source frames together.
    let mut decoded = std::collections::BTreeMap::new();
    for part in parts {
        if budget.count == MAX_COUNT {
            break;
        }
        let p = &store.placements[part.template];
        let cropped;
        let view = if part.cols == p.cols && part.rows == p.rows {
            p.view.as_ref()
        } else {
            let Ok(source) = decoded
                .entry(part.template)
                .or_insert_with(|| p.view.decode())
            else {
                continue;
            };
            let Ok(image) = source.crop(part.crop(p)) else {
                continue;
            };
            cropped = image;
            &cropped
        };
        if !budget.admit(view) {
            break;
        }
        let mut image = p.inline(view, now, part.col, part.cols, part.rows, 0);
        // Pixel offsets belong to the original top and left edges, never
        // to an interior edge exposed by an overwrite or window clipping.
        if part.source.col != 0 {
            image.x_offset = 0;
        }
        if part.source.row != 0 {
            image.y_offset = 0;
        }
        rows[part.row].images.push(image);
        admitted.push(part);
    }
    // A child cannot consume its own parent's last slot or use the
    // coordinates of a fragment omitted from this output.
    positioned(rows, &mut budget, Some(&admitted));
    for row in rows {
        row.images.sort_by_key(|image| image.z);
    }
}

// Sorted code points from the graphics protocol rowcolumn-diacritics.txt.
// The index is the coordinate, including for supplementary-plane marks.
const DIACRITICS: &[u32] = &[
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B, 0x034C,
    0x0350, 0x0351, 0x0352, 0x0357, 0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369,
    0x036A, 0x036B, 0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592,
    0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059C, 0x059D, 0x059E, 0x059F, 0x05A0, 0x05A1,
    0x05A8, 0x05A9, 0x05AB, 0x05AC, 0x05AF, 0x05C4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615,
    0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065A, 0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8,
    0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF, 0x06E0, 0x06E1, 0x06E2, 0x06E4, 0x06E7, 0x06E8, 0x06EB,
    0x06EC, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073A, 0x073D, 0x073F, 0x0740, 0x0741, 0x0743,
    0x0745, 0x0747, 0x0749, 0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE, 0x07EF, 0x07F0, 0x07F1, 0x07F3,
    0x0816, 0x0817, 0x0818, 0x0819, 0x081B, 0x081C, 0x081D, 0x081E, 0x081F, 0x0820, 0x0821, 0x0822,
    0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, 0x082D, 0x0951, 0x0953, 0x0954,
    0x0F82, 0x0F83, 0x0F86, 0x0F87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17, 0x1A75, 0x1A76,
    0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F, 0x1B70, 0x1B71,
    0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0, 0x1DC1, 0x1DC3, 0x1DC4,
    0x1DC5, 0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1, 0x1DD2, 0x1DD3, 0x1DD4, 0x1DD5,
    0x1DD6, 0x1DD7, 0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC, 0x1DDD, 0x1DDE, 0x1DDF, 0x1DE0, 0x1DE1,
    0x1DE2, 0x1DE3, 0x1DE4, 0x1DE5, 0x1DE6, 0x1DFE, 0x20D0, 0x20D1, 0x20D4, 0x20D5, 0x20D6, 0x20D7,
    0x20DB, 0x20DC, 0x20E1, 0x20E7, 0x20E9, 0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0, 0x2DE1, 0x2DE2,
    0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6, 0x2DE7, 0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC, 0x2DED, 0x2DEE,
    0x2DEF, 0x2DF0, 0x2DF1, 0x2DF2, 0x2DF3, 0x2DF4, 0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8, 0x2DF9, 0x2DFA,
    0x2DFB, 0x2DFC, 0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C, 0xA67D, 0xA6F0, 0xA6F1, 0xA8E0, 0xA8E1,
    0xA8E2, 0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9, 0xA8EA, 0xA8EB, 0xA8EC, 0xA8ED,
    0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8, 0xAABE, 0xAABF, 0xAAC1,
    0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38, 0x1D185, 0x1D186,
    0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242, 0x1D243, 0x1D244,
];
