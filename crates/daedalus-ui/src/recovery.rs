use super::DaedalusApp;
use RecoveryChoice::*;
use daedalus_proto::{
    WorkspaceId,
    actions_v2::{ActionRequest, RecoveryEntry, RecoveryState},
};
use daedalus_ui::{
    bridge::UiCommand,
    state::{ConnectionState, RecoveryChoice, SessionAction},
};

fn row(choice: RecoveryChoice, label: impl Into<String>) -> SessionAction {
    SessionAction::Recovery {
        choice,
        label: label.into(),
    }
}

fn lines(rows: &mut Vec<SessionAction>, text: &str) {
    super::session_actions::notice_lines(rows, text, |part| row(Notice, part));
}

fn terminal_label(entry: &RecoveryEntry) -> String {
    let role = entry.role.label();
    let mut label = format!("{role} #{}", entry.pane_id.short());
    let name = entry.name.trim();
    if !name.is_empty() && !name.eq_ignore_ascii_case(role) {
        label.push_str(" · ");
        label.push_str(name);
    }
    label
}

// Indices refer to the recovery palette's immutable preview, never the live task list.
fn group_entries(state: &RecoveryState, index: usize) -> Vec<&RecoveryEntry> {
    let Some(tab) = state.tasks.as_ref().and_then(|tasks| tasks.tabs.get(index)) else {
        return Vec::new();
    };
    tab.panes
        .iter()
        .filter_map(|id| state.entries.iter().find(|e| e.pane_id == *id))
        .collect()
}

fn overview(state: &RecoveryState) -> Vec<SessionAction> {
    let mut rows = vec![row(Refresh, "Refresh recovery")];
    if state.entries.is_empty() {
        rows.push(row(Notice, "No saved terminals"));
    }
    if let Some(tasks) = &state.tasks {
        for (index, tab) in tasks.tabs.iter().enumerate() {
            if !group_entries(state, index).is_empty() {
                rows.push(row(
                    PreviewGroup(index),
                    format!("Review task · {}", tab.name),
                ));
            }
        }
    }
    for entry in &state.entries {
        rows.push(row(Inspect(entry.pane_id), terminal_label(entry)));
    }
    if let Some(reopened) = &state.reopened {
        for (index, id) in reopened.keys().enumerate() {
            rows.push(row(
                Previous(index),
                format!(
                    "Previous output · #{}",
                    id.chars().take(8).collect::<String>()
                ),
            ));
        }
    }
    rows.push(if state.history_enabled {
        row(Record(false), "History on · Turn off and erase")
    } else {
        row(Record(true), "History off · Enable recording")
    });
    rows.push(row(Clear, "Clear saved history…"));
    rows
}

fn inspect(entry: &RecoveryEntry) -> Vec<SessionAction> {
    let id = entry.pane_id;
    let mut rows = vec![row(Back, "Back to recovery")];
    lines(&mut rows, &terminal_label(entry));
    lines(&mut rows, &entry.cwd);
    if entry.available {
        rows.push(row(Fresh(id), "Open fresh shell"));
        if let Some(session) = &entry.resume {
            lines(&mut rows, session);
            rows.push(row(Resume(id), "Resume this agent session"));
        }
    } else {
        rows.push(row(Notice, "Directory unavailable"));
        rows.push(row(Refresh, "Refresh after restoring directory"));
    }
    rows.push(if entry.history.is_empty() {
        row(Notice, "No saved history")
    } else {
        row(History(id), "View history · Read-only")
    });
    rows.push(row(Discard(id), "Discard saved terminal…"));
    rows
}

impl DaedalusApp {
    pub(super) fn open_recovery(&mut self) {
        if let Some(workspace_id) = self.state.active_workspace_id
            && self.state.daemon_features.recovery
            && self.state.connection == ConnectionState::Connected
        {
            self.request_recovery(ActionRequest::RecoveryList { workspace_id });
        }
    }

