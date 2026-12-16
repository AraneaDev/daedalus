use super::*;

#[test]
fn find_retries_the_retained_query_when_the_bridge_reconnects() {
    let mut w = Workbench::new();
    let ws = workspace("Search");
    let pane_id = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app
        .handle_ui_action(UiAction::SearchText("retained".into()));
    let UiCommand::SearchPane {
        generation: interrupted,
        ..
    } = w.command()
    else {
        panic!("expected the original search");
    };

    w.app.handle_daemon_event(UiEvent::Disconnected);
    let bridge = w.app.bridge.take();
    w.app.handle_ui_action(UiAction::SearchNext);
    assert!(w.app.state.search.as_ref().unwrap().error.is_some());
    assert!(w.idle());

    w.app.bridge = bridge;
    w.app
        .handle_daemon_event(UiEvent::Snapshot(daedalus_proto::GridSnapshot {
            pane_id,
            seq: 1,
            cols: 80,
            rows: 24,
            cursor: Default::default(),
            rows_data: Vec::new(),
            history_generation: 0,
            scrollback_len: 0,
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
        }));
    assert!(w.idle());
    w.app.handle_daemon_event(UiEvent::Connected);
    let UiCommand::SearchPane {
        pane_id: target,
        query,
        generation,
        ..
    } = w.command()
    else {
        panic!("expected the retained query after reconnect");
    };
    assert_eq!(target, pane_id);
    assert_eq!(query, "retained");
    assert_ne!(interrupted, generation);
    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id,
        generation,
        matches: Vec::new(),
        total_scrollback: 0,
    });
    assert_eq!(
        w.app
            .state
            .search
            .as_ref()
            .unwrap()
            .result_label()
            .as_deref(),
        Some("No matches")
    );
    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(w.idle());
}

#[test]
fn search_rejects_stale_results_and_routes_input_and_scrollback_to_the_selected_session() {
    use daedalus_proto::{GridRow, GridSnapshot, SearchMatch};
    let mut w = Workbench::new();
    let ws = workspace("Search");
    let pane = ws.panes[1].id;
    w.app.handle_daemon_event(UiEvent::WorkspaceCreated(ws));
    w.app.activate_session(HitTarget::SelectSession(pane));
    assert_eq!(w.app.state.focused_role, PaneRole::Service);
    w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
        pane_id: pane,
        seq: 1,
        cols: 80,
        rows: 24,
        cursor: Default::default(),
        rows_data: (0..24)
            .map(|n| GridRow {
                images: Vec::new(),
                links: Vec::new(),
                wraps: false,
                wrap_column: None,
                row_index: n,
                abs_row: 100 + u64::from(n),
                cells: vec![],
            })
            .collect(),
        scrollback_len: 100,
        history_generation: 0,
    }));
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app.handle_ui_action(UiAction::SearchText("test!".into()));
    let UiCommand::SearchPane {
        pane_id,
        generation: old,
        query,
        ..
    } = w.command()
    else {
        panic!("expected search")
    };
    assert_eq!((pane_id, query.as_str()), (pane, "test!"));
    w.app.handle_ui_action(UiAction::SearchBackspace);
    assert!(matches!(w.command(), UiCommand::SearchPane { query, .. } if query == "test"));
    w.app.handle_ui_action(UiAction::SearchToggleCase);
    let UiCommand::SearchPane {
        generation: before_submit,
        case_sensitive,
        ..
    } = w.command()
    else {
        panic!("expected search")
    };
    assert!(case_sensitive);
    w.app.handle_ui_action(UiAction::SearchSubmit);
    let UiCommand::SearchPane {
        generation,
        query,
        case_sensitive,
        ..
    } = w.command()
    else {
        panic!("expected an explicit search request");
    };
    assert_eq!(query, "test");
    assert!(case_sensitive);
    assert_ne!(before_submit, generation);
    let results = |generation| UiEvent::SearchResults {
        pane_id: pane,
        generation,
        total_scrollback: 100,
        matches: [101, 5]
            .into_iter()
            .map(|abs_row| SearchMatch {
                continuations: Vec::new(),
                abs_row,
                start_col: 0,
                end_col: 4,
            })
            .collect(),
    };
    w.app.handle_daemon_event(results(old));
    w.app.handle_daemon_event(results(before_submit));
    assert!(w.app.state.search.as_ref().unwrap().matches.is_empty());
    w.app.handle_daemon_event(results(generation));
    assert_eq!(w.app.state.search.as_ref().unwrap().current_index, 0);
    w.app.handle_ui_action(UiAction::SearchNext);
    let UiCommand::RequestScrollback {
        pane_id,
        generation,
        offset_from_bottom,
        count,
        ..
    } = w.command()
    else {
        panic!("expected history request")
    };
    assert_eq!(pane_id, pane);
    assert!(offset_from_bottom > 0);
    assert_eq!(count, 24);
    w.app.handle_daemon_event(UiEvent::ScrollbackLoaded {
        pane_id: pane,
        generation,
        total_scrollback: 100,
        page: None,
        rows: vec![],
    });
    w.app.handle_ui_action(UiAction::SearchPrev);
    assert_eq!(w.app.state.search.as_ref().unwrap().current_index, 0);
    w.app.handle_ui_action(UiAction::SearchCancel);
    assert!(w.app.state.search.is_none());
    w.app.handle_ui_action(UiAction::ScrollPageUp);
    assert!(w.app.state.panes[&pane].requested_scroll_offset > 0);
    w.app.handle_ui_action(UiAction::ScrollPageDown);
    w.app.handle_ui_action(UiAction::ScrollToBottom);
    assert_eq!(w.app.state.panes[&pane].requested_scroll_offset, 0);
    w.app
        .handle_ui_action(UiAction::SendBytes(b"pwd\r".to_vec()));
    w.app.handle_ui_action(UiAction::CloseTerminal);
    w.app.handle_ui_action(UiAction::TerminalClose(
        daedalus_ui::input::TerminalCloseAction::Confirm,
    ));
    let mut pending = w
        .commands
        .try_iter()
        .filter(|c| !matches!(c, UiCommand::RequestScrollback { .. }));
    assert!(
        matches!(pending.next(), Some(UiCommand::SendInput { pane_id, data}) if pane_id == pane && data == b"pwd\r")
    );
    assert!(
        matches!(pending.next(), Some(UiCommand::ClosePaneFromDialog { pane_id: id, .. }) if id == pane)
    );
    w.app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: pane });
    assert!(!w.app.state.panes.contains_key(&pane));
}

