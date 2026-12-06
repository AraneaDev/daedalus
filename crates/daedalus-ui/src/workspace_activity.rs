use super::DaedalusApp;
use daedalus_proto::{ActivityCursor, ActivityEntry, ActivityKind, ActivityPage, WorkspaceId};
use daedalus_ui::bridge::UiCommand;
use daedalus_ui::layout::HitTarget;
use daedalus_ui::state::{ConnectionState, SessionAction, WorkspaceActivityRow};
use std::collections::HashMap;
use uuid::Uuid;

mod output;

const RETAINED_ENTRIES: usize = 250;

#[derive(Default)]
struct Replay {
    cursor: Option<ActivityCursor>,
    entries: Vec<ActivityEntry>,
    gap: bool,
}

impl Replay {
    fn accept(&mut self, page: ActivityPage) {
        self.gap = page.gap;
        if self.gap
            || self
                .cursor
                .is_some_and(|cursor| cursor.epoch != page.cursor.epoch)
        {
            self.entries.clear();
        }
        self.cursor = Some(page.cursor);
        self.entries.extend(page.entries);
        self.entries
            .drain(..self.entries.len().saturating_sub(RETAINED_ENTRIES));
    }

    fn message(&self) -> Option<&'static str> {
        if self.gap {
            Some("Earlier activity is no longer available.")
        } else if self.entries.is_empty() {
            Some("This workspace has no recorded activity.")
        } else {
            None
        }
    }
}

struct Read {
    workspace: WorkspaceId,
    session: u64,
    ticket: Uuid,
    seeding: bool,
}

#[derive(Default)]
pub(super) struct WorkspaceActivity {
    replays: HashMap<WorkspaceId, Replay>,
    pending: Option<Read>,
    anchor: Option<output::OutputAnchor>,
}

impl WorkspaceActivity {
    pub(super) fn observe(&mut self, workspace: WorkspaceId, cursor: ActivityCursor) {
        self.replays
            .entry(workspace)
            .or_default()
            .cursor
            .get_or_insert(cursor);
    }
}

impl DaedalusApp {
    pub(super) fn open_workspace_activity(&mut self, workspace: WorkspaceId) {
        if self.state.active_workspace_id != Some(workspace)
            || self.state.connection != ConnectionState::Connected
            || !self.state.daemon_features.workspace_activity
        {
            return;
        }
        self.open_session_choices(vec![SessionAction::WorkspaceActivity {
            workspace,
            row: WorkspaceActivityRow::Refresh { pending: false },
        }]);
        self.refresh_workspace_activity(workspace);
    }

    fn workspace_activity_session(&self, workspace: WorkspaceId) -> Option<u64> {
        let palette = &self.state.action_palette;
        (self.state.active_workspace_id == Some(workspace)
            && palette.open
            && palette.is_workspace_activity())
        .then(|| palette.session())
    }

    pub(super) fn refresh_workspace_activity(&mut self, workspace: WorkspaceId) {
        let Some(session) = self.workspace_activity_session(workspace) else {
            return;
        };
        if self
            .workspace_activity
            .pending
            .as_ref()
            .is_some_and(|read| read.workspace == workspace && read.session == session)
        {
            return;
        }
        let cursor = self
            .workspace_activity
            .replays
            .entry(workspace)
            .or_default()
            .cursor;
        let ticket = Uuid::new_v4();
        if self.state.connection != ConnectionState::Connected
            || !self.send_command(UiCommand::ReadWorkspaceActivity {
                workspace_id: workspace,
                cursor,
                ticket,
            })
        {
            self.render_workspace_activity(
                workspace,
                false,
                Some("Reconnect before refreshing workspace activity."),
            );
            return;
        }
        self.workspace_activity.pending = Some(Read {
            workspace,
            session,
            ticket,
            seeding: cursor.is_none(),
        });
        self.render_workspace_activity(workspace, true, Some("Loading workspace activity…"));
    }