    fn request_recovery(&mut self, request: ActionRequest) {
        self.open_session_choices(vec![row(Notice, "Updating recovery…")]);
        if !self.send_command(UiCommand::Recovery {
            request: Box::new(request),
            session: self.state.action_palette.session(),
            navigation: self.state.terminal_navigation(),
        }) {
            self.state.action_palette.close();
            self.show_toast("Reconnect to use Recovery.", true);
        }
    }

    pub(super) fn receive_recovery(
        &mut self,
        workspace_id: WorkspaceId,
        session: u64,
        result: Result<RecoveryState, String>,
        notice: Option<String>,
    ) {
        let palette = &mut self.state.action_palette;
        if !palette.is_recovery()
            || palette.session() != session
            || palette.context.0 != Some(workspace_id)
            || self.state.active_workspace_id != Some(workspace_id)
        {
            return;
        }
        let mut rows = Vec::new();
        if let Some(message) = notice {
            lines(&mut rows, &message);
        }
        match result {
            Ok(state) => {
                rows.extend(overview(&state));
                palette.recovery = Some(state);
            }
            Err(message) => {
                rows.push(row(Refresh, "Retry recovery"));
                lines(&mut rows, &message);
            }
        }
        palette.session_actions = Some(rows);
        self.request_redraw();
    }

