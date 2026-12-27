//! The desktop owns consent. Only formatted panel text reaches the sidebar.
use super::DaedalusApp;
use daedalus_ui::{
    plugins::{
        Grant, Host, MAX_MANIFEST_BYTES, MAX_MODULE_BYTES, PluginError, PluginKey, Prepared, Status,
    },
    state::{PluginChoice, SessionAction},
};
use std::{
    io::Read,
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
use winit::keyboard::{Key, ModifiersState};

#[derive(Default)]
pub(super) struct Plugins {
    pub(super) host: Host,
    loading: Option<PendingLoad>,
}

struct PendingLoad {
    result: Receiver<Result<Prepared, String>>,
    // The chosen ID isn't known until preparation finishes. Disable must
    // also cancel a pending replacement started via Load, not only Reload.
    disabled: Vec<String>,
}

fn read_file(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NONBLOCK | nix::libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|e| e.to_string())?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err("Choose a regular file.".into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err(format!("File exceeds {limit} bytes."));
    }
    Ok(bytes)
}

fn prepare_files(json: &Path, wasm: &Path, expected: Option<&str>) -> Result<Prepared, String> {
    let manifest = read_file(json, MAX_MANIFEST_BYTES)?;
    let module = read_file(wasm, MAX_MODULE_BYTES)?;
    let prepared = Prepared::new(&manifest, &module).map_err(|e| format!("{e:?}"))?;
    if expected.is_some_and(|id| id != prepared.id()) {
        return Err("Reload requires the same plugin ID.".into());
    }
    Ok(prepared)
}

fn shortcut(status: &Status) -> Option<char> {
    let key = status.manifest.shortcut.strip_prefix("Ctrl+Alt+")?;
    match key.as_bytes() {
        [letter] if letter.is_ascii_alphabetic() => Some(letter.to_ascii_lowercase() as char),
        _ => None,
    }
}

impl Plugins {
    pub(super) fn start_load(&mut self) -> mpsc::Sender<Result<Prepared, String>> {
        let (tx, rx) = mpsc::channel();
        self.loading = Some(PendingLoad {
            result: rx,
            disabled: Vec::new(),
        });
        tx
    }

    fn disable(&mut self, key: &PluginKey) {
        self.host.remove(key);
        if let Some(load) = &mut self.loading {
            load.disabled.push(key.id.clone());
        }
    }

    fn poll_install(&mut self) -> Option<Result<PluginKey, String>> {
        let load = self.loading.as_ref()?;
        let result = match load.result.try_recv() {
            Ok(Ok(plugin)) if load.disabled.iter().any(|id| id == plugin.id()) => {
                self.loading = None;
                return None;
            }
            Ok(result) => result,
            Err(TryRecvError::Disconnected) => Err("Loader stopped.".into()),
            Err(TryRecvError::Empty) => return None,
        };
        self.loading = None;
        Some(result.and_then(|plugin| self.host.install(plugin).map_err(|e| format!("{e:?}"))))
    }

    pub(super) fn deadline(&self, now: Instant) -> Option<Instant> {
        (self.loading.is_some() || self.host.has_pending()).then(|| now + Duration::from_millis(16))
    }

    fn toggle(&mut self, key: &PluginKey, grant: Grant) -> Result<(), &'static str> {
        let status = self.host.status(key).ok_or("Plugin removed.")?;
        let enable = !status.granted(grant);
        if grant == Grant::Shortcut && enable {
            if !status.granted(Grant::Action) {
                return Err("Allow the action before its shortcut.");
            }
            let letter = shortcut(status).ok_or("Only Ctrl+Alt+letter is available to plugins.")?;
            if self.host.keys().any(|other| {
                self.host
                    .status(other)
                    .is_some_and(|s| s.granted(Grant::Shortcut) && shortcut(s) == Some(letter))
            }) {
                return Err("Another plugin already owns this shortcut.");
            }
        }
        self.host
            .set_grant(key, grant, enable)
            .map_err(|_| "Plugin stopped. Reload to try again.")?;
        if grant == Grant::Action
            && !enable
            && self
                .host
                .status(key)
                .is_some_and(|s| s.granted(Grant::Shortcut))
        {
            self.host
                .set_grant(key, Grant::Shortcut, false)
                .map_err(|_| "Plugin stopped.")?;
        }
        Ok(())
    }
}

