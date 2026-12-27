use super::{
    Control, INVALID, MAX_BYTES, MAX_COUNT, MAX_PIXELS, Result, TOO_BIG, VtEngine,
    pixels::{self, Image},
};
use base64::prelude::*;
use std::{collections::BTreeMap, sync::Arc};

const MISSING: &str = "ENOENT:image not found";
const MAX_RAW: usize = 4 * 1024 * 1024;

// Anonymous uploads have no protocol handle. Keep their budget and
// lifetime independent of every possible u32 supplied by the client.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ImageKey {
    Named(u32),
    Anonymous(usize),
}

#[derive(Clone, Default)]
pub(super) struct Store {
    images: BTreeMap<ImageKey, Arc<Image>>,
    pub placements: Vec<Placement>,
    revision: u64,
}

#[derive(Clone)]
pub(super) struct Placement {
    key: ImageKey,
    pub control: Control,
    pub view: Arc<Image>,
    pub top: u64,
    pub col: u16,
    pub cols: u16,
    pub rows: u16,
    pub alternate: bool,
    pub virtual_parent: Option<(u32, u32, i64, i64)>,
}

impl Placement {
    pub fn follows_cells(&self) -> bool {
        self.control.virtual_placement || self.virtual_parent.is_some()
    }
}

fn decode(c: Control, data: &[u8]) -> Result<Vec<u8>> {
    let bytes = BASE64_STANDARD.decode(data).map_err(|_| INVALID)?;
    if !c.compressed {
        return Ok(bytes);
    }
    let limit = if c.format == 100 {
        MAX_RAW
    } else {
        c.width
            .saturating_mul(c.height)
            .saturating_mul(u32::from(c.format / 8)) as usize
    };
    if limit > MAX_RAW || c.size.is_some_and(|s| s as usize > limit) {
        return Err(TOO_BIG);
    }
    // Keep an exact cap even if the transfer omits S. Verify StreamEnd and
    // input consumption so truncation and concatenated streams both fail.
    let mut output = Vec::new();
    let mut stream = flate2::Decompress::new(true);
    let mut chunk = [0; 8192];
    loop {
        let start = stream.total_in() as usize;
        let status = stream
            .decompress(&bytes[start..], &mut chunk, flate2::FlushDecompress::None)
            .map_err(|_| INVALID)?;
        let size = stream.total_out() as usize;
        if size > limit {
            return Err(TOO_BIG);
        }
        let read = size - output.len();
        output.extend_from_slice(&chunk[..read]);
        let end = stream.total_in() as usize;
        if status == flate2::Status::StreamEnd {
            if end != bytes.len() || c.size.is_some_and(|s| s as usize != size) {
                return Err(INVALID);
            }
            return Ok(output);
        }
        if read == 0 && start == end {
            return Err(INVALID);
        }
    }
}

fn cropped(c: Control) -> bool {
    [c.x, c.y, c.w, c.h] != [0; 4]
}

fn view(image: &Arc<Image>, c: Control) -> Result<Arc<Image>> {
    if !cropped(c) {
        Ok(Arc::clone(image))
    } else {
        Ok(Arc::new(image.crop(c)?))
    }
}

impl Store {
    // Keep the revision monotonically increasing across terminal resets.
    // The client may receive a reset and the next upload in a single delta.
    pub fn clear(&mut self) {
        self.images.clear();
        self.placements.clear();
    }

    pub fn check_limits(&self) -> Result<()> {
        for (count, bytes, pixels) in [
            budget(self.images.values()),
            budget(self.placements.iter().map(|p| &p.view)),
        ] {
            if count > MAX_COUNT || bytes > MAX_BYTES || pixels > MAX_PIXELS {
                return Err(TOO_BIG);
            }
        }
        Ok(())
    }

    pub(super) fn parent(&self, c: Control) -> Option<usize> {
        self.placements.iter().position(|p| {
            p.key == ImageKey::Named(c.parent) && p.control.placement == c.parent_placement
        })
    }

