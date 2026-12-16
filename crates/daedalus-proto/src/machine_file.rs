//! Direct owner RPCs. The machine is an independently configured daemon ID.
use serde::{Deserialize, Serialize};

pub const LIMIT: usize = 2 * 1024 * 1024;
pub const MAX_EDITS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replacement {
    pub old: String,
    pub new: String,
}

pub const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub machine: String,
    /// Absolute UTF-8 path, or a single basename throughout a pane upload.
    pub path: String,
    pub operation: Operation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    Read,
    /// Begin one connection-local upload. None requires a new file.
    Begin {
        revision: Option<String>,
    },
    /// Create only. Explicit parent creation is deferred until commit.
    BeginCreate {
        parents: bool,
    },
    /// Use the live pane process directory on the owning daemon.
    BeginPaneUpload {
        pane_id: crate::PaneId,
    },
    Replace {
        revision: String,
        edits: Vec<Replacement>,
    },
    Append {
        offset: u64,
        bytes: Vec<u8>,
    },
    Commit {
        length: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reply {
    Content { bytes: Vec<u8>, revision: String },
    Ready,
    Written { revision: String },
}
