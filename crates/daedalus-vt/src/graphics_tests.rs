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
    let plain = |_: &mut BuiltinVt, _: &mut crate::graphics::Graphics, _: &[u8]| Vec::new();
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

fn graphics_error(vt: &mut dyn VtEngine, command: &str, expected: &str) {
    let events = vt.feed(format!("\x1b_G{command}\x1b\\").as_bytes());
    assert!(
        matches!(&events[..], [SemanticEvent::TerminalReply(reply)] if String::from_utf8_lossy(reply).contains(expected)),
        "{command} {events:?}"
    );
}

fn rgba(png: &str) -> Vec<u8> {
    use base64::prelude::*;
    let data = BASE64_STANDARD.decode(png).unwrap();
    let mut reader = png::Decoder::new(std::io::Cursor::new(data))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut pixels).unwrap();
    pixels
}

#[test]
fn graphics_transfer_bounds() {
    exercise(|vt| {
        let pane = PaneId::new();
        // A zlib stream with red and blue RGB pixels, split at a base64 boundary.
        vt.feed(b"ab\x1b_Ga=T,i=1,p=3,o=z,f=24,s=2,v=1,x=1,w=1,X=2,Y=3,z=5,c=4,r=2,C=1,m=1;eJz7zwAE\x1b\\");
        vt.feed(b"\x1b_Gm=0;/wEG/wH/\x1b\\");
        vt.feed(b"\x1b_Ga=T,i=2,p=7,P=1,Q=3,H=1,z=-1,f=24,s=1,v=1;/wAA\x1b\\");
        let before = vt.snapshot(pane, 0);
        let images = &before.rows_data[0].images;
        assert_eq!(images.len(), 2);
        assert_eq!((images[0].id, images[0].col, images[0].z), (2, 3, -1));
        assert_eq!(vt.cursor().col, 2);
        let top = &images[1];
        assert_eq!(
            (
                top.col,
                top.cols,
                top.rows,
                top.x_offset,
                top.y_offset,
                top.z
            ),
            (2, 4, 2, 2, 3, 5)
        );
        assert_eq!(rgba(&top.png), [0, 0, 255, 255]);
        for (command, error) in [
            ("a=p,i=1,p=3,P=2,Q=7", "ECYCLE"),
            ("a=p,i=2,P=1,Q=9", "ENOPARENT"),
            ("a=p,i=1,x=3", "EINVAL"),
            ("a=T,i=1,t=f;L3RtcA==", "ENOTSUP"),
            ("a=T,i=1,f=24,s=1,v=1,m=1;AQ==", "EINVAL"),
            (
                "a=T,i=1,f=24,s=1,v=1,o=z;eJztwQENAAAAwqBK75/OHG5AAQAAAAAAAAD3BsEDAIs=",
                "E2BIG",
            ),
            ("a=T,i=1,f=24,s=2,v=1,o=z;eJz7zwAE/wEG", "EINVAL"),
            ("a=T,i=1,f=24,s=2,v=1,o=z;eJz7zwAE/wEG/wH/AAAA", "EINVAL"),
        ] {
            graphics_error(vt, command, error);
        }
        assert_eq!(&vt.snapshot(pane, 1).rows_data[0].images, images);
        vt.feed(b"\r\n\r\n\r\n");
        vt.resize(5, 3);
        let after = vt.snapshot(pane, 2);
        let clipped = &after.rows_data[0].images[0];
        assert_eq!((clipped.col, clipped.cols, clipped.row_offset), (2, 4, 1));
        vt.feed(b"\x1b_Ga=d,d=I,i=1,p=3\x1b\\");
        graphics_error(vt, "a=p,i=2", "ENOENT");
        assert!(
            vt.snapshot(pane, 3)
                .rows_data
                .iter()
                .all(|row| row.images.is_empty())
        );
    });
}

