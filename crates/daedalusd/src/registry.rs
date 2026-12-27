mod action_calls;
mod action_log;
mod actions;
mod agent_bridge;
mod agent_teams;
mod automation;
pub(crate) mod client_local;
mod helpers;
mod inspection;
pub(crate) mod jobs;
mod panes;
mod persistence;
mod project_order;
mod projects;
mod recovery;
mod runtime_observation;
mod settings_actions;
mod shell_alias;
mod status;
mod terminal;
mod widget_actions;
mod widget_runtime;
mod workbench_config;
mod workbench_import;
mod workspace_actions;
mod workspace_close;
mod workspace_group;
mod workspace_power;
mod workspace_registration;

pub(crate) use self::agent_teams::Removal as TeamWorktreeRemoval;
pub use self::workspace_close::WorktreeRemoval;

use self::panes::DefaultPanes;
use crate::isolation;
use crate::journal::Journal;
use crate::pane_actor::PaneHandle;
use crate::persistence::{PersistedRecentProject, PersistedWorkspace, StateStore};
use crate::shell_integration::ShellIntegration;
use crate::supervisor::{IsolationMode, Supervisor};
use crate::workbench::store::WorkbenchStore;
use crate::workbench::widget_refresh::WidgetCommands;
use daedalus_proto::{
    ContainerHealth, ExternalStatus, GitWorkspaceStatus, PaneId, PaneRole, PaneStatus, PaneSummary,
    PortMapping, ProtoError, ServerEvent, WorkspaceId, WorkspaceInfo, WorkspaceManifest,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::{Mutex, RwLock, broadcast};

struct WorkspaceRecord {
    id: WorkspaceId,
    name: String,
    root_dir: PathBuf,
    canonical_root_dir: PathBuf,
    registered_checkout_root: Option<PathBuf>,
    registered_worktree: Option<crate::persistence::RegisteredWorktree>,
    slot_index: u16,
    port_offset: u16,
    // An assigned identity stays reserved while its Compose file is absent.
    compose_project_identity: Option<String>,
    compose_project_name: Option<String>,
    external_compose_project: Option<String>,
    compose_project_override: Option<String>,
    compose_environment: ComposeEnvironment,
    pending_compose_override: Option<isolation::PreparedComposeOverride>,
    git_branch: Option<String>,
    git_status: Option<GitWorkspaceStatus>,
    injected_env: HashMap<String, String>,
    reserved_ports: HashSet<u16>,
    pane_ids: Vec<PaneId>,
    recovery: crate::recovery::Recovery,
    default_panes: DefaultPanes,
    compose_removed: bool,
    worktree_removed: bool,
    /// The user stopped this workspace. Its terminals and Compose containers stay stopped,
    /// and default terminals are not provisioned, until it is started again.
    stopped: bool,
    /// Saved assignment IDs a stopped reviewed-setup workspace relaunches on start.
    relaunch_assignments: Vec<String>,
    automation: Arc<Mutex<automation::Rules>>,
    automation_started: std::time::Instant,
    lifecycle: std::sync::Arc<Mutex<()>>,
    widget_commands: Arc<WidgetCommands>,
    journal: Journal,
    bound_ports: Vec<PortMapping>,
    containers: Vec<ContainerHealth>,
    external_statuses: Vec<ExternalStatus>,
    status_publishers: HashMap<(Option<PaneId>, String), status::PublisherState>,
    manifest: Option<WorkspaceManifest>,
    project: daedalus_proto::ProjectInfo,
}

enum ComposeEnvironment {
    Reconstructible,
    WithCallerOverrides,
    MissingCallerOverrides,
}

impl WorkspaceRecord {
    fn install_compose_override(&mut self) -> std::io::Result<()> {
        if let Some(compose_override) = self.pending_compose_override.take() {
            compose_override.install()?;
        }
        Ok(())
    }

    fn to_info(
        &self,
        panes: Vec<PaneSummary>,
        reserved_projects: &BTreeSet<String>,
    ) -> WorkspaceInfo {
        WorkspaceInfo {
            id: self.id,
            name: self.name.clone(),
            root_dir: self.root_dir.clone(),
            slot_index: self.slot_index,
            injected_env: self.injected_env.clone(),
            panes,
            default_panes_pending: Some(self.default_panes_pending()),
            port_offset: self.port_offset,
            compose_project_name: self.compose_project_name.clone(),
            git_branch: self.git_branch.clone(),
            git_status: self.git_status,
            bound_ports: self.bound_ports.clone(),
            containers: self.containers.clone(),
            external_statuses: self.external_statuses.clone(),
            manifest: self.manifest.clone(),
            project: self.project.clone(),
            setup: None,
            compose_teardown_available: Some(matches!(
                self.compose_teardown_project(reserved_projects),
                Ok(Some(_))
            )),
            stopped: self.stopped,
        }
    }

    /// Whether clients should start the default terminals. A stopped workspace waits for Start.
    fn default_panes_pending(&self) -> bool {
        !self.worktree_removed
            && !self.stopped
            && matches!(self.default_panes, DefaultPanes::Pending(_))
    }

    fn snapshot_handles(
        &self,
        panes: &HashMap<PaneId, PaneHandle>,
        reserved_projects: &BTreeSet<String>,
    ) -> (WorkspaceInfo, Vec<PaneHandle>) {
        let handles = self
            .pane_ids
            .iter()
            .filter_map(|id| panes.get(id).cloned())
            .collect();
        (self.to_info(Vec::new(), reserved_projects), handles)
    }

    fn to_persisted(&self) -> PersistedWorkspace {
        PersistedWorkspace {
            id: self.id,
            name: self.name.clone(),
            root_dir: self.root_dir.clone(),
            registered_checkout_root: self.registered_checkout_root.clone(),
            registered_worktree: self.registered_worktree.clone(),
            awaiting_checkout_target: false,
            slot_index: self.slot_index,
            manual_launch: matches!(self.default_panes, DefaultPanes::Manual),
            agent_preset: self.manifest.as_ref().and_then(|m| m.agent_preset.clone()),
            compose_project_name: self.compose_project_identity.clone(),
            compose_project_override: self.compose_project_override.clone(),
            compose_requires_caller_environment: !matches!(
                self.compose_environment,
                ComposeEnvironment::Reconstructible
            ),
            stopped: self.stopped,
            relaunch_assignments: self.relaunch_assignments.clone(),
            recovery: self.recovery.clone(),
        }
    }

    fn compose_teardown_project(
        &self,
        reserved: &BTreeSet<String>,
    ) -> Result<Option<String>, ProtoError> {
        if self.compose_removed {
            return Ok(None);
        }
        if let Some(project) = &self.external_compose_project {
            return Err(ProtoError::InvalidRequest(format!(
                "Compose project {project:?} is managed externally. Close without Compose teardown."
            )));
        }
        if let Some(project) = &self.compose_project_name
            && reserved.contains(project)
        {
            return Err(ProtoError::InvalidRequest(format!(
                "Compose project {project:?} is reserved for external or shared use. Close without Compose teardown."
            )));
        }
        if matches!(
            self.compose_environment,
            ComposeEnvironment::MissingCallerOverrides
        ) {
            return Err(ProtoError::InvalidRequest(
                "The original launch environment for this Compose project is unavailable after restart. Tear it down from the original environment, then close without Compose teardown.".into(),
            ));
        }
        Ok(self.compose_project_name.clone())
    }
}

fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(daedalus_proto::strip_windows_verbatim_prefix)
}

