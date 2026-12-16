use super::*;
use daedalus_ui::layout::{Rect, overlays, sidebar_workspace_close_rect};
use daedalus_ui::sidebar_content::SidebarRow;

fn metrics() -> ViewportMetrics {
    ViewportMetrics {
        size: (1200, 500).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    }
}

fn click(app: &mut DaedalusApp, at: Rect) {
    app.move_pointer(at.x + at.width / 2., at.y + at.height / 2., Some(metrics()));
    app.click_at(metrics());
    app.handle_left_mouse_up();
}

#[test]
fn workspace_sidebar_disclosures_share_bounds_and_profile_defaults() {
    use accesskit::Role;
    use daedalus_ui::settings::Control;
    use daedalus_ui::sidebar_content::SidebarPanel;

    let mut w = Workbench::new();
    let workspace = workspace("Orbit panels");
    let folder = format!("Folder · {}", workspace.root_dir.display());
    w.app.state.set_workspaces(vec![workspace]);
    w.app.state.sidebar.override_panel = Some(true);
    let layout = w.app.layout_for(metrics());
    let list = layout.sidebar_content.as_ref().unwrap();
    let details = list.rows[list.visible.clone()]
        .iter()
        .zip(&list.rects)
        .find_map(|(row, rect)| {
            matches!(row, SidebarRow::Disclosure(SidebarPanel::Details, false)).then_some(*rect)
        })
        .unwrap();
    click(&mut w.app, details);
    let layout = w.app.layout_for(metrics());
    assert!(layout.sidebar_content.as_ref().unwrap().rows.iter().any(|row|
        matches!(row, SidebarRow::PanelLine(SidebarPanel::Details, line, _) if line == &folder)));
    let tree = accessibility::workbench_tree_with_layout(
        &w.app.state,
        1200.,
        500.,
        1.,
        &mut accessibility::TerminalControls::default(),
        None,
        Some(&layout),
    );
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Button
                && node.label() == Some("Workspace details")
                && node.is_expanded() == Some(true))
    );
    assert!(
        !w.app
            .preferences
            .sidebar_panel_default(SidebarPanel::Details)
    );
    w.app.open_workspace_settings();
    let action = w.app.state.settings.activate(Control::PreferencesPage);
    w.app.handle_settings_action(action);
    let action = w
        .app
        .state
        .settings
        .activate(Control::PreferenceSidebarPanel(SidebarPanel::RecentActions));
    w.app.handle_settings_action(action);
    assert!(w.app.state.sidebar.panels[SidebarPanel::RecentActions.index()]);
    assert!(
        w.app
            .preferences
            .sidebar_panel_default(SidebarPanel::RecentActions)
    );
}

#[test]
fn sidebar_paging_and_card_controls_target_the_visible_workspace() {
    let mut workbench = Workbench::new();
    let app = &mut workbench.app;
    app.state.set_workspaces(
        (0..9)
            .map(|index| workspace(&format!("Workspace {index}")))
            .collect(),
    );
    app.state.sidebar.override_panel = Some(true);
    let before = app.layout_for(metrics()).sidebar_content.unwrap();
    let (up, down) = before.arrows.unwrap();
    click(app, down);
    assert!(app.state.sidebar.scroll > before.scroll_offset);
    click(app, up);
    assert_eq!(app.state.sidebar.scroll, before.scroll_offset);
    let layout = app.layout_for(metrics()).sidebar_content.unwrap();
    let (index, card) = layout.rows[layout.visible.clone()]
        .iter()
        .zip(&layout.rects)
        .filter_map(|(row, rect)| match row {
            SidebarRow::Workspace(index) => Some((*index, *rect)),
            _ => None,
        })
        .nth(1)
        .unwrap();
    let target = app.state.workspaces[index].id;
    click(app, card);
    assert_eq!(app.state.active_workspace_id, Some(target));
    click(app, sidebar_workspace_close_rect(card, 1.));
    assert_eq!(app.state.close_modal.workspace_id, Some(target));
    app.state.close_modal.close();
    click(app, layout.new_worktree);
    assert!(app.state.worktree_modal.open);
}

