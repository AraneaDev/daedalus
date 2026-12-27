//! Reconnectable commands on a single daemon.
use crate::{PaneId, WorkspaceId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct JobKey {
    pub instance: Uuid,
    pub job: Uuid,
    pub pane: PaneId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobRequest {
    Run {
        workspace: WorkspaceId,
        argv: Vec<String>,
    },
    Read {
        key: JobKey,
        after: u64,
    },
    Interrupt(JobKey),
    Remove(JobKey),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobPage {
    /// Absolute byte offset to request next, including any discarded prefix.
    pub next: u64,
    pub bytes: Vec<u8>,
    pub truncated: bool,
    /// Present only on the final page. A signal leaves the inner code absent.
    #[serde(with = "exit_status")]
    pub exit: Option<Option<i32>>,
    /// Number of observed working-to-idle or working-to-done transitions.
    pub turn: u64,
}

// Wrap the inner option so that running and signalled do not both encode as nil.
mod exit_status {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &Option<Option<i32>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.map(|code| [code]).serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<i32>>, D::Error> {
        Ok(Option::<[Option<i32>; 1]>::deserialize(deserializer)?.map(|[code]| code))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ResponsePayload;

    #[test]
    fn job_exit_wire_preserves_signal() {
        for exit in [None, Some(None), Some(Some(17))] {
            let response = ResponsePayload::JobPage(JobPage {
                next: 4,
                bytes: b"done".to_vec(),
                truncated: false,
                exit,
                turn: 1,
            });
            let bytes = rmp_serde::to_vec_named(&response).unwrap();
            assert_eq!(
                rmp_serde::from_slice::<ResponsePayload>(&bytes).unwrap(),
                response
            );
        }
    }
}