pub struct Registry {
    pub(crate) jobs: jobs::Jobs,
    pub(crate) managed_runner: AtomicBool,
    journal_epoch: WorkspaceId,
    action_log: Mutex<action_log::ActionLog>,
    action_calls: action_calls::ActionCalls,
    client_local: client_local::ClientLocal,
    supervisor: Supervisor,
    shell_integration: ShellIntegration,
    event_tx: crate::event_broadcast::EventPublisher,
    automation_observer: std::sync::OnceLock<Mutex<Option<automation::Observer>>>,
    state_store: Option<StateStore>,
    agent_bus: crate::agent_bus::Store,
    /// Saved team shapes and the worktrees teams left behind.
    team_store: crate::agent_teams::store::TeamsStore,
    /// One lock per workspace for starting, growing and stopping its team. Always taken before
    /// the workspace lifecycle lock, never while holding it.
    team_locks: std::sync::Mutex<HashMap<WorkspaceId, Arc<tokio::sync::Mutex<()>>>>,
    /// One lock per canonical folder for the team worktrees every workspace open on it shares:
    /// held by an agent's start from creating its worktree until it is on the board, and by
    /// Remove all clean. Always taken after a team lock, never before one. Entries are kept,
    /// so two callers on one folder can never hold different locks.
    worktree_locks: std::sync::Mutex<HashMap<std::path::PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    /// Tests make the next team op that matches fail, as a failed save would.
    #[cfg(test)]
    team_op_fault: std::sync::Mutex<Option<TeamOpFault>>,
    /// Tests pause the next agent start once its worktree is recorded: it says so on the
    /// first channel and waits for the second.
    #[cfg(test)]
    start_pause: std::sync::Mutex<Option<StartPause>>,
    helpers: std::sync::Mutex<helpers::Helpers>,
    /// What the nudger still has to type into agent panes.
    agent_nudges: Arc<std::sync::Mutex<crate::agent_nudge::Nudges>>,
    workbench_store: WorkbenchStore,
    runner_completions: Arc<crate::pane_actor::RunnerCompletions>,
    persist_lock: Arc<Mutex<persistence::PersistenceWriteState>>,
    snapshot_rejected: Arc<AtomicBool>,
    deferred_workspaces: Arc<RwLock<Vec<PersistedWorkspace>>>,
    retired_compose_projects: Arc<RwLock<BTreeSet<String>>>,
    create_lock: Arc<Mutex<()>>,
    recent_projects: Arc<RwLock<Vec<PersistedRecentProject>>>,
    project_setups: Arc<RwLock<projects::ProjectSetupState>>,
    /// Repository paths in the order workspace lists group their projects.
    project_order: RwLock<Vec<PathBuf>>,
    /// Recent-project folders whose blocking check has not finished yet.
    recent_checks_in_flight: Arc<std::sync::Mutex<HashSet<PathBuf>>>,
    worktrees_dir: std::sync::RwLock<Option<PathBuf>>,
    workspaces: Arc<RwLock<HashMap<WorkspaceId, WorkspaceRecord>>>,
    panes: Arc<RwLock<HashMap<PaneId, PaneHandle>>>,
    shell_aliases: Mutex<HashMap<String, shell_alias::Entry>>,
}

