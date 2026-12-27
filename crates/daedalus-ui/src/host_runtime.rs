//! Each opened host owns a controller and bridge. Only the foreground controller
//! owns the window, the catalog and the other controllers.
mod catalog;
mod monitoring;
mod presentation;

use super::{BridgeConfig, DaedalusApp, UiEvent};
use daedalus_proto::{
    PaneId, WorkspaceId,
    hosts::{HostBook, TemporaryProfile},
};
use daedalus_ui::{
    layout::HitTarget,
    machines::{HostSession, HostSnapshot, HostTarget, Monitor, route_command},
    state::inbox::{AlertReceipts, InboxStatus},
};
pub(super) use presentation::MachineRow;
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

    pub(super) fn commit_target_current(&self, config: &BridgeConfig) -> bool {
        if self.background || self.input_blocked() {
            return false;
        }
        if self.active != PRIMARY && self.temporary(self.active).is_none() {
            let Ok(latest) = HostBook::load(&self.profile) else {
                return false;
            };
            if !same_endpoint(self.active, &self.book, &latest)
                || latest
                    .hosts
                    .iter()
                    .any(|h| h.id == self.active && !h.enabled)
            {
                return false;
            }
        }
        self.endpoint(self.active).is_ok_and(|target| {
            target.endpoint == config.socket_path && target.token == config.auth_token
        })
    }

    pub fn input_blocked(&self) -> bool {
        self.pending.is_some() || self.require_selection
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
    fn apply_machines(&mut self, book: HostBook) {
        self.machines.replace_book(book);
        if self.machines.active != PRIMARY {
            self.state.remote_host = Some(self.machines.name(self.machines.active));
        }
        self.start_monitors();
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
        self.close_stale_files();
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
        // The machine picker can hide the warning before the switch.
        // Transfer only this fixed warning, never the old host’s content.
        let interrupted = matches!(&self.state.toast.current,
            Some((message, true, _)) if message == super::review::UNKNOWN_COMMIT);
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
        if interrupted {
            self.show_toast(super::review::UNKNOWN_COMMIT, true);
        }
        self.request_redraw();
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

#[test]
fn host_rename_pending_wait() {
    use crate::UiCommand;
    use daedalus_proto::hosts::HostEdit;
    use tokio::sync::mpsc::unbounded_channel;

    let (_root, mut app, a) = crate::host_picker::tests::fixture();
    let ws = crate::controller_tests::workspace("Project");
    let parent = ws.panes[0].id;
    let child = ws.panes[1].id;
    // Keep an open controller on B with identical pane IDs.
    app.edit_machine(HostEdit::Add {
        name: "Second".into(),
        endpoint: "ssh://other".into(),
        token_env: None,
    })
    .unwrap();
    let b = app
        .machines
        .book
        .hosts
        .iter()
        .find(|h| h.id != a.id)
        .unwrap()
        .id;
    app.choose_machine(b, None, None, None);
    let b_generation = app.machines.generation;
    app.route_machine_event(b_generation, UiEvent::Connected);
    app.route_machine_event(b_generation, UiEvent::WorkspacesLoaded(vec![ws.clone()]));
    assert_eq!(app.state.focused_pane_id(), Some(parent));
    let ticket = app.fixture_monitor(a.id);
    let connection = Uuid::new_v4();
    app.machine_update(
        ticket,
        HostSnapshot {
            id: a.id,
            connection,
            sequence: 1,
            version: None,
            name: a.name.clone(),
            tasks: Default::default(),
            result: Ok(vec![ws.clone()]),
        },
    );
    app.choose_machine(a.id, Some(connection), Some(ws.id), Some(child));
    let a_generation = app.machines.generation;
    assert_ne!(a_generation, b_generation);
    let (a_tx, mut a_rx) = unbounded_channel();
    let (b_tx, mut b_rx) = unbounded_channel();
    app.bind_machine_queue(a_generation, a_tx);
    app.bind_machine_queue(b_generation, b_tx);
    app.route_machine_event(a_generation, UiEvent::Connected);
    assert_eq!(app.machines.pending, Some((ws.id, Some(child))));
    let send = || UiCommand::SendInput {
        pane_id: child,
        data: b"reply".to_vec(),
    };
    assert!(!app.send_command(send()));
    app.edit_machine(HostEdit::Rename {
        id: a.id,
        name: "Renamed".into(),
    })
    .unwrap();
    app.edit_machine(HostEdit::Rename {
        id: b,
        name: a.name,
    })
    .unwrap();
    assert_eq!(app.machines.pending, Some((ws.id, Some(child))));
    app.route_machine_event(a_generation, UiEvent::WorkspacesLoaded(vec![ws]));
    assert!(app.machines.pending.is_none());
    assert_eq!(app.state.focused_pane_id(), Some(child));
    assert_eq!(app.machines.active, a.id);
    assert_eq!(
        app.machines.parked[&b].state.focused_pane_id(),
        Some(parent)
    );
    assert!(app.send_command(send()));
    let mut replies = 0;
    while let Ok(command) = a_rx.try_recv() {
        if matches!(command,UiCommand::SendInput{pane_id,..} if pane_id==child) {
            replies += 1;
        }
    }
    assert_eq!(replies, 1);
    assert!(b_rx.try_recv().is_err());
    app.choose_machine(PRIMARY, None, None, None);
    app.edit_machine(HostEdit::Remove { id: a.id }).unwrap();
    app.choose_machine(a.id, None, None, None);
    assert_eq!(app.machines.active, PRIMARY);
    assert!(app.machines.endpoint(a.id).is_err());
    assert!(b_rx.try_recv().is_err());
}