#[test]
fn tall_terminal_find_and_scrolling_share_the_bounded_history_page() {
    use daedalus_proto::{GridRow, GridSnapshot, SearchMatch};

    let mut w = Workbench::new();
    let mut ws = workspace("Tall terminal history");
    let pane = ws.panes[0].id;
    ws.panes[0].cols = 120;
    ws.panes[0].rows = 400;
    w.app.state.set_workspaces(vec![ws]);
    let row = |index: u16, abs_row: u64| GridRow {
        images: Vec::new(),
        row_index: index,
        abs_row,
        wraps: false,
        wrap_column: None,
        links: vec![],
        cells: vec![],
    };
    w.app.handle_daemon_event(UiEvent::Snapshot(GridSnapshot {
        pane_id: pane,
        seq: 1,
        cols: 120,
        rows: 400,
        cursor: Default::default(),
        rows_data: (0..400).map(|i| row(i, 100 + u64::from(i))).collect(),
        scrollback_len: 100,
        history_generation: 0,
        terminal_modes: Default::default(),
        activity: None,
        insight: None,
    }));
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app
        .handle_ui_action(UiAction::SearchText("needle".into()));
    let UiCommand::SearchPane { generation, .. } = w.command() else {
        panic!("expected search");
    };
    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id: pane,
        generation,
        total_scrollback: 100,
        matches: vec![SearchMatch {
            continuations: Vec::new(),
            abs_row: 0,
            start_col: 0,
            end_col: 6,
        }],
    });
    let load_history = |w: &mut Workbench, requested, applied, first| {
        let UiCommand::RequestScrollback {
            pane_id,
            generation,
            offset_from_bottom,
            count,
            ..
        } = w.command()
        else {
            panic!("expected a bounded history request");
        };
        assert_eq!((pane_id, offset_from_bottom, count), (pane, requested, 256));
        w.app.handle_daemon_event(UiEvent::ScrollbackLoaded {
            pane_id,
            generation,
            total_scrollback: 100,
            page: None,
            rows: (0..256).map(|i| row(i, first + u64::from(i))).collect(),
        });
        let view = &w.app.state.panes[&pane];
        assert_eq!(
            (view.scroll_offset, view.visible_rows()[0].abs_row),
            (applied, first)
        );
    };
    load_history(&mut w, 244, 244, 0);
    w.app.scroll_pane(pane, -1, Some(400));
    load_history(&mut w, 243, 243, 1);
    w.app.handle_ui_action(UiAction::ScrollPageUp);
    load_history(&mut w, 498, 244, 0);
    w.app.handle_ui_action(UiAction::ScrollPageDown);
    let view = &w.app.state.panes[&pane];
    assert_eq!(
        (view.scroll_offset, view.visible_rows()[0].abs_row),
        (0, 100)
    );

    w.app
        .state
        .panes
        .get_mut(&pane)
        .unwrap()
        .set_rendered_rows(40);
    w.app
        .handle_ui_action(UiAction::SearchSetQuery("another needle".into()));
    let UiCommand::SearchPane { generation, .. } = w.command() else {
        panic!("expected search for offscreen live content");
    };
    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id: pane,
        generation,
        total_scrollback: 100,
        matches: vec![SearchMatch {
            continuations: Vec::new(),
            abs_row: 300,
            start_col: 0,
            end_col: 6,
        }],
    });
    let view = &w.app.state.panes[&pane];
    assert!(!view.follows_live());
    assert_eq!(view.visible_rows().len(), 40);
    assert_eq!(view.visible_rows()[20].abs_row, 300);
    assert!(w.idle());
    w.app.handle_ui_action(UiAction::ScrollToBottom);
    let view = &w.app.state.panes[&pane];
    assert!(view.follows_live());
    assert_eq!(view.visible_rows()[0].abs_row, 100);
}