    pub(super) fn receive_workspace_activity(
        &mut self,
        workspace: WorkspaceId,
        ticket: Uuid,
        result: Result<ActivityPage, String>,
    ) {
        let Some(read) = self.workspace_activity.pending.as_ref() else {
            return;
        };
        if read.workspace != workspace || read.ticket != ticket {
            return;
        }
        let session = read.session;
        let seeding = read.seeding;
        self.workspace_activity.pending = None;
        if self.workspace_activity_session(workspace) != Some(session) {
            return;
        }
        match result {
            Ok(page) if page.workspace_id == workspace => {
                let replay = self
                    .workspace_activity
                    .replays
                    .entry(workspace)
                    .or_default();
                if seeding
                    && let Some(baseline) = &mut replay.cursor
                    && baseline.epoch == page.cursor.epoch
                {
                    // A recap reply may have observed an earlier head while this seed was in flight.
                    baseline.seq = baseline.seq.min(page.cursor.seq);
                    self.refresh_workspace_activity(workspace);
                    return;
                }
                replay.accept(page);
                self.render_workspace_activity(workspace, false, None);
            }
            Ok(_) => self.render_workspace_activity(
                workspace,
                false,
                Some("Unexpected workspace activity response. Try again."),
            ),
            Err(error) => self.render_workspace_activity(workspace, false, Some(&error)),
        }
    }

    pub(super) fn interrupt_workspace_activity(&mut self) {
        self.cancel_workspace_activity_anchor();
        if let Some(read) = self.workspace_activity.pending.take()
            && self.workspace_activity_session(read.workspace) == Some(read.session)
        {
            self.render_workspace_activity(
                read.workspace,
                false,
                Some("Connection lost. Refresh workspace activity when reconnected."),
            );
        }
    }

    pub(super) fn activate_workspace_activity_row(
        &mut self,
        workspace: WorkspaceId,
        row: WorkspaceActivityRow,
    ) {
        if self.workspace_activity_session(workspace).is_none() {
            return;
        }
        match row {
            WorkspaceActivityRow::Refresh { pending: false } => {
                self.refresh_workspace_activity(workspace)
            }
            WorkspaceActivityRow::Entry {
                cursor,
                entry,
                has_terminal: true,
            } => {
                let Some(pane) = entry.pane_id() else {
                    return;
                };
                let retained =
                    self.workspace_activity
                        .replays
                        .get(&workspace)
                        .is_some_and(|replay| {
                            replay.cursor.is_some_and(|live| live.epoch == cursor.epoch)
                                && replay.entries.contains(&entry)
                        });
                if !retained
                    || !self
                        .state
                        .panes
                        .get(&pane)
                        .is_some_and(|state| state.summary.workspace_id == workspace)
                {
                    self.render_workspace_activity(
                        workspace,
                        false,
                        Some("This terminal is no longer available."),
                    );
                    return;
                }
                self.cancel_workspace_activity_anchor();
                self.state.action_palette.close();
                self.activate_session(HitTarget::SelectSession(pane));
                if let ActivityKind::AgentOutput {
                    abs_row,
                    history_generation,
                    ..
                } = entry.kind
                {
                    self.open_recorded_output(workspace, pane, history_generation, abs_row);
                }
            }
            _ => {}
        }
    }

    fn render_workspace_activity(
        &mut self,
        workspace: WorkspaceId,
        pending: bool,
        message: Option<&str>,
    ) {
        let palette = &mut self.state.action_palette;
        let previous = palette
            .session_actions
            .as_ref()
            .and_then(|rows| rows.get(palette.selected_index))
            .and_then(SessionAction::activity_cursor);
        let replay = self.workspace_activity.replays.get(&workspace);
        let action = |row| SessionAction::WorkspaceActivity { workspace, row };
        let mut rows = vec![action(WorkspaceActivityRow::Refresh { pending })];
        if let Some(message) = message.or_else(|| replay.and_then(Replay::message)) {
            rows.push(action(WorkspaceActivityRow::Notice(message.into())));
        }
        if let Some(replay) = replay
            && let Some(cursor) = replay.cursor
        {
            rows.extend(replay.entries.iter().rev().map(|entry| {
                let cursor = ActivityCursor {
                    seq: entry.seq,
                    ..cursor
                };
                let has_terminal = entry
                    .pane_id()
                    .and_then(|id| self.state.panes.get(&id))
                    .is_some_and(|pane| pane.summary.workspace_id == workspace);
                action(WorkspaceActivityRow::Entry {
                    cursor,
                    entry: entry.clone(),
                    has_terminal,
                })
            }));
        }
        palette.selected_index = previous
            .and_then(|key| {
                rows.iter()
                    .position(|row| row.activity_cursor() == Some(key))
            })
            .unwrap_or(0);
        palette.session_actions = Some(rows);
        self.request_redraw();
    }
}