    pub fn evict_before(&mut self, oldest: u64, alternate: bool) -> bool {
        let expired = |p: &Placement| {
            !p.follows_cells()
                && p.alternate == alternate
                && p.top.saturating_add(u64::from(p.rows)) <= oldest
        };
        if !self.placements.iter().any(expired) {
            return false;
        }
        // A retained relative placement still needs its ancestors for later moves.
        let mut keep = [false; MAX_COUNT];
        for (index, placement) in self.placements.iter().enumerate() {
            if expired(placement) {
                continue;
            }
            let mut cursor = index;
            while !keep[cursor] {
                keep[cursor] = true;
                let control = self.placements[cursor].control;
                if control.parent == 0 {
                    break;
                }
                cursor = self.parent(control).expect("resolved placement");
            }
        }
        let before = self.placements.len();
        let mut flags = keep.into_iter();
        self.placements.retain(|_| flags.next().unwrap());
        if self.placements.len() == before {
            return false;
        }
        self.prune();
        true
    }

    pub fn prune(&mut self) {
        while let Some(i) = self
            .placements
            .iter()
            .position(|p| p.control.parent != 0 && self.parent(p.control).is_none())
        {
            let removed = self.placements.remove(i);
            if !self.placements.iter().any(|p| p.key == removed.key) {
                self.images.remove(&removed.key);
            }
        }
        // Anonymous uploads have no protocol handle for future placement.
        self.images.retain(|key, _| {
            matches!(key, ImageKey::Named(_)) || self.placements.iter().any(|p| p.key == *key)
        });
    }

    fn resolve(&mut self) -> Result<()> {
        // Default placement IDs can repeat. Resolve the first match in the
        // same stable layer order used by eviction and rendering.
        self.placements.sort_by_key(|p| p.control.z);
        // Recompute absolute coordinates when a named parent is moved.
        // Following more edges than there are nodes implies a cycle.
        for index in 0..self.placements.len() {
            let mut cursor = index;
            let mut dx = 0i64;
            let mut dy = 0i64;
            let mut depth = 0;
            while self.placements[cursor].control.parent != 0 {
                let c = self.placements[cursor].control;
                cursor = self
                    .parent(c)
                    .ok_or("ENOPARENT:parent placement not found")?;
                depth += 1;
                if depth >= self.placements.len() {
                    return Err("ECYCLE:placement cycle");
                }
                dx += i64::from(c.horizontal);
                dy += i64::from(c.vertical);
            }
            let root = &self.placements[cursor];
            if self.placements[index].alternate != root.alternate {
                return Err(INVALID);
            }
            if root.control.virtual_placement && cursor != index {
                self.placements[index].virtual_parent =
                    Some((root.control.id, root.control.placement, dx, dy));
                continue;
            }
            let top = root.top.checked_add_signed(dy).ok_or(INVALID)?;
            let col = u16::try_from(i64::from(root.col) + dx).map_err(|_| INVALID)?;
            self.placements[index].virtual_parent = None;
            self.placements[index].top = top;
            self.placements[index].col = col;
        }
        Ok(())
    }

    pub fn apply(
        &mut self,
        mut c: Control,
        data: &[u8],
        vt: &dyn VtEngine,
    ) -> Result<Option<(u16, u16)>> {
        if matches!(c.action, b'd' | b'p' | b'a' | b'c') && (!data.is_empty() || c.compressed) {
            return Err(INVALID);
        }
        let mut key = ImageKey::Named(c.id);
        match c.action {
            b'd' if !matches!(c.delete, b'f' | b'F') => {
                let all = matches!(c.delete, b'a' | b'A');
                if !all && c.id == 0 {
                    return Err(INVALID);
                }
                self.placements.retain(|p| {
                    (all && p.control.virtual_placement)
                        || !all
                            && (p.key != key
                                || c.placement != 0 && p.control.placement != c.placement)
                });
                if c.delete.is_ascii_uppercase() {
                    self.images.retain(|&id, _| {
                        (!all && id != key) || self.placements.iter().any(|p| p.key == id)
                    });
                }
                self.prune();
                return Ok(None);
            }
            b'f' | b'a' | b'c' | b'd' => {
                let image = self.images.get_mut(&key).ok_or(MISSING)?;
                if c.action == b'd' && image.animation.as_ref().is_none_or(|a| a.frames.len() == 1)
                {
                    if c.rows > 1 {
                        return Err("ENOENT:frame not found");
                    }
                    c.delete = if c.delete == b'F' { b'I' } else { b'i' };
                    return self.apply(c, data, vt);
                }
                self.revision = self.revision.wrapping_add(1);
                let now = std::time::Instant::now();
                Arc::make_mut(image).edit(c, &decode(c, data)?, self.revision, now)?;
                let updated = image.clone();
                self.check_limits()?;
                for index in 0..self.placements.len() {
                    let p = &mut self.placements[index];
                    if p.key == key {
                        if c.action == b'a' && cropped(p.control) {
                            // Timing changes leave every cached crop intact.
                            Arc::make_mut(&mut p.view).edit(c, &[], self.revision, now)?;
                        } else {
                            p.view = view(&updated, p.control)?;
                        }
                        self.check_limits()?;
                    }
                }
                return Ok(None);
            }
            b'p' => {
                if c.placement != 0 {
                    self.placements
                        .retain(|p| p.key != key || p.control.placement != c.placement);
                }
            }
            _ => {
                let image = pixels::normalize(c, &decode(c, data)?)?;
                if c.action == b'q' || (c.id == 0 && c.action == b't') {
                    return Ok(None);
                }
                if c.id == 0 {
                    key = (0..MAX_COUNT)
                        .map(ImageKey::Anonymous)
                        .find(|i| !self.images.contains_key(i))
                        .ok_or(TOO_BIG)?;
                }
                self.placements.retain(|p| p.key != key);
                self.prune();
                self.images.insert(key, Arc::new(image));
                if c.action == b't' {
                    return Ok(None);
                }
            }
        }
        if c.parent == 0 && (c.parent_placement != 0 || c.horizontal != 0 || c.vertical != 0) {
            return Err(INVALID);
        }
        let view = view(self.images.get(&key).ok_or(MISSING)?, c)?;
        let (cols, rows) = view.size(c);
        self.placements.push(Placement {
            key,
            control: c,
            view,
            top: vt.current_abs_row(),
            col: vt.cursor().col,
            cols,
            rows,
            virtual_parent: None,
            alternate: vt.terminal_modes().alternate_screen,
        });
        self.resolve()?;
        Ok((!c.still && !c.virtual_placement && c.parent == 0).then_some((cols, rows)))
    }
}

