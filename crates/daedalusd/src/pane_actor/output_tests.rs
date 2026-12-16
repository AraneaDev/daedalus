use super::*;

#[test]
fn implicit_agent_target_is_offline_as_soon_as_exit_is_observed() {
    assert!(pane_is_live(PaneStatus::Busy, false));
    // ConPTY can still be draining with a live-looking tracker status.
    assert!(!pane_is_live(PaneStatus::Busy, true));
    assert!(!pane_is_live(PaneStatus::Exited { code: Some(0) }, false));
}

#[test]
fn terminal_grid_budget_preserves_tall_panes_and_rejects_excess_cells() {
    assert_eq!(terminal_grid_dimensions(0, 0).unwrap(), (1, 1));
    assert_eq!(terminal_grid_dimensions(120, 400).unwrap(), (120, 400));
    assert_eq!(terminal_grid_dimensions(512, 512).unwrap(), (512, 512));
    assert!(matches!(
        terminal_grid_dimensions(513, 512),
        Err(ProtoError::InvalidRequest(_))
    ));
}

#[test]
fn conpty_grid_axes_fit_signed_terminal_dimensions() {
    for (cols, rows) in [(120, 400), (32767, 8), (8, 32767)] {
        validate_conpty_dimensions(cols, rows).unwrap();
    }
    for (cols, rows) in [(32768, 8), (8, 32768)] {
        assert!(matches!(
            validate_conpty_dimensions(cols, rows),
            Err(ProtoError::InvalidRequest(_))
        ));
    }
}

#[cfg(not(windows))]
#[test]
fn native_grid_accepts_unsigned_dimensions_outside_windows() {
    for (cols, rows) in [(u16::MAX, 1), (1, u16::MAX)] {
        assert_eq!(
            native_terminal_grid_dimensions(cols, rows).unwrap(),
            (cols, rows)
        );
    }
}

#[test]
fn closed_receiver_keeps_reader_draining_through_eof() {
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
    let mut pipe = std::io::Cursor::new(vec![0; 16_384]);
    read_pty_output(&mut pipe, tx, Default::default());
    assert_eq!(pipe.position(), 16_384);
}

#[tokio::test]
async fn timed_out_exit_drains_buffered_output_without_waiting_for_eof() {
    let (reader, mut receiver) = mpsc::channel(2);
    reader.send(PtyOutput::Bytes(vec![42])).await.unwrap();
    let elapsed = Some(tokio::time::Instant::now());
    assert!(
        matches!(next_pty_output(&mut receiver, elapsed).await, Some(PtyOutput::Bytes(bytes)) if bytes == [42])
    );
    assert!(next_pty_output(&mut receiver, elapsed).await.is_none());
    assert!(reader.is_closed());
}

#[test]
fn activity_flushes_without_cells_and_coalesces_duplicate_titles() {
    let (events, mut receiver) = broadcast::channel(16);
    let (writer, _) = mpsc::channel(1);
    let mut output = PaneOutput::new(
        WorkspaceId::new(),
        PaneId::new(),
        PaneRole::Service,
        8,
        2,
        EventPublisher::new(events),
        Default::default(),
    );
    output.feed(b"seed", &writer);
    output.flush_delta();
    assert!(matches!(receiver.try_recv(), Ok(ServerEvent::GridDelta(_))));
    output.feed(b"\x1b]0;codex\x07", &writer);
    output.flush_delta();
    let Ok(ServerEvent::GridDelta(delta)) = receiver.try_recv() else {
        panic!("missing title delta")
    };
    assert!(delta.dirty_rows.is_empty());
    assert_eq!(delta.activity.unwrap().title, "codex");
    output.feed(b"\x1b]0;codex\x07", &writer);
    output.flush_delta();
    assert!(receiver.try_recv().is_err());
    output.feed(b"\x07\x07", &writer);
    output.flush_delta();
    let Ok(ServerEvent::GridDelta(delta)) = receiver.try_recv() else {
        panic!("missing attention delta")
    };
    assert_eq!(delta.activity.unwrap().attention_seq, 2);
}

#[test]
fn terminal_mode_changes_publish_a_grid_event_without_cells() {
    let (events, mut receiver) = broadcast::channel(16);
    let (writer, _) = mpsc::channel(1);
    let mut output = PaneOutput::new(
        WorkspaceId::new(),
        PaneId::new(),
        PaneRole::Service,
        8,
        2,
        EventPublisher::new(events),
        Default::default(),
    );
    output.feed(b"seed", &writer);
    output.flush_delta();
    let _ = receiver.try_recv().unwrap();

    output.feed(b"\x1b[?1000;1006h", &writer);
    output.flush_delta();
    let Ok(ServerEvent::GridDelta(delta)) = receiver.try_recv() else {
        panic!("missing mode delta");
    };
    assert_eq!(delta.seq, 2);
    assert!(delta.dirty_rows.is_empty());
    assert_eq!(
        delta.terminal_modes.mouse,
        daedalus_proto::MouseTracking::Button
    );
    assert!(delta.terminal_modes.sgr_mouse);
}

#[test]
fn graphics_animation_lifetime_replay_samples_a_fresh_snapshot() {
    let (events, _) = broadcast::channel(2);
    let (writer, _reader) = mpsc::channel(1);
    let mut output = PaneOutput::new(
        WorkspaceId::new(),
        PaneId::new(),
        PaneRole::Service,
        8,
        2,
        EventPublisher::new(events),
        Default::default(),
    );
    let initial = output.updates(None, None).snapshot.unwrap();
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../../daedalus-vt/tests/graphics.json")).unwrap();
    for command in fixture["commands"].as_array().unwrap().iter().take(3) {
        output.feed(command.as_str().unwrap().as_bytes(), &writer);
    }
    output.flush_delta();
    let update = output.updates(Some(initial.seq), None);
    assert!(update.deltas.is_empty());
    let fresh = update.snapshot.unwrap();
    assert!(
        fresh
            .rows_data
            .iter()
            .flat_map(|r| &r.images)
            .any(|image| image.animation.as_ref().is_some_and(|a| a.playing))
    );
    assert!(output.updates(Some(fresh.seq), None).snapshot.is_none());
}