#[test]
fn graphics_animation_lifetime() {
    exercise(|vt| {
        let pane = PaneId::new();
        let animation = |vt: &dyn VtEngine| {
            vt.snapshot(pane, 0).rows_data[0].images[0]
                .animation
                .clone()
                .unwrap()
        };
        vt.feed(b"\x1b_Ga=T,i=3,f=24,s=2,v=1,C=1;/wAAAP8A\x1b\\");
        vt.feed(b"\x1b_Ga=f,i=3,c=1,x=1,f=32,s=1,v=1,z=75;AAD/gA==\x1b\\");
        vt.feed(b"\x1b_Ga=a,i=3,s=3,v=3,r=1,z=50\x1b\\");
        let a = animation(vt);
        assert_eq!((a.current, a.loops, a.playing), (0, 2, true));
        assert_eq!((a.frames[0].duration_ms, a.frames[1].duration_ms), (50, 75));
        assert_eq!(rgba(&a.frames[1].png), [255, 0, 0, 255, 0, 127, 128, 255]);
        vt.feed(b"\x1b_Ga=c,i=3,r=1,c=2,x=1,w=1,h=1,C=1\x1b\\");
        vt.feed(b"\x1b_Ga=a,i=3,c=2,s=1\x1b\\");
        let paused = animation(vt);
        assert_eq!((paused.current, paused.playing), (1, false));
        assert!(paused.revision > a.revision);
        assert_eq!(
            rgba(&paused.frames[1].png),
            [255, 0, 0, 255, 255, 0, 0, 255]
        );
        graphics_error(vt, "a=a,i=3,c=4", "ENOENT");
        assert_eq!(paused, animation(vt));
        vt.feed(b"\x1b_Ga=d,d=F,i=3,r=2\x1b\\");
        assert_eq!(animation(vt).current, 0);
        for _ in 1..64 {
            vt.feed(b"\x1b_Ga=f,i=3,s=1,v=1;/wAA/w==\x1b\\");
        }
        assert_eq!(animation(vt).frames.len(), 64);
        graphics_error(vt, "a=f,i=3,s=1,v=1;/wAA/w==", "E2BIG");
        vt.feed(b"\x1bc");
        graphics_error(vt, "a=a,i=3,s=3", "ENOENT");
        assert!(vt.snapshot(pane, 1).rows_data[0].images.is_empty());
    });
}

#[test]
fn graphics_animation_lifetime_cropped_views_share_the_timeline() {
    exercise(|vt| {
        let pane = PaneId::new();
        vt.feed(b"\x1b_Ga=T,i=3,p=1,f=24,s=2,v=1,C=1;/wAAAP8A\x1b\\");
        vt.feed(b"\x1b_Ga=p,i=3,p=2,x=1,C=1\x1b\\");
        vt.feed(b"\x1b_Ga=f,i=3,s=1,v=1,Y=4278190335,z=-1;AAD//w==\x1b\\");
        vt.feed(b"\x1b_Ga=f,i=3,s=1,v=1,r=1,x=1,X=1;AAAAAA==\x1b\\");
        let snapshot = vt.snapshot(pane, 0);
        let images = &snapshot.rows_data[0].images;
        assert_eq!(images.len(), 2);
        let full = images[0].animation.as_ref().unwrap();
        let cropped = images[1].animation.as_ref().unwrap();
        assert_eq!(full.revision, cropped.revision);
        assert_eq!(rgba(&full.frames[1].png), [0, 0, 255, 255, 255, 0, 0, 255]);
        assert_eq!(rgba(&cropped.frames[1].png), [255, 0, 0, 255]);
        assert_eq!(cropped.frames[1].duration_ms, 0);
        assert_eq!(rgba(&images[1].png), [0, 0, 0, 0]);
        for (command, error) in [
            ("a=f,i=3,s=1,v=1,r=9;AAAAAA==", "ENOENT"),
            ("a=f,i=3,s=1,v=1,c=9;AAAAAA==", "ENOENT"),
            ("a=f,i=3,s=1,v=1,x=2;AAAAAA==", "EINVAL"),
            ("a=f,i=3,s=1,v=1,X=2;AAAAAA==", "ENOTSUP"),
            ("a=a,i=3,s=2", "ENOTSUP"),
            ("a=c,i=3,r=1,c=1", "EINVAL"),
            ("a=d,d=F,i=3,r=3", "ENOENT"),
        ] {
            graphics_error(vt, command, error);
        }
        assert_eq!(&vt.snapshot(pane, 1).rows_data[0].images, images);
        vt.feed(b"\x1b_Ga=d,i=3,d=F,r=1\x1b\\");
        assert_eq!(
            rgba(&vt.snapshot(pane, 2).rows_data[0].images[1].png),
            [255, 0, 0, 255]
        );
        vt.feed(b"\x1b_Ga=d,i=3,d=F,r=1\x1b\\");
        graphics_error(vt, "a=p,i=3", "ENOENT");
    });
}

