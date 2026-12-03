use daedalus_proto::{ActivityCursor, ActivityEntry, ActivityKind};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceActivityRow {
    Refresh {
        pending: bool,
    },
    Notice(String),
    Entry {
        cursor: ActivityCursor,
        entry: ActivityEntry,
        has_terminal: bool,
    },
}

impl WorkspaceActivityRow {
    pub fn label(&self) -> String {
        match self {
            Self::Refresh { .. } => "Check for new activity".into(),
            Self::Notice(message) => message.clone(),
            Self::Entry { entry, .. } => {
                let time = elapsed_label(entry.at_ms);
                let description = match entry.kind {
                    ActivityKind::AgentOutput { abs_row, .. } => {
                        format!("Agent output · Row {}", abs_row.saturating_add(1))
                    }
                    ActivityKind::Ports { bound } => format!("Bound ports · {bound}"),
                    ActivityKind::Containers { total, unhealthy } => {
                        format!("Containers · {total} total, {unhealthy} unhealthy")
                    }
                    _ => entry.kind.to_string(),
                };
                format!("{time} · {description}")
            }
        }
    }

    pub fn can_activate(&self) -> bool {
        matches!(
            self,
            Self::Refresh { pending: false }
                | Self::Entry {
                    has_terminal: true,
                    ..
                }
        )
    }

    pub fn action_label(&self) -> Option<&'static str> {
        match self {
            Self::Entry {
                has_terminal: true,
                entry,
                ..
            } => Some(match entry.kind {
                ActivityKind::AgentOutput { .. } => "View recorded output",
                _ => "Focus terminal",
            }),
            _ => None,
        }
    }
}

fn elapsed_label(at_ms: u64) -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_sub(at_ms / 1000);
    match seconds {
        0 => "Just now".into(),
        1..60 => format!("{seconds} sec ago"),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} hr ago", seconds / 3600),
        86400..172800 => "1 day ago".into(),
        _ => format!("{} days ago", seconds / 86400),
    }
}