impl Registry {
    pub(crate) fn state_path(&self) -> Option<&std::path::Path> {
        self.state_store.as_ref().map(StateStore::path)
    }

    #[cfg(test)]
    pub fn new(
        supervisor: Supervisor,
        shell_integration: ShellIntegration,
        event_tx: broadcast::Sender<ServerEvent>,
    ) -> Self {
        Self::new_with_state_store(supervisor, shell_integration, event_tx, None)
    }

    pub fn new_with_state_store(
        supervisor: Supervisor,
        shell_integration: ShellIntegration,
        event_tx: broadcast::Sender<ServerEvent>,
        state_store: Option<StateStore>,
    ) -> Self {
        let state_directory = state_store.as_ref().and_then(|store| store.path().parent());
        let workbench_directory = state_directory.map(|parent| parent.join("workbench"));
        let teams_path = state_directory.map(|parent| parent.join("agent-teams.json"));
        let agent_bus =
            crate::agent_bus::Store::new(state_directory.map(|parent| parent.join("agent-bus")));
        Self {
            managed_runner: AtomicBool::new(false),
            jobs: Default::default(),
            journal_epoch: WorkspaceId::new(),
            action_log: Mutex::default(),
            action_calls: action_calls::ActionCalls::default(),
            client_local: Default::default(),
            supervisor,
            shell_integration,
            event_tx: crate::event_broadcast::EventPublisher::new(event_tx),
            automation_observer: Default::default(),
            state_store,
            agent_bus,
            team_store: crate::agent_teams::store::TeamsStore::new(teams_path),
            team_locks: Default::default(),
            worktree_locks: Default::default(),
            #[cfg(test)]
            team_op_fault: Default::default(),
            #[cfg(test)]
            start_pause: Default::default(),
            helpers: Default::default(),
            agent_nudges: Default::default(),
            workbench_store: WorkbenchStore::new(workbench_directory),
            runner_completions: Default::default(),
            persist_lock: Arc::new(Mutex::new(persistence::PersistenceWriteState::Unchecked)),
            snapshot_rejected: Default::default(),
            deferred_workspaces: Default::default(),
            retired_compose_projects: Default::default(),
            create_lock: Default::default(),
            recent_projects: Default::default(),
            project_setups: Default::default(),
            project_order: Default::default(),
            recent_checks_in_flight: Default::default(),
            worktrees_dir: std::sync::RwLock::new(None),
            workspaces: Default::default(),
            panes: Arc::default(),
            shell_aliases: Mutex::default(),
        }
    }

