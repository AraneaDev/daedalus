//! Pane-local direct Kitty transfers. Consume graphics before either backend can
//! interpret the transfer medium. No paths, shared memory or native image store.
use crate::{SemanticEvent, VtEngine};
use daedalus_proto::{GridRow, InlineImage};

mod pixels;
mod store;
use store::Store;

const MAX_COMMAND: usize = 4096 + 512 + 1;
const MAX_TRANSFER: usize = 6 * 1024 * 1024;
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_PIXELS: usize = 4 * 1024 * 1024;
const MAX_COUNT: usize = 64;
const INVALID: &str = "EINVAL:invalid graphics command";
const TOO_BIG: &str = "E2BIG:graphics limit exceeded";
const UNSUPPORTED: &str = "ENOTSUP:unsupported graphics mode";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub(super) struct Graphics {
    state: State,
    command: Vec<u8>,
    transfer: Option<(Control, Vec<u8>)>,
    store: Store,
    dirty: bool,
}

#[derive(Default, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Escape,
    Apc,
    Body,
    End,
    Csi,
    Two,
}

pub(crate) trait GraphicsViewport: VtEngine {
    fn viewport_top(&self) -> u64;
}

impl store::Placement {
    fn anchor(&self, start: u64, alternate: bool) -> Option<(u64, u16)> {
        let offset = start.saturating_sub(self.top);
        (alternate == self.alternate && offset < u64::from(self.rows))
            .then_some((self.top.max(start), offset as u16))
    }
}

impl Graphics {
    pub fn evict_before(&mut self, oldest: u64, alternate: bool) {
        self.dirty |= self.store.evict_before(oldest, alternate);
    }

