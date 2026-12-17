use daedalus_proto::{CellFlags, Color, PaneId};
use daedalus_vt::{BuiltinVt, VtConfig, VtEngine};

#[test]
fn sgr_changes_apply_only_to_subsequent_characters() {
    let mut vt = BuiltinVt::new(VtConfig::default());
    vt.feed(b"\x1b[1;2;3;4;7;9;31;46mA\x1b[22;23;24;27;29;94;103mB");
    vt.feed(b"\x1b[38;5;140;48;5;225mC\x1b[38;2;1;2;3;48;2;4;5;6mD\x1b[39;49mE");
    let snapshot = vt.snapshot(PaneId::new(), 1);
    let cells = &snapshot.rows_data[0].cells;
    for (i, (fg, bg, flags)) in [
        (Color::Indexed(1), Color::Indexed(6), CellFlags::all()),
        (Color::Indexed(12), Color::Indexed(11), CellFlags::empty()),
        (Color::Indexed(140), Color::Indexed(225), CellFlags::empty()),
        (Color::Rgb(1, 2, 3), Color::Rgb(4, 5, 6), CellFlags::empty()),
        (Color::Default, Color::Default, CellFlags::empty()),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!((cells[i].fg, cells[i].bg, cells[i].flags), (fg, bg, flags));
    }
}

#[test]
fn cursor_motion_clamps_to_the_viewport_and_edits_only_the_addressed_cells() {
    let mut vt = BuiltinVt::new(VtConfig {
        cols: 12,
        rows: 3,
        scrollback_limit: 3,
    });
    vt.feed(b"a\tb\x08c\x1b[99B\x1b[99Cz\x1b[99A\x1b[99DL\x1b[3Gm");
    assert_eq!(vt.row_text_range(0, 0, None), "L m     c");
    assert_eq!(vt.row_text_range(2, 11, Some(20)), "z");
    assert_eq!(vt.row_text_range(2, 11, Some(5)), "");
    vt.feed(b"\x1b[?25l");
    assert!(!vt.cursor().visible);
    vt.feed(b"\x1b[?25h");
    assert!(vt.cursor().visible);
}

#[test]
fn relative_vertical_motion_stops_at_the_margin_in_its_path() {
    let mut vt = BuiltinVt::new(VtConfig {
        cols: 8,
        rows: 7,
        scrollback_limit: 4,
    });
    vt.feed(b"\x1b[3;5r");
    vt.feed(b"\x1b[5;2H\x1b[BD\x1b[3;2H\x1b[AU");
    assert_eq!(vt.row_text_range(4, 0, None), " D");
    assert_eq!(vt.row_text_range(2, 0, None), " U");

    // Starting outside the region, only the far margin limits a move across it.
    vt.feed(b"\x1b[2;1H\x1b[99B");
    assert_eq!(vt.cursor().row, 4);
    vt.feed(b"\x1b[6;1H\x1b[99A");
    assert_eq!(vt.cursor().row, 2);

    // Absolute positioning can still reach either side and move farther out.
    vt.feed(b"\x1b[2;1H\x1b[99A");
    assert_eq!(vt.cursor().row, 0);
    vt.feed(b"\x1b[6;1H\x1b[99B");
    assert_eq!(vt.cursor().row, 6);
}

#[test]
fn scrolling_region_keeps_header_and_footer_while_erasing_display_to_cursor() {
    let mut vt = BuiltinVt::new(VtConfig {
        cols: 8,
        rows: 4,
        scrollback_limit: 4,
    });
    vt.feed(b"HEAD\r\nold\r\nnew\r\nFOOT\x1b[2;3r\x1b[3;1H\nnext");
    let rows = |vt: &BuiltinVt| {
        vt.snapshot(PaneId::new(), 1)
            .rows_data
            .into_iter()
            .map(|r| vt.row_text_range(r.abs_row, 0, None))
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(&vt), ["HEAD", "new", "next", "FOOT"]);
    assert_eq!(vt.scrollback_len(), 0);
    vt.feed(b"\x1b[3;2H\x1b[1J");
    assert_eq!(rows(&vt), ["", "", "  xt", "FOOT"]);
}