#[test]
fn graphics_transfer_bounds_relative_moves_and_chunk_errors() {
    exercise(|vt| {
        let pane = PaneId::new();
        vt.feed(b"abc\x1b_Ga=T,i=1,p=1,C=1,f=24,s=1,v=1;/wAA\x1b\\");
        vt.feed(b"\x1b_Ga=p,i=1,p=2,P=1,Q=1,H=-1,V=1\x1b\\");
        vt.feed(b"\x1b_Ga=p,i=1,p=3,P=1,Q=2,H=1,V=1\x1b\\");
        let positions = |vt: &dyn VtEngine| {
            vt.snapshot(pane, 0)
                .rows_data
                .iter()
                .map(|row| row.images[0].col)
                .collect::<Vec<_>>()
        };
        assert_eq!(positions(vt), [3, 2, 3]);
        vt.feed(b"de\x1b_Ga=p,i=1,p=1,C=1\x1b\\");
        assert_eq!(positions(vt), [5, 4, 5]);
        graphics_error(vt, "a=p,i=1,p=1,P=1,Q=3", "ECYCLE");
        graphics_error(vt, "a=p,i=1,p=1,P=1,Q=1", "ECYCLE");
        graphics_error(vt, "a=p,i=1,p=2,P=1,Q=1,H=-9", "EINVAL");
        assert_eq!(positions(vt), [5, 4, 5]);
        vt.feed(b"\x1b_Ga=d,d=I,i=1,p=2\x1b\\");
        assert!(vt.snapshot(pane, 1).rows_data[2].images.is_empty());
        graphics_error(vt, "a=T,i=1,m=1;!!!!", "EINVAL");
        vt.feed(b"\x1b_Ga=T,i=1,m=1;/wAA\x1b\\");
        graphics_error(vt, "m=0;", "EINVAL");
        assert_eq!(vt.snapshot(pane, 2).rows_data[0].images.len(), 1);
    });
}

#[test]
fn graphics_animation_lifetime_shared_fixture() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../tests/graphics.json")).unwrap();
    exercise(|vt| {
        for command in fixture["commands"].as_array().unwrap() {
            vt.feed(command.as_str().unwrap().as_bytes());
        }
        vt.resize(5, 3);
        let mut expected: daedalus_proto::InlineImage =
            serde_json::from_value(fixture["placement"].clone()).unwrap();
        expected.animation = Some(serde_json::from_value(fixture["animation"].clone()).unwrap());
        let mut actual = vt.snapshot(PaneId::new(), 0).rows_data[0].images[0].clone();
        // Compare decoded pixels, independent of encoder compression choices.
        assert_eq!(rgba(&actual.png), rgba(&expected.png));
        expected.png.clear();
        actual.png.clear();
        let animation = actual.animation.as_mut().unwrap();
        // The fixture starts at the instant playback begins.
        animation.elapsed_ms = 0;
        for (frame, reference) in animation
            .frames
            .iter_mut()
            .zip(&mut expected.animation.as_mut().unwrap().frames)
        {
            assert_eq!(rgba(&frame.png), rgba(&reference.png));
            frame.png.clear();
            reference.png.clear();
        }
        for sample in fixture["samples"].as_array().unwrap() {
            let (elapsed, frame, next): (u64, usize, Option<u64>) =
                serde_json::from_value(sample.clone()).unwrap();
            assert_eq!(animation.frame_at(elapsed), Some((frame, next)));
        }
        assert_eq!(actual, expected);
    });
}

#[test]
fn graphics_transfer_bounds_clear_reclaims_anonymous_images() {
    exercise(|vt| {
        let pane = PaneId::new();
        vt.feed(b"\x1b_Ga=T,i=99,s=1,v=1,C=1;/wAA/w==\x1b\\");
        for _ in 0..70 {
            vt.feed(b"\x1b_Ga=T,s=1,v=1,C=1;/wAA/w==\x1b\\");
            assert!(
                vt.snapshot(pane, 0).rows_data[0]
                    .images
                    .iter()
                    .any(|i| i.id != 99)
            );
            vt.feed(b"\x1b[2J");
        }
        vt.feed(b"\x1b_Ga=p,i=99,C=1\x1b\\");
        assert_eq!(vt.snapshot(pane, 1).rows_data[0].images[0].id, 99);
    });
}

