//! Pane-local direct Kitty transfers. Consume graphics before either backend can
//! interpret the transfer medium. No paths, shared memory or native image store.
use crate::{SemanticEvent, VtEngine};
use base64::prelude::*;
use daedalus_proto::{GridRow, InlineImage};

mod pixels;
use pixels::Image;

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
    images: std::collections::BTreeMap<u32, Image>,
    placements: Vec<Placement>,
    dirty: bool,
}

struct Placement {
    id: u32,
    top: u64,
    col: u16,
    cols: u16,
    rows: u16,
    alternate: bool,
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

impl Graphics {
    pub fn changed(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
    pub fn placed(&self) -> bool {
        !self.placements.is_empty()
    }

    pub fn render(&self, rows: &mut [GridRow], alternate: bool) {
        let Some(first) = rows.first() else { return };
        let start = first.abs_row;
        for p in &self.placements {
            if alternate != p.alternate {
                continue;
            }
            let offset = start.saturating_sub(p.top);
            if offset >= u64::from(p.rows) {
                continue;
            }
            let Some(row) = rows.iter_mut().find(|row| row.abs_row == p.top.max(start)) else {
                continue;
            };
            if usize::from(p.col) >= row.cells.len() {
                continue;
            }
            row.images.push(InlineImage {
                id: p.id,
                col: p.col,
                cols: p.cols,
                rows: p.rows,
                row_offset: offset as u16,
                png: self.images[&p.id].png.clone(),
            });
        }
    }

    pub fn feed<V: VtEngine>(
        &mut self,
        vt: &mut V,
        bytes: &[u8],
        plain: fn(&mut V, &[u8]) -> Vec<SemanticEvent>,
    ) -> Vec<SemanticEvent> {
        use State::*;
        if self.state == Ground && !bytes.contains(&27) {
            return plain(vt, bytes);
        }
        let mut events = Vec::new();
        let mut start = 0;
        for (index, &byte) in bytes.iter().enumerate() {
            self.state = match (&self.state, byte) {
                (Apc, b'G') => {
                    // ESC _ may already have reached the backend in an earlier
                    // read. Terminate that empty APC and own the entire payload.
                    if start < index {
                        events.extend(plain(vt, &bytes[start..index]));
                    }
                    events.extend(plain(vt, b"\x1b\\"));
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
                        events.extend(plain(vt, &move_bytes));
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
                    *self = Self {
                        dirty: self.placed() || self.dirty,
                        ..Self::default()
                    };
                    Ground
                }
                (Escape, b'[') => Csi,
                (Csi, b'2') => Two,
                (Two, b'J') if self.placed() => {
                    events.extend(plain(vt, &bytes[start..=index]));
                    start = index + 1;
                    let top = vt
                        .current_abs_row()
                        .saturating_sub(u64::from(vt.cursor().row));
                    self.placements.retain(|p| {
                        p.alternate != vt.terminal_modes().alternate_screen
                            || p.top + u64::from(p.rows) <= top
                    });
                    self.dirty = true;
                    Ground
                }
                _ => Ground,
            };
        }
        if start < bytes.len() && !matches!(self.state, Body | End) {
            events.extend(plain(vt, &bytes[start..]));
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
            data.extend_from_slice(payload);
            if control.more {
                if !matches!(control.action, b't' | b'T' | b'q') || payload.is_empty() {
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
        let mut id = c.id;
        if matches!(c.action, b'd' | b'p') && !data.is_empty() {
            return Err(INVALID);
        }
        if c.action == b'd' {
            let all = matches!(c.delete, b'a' | b'A');
            if !all && id == 0 {
                return Err(INVALID);
            }
            self.placements.retain(|p| !all && p.id != id);
            if c.delete.is_ascii_uppercase() {
                self.images.retain(|&key, _| !all && key != id);
            }
            self.dirty = true;
            return Ok(None);
        }
        let image = if c.action == b'p' {
            let image = self.images.get(&id).ok_or("ENOENT:image not found")?;
            self.check_placement(image, None)?;
            image
        } else {
            let bytes = BASE64_STANDARD.decode(data).map_err(|_| INVALID)?;
            let image = pixels::normalize(c, &bytes)?;
            if c.action == b'q' {
                return Ok(None);
            }
            if id == 0 {
                id = (1..=MAX_COUNT as u32 + 1)
                    .find(|i| !self.images.contains_key(i))
                    .ok_or(TOO_BIG)?;
            }
            let retained = self
                .images
                .iter()
                .filter(|(i, _)| **i != id)
                .map(|(_, i)| i.png.len())
                .sum::<usize>();
            if retained + image.png.len() > MAX_BYTES
                || self.images.len() >= MAX_COUNT && !self.images.contains_key(&id)
            {
                return Err(TOO_BIG);
            }
            if c.action == b'T' {
                self.check_placement(&image, Some(id))?;
            }
            let old = self.placements.len();
            self.placements.retain(|p| p.id != id);
            self.dirty |= old != self.placements.len();
            self.images.insert(id, image);
            if c.action == b't' {
                return Ok(None);
            }
            &self.images[&id]
        };
        let (cols, rows) = image.size(c);
        self.placements.push(Placement {
            id,
            top: vt.current_abs_row(),
            col: vt.cursor().col,
            cols,
            rows,
            alternate: vt.terminal_modes().alternate_screen,
        });
        self.dirty = true;
        Ok((!c.still).then_some((cols, rows)))
    }

    fn check_placement(&self, image: &Image, replacing: Option<u32>) -> Result<()> {
        let mut bytes = image.png.len() + 128;
        let mut pixels = image.pixels();
        let mut count = 1;
        for p in &self.placements {
            if Some(p.id) == replacing {
                continue;
            }
            let other = &self.images[&p.id];
            bytes += other.png.len() + 128;
            pixels += other.pixels();
            count += 1;
        }
        if count > MAX_COUNT || bytes > MAX_BYTES || pixels > MAX_PIXELS {
            return Err(TOO_BIG);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Control {
    action: u8,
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
            let dimension = || match number()? {
                n @ 1..=512 => Ok(n as u16),
                _ => Err(TOO_BIG),
            };
            match (*key, value) {
                (b'a', [a @ (b't' | b'T' | b'p' | b'd' | b'q')]) => self.action = *a,
                (b'd', [d @ (b'a' | b'A' | b'i' | b'I')]) => self.delete = *d,
                (b't', b"d") => (),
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