    pub fn isolation_mode(&self) -> IsolationMode {
        self.supervisor.isolation_mode()
    }

    pub async fn read_activity(
        &self,
        id: WorkspaceId,
        cursor: Option<daedalus_proto::ActivityCursor>,
    ) -> Result<daedalus_proto::ActivityPage, ProtoError> {
        let workspaces = self.workspaces.read().await;
        let ws = workspaces
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?;
        Ok(ws.journal.read(id, self.journal_epoch, cursor))
    }

    pub(crate) async fn deduplicate_action<F, Fut>(
        &self,
        call: &daedalus_proto::actions_v2::ActionCall,
        origin: daedalus_proto::actions::ActionOrigin,
        execute: F,
    ) -> Result<daedalus_proto::actions_v2::ActionReply, ProtoError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<
                Output = Result<daedalus_proto::actions_v2::ActionReply, ProtoError>,
            >,
    {
        self.action_calls.execute(call, origin, execute).await
    }

    pub(crate) async fn client_local_command(
        &self,
        owner: uuid::Uuid,
        client: daedalus_proto::actions_v2::client_local::ClientType,
        command: daedalus_proto::actions_v2::client_local::ClientCommand,
    ) -> Result<daedalus_proto::actions_v2::client_local::ClientReply, ProtoError> {
        use daedalus_proto::actions_v2::client_local::ClientCommand;
        if let ClientCommand::Begin { approval_id } = command
            && let Some((workspace, pane, revision)) =
                self.client_local.pending_view(owner, client, approval_id)
            && !self.valid_pane_view(workspace, pane, revision).await
        {
            self.client_local
                .command(owner, client, ClientCommand::Decline { approval_id })?;
            return Err(ProtoError::InvalidRequest("Stale pane view.".into()));
        }
        if matches!(command, ClientCommand::Finish { .. }) {
            // Publish the result and its redacted event without yielding between them.
            let mut log = self.action_log.lock().await;
            let (reply, event) = self.client_local.command(owner, client, command)?;
            if let Some((action, origin)) = event {
                log.record(None, action, origin);
            }
            return Ok(reply);
        }
        self.client_local
            .command(owner, client, command)
            .map(|(reply, _)| reply)
    }

    pub(crate) fn sweep_client_local(&self) {
        self.client_local.sweep();
    }

    pub(crate) fn register_desktop(
        &self,
        session_id: uuid::Uuid,
    ) -> Result<client_local::DesktopRegistration, ProtoError> {
        self.client_local.register_desktop(session_id)
    }

    pub(crate) fn register_browser(
        &self,
        session_id: uuid::Uuid,
        clipboard: bool,
    ) -> Result<uuid::Uuid, ProtoError> {
        self.client_local.register_browser(session_id, clipboard)
    }

    pub(crate) fn browser_connected(&self, session_id: uuid::Uuid) -> bool {
        self.client_local.browser_connected(session_id)
    }

