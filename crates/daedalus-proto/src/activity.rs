use crate::{AgentState, PaneId, PaneRole, StatusLevel, WorkspaceId};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityCursor {
    pub epoch: WorkspaceId,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityPage {
    pub workspace_id: WorkspaceId,
    pub cursor: ActivityCursor,
    pub gap: bool,
    pub entries: Vec<ActivityEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub seq: u64,
    pub at_ms: u64,
    pub kind: ActivityKind,
}

impl ActivityEntry {
    pub fn pane_id(&self) -> Option<PaneId> {
        match self.kind {
            ActivityKind::AgentOutput { pane_id, .. }
            | ActivityKind::Agent { pane_id, .. }
            | ActivityKind::Command { pane_id, .. }
            | ActivityKind::Exit { pane_id, .. } => Some(pane_id),
            _ => None,
        }
    }
}

/// Bounded metadata only. Terminal bytes, commands, paths, status labels and details
/// are deliberately absent from the history representation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActivityKind {
    AgentOutput {
        pane_id: PaneId,
        abs_row: u64,
        pane_seq: u64,
        history_generation: u64,
    },
    Agent {
        pane_id: PaneId,
        state: AgentState,
    },
    Command {
        pane_id: PaneId,
        role: PaneRole,
        exit_code: i32,
    },
    Exit {
        pane_id: PaneId,
        role: PaneRole,
        exit_code: Option<i32>,
    },
    Ports {
        bound: usize,
    },
    Containers {
        total: usize,
        unhealthy: usize,
    },
    Git,
    External {
        level: StatusLevel,
    },
    ExternalCleared,
}

impl ActivityKind {
    /// The text a journal row shows. It names the output row and counts ports and
    /// containers where the recap (`Display`) describes the change.
    pub fn journal_text(&self) -> String {
        match *self {
            Self::AgentOutput { abs_row, .. } => {
                format!("Agent output · Row {}", abs_row.saturating_add(1))
            }
            Self::Ports { bound } => format!("Bound ports · {bound}"),
            Self::Containers { total, unhealthy } => {
                format!("Containers · {total} total, {unhealthy} unhealthy")
            }
            _ => self.to_string(),
        }
    }
}

impl fmt::Display for ActivityKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AgentOutput { .. } => f.write_str("Agent pane produced output"),
            Self::Agent { state, .. } => f.write_str(state.activity_label()),
            Self::Command {
                role, exit_code, ..
            } => write!(f, "{} command · exit {exit_code}", role.label()),
            Self::Exit {
                role,
                exit_code: Some(code),
                ..
            } => write!(f, "{} exited · code {code}", role.label()),
            Self::Exit { role, .. } => write!(f, "{} exited", role.label()),
            Self::Ports { bound } => write!(f, "Ports changed · {bound} bound"),
            Self::Containers { total, unhealthy } => {
                write!(f, "Containers · {total} reported, {unhealthy} unhealthy")
            }
            Self::Git => f.write_str("Git status changed"),
            Self::External { level } => write!(f, "External status · {}", level.label()),
            Self::ExternalCleared => f.write_str("External status cleared"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ResponsePayload;

    #[test]
    fn command_and_exit_text_name_the_role_with_its_label() {
        let pane_id = PaneId::new();
        let exit = |role, exit_code| ActivityKind::Exit {
            pane_id,
            role,
            exit_code,
        };
        assert_eq!(
            exit(PaneRole::Agent, Some(1)).to_string(),
            "Agent exited · code 1"
        );
        assert_eq!(exit(PaneRole::Service, None).to_string(), "Service exited");
        let command = ActivityKind::Command {
            pane_id,
            role: PaneRole::Runner,
            exit_code: 2,
        };
        assert_eq!(command.to_string(), "Runner command · exit 2");
        assert_eq!(command.journal_text(), "Runner command · exit 2");
    }

    #[test]
    fn previous_daemon_pong_defaults_to_no_journal() {
        #[derive(Serialize)]
        enum OldPayload {
            Pong {
                version: String,
                vt_backend: String,
                isolation_mode: String,
            },
        }
        let bytes = rmp_serde::to_vec_named(&OldPayload::Pong {
            version: "old".into(),
            vt_backend: "test".into(),
            isolation_mode: "local".into(),
        })
        .unwrap();
        let pong: ResponsePayload = rmp_serde::from_slice(&bytes).unwrap();
        assert!(matches!(
            pong,
            ResponsePayload::Pong(crate::PongInfo {
                journal_supported: false,
                inspect_setup_supported: false,
                ..
            })
        ));
    }
}
