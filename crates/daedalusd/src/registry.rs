mod action_calls;
mod action_log;
mod actions;
mod agent_bridge;
pub(crate) mod client_local;
mod panes;
mod persistence;
mod projects;
mod settings_actions;
mod status;
mod widget_actions;
mod widget_runtime;
mod workbench_config;
mod workbench_import;
mod workspace_actions;

use self::panes::DefaultPanes;
use self::persistence::WorkspaceChange;
use crate::isolation;
use crate::journal::Journal;
use crate::manifest;
use crate::pane_actor::PaneHandle;
use crate::persistence::{PersistedRecentProject, PersistedWorkspace, StateStore};
use crate::runtime_monitor::{ActiveMonitorTarget, ComposeObservation, WorkspaceMonitorTarget};
use crate::shell_integration::ShellIntegration;
use crate::supervisor::{IsolationMode, Supervisor};
use crate::workbench::scheduler::WidgetCommands;
use crate::workbench::store::WorkbenchStore;
use crate::worktree::{self, WorktreeError};
use daedalus_proto::{
    ContainerHealth, ExternalStatus, FailureTrace, GitWorkspaceStatus, GitWorktreeInfo, PaneId,
    PaneRole, PaneStatus, PaneSummary, PortMapping, PortSource, ProtoError, ServerEvent,
    WorkspaceId, WorkspaceInfo, WorkspaceManifest,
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
    default_panes: DefaultPanes,
    compose_removed: bool,
    worktree_removed: bool,
    lifecycle: std::sync::Arc<Mutex<()>>,
    widget_commands: Arc<WidgetCommands>,
    journal: Journal,
    bound_ports: Vec<PortMapping>,
    containers: Vec<ContainerHealth>,
    external_statuses: Vec<ExternalStatus>,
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
            default_panes_pending: Some(
                !self.worktree_removed && matches!(self.default_panes, DefaultPanes::Pending(_)),
            ),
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
        }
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

struct WorkspaceCloseOptions {
    compose_down: bool,
    remove_worktree: bool,
    force_remove_worktree: bool,
    persist: bool,
}

type ComposeDown = fn(&Path, &str, &HashMap<String, String>) -> Result<(), String>;

struct WorkspaceCleanupCommands {
    compose_down: ComposeDown,
    remove_worktree: fn(&Path, bool) -> Result<(), WorktreeError>,
}

struct CheckoutUser {
    name: String,
    root_dir: PathBuf,
    canonical_root_dir: Option<PathBuf>,
    registered_checkout_root: Option<PathBuf>,
}

impl CheckoutUser {
    fn uses(&self, checkout: &Path) -> bool {
        self.canonical_root_dir
            .as_deref()
            .into_iter()
            .chain(self.registered_checkout_root.as_deref())
            .any(|root| root.starts_with(checkout))
            || self.root_dir.is_absolute()
                && canonicalize(&self.root_dir).is_ok_and(|root| root.starts_with(checkout))
    }
}

fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(daedalus_proto::strip_windows_verbatim_prefix)
}

impl Default for WorkspaceCleanupCommands {
    fn default() -> Self {
        Self {
            compose_down: isolation::run_compose_down_with_env,
            remove_worktree: worktree::remove_worktree,
        }
    }
}

struct PreparedWorkspaceComponents {
    plan: isolation::IsolationPlan,
    compose_override: Option<isolation::PreparedComposeOverride>,
    git_branch: Option<String>,
    git_status: Option<GitWorkspaceStatus>,
    canonical_root_dir: Option<PathBuf>,
    manifest: Option<WorkspaceManifest>,
    project: daedalus_proto::ProjectInfo,
    external_compose_project: Option<String>,
    compose_project_override: Option<String>,
    caller_overrides_manifest: bool,
}

fn prepare_workspace_components(
    id: WorkspaceId,
    compose_project: String,
    root_dir: &Path,
    slot_index: u16,
    caller_env: HashMap<String, String>,
    reserved_ports: &HashSet<u16>,
) -> std::io::Result<PreparedWorkspaceComponents> {
    // Generated Compose paths must stay with this checkout if its alias moves.
    let canonical_root_dir = std::fs::canonicalize(root_dir)
        .ok()
        .map(daedalus_proto::strip_windows_verbatim_prefix);
    let checkout = canonical_root_dir.as_deref().unwrap_or(root_dir);
    let loaded_manifest = manifest::load_project_manifest(checkout);
    let extra_ports = loaded_manifest
        .as_ref()
        .map(|m| m.extra_ports.as_slice())
        .unwrap_or(&[]);
    let mut merged_env = loaded_manifest
        .as_ref()
        .map(|m| m.env.clone())
        .unwrap_or_default();
    let caller_overrides_manifest = caller_env
        .iter()
        .any(|(key, value)| merged_env.get(key) != Some(value));
    let compose_project_override = caller_env.get(isolation::COMPOSE_PROJECT_NAME_ENV).cloned();
    merged_env.extend(caller_env);
    let external_compose_project = merged_env.get(isolation::COMPOSE_PROJECT_NAME_ENV).cloned();

    let (plan, compose_override) = isolation::plan_workspace_isolation(
        compose_project,
        checkout,
        slot_index,
        &merged_env,
        reserved_ports,
        extra_ports,
        isolation::workspace_compose_override_path(checkout, id),
    )?;
    let (git_status, git_branch) = match worktree::git_workspace_status_and_branch(checkout) {
        Some((status, branch)) => (Some(status), branch),
        None => (None, worktree::current_branch(checkout)),
    };
    let project = daedalus_proto::ProjectInfo {
        repository: worktree::primary_checkout(checkout),
        tools: manifest::detect_tools(checkout, compose_override.is_some()),
    };
    Ok(PreparedWorkspaceComponents {
        project,
        plan,
        compose_override,
        git_branch,
        git_status,
        canonical_root_dir,
        manifest: loaded_manifest.map(|m| m.workspace_manifest),
        external_compose_project,
        compose_project_override,
        caller_overrides_manifest,
    })
}

fn build_workspace_record(
    entry: &PersistedWorkspace,
    prepared: PreparedWorkspaceComponents,
    saved_compose_project: Option<String>,
    registered_checkout_root: Option<PathBuf>,
) -> WorkspaceRecord {
    let reserved_ports: HashSet<u16> = prepared.plan.remapped_ports.values().copied().collect();
    let compose_project_identity = if prepared.external_compose_project.is_some() {
        saved_compose_project
    } else {
        prepared
            .plan
            .compose_project_name
            .clone()
            .or(saved_compose_project)
    };
    let compose_environment = if entry.compose_requires_caller_environment {
        ComposeEnvironment::MissingCallerOverrides
    } else if prepared.caller_overrides_manifest
        && prepared.external_compose_project.is_none()
        && prepared.plan.compose_project_name.is_some()
    {
        ComposeEnvironment::WithCallerOverrides
    } else {
        ComposeEnvironment::Reconstructible
    };
    WorkspaceRecord {
        id: entry.id,
        name: entry.name.clone(),
        root_dir: entry.root_dir.clone(),
        canonical_root_dir: prepared.canonical_root_dir.unwrap_or_else(|| {
            daedalus_proto::strip_windows_verbatim_prefix(entry.root_dir.clone())
        }),
        registered_checkout_root,
        slot_index: prepared.plan.slot_index,
        port_offset: prepared.plan.port_offset,
        compose_project_identity,
        compose_project_name: prepared.plan.compose_project_name,
        external_compose_project: prepared.external_compose_project,
        compose_project_override: prepared.compose_project_override,
        compose_environment,
        pending_compose_override: prepared.compose_override,
        git_branch: prepared.git_branch,
        git_status: prepared.git_status,
        injected_env: prepared.plan.injected_env,
        reserved_ports,
        pane_ids: Vec::new(),
        default_panes: if entry.manual_launch {
            DefaultPanes::Manual
        } else {
            DefaultPanes::Pending(HashSet::new())
        },
        compose_removed: false,
        worktree_removed: false,
        lifecycle: Default::default(),
        widget_commands: Default::default(),
        journal: Journal::default(),
        bound_ports: Vec::new(),
        containers: Vec::new(),
        external_statuses: Vec::new(),
        manifest: prepared.manifest,
        project: prepared.project,
    }
}

pub struct Registry {
    journal_epoch: WorkspaceId,
    action_log: Mutex<action_log::ActionLog>,
    action_calls: action_calls::ActionCalls,
    pub(crate) client_local: client_local::ClientLocal,
    supervisor: Supervisor,
    shell_integration: ShellIntegration,
    event_tx: crate::event_broadcast::EventPublisher,
    state_store: Option<StateStore>,
    agent_bus: crate::agent_bus::Store,
    pub(crate) workbench_store: WorkbenchStore,
    pub(crate) runner_completions: Arc<crate::pane_actor::RunnerCompletions>,
    persist_lock: Arc<Mutex<persistence::PersistenceWriteState>>,
    snapshot_rejected: Arc<AtomicBool>,
    deferred_workspaces: Arc<RwLock<Vec<PersistedWorkspace>>>,
    retired_compose_projects: Arc<RwLock<BTreeSet<String>>>,
    create_lock: Arc<Mutex<()>>,
    recent_projects: Arc<RwLock<Vec<PersistedRecentProject>>>,
    project_setups: Arc<RwLock<projects::ProjectSetupState>>,
    worktrees_dir: std::sync::RwLock<Option<PathBuf>>,
    workspaces: Arc<RwLock<HashMap<WorkspaceId, WorkspaceRecord>>>,
    panes: RwLock<HashMap<PaneId, PaneHandle>>,
}