#[test]
fn shrinking_the_viewport_keeps_the_cursor_on_its_line() {
    for in_alternate_screen in [false, true] {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 8,
            rows: 4,
            scrollback_limit: 4,
        });
        vt.feed(b"first\r\nsecond");
        if in_alternate_screen {
            vt.feed(b"\x1b[?1049h");
        }
        vt.resize(8, 3);
        if in_alternate_screen {
            vt.feed(b"\x1b[?1049l");
        }
        assert_eq!(vt.current_abs_row(), 1);
        vt.feed(b"!");
        assert_eq!(vt.row_text_range(1, 0, None), "second!");
    }
}

#[test]
fn changing_only_the_height_preserves_pending_wrap() {
    let mut vt = BuiltinVt::new(VtConfig {
        cols: 4,
        rows: 2,
        scrollback_limit: 4,
    });
    vt.feed(b"abcd");
    vt.resize(4, 3);
    vt.feed(b"e");
    assert_eq!(vt.row_text_range(0, 0, None), "abcd");
    assert_eq!(vt.row_text_range(1, 0, None), "e");
}

#[test]
fn saved_cursor_follows_its_line_when_the_viewport_shrinks() {
    for in_alternate_screen in [false, true] {
        let mut vt = BuiltinVt::new(VtConfig {
            cols: 8,
            rows: 4,
            scrollback_limit: 4,
        });
        vt.feed(b"first\r\nsecond\x1b7\r\nthird");
        if in_alternate_screen {
            vt.feed(b"\x1b[?1049h");
        }
        vt.resize(8, 3);
        if in_alternate_screen {
            vt.feed(b"\x1b[?1049l");
        }
        vt.feed(b"\x1b8!");
        assert_eq!(vt.row_text_range(1, 0, None), "second!");
        assert_eq!(vt.row_text_range(2, 0, None), "third");
    }
}

#[test]
fn split_utf8_keeps_the_following_text_and_control_sequences() {
    let mut vt = BuiltinVt::new(VtConfig::default());
    vt.feed(&[0xc3]);
    vt.feed(&[0xa9, b'a', 0xc3]);
    vt.feed(&[0xa9, 0xc3]);
    vt.feed(b"b\x1b[31mc");

    let snapshot = vt.snapshot(PaneId::new(), 0);
    assert_eq!(vt.row_text_range(0, 0, None), "éaé�bc");
    assert_eq!(snapshot.rows_data[0].cells[5].fg, Color::Indexed(1));
}

#[test]
fn bounded_osc_parser_preserves_full_hyperlinks_and_directory_names() {
    use daedalus_proto::terminal_grid::LinkSpan;
    use daedalus_vt::SemanticEvent;
    use std::path::PathBuf;

    let mut vt = BuiltinVt::new(VtConfig::default());
    let domain = "https://example.test/";
    let url = format!(
        "{domain}{}",
        "a".repeat(LinkSpan::MAX_URI_BYTES - domain.len())
    );
    vt.feed(format!("\x1b]8;;{url}\x07link\x1b]8;;\x07").as_bytes());
    assert_eq!(vt.snapshot(PaneId::new(), 0).rows_data[0].links[0].url, url);
    assert_eq!(
        vt.feed(b"\x1b]7;file:///tmp/one;two\x07"),
        vec![SemanticEvent::CwdChanged {
            host: String::new(),
            path: PathBuf::from("/tmp/one;two")
        }]
    );
}

#[test]
fn shrinking_a_wide_link_ends_its_span_before_the_blank_cell() {
    let mut vt = BuiltinVt::new(VtConfig {
        cols: 4,
        rows: 2,
        scrollback_limit: 4,
    });
    vt.feed("\x1b]8;;https://example.test/guide\x07A界\x1b]8;;\x07".as_bytes());
    vt.resize(2, 2);

    let snapshot = vt.snapshot(PaneId::new(), 0);
    let row = &snapshot.rows_data[0];
    assert_eq!(row.cells[1].text, " ");
    assert_eq!((row.links[0].start, row.links[0].end), (0, 1));
}
