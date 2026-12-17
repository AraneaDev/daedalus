use super::{DaedalusApp, PRIMARY};
use daedalus_proto::{WorkspaceInfo, hosts::TemporaryProfile};
use daedalus_ui::machines::{RailTarget, merge_hosts};
use uuid::Uuid;

pub(crate) struct MachineRow {
    pub id: Uuid,
    pub connection: Option<Uuid>,
    pub name: String,
    pub endpoint: String,
    pub primary: bool,
    pub temporary: bool,
    pub open_generation: Option<Uuid>,
    pub active: bool,
    pub enabled: bool,
    pub error: Option<String>,
    pub workspaces: Vec<WorkspaceInfo>,
}

impl DaedalusApp {
    pub(crate) fn sync_machine_inbox(&mut self) {
        let m = &self.machines;
        let inbox = &mut self.state.inbox;
        inbox.machine_name =
            if m.book.hosts.is_empty() && m.temporary.is_empty() && m.launched.is_empty() {
                String::new()
            } else {
                m.name(m.active)
            };
        self.state.machine_rail.clear();
        inbox.machines.clear();
        inbox.rows_before_active_machine = 0;
        inbox.stale.clear();
        for id in std::iter::once(PRIMARY)
            .chain(m.book.hosts.iter().map(|h| h.id))
            .chain(m.temporary.iter().map(TemporaryProfile::id))
            .chain(m.book.launchers.iter().map(|h| h.id))
            .filter(|id| m.enabled(*id))
        {
            if id == m.active {
                inbox.rows_before_active_machine = inbox.machines.len();
                continue;
            }
            if m.parked.contains_key(&id) {
                let rail = &mut self.state.machine_rail;
                if let Some(snapshot) = m.snapshots.get(&id)
                    && let Ok(list) = &snapshot.result
                {
                    let target = RailTarget {
                        machine: id,
                        connection: snapshot.connection,
                        workspace: None,
                    };
                    rail.push((m.name(id), Some(target)));
                    for ws in list {
                        rail.push((
                            format!("  {}", ws.name),
                            Some(RailTarget {
                                workspace: Some(ws.id),
                                ..target
                            }),
                        ));
                    }
                } else {
                    rail.push((format!("{} · Reconnecting", m.name(id)), None));
                }
            }
            if let Some(snapshot) = m.snapshots.get(&id).filter(|s| s.result.is_ok()) {
                inbox.machines.extend(
                    merge_hosts(std::slice::from_ref(snapshot), "")
                        .into_iter()
                        .filter(|row| {
                            (row.target.status.is_some() || row.pinned)
                                && !m
                                    .inactive_receipts
                                    .get(&id)
                                    .is_some_and(|receipts| receipts.read(&row.target))
                        }),
                );
            } else if m.snapshots.contains_key(&id) || m.errors.contains_key(&id) {
                inbox.stale.push((id, m.name(id)));
            }
        }
        if self.state.action_palette.inbox {
            self.state.refresh_command_palette();
        }
    }

    pub(crate) fn machine_rows(&self) -> Vec<MachineRow> {
        let m = &self.machines;
        std::iter::once((
            PRIMARY,
            m.primary.socket_path.to_string_lossy().into_owned(),
        ))
        .chain(m.book.hosts.iter().map(|h| (h.id, h.endpoint.clone())))
        .chain(m.temporary.iter().map(|h| (h.id(), "Temporary".into())))
        .chain(
            m.book
                .launchers
                .iter()
                .filter(|h| m.launched.contains_key(&h.id))
                .map(|h| (h.id, "Custom launcher".into())),
        )
        .map(|(id, endpoint)| {
            let active = m.active == id;
            let mut error = m.errors.get(&id).cloned();
            let (connection, mut workspaces) = if active {
                (m.connection, self.live_workspaces())
            } else if let Some(snapshot) = m.snapshots.get(&id) {
                match &snapshot.result {
                    Ok(list) => (Some(snapshot.connection), list.clone()),
                    Err(e) => {
                        error = Some(e.clone());
                        (None, vec![])
                    }
                }
            } else {
                (None, vec![])
            };
            for ws in &mut workspaces {
                let tasks = if active {
                    self.state.searchable_tasks(ws.id)
                } else {
                    m.snapshots.get(&id).and_then(|s| s.tasks.get(&ws.id))
                };
                let Some(tasks) = tasks else {
                    continue;
                };
                for pane in &mut ws.panes {
                    let suffix = daedalus_ui::machines::task_label(Some(tasks), pane.id);
                    if !suffix.is_empty() {
                        pane.session_name
                            .get_or_insert_with(|| pane.role.to_string())
                            .push_str(&suffix);
                    }
                }
            }
            if id == PRIMARY && m.read_error.is_some() {
                error = m.read_error.clone();
            }
            MachineRow {
                id,
                connection,
                name: m.name(id),
                endpoint,
                primary: id == PRIMARY,
                temporary: m.temporary(id).is_some() || m.launched.contains_key(&id),
                open_generation: if active {
                    Some(m.generation)
                } else {
                    m.parked.get(&id).map(|app| app.machines.generation)
                },
                active,
                enabled: m.enabled(id),
                error,
                workspaces,
            }
        })
        .collect()
    }

    pub(super) fn live_workspaces(&self) -> Vec<WorkspaceInfo> {
        self.state
            .workspaces
            .iter()
            .cloned()
            .map(|mut ws| {
                ws.panes.retain(|id| self.state.panes.contains_key(id));
                ws.map_panes(|id| self.state.panes[&id].summary.clone())
            })
            .collect()
    }
}