#[test]
fn graphics_animation_lifetime_metadata_updates_all_views_without_ticks() {
    exercise(|vt| {
        let pane = PaneId::new();
        vt.feed(b"\x1b_Ga=T,i=3,p=1,f=24,s=2,v=1,C=1;/wAAAP8A\x1b\\");
        vt.feed(b"\x1b_Ga=f,i=3,c=1,x=1,f=32,s=1,v=1,z=75;AAD/gA==\x1b\\");
        vt.feed(b"\x1b_Ga=a,i=3,s=3,v=3,r=1,z=50\x1b\\");
        vt.feed(b"\x1b_Ga=p,i=3,p=2,x=1,C=1\x1b\\");
        let before = vt.snapshot(pane, 0);
        let views = &before.rows_data[0].images;
        assert_eq!(
            views[0].animation.as_ref().unwrap().elapsed_ms,
            views[1].animation.as_ref().unwrap().elapsed_ms
        );
        vt.feed(b"\x1b_Ga=a,i=3,s=1,c=2,r=2,z=125\x1b\\");
        let delta = vt.take_dirty_delta(pane, 1).unwrap();
        let images = &delta.dirty_rows[0].images;
        assert_eq!(images.len(), 2);
        for (old, new) in views.iter().zip(images) {
            let a = new.animation.as_ref().unwrap();
            assert_eq!(
                a.frames[1].png,
                old.animation.as_ref().unwrap().frames[1].png
            );
            assert_eq!(
                (a.current, a.frames[1].duration_ms, a.playing, a.elapsed_ms),
                (1, 125, false, 0)
            );
        }
        vt.feed(b"\x1b_Ga=a,i=3,s=3\x1b\\");
        vt.take_dirty_delta(pane, 2).unwrap();
        vt.snapshot(pane, 3);
        assert!(vt.take_dirty_delta(pane, 4).is_none());
    });
}

#[test]
fn graphics_composition_reads_source_row_independently_of_destination() {
    exercise(|vt| {
        let pane = PaneId::new();
        // Copy the green bottom pixel of the red/green frame to the top of a blue frame.
        vt.feed(b"\x1b_Ga=T,i=3,f=24,s=1,v=2,C=1;/wAAAP8A\x1b\\");
        vt.feed(b"\x1b_Ga=f,i=3,f=24,s=1,v=2;AAD/AAD/\x1b\\");
        vt.feed(b"\x1b_Ga=c,i=3,r=1,c=2,Y=1,y=0,w=1,h=1,C=1\x1b\\");
        let snapshot = vt.snapshot(pane, 0);
        let frames = &snapshot.rows_data[0].images[0]
            .animation
            .as_ref()
            .unwrap()
            .frames;
        assert_eq!(rgba(&frames[0].png), [255, 0, 0, 255, 0, 255, 0, 255]);
        assert_eq!(rgba(&frames[1].png), [0, 255, 0, 255, 0, 0, 255, 255]);
    });
}

#[test]
fn graphics_anonymous_images_are_unreachable_by_protocol_id() {
    exercise(|vt| {
        let pane = PaneId::new();
        vt.feed(b"\x1b_Ga=T,p=5,s=1,v=1,C=1;/wAA/w==\x1b\\");
        let original = vt.snapshot(pane, 0).rows_data[0].images.clone();
        assert_eq!(original[0].id, 0);
        for command in [
            "a=p,i=1,C=1",
            "a=p,i=0,C=1",
            "a=f,i=1,s=1,v=1;AAAA/w==",
            "a=a,i=1,s=3",
            "a=c,i=1",
            "a=d,d=F,i=1",
        ] {
            let events = vt.feed(format!("\x1b_G{command}\x1b\\").as_bytes());
            assert!(
                matches!(&events[..], [SemanticEvent::TerminalReply(reply)] if String::from_utf8_lossy(reply).contains("ENOENT")),
                "{command} {events:?}"
            );
        }
        let reply = vt.feed(b"\x1b_Ga=T,i=2,P=1,Q=5,s=1,v=1;AAAA/w==\x1b\\");
        assert!(
            matches!(&reply[..], [SemanticEvent::TerminalReply(r)] if r.starts_with(b"\x1b_Gi=2;ENOPARENT"))
        );
        vt.feed(b"\x1b_Ga=d,d=I,i=1\x1b\\");
        assert_eq!(vt.snapshot(pane, 1).rows_data[0].images, original);
        vt.feed(b"\x1b_Ga=T,i=1,p=5,s=1,v=1,C=1;AAAA/w==\x1b\\");
        let snapshot = vt.snapshot(pane, 2);
        let images = &snapshot.rows_data[0].images;
        assert_eq!(images.len(), 2);
        assert_eq!(images[0], original[0]);
        assert_eq!(images[1].id, 1);
        vt.feed(b"\x1b_Ga=d,d=I,i=1\x1b\\");
        assert_eq!(vt.snapshot(pane, 3).rows_data[0].images, original);
    });
}