#[test]
fn anchored_find_survives_a_deferred_snapshot_and_refreshes_for_resize() {
    use daedalus_proto::{GridDelta, GridRow, GridSnapshot, SearchMatch, ServerEvent};
    use daedalus_ui::bridge::AnchoredScrollback;

    for resize in [false, true] {
        let mut w = Workbench::new();
        let workspace = workspace("Anchored Find while hydrating");
        let pane_id = workspace.panes[0].id;
        let (cols, rows) = (workspace.panes[0].cols, workspace.panes[0].rows);
        w.app.state.set_workspaces(vec![workspace]);
        w.app
            .handle_daemon_event(UiEvent::AnchoredScrollbackCapability(true));
        let row = |abs_row| GridRow {
            images: Vec::new(),
            abs_row,
            row_index: 0,
            wraps: false,
            wrap_column: None,
            links: Vec::new(),
            cells: Vec::new(),
        };
        w.app.state.toggle_search(pane_id);
        w.app
            .handle_ui_action(UiAction::SearchText("needle".into()));
        let UiCommand::SearchPane { generation, .. } = w.command() else {
            panic!("expected Search request");
        };
        w.app.handle_daemon_event(UiEvent::SearchResults {
            pane_id,
            generation,
            total_scrollback: 100,
            matches: vec![SearchMatch {
                abs_row: 103,
                start_col: 0,
                end_col: 1,
                continuations: Vec::new(),
            }],
        });
        let UiCommand::RequestScrollbackAt { ticket, count, .. } = w.command() else {
            panic!("expected initial Find anchor");
        };
        assert_eq!(count, usize::from(rows));

        w.app.handle_daemon_event(UiEvent::DeferredSnapshot {
            pane_id,
            snapshot: Some(GridSnapshot {
                pane_id,
                seq: 1,
                cols,
                rows,
                cursor: Default::default(),
                rows_data: vec![row(700)],
                scrollback_len: 100,
                history_generation: 0,
                terminal_modes: Default::default(),
                activity: None,
                insight: None,
            }),
            retry_on_visible: true,
        });
        let revised_rows = rows - 1;
        if resize {
            w.app
                .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::GridDelta(GridDelta {
                    pane_id,
                    seq: 2,
                    cols,
                    rows: revised_rows,
                    cursor: Default::default(),
                    dirty_rows: vec![row(720)],
                    scrollback_len: Some(100),
                    history_generation: 0,
                    terminal_modes: Default::default(),
                    activity: None,
                    insight: None,
                })));
        }

        let reply = |ticket, offset| UiEvent::ScrollbackAt {
            pane_id,
            ticket,
            result: Ok(AnchoredScrollback {
                history_generation: 0,
                total_scrollback: 100,
                offset_from_bottom: Some(offset),
                page: None,
                rows: vec![row(103)],
            }),
        };
        w.app.handle_daemon_event(reply(ticket, 78));
        let active_offset = if resize {
            assert!(w.app.state.panes[&pane_id].follows_live());
            let UiCommand::RequestScrollbackAt {
                ticket: revised_ticket,
                abs_row: 103,
                history_generation: 0,
                count,
                ..
            } = w.command()
            else {
                panic!("expected a refreshed Find anchor after resize");
            };
            assert_ne!(revised_ticket, ticket);
            assert_eq!(count, usize::from(revised_rows));
            w.app.handle_daemon_event(reply(revised_ticket, 79));
            79
        } else {
            78
        };
        let view = &w.app.state.panes[&pane_id];
        assert_eq!(
            (view.scroll_offset, view.visible_rows()[0].abs_row),
            (active_offset, 103)
        );
        assert!(w.idle());
    }
}

