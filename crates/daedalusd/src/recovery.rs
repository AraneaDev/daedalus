//! Private restart metadata. No command, environment or terminal input is serialized.
use daedalus_proto::{PaneId, PaneRole};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;
use uuid::Uuid;

pub(crate) const HISTORY_PER_PANE: usize = 16 * 1024;
pub(crate) const HISTORY_TOTAL: usize = 256 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recovery {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) trees: daedalus_proto::task_tree::Trees,
    #[serde(default, skip_serializing_if = "empty_tasks")]
    pub(crate) tasks: daedalus_proto::actions_v2::TerminalTasks,
    #[serde(default)]
    pub(crate) history_enabled: bool,
    #[serde(default)]
    pub(crate) panes: Vec<SavedPane>,
}

fn empty_tasks(tasks: &daedalus_proto::actions_v2::TerminalTasks) -> bool {
    tasks == &Default::default()
}

impl Recovery {
    pub(crate) fn empty(&self) -> bool {
        !self.history_enabled
            && self.trees.is_empty()
            && self.panes.is_empty()
            && empty_tasks(&self.tasks)
    }

    pub(crate) fn remove(&mut self, id: PaneId) {
        self.panes.retain(|pane| pane.id != id);
        self.update_task_pane(id, None);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedPane {
    pub id: PaneId,
    pub role: PaneRole,
    pub cwd: PathBuf,
    pub name: String,
    pub assignment_id: Option<String>,
    pub resume: Option<Session>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub history: String,
    // Clearing or disabling recording must not recapture the same screen.
    #[serde(skip)]
    pub excluded: bool,
    #[serde(skip)]
    pub captured: Option<Instant>,
    /// An exited, unsuccessful native resume may be replaced by a fresh shell.
    #[serde(skip)]
    pub resumed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Session {
    Claude(Uuid),
    Codex(Uuid),
}

impl Session {
    pub(crate) fn recognize(role: PaneRole, argv: Option<&[String]>) -> Option<Self> {
        if role != PaneRole::Agent {
            return None;
        }
        let (program, args) = argv?.split_first()?;
        let program = Path::new(program).file_name()?.to_str()?;
        let program = program.strip_suffix(".exe").unwrap_or(program);
        let (provider, id): (fn(Uuid) -> Self, _) = match (program, args) {
            ("codex", [verb, id, ..]) if verb == "resume" => (Self::Codex, id.as_str()),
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
                let id = match flag.split_once('=') {
                    Some(("--resume" | "--session-id", id)) => id,
                    None if matches!(flag.as_str(), "--resume" | "--session-id") => {
                        args.get(index + 1)?
                    }
                    _ => return None,
                };
                (Self::Claude, id)
            }
            _ => return None,
        };
        let uuid = Uuid::parse_str(id).ok()?;
        (!uuid.is_nil() && uuid.to_string().eq_ignore_ascii_case(id)).then(|| provider(uuid))
    }

    pub(crate) fn label(self) -> String {
        match self {
            Self::Claude(id) => format!("Claude Code · {id}"),
            Self::Codex(id) => format!("Codex · {id}"),
        }
    }

    pub(crate) fn argv(self) -> Vec<String> {
        match self {
            Self::Claude(id) => vec!["claude".into(), "--resume".into(), id.to_string()],
            Self::Codex(id) => vec!["codex".into(), "resume".into(), id.to_string()],
        }
    }
}

pub(crate) fn plain(c: char) -> bool {
    !c.is_control()
        && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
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
            if pane.role != PaneRole::Agent
                || matches!(pane.resume, Some(Session::Claude(id) | Session::Codex(id)) if id.is_nil())
            {
                pane.resume = None;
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
