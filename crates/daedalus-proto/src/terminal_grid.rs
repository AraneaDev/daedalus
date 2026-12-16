//! Terminal grid wire format: cells, rows, snapshots, deltas and search matches.

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

use crate::types::{PaneId, RunnerInsight, TerminalActivity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    pub struct CellFlags: u16 {
        const BOLD          = 1 << 0;
        const ITALIC        = 1 << 1;
        const UNDERLINE     = 1 << 2;
        const INVERSE       = 1 << 3;
        const DIM           = 1 << 4;
        const STRIKETHROUGH = 1 << 5;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Cell {
    pub text: String,
    pub fg: Color,
    pub bg: Color,
    pub flags: CellFlags,
    pub width: u8,
}

/// Maximum visible or page-sized terminal cell count shared by both backends and the daemon.
pub const MAX_TERMINAL_GRID_CELLS: usize = 256 * 1024;

impl Serialize for Cell {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;

        let Cell {
            text,
            fg,
            bg,
            flags,
            width,
        } = self;
        if serializer.is_human_readable() {
            let mut cell = serializer.serialize_struct("Cell", 5)?;
            cell.serialize_field("text", text)?;
            cell.serialize_field("fg", fg)?;
            cell.serialize_field("bg", bg)?;
            cell.serialize_field("flags", flags)?;
            cell.serialize_field("width", width)?;
            cell.end()
        } else {
            // Existing deserializers accept a struct in sequence or map form.
            (text, fg, bg, flags, width).serialize(serializer)
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            text: " ".to_string(),
            fg: Color::Default,
            bg: Color::Default,
            flags: CellFlags::empty(),
            width: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
/// Half-open cell range of an OSC 8 hyperlink on one physical terminal row.
pub struct LinkSpan {
    pub start: u16,
    pub end: u16,
    pub url: String,
}

impl LinkSpan {
    /// Bound retained memory and snapshot payloads independently of terminal output.
    pub const MAX_PER_ROW: usize = 16;
    pub const MAX_URI_BYTES: usize = 2048;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineImage {
    pub id: u32,
    pub col: u16,
    pub cols: u16,
    pub rows: u16,
    /// Number of placement rows above the first row in this window.
    pub row_offset: u16,
    /// Base64 encoded RGBA8 PNG, normalized by the terminal engine.
    pub png: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridRow {
    /// Placements anchored to their first visible row in this window.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<InlineImage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<LinkSpan>,
    #[serde(default)]
    pub wraps: bool,
    /// First unused column at a soft wrap. Older producers omit the boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap_column: Option<u16>,
    pub row_index: u16,
    pub abs_row: u64,
    pub cells: Vec<Cell>,
}

/// Navigation offsets for a terminal history page whose size may be cell-limited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPageBounds {
    pub offset_from_bottom: usize,
    pub oldest_offset: usize,
    pub older_offset: usize,
    pub newer_offset: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CursorState {
    pub col: u16,
    pub row: u16,
    pub visible: bool,
}

/// DEC terminal modes that change how the client delivers input.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalModes {
    pub mouse: MouseTracking,
    pub sgr_mouse: bool,
    pub bracketed_paste: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub application_cursor: bool,
    /// The alternate screen (DECSET 1049) is active. Clients reset scroll,
    /// selection and Find when it changes, because the visible rows belong to
    /// another screen even though saved history was not erased.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alternate_screen: bool,
}

impl TerminalModes {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseTracking {
    #[default]
    Off,
    Press,
    Button,
    Drag,
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridSnapshot {
    #[serde(default, skip_serializing_if = "TerminalModes::is_default")]
    pub terminal_modes: TerminalModes,
    pub pane_id: PaneId,
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub cursor: CursorState,
    pub rows_data: Vec<GridRow>,
    #[serde(default)]
    pub scrollback_len: usize,
    /// Changes when the terminal erases its saved lines.
    #[serde(default)]
    pub history_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insight: Option<RunnerInsight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<TerminalActivity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridDelta {
    #[serde(default, skip_serializing_if = "TerminalModes::is_default")]
    pub terminal_modes: TerminalModes,
    pub pane_id: PaneId,
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub cursor: CursorState,
    pub dirty_rows: Vec<GridRow>,
    #[serde(default)]
    pub history_generation: u64,
    /// Older daemons omit history length in incremental updates.
    #[serde(default)]
    pub scrollback_len: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub insight: Option<RunnerInsight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<TerminalActivity>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSpan {
    pub abs_row: u64,
    pub start_col: u16,
    pub end_col: u16,
}

/// A logical substring match. The first and subsequent row spans use exclusive end columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    pub abs_row: u64,
    pub start_col: u16,
    pub end_col: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub continuations: Vec<SearchSpan>,
}