fn budget<'a>(images: impl Iterator<Item = &'a Arc<Image>>) -> (usize, usize, usize) {
    images.fold((0, 0, 0), |(count, bytes, pixels), image| {
        let (b, p) = image.cost();
        (count + 1, bytes + b, pixels + p)
    })
}

#[test]
fn repeated_placements_charge_full_encoded_and_decoded_sizes() {
    let c = Control {
        width: 1024,
        height: 1024,
        format: 32,
        ..Control::default()
    };
    let mut image = pixels::normalize(c, &vec![0; 4 * 1024 * 1024]).unwrap();
    image.png = "x".repeat(MAX_BYTES / 2);
    let place = |view: Arc<Image>| Placement {
        key: ImageKey::Named(7),
        control: c,
        view,
        top: 0,
        col: 0,
        cols: 1,
        rows: 1,
        virtual_parent: None,
        alternate: false,
    };
    let mut store = Store {
        placements: vec![place(Arc::new(image.clone())); 2],
        ..Store::default()
    };
    assert_eq!(store.check_limits(), Err(TOO_BIG));
    image.png.clear();
    let p = place(Arc::new(image));
    store.placements = vec![p.clone(); 4];
    assert!(store.check_limits().is_ok());
    store.placements.push(p);
    assert_eq!(store.check_limits(), Err(TOO_BIG));
}

#[test]
fn graphics_virtual_output_respects_bytes_and_pixels() {
    use daedalus_proto::{Cell, Color, GridRow};
    let control = Control {
        id: 1,
        virtual_placement: true,
        width: 1024,
        height: 1024,
        format: 32,
        ..Control::default()
    };
    let mut image = pixels::normalize(control, &vec![0; 1024 * 1024 * 4]).unwrap();
    let mut store = Store::default();
    let render = |store: &Store| {
        let mut row = GridRow {
            abs_row: 0,
            row_index: 0,
            cells: vec![
                Cell {
                    text: "\u{10eeee}\u{305}\u{305}".into(),
                    fg: Color::Indexed(1),
                    ..Cell::default()
                };
                8
            ],
            images: vec![],
            links: vec![],
            wraps: false,
            wrap_column: None,
        };
        super::virtual_cells::resolve(std::slice::from_mut(&mut row), store, false);
        row.images.len()
    };
    store.placements.push(Placement {
        key: ImageKey::Named(1),
        control,
        view: Arc::new(image.clone()),
        top: 0,
        col: 0,
        cols: 1,
        rows: 1,
        alternate: false,
        virtual_parent: None,
    });
    assert_eq!(render(&store), 4);
    image.png = "x".repeat(MAX_BYTES / 3);
    store.placements[0].view = Arc::new(image);
    assert_eq!(render(&store), 2);
}