#[test]
fn terminal_updates_replay_retained_frames_and_resync_after_history_gap() {
    let (events, _) = broadcast::channel(2);
    let (writer, _reader) = mpsc::channel(1);
    let mut output = PaneOutput::new(
        WorkspaceId::new(),
        PaneId::new(),
        PaneRole::Service,
        8,
        2,
        EventPublisher::new(events),
        Default::default(),
    );
    let initial = output.updates(None, None).snapshot.unwrap();
    output.feed(b"one", &writer);
    let next = output.updates(Some(initial.seq), None);
    assert!(next.snapshot.is_none());
    assert_eq!(next.deltas.len(), 1);
    let seq = next.deltas[0].seq;
    assert_eq!(seq, initial.seq + 1);
    assert!(output.updates(Some(seq), None).deltas.is_empty());

    for _ in 0..256 {
        output.feed(b"two\r\n", &writer);
        output.flush_delta();
    }
    let gap = output.updates(Some(seq), None);
    let recovered = gap.snapshot.unwrap();
    assert!(recovered.seq > seq);
    assert!(gap.deltas.is_empty());
    assert!(
        output
            .updates(Some(recovered.seq + 1), None)
            .snapshot
            .is_some()
    );
}

#[tokio::test]
async fn exits_after_queued_and_late_output_and_flushes_once() {
    let pane_id = PaneId::new();
    let (events, mut subscribed) = broadcast::channel(32);
    let (write_tx, mut write_rx) = mpsc::channel::<WriteRequest>(8);
    let journal = crate::journal::Journal::default();
    let workspace_id = WorkspaceId::new();
    let epoch = WorkspaceId::new();
    let start = journal.read(workspace_id, epoch, None).cursor;
    let mut output = PaneOutput::new(
        workspace_id,
        pane_id,
        PaneRole::Runner,
        80,
        24,
        EventPublisher::new(events),
        journal.clone(),
    );
    let (tx, mut rx) = mpsc::channel(2);
    tx.send(PtyOutput::Bytes(b"abc\x1b[6n\x1b]133;C\x07".to_vec()))
        .await
        .unwrap();
    let reader = async {
        let reply = write_rx.recv().await.unwrap();
        assert_eq!(reply.data, b"\x1b[1;4R");
        tx.send(PtyOutput::Bytes(b"late\x1b]133;D;7\x07".to_vec()))
            .await
            .unwrap();
        tx.send(PtyOutput::Closed).await.unwrap();
    };
    let drain = async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while let Some(PtyOutput::Bytes(bytes)) = next_pty_output(&mut rx, Some(deadline)).await {
            output.feed(&bytes, &write_tx);
        }
        output.finish(Some(7));
    };
    tokio::join!(drain, reader);
    let history = journal.read(workspace_id, epoch, Some(start));
    assert_eq!(
        history
            .entries
            .iter()
            .map(|entry| &entry.kind)
            .collect::<Vec<_>>(),
        [
            &daedalus_proto::ActivityKind::Command {
                pane_id,
                role: PaneRole::Runner,
                exit_code: 7
            },
            &daedalus_proto::ActivityKind::Exit {
                pane_id,
                role: PaneRole::Runner,
                exit_code: Some(7)
            },
        ]
    );
    let mut observed = Vec::new();
    while let Ok(event) = subscribed.try_recv() {
        observed.push(event);
    }
    assert!(
        matches!(
            &observed[..],
            [
                ServerEvent::PaneStatusChanged { .. },
                ServerEvent::CommandFinished {
                    exit_code: 7,
                    has_failure_trace: true,
                    ..
                },
                ServerEvent::GridDelta(_),
                ServerEvent::PaneExited {
                    exit_code: Some(7),
                    ..
                },
            ]
        ),
        "{observed:?}"
    );
    assert!(
        output
            .tracker
            .last_failure_trace()
            .unwrap()
            .output
            .contains("late")
    );
}

#[test]
fn immediate_close_finishes_only_the_initial_conpty_cursor_query() {
    let query = b"\x1b[6n";
    let later = b"\x1b]133;D;0\x07\x1b[6n";
    for split in 0..=query.len() {
        let (tx, mut rx) = mpsc::channel(2);
        let startup = tx.clone().try_reserve_owned().unwrap();
        let (reply, _) = oneshot::channel();
        assert!(
            tx.try_send(WriteRequest {
                proof: None,
                written: None,
                data: b"queued".to_vec(),
                reply,
            })
            .is_ok()
        );
        drop(tx);
        let rest = [&query[split..], later].concat();
        let mut stream = conpty_reader(query[..split].chain(&rest[..]), startup);
        assert_eq!(rx.try_recv().unwrap().data, b"queued");
        assert_eq!(rx.try_recv().unwrap().data, b"\x1b[1;1R");
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, later);
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
    }
    for bytes in [b"".as_slice(), b"\x1b[6", b"\x1b[6H", b"before\x1b[6n"] {
        let (tx, mut rx) = mpsc::channel(1);
        let mut output = Vec::new();
        conpty_reader(bytes, tx.try_reserve_owned().unwrap())
            .read_to_end(&mut output)
            .unwrap();
        assert_eq!(output, bytes);
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
    }
}