#[test]
fn pointer_routes_search_and_preview_controls_to_the_active_pane() {
    let mut workbench = Workbench::new();
    let ws = workspace("Search and preview");
    workbench.app.state.set_workspaces(vec![ws]);
    workbench.app.state.sidebar.override_panel = Some(true);
    workbench.app.handle_ui_action(UiAction::ToggleSearch);
    let app = &mut workbench.app;
    let layout = app.layout_for(metrics());
    let pane = layout.pane(PaneRole::Agent).unwrap();
    let [_, _, match_case] = overlays::search_controls(overlays::search_bar_rect(pane, 1.));
    click(app, match_case);
    assert!(app.state.search.as_ref().unwrap().case_sensitive);
    app.state.close_search();

    app.state.image_preview.current = Some(daedalus_ui::state::WorkspaceImageTab {
        id: uuid::Uuid::new_v4(),
        workspace: app.state.active_workspace_id.unwrap(),
        path: "image.png".into(),
        image: daedalus_proto::rpc::ImagePreview {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        },
        selected: true,
    });
    let preview = app.layout_for(metrics()).preview_panel(&app.state).unwrap();
    click(app, preview);
    assert!(app.state.image_preview_selected());
    let close = app.layout_for(metrics()).preview_tab.unwrap().close;
    click(app, close);
    assert!(app.state.image_preview.current.is_none());

    let agent_header = app
        .layout_for(metrics())
        .pane(PaneRole::Agent)
        .unwrap()
        .action_pill
        .unwrap();
    click(app, agent_header);
    assert!(app.state.picker.open);
    app.state.picker.close();

    let new_workspace = app
        .layout_for(metrics())
        .sidebar_content
        .unwrap()
        .new_workspace;
    click(app, new_workspace);
    assert!(app.state.workspace_form.open);
}

#[test]
fn pointer_opens_workspace_settings_from_the_toolbar() {
    use daedalus_ui::layout::WorkspaceControl;

    let mut workbench = Workbench::new();
    let app = &mut workbench.app;
    app.state
        .set_workspaces(vec![workspace("Toolbar controls")]);
    app.state.sidebar.override_panel = Some(true);

    let layout = app.layout_for(metrics());
    let toolbar = layout.workspace_toolbar(1.).unwrap();
    click(app, toolbar.rect(WorkspaceControl::Settings));
    assert!(app.state.settings.open);
}

#[test]
fn pointer_switches_layout_and_focus_and_releases_resized_divider() {
    let mut workbench = Workbench::new();
    let app = &mut workbench.app;
    app.state.set_workspaces(vec![workspace("Split controls")]);

    let layout = app.layout_for(metrics());
    assert!(app.state.zoomed());
    click(
        app,
        layout
            .workspace_toolbar(1.)
            .unwrap()
            .rect(daedalus_ui::layout::WorkspaceControl::TerminalLayout),
    );
    assert!(!app.state.zoomed());

    let layout = app.layout_for(metrics());
    assert!(!layout.stacked);
    let agent = layout.pane(PaneRole::Agent).unwrap().outer;
    let service = layout.pane(PaneRole::Service).unwrap();
    let divider_x = (agent.right() + service.outer.x) / 2.;
    let divider_y = agent.y + agent.height / 2.;
    let split = app.pointer.splits.portable(true).splits["column"];
    app.move_pointer(divider_x, divider_y, Some(metrics()));
    app.click_at(metrics());
    assert!(app.pointer.dragging_divider());
    app.move_pointer(divider_x + 80., divider_y, Some(metrics()));
    app.handle_left_mouse_up();
    assert!(!app.pointer.dragging_divider());
    let resized = app.pointer.splits.portable(true).splits["column"];
    assert!(resized > split);
    app.move_pointer(divider_x, divider_y, Some(metrics()));
    assert_eq!(app.pointer.splits.portable(true).splits["column"], resized);

    let header = app
        .layout_for(metrics())
        .pane(PaneRole::Service)
        .unwrap()
        .header;
    click(app, header);
    assert_eq!(app.state.focused_role, PaneRole::Service);
}