#[test]
fn find_submits_the_current_query_after_initial_hydration() {
    let mut w = Workbench::new();
    w.app.state.connection = ConnectionState::Connecting;
    let ws = workspace("Search during startup");
    let pane_id = ws.panes[0].id;
    w.app
        .handle_daemon_event(UiEvent::WorkspacesLoaded(vec![ws]));
    assert_eq!(w.app.state.focused_pane_id(), Some(pane_id));
    w.app.handle_ui_action(UiAction::ToggleSearch);
    w.app
        .handle_ui_action(UiAction::SearchText("during startup".into()));
    w.app
        .handle_ui_action(UiAction::SearchSetQuery("current query".into()));
    w.app.handle_ui_action(UiAction::SearchNext);
    assert!(w.app.state.search.as_ref().unwrap().error.is_some());
    assert!(w.idle());

    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(matches!(
        w.command(),
        UiCommand::SearchPane { pane_id: target, query, .. }
            if target == pane_id && query == "current query"
    ));
    assert!(w.app.state.search.as_ref().unwrap().error.is_none());
    w.app.handle_daemon_event(UiEvent::Connected);
    assert!(w.idle());
}

#[test]
fn capped_terminal_history_navigation_uses_the_returned_page_offsets() {
    use daedalus_proto::HistoryPageBounds;

    let mut w = Workbench::new();
    let mut ws = workspace("Capped history");
    let pane = ws.panes[0].id;
    ws.panes[0].rows = 8;
    w.app.state.set_workspaces(vec![ws]);

    let request = |w: &Workbench, expected| {
        let UiCommand::RequestScrollback {
            pane_id,
            generation,
            offset_from_bottom,
            count,
            ..
        } = w.command()
        else {
            panic!("expected terminal history request");
        };
        assert_eq!((pane_id, offset_from_bottom, count), (pane, expected, 8));
        generation
    };
    let receive = |w: &mut Workbench, generation, offset, older, newer| {
        w.app.handle_daemon_event(UiEvent::ScrollbackLoaded {
            pane_id: pane,
            generation,
            total_scrollback: 50,
            page: Some(HistoryPageBounds {
                offset_from_bottom: offset,
                oldest_offset: 56,
                older_offset: older,
                newer_offset: newer,
            }),
            rows: vec![daedalus_proto::GridRow {
                images: Vec::new(),
                abs_row: (56 - offset) as u64,
                row_index: 0,
                cells: Vec::new(),
                links: Vec::new(),
                wraps: false,
                wrap_column: None,
            }],
        });
    };

    w.app.scroll_pane(pane, 100, Some(8));
    let oldest = request(&w, 100);
    receive(&mut w, oldest, 56, 56, 53);
    assert_eq!(w.app.state.panes[&pane].scroll_offset, 56);
    w.app.handle_ui_action(UiAction::ScrollPageUp);
    assert!(
        w.idle(),
        "the oldest page does not send another offset request"
    );
    w.app.scroll_pane(pane, 1, Some(8));
    assert!(w.idle(), "the oldest page also stops wheel scrolling");

    w.app.scroll_pane(pane, -1, Some(8));
    let line = request(&w, 55);
    receive(&mut w, line, 55, 56, 52);
    w.app.handle_ui_action(UiAction::ScrollPageDown);
    let newer = request(&w, 52);
    receive(&mut w, line, 55, 56, 52);
    assert_eq!(w.app.state.panes[&pane].requested_scroll_offset, 52);
    receive(&mut w, newer, 52, 55, 49);
    assert_eq!(w.app.state.panes[&pane].scroll_offset, 52);

    w.app.handle_ui_action(UiAction::ScrollPageUp);
    let older = request(&w, 55);
    w.app.handle_ui_action(UiAction::ScrollToBottom);
    receive(&mut w, older, 55, 56, 52);
    assert!(w.app.state.panes[&pane].follows_live());
}

