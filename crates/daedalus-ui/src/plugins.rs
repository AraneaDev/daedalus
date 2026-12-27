//! Session-scoped local plugins. Only the worker ever executes guest code.
mod runtime;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use runtime::{Runtime, Worker};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const MAX_MODULE_BYTES: usize = 1 << 20;
pub const MAX_MANIFEST_BYTES: usize = 4096;
pub const MAX_PLUGINS: usize = 16;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PluginKey {
    pub id: String,
    pub digest: [u8; 32],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Grant {
    Panel,
    Action,
    Shortcut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PluginError {
    Version,
    Denied,
    Limit,
    Trap,
    Conflict,
    Invalid,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub api: u32,
    pub id: String,
    pub panel: String,
    pub action: String,
    pub shortcut: String,
}

impl Manifest {
    fn parse(bytes: &[u8]) -> Result<Self, PluginError> {
        let manifest: Self = serde_json::from_slice(bytes).map_err(|_| PluginError::Invalid)?;
        if manifest.api != 1 {
            return Err(PluginError::Version);
        }
        let id = manifest.id.as_bytes();
        if id.len() > 64
            || !id.first().is_some_and(u8::is_ascii_alphanumeric)
            || !id
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(c))
        {
            return Err(PluginError::Invalid);
        }
        for label in [&manifest.panel, &manifest.action, &manifest.shortcut] {
            if label.is_empty()
                || label.trim() != label
                || label.len() > 128
                || label.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
            {
                return Err(PluginError::Invalid);
            }
        }
        Ok(manifest)
    }
}

/// Construct off the UI thread, then transfer ownership to the session.
pub struct Prepared {
    key: PluginKey,
    manifest: Manifest,
    runtime: Runtime,
}

impl Prepared {
    pub fn id(&self) -> &str {
        &self.key.id
    }

    pub fn new(manifest: &[u8], wasm: &[u8]) -> Result<Self, PluginError> {
        if manifest.len() > MAX_MANIFEST_BYTES || wasm.len() > MAX_MODULE_BYTES {
            return Err(PluginError::Limit);
        }
        let mut hash = Sha256::new();
        for bytes in [manifest, wasm] {
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
        let manifest = Manifest::parse(manifest)?;
        Ok(Self {
            key: PluginKey {
                id: manifest.id.clone(),
                digest: hash.finalize().into(),
            },
            manifest,
            runtime: Runtime::new(wasm)?,
        })
    }
}

#[derive(Debug)]
pub struct Status {
    pub manifest: Manifest,
    pub generation: u64,
    pub value: i32,
    pub error: Option<PluginError>,
    granted: [bool; 3],
    registered: [bool; 3],
}

impl Status {
    pub fn granted(&self, grant: Grant) -> bool {
        self.granted[grant as usize]
    }

    pub fn registered(&self, grant: Grant) -> bool {
        self.registered[grant as usize]
            && (grant != Grant::Shortcut || self.registered[Grant::Action as usize])
    }
}

#[derive(Default)]
pub struct Host {
    workers: BTreeMap<PluginKey, Worker>,
    generation: u64,
}

impl Host {
    /// Synchronous convenience for non-interactive callers.
    pub fn load(&mut self, manifest: &[u8], wasm: &[u8]) -> Result<PluginKey, PluginError> {
        self.install(Prepared::new(manifest, wasm)?)
    }

    pub fn install(&mut self, prepared: Prepared) -> Result<PluginKey, PluginError> {
        let Prepared {
            key,
            manifest,
            runtime,
        } = prepared;
        if self.workers.len() >= MAX_PLUGINS && !self.keys().any(|old| old.id == key.id) {
            return Err(PluginError::Limit);
        }
        self.generation += 1;
        let worker = Worker::spawn(
            runtime,
            Status {
                manifest,
                generation: self.generation,
                value: 0,
                error: None,
                granted: [false; 3],
                registered: [false; 3],
            },
        )?;
        self.workers.retain(|old, _| old.id != key.id);
        self.workers.insert(key.clone(), worker);
        Ok(key)
    }

    pub fn remove(&mut self, key: &PluginKey) -> bool {
        self.workers.remove(key).is_some()
    }

    pub fn keys(&self) -> impl Iterator<Item = &PluginKey> {
        self.workers.keys()
    }

    pub fn status(&self, key: &PluginKey) -> Option<&Status> {
        Some(&self.workers.get(key)?.status)
    }

    fn worker(&mut self, key: &PluginKey) -> Result<&mut Worker, PluginError> {
        self.workers.get_mut(key).ok_or(PluginError::Denied)
    }

    pub fn set_grant(
        &mut self,
        key: &PluginKey,
        grant: Grant,
        enabled: bool,
    ) -> Result<u64, PluginError> {
        self.generation += 1;
        let generation = self.generation;
        self.worker(key)?.change(grant, enabled, generation)?;
        Ok(generation)
    }

    pub fn dispatch(&mut self, key: &PluginKey, generation: u64) -> Result<(), PluginError> {
        let worker = self.worker(key)?;
        if generation != worker.status.generation {
            return Err(PluginError::Denied);
        }
        worker.enqueue(1)
    }

    /// Waits for the worker. Interactive callers use dispatch and poll instead.
    pub fn invoke(&mut self, key: &PluginKey, event: i32) -> Result<i32, PluginError> {
        self.worker(key)?.invoke(event)
    }

    /// Keep the desktop polling only while work or unpublished results remain.
    pub fn has_pending(&self) -> bool {
        self.workers.values().any(Worker::has_pending)
    }

    /// Publish all available responses without waiting on any plugin.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for worker in self.workers.values_mut() {
            changed |= worker.poll();
        }
        changed
    }
}
