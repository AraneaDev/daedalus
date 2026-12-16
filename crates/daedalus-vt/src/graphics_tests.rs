use super::*;

fn exercise(test: impl Fn(&mut dyn VtEngine)) {
    let config = VtConfig {
        cols: 8,
        rows: 3,
        scrollback_limit: 10,
    };
    test(&mut BuiltinVt::new(config));
    #[cfg(feature = "ghostty-vt")]
    test(&mut ghostty::GhosttyVt::new(config));
}

#[test]
fn graphics_transfer_placement_history_and_deletion() {
    exercise(|vt| {
        let pane = PaneId::new();
        vt.take_dirty_delta(pane, 0);
        let mut events = Vec::new();
        for byte in b"\x1b_Ga=t,f=32,s=1,v=1,i=7,m=1;/wAA\x1b\\\x1b_Gm=0;/w==\x1b\\" {
            events.extend(vt.feed(&[*byte]));
        }
        assert_eq!(
            events,
            vec![SemanticEvent::TerminalReply(b"\x1b_Gi=7;OK\x1b\\".to_vec())]
        );
        assert!(vt.snapshot(pane, 1).rows_data[0].images.is_empty());
        vt.feed(b"ab\x1b_Ga=p,i=7,c=4,r=2,C=1\x1b\\");
        let delta = vt.take_dirty_delta(pane, 2).unwrap();
        assert_eq!(delta.dirty_rows.len(), 3);
        let image = &delta.dirty_rows[0].images[0];
        assert_eq!(
            (
                image.id,
                image.col,
                image.cols,
                image.rows,
                image.row_offset
            ),
            (7, 2, 4, 2, 0)
        );
        assert!(image.png.starts_with("iVBOR"));
        assert_eq!(delta.cursor.col, 2);
        vt.feed(b"\r\n\r\n\r\n");
        assert_eq!(
            vt.take_dirty_delta(pane, 3).unwrap().dirty_rows[0].images[0].row_offset,
            1
        );
        assert_eq!(&vt.scrollback_window(1, 3)[0].images[0], image);
        vt.resize(5, 3);
        assert_eq!(vt.snapshot(pane, 4).rows_data[0].images[0].row_offset, 1);
        vt.take_dirty_delta(pane, 4);
        vt.feed(b"\x1b_Ga=d,d=I,i=7\x1b\\");
        let delta = vt.take_dirty_delta(pane, 5).unwrap();
        assert_eq!(delta.dirty_rows.len(), 3);
        assert!(delta.dirty_rows.iter().all(|row| row.images.is_empty()));
        assert!(vt.scrollback_window(1, 3)[0].images.is_empty());
        assert!(vt.take_dirty_delta(pane, 6).is_none());
    });
}

#[test]
fn graphics_invalid_data_and_unsupported_modes_never_reach_the_screen() {
    exercise(|vt| {
        for command in [
            "f=100;AAAA",
            "f=24,s=1,v=1;!!!!",
            "f=32,s=2049,v=1;AAAA",
            "t=f;AAAA",
            "o=z;AAAA",
            "a=f;AAAA",
            "a=p",
            "f=32,s=1,v=1;AAAA",
        ] {
            let events = vt.feed(format!("\x1b_Gi=8,{command}\x1b\\").as_bytes());
            assert!(
                matches!(&events[..],[SemanticEvent::TerminalReply(reply)] if reply.starts_with(b"\x1b_Gi=8;E")),
                "{command} {events:?}"
            );
        }
        vt.feed(b"ok");
        let row = &vt.snapshot(PaneId::new(), 0).rows_data[0];
        assert!(row.images.is_empty());
        assert_eq!(row.cells[0].text, "o");
    });
}