#[test]
fn split_divider_focus_survives_stacking_and_cancels_the_old_drag() {
    use daedalus_ui::layout::Divider;

    let mut workbench = Workbench::new();
    let app = &mut workbench.app;
    app.state
        .set_workspaces(vec![workspace("Resize split controls")]);
    app.state.set_zoomed(false);
    let wide = app.layout_for(metrics());
    let column = wide
        .dividers(1.)
        .into_iter()
        .find(|handle| handle.divider == Divider::Column)
        .unwrap();
    let y = column.bounds.y + column.bounds.height / 2.;
    let initial = app.pointer.splits.fraction(Divider::Column);
    app.move_pointer(column.center, y, Some(metrics()));
    app.click_at(metrics());
    app.move_pointer(column.center + 80., y, Some(metrics()));
    assert!(app.pointer.dragging_divider());
    assert!(app.pointer.splits.fraction(Divider::Column) > initial);

    let stacked = app.layout_for(ViewportMetrics {
        size: (320, 550).into(),
        ..metrics()
    });
    assert!(stacked.stacked);
    app.reconcile_dividers(&stacked);
    assert_eq!(app.state.focused_divider(), Some(Divider::UpperRow));
    assert_eq!(app.pointer.splits.fraction(Divider::Column), initial);
    assert!(!app.pointer.dragging_divider());
    app.focus_divider(Some(Divider::LowerRow));
    app.reconcile_dividers(&wide);
    assert_eq!(app.state.focused_divider(), Some(Divider::RightRow));
}

#[test]
fn shared_layout_and_workspace_changes_retire_an_old_divider_drag() {
    use daedalus_proto::ResponsePayload;
    use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};
    use daedalus_ui::layout::Divider;

    let mut workbench = Workbench::new();
    let app = &mut workbench.app;
    let first = workspace("Dragged workspace");
    let second = workspace("Other workspace");
    app.state
        .set_workspaces(vec![first.clone(), second.clone()]);
    app.state.daemon_features.workbench = true;
    app.state.set_zoomed(false);
    let begin = |app: &mut DaedalusApp| {
        let layout = app.layout_for(metrics());
        let handle = layout.dividers(1.)[0];
        let y = handle.bounds.y + handle.bounds.height / 2.;
        app.move_pointer(handle.center, y, Some(metrics()));
        app.click_at(metrics());
        app.move_pointer(handle.center + 80., y, Some(metrics()));
        assert!(app.pointer.dragging_divider());
    };
    begin(app);
    let mut document = WorkspaceDocument::new(first.name.clone());
    document.layout.split_view = true;
    document.layout.splits.insert("column".into(), 330);
    app.handle_daemon_event(UiEvent::Workbench {
        workspace_id: first.id,
        operation: WorkbenchOperation::Read,
        response: Box::new(Ok(ResponsePayload::Workbench(WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        }))),
    });
    assert!(!app.pointer.dragging_divider());
    assert_eq!(app.pointer.splits.fraction(Divider::Column), 0.33);
    begin(app);
    app.handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(vec![second.clone()]));
    assert_eq!(app.state.active_workspace_id, Some(second.id));
    app.handle_left_mouse_up();
    assert!(!app.pointer.dragging_divider());
    assert!(!app.workbench_sync.layout_saves.contains_key(&second.id));
}