#[test]
fn graphics_alternate_exit_reclaims_placements_even_with_immediate_reentry() {
    exercise(|vt| {
        let pane = PaneId::new();
        vt.feed(b"\x1b_Ga=T,i=7,s=1,v=1,C=1;/wAA/w==\x1b\\");
        let primary = vt.snapshot(pane, 0).rows_data[0].images.clone();
        vt.feed(b"\x1b[?1049h");
        for _ in 0..70 {
            vt.feed(b"\x1b_Ga=p,i=7,C=1,r=8\x1b\\\x1b_Ga=T,s=1,v=1,C=1,r=8;AAAA/w==\x1b\\");
            vt.feed(b"\x1b[?25l");
            assert_eq!(vt.snapshot(pane, 1).rows_data[0].images.len(), 2);
            vt.feed(b"\x1b[?104");
            vt.feed(b"9l\x1b[?1049h");
            assert!(
                vt.snapshot(pane, 2)
                    .rows_data
                    .iter()
                    .all(|row| row.images.is_empty())
            );
        }
        vt.feed(b"\x1b[?1049l");
        assert_eq!(vt.snapshot(pane, 3).rows_data[0].images, primary);
    });
}

#[test]
fn graphics_erase_uses_the_viewport_top_across_row_id_gaps() {
    exercise(|vt| {
        let pane = PaneId::new();
        vt.feed(b"\x1b[2;1H\x1b_Ga=T,s=1,v=1,r=1,C=1;/wAA/w==\x1b\\");
        vt.feed(b"\x1b[?1049h\x1b[?1049l\n\n");
        assert_eq!(vt.snapshot(pane, 0).rows_data[0].images.len(), 1);
        vt.feed(b"\x1b[2J");
        assert!(vt.snapshot(pane, 1).rows_data[0].images.is_empty());
    });
}

#[test]
fn graphics_reuses_anonymous_capacity_after_history_loss() {
    for eviction in [b"\n\n\n\x1b[3J".as_slice(), &[b'\n'; 13]] {
        exercise(|vt| {
            let upload = b"\x1b_Ga=T,s=1,v=1,r=1,C=1;/wAA/w==\x1b\\";
            assert!(vt.feed(&upload.repeat(64)).is_empty());
            assert_eq!(vt.snapshot(PaneId::new(), 0).rows_data[0].images.len(), 64);
            let mut input = eviction.to_vec();
            input.extend_from_slice(upload);
            assert!(vt.feed(&input).is_empty());
            assert_eq!(vt.snapshot(PaneId::new(), 1).rows_data[2].images.len(), 1);
        });
    }
}

#[test]
fn graphics_eviction_keeps_partial_images_dependencies_and_named_data() {
    exercise(|vt| {
        vt.feed(b"\x1b_Ga=T,i=1,p=1,s=1,v=1,r=1,C=1;/wAA/w==\x1b\\");
        vt.feed(b"\x1b_Ga=p,i=1,P=1,Q=1,V=1,r=1,C=1\x1b\\");
        vt.feed(b"\x1b_Ga=T,s=1,v=1,r=2,C=1;/wAA/w==\x1b\\");
        vt.feed(&[b'\n'; 13]);
        let history = vt.scrollback_window(10, 3);
        assert_eq!(history[0].images.len(), 2);
        assert_eq!(history[0].images[1].row_offset, 1);
        vt.feed(b"\n\x1b_Ga=p,i=1,C=1\x1b\\");
        assert_eq!(vt.snapshot(PaneId::new(), 1).rows_data[2].images[0].id, 1);
    });
}
