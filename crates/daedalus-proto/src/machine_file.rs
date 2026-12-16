//! Direct owner RPCs. The machine is an independently configured daemon ID.
use serde::{Deserialize, Serialize};

pub const LIMIT: usize = 2 * 1024 * 1024;
pub const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub machine: String,
    /// Absolute UTF-8 path on the daemon host.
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
