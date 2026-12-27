//! Private restart metadata. No command, environment or terminal input is serialized.
mod identity;
mod opencode;
#[cfg(target_os = "linux")]
mod pi;
use daedalus_proto::{PaneId, PaneRole};
pub(crate) use identity::{Binding, Scope};
use opencode::OpenCodeId;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;
use uuid::Uuid;

pub(crate) const HISTORY_PER_PANE: usize = 16 * 1024;
pub(crate) const HISTORY_TOTAL: usize = 256 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recovery {
    #[serde(default, skip_serializing_if = "empty_records")]
    pub(crate) records: daedalus_proto::actions_v2::TerminalRecords,
    // Prevent late exit observations from bringing back removed or evicted rows.
    #[serde(skip)]
    pub(crate) observed_exits: std::collections::HashSet<PaneId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) rules: Vec<daedalus_proto::actions_v2::AutomationRule>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) trees: daedalus_proto::task_tree::Trees,
    #[serde(default, skip_serializing_if = "empty_tasks")]
    pub(crate) tasks: daedalus_proto::actions_v2::TerminalTasks,
    #[serde(default)]
    pub(crate) history_enabled: bool,
    #[serde(default)]
    pub(crate) panes: Vec<SavedPane>,
}

fn empty_records(records: &daedalus_proto::actions_v2::TerminalRecords) -> bool {
    records == &Default::default()
}

fn empty_tasks(tasks: &daedalus_proto::actions_v2::TerminalTasks) -> bool {
    tasks == &Default::default()
}

impl Recovery {
    pub(crate) fn empty(&self) -> bool {
        self.rules.is_empty()
            && !self.history_enabled
            && self.trees.is_empty()
            && self.panes.is_empty()
            && empty_records(&self.records)
            && empty_tasks(&self.tasks)
    }

    pub(crate) fn recover_rules(&mut self, old: PaneId, new: PaneId, automatic: bool) {
        for rule in &mut self.rules {
            // A fresh shell does not inherit permission to run saved actions.
            if automatic && (rule.source == old || rule.target == Some(old)) {
                rule.enabled = false;
            }
            if rule.source == old {
                rule.source = new;
            }
            if rule.target == Some(old) {
                rule.target = Some(new);
            }
        }
    }

