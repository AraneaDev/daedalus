use super::*;

fn layout_client(split_view: bool) -> (WorkspaceId, Workbench, WorkbenchState) {
    let ws = workspace("Layout");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.app.state.settings.open = false;
    let mut initial = workbench_snapshot(1);
    initial.document.layout = daedalus_ui::layout::PaneSplits::default().portable(split_view);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(initial.clone())),
    );
    w.commands.try_iter().for_each(drop);
    (id, w, initial)
}

#[test]
fn first_split_waits_for_the_revision_zero_snapshot_and_survives_reconnect() {
    let ws = workspace("Fresh layout");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    assert!(!w.app.state.zoomed());
    assert!(w.commands.try_iter().any(|command| matches!(command,
        UiCommand::Workbench { request, .. }
            if matches!(*request, ClientMessage::GetWorkbench { workspace_id } if workspace_id == id)
    )));

    let mut initial = workbench_snapshot(0);
    initial.document.pane_widgets = snapshot_with_runner_label(0, "Project default")
        .document
        .pane_widgets;
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(initial.clone())),
    );
    let (operation, revision, saved) = next_layout_save(&w, id);
    assert_eq!(revision, 0);
    assert!(saved.document.layout.split_view);
    assert_eq!(saved.document.pane_widgets, initial.document.pane_widgets);
    assert_eq!(saved.document.assignments, initial.document.assignments);
    daemon_workbench_reply(
        &mut w,
        id,
        operation,
        Ok(ResponsePayload::Workbench(saved.clone())),
    );
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.state.set_zoomed(true);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(saved)),
    );
    assert!(!w.app.state.zoomed());
    assert!(!w.app.workbench_sync.layout_saves.contains_key(&id));
}

#[test]
fn first_layout_rebases_after_a_retried_legacy_widget_seed() {
    let ws = workspace("Legacy layout");
    let id = ws.id;
    let mut w = modern_client(ws);
    w.commands.try_iter().for_each(drop);
    let mut legacy = WorkspaceWidgets::default();
    legacy.runner.label = Some("Legacy runner".into());
    workspace_widgets::save(&w.app.widget_directory, id, &legacy).unwrap();
    let initial = workbench_snapshot(0);
    let mut migrated = None;
    for attempt in 0..2 {
        daemon_workbench_reply(
            &mut w,
            id,
            WorkbenchOperation::Read,
            Ok(ResponsePayload::Workbench(initial.clone())),
        );
        let UiCommand::Workbench {
            operation: WorkbenchOperation::Migration,
            request,
            ..
        } = w.command()
        else {
            panic!("expected a widget seed")
        };
        let ClientMessage::SeedLegacyWorkbench { document, .. } = *request else {
            panic!("expected a seed document");
        };
        assert!(!document.layout.split_view);
        assert_eq!(document.pane_widgets, Some(legacy.clone()));
        assert!(w.idle());
        if attempt == 0 {
            w.app.handle_ui_action(UiAction::ToggleZoom);
            assert!(w.idle());
            daemon_workbench_reply(
                &mut w,
                id,
                WorkbenchOperation::Migration,
                Err("Transient write failure".into()),
            );
        }
        migrated = Some(WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        });
    }
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Migration,
        Ok(ResponsePayload::Workbench(migrated.unwrap())),
    );
    let (_, revision, saved) = next_layout_save(&w, id);
    assert_eq!(revision, 1);
    assert!(saved.document.layout.split_view);
    assert_eq!(saved.document.pane_widgets, Some(legacy));
}

#[test]
fn a_split_toggle_while_switching_keeps_the_destination_dividers() {
    let first = workspace("First layout");
    let second = workspace("Second layout");
    let id = second.id;
    let mut w = modern_client(first.clone());
    w.commands.try_iter().for_each(drop);
    w.app.state.set_workspaces(vec![first.clone(), second]);
    let mut source = workbench_snapshot(1);
    source.document.layout.split_view = true;
    source.document.layout.splits.insert("column".into(), 680);
    daemon_workbench_reply(
        &mut w,
        first.id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(source)),
    );
    assert!(!w.app.state.zoomed());

    w.app.activate_workspace(id);
    assert!(w.app.state.zoomed());
    w.app.handle_ui_action(UiAction::ToggleZoom);
    w.commands.try_iter().for_each(drop);
    let mut destination = workbench_snapshot(3);
    destination
        .document
        .layout
        .splits
        .insert("column".into(), 450);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(destination)),
    );
    let (_, revision, saved) = next_layout_save(&w, id);
    assert_eq!(revision, 3);
    assert!(saved.document.layout.split_view);
    assert_eq!(saved.document.layout.splits["column"], 450);
}

