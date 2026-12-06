//! Command payload types shared by the UI and the bridge. A leaf module: it imports nothing
//! from the rest of daedalus-ui.

use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Default, Clone)]
pub struct WorkspaceScope(Arc<AtomicBool>);

impl WorkspaceScope {
    pub fn retire(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_current(&self) -> bool {
        !self.0.load(Ordering::Acquire)
    }
}

#[derive(Clone, Debug)]
pub struct TerminalLaunchOptions {
    pub command: Option<Vec<String>>,
    pub shell: Option<String>,
    pub env: HashMap<String, String>,
}
