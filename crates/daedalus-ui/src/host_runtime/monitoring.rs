use super::{DaedalusApp, PRIMARY, Watch};
use crate::{AppEvent, notifications::AlertKey};
use daedalus_ui::{
    machines::{HostSnapshot, HostTarget, Monitor, merge_hosts},
    state::inbox::InboxStatus,
};
use uuid::Uuid;

impl DaedalusApp {
    pub(crate) fn start_monitors(&mut self) {
        let m = &mut self.machines;
        // Reuse other observers across a focus switch. Promoting a machine
        // retires only that machine's read-only transport.
        m.watches.remove(&m.active);
        m.snapshots.remove(&m.active);
        m.errors.remove(&m.active);
        m.remote_alerts
            .retain(|target, _| target.machine != m.active);
        for (&id, app) in &m.parked {
            m.snapshots.insert(id, app.live_snapshot(m.name(id)));
        }
        self.sync_machine_inbox();
        let m = &self.machines;
        if self.proxy.is_none() {
            return;
        }
        let ids = std::iter::once(PRIMARY)
            .chain(m.book.hosts.iter().filter(|h| h.enabled).map(|h| h.id))
            .filter(|id| {
                *id != m.active && !m.parked.contains_key(id) && !m.watches.contains_key(id)
            })
            .collect::<Vec<_>>();
        for id in ids {
            if let Err(e) = self.watch_machine(id, false) {
                self.machines.errors.insert(id, e);
                self.sync_machine_inbox();
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_monitor(&mut self, id: Uuid) -> Uuid {
        let ticket = Uuid::new_v4();
        self.machines.watches.insert(
            id,
            Watch {
                ticket,
                _monitor: Monitor::start(vec![], |_| {}),
                testing: false,
                sequence: 0,
            },
        );
        ticket
    }

    fn watch_machine(&mut self, id: Uuid, testing: bool) -> Result<(), String> {
        let endpoint = self.machines.endpoint(id)?;
        let proxy = self.proxy.clone().ok_or("Desktop event loop unavailable")?;
        let ticket = Uuid::new_v4();
        let monitor = Monitor::start_with_refresh(vec![endpoint], testing, move |snapshot| {
            let _ = proxy.send_event(AppEvent::Monitor(ticket, snapshot));
        });
        self.machines.watches.insert(
            id,
            Watch {
                ticket,
                _monitor: monitor,
                testing,
                sequence: 0,
            },
        );
        if testing && (self.machines.active == id || self.machines.parked.contains_key(&id)) {
            return Ok(());
        }
        self.machines.snapshots.remove(&id);
        self.machines.errors.remove(&id);
        self.machines.remote_alerts.retain(|t, _| t.machine != id);
        self.sync_machine_inbox();
        Ok(())
    }
    pub(crate) fn test_machine(&mut self, id: Uuid) -> Result<(), String> {
        if !self.machines.enabled(id) {
            return Err("Review and enable the host before testing.".into());
        }
        self.watch_machine(id, true)
    }

    pub(crate) fn machine_update(&mut self, ticket: Uuid, snapshot: HostSnapshot) {
        let id = snapshot.id;
        let m = &mut self.machines;
        let Some(watch) = m.watches.get_mut(&id).filter(|w| w.ticket == ticket) else {
            return;
        };
        if snapshot.sequence <= watch.sequence {
            return;
        }
        watch.sequence = snapshot.sequence;
        let testing = std::mem::take(&mut watch.testing);
        if testing && (id == m.active || m.parked.contains_key(&id)) {
            m.watches.remove(&id);
            let name = m.name(id);
            match snapshot.result {
                Ok(_) => self.show_toast(
                    format!(
                        "{name} connected · daedalusd v{}",
                        snapshot.version.as_deref().unwrap_or("unknown")
                    ),
                    false,
                ),
                Err(e) => self.show_toast(format!("{name} — {e}"), true),
            }
            return;
        }
        self.publish_snapshot(snapshot, testing);
    }

    pub(super) fn publish_snapshot(&mut self, mut snapshot: HostSnapshot, testing: bool) {
        let id = snapshot.id;
        let m = &mut self.machines;
        let name = m.name(id);
        snapshot.name = name.clone();
        let mut notice = None;
        let mut alerts = Vec::new();
        let targets = merge_hosts(std::slice::from_ref(&snapshot), "")
            .into_iter()
            .map(|r| r.target)
            .collect::<std::collections::HashSet<_>>();
        m.remote_alerts
            .retain(|t, _| t.machine != id || targets.contains(t));
        if testing {
            notice = Some(match &snapshot.result {
                Ok(_) => (
                    format!(
                        "{name} connected · daedalusd v{}",
                        snapshot.version.as_deref().unwrap_or("unknown")
                    ),
                    false,
                ),
                Err(e) => (format!("{name} — {e}"), true),
            });
            if id == m.active || !m.enabled(id) {
                m.watches.remove(&id);
            }
        }
        if id != m.active
            && m.enabled(id)
            && let Ok(list) = &snapshot.result
        {
            let initial = !m
                .snapshots
                .get(&id)
                .is_some_and(|old| old.connection == snapshot.connection && old.result.is_ok());
            let receipts = m.inactive_receipts.entry(id).or_default();
            for ws in list {
                for pane in &ws.panes {
                    let Some(status) = InboxStatus::from_summary(pane) else {
                        continue;
                    };
                    let target = HostTarget {
                        machine: id,
                        connection: snapshot.connection,
                        workspace: ws.id,
                        pane: pane.id,
                        status: Some(status),
                    };
                    // The initial snapshot establishes a baseline without firing a burst.
                    if !targets.contains(&target)
                        || !receipts.observe(&target, &self.ui_config)
                        || initial
                    {
                        continue;
                    }
                    if self.ui_config.external_alerts() {
                        let event = Uuid::new_v4();
                        m.remote_alerts.insert(target, event);
                        alerts.push((AlertKey::remote(target, event), status.label()));
                    }
                    notice = Some((
                        format!(
                            "{name} · {} — {} · Open Agent inbox",
                            ws.name,
                            status.label()
                        ),
                        false,
                    ));
                }
            }
        }
        if id != m.active && m.enabled(id) {
            m.snapshots.insert(id, snapshot);
            self.sync_machine_inbox();
        }
        for (key, status) in alerts {
            self.schedule_alert(key, status);
        }
        if let Some((text, error)) = notice {
            self.show_toast(text, error);
        }
        self.request_redraw();
    }

    pub(super) fn live_snapshot(&self, name: String) -> HostSnapshot {
        HostSnapshot {
            id: self.machines.active,
            name,
            connection: self.machines.connection.unwrap_or_default(),
            version: None,
            sequence: 0,
            tasks: self
                .state
                .workspaces
                .iter()
                .filter_map(|ws| {
                    self.state
                        .searchable_tasks(ws.id)
                        .map(|tasks| (ws.id, tasks.clone()))
                })
                .collect(),
            result: self
                .machines
                .connection
                .map(|_| self.live_workspaces())
                .ok_or_else(|| "Reconnecting".into()),
        }
    }
}
