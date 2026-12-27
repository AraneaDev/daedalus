//! Layout history is a separate allowlist. It must never serialize a whole
//! Recovery or PersistedState, even when terminal recording is enabled.
use crate::file_read::open_regular_file;
use crate::persistence::{
    PersistedState, PersistedWorkspace, StateStore, replace_bytes_and_sync, write_json_and_sync,
};
use crate::recovery::{Recovery, SavedPane};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId, actions_v2::TerminalTasks};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const KEEP: usize = 12;
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct SavedLayout {
    version: u32,
    project_order: Vec<PathBuf>,
    workspaces: Vec<LayoutWorkspace>,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct LayoutWorkspace {
    id: WorkspaceId,
    name: String,
    root_dir: PathBuf,
    registered_checkout_root: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registered_worktree: Option<crate::persistence::RegisteredWorktree>,
    slot_index: u16,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    trees: daedalus_proto::task_tree::Trees,
    tasks: TerminalTasks,
    panes: Vec<LayoutPane>,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct LayoutPane {
    id: PaneId,
    role: PaneRole,
    cwd: PathBuf,
    name: String,
    assignment_id: Option<String>,
}

impl SavedLayout {
    fn project(state: &PersistedState) -> Self {
        let workspaces = state
            .workspaces
            .iter()
            .map(|ws| {
                let mut tasks = ws.recovery.tasks.clone();
                tasks.revision = 0;
                LayoutWorkspace {
                    id: ws.id,
                    name: ws.name.clone(),
                    root_dir: ws.root_dir.clone(),
                    registered_checkout_root: ws.registered_checkout_root.clone(),
                    registered_worktree: ws.registered_worktree.clone(),
                    slot_index: ws.slot_index,
                    trees: ws.recovery.trees.clone(),
                    tasks,
                    panes: ws
                        .recovery
                        .panes
                        .iter()
                        .map(|pane| LayoutPane {
                            id: pane.id,
                            role: pane.role,
                            cwd: pane.cwd.clone(),
                            name: pane.name.clone(),
                            assignment_id: pane.assignment_id.clone(),
                        })
                        .collect(),
                }
            })
            .collect();
        Self {
            version: VERSION,
            project_order: state.project_order.clone(),
            workspaces,
        }
    }

    fn restore(self, mut state: PersistedState) -> PersistedState {
        state.project_order = self.project_order;
        let mut previous = std::mem::take(&mut state.workspaces);
        state.workspaces = self
            .workspaces
            .into_iter()
            .map(|ws| {
                // Keep unrelated settings for a matching registration only.
                let mut entry = previous
                    .iter()
                    .position(|old| old.id == ws.id && old.root_dir == ws.root_dir)
                    .map(|index| previous.swap_remove(index))
                    .unwrap_or_else(|| PersistedWorkspace {
                        id: ws.id,
                        name: String::new(),
                        root_dir: ws.root_dir,
                        awaiting_checkout_target: ws.registered_checkout_root.is_some(),
                        registered_checkout_root: ws.registered_checkout_root,
                        registered_worktree: ws.registered_worktree,
                        slot_index: ws.slot_index,
                        manual_launch: true,
                        agent_preset: None,
                        compose_project_name: None,
                        compose_project_override: None,
                        compose_requires_caller_environment: false,
                        stopped: false,
                        relaunch_assignments: Vec::new(),
                        recovery: Recovery::default(),
                    });
                // Even an empty layout must suppress automatic pane provisioning.
                entry.manual_launch = true;
                entry.name = ws.name;
                entry.slot_index = ws.slot_index;
                // A restore is a shared task edit. Invalidate pre-restart
                // writes even when the previous task list was empty.
                let mut tasks = ws.tasks;
                tasks.revision = entry.recovery.tasks.revision.saturating_add(1);
                entry.recovery = Recovery {
                    records: entry.recovery.records,
                    observed_exits: Default::default(),
                    // A layout import cannot authorize automatic delivery.
                    rules: entry
                        .recovery
                        .rules
                        .into_iter()
                        .map(|mut rule| {
                            rule.enabled = false;
                            rule
                        })
                        .collect(),
                    trees: ws.trees,
                    tasks,
                    history_enabled: false,
                    panes: ws
                        .panes
                        .into_iter()
                        .map(|pane| SavedPane {
                            auto_shell: false,
                            id: pane.id,
                            role: pane.role,
                            cwd: pane.cwd,
                            name: pane.name,
                            assignment_id: pane.assignment_id,
                            history: String::new(),
                            reporter: None,
                            binding: None,
                            previous: String::new(),
                            resume: None,
                            excluded: false,
                            captured: None,
                            resumed: false,
                        })
                        .collect(),
                };
                entry
            })
            .collect();
        state.workspace_setups.retain(|setup| {
            state
                .workspaces
                .iter()
                .any(|ws| ws.id == setup.workspace_id)
        });
        crate::recovery::normalize(&mut state.workspaces);
        state
    }
}

pub(crate) fn directory(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".layouts");
    name.into()
}

fn private_directory(dir: &Path) -> io::Result<bool> {
    let meta = match fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() {
        return Err(io::Error::other("expected a layout directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("layout directory must be private (0700)"));
        }
    }
    Ok(true)
}

fn read_layout(path: &Path) -> io::Result<SavedLayout> {
    let layout: SavedLayout =
        serde_json::from_reader(io::BufReader::new(open_regular_file(path)?))?;
    if layout.version != VERSION {
        return Err(io::Error::other("unsupported layout version"));
    }
    Ok(layout)
}

fn save_layout_generation(dir: &Path, layout: &SavedLayout) -> io::Result<()> {
    let mut files = Vec::new();
    if private_directory(dir)? {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(number) = name
                .to_str()
                .and_then(|s| s.strip_suffix(".json"))
                .and_then(|s| s.parse::<u64>().ok())
                && name == format!("{number}.json").as_str()
                && entry.file_type()?.is_file()
            {
                files.push((number, entry.path()));
            }
        }
    }
    files.sort_unstable_by_key(|(number, _)| std::cmp::Reverse(*number));
    let mut keep = 0;
    let mut prune = Vec::new();
    for (index, (_, path)) in files.iter().enumerate() {
        let Ok(old) = read_layout(path) else { continue };
        if old == *layout {
            if index == 0 {
                return Ok(());
            }
            prune.push(path);
        } else {
            keep += 1;
            if keep >= KEEP {
                prune.push(path);
            }
        }
    }
    let next = files
        .first()
        .map_or(0, |(number, _)| *number)
        .checked_add(1)
        .ok_or_else(|| io::Error::other("layout generation number exhausted"))?;
    if !write_json_and_sync(&dir.join(format!("{next}.json")), layout)? {
        return Err(io::Error::other("layout directory sync failed"));
    }
    for path in prune {
        fs::remove_file(path)?;
    }
    Ok(())
}

impl StateStore {
    pub(crate) fn record_layout(&self, state: &PersistedState) {
        let dir = directory(self.path());
        if let Err(error) = save_layout_generation(&dir, &SavedLayout::project(state)) {
            tracing::warn!(path = %dir.display(), %error, "could not save layout history");
        }
    }

    /// Only startup may consume an offline selection. Ordinary reads never replace state.
    pub(crate) fn load_for_restore(&self) -> io::Result<Option<PersistedState>> {
        let dir = directory(self.path());
        let marker = dir.join("restore-next");
        let selected = match private_directory(&dir).and_then(|exists| {
            if exists {
                marker.try_exists()
            } else {
                Ok(false)
            }
        }) {
            Ok(selected) => selected,
            Err(error) => {
                tracing::warn!(path = %dir.display(), %error, "layout history unavailable");
                return self.load_snapshot();
            }
        };
        if !selected {
            let state = self.load_snapshot()?;
            if let Some(state) = &state {
                self.record_layout(state);
            }
            return Ok(state);
        }
        let mut selection = String::new();
        open_regular_file(&marker)?
            .take(64)
            .read_to_string(&mut selection)?;
        if selection.len() == 64 {
            return Err(io::Error::other("layout selection too long"));
        }
        let number = selection
            .trim()
            .parse::<u64>()
            .map_err(|_| io::Error::other("expected a layout number in restore-next"))?;
        let path = dir.join(format!("{number}.json"));
        let layout = read_layout(&path).map_err(|err| {
            io::Error::new(err.kind(), format!("cannot read {}: {err}", path.display()))
        })?;
        let current = match self.load_snapshot() {
            Ok(state) => state.unwrap_or_default(),
            Err(_) => {
                let backup = dir.join(format!("preserved-{}", Uuid::new_v4()));
                let mut bytes = Vec::new();
                open_regular_file(self.path())?.read_to_end(&mut bytes)?;
                if !replace_bytes_and_sync(&backup, &bytes)? {
                    return Err(io::Error::other(
                        "could not confirm preservation of original state",
                    ));
                }
                tracing::warn!(path = %backup.display(), "preserved rejected state before layout recovery");
                PersistedState::default()
            }
        };
        let state = layout.restore(current);
        // Rotation can prune the selected file. Retain both it and the
        // request until the replacement state is durable.
        if !self.save_primary(&state)? {
            return Err(io::Error::other("could not confirm layout replacement"));
        }
        fs::remove_file(marker)?;
        #[cfg(unix)]
        fs::File::open(&dir)?.sync_all()?;
        self.record_layout(&state);
        tracing::info!(path = %path.display(), "restored selected layout");
        Ok(Some(state))
    }
}

#[cfg(test)]
mod tests {
    use crate::persistence::{PersistedState, StateStore};
    use std::fs;

    fn layout(index: usize) -> PersistedState {
        PersistedState {
            project_order: vec![std::env::temp_dir().join(index.to_string())],
            ..Default::default()
        }
    }

    #[test]
    fn phase_09_tree_layout_generation() {
        use super::{LayoutPane, LayoutWorkspace, SavedLayout, VERSION};
        use daedalus_proto::{
            PaneId, PaneRole, WorkspaceId,
            actions_v2::TerminalTask,
            task_tree::{Axis, SplitNode, from_flat},
        };
        let temp = tempfile::tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state.json"));
        let tab = TerminalTask {
            id: uuid::Uuid::new_v4(),
            name: "Deploy".into(),
            panes: vec![PaneId::new(), PaneId::new(), PaneId::new()],
            vertical: false,
            ratio: 40,
        };
        let key = tab.id.to_string();
        let mut tree = from_flat(&tab).unwrap();
        if let SplitNode::Split { second, .. } = &mut tree
            && let SplitNode::Split { axis, .. } = second.as_mut()
        {
            *axis = Axis::Vertical;
        }
        let workspace = LayoutWorkspace {
            id: WorkspaceId::new(),
            name: "Demo".into(),
            root_dir: temp.path().into(),
            registered_checkout_root: None,
            registered_worktree: None,
            slot_index: 0,
            panes: tab
                .panes
                .iter()
                .map(|&id| LayoutPane {
                    id,
                    role: PaneRole::Service,
                    cwd: temp.path().into(),
                    name: "Shell".into(),
                    assignment_id: None,
                })
                .collect(),
            tasks: super::TerminalTasks {
                tabs: vec![tab],
                ..Default::default()
            },
            trees: [(key.clone(), tree.clone())].into(),
        };
        let mut state = SavedLayout {
            version: VERSION,
            project_order: vec![],
            workspaces: vec![workspace],
        }
        .restore(Default::default());
        store.save(&state).unwrap();
        state.workspaces[0].recovery.trees.clear();
        store.save(&state).unwrap();
        fs::write(temp.path().join("state.json.layouts/restore-next"), "1\n").unwrap();
        let restored = store.load_for_restore().unwrap().unwrap();
        assert_eq!(restored.workspaces[0].recovery.trees[&key], tree);
        assert!(
            restored.workspaces[0].recovery.tasks.revision
                > state.workspaces[0].recovery.tasks.revision
        );
    }

    #[test]
    fn phase_06_generation_corrupt_latest() {
        let temp = tempfile::tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state.json"));
        let dir = temp.path().join("state.json.layouts");
        store.save(&layout(1)).unwrap();
        store.save(&layout(2)).unwrap();
        fs::write(store.path(), b"broken").unwrap();
        assert!(store.load().is_err());
        fs::write(dir.join("restore-next"), "1\n").unwrap();
        assert_eq!(store.load_for_restore().unwrap(), Some(layout(1)));
        assert_eq!(store.load().unwrap(), layout(1));
        assert!(
            fs::read_dir(dir)
                .unwrap()
                .flatten()
                .any(|e| fs::read(e.path()).is_ok_and(|bytes| bytes == b"broken"))
        );
    }

    #[test]
    fn phase_06_generation_write_failed() {
        let temp = tempfile::tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state.json"));
        let dir = temp.path().join("state.json.layouts");
        for index in 1..=12 {
            store.save(&layout(index)).unwrap();
        }
        let latest = dir.join("12.json");
        let before = fs::read(&latest).unwrap();
        fs::create_dir(dir.join("13.json")).unwrap();
        store.save(&layout(13)).unwrap();
        assert_eq!(fs::read(latest).unwrap(), before);
        assert!(dir.join("1.json").exists());
    }

    #[test]
    fn phase_06_generation_retention_and_permissions() {
        let temp = tempfile::tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state.json"));
        let dir = temp.path().join("state.json.layouts");
        for index in (1..=13).chain([13, 12]) {
            store.save(&layout(index)).unwrap();
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 12);
        assert!(!dir.join("1.json").exists());
        assert!(!dir.join("12.json").exists());
        assert!(dir.join("14.json").is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(dir.join("14.json"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn phase_06_failed_preservation_prevents_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state.json"));
        let dir = temp.path().join("state.json.layouts");
        store.save(&layout(1)).unwrap();
        fs::remove_file(store.path()).unwrap();
        fs::create_dir(store.path()).unwrap();
        fs::write(dir.join("restore-next"), "1").unwrap();
        assert!(store.load_for_restore().is_err());
        assert!(store.path().is_dir());
        assert!(dir.join("restore-next").exists());
    }

    #[test]
    fn phase_06_bad_selection_does_not_consume_newer_state() {
        let temp = tempfile::tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state.json"));
        let dir = temp.path().join("state.json.layouts");
        store.save(&layout(1)).unwrap();
        let newer = br#"{"version":99}"#;
        fs::write(store.path(), newer).unwrap();
        for selection in ["../state.json", "999"] {
            fs::write(dir.join("restore-next"), selection).unwrap();
            assert!(store.load_for_restore().is_err());
            assert_eq!(fs::read(store.path()).unwrap(), newer);
        }
        fs::write(dir.join("restore-next"), "1").unwrap();
        assert_eq!(store.load_for_restore().unwrap(), Some(layout(1)));
        assert!(
            fs::read_dir(dir)
                .unwrap()
                .flatten()
                .any(|e| fs::read(e.path()).is_ok_and(|bytes| bytes == newer))
        );
    }

    #[test]
    fn phase_06_history_failure_does_not_disable_healthy_state() {
        let temp = tempfile::tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state.json"));
        fs::write(temp.path().join("state.json.layouts"), "unrelated file").unwrap();
        store.save(&layout(1)).unwrap();
        assert_eq!(store.load_for_restore().unwrap(), Some(layout(1)));
    }

    #[cfg(unix)]
    #[test]
    fn phase_06_failed_replacement_retries_selected_layout() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let store = StateStore::new(temp.path().join("state.json"));
        store.save(&layout(1)).unwrap();
        store.save(&layout(2)).unwrap();
        let marker = temp.path().join("state.json.layouts/restore-next");
        fs::write(&marker, "1").unwrap();
        // Keep the marker writable while denying atomic replacement of state.json.
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o500)).unwrap();
        if fs::write(temp.path().join("probe"), "").is_ok() {
            // A privileged process can bypass the directory permissions.
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
            return;
        }
        let result = store.load_for_restore();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert_eq!(store.load().unwrap(), layout(2));
        assert_eq!(fs::read_to_string(&marker).unwrap(), "1");
        assert_eq!(store.load_for_restore().unwrap(), Some(layout(1)));
        assert!(!marker.exists());
    }
}
