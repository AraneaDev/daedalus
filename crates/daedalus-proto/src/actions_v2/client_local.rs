//! Wire types shared by the daemon and the client which owns a local action.

use super::{ActionKind, ActionRequest};
use crate::actions::ActionOrigin;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_TEXT_BYTES: usize = 256 * 1024;

fn plain_field(value: &str, max: usize, multiline: bool) -> bool {
    value.len() <= max && !value.trim().is_empty() && !value.chars().any(|c| {
        (c.is_control() && !(multiline && matches!(c, '\n' | '\t'))) ||
        matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    })
}

pub fn valid_alert(event_id: &str, title: &str, body: &str, corner: Option<&str>) -> bool {
    plain_field(event_id, 128, false)
        && plain_field(title, 128, false)
        && plain_field(body, 1024, false)
        && matches!(
            corner,
            None | Some("top-left" | "top-right" | "bottom-left" | "bottom-right")
        )
}

pub fn valid_feedback(origin: &str, text: &str) -> bool {
    matches!(origin, "agent" | "person") && plain_field(text, 4096, true)
}

pub fn is_operation(id: &str) -> bool {
    ActionKind::from_id(id).is_some_and(ActionKind::is_client_local)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentKind {
    Workspace,
    WidgetTemplate,
}

impl DocumentKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Workspace => "Workspace TOML",
            Self::WidgetTemplate => "Widget-template TOML",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientType {
    Desktop,
    Browser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientSession {
    pub session_id: Uuid,
    pub client_type: ClientType,
    pub capabilities: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompt {
    pub approval_id: Uuid,
    pub requester: ActionOrigin,
    pub request: ActionRequest,
    pub expires_in_ms: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Receipt(pub Uuid);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "result", rename_all = "snake_case")]
pub enum Status {
    Pending,
    Running,
    Completed(Output),
    Declined,
    Cancelled,
    Failed(Failure),
    Expired,
    Indeterminate,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Output {
    ClipboardText { text: String },
    SelectedFile { basename: String, text: String },
    Done,
    DownloadStarted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    PermissionDenied,
    Unavailable,
    InvalidFile,
    InvalidText,
    TooLarge,
    Io,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    content = "result",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Completion {
    Completed(Output),
    Cancelled,
    Failed(Failure),
}

/// Desktop messages are authorized by their IPC connection. The browser
/// uses the same messages under its private registration credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientCommand {
    Poll,
    /// Advertise support for revision-checked, viewer-local navigation.
    PollViewer,
    /// Advertise viewer navigation, notifications and feedback draft support.
    PollInteractive,
    Begin {
        approval_id: Uuid,
    },
    Decline {
        approval_id: Uuid,
    },
    Finish {
        approval_id: Uuid,
        outcome: Completion,
    },
    Disconnect,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ClientReply {
    Prompt(Option<Box<Prompt>>),
    Ok,
}

macro_rules! redact_debug {
    ($($kind:ty),+ $(,)?) => {$(
        impl std::fmt::Debug for $kind {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(concat!(stringify!($kind), "(redacted)"))
            }
        }
    )+};
}

redact_debug!(
    Prompt,
    Receipt,
    Status,
    Output,
    Completion,
    ClientCommand,
    ClientReply
);

/// Basenames must be portable across client platforms and have a TOML suffix.
pub fn valid_basename(name: &str) -> bool {
    name.len() <= 255
        && name.len() > 5
        && name
            .get(name.len() - 5..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".toml"))
        && !name.starts_with(' ')
        && !name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        && !name.chars().any(char::is_control)
}

impl Prompt {
    pub fn title(&self) -> String {
        match &self.request {
            ActionRequest::ClipboardReadText {} => "Read clipboard text".into(),
            ActionRequest::ClipboardWriteText { .. } => "Write clipboard text".into(),
            ActionRequest::PickOpen { kind } => format!("Open {}", kind.label()),
            ActionRequest::PickSave { kind, .. } => format!("Save {}", kind.label()),
            ActionRequest::OpenUrl { .. } => "Open link".into(),
            ActionRequest::OpenEditor { .. } => "Open in editor".into(),
            _ => "Local action request".into(),
        }
    }

    pub fn target(&self) -> String {
        match &self.request {
            ActionRequest::ClipboardReadText {} => {
                "Clipboard text will be returned to the requester.".into()
            }
            ActionRequest::ClipboardWriteText { text } => {
                format!("Replace the clipboard with {} bytes of text.", text.len())
            }
            ActionRequest::PickOpen { .. } => {
                "The selected filename and file text will be returned to the requester.".into()
            }
            ActionRequest::PickSave { basename, text, .. } => {
                format!("{basename} · {} bytes", text.len())
            }
            ActionRequest::OpenUrl { url } => url.clone(),
            ActionRequest::OpenEditor { path, line, column } => {
                let mut target = path.display().to_string();
                if let Some(line) = line {
                    target.push_str(&format!(" · Line {line}"));
                }
                if let Some(column) = column {
                    target.push_str(&format!(" · Column {column}"));
                }
                target
            }
            _ => String::new(),
        }
    }

    pub fn approval_label(&self) -> &'static str {
        match &self.request {
            ActionRequest::ClipboardReadText {} => "Share clipboard once",
            ActionRequest::ClipboardWriteText { .. } => "Replace clipboard once",
            ActionRequest::PickOpen { .. } => "Choose TOML file",
            ActionRequest::PickSave { .. } => "Save TOML once",
            ActionRequest::OpenUrl { .. } => "Open link once",
            ActionRequest::OpenEditor { .. } => "Open editor once",
            _ => "Approve",
        }
    }

    pub fn requester_label(&self) -> &'static str {
        match self.requester {
            ActionOrigin::HumanAuthenticated => "Requested by Human (authenticated)",
            ActionOrigin::AutomationAuthenticated => "Requested by Automation (authenticated)",
            ActionOrigin::Http => "Requested through the authenticated workbench",
            _ => "Requester details unavailable",
        }
    }
}