#[test]
fn pointer_drag_selects_cells_from_a_visible_terminal_row() {
    use daedalus_proto::{Cell, GridRow};
    use daedalus_ui::selection::{CellPos, Selection};

    let mut workbench = Workbench::new();
    let ws = workspace("Select cells");
    let agent = ws.panes[0].id;
    let app = &mut workbench.app;
    app.state.set_workspaces(vec![ws]);
    app.state.panes.get_mut(&agent).unwrap().viewport_rows = vec![GridRow {
        images: Vec::new(),
        row_index: 0,
        abs_row: 42,
        wraps: false,
        wrap_column: None,
        links: vec![],
        cells: "selected"
            .chars()
            .map(|c| Cell {
                text: c.to_string(),
                ..Default::default()
            })
            .collect(),
    }];
    let pane = app
        .layout_for(metrics())
        .pane(PaneRole::Agent)
        .unwrap()
        .viewport;
    app.move_pointer(pane.x + 9., pane.y + 2., Some(metrics()));
    app.click_at(metrics());
    app.move_pointer(pane.x + 41., pane.y + 2., Some(metrics()));
    app.handle_left_mouse_up();
    assert_eq!(
        app.state.panes[&agent].selection,
        Some(Selection::new(CellPos::new(1, 42), CellPos::new(5, 42)))
    );
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "run under the isolated Xvfb display in the quality gate"]
fn terminal_copy_and_paste_use_the_real_clipboard_and_focused_pane() {
    use daedalus_proto::{Cell, GridRow};
    use daedalus_ui::input::{SearchMove, translate_overlay_key};
    use daedalus_ui::selection::{CellPos, Selection};
    use daedalus_ui::state::ActiveOverlay;

    let mut workbench = Workbench::new();
    let mut ws = workspace("Clipboard");
    ws.panes.truncate(1);
    let agent = ws.panes[0].id;
    workbench.app.state.set_workspaces(vec![ws]);
    workbench.app.handle_ui_action(UiAction::CopySelection);
    assert!(workbench.app.state.toast.current.is_none());

    let pane = workbench.app.state.panes.get_mut(&agent).unwrap();
    pane.viewport_rows = vec![GridRow {
        images: Vec::new(),
        row_index: 0,
        abs_row: 0,
        wraps: false,
        wrap_column: None,
        links: vec![],
        cells: "hello"
            .chars()
            .map(|c| Cell {
                text: c.to_string(),
                ..Default::default()
            })
            .collect(),
    }];
    pane.selection = Some(Selection::new(CellPos::new(0, 0), CellPos::new(4, 0)));
    workbench.app.handle_ui_action(UiAction::CopySelection);
    assert_eq!(workbench.app.clipboard_text().as_deref(), Some("hello"));
    workbench.app.handle_ui_action(UiAction::PasteClipboard);
    assert!(
        matches!(workbench.command(), UiCommand::Paste { pane_id, data }
        if pane_id == agent && data == b"hello")
    );
    assert!(workbench.app.state.panes[&agent].selection.is_none());

    workbench.app.handle_ui_action(UiAction::ToggleSearch);
    let search = workbench.app.state.search.as_mut().unwrap();
    search.set_query("first 界 👨‍👩‍👦".into());
    search.move_cursor(SearchMove::Left, true);
    let find_key = |key| {
        translate_overlay_key(
            &Key::Character(key),
            None,
            ModifiersState::CONTROL,
            Some(ActiveOverlay::Search),
            false,
        )
    };
    workbench.app.handle_ui_action(find_key("c".into()));
    assert_eq!(workbench.app.clipboard_text().as_deref(), Some("👨‍👩‍👦"));
    assert_eq!(
        workbench.app.state.search.as_ref().unwrap().query,
        "first 界 👨‍👩‍👦"
    );
    assert!(workbench.idle());
    workbench.app.handle_ui_action(find_key("x".into()));
    assert_eq!(workbench.app.clipboard_text().as_deref(), Some("👨‍👩‍👦"));
    assert_eq!(
        workbench.app.state.search.as_ref().unwrap().query,
        "first 界 "
    );
    assert!(matches!(
        workbench.command(),
        UiCommand::SearchPane { pane_id, query, .. } if pane_id == agent && query == "first 界 "
    ));
    workbench.app.handle_ui_action(UiAction::SearchCancel);

    workbench
        .app
        .handle_daemon_event(UiEvent::PaneClosed { pane_id: agent });
    workbench.app.handle_ui_action(UiAction::PasteClipboard);
    assert!(workbench.idle());
}

#[test]
fn standard_theme_switch_is_available_without_workspace_and_persists_from_toolbar() {
    use daedalus_ui::{
        layout::WorkspaceControl,
        theme::{ThemeName, ThemePreference},
    };

    let mut workbench = Workbench::new();
    let app = &mut workbench.app;
    assert!(app.state.active_workspace().is_none());
    app.handle_ui_action(UiAction::ToggleCommandPalette);
    app.handle_ui_action(UiAction::CommandPaletteSetQuery(
        "switch to light theme".into(),
    ));
    assert_eq!(app.state.palette_len(), 1);
    app.handle_ui_action(UiAction::ActionPaletteConfirm);
    assert_eq!(app.ui_config.theme, ThemeName::DaedalusLight);
    assert_eq!(
        app.preferences.theme(),
        Some(ThemePreference::Preset(ThemeName::DaedalusLight))
    );

    app.set_theme_preference(ThemePreference::Preset(ThemeName::CatppuccinMocha));
    assert_eq!(app.ui_config.theme, ThemeName::CatppuccinMocha);
    app.state.set_workspaces(vec![workspace("Toolbar theme")]);
    let toolbar = app.layout_for(metrics()).workspace_toolbar(1.).unwrap();
    let control = WorkspaceControl::Theme;
    assert_eq!(control.label(&app.state), "Switch to light theme");
    click(app, toolbar.rect(control));
    assert_eq!(app.ui_config.theme, ThemeName::DaedalusLight);
    assert_eq!(control.label(&app.state), "Switch to dark theme");
    click(app, toolbar.rect(control));
    assert_eq!(app.ui_config.theme, ThemeName::DaedalusDark);
    assert_eq!(
        app.preferences.theme(),
        Some(ThemePreference::Preset(ThemeName::DaedalusDark))
    );
}