fn row(key: &PluginKey, status: &Status, choice: PluginChoice, label: String) -> SessionAction {
    SessionAction::Plugin {
        target: Some((key.clone(), status.generation)),
        choice,
        label,
    }
}

fn controls(key: &PluginKey, status: &Status) -> Vec<SessionAction> {
    let m = &status.manifest;
    let toggle = |grant, kind, name: &str| {
        let verb = if status.granted(grant) {
            "Revoke"
        } else {
            "Allow"
        };
        row(
            key,
            status,
            PluginChoice::Toggle(grant),
            format!("{verb} {kind} · {name} · {}", key.id),
        )
    };
    let run = if status.registered(Grant::Action) {
        "Run"
    } else {
        "Unavailable"
    };
    vec![
        toggle(Grant::Panel, "panel", &m.panel),
        toggle(Grant::Action, "action", &m.action),
        toggle(Grant::Shortcut, "shortcut", &m.shortcut),
        row(
            key,
            status,
            PluginChoice::Run,
            format!("{run} · {} · {}", m.action, key.id),
        ),
        row(
            key,
            status,
            PluginChoice::Reload,
            format!("Reload {} from files · clear permissions", key.id),
        ),
        row(
            key,
            status,
            PluginChoice::Disable,
            format!("Disable {}", key.id),
        ),
    ]
}

impl DaedalusApp {
    pub(super) fn open_plugins(&mut self) {
        let mut rows = vec![SessionAction::Plugin {
            target: None,
            choice: PluginChoice::Load,
            label: "Load local plugin…".into(),
        }];
        for key in self.plugins.host.keys() {
            let Some(status) = self.plugins.host.status(key) else {
                continue;
            };
            let mut prefix = [0; 8];
            prefix.copy_from_slice(&key.digest[..8]);
            let digest = u64::from_be_bytes(prefix);
            let stopped = status
                .error
                .map_or(String::new(), |e| format!("Stopped ({e:?}) · "));
            rows.push(row(
                key,
                status,
                PluginChoice::Manage,
                format!(
                    "API {} · {digest:016x} · {stopped}{}",
                    status.manifest.api, key.id
                ),
            ));
        }
        self.open_session_choices(rows);
    }

    pub(super) fn activate_plugin(
        &mut self,
        choice: PluginChoice,
        target: Option<(PluginKey, u64)>,
        index: usize,
    ) {
        self.state.action_palette.close();
        self.request_redraw();
        if choice == PluginChoice::Load {
            self.choose_plugin(None);
            return;
        }
        let Some((key, generation)) = target else {
            return;
        };
        let Some(status) = self
            .plugins
            .host
            .status(&key)
            .filter(|s| s.generation == generation)
        else {
            self.show_toast("Plugin changed. Reopen Local plugins.", true);
            return;
        };
        match choice {
            PluginChoice::Manage => self.open_session_choices(controls(&key, status)),
            PluginChoice::Toggle(grant) => {
                let result = self.plugins.toggle(&key, grant);
                self.sync_plugin_panels();
                if let Some(status) = self.plugins.host.status(&key) {
                    self.open_session_choices(controls(&key, status));
                    self.state.action_palette.selected_index = index;
                }
                if let Err(message) = result {
                    self.show_toast(message, true);
                }
            }
            PluginChoice::Run => self.run_plugin(&key, generation),
            PluginChoice::Reload => self.choose_plugin(Some(key.id)),
            PluginChoice::Disable => {
                self.plugins.disable(&key);
                self.sync_plugin_panels();
                self.show_toast(format!("Disabled {}", key.id), false);
            }
            PluginChoice::Load => unreachable!(),
        }
    }

    fn run_plugin(&mut self, key: &PluginKey, generation: u64) {
        if let Err(error) = self.plugins.host.dispatch(key, generation) {
            self.show_toast(
                if error == PluginError::Limit {
                    "Plugin queue full or limit reached."
                } else {
                    "Plugin action unavailable."
                },
                true,
            );
        }
    }