impl Registry {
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
        let agent_bus =
            crate::agent_bus::Store::new(state_directory.map(|parent| parent.join("agent-bus")));
        Self {
            journal_epoch: WorkspaceId::new(),
            action_log: Mutex::default(),
            action_calls: action_calls::ActionCalls::default(),
            client_local: Default::default(),
            supervisor,
            shell_integration,
            event_tx: crate::event_broadcast::EventPublisher::new(event_tx),
            state_store,
            agent_bus,
            workbench_store: WorkbenchStore::new(workbench_directory),
            runner_completions: Default::default(),
            persist_lock: Arc::new(Mutex::new(persistence::PersistenceWriteState::Unchecked)),
            snapshot_rejected: Default::default(),
            deferred_workspaces: Default::default(),
            retired_compose_projects: Default::default(),
            create_lock: Default::default(),
            recent_projects: Default::default(),
            project_setups: Default::default(),
            worktrees_dir: std::sync::RwLock::new(None),
            workspaces: Default::default(),
            panes: RwLock::new(HashMap::new()),
        }
    }

    pub fn set_worktrees_dir(&self, dir: PathBuf) {
        if let Ok(mut guard) = self.worktrees_dir.write() {
            *guard = Some(dir);
        }
    }

    fn worktrees_base_dir(&self) -> PathBuf {
        if let Ok(guard) = self.worktrees_dir.read()
            && let Some(dir) = guard.as_ref()
        {
            return dir.clone();
        }
        worktree::default_worktrees_dir()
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
        browser: bool,
        command: daedalus_proto::actions_v2::client_local::ClientCommand,
    ) -> Result<daedalus_proto::actions_v2::client_local::ClientReply, ProtoError> {
        use daedalus_proto::actions_v2::client_local::ClientCommand;
        if matches!(command, ClientCommand::Finish { .. }) {
            // Publish the result and its redacted event without yielding between them.
            let mut log = self.action_log.lock().await;
            let (reply, event) = self.client_local.command(owner, browser, command)?;
            if let Some((action, origin)) = event {
                log.record(None, action, origin);
            }
            return Ok(reply);
        }
        self.client_local
            .command(owner, browser, command)
            .map(|(reply, _)| reply)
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

    pub async fn create_workspace(
        &self,
        name: String,
        root_dir: PathBuf,
        env: HashMap<String, String>,
    ) -> Result<WorkspaceInfo, ProtoError> {
        self.create_workspace_with_mode(name, root_dir, env, false)
            .await
    }

    pub(crate) async fn create_workspace_with_mode(
        &self,
        name: String,
        root_dir: PathBuf,
        env: HashMap<String, String>,
        manual_launch: bool,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let create_guard = self.create_lock.lock().await;
        let mut info = self
            .register_workspace(name, root_dir, env, manual_launch)
            .await?;
        drop(create_guard);
        self.attach_project_setup(&mut info).await;
        Ok(info)
    }

    /// Registers the workspace while the caller holds `create_lock`.
    async fn register_workspace(
        &self,
        name: String,
        root_dir: PathBuf,
        env: HashMap<String, String>,
        manual_launch: bool,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let root_dir =
            std::path::absolute(root_dir).map_err(|err| ProtoError::IoError(err.to_string()))?;
        let deferred = self.find_deferred_workspace(&root_dir).await;
        let record = self
            .prepare_workspace_record(name, root_dir, env, manual_launch, deferred)
            .await?;
        self.publish_workspace(record).await
    }

    fn available_slot(used_slots: &HashSet<u16>, preferred: Option<u16>) -> Option<u16> {
        preferred
            .filter(|slot| !used_slots.contains(slot))
            .or_else(|| (0..=u16::MAX).find(|slot| !used_slots.contains(slot)))
    }

    /// Allocates a slot and prepares runtime settings without exposing the workspace.
    /// The caller holds `create_lock` until it publishes or drops the record.
    async fn prepare_workspace_record(
        &self,
        name: String,
        root_dir: PathBuf,
        env: HashMap<String, String>,
        manual_launch: bool,
        deferred: Option<PersistedWorkspace>,
    ) -> Result<WorkspaceRecord, ProtoError> {
        let root_dir =
            std::path::absolute(root_dir).map_err(|err| ProtoError::IoError(err.to_string()))?;
        if !root_dir.is_dir() {
            return Err(ProtoError::InvalidRequest(format!(
                "root_dir does not exist or is not a directory: {}",
                root_dir.display()
            )));
        }

        let (slot_index, reserved_ports, reserved_compose_projects) = {
            let ws_map = self.workspaces.read().await;
            let pending = self.deferred_workspaces.read().await;
            let used_slots: HashSet<u16> = ws_map
                .values()
                .map(|ws| ws.slot_index)
                .chain(
                    pending
                        .iter()
                        .filter(|entry| {
                            entry.root_dir.is_absolute()
                                && deferred.as_ref().is_none_or(|retry| retry.id != entry.id)
                        })
                        .map(|entry| entry.slot_index),
                )
                .collect();
            let slot_index =
                Self::available_slot(&used_slots, deferred.as_ref().map(|entry| entry.slot_index))
                    .ok_or_else(|| {
                        ProtoError::Internal("no workspace slots available".to_string())
                    })?;
            let reserved_ports: HashSet<u16> = ws_map
                .values()
                .flat_map(|ws| ws.reserved_ports.iter().copied())
                .collect();
            let retired = self.retired_compose_projects.read().await;
            let reserved_compose_projects = ws_map
                .values()
                .filter_map(|record| record.compose_project_identity.as_ref())
                .chain(
                    pending
                        .iter()
                        .filter(|entry| deferred.as_ref().is_none_or(|retry| retry.id != entry.id))
                        .filter_map(|entry| entry.compose_project_name.as_ref()),
                )
                .chain(retired.iter())
                .cloned()
                .collect();
            (slot_index, reserved_ports, reserved_compose_projects)
        };

        let new_registration = deferred.is_none();
        let mut entry = deferred.unwrap_or_else(|| PersistedWorkspace {
            id: WorkspaceId::new(),
            name,
            root_dir,
            registered_checkout_root: None,
            awaiting_checkout_target: false,
            slot_index,
            manual_launch,
            agent_preset: None,
            compose_project_name: None,
            compose_project_override: None,
            compose_requires_caller_environment: false,
        });
        entry.slot_index = slot_index;
        Self::prepare_registered_workspace(
            &entry,
            env,
            reserved_ports,
            &reserved_compose_projects,
            new_registration,
        )
        .await
    }

    async fn prepare_registered_workspace(
        entry: &PersistedWorkspace,
        mut env: HashMap<String, String>,
        reserved_ports: HashSet<u16>,
        reserved_compose_projects: &HashSet<String>,
        new_registration: bool,
    ) -> Result<WorkspaceRecord, ProtoError> {
        let id = entry.id;
        let root_dir = entry.root_dir.clone();
        let slot_index = entry.slot_index;
        let preferred = entry
            .compose_project_name
            .clone()
            .unwrap_or_else(|| isolation::sanitize_compose_project(&entry.name, slot_index));
        let compose_project =
            isolation::available_compose_project(preferred, id, reserved_compose_projects);
        let saved_compose_project = entry
            .compose_project_name
            .is_some()
            .then(|| compose_project.clone());
        if let Some(project) = &entry.compose_project_override {
            env.entry(isolation::COMPOSE_PROJECT_NAME_ENV.to_string())
                .or_insert_with(|| project.clone());
        }
        let expected_checkout = entry.awaiting_registered_checkout().map(Path::to_path_buf);
        let prepared = tokio::task::spawn_blocking(move || {
            let check_checkout = |current: Option<&Path>| {
                if expected_checkout
                    .as_deref()
                    .is_some_and(|expected| Some(expected) != current)
                {
                    Err(ProtoError::InvalidRequest(format!(
                        "The registered workspace checkout target changed: {}",
                        root_dir.display()
                    )))
                } else {
                    Ok(())
                }
            };
            if expected_checkout.is_some() {
                let current = std::fs::canonicalize(&root_dir)
                    .map(daedalus_proto::strip_windows_verbatim_prefix);
                check_checkout(current.as_deref().ok())?;
            }
            let prepared = prepare_workspace_components(
                id,
                compose_project,
                &root_dir,
                slot_index,
                env,
                &reserved_ports,
            )
            .map_err(|error| ProtoError::IoError(error.to_string()))?;
            check_checkout(prepared.canonical_root_dir.as_deref())?;
            Ok::<_, ProtoError>(prepared)
        })
        .await
        .map_err(|error| {
            ProtoError::Internal(format!("workspace preparation task failed: {error}"))
        })??;

        let registered_checkout_root = entry.registered_checkout_root.clone().or_else(|| {
            let canonical = prepared.canonical_root_dir.as_ref()?;
            if new_registration {
                return Some(canonical.clone());
            }
            // A legacy entry can only identify its registration target if its
            // persisted path already names the canonical checkout directly.
            let lexical = daedalus_proto::strip_windows_verbatim_prefix(
                entry.root_dir.components().collect(),
            );
            (lexical.is_absolute() && &lexical == canonical).then(|| canonical.clone())
        });
        Ok(build_workspace_record(
            entry,
            prepared,
            saved_compose_project,
            registered_checkout_root,
        ))
    }

    async fn publish_workspace(
        &self,
        record: WorkspaceRecord,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let info = {
            let reserved = self.retired_compose_projects.read().await;
            record.to_info(Vec::new(), &reserved)
        };
        self.commit_workspace_change(WorkspaceChange::Register(Box::new(record)))
            .await?;
        Ok(info)
    }

    pub async fn discover_worktrees(
        &self,
        repo_dir: PathBuf,
    ) -> Result<Vec<GitWorktreeInfo>, ProtoError> {
        if !repo_dir.is_dir() {
            return Err(ProtoError::InvalidRequest(format!(
                "repo_dir does not exist or is not a directory: {}",
                repo_dir.display()
            )));
        }

        tokio::task::spawn_blocking(move || worktree::discover_worktrees(&repo_dir))
            .await
            .map_err(|e| ProtoError::Internal(format!("worktree discovery task failed: {e}")))?
            .map_err(ProtoError::InvalidRequest)
    }

    pub async fn create_worktree_workspace(
        &self,
        repo_dir: PathBuf,
        branch: String,
        create_branch: bool,
        env: HashMap<String, String>,
    ) -> Result<WorkspaceInfo, ProtoError> {
        if !repo_dir.is_dir() {
            return Err(ProtoError::InvalidRequest(format!(
                "repo_dir does not exist or is not a directory: {}",
                repo_dir.display()
            )));
        }

        let base_dir = self.worktrees_base_dir();
        let branch_clone = branch.clone();
        let wt = tokio::task::spawn_blocking(move || {
            worktree::create_worktree_for_registration(
                &repo_dir,
                &branch_clone,
                create_branch,
                &base_dir,
            )
        })
        .await
        .map_err(|e| ProtoError::Internal(format!("worktree creation task failed: {e}")))?
        .map_err(ProtoError::InvalidRequest)?;

        let path = wt.info.path.clone();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| wt.info.branch.clone())
            .unwrap_or(branch);

        // Git hooks can run while other workspace requests proceed. Serialize registration
        // and rollback from here, and check whether a request already claimed this checkout.
        let create_guard = self.create_lock.clone().lock_owned().await;
        let mut info = match self
            .register_workspace(name, path.clone(), env, false)
            .await
        {
            Ok(info) => info,
            Err(error) => {
                let users = self.checkout_users(None).await;
                let cleanup = tokio::task::spawn_blocking(move || {
                    // The blocking rollback can outlive its requester.
                    let _create_guard = create_guard;
                    if let Some(workspace) =
                        users.iter().find(|user| user.uses(&wt.canonical_target))
                    {
                        return Err(format!(
                            "workspace {:?} is using the checkout",
                            workspace.name
                        ));
                    }
                    wt.rollback()
                });
                let cleanup_error = match cleanup.await {
                    Ok(Ok(())) => return Err(error),
                    Ok(Err(reason)) => reason,
                    Err(task_error) => task_error.to_string(),
                };
                return Err(ProtoError::IoError(format!(
                    "{error}. Worktree cleanup at {} failed: {cleanup_error}. Inspect the checkout and branch with git worktree list before retrying.",
                    path.display()
                )));
            }
        };
        drop(create_guard);
        self.attach_project_setup(&mut info).await;
        Ok(info)
    }

    pub async fn list_workspaces(&self) -> Vec<WorkspaceInfo> {
        let mut snapshot: Vec<(WorkspaceInfo, Vec<PaneHandle>)> = {
            let ws_map = self.workspaces.read().await;
            let pane_map = self.panes.read().await;
            let reserved = self.retired_compose_projects.read().await;
            ws_map
                .values()
                .map(|ws| ws.snapshot_handles(&pane_map, &reserved))
                .collect()
        };

        snapshot.sort_by_key(|(info, _)| info.slot_index);

        let mut out = Vec::with_capacity(snapshot.len());
        for (info, handles) in snapshot {
            let mut info = Self::with_pane_summaries(info, handles).await;
            self.attach_project_setup(&mut info).await;
            out.push(info);
        }
        out
    }

    pub async fn workspace_for_directory(
        &self,
        root_dir: PathBuf,
    ) -> Result<WorkspaceInfo, ProtoError> {
        let canonical = Self::canonicalize_target(None, Some(&root_dir)).await;
        let (info, handles) = {
            let workspaces = self.workspaces.read().await;
            let id = Self::resolve_workspace_in_map(
                &workspaces,
                None,
                Some(&root_dir),
                canonical.as_deref(),
            )?;
            let ws = &workspaces[&id];
            let panes = self.panes.read().await;
            let reserved = self.retired_compose_projects.read().await;
            ws.snapshot_handles(&panes, &reserved)
        };
        let mut info = Self::with_pane_summaries(info, handles).await;
        self.attach_project_setup(&mut info).await;
        Ok(info)
    }

    async fn with_pane_summaries(
        mut info: WorkspaceInfo,
        handles: Vec<PaneHandle>,
    ) -> WorkspaceInfo {
        for handle in handles {
            if let Ok(summary) = handle.summary().await {
                info.panes.push(summary);
            }
        }
        info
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

    /// The caller holds the creation lock until cleanup finishes.
    async fn checkout_users(&self, excluding: Option<WorkspaceId>) -> Vec<CheckoutUser> {
        let workspaces = self.workspaces.read().await;
        let deferred = self.deferred_workspaces.read().await;
        workspaces
            .values()
            .filter(|record| Some(record.id) != excluding)
            .map(|record| CheckoutUser {
                name: record.name.clone(),
                root_dir: record.root_dir.clone(),
                canonical_root_dir: Some(record.canonical_root_dir.clone()),
                registered_checkout_root: record.registered_checkout_root.clone(),
            })
            .chain(
                deferred
                    .iter()
                    .filter(|record| Some(record.id) != excluding)
                    .map(|record| CheckoutUser {
                        name: record.name.clone(),
                        root_dir: record.root_dir.clone(),
                        canonical_root_dir: None,
                        registered_checkout_root: record.registered_checkout_root.clone(),
                    }),
            )
            .collect()
    }

    pub async fn close_workspace(
        &self,
        workspace_id: WorkspaceId,
        compose_down: bool,
        remove_worktree: bool,
        force_remove_worktree: bool,
    ) -> Result<(), ProtoError> {
        self.close_workspace_tracked(
            workspace_id,
            compose_down,
            remove_worktree,
            force_remove_worktree,
        )
        .await
        .0
    }

    pub(crate) async fn close_workspace_tracked(
        &self,
        workspace_id: WorkspaceId,
        compose_down: bool,
        remove_worktree: bool,
        force_remove_worktree: bool,
    ) -> (Result<(), ProtoError>, bool) {
        let mut committed = false;
        let result = self
            .close_workspace_internal(
                workspace_id,
                WorkspaceCloseOptions {
                    compose_down,
                    remove_worktree,
                    force_remove_worktree,
                    persist: true,
                },
                WorkspaceCleanupCommands::default(),
                &mut committed,
            )
            .await;
        (result, committed)
    }

    async fn close_workspace_internal(
        &self,
        workspace_id: WorkspaceId,
        options: WorkspaceCloseOptions,
        commands: WorkspaceCleanupCommands,
        committed: &mut bool,
    ) -> Result<(), ProtoError> {
        let WorkspaceCloseOptions {
            compose_down,
            remove_worktree,
            force_remove_worktree,
            persist,
        } = options;
        let create_guard = if remove_worktree || compose_down {
            Some(self.create_lock.clone().lock_owned().await)
        } else {
            None
        };
        let lifecycle = self.lock_workspace_lifecycle(workspace_id).await?;
        let (root_dir, registered_root, project, remove_worktree) = {
            let workspaces = self.workspaces.read().await;
            let ws = workspaces
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let project = if compose_down {
                let reserved = self.retired_compose_projects.read().await;
                ws.compose_teardown_project(&reserved)?
                    .map(|project| (project, ws.injected_env.clone()))
            } else {
                None
            };
            (
                ws.root_dir.clone(),
                ws.registered_checkout_root.clone(),
                project,
                remove_worktree && !ws.worktree_removed,
            )
        };
        let cleanup_root = if remove_worktree || project.is_some() {
            self.validate_cleanup_root(
                workspace_id,
                root_dir,
                registered_root,
                remove_worktree.then_some(force_remove_worktree),
            )
            .await?
        } else {
            root_dir
        };

        // Keep the workspace and its slot reserved until cleanup succeeds. On failure,
        // clients can inspect the remaining record and retry with the same workspace ID.
        let handles: Vec<_> = {
            let mut workspaces = self.workspaces.write().await;
            let ws = workspaces
                .get_mut(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let mut panes = self.panes.write().await;
            let handles: Vec<_> = ws
                .pane_ids
                .drain(..)
                .filter_map(|id| panes.remove(&id))
                .collect();
            if persist {
                ws.default_panes.record_drained(&handles);
            }
            handles
        };
        let had_panes = !handles.is_empty();
        *committed = had_panes;
        for handle in handles {
            self.stop_workspace_pane(&handle).await;
        }

        let (create_guard, _lifecycle) = if project.is_some() || remove_worktree {
            let workspaces = self.workspaces.clone();
            let (result, cleaned, guards) = tokio::task::spawn_blocking(move || {
                // Hold both guards if the blocking operation outlives its caller.
                let mut cleaned = false;
                let result = (|| {
                    if let Some((project, environment)) = project {
                        (commands.compose_down)(&cleanup_root, &project, &environment).map_err(|error| {
                            ProtoError::IoError(format!(
                                "panes stopped; workspace retained for retry after Compose teardown failed: {error}"
                            ))
                        })?;
                        // Record each completed step before attempting another side effect.
                        if let Some(ws) = workspaces.blocking_write().get_mut(&workspace_id) {
                            ws.compose_removed = true;
                        }
                        cleaned = true;
                    }
                    if remove_worktree {
                        (commands.remove_worktree)(&cleanup_root, force_remove_worktree)
                            .map_err(map_worktree_error)?;
                        if let Some(ws) = workspaces.blocking_write().get_mut(&workspace_id) {
                            ws.worktree_removed = true;
                        }
                        cleaned = true;
                    }
                    Ok(())
                })();
                (result, cleaned, (create_guard, lifecycle))
            })
            .await
            .map_err(|error| {
                if *committed {
                    self.notify_membership();
                }
                ProtoError::Internal(format!("workspace cleanup task failed: {error}"))
            })?;
            *committed |= cleaned;
            if let Err(error) = result {
                if *committed {
                    self.notify_membership();
                }
                return Err(error);
            }
            guards
        } else {
            (create_guard, lifecycle)
        };
        // Cleanup has recorded its effects. Other registrations can proceed
        // while this workspace publishes its close and evicts cached state.
        drop(create_guard);

        if persist {
            if let Err(error) = self
                .commit_workspace_change(WorkspaceChange::Close(workspace_id))
                .await
            {
                if *committed {
                    self.notify_membership();
                    return Err(ProtoError::IoError(format!(
                        "Workspace cleanup completed and the registration was retained for retry. {error}"
                    )));
                }
                return Err(error);
            }
        } else {
            let workspace = self.workspaces.write().await.remove(&workspace_id);
            if let Some(workspace) = workspace {
                workspace.widget_commands.close();
                let store = self.workbench_store.clone();
                let _ =
                    tokio::task::spawn_blocking(move || store.evict_workspace(workspace_id)).await;
            }
            self.project_setups
                .write()
                .await
                .forget_workspace(workspace_id);
            self.notify_membership();
        }
        *committed = true;
        Ok(())
    }

    async fn validate_cleanup_root(
        &self,
        id: WorkspaceId,
        root_dir: PathBuf,
        registered_root: Option<PathBuf>,
        force_worktree_removal: Option<bool>,
    ) -> Result<PathBuf, ProtoError> {
        let advice = if force_worktree_removal.is_some() {
            "Close without removing the worktree."
        } else {
            "Close without Compose teardown."
        };
        let Some(registered_root) = registered_root else {
            return Err(ProtoError::InvalidRequest(format!(
                "Workspace has no recorded checkout target. {advice} Reopen the workspace to register its current directory."
            )));
        };
        let siblings = if force_worktree_removal.is_some() {
            self.checkout_users(Some(id)).await
        } else {
            Vec::new()
        };
        tokio::task::spawn_blocking(move || {
            let target = canonicalize(&root_dir).map_err(|error| {
                if force_worktree_removal.is_some() {
                    map_worktree_error(WorktreeError::NotAWorktree(root_dir))
                } else {
                    ProtoError::InvalidRequest(format!(
                        "Cannot resolve the workspace directory for Compose teardown: {error}. {advice}"
                    ))
                }
            })?;
            if target != registered_root {
                return Err(ProtoError::InvalidRequest(format!(
                    "Workspace checkout target changed since registration. {advice}"
                )));
            }
            if let Some(force) = force_worktree_removal {
                if let Some(sibling) = siblings.iter().find(|sibling| sibling.uses(&target)) {
                    return Err(ProtoError::InvalidRequest(format!(
                        "Workspace {:?} also uses this checkout. Close without removing the worktree.",
                        sibling.name
                    )));
                }
                worktree::validate_worktree_removal(&target, force).map_err(map_worktree_error)?;
            }
            Ok(target)
        })
        .await
        .map_err(|error| ProtoError::Internal(format!("workspace cleanup validation task failed: {error}")))?
    }

    /// Closes all active workspaces and their PTY panes during daemon shutdown
    /// without clearing persisted `state.json`.
    pub async fn close_all(&self) {
        let ws_ids: Vec<WorkspaceId> = self.workspaces.read().await.keys().copied().collect();
        for id in ws_ids {
            let _ = self
                .close_workspace_internal(
                    id,
                    WorkspaceCloseOptions {
                        compose_down: false,
                        remove_worktree: false,
                        force_remove_worktree: false,
                        persist: false,
                    },
                    WorkspaceCleanupCommands::default(),
                    &mut false,
                )
                .await;
        }
    }

    async fn canonicalize_target(
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        match (workspace_id, root_dir) {
            (None, Some(dir)) => {
                let dir_clone = dir.to_path_buf();
                tokio::task::spawn_blocking(move || {
                    std::fs::canonicalize(&dir_clone)
                        .ok()
                        .map(daedalus_proto::strip_windows_verbatim_prefix)
                })
                .await
                .ok()
                .flatten()
            }
            _ => None,
        }
    }

    fn resolve_workspace_in_map(
        ws_map: &HashMap<WorkspaceId, WorkspaceRecord>,
        workspace_id: Option<WorkspaceId>,
        root_dir: Option<&Path>,
        canonical_target: Option<&Path>,
    ) -> Result<WorkspaceId, ProtoError> {
        if let Some(id) = workspace_id {
            if !ws_map.contains_key(&id) {
                return Err(ProtoError::WorkspaceNotFound(id));
            }
            Ok(id)
        } else if let Some(target_dir) = root_dir {
            find_longest_prefix_workspace(ws_map, target_dir, canonical_target).ok_or_else(|| {
                ProtoError::InvalidRequest(format!(
                    "no workspace matches root_dir: {}",
                    target_dir.display()
                ))
            })
        } else {
            Err(ProtoError::InvalidRequest(
                "either workspace_id or root_dir must be provided".to_string(),
            ))
        }
    }

    pub async fn preview_image(
        &self,
        id: WorkspaceId,
        path: String,
    ) -> Result<daedalus_proto::rpc::ImagePreview, ProtoError> {
        let root = self
            .workspaces
            .read()
            .await
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?
            .canonical_root_dir
            .clone();
        tokio::task::spawn_blocking(move || crate::preview::load(&root, &path))
            .await
            .map_err(|e| ProtoError::Internal(e.to_string()))?
    }

    /// Sends a manifest action to the first live pane with its target role.
    pub async fn run_workspace_action(
        &self,
        workspace_id: WorkspaceId,
        action_id: &str,
    ) -> Result<(), ProtoError> {
        let (action, candidates) = {
            let ws_map = self.workspaces.read().await;
            let pane_map = self.panes.read().await;
            let ws = ws_map
                .get(&workspace_id)
                .ok_or(ProtoError::WorkspaceNotFound(workspace_id))?;
            let action = ws
                .manifest
                .as_ref()
                .and_then(|m| m.actions.iter().find(|a| a.id == action_id))
                .cloned()
                .ok_or_else(|| {
                    ProtoError::InvalidRequest(format!("unknown action '{action_id}'"))
                })?;
            let candidates = ws
                .pane_ids
                .iter()
                .filter_map(|pid| pane_map.get(pid))
                .filter(|handle| handle.role() == action.target)
                .cloned()
                .collect::<Vec<_>>();
            (action, candidates)
        };
        if candidates.is_empty() {
            return Err(ProtoError::InvalidRequest(format!(
                "no {} pane in workspace",
                action.target
            )));
        }
        let pane_handle = Self::first_live_action_pane(candidates)
            .await
            .ok_or_else(|| {
                ProtoError::InvalidRequest(format!("no live {} pane in workspace", action.target))
            })?;

        let mut data = action.command.into_bytes();
        if action.target == PaneRole::Agent {
            return pane_handle.paste_and_submit(data).await;
        }
        #[cfg(windows)]
        data.extend_from_slice(b"\r\n");
        #[cfg(not(windows))]
        data.push(b'\n');
        pane_handle.send_input(data).await
    }

    async fn first_live_action_pane(candidates: Vec<PaneHandle>) -> Option<PaneHandle> {
        for handle in candidates {
            if let Ok(summary) = handle.summary().await
                && !matches!(summary.status, PaneStatus::Exited { .. })
            {
                return Some(handle);
            }
        }
        None
    }

    pub async fn get_failure_trace(
        &self,
        pane_id: PaneId,
    ) -> Result<Option<FailureTrace>, ProtoError> {
        let handle = self.get_pane(pane_id).await?;
        let Some(mut trace) = handle.failure_trace().await? else {
            return Ok(None);
        };

        let checkout_root = self
            .workspaces
            .read()
            .await
            .get(&handle.workspace_id())
            .map(|ws| {
                ws.registered_checkout_root
                    .as_ref()
                    .unwrap_or(&ws.canonical_root_dir)
                    .clone()
            });
        let captured_dir = trace.cwd.clone();
        if let Some(root) = checkout_root
            && let Ok((git_branch, git_diff_stat)) = tokio::task::spawn_blocking(move || {
                worktree::workspace_git_failure_context(&root, captured_dir.as_deref())
            })
            .await
        {
            trace.git_branch = git_branch;
            trace.git_diff_stat = git_diff_stat;
        }

        trace.runner_assignment = handle
            .assignment()
            .filter(|assignment| assignment.role == PaneRole::Runner)
            .cloned();

        Ok(Some(trace))
    }

    pub async fn monitor_targets(&self) -> Vec<WorkspaceMonitorTarget> {
        self.monitor_targets_with_roots()
            .await
            .into_iter()
            .map(|target| target.snapshot)
            .collect()
    }

    pub(crate) async fn monitor_targets_with_roots(&self) -> Vec<ActiveMonitorTarget> {
        let ws_map = self.workspaces.read().await;
        let pane_map = self.panes.read().await;
        ws_map
            .values()
            .map(|ws| {
                let monitor_roots: Vec<_> = ws
                    .pane_ids
                    .iter()
                    .filter_map(|pid| pane_map.get(pid))
                    .filter_map(PaneHandle::monitor_root)
                    .collect();
                let root_pids = monitor_roots
                    .iter()
                    .filter_map(|root| root.live_pid())
                    .collect();
                ActiveMonitorTarget {
                    snapshot: WorkspaceMonitorTarget {
                        workspace_id: ws.id,
                        root_dir: ws.root_dir.clone(),
                        compose_project_name: ws.compose_project_name.clone(),
                        root_pids,
                    },
                    monitor_roots,
                }
            })
            .collect()
    }

    pub(crate) async fn git_monitor_targets(&self) -> HashMap<WorkspaceId, PathBuf> {
        self.workspaces
            .read()
            .await
            .values()
            .map(|workspace| (workspace.id, workspace.root_dir.clone()))
            .collect()
    }

    pub(crate) async fn update_local_ports(
        &self,
        workspace_id: WorkspaceId,
        local_ports: Vec<PortMapping>,
    ) -> bool {
        self.apply_runtime_observation(workspace_id, |ws| {
            let mut bound_ports: Vec<_> = ws
                .bound_ports
                .iter()
                .filter(|port| port.source == PortSource::Docker)
                .cloned()
                .collect();
            bound_ports.extend(local_ports);
            Some(RuntimeObservation {
                bound_ports,
                containers: ws.containers.clone(),
                git_status: ws.git_status,
                git_branch: ws.git_branch.clone(),
            })
        })
        .await
    }

    pub(crate) async fn update_git_observation(
        &self,
        workspace_id: WorkspaceId,
        root: &Path,
        (git_status, git_branch): crate::runtime_monitor::GitSample,
    ) -> bool {
        self.apply_runtime_observation(workspace_id, |ws| {
            (ws.root_dir == root).then(|| RuntimeObservation {
                bound_ports: ws.bound_ports.clone(),
                containers: ws.containers.clone(),
                git_status,
                git_branch,
            })
        })
        .await
    }

    pub(crate) async fn compose_monitor_targets(&self) -> HashMap<WorkspaceId, String> {
        self.workspaces
            .read()
            .await
            .values()
            .filter_map(|workspace| Some((workspace.id, workspace.compose_project_name.clone()?)))
            .collect()
    }

    pub async fn update_workspace_runtime(
        &self,
        workspace_id: WorkspaceId,
        bound_ports: Vec<PortMapping>,
        containers: Vec<ContainerHealth>,
        git_status: Option<GitWorkspaceStatus>,
        git_branch: Option<String>,
    ) -> bool {
        self.update_runtime_observations(
            workspace_id,
            Some((containers, bound_ports)),
            Vec::new(),
            git_status,
            git_branch,
        )
        .await
    }

    /// An unavailable Docker sample retains the last Docker observations. The
    /// local sample is independent and replaces the last local ports.
    pub(crate) async fn update_runtime_observations(
        &self,
        workspace_id: WorkspaceId,
        compose: Option<ComposeObservation>,
        local_ports: Vec<PortMapping>,
        git_status: Option<GitWorkspaceStatus>,
        git_branch: Option<String>,
    ) -> bool {
        self.apply_runtime_observation(workspace_id, |ws| {
            let (containers, mut bound_ports) = compose.unwrap_or_else(|| {
                let docker_ports = ws
                    .bound_ports
                    .iter()
                    .filter(|port| port.source == PortSource::Docker)
                    .cloned()
                    .collect();
                (ws.containers.clone(), docker_ports)
            });
            bound_ports.extend(local_ports);
            Some(RuntimeObservation {
                bound_ports,
                containers,
                git_status,
                git_branch,
            })
        })
        .await
    }

    /// Merge a completed Compose poll with the latest local sample if its
    /// workspace still owns the project that was queried.
    pub(crate) async fn update_compose_observation(
        &self,
        workspace_id: WorkspaceId,
        project: &str,
        (containers, mut bound_ports): ComposeObservation,
    ) -> bool {
        self.apply_runtime_observation(workspace_id, |ws| {
            if ws.compose_project_name.as_deref() != Some(project) {
                return None;
            }
            bound_ports.extend(
                ws.bound_ports
                    .iter()
                    .filter(|port| port.source != PortSource::Docker)
                    .cloned(),
            );
            Some(RuntimeObservation {
                bound_ports,
                containers,
                git_status: ws.git_status,
                git_branch: ws.git_branch.clone(),
            })
        })
        .await
    }

    async fn apply_runtime_observation(
        &self,
        workspace_id: WorkspaceId,
        observe: impl FnOnce(&WorkspaceRecord) -> Option<RuntimeObservation>,
    ) -> bool {
        let mut ws_map = self.workspaces.write().await;
        let Some(ws) = ws_map.get_mut(&workspace_id) else {
            return false;
        };
        let Some(RuntimeObservation {
            bound_ports,
            containers,
            git_status,
            git_branch,
        }) = observe(ws)
        else {
            return false;
        };
        if ws.bound_ports == bound_ports
            && ws.containers == containers
            && ws.git_status == git_status
            && ws.git_branch == git_branch
        {
            return false;
        }

        // Publish in merge order so a delayed local or Docker event cannot
        // overwrite a more recent snapshot in subscribed clients.
        let mut action_log = self.action_log.lock().await;
        use daedalus_proto::ActivityKind;
        if ws.bound_ports != bound_ports {
            ws.journal.record(ActivityKind::Ports {
                bound: bound_ports.len(),
            });
        }
        if ws.containers != containers {
            ws.journal.record(ActivityKind::Containers {
                total: containers.len(),
                unhealthy: containers
                    .iter()
                    .filter(|c| c.health.as_deref() == Some("unhealthy"))
                    .count(),
            });
        }
        if ws.git_status != git_status || ws.git_branch != git_branch {
            ws.journal.record(ActivityKind::Git);
        }
        ws.bound_ports = bound_ports.clone();
        ws.containers = containers.clone();
        ws.git_status = git_status;
        ws.git_branch = git_branch.clone();
        action_log.record_runtime_update(workspace_id);
        let _ = self.event_tx.send(ServerEvent::WorkspaceRuntimeUpdated {
            workspace_id,
            bound_ports,
            containers,
            git_status,
            git_branch,
        });
        true
    }
}

struct RuntimeObservation {
    bound_ports: Vec<PortMapping>,
    containers: Vec<ContainerHealth>,
    git_status: Option<GitWorkspaceStatus>,
    git_branch: Option<String>,
}

fn map_worktree_error(err: WorktreeError) -> ProtoError {
    match err {
        WorktreeError::PrimaryCheckout(_)
        | WorktreeError::NotAWorktree(_)
        | WorktreeError::LockedWorktree(_)
        | WorktreeError::DirtyWorktree(_) => ProtoError::InvalidRequest(err.to_string()),
        WorktreeError::GitFailed(_) => ProtoError::Internal(err.to_string()),
    }
}

fn find_longest_prefix_workspace(
    ws_map: &HashMap<WorkspaceId, WorkspaceRecord>,
    target_dir: &Path,
    canonical_target: Option<&Path>,
) -> Option<WorkspaceId> {
    ws_map
        .values()
        .filter_map(|ws| {
            // Compare both paths in the same namespace. A raw prefix can point to a
            // different workspace when the target contains a symlink or `..`.
            let (target, root) = match canonical_target {
                Some(target) => (target, &ws.canonical_root_dir),
                None => (target_dir, &ws.root_dir),
            };
            target.starts_with(root).then(|| {
                (
                    root.components().count(),
                    std::cmp::Reverse(ws.slot_index),
                    ws.id,
                )
            })
        })
        .max_by_key(|(depth, slot, _)| (*depth, *slot))
        .map(|(_, _, id)| id)
}

#[cfg(test)]
mod tests {
    mod agent_availability;

    use super::*;
    use daedalus_proto::PortSource;
    use daedalus_proto::StatusLevel;
    use std::time::Duration;
    use tempfile::TempDir;

    fn test_supervisor() -> Supervisor {
        #[cfg(windows)]
        {
            Supervisor::with_mode(IsolationMode::WindowsProcessTree)
        }
        #[cfg(not(windows))]
        {
            Supervisor::with_mode(IsolationMode::PgidFallback)
        }
    }

    fn interactive_shell_command() -> Vec<String> {
        #[cfg(unix)]
        {
            vec!["/bin/sh".to_string()]
        }
        #[cfg(windows)]
        {
            vec!["cmd.exe".to_string(), "/Q".to_string()]
        }
    }

    fn exit_code_command(code: i32) -> Vec<String> {
        #[cfg(unix)]
        {
            vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                format!("exit {code}"),
            ]
        }
        #[cfg(windows)]
        {
            vec![
                "cmd.exe".to_string(),
                "/C".to_string(),
                "exit".to_string(),
                code.to_string(),
            ]
        }
    }

    fn sleep_5s_command() -> Vec<String> {
        #[cfg(unix)]
        {
            vec![
                "/bin/sh".to_string(),
                "-c".to_string(),
                "sleep 5".to_string(),
            ]
        }
        #[cfg(windows)]
        {
            vec![
                "ping.exe".to_string(),
                "-n".to_string(),
                "6".to_string(),
                "127.0.0.1".to_string(),
            ]
        }
    }

    fn test_registry(runtime_dir: &std::path::Path) -> Registry {
        let supervisor = test_supervisor();
        let shell_integration = ShellIntegration::prepare(runtime_dir).unwrap();
        let (event_tx, _) = broadcast::channel(256);
        Registry::new(supervisor, shell_integration, event_tx)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pane_shell_bootstrap_preserves_effective_zsh_and_fish_paths() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new().unwrap();
        let registry = test_registry(tmp.path());
        let workspace = registry
            .create_workspace(
                "Shell fixture".into(),
                tmp.path().to_path_buf(),
                HashMap::from([
                    ("ZDOTDIR".into(), "/workspace/zsh".into()),
                    (
                        "XDG_DATA_DIRS".into(),
                        "/workspace/fish:/shared/fish".into(),
                    ),
                ]),
            )
            .await
            .unwrap();

        for (shell, variable, values, script) in [
            (
                "zsh",
                "ZDOTDIR",
                ["/workspace/zsh", "/pane/zsh"],
                r#"{ printf '%s\n' "$DAEDALUS_ORIG_ZDOTDIR"; printf '%s\n' "$ZDOTDIR"; }"#,
            ),
            (
                "fish",
                "XDG_DATA_DIRS",
                ["/workspace/fish:/shared/fish", "/pane/fish"],
                r#"printf '%s\n' "$XDG_DATA_DIRS""#,
            ),
        ] {
            let executable = tmp.path().join(shell);
            std::fs::write(&executable, format!("#!/bin/sh\n{script} > \"$DAEDALUS_TEST_PATH.pending\"\nmv \"$DAEDALUS_TEST_PATH.pending\" \"$DAEDALUS_TEST_PATH\"\n")).unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            for (index, value) in values.into_iter().enumerate() {
                let record = tmp.path().join(format!("{shell}-{index}"));
                let mut env = HashMap::from([(
                    "DAEDALUS_TEST_PATH".into(),
                    record.to_string_lossy().into_owned(),
                )]);
                if index > 0 {
                    env.insert(variable.into(), value.into());
                }
                registry
                    .spawn_pane(
                        workspace.id,
                        PaneRole::Runner,
                        None,
                        Some(executable.to_string_lossy().into_owned()),
                        80,
                        24,
                        env,
                    )
                    .await
                    .unwrap();
                tokio::time::timeout(std::time::Duration::from_secs(3), async {
                    while !record.is_file() {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                let actual = std::fs::read_to_string(record).unwrap();
                let shell_root = tmp.path().join("shell");
                if shell == "zsh" {
                    assert_eq!(
                        actual,
                        format!("{value}\n{}\n", shell_root.join("zsh").display())
                    );
                } else {
                    assert_eq!(actual, format!("{}:{value}\n", shell_root.display()));
                }
            }
        }
        registry
            .close_workspace(workspace.id, false, false, false)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn workspace_create_list_and_close_lifecycle() {
        let dir = TempDir::new().unwrap();
        let registry = test_registry(dir.path());

        let missing = dir.path().join("does-not-exist");
        let err = registry
            .create_workspace("bad".to_string(), missing, HashMap::new())
            .await
            .unwrap_err();
        assert!(matches!(err, ProtoError::InvalidRequest(_)));

        let ws = registry
            .create_workspace(
                "alpha".to_string(),
                dir.path().to_path_buf(),
                HashMap::from([("WS_VAR".to_string(), "1".to_string())]),
            )
            .await
            .unwrap();
        assert_eq!(ws.name, "alpha");
        assert_eq!(ws.root_dir, dir.path());
        assert_eq!(ws.slot_index, 0);

        let listed = registry.list_workspaces().await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, ws.id);

        registry
            .close_workspace(ws.id, false, false, false)
            .await
            .unwrap();
        assert!(registry.list_workspaces().await.is_empty());

        let err = registry
            .close_workspace(ws.id, false, false, false)
            .await
            .unwrap_err();
        assert!(matches!(err, ProtoError::WorkspaceNotFound(_)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn compose_only_cleanup_rejects_a_retargeted_alias_before_draining() {
        use std::os::unix::fs::symlink;

        fn record_compose(
            path: &Path,
            project: &str,
            _environment: &HashMap<String, String>,
        ) -> Result<(), String> {
            std::fs::write(
                path.parent().unwrap().join("compose-record"),
                format!("{} {project}", path.display()),
            )
            .map_err(|error| error.to_string())
        }

        let dir = TempDir::new().unwrap();
        let original = dir.path().join("original");
        let target = dir.path().join("target");
        for path in [&original, &target] {
            std::fs::create_dir(path).unwrap();
            std::fs::write(path.join("compose.yml"), "services: {}\n").unwrap();
        }
        let alias = dir.path().join("alias");
        symlink(&original, &alias).unwrap();
        let registry = test_registry(dir.path());
        let workspace = registry
            .create_workspace("compose-fixture".into(), alias.clone(), HashMap::new())
            .await
            .unwrap();
        let pane = registry
            .spawn_pane(
                workspace.id,
                PaneRole::Runner,
                Some(interactive_shell_command()),
                None,
                80,
                24,
                HashMap::new(),
            )
            .await
            .unwrap();
        let compose_close = || async {
            let mut committed = false;
            let result = registry
                .close_workspace_internal(
                    workspace.id,
                    WorkspaceCloseOptions {
                        compose_down: true,
                        remove_worktree: false,
                        force_remove_worktree: false,
                        persist: true,
                    },
                    WorkspaceCleanupCommands {
                        compose_down: record_compose,
                        ..WorkspaceCleanupCommands::default()
                    },
                    &mut committed,
                )
                .await;
            (result, committed)
        };
        std::fs::remove_file(&alias).unwrap();
        symlink(&target, &alias).unwrap();
        let (result, committed) = compose_close().await;
        assert!(
            matches!(result, Err(ProtoError::InvalidRequest(message)) if message.contains("target changed"))
        );
        assert!(!committed);
        let marker = dir.path().join("compose-record");
        assert!(!marker.exists());
        assert_eq!(registry.list_workspaces().await[0].panes[0].id, pane.id);

        std::fs::remove_file(&alias).unwrap();
        symlink(&original, &alias).unwrap();
        let (result, committed) = compose_close().await;
        result.unwrap();
        assert!(committed);
        assert_eq!(
            std::fs::read_to_string(marker).unwrap(),
            format!(
                "{} compose-fixture",
                original.canonicalize().unwrap().display()
            )
        );

        let ordinary = registry
            .create_workspace("ordinary".into(), alias.clone(), HashMap::new())
            .await
            .unwrap();
        std::fs::remove_file(&alias).unwrap();
        symlink(&target, &alias).unwrap();
        registry
            .close_workspace(ordinary.id, false, false, false)
            .await
            .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checkout_removal_refuses_an_alias_that_changed_targets() {
        check_removal_with_moved_alias(false).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checkout_removal_retains_the_registered_alias_target_after_restore() {
        check_removal_with_moved_alias(true).await;
    }

    #[cfg(unix)]
    async fn check_removal_with_moved_alias(restart: bool) {
        use std::os::unix::fs::symlink;

        fn record_removal(path: &Path, _force: bool) -> Result<(), WorktreeError> {
            std::fs::write(
                path.parent().unwrap().join("removal-record"),
                path.to_str().unwrap(),
            )
            .map_err(|error| WorktreeError::GitFailed(error.to_string()))
        }

        async fn close_with_removal(
            registry: &Registry,
            id: WorkspaceId,
        ) -> (Result<(), ProtoError>, bool) {
            let mut committed = false;
            let result = registry
                .close_workspace_internal(
                    id,
                    WorkspaceCloseOptions {
                        compose_down: false,
                        remove_worktree: true,
                        force_remove_worktree: false,
                        persist: true,
                    },
                    WorkspaceCleanupCommands {
                        remove_worktree: record_removal,
                        ..WorkspaceCleanupCommands::default()
                    },
                    &mut committed,
                )
                .await;
            (result, committed)
        }

        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ]);
        let original = dir.path().join("original");
        let replacement = dir.path().join("replacement");
        for checkout in [&original, &replacement] {
            git(&["worktree", "add", "--detach", checkout.to_str().unwrap()]);
        }
        let alias = dir.path().join("alias");
        symlink(&original, &alias).unwrap();
        let state_path = dir.path().join("state.json");
        let open_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(dir.path()).unwrap(),
                broadcast::channel(16).0,
                Some(StateStore::new(state_path.clone())),
            )
        };
        let mut registry = open_registry();
        let workspace = registry
            .create_workspace("alias".into(), alias.clone(), HashMap::new())
            .await
            .unwrap();
        let original_snapshot = std::fs::read(&state_path).unwrap();
        assert_eq!(
            StateStore::new(state_path.clone())
                .load()
                .unwrap()
                .workspaces[0]
                .registered_checkout_root,
            Some(original.canonicalize().unwrap())
        );
        let repoint = || {
            std::fs::remove_file(&alias).unwrap();
            symlink(&replacement, &alias).unwrap();
        };
        if restart {
            drop(registry);
            repoint();
            registry = open_registry();
            assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 1);
            let workspaces = registry.workspaces.read().await;
            assert_eq!(
                workspaces[&workspace.id].canonical_root_dir,
                replacement.canonicalize().unwrap()
            );
            assert_eq!(
                workspaces[&workspace.id].registered_checkout_root,
                Some(original.canonicalize().unwrap())
            );
        }
        let pane = registry
            .spawn_pane(
                workspace.id,
                PaneRole::Runner,
                Some(interactive_shell_command()),
                None,
                80,
                24,
                HashMap::new(),
            )
            .await
            .unwrap();

        if !restart {
            repoint();
        }
        let (result, committed) = close_with_removal(&registry, workspace.id).await;
        assert!(
            matches!(result, Err(ProtoError::InvalidRequest(message)) if message.contains("target changed"))
        );
        assert!(!committed);
        assert!(!dir.path().join("removal-record").exists());
        let active = registry.list_workspaces().await;
        assert_eq!(active[0].panes[0].id, pane.id);
        assert!(original.is_dir() && replacement.is_dir());

        registry
            .close_workspace(workspace.id, false, false, false)
            .await
            .unwrap();
        let stable = registry
            .create_workspace("stable".into(), alias.clone(), HashMap::new())
            .await
            .unwrap();
        let (result, committed) = close_with_removal(&registry, stable.id).await;
        result.unwrap();
        assert!(committed);
        let recorded = std::fs::read_to_string(dir.path().join("removal-record")).unwrap();
        assert_eq!(Path::new(&recorded), replacement.canonicalize().unwrap());
        assert!(original.is_dir() && replacement.is_dir());

        if restart {
            drop(registry);
            std::fs::remove_file(dir.path().join("removal-record")).unwrap();
            let mut legacy: serde_json::Value = serde_json::from_slice(&original_snapshot).unwrap();
            legacy["workspaces"][0]
                .as_object_mut()
                .unwrap()
                .remove("registered_checkout_root");
            std::fs::write(&state_path, serde_json::to_vec(&legacy).unwrap()).unwrap();

            let legacy_alias = open_registry();
            assert_eq!(
                legacy_alias.restore_persisted_workspaces().await.unwrap(),
                1
            );
            let (result, committed) = close_with_removal(&legacy_alias, workspace.id).await;
            assert!(
                matches!(result, Err(ProtoError::InvalidRequest(message)) if message.contains("no recorded checkout target"))
            );
            assert!(!committed);
            assert!(!dir.path().join("removal-record").exists());
            legacy_alias
                .close_workspace(workspace.id, false, false, false)
                .await
                .unwrap();
            drop(legacy_alias);

            let canonical_replacement = replacement.canonicalize().unwrap();
            legacy["workspaces"][0]["root_dir"] =
                serde_json::to_value(&canonical_replacement).unwrap();
            std::fs::write(&state_path, serde_json::to_vec(&legacy).unwrap()).unwrap();
            let legacy_direct = open_registry();
            assert_eq!(
                legacy_direct.restore_persisted_workspaces().await.unwrap(),
                1
            );
            assert_eq!(
                StateStore::new(state_path.clone())
                    .load()
                    .unwrap()
                    .workspaces[0]
                    .registered_checkout_root,
                Some(replacement.canonicalize().unwrap())
            );
            let (result, committed) = close_with_removal(&legacy_direct, workspace.id).await;
            result.unwrap();
            assert!(committed);
            let recorded = std::fs::read_to_string(dir.path().join("removal-record")).unwrap();
            assert_eq!(Path::new(&recorded), replacement.canonicalize().unwrap());
            assert!(original.is_dir() && replacement.is_dir());
        }
    }

    #[tokio::test]
    async fn checkout_removal_respects_shared_and_pending_registrations() {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        std::fs::create_dir(repo.join("subproject")).unwrap();
        std::fs::write(repo.join("subproject/project.txt"), "tracked").unwrap();
        git(&["add", "subproject/project.txt"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "-m",
            "Initial",
        ]);
        let checkout = dir.path().join("shared");
        git(&[
            "worktree",
            "add",
            "-b",
            "shared",
            checkout.to_str().unwrap(),
        ]);
        let registry = test_registry(dir.path());
        let first = registry
            .create_workspace("first".into(), checkout.clone(), HashMap::new())
            .await
            .unwrap();
        let alias = checkout.join("alias");
        std::fs::create_dir(&alias).unwrap();

        let create_guard = registry.create_lock.lock().await;
        let close = registry.close_workspace(first.id, false, true, false);
        tokio::pin!(close);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut close)
                .await
                .is_err(),
            "removal must wait for registrations already in progress"
        );
        let sibling = registry
            .register_workspace("sibling".into(), alias.join(".."), HashMap::new(), true)
            .await
            .unwrap();
        drop(create_guard);

        let error = close.await.unwrap_err();
        assert!(matches!(error, ProtoError::InvalidRequest(message)
                if message.contains("sibling") && message.contains("without removing")));
        assert!(checkout.is_dir());
        assert_eq!(registry.list_workspaces().await.len(), 2);

        registry
            .close_workspace(first.id, false, false, false)
            .await
            .unwrap();
        assert!(checkout.is_dir());

        let subproject = checkout.join("subproject");
        #[cfg(unix)]
        let nested_root = {
            let alias = dir.path().join("nested-alias");
            std::os::unix::fs::symlink(&subproject, &alias).unwrap();
            alias
        };
        #[cfg(not(unix))]
        let nested_root = subproject;
        let descendant = registry
            .create_workspace("nested".into(), nested_root.clone(), HashMap::new())
            .await
            .unwrap();
        let adjacent_root = dir.path().join("shared-adjacent");
        std::fs::create_dir(&adjacent_root).unwrap();
        let adjacent = registry
            .create_workspace("adjacent".into(), adjacent_root.clone(), HashMap::new())
            .await
            .unwrap();
        let error = registry
            .close_workspace(sibling.id, false, true, false)
            .await
            .unwrap_err();
        assert!(matches!(error, ProtoError::InvalidRequest(message) if message.contains("nested")));
        assert!(checkout.join("subproject/project.txt").is_file());
        #[cfg(unix)]
        let mut deferred = registry.workspaces.read().await[&descendant.id].to_persisted();
        registry
            .close_workspace(descendant.id, false, false, false)
            .await
            .unwrap();
        #[cfg(unix)]
        {
            // An unavailable alias was deferred. Its current spelling now
            // resolves elsewhere, but its original checkout is still recorded.
            std::fs::remove_file(&nested_root).unwrap();
            std::os::unix::fs::symlink(&adjacent_root, &nested_root).unwrap();
            deferred.awaiting_checkout_target = true;
            registry.deferred_workspaces.write().await.push(deferred);
            let mut committed = false;
            let error = registry
                .close_workspace_internal(
                    sibling.id,
                    WorkspaceCloseOptions {
                        compose_down: false,
                        remove_worktree: true,
                        force_remove_worktree: false,
                        persist: true,
                    },
                    WorkspaceCleanupCommands {
                        remove_worktree: |_, _| {
                            panic!("the deferred workspace still uses this checkout")
                        },
                        ..WorkspaceCleanupCommands::default()
                    },
                    &mut committed,
                )
                .await
                .unwrap_err();
            assert!(
                matches!(error, ProtoError::InvalidRequest(message) if message.contains("nested"))
            );
            assert!(!committed);
            assert!(checkout.join("subproject/project.txt").is_file());
            registry.deferred_workspaces.write().await.clear();
        }
        registry
            .close_workspace(sibling.id, false, true, false)
            .await
            .unwrap();
        assert!(!checkout.exists());
        assert!(adjacent_root.is_dir());
        assert_eq!(registry.list_workspaces().await[0].id, adjacent.id);
    }

    #[tokio::test]
    async fn failed_worktree_registration_preserves_existing_branch_and_allows_retry() {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let worktrees = dir.path().join("worktrees");
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        let commit = |message| {
            git(&["add", ".env", "subproject/project.txt"]);
            git(&[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.com",
                "commit",
                "-m",
                message,
            ]);
        };
        git(&["init", "-b", "main"]);
        std::fs::create_dir(repo.join("subproject")).unwrap();
        std::fs::write(repo.join("subproject/project.txt"), "tracked").unwrap();
        std::fs::write(repo.join(".env"), "PORT=65500\n").unwrap();
        commit("overflowing port");
        git(&["branch", "existing"]);

        let registry = test_registry(dir.path());
        registry.set_worktrees_dir(worktrees.clone());
        registry
            .create_workspace("slot zero".into(), dir.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();

        for (branch, create_branch) in [("new", true), ("existing", false)] {
            let error = registry
                .create_worktree_workspace(
                    repo.clone(),
                    branch.into(),
                    create_branch,
                    HashMap::new(),
                )
                .await
                .unwrap_err();
            assert!(
                matches!(error, ProtoError::IoError(message) if message.contains("port block"))
            );
            assert!(!worktrees.join("repo").join(branch).exists());
        }
        git(&["show-ref", "--verify", "refs/heads/existing"]);
        assert_eq!(worktree::discover_worktrees(&repo).unwrap().len(), 1);
        assert_eq!(registry.list_workspaces().await.len(), 1);

        let checkout = worktrees.join("repo").join("claimed");
        let descendant = checkout.join("subproject");
        let create_guard = registry.create_lock.lock().await;
        let create = registry.create_worktree_workspace(
            repo.clone(),
            "claimed".into(),
            true,
            HashMap::new(),
        );
        tokio::pin!(create);
        tokio::select! {
            result = &mut create => panic!("creation finished while registration was locked: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(10), async {
                while !descendant.join("project.txt").is_file() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }) => result.expect("Git did not create the tracked subproject"),
        }
        registry
            .register_workspace("nested".into(), descendant.clone(), HashMap::new(), true)
            .await
            .unwrap();
        drop(create_guard);
        let error = create.await.unwrap_err();
        assert!(descendant.join("project.txt").is_file());
        assert!(error.to_string().contains("using the checkout"), "{error}");

        std::fs::write(repo.join(".env"), "# no port reservation\n").unwrap();
        commit("remove invalid port");
        let workspace = registry
            .create_worktree_workspace(repo, "new".into(), true, HashMap::new())
            .await
            .unwrap();
        assert_eq!(workspace.git_branch.as_deref(), Some("new"));
        assert!(workspace.root_dir.is_dir());
    }

    #[tokio::test]
    async fn slot_allocation_reuses_lowest_freed_slot() {
        let dir = TempDir::new().unwrap();
        let registry = test_registry(dir.path());

        let ws0 = registry
            .create_workspace("zero".to_string(), dir.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();
        let ws1 = registry
            .create_workspace("one".to_string(), dir.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();
        let ws2 = registry
            .create_workspace("two".to_string(), dir.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();

        assert_eq!(ws0.slot_index, 0);
        assert_eq!(ws1.slot_index, 1);
        assert_eq!(ws2.slot_index, 2);

        registry
            .close_workspace(ws1.id, false, false, false)
            .await
            .unwrap();
        let ws_reused = registry
            .create_workspace(
                "reused".to_string(),
                dir.path().to_path_buf(),
                HashMap::new(),
            )
            .await
            .unwrap();
        assert_eq!(ws_reused.slot_index, 1);
    }

    #[tokio::test]
    async fn concurrent_workspace_creation_avoids_unbound_reserved_ports() {
        let dir = TempDir::new().unwrap();
        let ws_dir = dir.path().join("app");
        std::fs::create_dir_all(&ws_dir).unwrap();
        std::fs::write(ws_dir.join(".env"), "PORT=18000\n").unwrap();

        let registry = test_registry(dir.path());
        let _primary = registry
            .create_workspace("primary".to_string(), ws_dir.clone(), HashMap::new())
            .await
            .unwrap();

        let blocker = std::net::TcpListener::bind(("127.0.0.1", 18100))
            .expect("port 18100 must be free before blocking");

        // Slot 1 bumps past 18100 to 18200 (without binding 18200 yet).
        let ws1 = registry
            .create_workspace("wt1".to_string(), ws_dir.clone(), HashMap::new())
            .await
            .unwrap();
        assert_eq!(ws1.slot_index, 1);
        assert_eq!(ws1.port_offset, 200);
        assert_eq!(
            ws1.injected_env.get("PORT").map(String::as_str),
            Some("18200")
        );

        // Slot 2 must skip 18200 (reserved by ws1) and allocate 18300.
        let ws2 = registry
            .create_workspace("wt2".to_string(), ws_dir, HashMap::new())
            .await
            .unwrap();
        drop(blocker);

        assert_eq!(ws2.slot_index, 2);
        assert_eq!(ws2.port_offset, 300);
        assert_eq!(
            ws2.injected_env.get("PORT").map(String::as_str),
            Some("18300")
        );
    }

    #[tokio::test]
    async fn publish_external_status_matches_longest_prefix_and_caps_at_16_sources() {
        let dir = TempDir::new().unwrap();
        let parent_dir = dir.path().join("repo");
        let child_dir = parent_dir.join("packages").join("web");
        std::fs::create_dir_all(&child_dir).unwrap();

        let registry = test_registry(dir.path());
        let parent_ws = registry
            .create_workspace("parent".to_string(), parent_dir.clone(), HashMap::new())
            .await
            .unwrap();
        let child_ws = registry
            .create_workspace("child".to_string(), child_dir.clone(), HashMap::new())
            .await
            .unwrap();

        let mut events = registry.subscribe_events();
        let nested_file_dir = child_dir.join("src");
        std::fs::create_dir_all(&nested_file_dir).unwrap();

        // Longest prefix should match child_ws rather than parent_ws
        registry
            .publish_external_status(
                None,
                Some(nested_file_dir),
                "phrourion".to_string(),
                StatusLevel::Warn,
                "2 dirty".to_string(),
                None,
            )
            .await
            .unwrap();

        let evt = events.recv().await.unwrap();
        match evt {
            ServerEvent::ExternalStatusUpdated {
                workspace_id,
                status,
            } => {
                assert_eq!(workspace_id, child_ws.id);
                assert_eq!(status.source, "phrourion");
                assert_eq!(status.level, StatusLevel::Warn);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        // Publish 17 distinct sources to parent_ws -> oldest (s0) should be evicted, capped at 16
        for i in 0..17 {
            registry
                .publish_external_status(
                    Some(parent_ws.id),
                    None,
                    format!("s{i}"),
                    StatusLevel::Info,
                    format!("label-{i}"),
                    None,
                )
                .await
                .unwrap();
        }
        // Upserting existing source s1 should not evict others or grow past 16
        registry
            .publish_external_status(
                Some(parent_ws.id),
                None,
                "s1".to_string(),
                StatusLevel::Ok,
                "updated".to_string(),
                None,
            )
            .await
            .unwrap();

        let listed = registry.list_workspaces().await;
        let parent_info = listed.iter().find(|w| w.id == parent_ws.id).unwrap();
        assert_eq!(parent_info.external_statuses.len(), 16);
        assert!(
            !parent_info
                .external_statuses
                .iter()
                .any(|s| s.source == "s0")
        );
        let s1 = parent_info
            .external_statuses
            .iter()
            .find(|s| s.source == "s1")
            .unwrap();
        assert_eq!(s1.level, StatusLevel::Ok);
        assert_eq!(s1.label, "updated");
    }

    #[tokio::test]
    async fn update_workspace_runtime_broadcasts_only_on_changes() {
        let dir = TempDir::new().unwrap();
        let registry = test_registry(dir.path());
        let ws = registry
            .create_workspace("rt".to_string(), dir.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();
        let start = registry.read_activity(ws.id, None).await.unwrap().cursor;
        let mut events = registry.subscribe_events();

        let ports = vec![PortMapping {
            host_port: 3000,
            container_port: None,
            service: Some("node".to_string()),
            source: PortSource::LocalProcess,
        }];
        let containers = vec![];

        let git_status = Some(GitWorkspaceStatus {
            is_worktree: false,
            dirty: true,
            ahead: 1,
            behind: 0,
        });
        let git_branch = Some("main".to_string());

        assert!(
            registry
                .update_workspace_runtime(
                    ws.id,
                    ports.clone(),
                    containers.clone(),
                    git_status,
                    git_branch.clone(),
                )
                .await
        );
        assert!(
            !registry
                .update_workspace_runtime(
                    ws.id,
                    ports.clone(),
                    containers.clone(),
                    git_status,
                    git_branch.clone(),
                )
                .await
        );

        let evt = events.recv().await.unwrap();
        assert!(matches!(
            evt,
            ServerEvent::WorkspaceRuntimeUpdated {
                workspace_id,
                git_status: gs,
                git_branch: gb,
                ..
            } if workspace_id == ws.id && gs == git_status && gb == git_branch
        ));
        assert!(events.try_recv().is_err());
        let history = registry.read_activity(ws.id, Some(start)).await.unwrap();
        assert!(!history.gap);
        assert_eq!(
            history
                .entries
                .iter()
                .map(|e| e.kind.clone())
                .collect::<Vec<_>>(),
            [
                daedalus_proto::ActivityKind::Ports { bound: 1 },
                daedalus_proto::ActivityKind::Git
            ]
        );
    }

    #[tokio::test]
    async fn agent_replacement_retains_previous_on_failure_and_rejects_stale_clients() {
        let dir = TempDir::new().unwrap();
        let reg = test_registry(dir.path());
        let ws = reg
            .create_workspace("main".into(), dir.path().to_owned(), HashMap::new())
            .await
            .unwrap();
        let original = reg
            .replace_agent_pane(ws.id, None, Some(interactive_shell_command()), 80, 24)
            .await
            .unwrap();
        let failed = reg
            .replace_agent_pane(
                ws.id,
                Some(original.id),
                Some(vec!["absent-agent-8bd055".into()]),
                80,
                24,
            )
            .await;
        assert!(matches!(failed, Err(ProtoError::SpawnFailed(_))));
        assert!(reg.get_pane(original.id).await.is_ok());
        let (first, second) = tokio::join!(
            reg.replace_agent_pane(
                ws.id,
                Some(original.id),
                Some(interactive_shell_command()),
                80,
                24
            ),
            reg.replace_agent_pane(
                ws.id,
                Some(original.id),
                Some(interactive_shell_command()),
                80,
                24
            ),
        );
        let winner = match (first, second) {
            (Ok(pane), Err(ProtoError::PaneNotFound(id)))
            | (Err(ProtoError::PaneNotFound(id)), Ok(pane))
                if id == original.id =>
            {
                pane
            }
            outcomes => panic!("unexpected replacements: {outcomes:?}"),
        };
        assert_eq!(reg.list_workspaces().await[0].panes[0].id, winner.id);
        assert_eq!(reg.list_workspaces().await[0].panes.len(), 1);
        reg.close_all().await;
    }

    #[tokio::test]
    async fn concurrent_default_initializers_share_panes_and_respect_closed_roles() {
        use daedalus_proto::ResponsePayload::{DefaultPaneExisting, PaneSpawned};
        let dir = TempDir::new().unwrap();
        let reg = test_registry(dir.path());
        let ws = reg
            .create_workspace("default".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap();
        let initialize = || async {
            let mut results = Vec::new();
            for role in [PaneRole::Agent, PaneRole::Service, PaneRole::Runner] {
                results.push(
                    reg.ensure_default_pane(ws.id, role, Some(interactive_shell_command()), 80, 24)
                        .await
                        .unwrap(),
                );
            }
            results
        };
        let (first, second) = tokio::join!(initialize(), initialize());
        for (a, b) in first.into_iter().zip(second) {
            match (a, b) {
                (PaneSpawned(new), DefaultPaneExisting(Some(existing)))
                | (DefaultPaneExisting(Some(existing)), PaneSpawned(new)) => {
                    assert_eq!(new.id, existing.id)
                }
                results => panic!("both initializers must share each pane: {results:?}"),
            }
        }
        let current = reg.list_workspaces().await.pop().unwrap();
        assert_eq!(current.panes.len(), 3);
        assert_eq!(reg.panes.read().await.len(), 3);
        assert_eq!(
            current
                .panes
                .iter()
                .map(|p| p.role)
                .collect::<HashSet<_>>()
                .len(),
            3
        );
        assert!(!current.needs_default_panes());
        for pane in current.panes {
            reg.close_pane(pane.id).await.unwrap();
        }
        assert!(
            initialize()
                .await
                .iter()
                .all(|result| matches!(result, DefaultPaneExisting(None)))
        );
        assert!(reg.panes.read().await.is_empty());
        assert!(!reg.list_workspaces().await[0].needs_default_panes());
        reg.close_all().await;
    }

    #[tokio::test]
    async fn implicit_agent_state_skips_exited_agents_and_explicit_target_stays_exact() {
        use daedalus_proto::AgentState;

        let dir = TempDir::new().unwrap();
        let registry = test_registry(dir.path());
        let workspace = registry
            .create_workspace("status".into(), dir.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();
        let spawn_agent = |command| {
            registry.spawn_pane(
                workspace.id,
                PaneRole::Agent,
                Some(command),
                None,
                80,
                24,
                HashMap::new(),
            )
        };
        let exited = spawn_agent(exit_code_command(0)).await.unwrap();
        let exited_handle = registry.get_pane(exited.id).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !matches!(
                exited_handle.summary().await.unwrap().status,
                PaneStatus::Exited { .. }
            ) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let live = spawn_agent(interactive_shell_command()).await.unwrap();
        let another = spawn_agent(interactive_shell_command()).await.unwrap();
        let mut events = registry.subscribe_events();

        for (pane, workspace_id, root_dir, state, expected) in [
            (
                None,
                Some(workspace.id),
                None,
                AgentState::WaitingForApproval,
                live.id,
            ),
            (
                None,
                None,
                Some(dir.path().to_path_buf()),
                AgentState::Error,
                live.id,
            ),
            (Some(exited.id), None, None, AgentState::Error, exited.id),
        ] {
            assert_eq!(
                registry
                    .set_agent_state_tracked(pane, workspace_id, root_dir, state)
                    .await
                    .unwrap(),
                (workspace.id, true),
            );
            let updated = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                loop {
                    if let ServerEvent::AgentStateChanged {
                        pane_id,
                        state: emitted,
                        ..
                    } = events.recv().await.unwrap()
                        && emitted == state
                    {
                        break pane_id;
                    }
                }
            })
            .await
            .unwrap();
            assert_eq!(updated, expected);
        }
        assert_eq!(
            registry
                .set_agent_state_tracked(None, Some(workspace.id), None, AgentState::Error)
                .await
                .unwrap(),
            (workspace.id, false),
        );
        registry.close_pane(live.id).await.unwrap();
        registry.close_pane(another.id).await.unwrap();
        assert!(matches!(
            registry.set_agent_state(None, Some(workspace.id), None, AgentState::Thinking).await,
            Err(ProtoError::InvalidRequest(message)) if message.contains("no live agent pane"),
        ));
        registry.close_all().await;
    }

    #[tokio::test]
    async fn pane_spawn_send_input_snapshot_resize_and_workspace_close() {
        let dir = TempDir::new().unwrap();
        let registry = test_registry(dir.path());
        let ws = registry
            .create_workspace("main".to_string(), dir.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();

        let summary = registry
            .spawn_pane(
                ws.id,
                PaneRole::Runner,
                Some(interactive_shell_command()),
                None,
                80,
                24,
                HashMap::new(),
            )
            .await
            .unwrap();
        assert_eq!(summary.cols, 80);
        assert_eq!(summary.rows, 24);
        // A manual workspace with only a Runner remains exactly as its caller configured it.
        assert!(!registry.list_workspaces().await[0].needs_default_panes());
        assert!(matches!(
            registry
                .ensure_default_pane(ws.id, PaneRole::Service, None, 80, 24)
                .await
                .unwrap(),
            daedalus_proto::ResponsePayload::DefaultPaneExisting(None)
        ));
        assert_eq!(registry.panes.read().await.len(), 1);

        let targets = registry.monitor_targets().await;
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].workspace_id, ws.id);
        assert!(!targets[0].root_pids.is_empty());

        let handle = registry.get_pane(summary.id).await.unwrap();
        #[cfg(windows)]
        let input_bytes = b"echo DAEDALUS_PANE_OK\r\n".to_vec();
        #[cfg(not(windows))]
        let input_bytes = b"echo DAEDALUS_PANE_OK\n".to_vec();
        handle.send_input(input_bytes).await.unwrap();

        let mut saw_output = false;
        for _ in 0..40 {
            let snap = handle.snapshot().await.unwrap();
            let text: String = snap
                .rows_data
                .iter()
                .map(|r| r.cells.iter().map(|c| c.text.as_str()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            if text.contains("DAEDALUS_PANE_OK") {
                saw_output = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(saw_output, "expected echoed marker in pane snapshot");

        handle.resize(100, 30).await.unwrap();
        let resized = handle.snapshot().await.unwrap();
        assert_eq!(resized.cols, 100);
        assert_eq!(resized.rows, 30);
        assert_eq!(handle.summary().await.unwrap().cols, 100);

        registry
            .close_workspace(ws.id, false, false, false)
            .await
            .unwrap();
        let err = registry.get_pane(summary.id).await.unwrap_err();
        assert!(matches!(err, ProtoError::PaneNotFound(_)));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn exited_agent_root_cannot_release_writer_while_a_descendant_is_live() {
        use daedalus_proto::actions::ActionOrigin;
        use daedalus_proto::agent_bus::Request;
        use daedalus_proto::agent_plan::{Command, TaskAccess, TaskSpec, TaskStatus};
        use uuid::Uuid;

        let dir = TempDir::new().unwrap();
        let registry = test_registry(dir.path());
        let mut events = registry.subscribe_events();
        let workspace = registry
            .create_workspace("Writer lifetime".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap()
            .id;
        let builder = registry
            .spawn_pane(
                workspace, PaneRole::Agent,
                Some(vec![
                    "/bin/sh".into(), "-c".into(),
                    "(trap '' HUP; touch background-ready; exec sleep 30) </dev/null >/dev/null 2>&1 & \
                     while [ ! -e background-ready ] || [ ! -e release-root ]; do sleep 0.05; done"
                        .into(),
                ]),
                None, 80, 24, HashMap::new(),
            )
            .await
            .unwrap()
            .id;
        let lead = registry
            .spawn_pane(
                workspace,
                PaneRole::Agent,
                None,
                None,
                80,
                24,
                HashMap::new(),
            )
            .await
            .unwrap()
            .id;
        for (name, pane) in [("builder", builder), ("lead", lead)] {
            registry
                .agent_bus(
                    workspace,
                    Request::Join {
                        name: name.into(),
                        pane,
                    },
                )
                .await
                .unwrap();
        }
        let id = Uuid::new_v4();
        let submit =
            |command| registry.agent_plan(workspace, Some((command, ActionOrigin::DaemonRpc)));
        submit(Command::Create {
            plan_id: id,
            goal: "Two writes in this checkout".into(),
            lead: "lead".into(),
            team: vec!["builder".into()],
        })
        .await
        .unwrap();
        submit(Command::Propose {
            plan_id: id,
            base_revision: 0,
            lead: "lead".into(),
            tasks: ["builder", "lead"]
                .map(|name| TaskSpec {
                    id: name.into(),
                    assignee: name.into(),
                    goal: "Write a patch".into(),
                    done_when: "Patch tested".into(),
                    dependencies: vec![],
                    access: TaskAccess::Write,
                    expected_outputs: vec![],
                })
                .into(),
        })
        .await
        .unwrap();
        submit(Command::Approve {
            plan_id: id,
            revision: 1,
        })
        .await
        .unwrap();
        let claim = |name: &str| Command::Claim {
            plan_id: id,
            assignee: name.into(),
        };
        let builder_claim = submit(claim("builder")).await.unwrap().0.claim.unwrap();

        std::fs::write(dir.path().join("release-root"), b"").unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let ServerEvent::PaneExited { pane_id, exit_code } = events.recv().await.unwrap()
                    && pane_id == builder
                {
                    assert_eq!(exit_code, Some(0));
                    break;
                }
            }
        })
        .await
        .unwrap();

        let reply = submit(claim("lead")).await.unwrap().0;
        assert!(
            reply.claim.is_none(),
            "the live descendant still holds the checkout"
        );
        let plan = reply.board.active.unwrap();
        assert_eq!(plan.tasks[0].status, TaskStatus::Interrupted);
        assert_eq!(plan.tasks[1].status, TaskStatus::WaitingForWriter);
        assert_eq!(reply.board.write_holds[0].pane, builder);
        assert!(!reply.board.write_holds[0].can_confirm);
        let recover = Command::Recover {
            plan_id: id,
            task_id: "builder".into(),
            attempt_id: builder_claim.attempt_id,
            assignee: Some("lead".into()),
            confirm_stopped: true,
        };
        assert!(submit(recover).await.is_err());
        registry.close_pane(builder).await.unwrap();
        assert!(submit(claim("lead")).await.unwrap().0.claim.is_some());
        registry.close_all().await;
    }

    #[tokio::test]
    async fn pane_captures_exit_code_on_process_exit() {
        let dir = TempDir::new().unwrap();
        let registry = test_registry(dir.path());
        let mut events = registry.subscribe_events();
        let ws = registry
            .create_workspace("exit".to_string(), dir.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();

        let summary = registry
            .spawn_pane(
                ws.id,
                PaneRole::Service,
                Some(exit_code_command(42)),
                None,
                80,
                24,
                HashMap::new(),
            )
            .await
            .unwrap();

        let exit_code = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match events.recv().await {
                    Ok(ServerEvent::PaneExited { pane_id, exit_code }) if pane_id == summary.id => {
                        break exit_code;
                    }
                    Ok(_) => continue,
                    Err(e) => panic!("event stream error: {e}"),
                }
            }
        })
        .await
        .expect("timed out waiting for PaneExited");

        assert_eq!(exit_code, Some(42));
        assert!(registry.get_pane(summary.id).await.is_ok());
        assert!(registry.monitor_targets().await[0].root_pids.is_empty());
        registry.close_all().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn silent_direct_runner_publishes_elapsed_metadata_without_output() {
        let dir = TempDir::new().unwrap();
        use std::os::unix::fs::PermissionsExt;
        let cargo = dir.path().join("cargo");
        std::fs::write(&cargo, "#!/bin/sh\nexec sleep 6\n").unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o700)).unwrap();
        let registry = test_registry(dir.path());
        let ws = registry
            .create_workspace("silent".into(), dir.path().to_path_buf(), HashMap::new())
            .await
            .unwrap();
        let mut events = registry.subscribe_events();
        let pane = registry
            .spawn_pane(
                ws.id,
                PaneRole::Runner,
                Some(vec![
                    cargo.to_string_lossy().into_owned(),
                    "+stable".into(),
                    "test".into(),
                ]),
                None,
                80,
                24,
                HashMap::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            pane.launch_preset.as_deref(),
            Some(daedalus_proto::CARGO_TEST_PRESET)
        );
        let handle = registry.get_pane(pane.id).await.unwrap();
        let initial = handle.snapshot().await.unwrap();
        let activity = registry.read_activity(ws.id, None).await.unwrap();
        assert_eq!(initial.seq, 0);

        let updates = tokio::time::timeout(Duration::from_secs(4), async {
            let mut updates = Vec::new();
            while updates.len() < 2 {
                if let ServerEvent::GridDelta(delta) = events.recv().await.unwrap()
                    && delta.pane_id == pane.id
                    && delta
                        .insight
                        .as_ref()
                        .is_some_and(|insight| insight.elapsed_secs >= 1)
                {
                    updates.push(delta);
                }
            }
            updates
        })
        .await;
        let after = registry.read_activity(ws.id, None).await.unwrap();
        let replay = handle.updates(Some(initial.seq)).await.unwrap();
        registry.close_all().await;
        let updates =
            updates.expect("silent Runner should publish two elapsed updates before exit");
        assert!(updates.iter().all(|update| update.dirty_rows.is_empty()));
        assert_eq!(updates[0].seq, initial.seq + 1);
        assert_eq!(updates[1].seq, initial.seq + 2);
        assert!(replay.deltas.starts_with(&updates));
        assert_eq!(after.cursor, activity.cursor);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failure_trace_uses_captured_git_directory_only_inside_checkout() {
        use std::os::unix::fs::symlink;
        use std::process::Command;

        fn git_repo(path: &std::path::Path, branch: &str) {
            std::fs::create_dir_all(path).unwrap();
            let git = |args: &[&str]| {
                let out = Command::new("git")
                    .current_dir(path)
                    .args(args)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "git {args:?}: {out:?}");
            };
            git(&["init", "-b", branch]);
            git(&[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.test",
                "commit",
                "--allow-empty",
                "-m",
                "fixture",
            ]);
        }

        let dir = TempDir::new().unwrap();
        let outer = dir.path().join("outer");
        let nested = outer.join("nested");
        let outside = dir.path().join("outside");
        let alias = outer.join("escape");
        git_repo(&outer, "outer");
        git_repo(&nested, "inner");
        git_repo(&outside, "outside");
        symlink(&outside, &alias).unwrap();
        std::fs::write(nested.join("inner-note.txt"), "inner").unwrap();
        std::fs::write(outside.join("outside-note.txt"), "outside").unwrap();
        let registry = test_registry(dir.path());
        let ws = registry
            .create_workspace("trace".into(), outer, HashMap::new())
            .await
            .unwrap();

        for (captured, expected_branch) in
            [(&nested, "inner"), (&outside, "outer"), (&alias, "outer")]
        {
            let pane = registry
                .spawn_pane(
                    ws.id,
                    PaneRole::Runner,
                    Some(vec![
                        "/bin/sh".into(),
                        "-c".into(),
                        r#"printf '\033]7;file://localhost%s\007' "$1"; exit 7"#.into(),
                        "fixture".into(),
                        captured.to_string_lossy().into_owned(),
                    ]),
                    None,
                    80,
                    24,
                    HashMap::new(),
                )
                .await
                .unwrap();
            let trace = tokio::time::timeout(Duration::from_secs(4), async {
                loop {
                    if let Some(trace) = registry.get_failure_trace(pane.id).await.unwrap() {
                        break trace;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(trace.cwd.as_deref(), Some(captured.as_path()));
            assert_eq!(trace.git_branch.as_deref(), Some(expected_branch));
            let stat = trace.git_diff_stat.as_deref().unwrap_or_default();
            assert_eq!(stat.contains("inner-note.txt"), expected_branch == "inner");
            assert!(!stat.contains("outside-note.txt"));
        }
        registry.close_all().await;
    }

    #[tokio::test]
    async fn concurrent_spawn_pane_and_close_workspace_does_not_leak_pane() {
        let dir = TempDir::new().unwrap();
        let registry = std::sync::Arc::new(test_registry(dir.path()));

        for _ in 0..10 {
            let ws = registry
                .create_workspace("race".to_string(), dir.path().to_path_buf(), HashMap::new())
                .await
                .unwrap();

            let reg_spawn = registry.clone();
            let reg_close = registry.clone();
            let spawn_fut = reg_spawn.spawn_pane(
                ws.id,
                PaneRole::Service,
                Some(sleep_5s_command()),
                None,
                80,
                24,
                HashMap::new(),
            );
            let close_fut = reg_close.close_workspace(ws.id, false, false, false);

            let (spawn_res, close_res) = tokio::join!(spawn_fut, close_fut);
            assert!(close_res.is_ok());
            match spawn_res {
                Ok(summary) => {
                    // If spawn finished before close, close_workspace must have removed it.
                    let err = registry.get_pane(summary.id).await.unwrap_err();
                    assert!(matches!(err, ProtoError::PaneNotFound(_)));
                }
                Err(ProtoError::WorkspaceNotFound(_)) => {}
                Err(other) => panic!("unexpected spawn error: {other:?}"),
            }
            assert!(registry.panes.read().await.is_empty());
        }
    }

    #[tokio::test]
    async fn create_workspace_loads_manifest_merges_env_and_reserves_extra_ports() {
        let dir = TempDir::new().unwrap();
        let app_dir = dir.path().join("app");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(app_dir.join(".env"), "PORT=17000\nFROM_DOTENV=dotenv_val\n").unwrap();
        std::fs::write(
            app_dir.join(".daedalus.toml"),
            r#"
[agent]
preset = "claude"
command = ["claude", "--model", "sonnet"]

[service]
command = ["npm", "run", "dev"]

[runner]
command = ["cargo", "test"]

[ports]
extra = [17100]

[env]
RUST_LOG = "info"
SHARED_KEY = "from_manifest"
"#,
        )
        .unwrap();

        let registry = test_registry(dir.path());
        let ws0 = registry
            .create_workspace(
                "primary".to_string(),
                app_dir.clone(),
                HashMap::from([("SHARED_KEY".to_string(), "from_caller".to_string())]),
            )
            .await
            .unwrap();

        let manifest = ws0.manifest.expect("manifest should be populated");
        assert_eq!(manifest.agent_preset.as_deref(), Some("claude"));
        assert_eq!(
            manifest.agent_command,
            Some(vec![
                "claude".to_string(),
                "--model".to_string(),
                "sonnet".to_string()
            ])
        );
        assert_eq!(
            manifest.service_command,
            Some(vec![
                "npm".to_string(),
                "run".to_string(),
                "dev".to_string()
            ])
        );
        assert_eq!(
            manifest.runner_command,
            Some(vec!["cargo".to_string(), "test".to_string()])
        );
        assert_eq!(
            ws0.injected_env.get("RUST_LOG").map(String::as_str),
            Some("info")
        );
        assert_eq!(
            ws0.injected_env.get("SHARED_KEY").map(String::as_str),
            Some("from_caller")
        );

        let ws1 = registry
            .create_workspace("wt1".to_string(), app_dir.clone(), HashMap::new())
            .await
            .unwrap();
        assert_eq!(ws1.slot_index, 1);
        assert_eq!(ws1.port_offset, 100);
        // ws1 reserved 17000+100=17100 and 17100+100=17200.
        // ws2 starts at slot 2 (offset 200 -> 17200 and 17300), must skip 17200 -> offset 300.
        let ws2 = registry
            .create_workspace("wt2".to_string(), app_dir, HashMap::new())
            .await
            .unwrap();
        assert_eq!(ws2.slot_index, 2);
        assert_eq!(ws2.port_offset, 300);
    }

    #[tokio::test]
    async fn failed_lifecycle_snapshot_keeps_registration_retriable_and_consistent() {
        let dir = TempDir::new().unwrap();
        let state_path = dir.path().join("state.json");
        let backup = dir.path().join("state.saved");
        let open_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(dir.path()).unwrap(),
                broadcast::channel(8).0,
                Some(StateStore::new(state_path.clone())),
            )
        };
        let registry = open_registry();
        let project = dir.path().join("project");
        let other = dir.path().join("other");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&other).unwrap();
        let saved = registry
            .create_workspace("existing".into(), project, HashMap::new())
            .await
            .unwrap();

        std::fs::rename(&state_path, &backup).unwrap();
        std::fs::create_dir(&state_path).unwrap();
        let mut events = registry.subscribe_events();
        let failed_create = registry
            .create_workspace("unpublished".into(), other.clone(), HashMap::new())
            .await;
        let failed_close = registry
            .close_workspace(saved.id, false, false, false)
            .await;
        assert!(
            matches!(failed_create, Err(ProtoError::IoError(_))),
            "{failed_create:?}"
        );
        assert!(
            matches!(failed_close, Err(ProtoError::IoError(_))),
            "{failed_close:?}"
        );
        assert_eq!(registry.list_workspaces().await[0].id, saved.id);
        assert_eq!(registry.list_workspaces().await.len(), 1);
        assert!(registry.recent_projects().await.is_empty());
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        std::fs::remove_dir(&state_path).unwrap();
        std::fs::rename(&backup, &state_path).unwrap();
        assert_eq!(
            StateStore::new(state_path.clone())
                .load()
                .unwrap()
                .workspaces[0]
                .id,
            saved.id
        );
        registry
            .close_workspace(saved.id, false, false, false)
            .await
            .unwrap();
        let created = registry
            .create_workspace("persisted".into(), other, HashMap::new())
            .await
            .unwrap();
        assert_eq!(created.slot_index, saved.slot_index);
        drop(registry);

        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 1);
        assert_eq!(registry.list_workspaces().await[0].id, created.id);
    }

    #[tokio::test]
    async fn explicit_compose_project_tracks_effective_label_across_restart() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let store = StateStore::new(root.join("state.json"));
        let open_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(root).unwrap(),
                broadcast::channel(8).0,
                Some(store.clone()),
            )
        };
        let managed_dir = root.join("managed");
        let external_dir = root.join("external");
        let manifest_dir = root.join("manifest");
        for path in [&managed_dir, &external_dir, &manifest_dir] {
            std::fs::create_dir(path).unwrap();
        }
        for path in [&managed_dir, &external_dir] {
            std::fs::write(path.join("compose.yml"), "services: {}\n").unwrap();
        }
        std::fs::write(
            external_dir.join(".daedalus.toml"),
            "[env]\nCOMPOSE_PROJECT_NAME = \"other-manifest\"\n",
        )
        .unwrap();
        std::fs::write(
            manifest_dir.join(".daedalus.toml"),
            "[env]\nCOMPOSE_PROJECT_NAME = \"managed\"\n",
        )
        .unwrap();
        let registry = open_registry();
        let managed = registry
            .create_workspace("managed".into(), managed_dir, HashMap::new())
            .await
            .unwrap();
        let external = registry
            .create_workspace(
                "external".into(),
                external_dir,
                HashMap::from([
                    ("COMPOSE_PROJECT_NAME".into(), "managed".into()),
                    ("FIXTURE_ENV".into(), "initial launch only".into()),
                ]),
            )
            .await
            .unwrap();
        let manifest = registry
            .create_workspace("manifest".into(), manifest_dir, HashMap::new())
            .await
            .unwrap();
        assert_eq!(managed.compose_project_name.as_deref(), Some("managed"));
        assert_eq!(managed.compose_teardown_available, Some(true));
        assert_eq!(external.compose_teardown_available, Some(false));
        assert_eq!(manifest.compose_teardown_available, Some(false));
        assert_eq!(
            registry
                .list_workspaces()
                .await
                .into_iter()
                .find(|entry| entry.id == managed.id)
                .unwrap()
                .compose_teardown_available,
            Some(false)
        );
        assert_eq!(external.compose_project_name.as_deref(), Some("managed"));
        assert_eq!(external.injected_env["COMPOSE_PROJECT_NAME"], "managed");
        assert_eq!(external.injected_env["FIXTURE_ENV"], "initial launch only");
        assert_eq!(manifest.compose_project_name.as_deref(), Some("managed"));
        assert_eq!(
            registry.compose_monitor_targets().await[&external.id],
            "managed"
        );
        {
            let workspaces = registry.workspaces.read().await;
            let reserved = registry.retired_compose_projects.read().await;
            assert!(matches!(
                workspaces[&managed.id].compose_teardown_project(&reserved),
                Err(ProtoError::InvalidRequest(message)) if message.contains("external or shared"),
            ));
            for id in [external.id, manifest.id] {
                assert!(matches!(
                    workspaces[&id].compose_teardown_project(&reserved),
                    Err(ProtoError::InvalidRequest(message)) if message.contains("managed externally"),
                ));
                assert!(workspaces[&id].compose_project_identity.is_none());
            }
        }
        drop(registry);

        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 3);
        let restored = registry.list_workspaces().await;
        let managed = restored
            .iter()
            .find(|entry| entry.id == managed.id)
            .unwrap();
        let external = restored
            .iter()
            .find(|entry| entry.id == external.id)
            .unwrap();
        assert_ne!(managed.compose_project_name.as_deref(), Some("managed"));
        assert_eq!(managed.compose_teardown_available, Some(true));
        assert_eq!(external.compose_teardown_available, Some(false));
        assert_eq!(external.compose_project_name.as_deref(), Some("managed"));
        assert_eq!(external.injected_env["COMPOSE_PROJECT_NAME"], "managed");
        assert!(!external.injected_env.contains_key("FIXTURE_ENV"));
        let workspaces = registry.workspaces.read().await;
        let reserved = registry.retired_compose_projects.read().await;
        assert_eq!(
            workspaces[&managed.id]
                .compose_teardown_project(&reserved)
                .unwrap(),
            managed.compose_project_name,
        );
    }

    #[tokio::test]
    async fn compose_projects_are_unique_and_stable_across_restore() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let state_path = root.join("state.json");
        let open_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(root).unwrap(),
                broadcast::channel(8).0,
                Some(StateStore::new(state_path.clone())),
            )
        };
        std::fs::write(root.join("compose.yml"), "services: {}\n").unwrap();
        let registry = open_registry();
        let first = registry
            .create_workspace("app-wt1".into(), root.into(), HashMap::new())
            .await
            .unwrap();
        let second = registry
            .create_workspace("app".into(), root.into(), HashMap::new())
            .await
            .unwrap();
        assert_eq!(first.compose_project_name.as_deref(), Some("app-wt1"));
        assert_ne!(first.compose_project_name, second.compose_project_name);
        assert_eq!(
            second.injected_env["COMPOSE_PROJECT_NAME"],
            second.compose_project_name.as_deref().unwrap()
        );
        drop(registry);

        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 2);
        for workspace in registry.list_workspaces().await {
            let prior = if workspace.id == first.id {
                &first
            } else {
                &second
            };
            assert_eq!(workspace.compose_project_name, prior.compose_project_name);
            assert_eq!(
                workspace.injected_env["COMPOSE_PROJECT_NAME"],
                prior.injected_env["COMPOSE_PROJECT_NAME"]
            );
        }
    }

    #[tokio::test]
    async fn compose_identity_survives_a_temporarily_missing_config() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let store = StateStore::new(root.join("state.json"));
        let open_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(root).unwrap(),
                broadcast::channel(8).0,
                Some(store.clone()),
            )
        };
        let first_root = root.join("first");
        let second_root = root.join("second");
        let plain_root = root.join("plain");
        for path in [&first_root, &second_root, &plain_root] {
            std::fs::create_dir(path).unwrap();
        }
        let config = first_root.join("compose.yml");
        let backup = first_root.join("compose.saved");
        std::fs::write(&config, "services: {}\n").unwrap();
        std::fs::write(second_root.join("compose.yml"), "services: {}\n").unwrap();
        let registry = open_registry();
        let first = registry
            .create_workspace("app-wt1".into(), first_root, HashMap::new())
            .await
            .unwrap();
        assert_eq!(first.compose_project_name.as_deref(), Some("app-wt1"));
        drop(registry);

        std::fs::rename(&config, &backup).unwrap();
        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 1);
        let inactive = registry.list_workspaces().await.remove(0);
        assert_eq!(inactive.id, first.id);
        assert!(inactive.compose_project_name.is_none());
        assert!(!inactive.injected_env.contains_key("COMPOSE_PROJECT_NAME"));
        let second = registry
            .create_workspace("app".into(), second_root, HashMap::new())
            .await
            .unwrap();
        assert_ne!(second.compose_project_name, first.compose_project_name);
        let plain = registry
            .create_workspace("plain".into(), plain_root, HashMap::new())
            .await
            .unwrap();
        let saved = store.load().unwrap();
        let persisted_identity = |id| {
            saved
                .workspaces
                .iter()
                .find(|entry| entry.id == id)
                .unwrap()
                .compose_project_name
                .as_deref()
        };
        assert_eq!(persisted_identity(first.id), Some("app-wt1"));
        assert_eq!(persisted_identity(plain.id), None);
        drop(registry);

        std::fs::rename(&backup, &config).unwrap();
        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 3);
        let restored = registry.list_workspaces().await;
        for previous in [first, second] {
            let workspace = restored
                .iter()
                .find(|entry| entry.id == previous.id)
                .unwrap();
            assert_eq!(
                workspace.compose_project_name,
                previous.compose_project_name
            );
            assert_eq!(
                workspace.injected_env["COMPOSE_PROJECT_NAME"],
                previous.injected_env["COMPOSE_PROJECT_NAME"]
            );
        }
    }

    #[tokio::test]
    async fn legacy_compose_collisions_are_retired_without_renaming_other_projects() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let state_path = root.join("state.json");
        let open_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(root).unwrap(),
                broadcast::channel(8).0,
                Some(StateStore::new(state_path.clone())),
            )
        };
        std::fs::write(root.join("compose.yml"), "services: {}\n").unwrap();
        let registry = open_registry();
        for name in ["app-wt1", "app", "independent"] {
            registry
                .create_workspace(name.into(), root.into(), HashMap::new())
                .await
                .unwrap();
        }
        drop(registry);

        let mut state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
        for entry in state["workspaces"].as_array_mut().unwrap() {
            entry
                .as_object_mut()
                .unwrap()
                .remove("compose_project_name");
        }
        std::fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 3);
        let names: HashMap<_, _> = registry
            .list_workspaces()
            .await
            .into_iter()
            .map(|workspace| (workspace.id, workspace.compose_project_name.unwrap()))
            .collect();
        assert_eq!(names.values().collect::<HashSet<_>>().len(), 3);
        assert!(!names.values().any(|name| name == "app-wt1"));
        assert!(names.values().any(|name| name == "independent-wt2"));
        drop(registry);

        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 3);
        for workspace in registry.list_workspaces().await {
            assert_eq!(
                workspace.compose_project_name.as_ref(),
                names.get(&workspace.id)
            );
            registry
                .close_workspace(workspace.id, false, false, false)
                .await
                .unwrap();
        }
        drop(registry);

        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 0);
        let fresh = registry
            .create_workspace("app-wt1".into(), root.into(), HashMap::new())
            .await
            .unwrap();
        assert_ne!(fresh.compose_project_name.as_deref(), Some("app-wt1"));
    }

    #[tokio::test]
    async fn compose_teardown_requires_available_workspace_environment_after_restore() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let state_path = root.join("state.json");
        let open_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(root).unwrap(),
                broadcast::channel(8).0,
                Some(StateStore::new(state_path.clone())),
            )
        };
        std::fs::write(root.join("compose.yaml"), "services: {}\n").unwrap();
        std::fs::write(
            root.join(".daedalus.toml"),
            "[env]\nCOMPOSE_PROFILES = 'manifest-profile'\n",
        )
        .unwrap();
        let environment =
            |profile: &str| HashMap::from([("COMPOSE_PROFILES".into(), profile.into())]);
        let registry = open_registry();
        let transient = registry
            .create_workspace(
                "transient".into(),
                root.into(),
                environment("transient-profile"),
            )
            .await
            .unwrap();
        let reproducible = registry
            .create_workspace(
                "reproducible".into(),
                root.into(),
                environment("manifest-profile"),
            )
            .await
            .unwrap();
        assert_eq!(transient.compose_teardown_available, Some(true));
        assert_eq!(reproducible.compose_teardown_available, Some(true));
        assert!(
            !std::fs::read_to_string(&state_path)
                .unwrap()
                .contains("transient-profile")
        );
        drop(registry);

        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 2);
        assert_eq!(
            registry
                .workspace_state(reproducible.id)
                .await
                .unwrap()
                .compose_teardown_available,
            Some(true)
        );
        assert_eq!(
            registry
                .workspace_state(transient.id)
                .await
                .unwrap()
                .compose_teardown_available,
            Some(false)
        );
        let mut committed = false;
        let error = registry
            .close_workspace_internal(
                transient.id,
                WorkspaceCloseOptions {
                    compose_down: true,
                    remove_worktree: false,
                    force_remove_worktree: false,
                    persist: true,
                },
                WorkspaceCleanupCommands {
                    compose_down: |_, _, _| panic!("the launch environment is unavailable"),
                    ..WorkspaceCleanupCommands::default()
                },
                &mut committed,
            )
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("original launch environment"),
            "{error}"
        );
        assert!(!committed);
        assert!(registry.workspace_state(transient.id).await.is_ok());
    }

    #[tokio::test]
    async fn same_checkout_compose_overrides_are_independent_across_restore() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let state_path = root.join("state.json");
        let open_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(root).unwrap(),
                broadcast::channel(8).0,
                Some(StateStore::new(state_path.clone())),
            )
        };
        let base = root.join("compose.yml");
        std::fs::write(&base, "services:\n  app:\n    ports:\n      - '18640:80'\n").unwrap();
        let override_path = |workspace: &WorkspaceInfo| {
            let files = &workspace.injected_env["COMPOSE_FILE"];
            let sep = if cfg!(windows) { ';' } else { ':' };
            let (compose, override_file) = files.rsplit_once(sep).unwrap();
            assert_eq!(
                Path::new(compose).canonicalize().unwrap(),
                base.canonicalize().unwrap()
            );
            PathBuf::from(override_file)
        };
        let registry = open_registry();
        let first = registry
            .create_workspace("first".into(), root.into(), HashMap::new())
            .await
            .unwrap();
        let first_path = override_path(&first);
        let first_yaml = std::fs::read_to_string(&first_path).unwrap();
        let second = registry
            .create_workspace("second".into(), root.into(), HashMap::new())
            .await
            .unwrap();
        let second_path = override_path(&second);
        assert_ne!(first_path, second_path);
        assert_ne!(first.port_offset, second.port_offset);
        assert_eq!(std::fs::read_to_string(&first_path).unwrap(), first_yaml);
        let second_yaml = std::fs::read_to_string(&second_path).unwrap();
        for (workspace, yaml) in [(&first, &first_yaml), (&second, &second_yaml)] {
            assert!(yaml.contains(&format!("{}:80", 18640 + workspace.port_offset)));
        }
        drop(registry);
        std::fs::remove_file(&first_path).unwrap();
        std::fs::remove_file(&second_path).unwrap();

        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 2);
        let restored = registry.list_workspaces().await;
        for (previous, path, yaml) in [
            (first, first_path, first_yaml),
            (second, second_path, second_yaml),
        ] {
            let workspace = restored
                .iter()
                .find(|entry| entry.id == previous.id)
                .unwrap();
            assert_eq!(override_path(workspace), path);
            assert_eq!(workspace.port_offset, previous.port_offset);
            assert_eq!(std::fs::read_to_string(path).unwrap(), yaml);
        }
    }

    #[tokio::test]
    async fn failed_registration_preserves_the_existing_compose_override() {
        let dir = TempDir::new().unwrap();
        let state_path = dir.path().join("state.json");
        let backup = dir.path().join("state.saved");
        let registry = Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(8).0,
            Some(StateStore::new(state_path.clone())),
        );
        std::fs::write(
            dir.path().join("compose.yml"),
            "services:\n  app:\n    ports:\n      - '18640:80'\n",
        )
        .unwrap();
        let first = registry
            .create_workspace("existing".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap();
        let override_path = isolation::workspace_compose_override_path(dir.path(), first.id);
        let original = std::fs::read(&override_path).unwrap();

        std::fs::rename(&state_path, &backup).unwrap();
        std::fs::create_dir(&state_path).unwrap();
        let failed = registry
            .create_workspace("rejected".into(), dir.path().into(), HashMap::new())
            .await;
        assert!(matches!(failed, Err(ProtoError::IoError(_))), "{failed:?}");
        assert_eq!(std::fs::read(&override_path).unwrap(), original);
        assert_eq!(registry.list_workspaces().await[0].id, first.id);
    }

    #[tokio::test]
    async fn failed_compose_install_restores_the_previous_workspace_snapshot() {
        let dir = TempDir::new().unwrap();
        let state_path = dir.path().join("state.json");
        let store = StateStore::new(state_path);
        let registry = Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(8).0,
            Some(store.clone()),
        );
        registry
            .create_workspace("existing".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap();
        let previous = store.load().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let blocked_directory = project.join(".daedalus");
        std::fs::write(&blocked_directory, "blocks the generated directory").unwrap();
        std::fs::write(project.join("compose.yml"), "services: {}\n").unwrap();
        let mut events = registry.subscribe_events();

        let result = registry
            .create_workspace(
                "blocked".into(),
                project.clone(),
                HashMap::from([("COMPOSE_PROJECT_NAME".into(), "failed-external".into())]),
            )
            .await;
        let error = result.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Failed to write the workspace Compose override")
        );
        assert_eq!(store.load().unwrap(), previous);
        assert!(
            !registry
                .retired_compose_projects
                .read()
                .await
                .contains("failed-external")
        );
        assert_eq!(registry.list_workspaces().await.len(), 1);
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));

        std::fs::remove_file(&blocked_directory).unwrap();
        let retry = registry
            .create_workspace("retry".into(), project.clone(), HashMap::new())
            .await
            .unwrap();
        assert!(isolation::workspace_compose_override_path(&project, retry.id).is_file());
    }

    #[tokio::test]
    async fn close_retry_does_not_repeat_successful_compose_teardown() {
        fn record_compose_down(
            checkout: &Path,
            project: &str,
            _environment: &HashMap<String, String>,
        ) -> Result<(), String> {
            let marker = checkout.parent().unwrap().join("compose-done");
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(marker)
                .map_err(|error| error.to_string())?;
            assert_eq!(project, "cleanup-fixture");
            Ok(())
        }

        fn remove_after_first_attempt(checkout: &Path, force: bool) -> Result<(), WorktreeError> {
            let parent = checkout.parent().unwrap();
            assert!(parent.join("compose-done").is_file());
            let marker = parent.join("git-attempted");
            if !marker.exists() {
                std::fs::write(marker, "").unwrap();
                return Err(WorktreeError::GitFailed(
                    "injected worktree removal error".into(),
                ));
            }
            worktree::remove_worktree(checkout, force)
        }

        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        std::fs::write(repo.join("compose.yml"), "services: {}\n").unwrap();
        git(&["add", "compose.yml"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "-m",
            "initial",
        ]);
        let checkout = dir.path().join("linked");
        git(&["worktree", "add", "--detach", checkout.to_str().unwrap()]);

        let registry = test_registry(dir.path());
        let workspace = registry
            .create_workspace("cleanup-fixture".into(), checkout.clone(), HashMap::new())
            .await
            .unwrap();
        assert!(workspace.panes.is_empty());
        assert_eq!(workspace.compose_teardown_available, Some(true));
        let mut events = registry.subscribe_events();
        let close = || async {
            let mut committed = false;
            let result = registry
                .close_workspace_internal(
                    workspace.id,
                    WorkspaceCloseOptions {
                        compose_down: true,
                        remove_worktree: true,
                        force_remove_worktree: true,
                        persist: true,
                    },
                    WorkspaceCleanupCommands {
                        compose_down: record_compose_down,
                        remove_worktree: remove_after_first_attempt,
                    },
                    &mut committed,
                )
                .await;
            (result, committed)
        };

        let (result, first_committed) = close().await;
        let error = result.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("injected worktree removal error")
        );
        assert!(
            first_committed,
            "successful teardown is a committed effect even without panes"
        );
        assert!(checkout.is_dir());
        assert_eq!(
            events.try_recv().unwrap(),
            ServerEvent::WorkspaceMembershipChanged
        );
        let retained = registry.list_workspaces().await;
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].id, workspace.id);
        assert_eq!(retained[0].compose_teardown_available, Some(false));

        let (result, retry_committed) = close().await;
        result.unwrap();
        assert!(retry_committed);
        assert!(!checkout.exists());
        assert!(registry.list_workspaces().await.is_empty());
    }

    #[tokio::test]
    async fn failed_worktree_snapshot_rolls_back_creation_and_allows_close_retry() {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ]);
        let state_path = dir.path().join("state.json");
        let backup = dir.path().join("state.saved");
        let registry = Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(16).0,
            Some(StateStore::new(state_path.clone())),
        );
        registry.set_worktrees_dir(dir.path().join("worktrees"));
        let original = registry
            .create_workspace("original".into(), repo.clone(), HashMap::new())
            .await
            .unwrap();
        let block_save = || {
            std::fs::rename(&state_path, &backup).unwrap();
            std::fs::create_dir(&state_path).unwrap();
        };
        let recover = || {
            std::fs::remove_dir(&state_path).unwrap();
            std::fs::rename(&backup, &state_path).unwrap();
        };
        let create = || {
            registry.create_worktree_workspace(repo.clone(), "topic".into(), true, HashMap::new())
        };
        block_save();
        assert!(matches!(create().await, Err(ProtoError::IoError(_))));
        assert_eq!(registry.list_workspaces().await.len(), 1);
        recover();
        let worktree = create().await.unwrap();

        block_save();
        let error = registry
            .close_workspace(worktree.id, false, true, false)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("registration was retained for retry")
        );
        assert!(!worktree.root_dir.exists());
        assert_eq!(registry.list_workspaces().await.len(), 2);
        recover();
        registry
            .close_workspace(worktree.id, false, true, false)
            .await
            .unwrap();
        let loaded = StateStore::new(state_path).load().unwrap();
        assert_eq!(loaded.workspaces.len(), 1);
        assert_eq!(loaded.workspaces[0].id, original.id);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn closing_workspace_releases_publication_before_waiting_for_workbench_eviction() {
        use std::time::Duration;

        let dir = TempDir::new().unwrap();
        let state_path = dir.path().join("state.json");
        let (events, _) = broadcast::channel(16);
        let registry = Arc::new(Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            events.clone(),
            Some(StateStore::new(state_path.clone())),
        ));
        let mut ids = Vec::new();
        for name in ["closing", "unrelated"] {
            let root = dir.path().join(name);
            std::fs::create_dir(&root).unwrap();
            let has_compose = name == "closing";
            if has_compose {
                std::fs::write(root.join("compose.yml"), "services: {}\n").unwrap();
            }
            let workspace = registry
                .create_workspace(name.into(), root, HashMap::new())
                .await
                .unwrap();
            assert_eq!(workspace.compose_teardown_available, Some(has_compose));
            ids.push(workspace.id);
        }
        let [closing, unrelated] = ids[..] else {
            unreachable!()
        };
        // Hold only this workspace's key, as a slow regular-file store read would.
        let held = registry.workbench_store.hold_workspace_gate(closing).await;
        let reader = registry.clone();
        let read = tokio::spawn(async move { reader.workbench(closing).await });
        let started = held.wait_for_io().await;

        let mut subscription = events.subscribe();
        let closer = registry.clone();
        let close = tokio::spawn(async move {
            let mut committed = false;
            let result = closer
                .close_workspace_internal(
                    closing,
                    WorkspaceCloseOptions {
                        compose_down: true,
                        remove_worktree: false,
                        force_remove_worktree: false,
                        persist: true,
                    },
                    WorkspaceCleanupCommands {
                        compose_down: |_, _, _| Ok(()),
                        ..WorkspaceCleanupCommands::default()
                    },
                    &mut committed,
                )
                .await;
            assert!(committed);
            result
        });
        let store = StateStore::new(state_path);
        let mut create = None;
        let observed = tokio::time::timeout(Duration::from_secs(3), async {
            assert!(matches!(
                subscription.recv().await.unwrap(),
                ServerEvent::WorkspaceMembershipChanged
            ));
            registry
                .agent_bus(unrelated, daedalus_proto::agent_bus::Request::List)
                .await
                .unwrap();
            let snapshot = store.load_snapshot().unwrap().unwrap();
            assert!(
                !snapshot
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.id == closing)
            );
            let root = dir.path().join("new-workspace");
            std::fs::create_dir(&root).unwrap();
            let creator = registry.clone();
            create = Some(tokio::spawn(async move {
                creator
                    .create_workspace("new-workspace".into(), root, HashMap::new())
                    .await
            }));
            assert_eq!(
                subscription.recv().await.unwrap(),
                ServerEvent::WorkspaceMembershipChanged
            );
            let snapshot = store.load_snapshot().unwrap().unwrap();
            assert!(
                snapshot
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.name == "new-workspace")
            );
        })
        .await;
        let eviction_pending = !close.is_finished();
        drop(held);
        assert!(read.await.unwrap().is_err());
        close.await.unwrap().unwrap();
        if let Some(create) = create {
            create.await.unwrap().unwrap();
        }
        started.expect("cold reader should acquire its key");
        assert!(eviction_pending);
        observed.expect("unrelated registration should finish while Workbench I/O is blocked");
    }

    #[tokio::test]
    async fn persistence_health_is_readable_while_the_writer_gate_is_held() {
        use daedalus_proto::PersistenceHealth;

        let broken = b"{invalid snapshot";
        for expected in [
            PersistenceHealth::NotConfigured,
            PersistenceHealth::Durable,
            PersistenceHealth::TemporarySnapshotRejected,
        ] {
            let dir = TempDir::new().unwrap();
            let path = dir.path().join("state.json");
            if expected == PersistenceHealth::TemporarySnapshotRejected {
                std::fs::write(&path, broken).unwrap();
            }
            let store = (expected != PersistenceHealth::NotConfigured)
                .then(|| StateStore::new(path.clone()));
            let registry = Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(dir.path()).unwrap(),
                broadcast::channel(8).0,
                store,
            );
            assert_eq!(
                registry.restore_persisted_workspaces().await.is_err(),
                expected == PersistenceHealth::TemporarySnapshotRejected,
            );
            let gate = registry.persist_lock.lock().await;
            let health = tokio::time::timeout(std::time::Duration::from_millis(100), async {
                registry.persistence_health()
            })
            .await;
            drop(gate);
            assert_eq!(
                health.expect("health should not wait for the writer gate"),
                Some(expected)
            );
            if expected == PersistenceHealth::TemporarySnapshotRejected {
                assert_eq!(std::fs::read(&path).unwrap(), broken);
            }
        }
    }

    #[tokio::test]
    async fn agent_bus_snapshot_follows_the_durable_workspace_registration() {
        use daedalus_proto::agent_bus::{Reply, Request};

        let dir = TempDir::new().unwrap();
        let state_path = dir.path().join("state.json");
        let create_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(dir.path()).unwrap(),
                broadcast::channel(8).0,
                Some(StateStore::new(state_path.clone())),
            )
        };
        let registry = create_registry();
        let workspace = registry
            .create_workspace("project".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap();
        let pane = registry
            .spawn_pane(
                workspace.id,
                PaneRole::Agent,
                Some(interactive_shell_command()),
                None,
                80,
                24,
                HashMap::new(),
            )
            .await
            .unwrap();
        registry
            .agent_bus(
                workspace.id,
                Request::Join {
                    name: "worker".into(),
                    pane: pane.id,
                },
            )
            .await
            .unwrap();
        let snapshot = dir.path().join(format!("agent-bus/{}.json", workspace.id));
        let original_snapshot = std::fs::read(&snapshot).unwrap();

        let backup = dir.path().join("state.saved");
        std::fs::rename(&state_path, &backup).unwrap();
        std::fs::create_dir(&state_path).unwrap();
        assert!(
            registry
                .close_workspace(workspace.id, false, false, false)
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(&snapshot).unwrap(), original_snapshot);
        std::fs::remove_dir(&state_path).unwrap();
        std::fs::rename(backup, &state_path).unwrap();

        registry.close_all().await;
        assert_eq!(std::fs::read(&snapshot).unwrap(), original_snapshot);
        let restarted = create_registry();
        assert_eq!(restarted.restore_persisted_workspaces().await.unwrap(), 1);
        assert!(matches!(
            restarted.agent_bus(workspace.id, Request::List).await.unwrap(),
            Reply::Members { participants, .. } if participants.len() == 1 && participants[0].name == "worker"
        ));
        restarted
            .close_workspace(workspace.id, false, false, false)
            .await
            .unwrap();
        assert!(!snapshot.exists());
        let reopened = restarted
            .create_workspace("project".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap();
        assert_ne!(workspace.id, reopened.id);
        assert_eq!(
            restarted
                .agent_bus(reopened.id, Request::List)
                .await
                .unwrap(),
            Reply::Members {
                orchestrator: None,
                participants: vec![],
            }
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn cancelled_agent_bus_request_keeps_workspace_lifecycle_locked() {
        use daedalus_proto::agent_bus::Request;

        let dir = TempDir::new().unwrap();
        let registry = Arc::new(Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(8).0,
            Some(StateStore::new(dir.path().join("state.json"))),
        ));
        let workspace = registry
            .create_workspace("project".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap();
        let id = workspace.id;
        let lifecycle = Arc::clone(&registry.workspaces.read().await[&id].lifecycle);
        let bus_dir = dir.path().join("agent-bus");
        std::fs::create_dir(&bus_dir).unwrap();
        let fifo = bus_dir.join(format!("{id}.json"));
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();

        let requester = registry.clone();
        let request = tokio::spawn(async move { requester.agent_bus(id, Request::List).await });
        let writer = tokio::task::spawn_blocking(move || {
            std::fs::OpenOptions::new().write(true).open(fifo).unwrap()
        })
        .await
        .unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        let still_locked = lifecycle.try_lock_owned().is_err();
        drop(writer);

        registry
            .close_workspace(id, false, false, false)
            .await
            .unwrap();
        assert!(still_locked);
    }

    #[tokio::test]
    async fn rejected_snapshots_survive_workspace_mutations() {
        for original in [br#"{ "version": 99 }"#.as_slice(), b"{invalid json"] {
            let dir = TempDir::new().unwrap();
            let state_file = dir.path().join("state.json");
            std::fs::write(&state_file, original).unwrap();
            let registry = Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(dir.path()).unwrap(),
                broadcast::channel(8).0,
                Some(StateStore::new(state_file.clone())),
            );
            assert!(registry.restore_persisted_workspaces().await.is_err());
            let ws = registry
                .create_workspace("temporary".into(), dir.path().into(), HashMap::new())
                .await
                .unwrap();
            let agent_bus_dir = dir.path().join("agent-bus");
            std::fs::create_dir(&agent_bus_dir).unwrap();
            let agent_snapshot = agent_bus_dir.join(format!("{}.json", ws.id));
            std::fs::write(&agent_snapshot, b"preserve unexamined agent state").unwrap();
            assert!(matches!(
                registry.set_project_setup(ws.id, Vec::new()).await,
                Err(ProtoError::IoError(_))
            ));
            registry
                .close_workspace(ws.id, false, false, false)
                .await
                .unwrap();
            assert_eq!(std::fs::read(state_file).unwrap(), original);
            assert_eq!(
                std::fs::read(agent_snapshot).unwrap(),
                b"preserve unexamined agent state"
            );
        }
    }

    #[tokio::test]
    async fn ambiguous_legacy_roots_survive_new_state_writes_without_becoming_active() {
        let dir = TempDir::new().unwrap();
        let store = StateStore::new(dir.path().join("state.json"));
        let unresolved = PersistedWorkspace {
            id: WorkspaceId::new(),
            name: "legacy".into(),
            manual_launch: false,
            root_dir: ".".into(),
            registered_checkout_root: None,
            awaiting_checkout_target: false,
            slot_index: 0,
            agent_preset: None,
            compose_project_name: None,
            compose_project_override: None,
            compose_requires_caller_environment: false,
        };
        let mut state = crate::persistence::PersistedState::default();
        state.workspaces.push(unresolved.clone());
        store.save(&state).unwrap();
        let registry = Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(8).0,
            Some(store.clone()),
        );
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 0);
        registry
            .create_workspace("new".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap();
        assert!(store.load().unwrap().workspaces.contains(&unresolved));
        assert_eq!(registry.list_workspaces().await.len(), 1);
    }

    #[tokio::test]
    async fn restore_failure_preserves_registration_for_restart_and_explicit_retry() {
        for restart in [true, false] {
            let dir = TempDir::new().unwrap();
            let root = dir.path().join("project");
            let other = dir.path().join("other");
            std::fs::create_dir(&root).unwrap();
            std::fs::create_dir(&other).unwrap();
            std::fs::write(
                root.join(".daedalus.toml"),
                "[agent]\npreset = \"claude\"\n[env]\nSAVED_SETUP = \"kept\"\n",
            )
            .unwrap();
            let store = StateStore::new(dir.path().join("state.json"));
            let open_registry = || {
                Registry::new_with_state_store(
                    test_supervisor(),
                    ShellIntegration::prepare(dir.path()).unwrap(),
                    broadcast::channel(8).0,
                    Some(store.clone()),
                )
            };
            let original = open_registry()
                .create_workspace_with_mode("original".into(), root.clone(), HashMap::new(), true)
                .await
                .unwrap();
            let persisted = store.load().unwrap().workspaces.remove(0);
            std::fs::write(root.join(".env"), [0xff]).unwrap();

            let unavailable = open_registry();
            assert_eq!(unavailable.restore_persisted_workspaces().await.unwrap(), 0);
            assert_eq!(
                store.load().unwrap().workspaces,
                std::slice::from_ref(&persisted)
            );
            assert!(unavailable.list_workspaces().await.is_empty());
            let other_workspace = unavailable
                .create_workspace("other".into(), other, HashMap::new())
                .await
                .unwrap();
            assert_ne!(other_workspace.slot_index, original.slot_index);
            assert!(store.load().unwrap().workspaces.contains(&persisted));

            let alias = root.join("..").join("project");
            assert!(
                unavailable
                    .create_workspace("retry".into(), alias.clone(), HashMap::new())
                    .await
                    .is_err()
            );
            assert!(store.load().unwrap().workspaces.contains(&persisted));
            std::fs::write(root.join(".env"), "PORT=21470\n").unwrap();

            let recovered = if restart {
                let registry = open_registry();
                assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 2);
                registry
                    .workspace_for_directory(root.clone())
                    .await
                    .unwrap()
            } else {
                unavailable
                    .create_workspace("retry".into(), alias, HashMap::new())
                    .await
                    .unwrap()
            };
            assert_eq!(recovered.id, original.id);
            assert_eq!(recovered.name, original.name);
            assert_eq!(recovered.root_dir, original.root_dir);
            assert_eq!(recovered.slot_index, original.slot_index);
            assert!(!recovered.needs_default_panes());
            assert_eq!(recovered.injected_env.get("SAVED_SETUP").unwrap(), "kept");
            let state = store.load().unwrap();
            assert_eq!(state.workspaces.len(), 2);
            assert!(state.workspaces.contains(&persisted));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dangling_registered_alias_preserves_workbench_and_rejects_a_new_target() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new().unwrap();
        let checkout = dir.path().join("checkout");
        let unavailable = dir.path().join("unavailable");
        let other = dir.path().join("other");
        let alias = dir.path().join("alias");
        std::fs::create_dir(&checkout).unwrap();
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join(".env"), [0xff]).unwrap();
        symlink(&checkout, &alias).unwrap();

        let store = StateStore::new(dir.path().join("state.json"));
        let open_registry = || {
            Registry::new_with_state_store(
                test_supervisor(),
                ShellIntegration::prepare(dir.path()).unwrap(),
                broadcast::channel(8).0,
                Some(store.clone()),
            )
        };
        let registry = open_registry();
        let original = registry
            .create_workspace("registered".into(), alias.clone(), HashMap::new())
            .await
            .unwrap();
        let mut document = registry.workbench(original.id).await.unwrap().document;
        document.name = "reviewed settings".into();
        registry
            .update_workbench(original.id, Some(0), document.clone())
            .await
            .unwrap();
        registry.close_all().await;
        drop(registry);

        std::fs::rename(&checkout, &unavailable).unwrap();
        assert!(alias.is_symlink() && !alias.exists());
        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 0);
        let pending = store.load().unwrap().workspaces;
        assert_eq!(
            pending.len(),
            1,
            "a dangling alias still names a registered root"
        );
        assert_eq!(pending[0].id, original.id);
        assert_eq!(pending[0].root_dir, alias);
        drop(registry);

        std::fs::remove_file(&alias).unwrap();
        symlink(&other, &alias).unwrap();
        let registry = open_registry();
        assert_eq!(registry.restore_persisted_workspaces().await.unwrap(), 0);
        assert_eq!(store.load().unwrap().workspaces[0].id, original.id);
        assert!(matches!(
            registry.create_workspace("wrong".into(), alias.clone(), HashMap::new()).await,
            Err(ProtoError::InvalidRequest(message)) if message.contains("checkout target changed")
        ));

        std::fs::rename(unavailable, &checkout).unwrap();
        std::fs::remove_file(&alias).unwrap();
        symlink(&checkout, &alias).unwrap();
        let recovered = registry
            .create_workspace("retry".into(), alias, HashMap::new())
            .await
            .unwrap();
        assert_eq!(recovered.id, original.id);
        assert_eq!(recovered.slot_index, original.slot_index);
        let state = registry.workbench(recovered.id).await.unwrap();
        assert_eq!(state.revision, 1);
        assert_eq!(state.document, document);
        assert!(!store.load().unwrap().workspaces[0].awaiting_checkout_target);
    }

    #[tokio::test]
    async fn persistence_saves_on_create_close_and_restores_dormant_skipping_deleted_dirs() {
        let dir = TempDir::new().unwrap();
        let state_path = dir.path().join("state").join("state.json");
        let keep_dir = dir.path().join("keep");
        let drop_dir = dir.path().join("drop");
        std::fs::create_dir_all(&keep_dir).unwrap();
        std::fs::create_dir_all(&drop_dir).unwrap();
        std::fs::write(
            keep_dir.join(".daedalus.toml"),
            "[agent]\npreset = \"agy\"\n[env]\nSECRET_ENV = \"should_not_be_in_state_json\"\n",
        )
        .unwrap();

        let reg1 = Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(64).0,
            Some(StateStore::new(state_path.clone())),
        );
        let ws_keep = reg1
            .create_workspace("keep".to_string(), keep_dir.clone(), HashMap::new())
            .await
            .unwrap();
        let ws_drop = reg1
            .create_workspace("drop".to_string(), drop_dir.clone(), HashMap::new())
            .await
            .unwrap();

        let raw_json = std::fs::read_to_string(&state_path).unwrap();
        assert!(
            !raw_json.contains("should_not_be_in_state_json"),
            "state.json must not persist raw [env] values: {raw_json}"
        );

        // Clean shutdown must preserve state.json.
        reg1.close_all().await;
        assert!(state_path.is_file());

        // Discovery is refreshed on restore, including for entries written by older daemons.
        assert!(ws_keep.project.tools.is_empty());
        std::fs::write(keep_dir.join("pyproject.toml"), "").unwrap();

        // Delete drop_dir before restart.
        std::fs::remove_dir_all(&drop_dir).unwrap();

        let reg2 = Registry::new_with_state_store(
            test_supervisor(),
            ShellIntegration::prepare(dir.path()).unwrap(),
            broadcast::channel(64).0,
            Some(StateStore::new(state_path.clone())),
        );
        let restored = reg2.restore_persisted_workspaces().await.unwrap();
        assert_eq!(restored, 1);

        let listed = reg2.list_workspaces().await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, ws_keep.id);
        assert_eq!(listed[0].project.tools, ["Python"]);
        assert!(listed[0].panes.is_empty());
        assert_eq!(
            listed[0].injected_env.get("SECRET_ENV").map(String::as_str),
            Some("should_not_be_in_state_json")
        );
        assert_eq!(
            listed[0]
                .manifest
                .as_ref()
                .and_then(|m| m.agent_preset.as_deref()),
            Some("agy")
        );

        // Deleted entry was pruned from state.json.
        let reloaded = StateStore::new(state_path.clone()).load().unwrap();
        assert_eq!(reloaded.workspaces.len(), 1);
        assert_ne!(reloaded.workspaces[0].id, ws_drop.id);

        // Closing workspace removes it from state.json.
        reg2.close_workspace(ws_keep.id, false, false, false)
            .await
            .unwrap();
        let after_close = StateStore::new(state_path).load().unwrap();
        assert!(after_close.workspaces.is_empty());
    }
}