#[test]
fn find_reports_a_match_entirely_beyond_the_passive_pane_width() {
    use daedalus_proto::SearchMatch;

    let mut w = Workbench::new();
    let mut ws = workspace("Wide passive pane");
    ws.panes[0].cols = 120;
    let pane_id = ws.panes[0].id;
    w.app.state.set_workspaces(vec![ws]);
    w.app.state.toggle_search(pane_id);
    let metrics = ViewportMetrics {
        size: (960, 640).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    };
    let mut layout = w.app.layout_for(metrics);
    layout
        .panes
        .iter_mut()
        .find(|pane| pane.role == PaneRole::Agent)
        .unwrap()
        .cols = 40;
    let bar = layout.terminal_search_bar(&w.app.state, 1.);
    let mut controls = accessibility::TerminalControls::default();
    for (start_col, expected) in [(90, "Off-screen"), (38, "(1/1)")] {
        let search = w.app.state.search.as_mut().unwrap();
        search.set_query("needle".into());
        search.set_results(
            0,
            vec![SearchMatch {
                continuations: Vec::new(),
                abs_row: 0,
                start_col,
                end_col: start_col + 6,
            }],
        );
        let tree = accessibility::workbench_tree_with_layout(
            &w.app.state,
            960.,
            640.,
            1.,
            &mut controls,
            bar,
            Some(&layout),
        );
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(expected))
        );
    }
}

#[test]
fn advertised_history_find_requests_an_anchored_page_and_ignores_retired_replies() {
    use daedalus_proto::{GridRow, SearchMatch};
    use daedalus_ui::bridge::AnchoredScrollback;

    let mut w = Workbench::new();
    let workspace = workspace("Anchored Find");
    let pane_id = workspace.panes[0].id;
    w.app.state.set_workspaces(vec![workspace]);
    w.app
        .handle_daemon_event(UiEvent::AnchoredScrollbackCapability(true));
    w.app.state.toggle_search(pane_id);
    let search = w.app.state.search.as_mut().unwrap();
    search.set_query("needle".into());
    let generation = search.generation;
    let view = w.app.state.panes.get_mut(&pane_id).unwrap();
    view.viewport_rows.push(GridRow {
        images: Vec::new(),
        abs_row: 9000,
        ..test_grid_row()
    });
    let hit = SearchMatch {
        abs_row: 103,
        start_col: 0,
        end_col: 1,
        continuations: Vec::new(),
    };
    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id,
        generation,
        total_scrollback: 1000,
        matches: vec![hit.clone()],
    });
    let UiCommand::RequestScrollbackAt {
        pane_id: source,
        ticket: stale,
        abs_row: 103,
        history_generation: 0,
        count,
    } = w.command()
    else {
        panic!("history Find must request an anchored page");
    };
    assert_eq!(source, pane_id);
    assert_eq!(count, w.app.state.panes[&pane_id].history_page_rows());
    let page = |offset_from_bottom| AnchoredScrollback {
        history_generation: 0,
        total_scrollback: 1000,
        offset_from_bottom,
        page: None,
        rows: vec![GridRow {
            images: Vec::new(),
            abs_row: 103,
            ..test_grid_row()
        }],
    };

    let search = w.app.state.search.as_mut().unwrap();
    search.set_query("new query".into());
    let generation = search.generation;
    w.app.handle_daemon_event(UiEvent::ScrollbackAt {
        pane_id,
        ticket: stale,
        result: Ok(page(Some(44))),
    });
    assert!(w.app.state.panes[&pane_id].follows_live());

    w.app.handle_daemon_event(UiEvent::SearchResults {
        pane_id,
        generation,
        total_scrollback: 1000,
        matches: vec![hit],
    });
    let UiCommand::RequestScrollbackAt { ticket, .. } = w.command() else {
        panic!("current query must request its own anchor");
    };
    assert_ne!(ticket, stale);
    w.app.handle_daemon_event(UiEvent::ScrollbackAt {
        pane_id,
        ticket,
        result: Ok(page(Some(87))),
    });
    let view = &w.app.state.panes[&pane_id];
    assert_eq!((view.scroll_offset, view.requested_scroll_offset), (87, 87));
    assert_eq!(view.visible_rows()[0].abs_row, 103);
    assert!(w.idle());

    fn test_grid_row() -> GridRow {
        GridRow {
            images: Vec::new(),
            abs_row: 0,
            row_index: 0,
            cells: Vec::new(),
            links: Vec::new(),
            wraps: false,
            wrap_column: None,
        }
    }
}