#[test]
fn graphics_normalize_png_quiet_queries_and_screen_switches() {
    exercise(|vt| {
        let pane = PaneId::new();
        vt.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=1,c=2,r=2;/wAA\x1b\\");
        assert_eq!((vt.cursor().col, vt.cursor().row), (2, 1));
        let png = vt.snapshot(pane, 1).rows_data[0].images[0].png.clone();
        let reply = vt.feed(format!("\x1b_Ga=q,f=100,i=2;{png}\x1b\\").as_bytes());
        assert_eq!(
            reply,
            vec![SemanticEvent::TerminalReply(b"\x1b_Gi=2;OK\x1b\\".to_vec())]
        );
        assert!(vt.feed(b"\x1b_Ga=p,i=2,q=2\x1b\\").is_empty());
        assert!(vt.snapshot(pane, 2).rows_data[1].images.is_empty());
        vt.feed(b"\x1b[?1049h");
        assert!(vt.snapshot(pane, 3).rows_data[0].images.is_empty());
        vt.feed(b"\x1b[?1049l");
        assert_eq!(vt.snapshot(pane, 4).rows_data[0].images[0].png, png);
        vt.feed(b"\x1b[2J");
        assert!(vt.snapshot(pane, 5).rows_data[0].images.is_empty());
        vt.feed(format!("\x1b_Ga=T,f=100,i=2;{png}\x1b\\").as_bytes());
        assert!(
            vt.snapshot(pane, 6)
                .rows_data
                .iter()
                .any(|r| r.images.first().is_some_and(|p| p.png == png))
        );
        vt.feed(b"\x1bc\x1b_Ga=p,i=2\x1b\\");
        assert!(vt.snapshot(pane, 7).rows_data[0].images.is_empty());
    });
}

#[test]
fn graphics_replacement_and_deletion_reclaim_capacity() {
    exercise(|vt| {
        let pane = PaneId::new();
        for _ in 0..128 {
            vt.feed(b"\x1b_Ga=T,f=24,s=1,v=1,i=1,C=1;/wAA\x1b\\");
        }
        assert_eq!(vt.snapshot(pane, 1).rows_data[0].images.len(), 1);
        for id in 2..=64 {
            vt.feed(format!("\x1b_Ga=T,f=24,s=1,v=1,i={id},C=1;/wAA\x1b\\").as_bytes());
        }
        for extra in [
            b"\x1b_Ga=p,i=1\x1b\\".as_slice(),
            b"\x1b_Ga=T,f=24,s=1,v=1,i=65;/wAA\x1b\\",
        ] {
            assert!(
                matches!(&vt.feed(extra)[..],[SemanticEvent::TerminalReply(r)] if r.windows(5).any(|s|s==b"E2BIG"))
            );
        }
        assert_eq!(vt.snapshot(pane, 2).rows_data[0].images.len(), 64);
        vt.feed(b"\x1b_Ga=d,d=A\x1b\\\x1b_Ga=T,f=24,s=1,v=1,i=65;/wAA\x1b\\");
        assert_eq!(vt.snapshot(pane, 3).rows_data[0].images[0].id, 65);
    });
}

#[test]
fn graphics_cancel_partial_transfer_and_recover_after_oversized_input() {
    exercise(|vt| {
        vt.feed(b"\x1b_Ga=T,f=32,s=1,v=1,i=7,m=1;/wAA\x1b\\");
        vt.feed(b"\x1b_Ga=d,d=A\x1b\\");
        let oversized = format!("\x1b_Ga=T,f=32,s=1,v=1,i=8;{}\x1b\\", "A".repeat(8192));
        let events = vt.feed(oversized.as_bytes());
        assert!(
            matches!(&events[..],[SemanticEvent::TerminalReply(r)] if r.starts_with(b"\x1b_Gi=8;E2BIG"))
        );
        vt.feed(b"\x1b_Ga=T,f=32,s=1,v=1,i=9,C=1;/wAA/w==\x1b\\Z");
        let row = &vt.snapshot(PaneId::new(), 0).rows_data[0];
        assert_eq!(row.images[0].id, 9);
        assert_eq!(row.cells[0].text, "Z");
    });
}

#[test]
fn graphics_reset_preserves_one_pending_redraw() {
    // A backend may repaint the text grid on reset, masking a lost image update.
    let mut vt = BuiltinVt::new(VtConfig::default());
    let mut graphics = graphics::Graphics::default();
    let plain = |_: &mut BuiltinVt, _: &[u8]| Vec::new();
    graphics.feed(&mut vt, b"\x1bc", plain);
    assert!(!graphics.changed());
    graphics.feed(&mut vt, b"\x1b_Ga=T,f=24,s=1,v=1,i=1,C=1;/wAA\x1b\\", plain);
    assert!(graphics.placed());
    assert!(graphics.changed());

    graphics.feed(&mut vt, b"\x1bc", plain);
    assert!(!graphics.placed());
    // Another reset before the next frame must not discard the invalidation.
    graphics.feed(&mut vt, b"\x1bc", plain);
    assert!(graphics.changed());
    assert!(!graphics.changed());
}