    pub(super) fn plugin_key(&mut self, key: &Key) -> bool {
        if self.modifiers != (ModifiersState::CONTROL | ModifiersState::ALT) {
            return false;
        }
        let Key::Character(text) = key else {
            return false;
        };
        let [letter] = text.as_bytes() else {
            return false;
        };
        let host = &self.plugins.host;
        let target = host.keys().find_map(|key| {
            let status = host.status(key)?;
            (status.registered(Grant::Shortcut)
                && shortcut(status) == Some(letter.to_ascii_lowercase() as char))
            .then(|| (key.clone(), status.generation))
        });
        let Some((key, generation)) = target else {
            return false;
        };
        self.run_plugin(&key, generation);
        true
    }

    fn choose_plugin(&mut self, expected: Option<String>) {
        if self.plugins.loading.is_some() {
            self.show_toast("A plugin is still loading.", true);
            return;
        }
        let pick = |title, extension| {
            let mut dialog = rfd::FileDialog::new()
                .set_title(title)
                .add_filter(title, &[extension]);
            if let Some(window) = self.window.as_deref() {
                dialog = dialog.set_parent(window);
            }
            dialog.pick_file()
        };
        let Some(json) = pick("Choose plugin manifest", "json") else {
            return;
        };
        let Some(wasm) = pick("Choose plugin module", "wasm") else {
            return;
        };
        let tx = self.plugins.start_load();
        let loader = std::thread::Builder::new()
            .name("plugin-loader".into())
            .spawn(move || {
                let _ = tx.send(prepare_files(&json, &wasm, expected.as_deref()));
            });
        if loader.is_err() {
            self.plugins.loading = None;
            self.show_toast("Could not start plugin loader.", true);
        }
    }

    pub(super) fn poll_plugins(&mut self) {
        let mut changed = self.plugins.host.poll();
        if let Some(result) = self.plugins.poll_install() {
            match result {
                Ok(key) => {
                    changed = true;
                    self.show_toast(
                        format!(
                            "Loaded {} · all permissions off · open Local plugins",
                            key.id
                        ),
                        false,
                    );
                }
                Err(error) => self.show_toast(format!("Cannot load plugin · {error}"), true),
            }
        }
        if changed {
            // Registration replies can arrive while a control is selected. Keep
            // the reviewed target and selection stable, even across a reload.
            let palette = &mut self.state.action_palette;
            if let Some(
                [
                    SessionAction::Plugin {
                        target: Some((key, generation)),
                        choice: PluginChoice::Toggle(_),
                        ..
                    },
                    ..,
                ],
            ) = palette.session_actions.as_deref()
                && let Some(status) = self.plugins.host.status(key)
                && status.generation == *generation
            {
                palette.session_actions = Some(controls(key, status));
            }
            self.sync_plugin_panels();
            self.request_redraw();
        }
    }

    fn sync_plugin_panels(&mut self) {
        let host = &self.plugins.host;
        self.state.plugin_panels = host
            .keys()
            .filter_map(|key| {
                let s = host.status(key)?;
                s.registered(Grant::Panel)
                    .then(|| format!("{} · {} · {}", s.value, s.manifest.panel, key.id))
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_loader_bounds_files_and_checks_reload_id() {
        let dir = tempfile::tempdir().unwrap();
        let json = dir.path().join("manifest.json");
        let wasm = dir.path().join("module.wasm");
        std::fs::write(
            &json,
            include_bytes!("../../../examples/plugins/counter.json"),
        )
        .unwrap();
        std::fs::write(
            &wasm,
            wat::parse_str(include_str!("../../../examples/plugins/counter.wat")).unwrap(),
        )
        .unwrap();
        assert!(prepare_files(&json, &wasm, Some("counter")).is_ok());
        assert!(prepare_files(&json, &wasm, Some("another")).is_err());
        assert!(read_file(dir.path(), MAX_MANIFEST_BYTES).is_err());
        std::fs::write(&wasm, vec![0; MAX_MODULE_BYTES + 1]).unwrap();
        assert!(read_file(&wasm, MAX_MODULE_BYTES).is_err());
        std::fs::write(&json, vec![0; MAX_MANIFEST_BYTES + 1]).unwrap();
        assert!(read_file(&json, MAX_MANIFEST_BYTES).is_err());
    }
}