    pub(crate) fn client_local_unavailable(
        &self,
        session_id: uuid::Uuid,
        action: &str,
    ) -> Option<&'static str> {
        self.client_local.unavailable(session_id, action)
    }

    pub(crate) fn execute_client_local(
        &self,
        call: daedalus_proto::actions_v2::ActionCall,
        origin: daedalus_proto::actions::ActionOrigin,
    ) -> Result<daedalus_proto::actions_v2::ActionValue, ProtoError> {
        self.client_local.execute(call, origin)
    }

    pub(crate) async fn workbench_library(
        &self,
    ) -> Result<daedalus_proto::workbench::WidgetLibrary, ProtoError> {
        self.workbench_store.library().await
    }

    pub(crate) async fn update_workbench_library(
        &self,
        revision: u64,
        templates: Vec<daedalus_proto::workbench::WidgetTemplate>,
    ) -> Result<crate::workbench::store::Change<daedalus_proto::workbench::WidgetLibrary>, ProtoError>
    {
        self.workbench_store
            .update_library(revision, templates)
            .await
    }

    pub(crate) fn runner_completions(&self) -> &crate::pane_actor::RunnerCompletions {
        &self.runner_completions
    }

    #[cfg(all(test, unix))]
    pub(crate) fn set_workbench_store(&mut self, store: WorkbenchStore) {
        self.workbench_store = store;
    }

    #[cfg(all(test, unix))]
    pub(crate) fn workbench_cold_reads(&self) -> usize {
        self.workbench_store.cold_workspace_reads()
    }

    #[cfg(all(test, unix))]
    pub(crate) fn evict_workbench_workspace(&self, id: WorkspaceId) {
        self.workbench_store.evict_workspace(id);
    }

    pub(crate) async fn record_action(
        &self,
        workspace: Option<WorkspaceId>,
        action: daedalus_proto::actions_v2::ActionKind,
        origin: daedalus_proto::actions::ActionOrigin,
    ) -> daedalus_proto::actions_v2::EventCursor {
        self.action_log
            .lock()
            .await
            .record(workspace, action, origin)
    }

    pub(crate) async fn action_cursor(&self) -> daedalus_proto::actions_v2::EventCursor {
        self.action_log.lock().await.cursor()
    }

    pub(crate) async fn action_events_v2(
        &self,
        after: Option<daedalus_proto::actions_v2::EventCursor>,
    ) -> daedalus_proto::actions_v2::EventPage {
        self.action_log.lock().await.page_v2(after)
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<ServerEvent> {
        self.event_tx.subscribe()
    }

    async fn lock_workspace_lifecycle(
        &self,
        id: WorkspaceId,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, ProtoError> {
        let lifecycle = self
            .workspaces
            .read()
            .await
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?
            .lifecycle
            .clone();
        Ok(lifecycle.lock_owned().await)
    }

    pub(crate) async fn workspace_membership_changed(&self) {
        self.event_tx.membership_changed().await;
    }

    fn notify_membership(&self) {
        let _ = self.event_tx.send(ServerEvent::WorkspaceMembershipChanged);
    }
}

/// Picks the team op a test makes fail.
#[cfg(test)]
type TeamOpFault = fn(&crate::agent_bus::TeamOp) -> bool;
#[cfg(test)]
type StartPause = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[cfg(test)]
mod tests;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl Registry {
    pub(crate) async fn attach_runner(
        &self,
        root: PathBuf,
        pane: PaneHandle,
    ) -> Result<(), ProtoError> {
        // The supervisor already started this job. Its original cwd is display
        // metadata, even if it has vanished or contains invalid project files.
        let ws = WorkspaceRecord {
            id: pane.workspace_id(),
            name: "Live Runner".into(),
            canonical_root_dir: root.clone(),
            root_dir: root,
            registered_checkout_root: None,
            registered_worktree: None,
            slot_index: 0,
            port_offset: 0,
            compose_project_identity: None,
            compose_project_name: None,
            external_compose_project: None,
            compose_project_override: None,
            compose_environment: ComposeEnvironment::Reconstructible,
            pending_compose_override: None,
            git_branch: None,
            git_status: None,
            injected_env: HashMap::new(),
            reserved_ports: HashSet::new(),
            pane_ids: vec![pane.id()],
            recovery: Default::default(),
            default_panes: DefaultPanes::Manual,
            compose_removed: false,
            worktree_removed: false,
            stopped: false,
            relaunch_assignments: Vec::new(),
            automation: Default::default(),
            automation_started: std::time::Instant::now(),
            lifecycle: Default::default(),
            widget_commands: Default::default(),
            journal: Journal::default(),
            bound_ports: Vec::new(),
            containers: Vec::new(),
            external_statuses: Vec::new(),
            status_publishers: Default::default(),
            manifest: None,
            project: Default::default(),
        };
        let mut workspaces = self.workspaces.write().await;
        let workspace = workspaces.entry(ws.id).or_insert(ws);
        if !workspace.pane_ids.contains(&pane.id()) {
            workspace.pane_ids.push(pane.id());
            workspace.name = "Live terminals".into();
        }
        drop(workspaces);
        self.panes.write().await.insert(pane.id(), pane);
        self.managed_runner
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
    pub(crate) fn relay_runner_event(&self, event: ServerEvent) {
        self.event_tx.send(event);
    }
}