    pub(super) fn activate_recovery(&mut self, choice: RecoveryChoice) {
        let palette = &mut self.state.action_palette;
        let Some(workspace_id) = palette.context.0 else {
            return;
        };
        if self.state.active_workspace_id != Some(workspace_id)
            || !self.state.daemon_features.recovery
            || self.state.connection != ConnectionState::Connected
        {
            palette.close();
            return;
        }
        // A delayed click must still match the selected row of this preview.
        if !matches!(
            palette.session_actions.as_ref().and_then(|rows| rows.get(palette.selected_index)),
            Some(SessionAction::Recovery { choice: offered, .. }) if *offered == choice
        ) {
            return;
        }
        if choice == Refresh {
            return self.open_recovery();
        }
        let Some(state) = palette.recovery.as_ref() else {
            return;
        };
        let entry = |id| state.entries.iter().find(|e| e.pane_id == id);
        let rows = match choice {
            Back => overview(state),
            PreviewGroup(index) | ConfirmGroup { index, .. } => {
                let entries = group_entries(state, index);
                let Some(first) = entries.first() else { return };
                if matches!(choice, ConfirmGroup { .. }) {
                    let role = first.role;
                    let selected = entries.iter().map(|e| e.pane_id).collect();
                    let (cols, rows) = self.terminal_pane_size(role);
                    return self.request_recovery(ActionRequest::RecoveryGroup {
                        workspace_id,
                        selected,
                        cols,
                        rows,
                    });
                }
                let tasks = state.tasks.as_ref().unwrap();
                let mut rows = vec![row(Back, "Cancel")];
                lines(&mut rows, &tasks.tabs[index].name);
                for e in entries {
                    lines(&mut rows, &terminal_label(e));
                    if let Some(name) = tasks.names.get(&e.pane_id.to_string()) {
                        lines(&mut rows, name);
                    }
                    lines(&mut rows, &e.cwd);
                    if !e.available {
                        rows.push(row(Notice, "Directory unavailable"));
                    }
                    if tasks.parked.contains(&e.pane_id) {
                        rows.push(row(Notice, "Stays parked"));
                    }
                }
                lines(
                    &mut rows,
                    "Fresh shells only. No tasks or agents will start.",
                );
                lines(
                    &mut rows,
                    if state.reopened.is_some() {
                        "Previous output stays read-only. Review each result before retrying."
                    } else {
                        "Opening a shell erases its saved history. Review each result before retrying."
                    },
                );
                rows.push(row(
                    ConfirmGroup {
                        index,
                        session: palette.session(),
                    },
                    "Open task shells",
                ));
                rows
            }
            Inspect(id) | HistoryBack(id) => {
                let Some(e) = entry(id) else { return };
                inspect(e)
            }
            Previous(index) => {
                let Some((id, history)) = state
                    .reopened
                    .as_ref()
                    .and_then(|items| items.iter().nth(index))
                else {
                    return;
                };
                let mut rows = vec![row(Back, "Back to recovery")];
                lines(&mut rows, &format!("Read-only · {id}"));
                lines(&mut rows, history);
                rows.push(row(Notice, "──── Terminal restarted ────"));
                rows.push(row(Back, "Back to recovery"));
                rows
            }
            History(id) => {
                let Some(e) = entry(id) else { return };
                let mut rows = vec![row(HistoryBack(id), "Back to terminal details")];
                lines(&mut rows, &e.history);
                rows.push(row(HistoryBack(id), "Back to terminal details"));
                rows
            }
            Fresh(pane_id) | Resume(pane_id) => {
                let Some(e) = entry(pane_id) else { return };
                let resume = choice == Resume(pane_id);
                let mut rows = vec![row(Inspect(pane_id), "Cancel")];
                lines(&mut rows, &terminal_label(e));
                lines(&mut rows, &e.cwd);
                if resume {
                    let Some(session) = &e.resume else { return };
                    lines(&mut rows, session);
                    lines(
                        &mut rows,
                        "Check the provider’s signed-in account before resuming.",
                    );
                } else {
                    lines(&mut rows, "Previous commands and agents stay stopped.");
                }
                if !e.history.is_empty() {
                    rows.push(row(
                        Notice,
                        if state.reopened.is_some() {
                            "Previous output stays read-only."
                        } else {
                            "Opening erases saved history."
                        },
                    ));
                }
                rows.push(row(
                    ConfirmOpen { pane_id, resume },
                    if resume {
                        "Confirm resume"
                    } else {
                        "Open fresh shell"
                    },
                ));
                rows
            }
            ConfirmOpen { pane_id, resume } => {
                let Some(e) =
                    entry(pane_id).filter(|e| e.available && (!resume || e.resume.is_some()))
                else {
                    return;
                };
                let role = e.role;
                let (cols, rows) = self.terminal_pane_size(role);
                return self.request_recovery(ActionRequest::RecoveryOpen {
                    workspace_id,
                    pane_id,
                    resume,
                    cols,
                    rows,
                });
            }
            Discard(id) => {
                let Some(e) = entry(id) else { return };
                let mut rows = vec![row(Inspect(id), "Cancel")];
                lines(&mut rows, &terminal_label(e));
                rows.push(row(ConfirmDiscard(id), "Discard terminal and history"));
                rows
            }
            Clear => vec![
                row(Back, "Cancel"),
                row(Notice, "Erases this workspace’s history."),
                row(Notice, "Open terminals stop recording."),
                row(ConfirmClear, "Confirm clear history"),
            ],
            Record(true) => vec![
                row(Back, "Cancel"),
                row(Notice, "Output may contain secrets."),
                row(Notice, "Up to 16 KiB per terminal."),
                row(Notice, "256 KiB across all workspaces."),
                row(ConfirmRecord(true), "Enable history in this workspace"),
            ],
            Record(false) => vec![
                row(Back, "Cancel"),
                row(Notice, "Open terminals stop recording."),
                row(ConfirmRecord(false), "Turn off and erase history"),
            ],
            ConfirmRecord(enabled) => {
                return self.request_recovery(ActionRequest::RecoveryHistory {
                    workspace_id,
                    enabled,
                });
            }
            ConfirmClear => {
                return self.request_recovery(ActionRequest::RecoveryClear { workspace_id });
            }
            ConfirmDiscard(pane_id) => {
                return self.request_recovery(ActionRequest::RecoveryDiscard {
                    workspace_id,
                    pane_id,
                });
            }
            Refresh | Notice => return,
        };
        palette.session_actions = Some(rows);
        palette.selected_index = 0;
        self.request_redraw();
    }
}