    pub fn changed(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
    pub fn placed(&self) -> bool {
        !self.store.placements.is_empty()
    }

    /// One past the last occupied viewport row. IDs can have gaps, so
    /// count the image height in screen positions from its rendered anchor.
    /// Horizontal clipping hides a placement until the viewport widens again.
    pub fn image_extent(&self, ids: impl Iterator<Item = u64> + Clone, alternate: bool) -> usize {
        let Some(start) = ids.clone().next() else {
            return 0;
        };
        self.store
            .placements
            .iter()
            .filter_map(|p| {
                let (anchor, offset) = p.anchor(start, alternate)?;
                let index = ids.clone().position(|id| id == anchor)?;
                Some(index + usize::from(p.rows - offset))
            })
            .max()
            .unwrap_or(0)
    }

    pub fn leave_alternate(&mut self) {
        let before = self.store.placements.len();
        self.store.placements.retain(|p| !p.alternate);
        if self.store.placements.len() != before {
            self.store.prune();
            self.dirty = true;
        }
    }

    pub fn render(&self, rows: &mut [GridRow], alternate: bool) {
        let Some(first) = rows.first() else { return };
        let start = first.abs_row;
        let now = std::time::Instant::now();
        for p in &self.store.placements {
            let Some((anchor, offset)) = p.anchor(start, alternate) else {
                continue;
            };
            let Some(row) = rows.iter_mut().find(|row| row.abs_row == anchor) else {
                continue;
            };
            if usize::from(p.col) >= row.cells.len() {
                continue;
            }
            row.images.push(InlineImage {
                id: p.control.id,
                col: p.col,
                cols: p.cols,
                rows: p.rows,
                row_offset: offset,
                png: p.view.png.clone(),
                x_offset: p.control.x_offset,
                y_offset: p.control.y_offset,
                z: p.control.z,
                animation: p.view.animation_at(now),
            });
        }
    }

    pub fn feed<V: GraphicsViewport>(
        &mut self,
        vt: &mut V,
        bytes: &[u8],
        plain: fn(&mut V, &mut Self, &[u8]) -> Vec<SemanticEvent>,
    ) -> Vec<SemanticEvent> {
        use State::*;
        if self.state == Ground && !bytes.contains(&27) {
            return plain(vt, self, bytes);
        }
        let mut events = Vec::new();
        let mut start = 0;
        for (index, &byte) in bytes.iter().enumerate() {
            self.state = match (&self.state, byte) {
                (Apc, b'G') => {
                    // ESC _ may already have reached the backend in an earlier
                    // read. Terminate that empty APC and own the entire payload.
                    if start < index {
                        events.extend(plain(vt, self, &bytes[start..index]));
                    }
                    events.extend(plain(vt, self, b"\x1b\\"));
                    start = index + 1;
                    Body
                }
                (Body, 27) => End,
                (End, b'\\') => {
                    start = index + 1;
                    let command = std::mem::take(&mut self.command);
                    let movement = self.process(&command, vt, &mut events);
                    if let Some((cols, rows)) = movement {
                        let mut move_bytes = vec![b'\n'; usize::from(rows - 1)];
                        move_bytes.extend(format!("\x1b[{cols}C").bytes());
                        events.extend(plain(vt, self, &move_bytes));
                    }
                    Ground
                }
                (Body, 24 | 26) | (End, _) => {
                    self.command.clear();
                    self.transfer = None;
                    start = index + 1;
                    Ground
                }
                (Body, _) => {
                    if self.command.len() <= MAX_COMMAND {
                        self.command.push(byte);
                    }
                    Body
                }
                (_, 27) => Escape,
                (Escape, b'_') => Apc,
                (Escape, b'c') => {
                    self.dirty |= self.placed();
                    self.transfer = None;
                    self.store.clear();
                    Ground
                }
                (Escape, b'[') => Csi,
                (Csi, b'2') => Two,
                (Two, b'J') if self.placed() => {
                    events.extend(plain(vt, self, &bytes[start..=index]));
                    start = index + 1;
                    let top = vt.viewport_top();
                    let alternate = vt.terminal_modes().alternate_screen;
                    self.store.placements.retain(|p| {
                        p.alternate != alternate || p.top.saturating_add(u64::from(p.rows)) <= top
                    });
                    self.store.prune();
                    self.dirty = true;
                    Ground
                }
                _ => Ground,
            };
        }
        if start < bytes.len() && !matches!(self.state, Body | End) {
            events.extend(plain(vt, self, &bytes[start..]));
        }
        events
    }

    fn process(
        &mut self,
        command: &[u8],
        vt: &dyn VtEngine,
        events: &mut Vec<SemanticEvent>,
    ) -> Option<(u16, u16)> {
        let mut parts = command.splitn(2, |&b| b == b';');
        let header = parts.next().unwrap_or_default();
        let payload = parts.next().unwrap_or_default();
        // A deletion can cancel an unfinished upload. Do not retain the
        // old transfer buffer or accidentally treat the delete as its payload.
        let pending = self
            .transfer
            .take()
            .filter(|_| !header.split(|&b| b == b',').any(|pair| pair == b"a=d"));
        let continuing = pending.is_some();
        let (mut control, mut data) = pending.unwrap_or_default();
        let result = control.parse(header, continuing).and_then(|()| {
            if header.len() > 512
                || payload.len() > 4096
                || data.len() + payload.len() > MAX_TRANSFER
            {
                return Err(TOO_BIG);
            }
            if continuing && payload.is_empty() {
                return Err(INVALID);
            }
            data.extend_from_slice(payload);
            if control.more {
                if !matches!(control.action, b't' | b'T' | b'q' | b'f')
                    || payload.is_empty()
                    || !payload.len().is_multiple_of(4)
                    || !payload
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
                {
                    return Err(INVALID);
                }
                self.transfer = Some((control, data));
                return Ok(None);
            }
            self.apply(control, &data, vt)
        });
        if self.transfer.is_none()
            && control.quiet < 2
            && (result.is_err()
                || (control.quiet == 0 && control.id != 0 && control.action != b'd'))
        {
            let status = result.as_ref().err().copied().unwrap_or("OK");
            events.push(SemanticEvent::TerminalReply(
                format!("\x1b_Gi={};{status}\x1b\\", control.id).into_bytes(),
            ));
        }
        result.ok().flatten()
    }

    fn apply(&mut self, c: Control, data: &[u8], vt: &dyn VtEngine) -> Result<Option<(u16, u16)>> {
        // Stage changes with shared immutable images. A failed transfer,
        // crop, dependency check or budget check leaves the old scene intact.
        let mut next = self.store.clone();
        let movement = next.apply(c, data, vt)?;
        next.check_limits()?;
        self.dirty |= self.placed() || !next.placements.is_empty();
        self.store = next;
        Ok(movement)
    }
}

#[derive(Clone, Copy, Default)]
struct Control {
    action: u8,
    placement: u32,
    parent: u32,
    parent_placement: u32,
    horizontal: i32,
    vertical: i32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    x_offset: u32,
    y_offset: u32,
    z: i32,
    compressed: bool,
    size: Option<u32>,
    delete: u8,
    format: u8,
    id: u32,
    width: u32,
    height: u32,
    cols: u16,
    rows: u16,
    quiet: u8,
    more: bool,
    still: bool,
}

impl Control {
    fn parse(&mut self, header: &[u8], continuing: bool) -> Result<()> {
        if !continuing {
            self.action = b't';
            self.format = 32;
            self.delete = b'a';
        }
        self.more = false;
        if header.is_empty() {
            return Ok(());
        }
        let mut keys = [false; 256];
        let mut unsupported = false;
        for pair in header.split(|&b| b == b',') {
            let [key, b'=', value @ ..] = pair else {
                return Err(INVALID);
            };
            if std::mem::replace(&mut keys[usize::from(*key)], true) {
                return Err(INVALID);
            }
            if continuing && !matches!(key, b'm' | b'q') {
                return Err(INVALID);
            }
            let number = || {
                std::str::from_utf8(value)
                    .ok()
                    .and_then(|v| v.parse::<u32>().ok())
                    .ok_or(INVALID)
            };
            let signed = || {
                std::str::from_utf8(value)
                    .ok()
                    .and_then(|v| v.parse::<i32>().ok())
                    .ok_or(INVALID)
            };
            let dimension = || match number()? {
                n @ 1..=512 => Ok(n as u16),
                _ => Err(TOO_BIG),
            };
            match (*key, value) {
                (b'a', [a @ (b't' | b'T' | b'p' | b'd' | b'q' | b'f' | b'a' | b'c')]) => {
                    self.action = *a
                }
                (b'd', [d @ (b'a' | b'A' | b'i' | b'I' | b'f' | b'F')]) => self.delete = *d,
                (b't', b"d") => (),
                (b'o', b"z") => self.compressed = true,
                (b'S', _) => self.size = Some(number()?),
                (b'p', _) => self.placement = number()?,
                (b'P', _) => self.parent = number()?,
                (b'Q', _) => self.parent_placement = number()?,
                (b'H', _) => self.horizontal = signed()?,
                (b'V', _) => self.vertical = signed()?,
                (b'x', _) => self.x = number()?,
                (b'y', _) => self.y = number()?,
                (b'w', _) => self.w = number()?,
                (b'h', _) => self.h = number()?,
                (b'X', _) => self.x_offset = number()?,
                (b'Y', _) => self.y_offset = number()?,
                (b'z', _) => self.z = signed()?,
                (b'i', _) => self.id = number()?,
                (b'f', b"24" | b"32" | b"100") => self.format = number()? as u8,
                (b's', _) => self.width = number()?,
                (b'v', _) => self.height = number()?,
                (b'c', _) => self.cols = dimension()?,
                (b'r', _) => self.rows = dimension()?,
                (b'q', b"0" | b"1" | b"2") => self.quiet = value[0] - b'0',
                (b'm', b"0" | b"1") => self.more = value == b"1",
                (b'C', b"0" | b"1") => self.still = value == b"1",
                _ => unsupported = true,
            }
        }
        if unsupported {
            return Err(UNSUPPORTED);
        }
        Ok(())
    }
}
