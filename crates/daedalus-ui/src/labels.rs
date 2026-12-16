//! Client-local display templates. Pane identities and assignments are unchanged.
use crate::state::{AppState, WorkspaceView};
use daedalus_proto::PaneSummary;
use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Labels {
    pub workspace: String,
    pub tab: String,
    pub pane: String,
    pub title: String,
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(256)
        .collect::<String>()
        .trim()
        .to_owned()
}

// Only parse the template. Substituted strings never become template syntax.
fn expand(template: &str, value: impl Fn(&str) -> Option<String>) -> Option<String> {
    if template.trim().is_empty() || template.chars().count() > 256 {
        return None;
    }
    let mut parts = Vec::new();
    for mut part in template.split('|') {
        let mut out = String::new();
        let mut missing = false;
        while let Some((before, after)) = part.split_once('{') {
            if before.contains('}') {
                return None;
            }
            let (key, rest) = after.split_once('}')?;
            let field = clean(&value(key)?);
            missing |= field.is_empty();
            out.push_str(before);
            out.push_str(&field);
            part = rest;
        }
        if part.contains('}') {
            return None;
        }
        out.push_str(part);
        let text = clean(&out);
        if !missing && !text.is_empty() {
            parts.push(text);
        }
    }
    let result = clean(&parts.join(" · "));
    (!result.is_empty()).then_some(result)
}

impl AppState {
    pub(crate) fn format_label(
        &self,
        template: &str,
        ws: &WorkspaceView,
        pane: Option<&PaneSummary>,
        name: &str,
    ) -> Option<String> {
        expand(template, |key| {
            Some(match key {
                "workspace" => ws.name.clone(),
                "name" => name.to_owned(),
                "branch" => ws.git_branch.clone().unwrap_or_default(),
                "root" => ws.root_dir.display().to_string(),
                "publisher" => ws
                    .external_statuses
                    .last()
                    .map(|s| s.label.clone())
                    .unwrap_or_default(),
                "status" => match pane {
                    Some(p) => p.status.process_label().unwrap_or("Exited").to_owned(),
                    None => crate::presentation::workspace_rail_status(self, ws).label,
                },
                "role" => pane.map(|p| p.role.label()).unwrap_or_default().into(),
                "cwd" => pane
                    .and_then(|p| p.cwd.as_ref())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                "preset" => pane
                    .and_then(|p| p.launch_preset.clone())
                    .unwrap_or_default(),
                _ => return None,
            })
        })
    }

    pub fn window_title(&self) -> String {
        let default = "Daedalus Workbench";
        let Some(ws) = self
            .active_workspace()
            .filter(|_| !self.labels.title.is_empty())
        else {
            return default.into();
        };
        let pane = self.pane_at(self.focused_role).map(|p| &p.summary);
        let name = pane
            .and_then(|p| {
                self.terminal_names(ws)
                    .into_iter()
                    .find(|(id, _)| *id == p.id)
            })
            .map_or_else(|| ws.name.clone(), |(_, name)| name);
        self.format_label(&self.labels.title, ws, pane, &name)
            .unwrap_or_else(|| default.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_parts_skip_missing_values_and_strip_controls_without_recursion() {
        let values = |k: &str| match k {
            "branch" => Some(" \t".to_string()),
            "name" => Some("a\x1b]2;\x07{branch}|b\u{009c}\u{202e}".into()),
            _ => None,
        };
        assert_eq!(
            expand("git {branch}|{name}|tool", values).as_deref(),
            Some("a]2;{branch}|b · tool")
        );
        for template in ["", "{branch}", "{name}|{unknown}", "{name", "name}", "\n"] {
            assert_eq!(expand(template, values), None);
        }
        assert_eq!(
            expand("{name}", |_| Some("🐚".repeat(300)))
                .unwrap()
                .chars()
                .count(),
            256
        );
    }

    #[test]
    fn label_changes_preserve_terminal_identity() {
        let (mut ws, agent, _, _) = crate::state::test_support::make_workspace_with_three_panes();
        ws.git_branch = Some("main".into());
        let mut state = AppState::new();
        state.set_workspaces(vec![ws]);
        state.session_names.insert(agent, "Review".into());
        state.labels.title = "{branch}|{name}|{publisher}|{workspace}".into();
        state.labels.tab = "{status}|{role}".into();
        assert_eq!(state.window_title(), "main · Review · demo");
        let tabs = state.visible_terminal_tabs(state.active_workspace().unwrap());
        assert_eq!(tabs[0], (agent, "Idle · Agent".into()));
        assert_eq!(state.focused_pane_id(), Some(agent));
        state.labels = Labels::default();
        assert_eq!(state.window_title(), "Daedalus Workbench");
        assert_eq!(
            state.visible_terminal_tabs(state.active_workspace().unwrap())[0].1,
            "Review"
        );
    }

    #[test]
    fn label_settings_reset_to_defaults() {
        let configured =
            crate::config::UiConfig::parse("[labels]\ntitle='{workspace}|{name}'").unwrap();
        assert_eq!(configured.labels.title, "{workspace}|{name}");
        assert_eq!(
            crate::config::UiConfig::parse("").unwrap().labels,
            Labels::default()
        );
    }
}
