//! Each opened host owns a controller and bridge. Only the foreground controller
//! owns the window, the catalog and the other controllers.
use super::{AppEvent, BridgeConfig, DaedalusApp, UiEvent};
use daedalus_proto::{
    PaneId, WorkspaceId, WorkspaceInfo,
    hosts::{HostBook, HostEdit, SavedLauncher, TemporaryProfile},
};
use daedalus_ui::{
    layout::HitTarget,
    machines::{
        HostSession, HostSnapshot, HostTarget, MachineEndpoint, Monitor, RailTarget, merge_hosts,
        route_command,
    },
    state::inbox::{AlertReceipts, InboxStatus},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

const PRIMARY: Uuid = Uuid::nil();

pub(super) fn take_tokens() -> HashMap<String, String> {
    let mut tokens = HashMap::new();
    for (name, value) in std::env::vars_os() {
        let Some(key) = name.to_str() else { continue };
        if key.to_ascii_uppercase().starts_with("DAEDALUS_HOST_TOKEN_") {
            // SAFETY: called once before creating any threads, including GUI helpers.
            unsafe { std::env::remove_var(&name) };
            if let Ok(value) = value.into_string()
                && !value.is_empty()
            {
                tokens.insert(key.to_owned(), value);
            }
        }
    }
    tokens
}

pub(super) struct MachineRow {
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

struct Watch {
    ticket: Uuid,
    _monitor: Monitor,
    testing: bool,
    sequence: u64,
}

pub(super) struct Machines {
    pub profile: PathBuf,
    pub(super) primary: BridgeConfig,
    pub tokens: HashMap<String, String>,
    book: HostBook,
    temporary: Vec<TemporaryProfile>,
    // Keyed by persistent ID, each registration owns a fresh process-local endpoint.
    launched: HashMap<Uuid, TemporaryProfile>,
    pub(super) login: Option<super::host_picker::login::Session>,
    pub(super) servers_busy: bool,
    pub(super) package_busy: bool,
    pub reload_at: Instant,
    read_error: Option<String>,
    active: Uuid,
    pub generation: Uuid,
    transport: Option<Uuid>,
    connection: Option<Uuid>,
    parked: HashMap<Uuid, Box<DaedalusApp>>,
    pub background: bool,
    watches: HashMap<Uuid, Watch>,
    snapshots: HashMap<Uuid, HostSnapshot>,
    errors: HashMap<Uuid, String>,
    inactive_receipts: HashMap<Uuid, AlertReceipts>,
    pub remote_alerts: HashMap<HostTarget, Uuid>,

    pending: Option<(WorkspaceId, Option<PaneId>)>,
    pending_report: Option<InboxStatus>,
    require_selection: bool,
    awaiting_navigation: Option<u64>,
}

impl Machines {
    pub fn new(profile: &Path, primary: BridgeConfig) -> Self {
        let book = HostBook::load(profile);
        Self {
            profile: profile.into(),
            primary,
            tokens: HashMap::new(),
            read_error: book.as_ref().err().cloned(),
            book: book.unwrap_or_default(),
            temporary: Vec::new(),
            launched: HashMap::new(),
            login: None,
            servers_busy: false,
            package_busy: false,
            reload_at: Instant::now() + Duration::from_secs(5),
            active: PRIMARY,
            generation: Uuid::new_v4(),
            transport: None,
            connection: None,
            parked: HashMap::new(),
            background: false,
            watches: HashMap::new(),
            snapshots: HashMap::new(),
            errors: HashMap::new(),
            inactive_receipts: HashMap::new(),
            remote_alerts: HashMap::new(),
            pending: None,
            pending_report: None,
            require_selection: false,
            awaiting_navigation: None,
        }
    }
    pub fn notification_source(&self) -> Option<(Uuid, Uuid)> {
        Some((self.active, self.connection?))
    }

    pub(super) fn add_temporary(&mut self, spec: &str) -> Result<(), String> {
        let profile = TemporaryProfile::register(spec)?;
        let name = profile.name.to_lowercase();
        if self
            .book
            .hosts
            .iter()
            .any(|h| h.name.to_lowercase() == name)
            || self
                .book
                .launchers
                .iter()
                .any(|h| h.name.to_lowercase() == name)
            || self.temporary.iter().any(|h| h.name.to_lowercase() == name)
        {
            return Err("Duplicate temporary machine name".into());
        }
        self.temporary.push(profile);
        Ok(())
    }

    fn check_temporary_names(&self, book: &HostBook) -> Result<(), String> {
        if self.temporary.iter().any(|t| {
            book.hosts
                .iter()
                .any(|h| h.name.to_lowercase() == t.name.to_lowercase() || h.id == t.id())
                || book
                    .launchers
                    .iter()
                    .any(|h| h.name.to_lowercase() == t.name.to_lowercase() || h.id == t.id())
        }) {
            return Err("A saved machine conflicts with a temporary profile.".into());
        }
        Ok(())
    }

    pub(super) fn package_host(
        &self,
        id: Uuid,
    ) -> Result<daedalus_proto::hosts::SavedHost, String> {
        let book = HostBook::load(&self.profile)?;
        let host = book
            .hosts
            .into_iter()
            .find(|h| h.id == id && h.enabled && self.book.hosts.contains(h))
            .ok_or("Saved machine changed. Review again.")?;
        self.endpoint(id)?;
        Ok(host)
    }
    fn temporary(&self, id: Uuid) -> Option<&TemporaryProfile> {
        self.temporary.iter().find(|h| h.id() == id)
    }

    pub(super) fn available_launchers(&self) -> impl Iterator<Item = &SavedLauncher> {
        self.book
            .launchers
            .iter()
            .filter(|h| !self.launched.contains_key(&h.id))
    }

    fn replace_book(&mut self, book: HostBook) {
        self.launched
            .retain(|id, _| same_endpoint(*id, &self.book, &book));
        if book != self.book {
            self.watches.clear();
            self.snapshots.clear();
            self.errors.clear();
            self.remote_alerts.clear();
        }
        self.parked.retain(|id, _| {
            *id == PRIMARY
                || self.temporary.iter().any(|h| h.id() == *id)
                || (same_endpoint(*id, &self.book, &book)
                    && (self.launched.contains_key(id)
                        || book.hosts.iter().any(|h| h.id == *id && h.enabled)))
        });
        self.inactive_receipts.retain(|id, _| {
            *id == PRIMARY
                || self.temporary.iter().any(|h| h.id() == *id)
                || same_endpoint(*id, &self.book, &book)
        });
        self.book = book;
        self.read_error = None;
    }

    pub fn input_blocked(&self) -> bool {
        self.pending.is_some() || self.require_selection
    }
    fn endpoint(&self, id: Uuid) -> Result<MachineEndpoint, String> {
        if id == PRIMARY {
            return Ok(MachineEndpoint {
                id,
                endpoint: self.primary.socket_path.clone(),
                token: self.primary.auth_token.clone(),
            });
        }
        let (endpoint, token_env) =
            if let Some(profile) = self.temporary(id).or_else(|| self.launched.get(&id)) {
                (profile.endpoint(), &profile.token_env)
            } else {
                let host = self
                    .book
                    .hosts
                    .iter()
                    .find(|h| h.id == id)
                    .ok_or("Unknown machine")?;
                (host.endpoint.clone().into(), &host.token_env)
            };
        let token = token_env
            .as_ref()
            .map(|name| {
                self.tokens
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("Set {name} and restart Daedalus."))
            })
            .transpose()?;
        Ok(MachineEndpoint {
            id,
            endpoint,
            token,
        })
    }
    fn name(&self, id: Uuid) -> String {
        if id == PRIMARY {
            let path = self.primary.socket_path.to_string_lossy();
            return if path.starts_with("ssh://") || path.starts_with("tcp://") {
                "Primary"
            } else {
                "Local"
            }
            .into();
        }
        if let Some(profile) = self.temporary(id).or_else(|| self.launched.get(&id)) {
            return profile.name.clone();
        }
        self.book
            .hosts
            .iter()
            .find(|host| host.id == id)
            .map(|h| h.name.clone())
            .unwrap_or_else(|| "Removed machine".into())
    }
    fn enabled(&self, id: Uuid) -> bool {
        id == PRIMARY
            || self.temporary(id).is_some()
            || self.launched.contains_key(&id)
            || self.book.hosts.iter().any(|h| h.id == id && h.enabled)
    }
}

fn same_endpoint(id: Uuid, before: &HostBook, after: &HostBook) -> bool {
    before
        .launchers
        .iter()
        .any(|a| a.id == id && after.launchers.contains(a))
        || before.hosts.iter().any(|a| {
            a.id == id
                && after
                    .hosts
                    .iter()
                    .any(|b| b.id == id && a.endpoint == b.endpoint && a.token_env == b.token_env)
        })
}

impl DaedalusApp {
    pub(super) fn sync_machine_inbox(&mut self) {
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

    pub(super) fn machine_rows(&self) -> Vec<MachineRow> {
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

    pub(super) fn ssh_config_path(&self) -> Option<PathBuf> {
        std::env::home_dir().map(|home| home.join(".ssh/config"))
    }

    /// Never change the target behind a live bridge, even if an external editor
    /// reuses a saved UUID. Defer the catalog until the user switches back.
    pub(super) fn reload_machines(&mut self) -> bool {
        let m = &mut self.machines;
        m.reload_at = Instant::now() + Duration::from_secs(5);
        let book = match HostBook::load(&m.profile) {
            Ok(book) => book,
            Err(error) => {
                m.read_error = Some(error);
                return false;
            }
        };
        if let Err(error) = m.check_temporary_names(&book) {
            m.read_error = Some(error);
            return false;
        }
        m.read_error = None;
        if book == m.book {
            return false;
        }
        // Revoke a changed launcher before a reconnect can use its old authorization.
        if m.launched.contains_key(&m.active) && !same_endpoint(m.active, &m.book, &book) {
            self.choose_machine(PRIMARY, None, None, None);
            self.show_toast("Launcher changed. Review it before connecting again.", true);
            return true;
        }
        if let Some(active) = m.book.hosts.iter().find(|h| h.id == m.active)
            && !book.hosts.iter().any(|h| {
                h.id == active.id
                    && h.enabled
                    && h.endpoint == active.endpoint
                    && h.token_env == active.token_env
            })
        {
            m.read_error =
                Some("Active host changed. Switch to primary to reload machines.".into());
            return false;
        }
        self.apply_machines(book);
        true
    }

    fn apply_machines(&mut self, book: HostBook) {
        self.machines.replace_book(book);
        if self.machines.active != PRIMARY {
            self.state.remote_host = Some(self.machines.name(self.machines.active));
        }
        self.start_monitors();
    }

    pub(super) fn connect_launcher(&mut self, reviewed: &SavedLauncher) -> Result<(), String> {
        let id = reviewed.id;
        let m = &mut self.machines;
        if !m.available_launchers().any(|h| h == reviewed) || HostBook::load(&m.profile)? != m.book
        {
            return Err("Launcher changed. Review it again.".into());
        }
        m.launched.insert(id, reviewed.register(&m.profile)?);
        if let Err(message) = m.endpoint(id) {
            m.launched.remove(&id);
            return Err(message);
        }
        self.choose_machine(id, None, None, None);
        if self.machines.active != id {
            self.machines.launched.remove(&id);
            return Err("Could not open launcher. Review it again.".into());
        }
        Ok(())
    }

    pub(super) fn edit_machine(&mut self, edit: HostEdit) -> Result<(), String> {
        let active = self.machines.active;
        if matches!(
            &edit,
            HostEdit::Remove { id }
                | HostEdit::Enable { id, enabled: false }
                | HostEdit::TokenVariable { id, .. } if *id == active
        ) {
            return Err(
                "Switch machines before removing, disabling or changing credentials for this host."
                    .into(),
            );
        }
        let book = HostBook::edit_checked(
            &self.machines.profile,
            edit,
            Some(&self.machines.book),
            |book| {
                if self.machines.launched.contains_key(&active)
                    && !same_endpoint(active, &self.machines.book, book)
                {
                    return Err("Close the launcher before editing it.".into());
                }
                self.machines.check_temporary_names(book)
            },
        )?;
        self.apply_machines(book);
        Ok(())
    }

    pub(super) fn start_monitors(&mut self) {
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
    pub(super) fn fixture_monitor(&mut self, id: Uuid) -> Uuid {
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
    pub(super) fn test_machine(&mut self, id: Uuid) -> Result<(), String> {
        if !self.machines.enabled(id) {
            return Err("Review and enable the host before testing.".into());
        }
        self.watch_machine(id, true)
    }

    pub(super) fn machine_update(&mut self, ticket: Uuid, snapshot: HostSnapshot) {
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

    fn publish_snapshot(&mut self, mut snapshot: HostSnapshot, testing: bool) {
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
                        alerts.push((
                            super::notifications::AlertKey::remote(target, event),
                            status.label(),
                        ));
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

    pub(super) fn choose_machine_result(&mut self, target: HostTarget) {
        self.select_machine(
            target.machine,
            Some(target.connection),
            Some(target.workspace),
            Some(target.pane),
            target.status,
        );
    }

    pub(super) fn choose_machine(
        &mut self,
        id: Uuid,
        connection: Option<Uuid>,
        workspace: Option<WorkspaceId>,
        pane: Option<PaneId>,
    ) {
        self.select_machine(id, connection, workspace, pane, None);
    }

    fn select_machine(
        &mut self,
        id: Uuid,
        connection: Option<Uuid>,
        workspace: Option<WorkspaceId>,
        pane: Option<PaneId>,
        report: Option<InboxStatus>,
    ) {
        let Some(row) = self
            .machine_rows()
            .into_iter()
            .find(|r| r.id == id && r.enabled)
        else {
            self.show_toast("Enable the machine before connecting.", true);
            return;
        };
        if connection.is_some() && connection != row.connection
            || pane.is_some() && workspace.is_none()
            || workspace.is_some_and(|ws| {
                connection.is_none()
                    || connection != row.connection
                    || !row.workspaces.iter().any(|w| w.id == ws)
                    || pane.is_some_and(|pane| {
                        route_command(
                            HostTarget {
                                machine: id,
                                connection: connection.unwrap(),
                                workspace: ws,
                                pane,
                                status: report,
                            },
                            &HostSession {
                                machine: row.id,
                                connection: row.connection,
                                workspaces: &row.workspaces,
                            },
                        )
                        .is_err()
                    })
            })
        {
            self.show_toast("Machine changed. Reopen Machines and choose again.", true);
            return;
        }
        let pending = workspace.map(|ws| (ws, pane));
        if row.active {
            self.machines.pending_report = report;
            self.machines.awaiting_navigation = None;
            self.machines.pending = pending;
            self.machines.require_selection = false;
            self.resolve_machine_target();
            return;
        }
        let endpoint = match self.machines.endpoint(id) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                self.show_toast(error, true);
                return;
            }
        };
        // Recheck the catalog before reusing a controller. Returning to the
        // primary is always safe, even while the catalog is being repaired.
        let old = self.machines.active;
        let mut keep = true;
        match HostBook::load(&self.machines.profile) {
            Ok(book) if row.primary => {
                keep = self.machines.temporary(old).is_some()
                    || same_endpoint(old, &self.machines.book, &book);
                self.machines.replace_book(book);
                keep &= self.machines.enabled(old);
            }
            Ok(book) if book == self.machines.book => {}
            _ if row.primary => {}
            _ => {
                self.show_toast(
                    "Cannot verify saved machine. Refresh Machines and choose again.",
                    true,
                );
                return;
            }
        }
        let existing = self.machines.parked.remove(&id);
        let fresh = existing.is_none();
        let mut next = existing.unwrap_or_else(|| {
            let profile = &self.machines.profile;
            let mut config = self.machines.primary.clone();
            config.socket_path = endpoint.endpoint;
            config.auth_token = endpoint.token;
            config.bootstrap_explicit_dir = false;
            config.initial_dir.clear();
            config.auto_spawn_daemon &= row.primary;
            let mut app = Box::new(Self::new(
                config,
                self.ui_config.clone(),
                self.proxy.clone(),
                profile,
                self.default_agent_override,
            ));
            app.machines.active = id;
            app
        });
        next.state.remote_host = if row.primary {
            row.endpoint
                .strip_prefix("ssh://")
                .and_then(|_| daedalus_proto::remote::SshTarget::parse(&row.endpoint).ok())
                .map(|t| t.host)
        } else {
            Some(row.name)
        };
        next.focused = self.focused;
        next.occluded = self.occluded;
        next.state.recap.focus(self.focused);
        next.system_theme = self.system_theme;
        next.window = self.window.take();
        next.displayed_title.clear();
        next.clipboard = self.clipboard.take();
        next.accessibility = self.accessibility.take();
        next.terminal_controls = self.terminal_controls.retire_for_switch();
        next.last_accessibility_tree = None;
        self.last_accessibility_tree = None;
        next.accessibility_active = std::mem::take(&mut self.accessibility_active);
        next.renderer = self.renderer.take();
        next.pointer.awaiting_paint = next.renderer.is_some();
        next.pointer.position = self.pointer.position;
        // The profile is window-wide. Keep per-workspace views and their
        // endpoint-specific preferences on the controller that owns them.
        next.theme_preference = self.theme_preference;
        next.ui_config.clone_from(&self.ui_config);
        next.state.labels.clone_from(&self.ui_config.labels);
        next.personalization_hash = self.personalization_hash;
        next.applied_layout = None;
        next.config.default_agent = self.config.default_agent;
        if let Ok(mut hint) = next.bridge_default_agent.lock() {
            *hint = next.config.default_agent;
        }
        next.initialize_preferences_dialog();
        let theme = next.theme_preference.resolve(next.system_theme);
        next.ui_config.theme = theme;
        next.state.set_theme(theme);
        if let Some(renderer) = next.renderer.as_mut() {
            renderer.clear_terminal_cache();
        }
        next.sync_terminal_style();
        if let Some(window) = &next.window {
            window.set_title("Daedalus Workbench");
        }
        // Outstanding helpers still hold permits from this window's delivery
        // instance. Switching machines must not create another pool for them.
        self.custom_alerts.cancel_pending();
        std::mem::swap(&mut self.custom_alerts, &mut next.custom_alerts);
        std::mem::swap(&mut self.notify, &mut next.notify);
        // Never revive a deferred notification on returning to a parked host.
        self.pending_alerts = super::notifications::Pending::new();
        std::mem::swap(&mut self.updates, &mut next.updates);
        self.focused = false;
        self.state.recap.focus(false);
        self.pointer.cancel_gestures();
        self.wheel_scroll = Default::default();
        // The window can still deliver repeats and IME commits from this host.
        self.invalidate_input();
        next.composition = self.composition.take();
        next.modifiers = std::mem::take(&mut self.modifiers);
        self.state.action_palette.close();
        self.machines.background = true;
        self.machines.pending = None;
        self.machines.pending_report = None;
        self.machines.awaiting_navigation = None;
        self.sync_history_visit();
        let m = &mut next.machines;
        m.background = false;
        m.primary = self.machines.primary.clone();
        m.book = self.machines.book.clone();
        m.read_error = self.machines.read_error.take();
        m.temporary = std::mem::take(&mut self.machines.temporary);
        m.launched = std::mem::take(&mut self.machines.launched);
        self.machines.login = None;
        m.servers_busy = std::mem::take(&mut self.machines.servers_busy);
        m.package_busy = std::mem::take(&mut self.machines.package_busy);
        m.tokens = std::mem::take(&mut self.machines.tokens);
        m.parked = std::mem::take(&mut self.machines.parked);
        m.inactive_receipts = std::mem::take(&mut self.machines.inactive_receipts);
        if let Some(receipts) = m.inactive_receipts.remove(&id) {
            next.state.inbox.restore_alert_receipts(receipts);
        }
        m.pending = pending;
        m.pending_report = report;
        m.require_selection = false;
        m.watches = std::mem::take(&mut self.machines.watches);
        m.snapshots = std::mem::take(&mut self.machines.snapshots);
        m.remote_alerts = std::mem::take(&mut self.machines.remote_alerts);
        m.errors = std::mem::take(&mut self.machines.errors);
        m.watches.remove(&id);
        if keep {
            m.inactive_receipts
                .insert(old, self.state.inbox.take_alert_receipts());
        }
        self.state.inbox.leave_foreground();
        self.state.machine_rail.clear();
        self.state.toast = Default::default();
        std::mem::swap(self, &mut next);
        if keep {
            self.machines.parked.insert(old, next);
        }
        if fresh {
            self.start_machine_bridge();
        } else {
            self.resolve_machine_target();
            self.schedule_resize_flush();
        }
        self.start_monitors();
        self.request_redraw();
    }

    fn live_workspaces(&self) -> Vec<WorkspaceInfo> {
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

    fn live_snapshot(&self, name: String) -> HostSnapshot {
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

    pub(super) fn close_machine(&mut self, id: Uuid, generation: Uuid) -> Result<(), String> {
        if id == PRIMARY
            || !self
                .machine_rows()
                .iter()
                .any(|r| r.id == id && r.open_generation == Some(generation))
        {
            return Err("Machine changed. Refresh Machines.".into());
        }
        if id == self.machines.active {
            self.choose_machine(PRIMARY, None, None, None);
        }
        self.machines.parked.remove(&id);
        self.machines.launched.remove(&id);
        self.machines.snapshots.remove(&id);
        self.machines.watches.remove(&id);
        self.machines
            .remote_alerts
            .retain(|target, _| target.machine != id);
        self.start_monitors();
        self.request_redraw();
        Ok(())
    }

    /// Re-establish watches after a background reconnect, and keep metadata
    /// and snapshot retries progressing without treating a hidden pane as read.
    pub(super) fn poll_background_machines(&mut self, now: Instant) -> Option<Instant> {
        self.cancel_closed_login();
        self.machines
            .parked
            .values_mut()
            .filter_map(|app| {
                app.poll_workbench();
                app.retry_due_snapshots(now);
                if app
                    .state
                    .task_views
                    .refresh_at
                    .is_some_and(|due| due <= now)
                {
                    app.refresh_tasks();
                }
                app.state
                    .task_views
                    .refresh_at
                    .into_iter()
                    .chain(app.workbench_sync.widget_refresh_at)
                    .chain(app.snapshot_retry_deadline())
                    .min()
            })
            .min()
    }

    pub(super) fn shutdown_machines(&mut self) {
        self.machines.watches.clear();
        self.machines.parked.clear();
        self.bridge.take();
        self.runtime.take();
        self.machines.temporary.clear();
        self.machines.launched.clear();
    }

    // One immutable generation per bridge, including its endpoint. The queue
    // inside it is replaced on every successful handshake.
    pub(super) fn begin_machine_connection(&mut self, generation: Uuid, transport: Uuid) {
        if let Some(app) = self.controller(generation) {
            app.bridge = None;
            app.machines.transport = Some(transport);
        }
    }

    fn controller(&mut self, generation: Uuid) -> Option<&mut Self> {
        if generation == self.machines.generation || self.machines.transport == Some(generation) {
            return Some(self);
        }
        self.machines
            .parked
            .values_mut()
            .find(|app| {
                app.machines.generation == generation || app.machines.transport == Some(generation)
            })
            .map(Box::as_mut)
    }

    pub(super) fn bind_machine_queue(
        &mut self,
        generation: Uuid,
        tx: tokio::sync::mpsc::UnboundedSender<super::UiCommand>,
    ) {
        if let Some(app) = self.controller(generation) {
            app.bridge = Some(Box::new(move |cmd| tx.send(cmd).is_ok()));
        }
    }

    pub(super) fn route_machine_event(&mut self, generation: Uuid, event: UiEvent) {
        let update = !matches!(
            event,
            UiEvent::ServerEvent(daedalus_proto::ServerEvent::GridDelta(_))
        );
        let Some(app) = self.controller(generation) else {
            return;
        };
        app.handle_daemon_event(event);
        if update && app.machines.background {
            let snapshot = app.live_snapshot(String::new());
            self.publish_snapshot(snapshot, false);
        }
    }

    pub(super) fn observe_machine_event(&mut self, event: &UiEvent) {
        if matches!(event, UiEvent::Connected | UiEvent::Disconnected) {
            self.invalidate_input();
        }
        let m = &mut self.machines;
        // Check before applying the reply. A task update can itself change focus.
        if let Some(navigation) = m.awaiting_navigation.take()
            && m.pending.is_some()
            && self.state.terminal_navigation() != navigation
        {
            m.pending = None;
        }
        match event {
            UiEvent::Connected => m.connection = Some(Uuid::new_v4()),
            UiEvent::Disconnected => {
                self.terminal_controls = self.terminal_controls.retire_for_switch();
                self.last_accessibility_tree = None;
                if m.transport.take().is_some() {
                    self.bridge = None;
                }
                m.connection = None;
                if m.pending.take().is_some() {
                    self.lost_machine_target();
                }
            }
            _ => {}
        }
    }

    fn lost_machine_target(&mut self) {
        self.machines.pending = None;
        self.machines.require_selection = true;
        self.show_toast(
            "Target unavailable. Choose a terminal in Machines to resume input.",
            true,
        );
    }

    pub(super) fn resolve_machine_target(&mut self) {
        let Some((workspace, pane)) = self.machines.pending else {
            return;
        };
        if self.machines.connection.is_none() || !self.state.workspace_list_loaded {
            return;
        }
        if !self.state.workspaces.iter().any(|w| w.id == workspace)
            || pane.is_some_and(|id| {
                !self
                    .state
                    .panes
                    .get(&id)
                    .is_some_and(|p| p.summary.workspace_id == workspace)
            })
        {
            self.lost_machine_target();
            return;
        }
        if self.state.active_workspace_id != Some(workspace) {
            self.activate_workspace(workspace);
            self.refresh_tasks();
        }
        if let Some(id) = pane {
            if self.state.task_views.supported && !self.state.task_membership_verified(workspace) {
                self.machines.awaiting_navigation = Some(self.state.terminal_navigation());
                return;
            }
            if self.state.parked(id)
                || self.machines.pending_report.is_some_and(|expected| {
                    InboxStatus::from_summary(&self.state.panes[&id].summary) != Some(expected)
                })
            {
                self.lost_machine_target();
                return;
            }
            let task = self.state.task_of(id);
            self.state.switch_task(task);
            self.activate_session(HitTarget::SelectSession(id));
            if self.state.focused_pane_id() != Some(id) {
                self.lost_machine_target();
                return;
            }
            if let Some(status) = self.machines.pending_report.take() {
                self.state.read_machine_result(workspace, id, status);
            }
        }
        self.machines.pending = None;
    }
}

#[cfg(test)]
mod tests;
