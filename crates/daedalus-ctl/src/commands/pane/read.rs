use super::{ClientError, DaemonClient, history, snapshot};
use daedalus_proto::{Cell, CellFlags, ClientMessage, Color, GridRow, PaneId, ResponsePayload};
use std::fmt::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ReadSource {
    Visible,
    Recent,
    RecentUnwrapped,
    Detection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum ReadFormat {
    Plain,
    Ansi,
}

pub(super) async fn execute(
    client: &mut DaemonClient,
    pane_id: PaneId,
    source: ReadSource,
    format: ReadFormat,
    scrollback: Option<u16>,
    offset: usize,
) -> Result<(), ClientError> {
    if source == ReadSource::Detection {
        if format != ReadFormat::Plain {
            return Err("Detection only supports --format plain.".into());
        }
        let ResponsePayload::DetectionWindow {
            pane_id: id,
            mut text,
        } = client
            .request(ClientMessage::GetDetectionWindow { pane_id })
            .await?
        else {
            return Err("Unexpected detection response.".into());
        };
        if id != pane_id {
            return Err("Unexpected detection pane.".into());
        }
        text.retain(|ch| ch == '\n' || !ch.is_control());
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        print!("{text}");
        return Ok(());
    }

    let snap = snapshot(client, pane_id).await?;
    let rows = if let Some(count) = scrollback {
        history(client, &snap, count, offset).await?
    } else if source == ReadSource::Visible || snap.terminal_modes.alternate_screen {
        snap.rows_data
    } else {
        let mut rows = history(client, &snap, 256, 0).await?;
        rows.extend(snap.rows_data);
        rows
    };
    print!(
        "{}",
        render(&rows, source == ReadSource::RecentUnwrapped, format)
    );
    Ok(())
}

#[derive(Default, PartialEq, Eq)]
struct Style {
    fg: Color,
    bg: Color,
    flags: CellFlags,
}

impl From<&Cell> for Style {
    fn from(cell: &Cell) -> Self {
        Self {
            fg: cell.fg,
            bg: cell.bg,
            flags: cell.flags,
        }
    }
}

impl Style {
    fn emit(&self, out: &mut String) {
        out.push_str("\x1b[0");
        for (flag, code) in [
            (CellFlags::BOLD, ";1"),
            (CellFlags::DIM, ";2"),
            (CellFlags::ITALIC, ";3"),
            (CellFlags::UNDERLINE, ";4"),
            (CellFlags::INVERSE, ";7"),
            (CellFlags::STRIKETHROUGH, ";9"),
        ] {
            if self.flags.contains(flag) {
                out.push_str(code);
            }
        }
        for (code, color) in [(38, self.fg), (48, self.bg)] {
            match color {
                Color::Default => (),
                Color::Indexed(i) => write!(out, ";{code};5;{i}").unwrap(),
                Color::Rgb(r, g, b) => write!(out, ";{code};2;{r};{g};{b}").unwrap(),
            }
        }
        out.push('m');
    }
}

pub(super) fn render(rows: &[GridRow], unwrap: bool, format: ReadFormat) -> String {
    let mut out = String::new();
    let mut style = Style::default();
    // Track the last printable glyph so trimming padding also removes its SGR.
    let mut end = 0;
    let mut reset = false;
    for (index, row) in rows.iter().enumerate() {
        let limit = row.wrap_column.map_or(row.cells.len(), usize::from);
        for cell in row.cells.iter().take(limit).filter(|c| c.width != 0) {
            if format == ReadFormat::Ansi {
                let next = Style::from(cell);
                if next != style {
                    next.emit(&mut out);
                    style = next;
                }
            }
            if cell.text.is_empty() {
                out.push(' ');
            }
            for ch in cell.text.chars().filter(|ch| !ch.is_control()) {
                out.push(ch);
                if !ch.is_whitespace() {
                    end = out.len();
                    reset = style != Style::default();
                }
            }
        }
        if unwrap && row.wraps && index + 1 < rows.len() {
            continue;
        }
        out.truncate(end);
        if reset {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
        end = out.len();
        style = Style::default();
        reset = false;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn pane_view_target_read_sources_are_exclusive() {
        let id = uuid::Uuid::new_v4().to_string();
        let parse = |args: &[&str]| {
            crate::Cli::try_parse_from(
                ["ctl", "pane", "read", &id]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
        };
        assert!(parse(&["--visible"]).is_ok());
        assert!(parse(&["--source", "recent-unwrapped", "--format", "ansi"]).is_ok());
        assert!(parse(&["--scrollback", "5", "--format", "ansi"]).is_ok());
        assert!(parse(&["--scrollback", "5", "--source", "recent"]).is_err());
        assert!(parse(&["--visible", "--source", "detection"]).is_err());
    }

    #[test]
    fn pane_view_target_read_preserves_wide_glyphs_wrap_spaces_and_only_sgr() {
        let first = GridRow {
            row_index: 0,
            abs_row: 0,
            images: vec![],
            links: vec![],
            wraps: true,
            wrap_column: Some(3),
            cells: vec![
                Cell {
                    text: "界".into(),
                    width: 2,
                    fg: Color::Indexed(3),
                    bg: Color::Rgb(1, 2, 3),
                    flags: CellFlags::BOLD,
                },
                Cell {
                    width: 0,
                    text: "skip".into(),
                    ..Cell::default()
                },
                Cell::default(),
                Cell {
                    text: "padding".into(),
                    ..Cell::default()
                },
            ],
        };
        let second = GridRow {
            row_index: 1,
            abs_row: 1,
            wraps: false,
            wrap_column: None,
            cells: vec![Cell {
                text: "X\x1b\x07\r\u{9b}".into(),
                ..Cell::default()
            }],
            ..first.clone()
        };
        let rows = [first, second];
        assert_eq!(render(&rows, false, ReadFormat::Plain), "界\nX\n");
        assert_eq!(render(&rows, true, ReadFormat::Plain), "界 X\n");
        assert_eq!(
            render(&rows, true, ReadFormat::Ansi),
            "\x1b[0;1;38;5;3;48;2;1;2;3m界\x1b[0m X\n"
        );
    }
}