#[test]
fn reversing_a_layout_before_acknowledgment_preserves_the_latest_choice() {
    let (id, mut w, original) = layout_client(false);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    let (first, revision, split) = next_layout_save(&w, id);
    assert_eq!(revision, 1);
    assert!(split.document.layout.split_view);

    w.app.handle_ui_action(UiAction::ToggleZoom);
    assert!(w.app.state.zoomed());
    assert!(w.idle(), "only one layout save should be in flight");
    daemon_workbench_reply(&mut w, id, first, Ok(ResponsePayload::Workbench(split)));

    assert!(
        w.app.state.zoomed(),
        "the first reply undid the latest choice"
    );
    let (second, revision, focused) = next_layout_save(&w, id);
    assert_eq!(revision, 2);
    assert_eq!(focused.document.layout, original.document.layout);
    daemon_workbench_reply(&mut w, id, second, Ok(ResponsePayload::Workbench(focused)));
    assert!(w.app.state.zoomed());
    assert!(w.commands.try_iter().all(|command| {
        !matches!(command, UiCommand::Workbench { request, .. } if matches!(*request, ClientMessage::UpdateWorkbench { .. }))
    }));
}

#[test]
fn layout_conflict_preserves_remote_change_to_acknowledged_divider() {
    use daedalus_ui::layout::Divider;

    let (id, mut w, _) = layout_client(true);
    w.app.pointer.splits.move_divider(Divider::Column, 0.64);
    w.app.save_workbench_layout();
    let (first, _, confirmed) = next_layout_save(&w, id);

    w.app.pointer.splits.move_divider(Divider::RightRow, 0.61);
    w.app.save_workbench_layout();
    assert!(w.idle());

    daemon_workbench_reply(
        &mut w,
        id,
        first,
        Ok(ResponsePayload::Workbench(confirmed.clone())),
    );
    let (second, revision, pending) = next_layout_save(&w, id);
    assert_eq!(revision, 2);
    assert_eq!(pending.document.layout.splits["right_row"], 610);

    let mut remote = confirmed;
    remote.revision = 3;
    remote.document.layout.splits.insert("column".into(), 680);
    daemon_workbench_reply(
        &mut w,
        id,
        second,
        Ok(ResponsePayload::WorkbenchConflict(remote)),
    );
    let (_, revision, rebased) = next_layout_save(&w, id);
    assert_eq!(revision, 3);
    assert_eq!(rebased.document.layout.splits["column"], 680);
    assert_eq!(rebased.document.layout.splits["right_row"], 610);
}

#[test]
fn late_layout_ack_retires_intent_against_the_newer_watched_layout() {
    use daedalus_ui::layout::Divider;

    let (id, mut w, _) = layout_client(true);
    w.app.pointer.splits.move_divider(Divider::Column, 0.64);
    w.app.save_workbench_layout();
    let (first, _, confirmed) = next_layout_save(&w, id);
    w.app.pointer.splits.move_divider(Divider::RightRow, 0.61);
    w.app.save_workbench_layout();
    assert!(w.idle());

    let mut remote = confirmed.clone();
    remote.revision = 3;
    remote.document.layout.splits.insert("column".into(), 680);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(remote)),
    );
    daemon_workbench_reply(&mut w, id, first, Ok(ResponsePayload::Workbench(confirmed)));

    let (_, revision, rebased) = next_layout_save(&w, id);
    assert_eq!(revision, 3);
    assert_eq!(rebased.document.layout.splits["column"], 680);
    assert_eq!(rebased.document.layout.splits["right_row"], 610);
    assert_eq!(w.app.pointer.splits.portable(true), rebased.document.layout);
}