    pub(crate) fn remove(&mut self, id: PaneId) {
        self.panes.retain(|pane| pane.id != id);
        self.update_task_pane(id, None);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedPane {
    pub id: PaneId,
    /// Only a known ordinary shell may be opened without confirmation.
    #[serde(default)]
    pub auto_shell: bool,
    pub role: PaneRole,
    pub cwd: PathBuf,
    pub name: String,
    pub assignment_id: Option<String>,
    // Older daemons must not offer a session without checking its binding.
    #[serde(
        rename = "bound_session",
        deserialize_with = "read_session",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub resume: Option<Session>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<Binding>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub history: String,
    /// Previous daemon's read-only preview. Never sent to a PTY or saved again.
    #[serde(skip)]
    pub previous: String,
    #[serde(skip)]
    pub reporter: Option<(&'static str, Uuid, Scope)>,
    // Clearing or disabling recording must not recapture the same screen.
    #[serde(skip)]
    pub excluded: bool,
    #[serde(skip)]
    pub captured: Option<Instant>,
    /// An exited, unsuccessful native resume may be replaced by a fresh shell.
    #[serde(skip)]
    pub resumed: bool,
}

impl SavedPane {
    /// A failed resume can leave two screens. Reserve the joining newline
    /// before the viewer replaces that pane with a fresh shell.
    pub(crate) fn retained_bytes(&self) -> usize {
        self.previous.len()
            + self.history.len()
            + usize::from(!self.previous.is_empty() && !self.history.is_empty())
    }

    pub(crate) fn take_preview(&mut self) -> String {
        if self.previous.is_empty() {
            return std::mem::take(&mut self.history);
        }
        let mut preview = std::mem::take(&mut self.previous);
        if !self.history.is_empty() {
            preview.push('\n');
            preview.push_str(&self.history);
        }
        preview
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Session {
    Agy(Uuid),
    Claude(Uuid),
    Codex(Uuid),
    OpenCode(OpenCodeId),
    #[cfg(target_os = "linux")]
    Pi(Uuid),
}

// Unsupported or malformed provider metadata must leave fresh shells available.
fn read_session<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Session>, D::Error> {
    let value = serde_json::Value::deserialize(input)?;
    Ok(serde_json::from_value(value).ok())
}

pub(crate) fn validated_resume(provider: &str, session: &str) -> Option<Session> {
    let uuid = Uuid::parse_str(session).ok()?;
    if uuid.is_nil() || !uuid.to_string().eq_ignore_ascii_case(session) {
        return None;
    }
    match provider {
        "agy" => Some(Session::Agy(uuid)),
        "codex" => Some(Session::Codex(uuid)),
        "claude" => Some(Session::Claude(uuid)),
        _ => None,
    }
}

/// Fixed resume commands cannot reproduce a different profile, account or
/// directory. Apply the same rule before issuing a SessionStart credential.
pub(crate) fn session_program<'a>(program: &'a str, args: &[String]) -> Option<&'a str> {
    let name = Path::new(program).file_name()?.to_str()?;
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let overrides_scope = args.iter().take_while(|arg| *arg != "--").any(|arg| {
        let flag = arg.split_once('=').map_or(arg.as_str(), |(key, _)| key);
        match flag {
            "--account" | "--profile" | "--remote" | "--cwd" | "--cd" => true,
            "--config" | "--remote-auth-token-env" if name == "codex" => true,
            "--settings" | "--setting-sources" | "--worktree" | "--cloud" | "--teleport"
                if name == "claude" =>
            {
                true
            }
            // Short options can carry their value in the same argument.
            _ if name == "codex" => {
                flag.starts_with("-C") || flag.starts_with("-p") || flag.starts_with("-c")
            }
            _ if name == "claude" => flag.starts_with("-w"),
            _ => false,
        }
    });
    (!overrides_scope).then_some(name)
}

impl Session {
    pub(crate) fn recognize(role: PaneRole, argv: Option<&[String]>) -> Option<Self> {
        if role != PaneRole::Agent {
            return None;
        }
        let (program, args) = argv?.split_first()?;
        #[cfg(target_os = "linux")]
        if program == "pi" {
            let [offline, extensions, selector, id] = args else {
                return None;
            };
            let uuid = Uuid::parse_str(id).ok()?;
            return (offline == "--offline"
                && extensions == "--no-extensions"
                && selector == "--session"
                && !uuid.is_nil()
                && uuid.to_string() == *id)
                .then_some(Self::Pi(uuid));
        }
        // Pure-mode sessions have no plugin reporter. Check the original
        // executable before basename normalization since replay uses PATH.
        if cfg!(target_os = "linux") && program == "opencode" {
            let [mode, selector, id] = args else {
                return None;
            };
            if mode != "--pure" || selector != "--session" {
                return None;
            }
            return OpenCodeId::parse(id).map(Self::OpenCode);
        }
        let program = session_program(program, args)?;
        let id = match (program, args) {
            ("codex", [verb, id, ..]) if verb == "resume" => id.as_str(),
            // Restrict Agy to an unambiguous local conversation. A project,
            // remote selector or second flag could change the target.
            ("agy", [flag, id])
                if matches!(flag.as_str(), "--conversation" | "--resume" | "-r") =>
            {
                id.as_str()
            }
            ("agy", [arg]) => match arg.split_once('=')? {
                ("--conversation" | "--resume", id) => id,
                _ => return None,
            },
            ("claude", args) => {
                let mut flags = args
                    .iter()
                    .enumerate()
                    .take_while(|(_, arg)| *arg != "--")
                    .filter(|(_, arg)| {
                        matches!(
                            arg.split('=').next(),
                            Some(
                                "--resume"
                                    | "--session-id"
                                    | "--continue"
                                    | "-r"
                                    | "-c"
                                    | "--fork-session"
                            )
                        )
                    });
                let (index, flag) = flags.next()?;
                if flags.next().is_some() {
                    return None;
                }
                match flag.split_once('=') {
                    Some(("--resume" | "--session-id", id)) => id,
                    None if matches!(flag.as_str(), "--resume" | "--session-id") => {
                        args.get(index + 1)?
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        validated_resume(program, id)
    }

    pub(crate) fn provider(self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::Pi(_) => "pi",
            Self::OpenCode(_) => "opencode",
            Self::Agy(_) => "agy",
            Self::Codex(_) => "codex",
            Self::Claude(_) => "claude",
        }
    }

    pub(crate) fn label(self) -> String {
        match self {
            #[cfg(target_os = "linux")]
            Self::Pi(id) => format!("Pi · --offline --no-extensions --session {id}"),
            Self::OpenCode(id) => format!("OpenCode · --pure --session {}", id.as_str()),
            Self::Agy(id) => format!("Agy · {id}"),
            Self::Claude(id) => format!("Claude Code · {id}"),
            Self::Codex(id) => format!("Codex · {id}"),
        }
    }

    pub(crate) fn argv(self) -> Vec<String> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Pi(id) => vec![
                "pi".into(),
                "--offline".into(),
                "--no-extensions".into(),
                "--session".into(),
                id.to_string(),
            ],
            Self::OpenCode(id) => vec![
                "opencode".into(),
                "--pure".into(),
                "--session".into(),
                id.into(),
            ],
            Self::Agy(id) => vec!["agy".into(), "--conversation".into(), id.to_string()],
            Self::Claude(id) => vec!["claude".into(), "--resume".into(), id.to_string()],
            Self::Codex(id) => vec!["codex".into(), "resume".into(), id.to_string()],
        }
    }
}

pub(crate) fn plain(c: char) -> bool {
    !c.is_control()
        && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Prefer the most recent output when the two screens together hit a cap.
pub(crate) fn trim_previous(previous: &mut String, current: &str, budget: &mut usize) {
    let rows = 256usize.saturating_sub(current.lines().count());
    if let Some((index, _)) = previous.rmatch_indices('\n').nth(rows.saturating_sub(1)) {
        previous.drain(..=index);
    }
    if rows == 0 {
        previous.clear();
    }
    let separator = usize::from(!current.is_empty());
    let mut available = (*budget)
        .min(HISTORY_PER_PANE.saturating_sub(current.len()))
        .saturating_sub(separator);
    limit_history(previous, &mut available);
    if !previous.is_empty() {
        *budget -= previous.len() + separator;
    }
}

pub(crate) fn limit_history(text: &mut String, remaining: &mut usize) {
    text.retain(|c| c == '\n' || plain(c));
    let excess = text.len().saturating_sub(HISTORY_PER_PANE.min(*remaining));
    text.drain(..text.ceil_char_boundary(excess));
    *remaining -= text.len();
}

pub(crate) fn normalize(workspaces: &mut [crate::persistence::PersistedWorkspace]) {
    let mut budget = HISTORY_TOTAL;
    let mut seen = std::collections::HashSet::new();
    for ws in workspaces {
        ws.recovery.panes.retain(|pane| seen.insert(pane.id));
        ws.recovery.normalize_tasks();
        for pane in &mut ws.recovery.panes {
            pane.name.retain(plain);
            if pane.resume.is_some() || pane.binding.is_some() || pane.assignment_id.is_some() {
                pane.auto_shell = false;
            }
            if pane.binding.is_none()
                || pane.resume.is_none()
                || pane.role != PaneRole::Agent
                || matches!(pane.resume, Some(Session::Agy(id) | Session::Claude(id) | Session::Codex(id)) if id.is_nil())
            {
                pane.resume = None;
                pane.binding = None;
            }
            if !ws.recovery.history_enabled {
                pane.history.clear();
            }
            limit_history(&mut pane.history, &mut budget);
        }
    }
}

pub(crate) fn render(rows: impl DoubleEndedIterator<Item = daedalus_proto::GridRow>) -> String {
    let mut budget = HISTORY_PER_PANE;
    let mut lines = Vec::new();
    for row in rows.rev() {
        let mut text: String = row.cells.into_iter().map(|cell| cell.text).collect();
        text.truncate(text.trim_end().len());
        if lines.is_empty() && text.is_empty() {
            continue;
        }
        if !lines.is_empty() {
            budget -= 1;
        }
        limit_history(&mut text, &mut budget);
        lines.push(text);
        if budget == 0 {
            break;
        }
    }
    lines.reverse();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_accepts_only_explicit_direct_session_ids_and_builds_fixed_arguments() {
        let id = Uuid::new_v4();
        let value = id.to_string();
        let recognize = |args: &[&str]| {
            Session::recognize(
                PaneRole::Agent,
                Some(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>()),
            )
        };
        for args in [
            vec!["/bin/agy", "--conversation", &value],
            vec!["agy", "-r", &value],
            vec!["agy.exe", &format!("--resume={id}")],
        ] {
            let session = recognize(&args).unwrap();
            assert_eq!(session.argv(), ["agy", "--conversation", &value]);
            assert_eq!(session.label(), format!("Agy · {id}"));
        }
        for args in [
            vec!["/bin/claude", "--resume", &value, "--unknown"],
            vec!["claude", "--session-id", &value],
            vec!["claude.exe", &format!("--resume={id}")],
        ] {
            assert_eq!(
                recognize(&args).unwrap().argv(),
                ["claude", "--resume", &value]
            );
        }
        assert_eq!(
            recognize(&["codex", "resume", &value, "--other"])
                .unwrap()
                .argv(),
            ["codex", "resume", &value]
        );
        for args in [
            vec!["agy", "--continue"],
            vec!["agy", "--conversation", "latest"],
            vec!["agy", "--conversation", &value, "--remote-agent"],
            vec!["agy", "--resume", &value, "-r", &value],
            vec!["sh", "-c", "agy", "--conversation", &value],
            vec!["sh", "-c", "claude", "--resume", &value],
            vec!["claude", "--resume", "current"],
            vec!["codex", "resume", "--last"],
            vec!["claude", "--", "--resume", &value],
            vec!["claude", "--resume", &value, "--session-id", &value],
            vec!["claude", "--resume", &value, "--fork-session"],
            vec!["claude", "--resume", "00000000-0000-0000-0000-000000000000"],
            vec!["codex", "resume", &format!("{id};echo")],
        ] {
            assert!(recognize(&args).is_none());
        }
    }

    #[test]
    fn phase_08_previous_shares_history_limits_with_live_output() {
        let mut previous = "old\n".repeat(255) + "last";
        let mut budget = 32;
        trim_previous(&mut previous, &"current\n".repeat(255), &mut budget);
        assert_eq!(previous, "last");
        assert_eq!(budget, 27);
        trim_previous(
            &mut previous,
            &"x".repeat(HISTORY_PER_PANE - 2),
            &mut budget,
        );
        assert_eq!(previous, "t");
        trim_previous(&mut previous, &"x\n".repeat(256), &mut budget);
        assert!(previous.is_empty());
        assert_eq!(budget, 25);
        previous = "earlier".into();
        budget = 3;
        trim_previous(&mut previous, "later", &mut budget);
        assert_eq!(previous, "er");
        assert_eq!(budget, 0);
    }

    #[test]
    fn recovery_history_limits_utf8_bytes_and_strips_control_characters() {
        let mut budget = HISTORY_TOTAL;
        for _ in 0..HISTORY_TOTAL / HISTORY_PER_PANE {
            let mut line = format!(
                "{}abc\n\x1b\x00\r\u{9b}\u{202e}",
                "🚀".repeat(HISTORY_PER_PANE)
            );
            limit_history(&mut line, &mut budget);
            assert_eq!(line.len(), HISTORY_PER_PANE);
            assert!(line.ends_with("abc\n"));
        }
        let mut line = "more".to_owned();
        limit_history(&mut line, &mut budget);
        assert!(line.is_empty());
        let mut line = "😀abc".to_owned();
        limit_history(&mut line, &mut 4);
        assert_eq!(line, "abc");
    }
}