#[test]
fn layout_conflict_rebases_the_latest_divider_without_overwriting_widget_changes() {
    use daedalus_ui::layout::Divider;

    let (id, mut w, _) = layout_client(true);
    w.app.pointer.splits.move_divider(Divider::Column, 0.64);
    w.app.save_workbench_layout();
    let (first, revision, first_ack) = next_layout_save(&w, id);
    assert_eq!(revision, 1);
    assert_eq!(first_ack.document.layout.splits["column"], 640);

    w.app.pointer.splits.move_divider(Divider::Column, 0.71);
    w.app.save_workbench_layout();
    assert!(w.idle());

    let mut other_client = snapshot_with_runner_label(3, "Updated runner");
    other_client
        .document
        .layout
        .splits
        .insert("future_split".into(), 475);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(other_client.clone())),
    );
    let outdated_conflict = snapshot_with_runner_label(2, "Earlier runner");
    daemon_workbench_reply(
        &mut w,
        id,
        first.clone(),
        Ok(ResponsePayload::WorkbenchConflict(outdated_conflict)),
    );

    let (second, revision, rebased) = next_layout_save(&w, id);
    assert_ne!(first, second);
    assert_eq!(revision, 3);
    assert_eq!(
        rebased.document.pane_widgets,
        other_client.document.pane_widgets
    );
    assert_eq!(rebased.document.layout.splits["column"], 710);
    assert_eq!(rebased.document.layout.splits["future_split"], 475);
    assert!(!w.app.state.zoomed());

    let mut stale_ack = first_ack;
    stale_ack.revision = 99;
    daemon_workbench_reply(&mut w, id, first, Ok(ResponsePayload::Workbench(stale_ack)));
    assert!(
        w.idle(),
        "the stale first token must not retire the second save"
    );
    assert_eq!(w.app.state.workbench.as_ref().unwrap().1.revision, 3);

    daemon_workbench_reply(&mut w, id, second, Ok(ResponsePayload::Workbench(rebased)));
    assert_eq!(w.app.state.workbench.as_ref().unwrap().1.revision, 4);
}

#[test]
fn reconnect_reuses_a_layout_mutation_id_only_for_the_same_reconciled_payload() {
    let (id, mut w, initial) = layout_client(false);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    let (first, original_revision, original) = next_layout_save(&w, id);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_daemon_event(UiEvent::Connected);
    w.commands.try_iter().for_each(drop);
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(initial)),
    );
    let (retry, revision, reconciled) = next_layout_save(&w, id);
    assert_eq!(retry, first);
    assert_eq!(revision, original_revision);
    assert_eq!(reconciled.document, original.document);
}

#[test]
fn reconnect_reloads_a_layout_base_and_workspace_removal_discards_the_pending_save() {
    let (id, mut w, initial) = layout_client(false);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    let (before_disconnect, _, old_ack) = next_layout_save(&w, id);
    w.app.handle_daemon_event(UiEvent::Disconnected);
    w.app.handle_ui_action(UiAction::ToggleZoom);
    assert!(w.app.state.zoomed());
    daemon_workbench_reply(
        &mut w,
        id,
        before_disconnect,
        Ok(ResponsePayload::Workbench(old_ack)),
    );
    assert!(w.app.state.zoomed());
    assert!(w.idle());

    w.app.handle_daemon_event(UiEvent::Connected);
    w.app.poll_workbench();
    assert!(w.commands.try_iter().any(|command| matches!(
        command, UiCommand::Workbench { request, .. } if matches!(*request, ClientMessage::WatchWorkbench { workspace_id } if workspace_id == id)
    )));
    let mut fresh = initial;
    fresh.revision = 6;
    fresh.document.layout.split_view = true;
    daemon_workbench_reply(
        &mut w,
        id,
        WorkbenchOperation::Read,
        Ok(ResponsePayload::Workbench(fresh)),
    );
    assert!(w.app.state.zoomed());
    let (after_reconnect, revision, ack) = next_layout_save(&w, id);
    assert_eq!(revision, 6);
    assert!(!ack.document.layout.split_view);

    w.app
        .handle_daemon_event(UiEvent::WorkspaceMembershipLoaded(Vec::new()));
    w.commands.try_iter().for_each(drop);
    assert!(!w.app.workbench_sync.layout_saves.contains_key(&id));
    daemon_workbench_reply(
        &mut w,
        id,
        after_reconnect,
        Ok(ResponsePayload::Workbench(ack)),
    );
    assert!(w.idle());
}
