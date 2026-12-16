use super::{DaedalusApp, session_actions::notice_lines};
use daedalus_proto::{
    PaneId, PaneRole, PaneStatus, WorkspaceId,
    actions_v2::{ActionRequest, AutomationRule, AutomationState, HelperLink, SavedScope},
};
use daedalus_ui::{
    bridge::UiCommand,
    state::{
        AutomationChoice::{self, *},
        ConnectionState,
        RuleKind::{self, *},
        SessionAction,
    },
};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

fn row(choice: AutomationChoice, label: impl Into<String>) -> SessionAction {
    SessionAction::Automation {
        choice,
        label: label.into(),
    }
}

fn details(rows: &mut Vec<SessionAction>, text: &str) {
    notice_lines(rows, text, |line| row(Notice, line));
}

fn trigger_label(trigger: &str) -> &str {
    match trigger {
        "runner_failed" => "Runner failed",
        "blocked" => "Needs attention",
        "done" => "Completed",
        _ => trigger,
    }
}

fn overview(state: AutomationState) -> Vec<SessionAction> {
    let mut rows = vec![row(Refresh, "Refresh status"), row(New, "Create rule…")];
    if state.saving_available {
        rows.push(row(Saved, "Create saved rule…"));
    }
    if state.rules.is_empty() {
        rows.push(row(Notice, "No live rules"));
    }
    let mut latest = HashMap::new();
    for report in state.reports {
        let entry = latest
            .entry(report.rule)
            .or_insert_with(|| (0, String::new()));
        if report.at_ms >= entry.0 {
            *entry = (report.at_ms, report.message);
        }
    }
    for mut rule in state.rules {
        let source = rule.source.short();
        let event = trigger_label(&rule.trigger);
        let status = if rule.enabled { "On" } else { "Off" };
        rows.push(row(Notice, format!("{status} · {event} · #{source}")));
        if let Some(scope) = &rule.saved {
            details(
                &mut rows,
                &match &scope.provider {
                    Some(provider) => format!("Saved · Submit to idle {provider} with empty input"),
                    None => "Saved · Always record".into(),
                },
            );
        }
        rows.push(row(
            Notice,
            match rule.target {
                Some(target) => format!("Forward trace → #{}", target.short()),
                None => "Record outcome".into(),
            },
        ));
        if let Some((_, message)) = latest.get(&rule.id) {
            details(&mut rows, &format!("Latest · {message}"));
        }
        let label = if rule.enabled {
            "Disable rule"
        } else {
            "Enable rule"
        };
        rule.enabled = !rule.enabled;
        rows.push(row(SetRule(Box::new(rule)), label));
    }
    helpers(&mut rows, &state.helpers);
    rows
}

fn helpers(rows: &mut Vec<SessionAction>, links: &[HelperLink]) {
    if links.is_empty() {
        rows.push(row(Notice, "No approved helpers"));
        return;
    }
    rows.push(row(Notice, "Approved helpers"));
    let mut children = HashMap::new();
    let mut nested = HashSet::new();
    for link in links.iter().rev() {
        children
            .entry(link.parent)
            .or_insert_with(Vec::new)
            .push(link);
        nested.insert(link.helper);
    }
    let mut pending: Vec<_> = links
        .iter()
        .rev()
        .filter(|link| !nested.contains(&link.parent))
        .map(|link| (link, 0_usize))
        .collect();
    while let Some((link, depth)) = pending.pop() {
        let id = link.helper.short();
        let parent = link.parent.short();
        let indent = "  ".repeat(depth.min(3));
        rows.push(row(Notice, format!("{indent}#{parent} → #{id}")));
        details(
            rows,
            &format!("{} → {} · {}", link.parent_name, link.name, link.status),
        );
        if link.status != "exited" {
            if link.stop_with_parent {
                rows.push(row(Notice, "Stops with parent"));
                rows.push(row(
                    Lifetime(link.helper, false),
                    format!("Keep #{id} running"),
                ));
            } else {
                rows.push(row(Notice, "Independent lifetime"));
                rows.push(row(
                    ReviewStop(link.parent, link.helper),
                    format!("Stop #{id} with parent…"),
                ));
            }
        }
        if let Some(group) = children.remove(&link.helper) {
            pending.extend(group.into_iter().map(|child| (child, depth + 1)));
        }
    }
}

fn review(
    kind: RuleKind,
    source: PaneId,
    target: Option<PaneId>,
    saved: bool,
    provider: Option<String>,
) -> Vec<SessionAction> {
    let trigger = match kind {
        ForwardFailure | RecordFailure => "runner_failed",
        RecordBlocked => "blocked",
        RecordDone => "done",
    };
    let mut rows = vec![
        row(Refresh, "Cancel"),
        row(
            Notice,
            format!("{} · #{}", trigger_label(trigger), source.short()),
        ),
    ];
    let action = if let Some(agent) = target {
        rows.push(row(Notice, format!("Forward to Agent #{}", agent.short())));
        details(&mut rows, daedalus_ui::state::FAILURE_FORWARD_SCOPE);
        if saved {
            let Some(name) = provider.as_ref() else {
                rows.push(row(Notice, "Choose a recognized Agent client."));
                return rows;
            };
            details(
                &mut rows,
                &format!("Submits automatically to idle {name} with empty input."),
            );
            "submit_failure"
        } else {
            rows.push(row(Notice, "Pastes without Enter"));
            "forward_failure"
        }
    } else {
        rows.push(row(Notice, "Record outcome"));
        "record"
    };
    if saved {
        details(
            &mut rows,
            "Saved for this workspace. Follows explicit terminal recovery.",
        );
    }
    let rule = AutomationRule {
        saved: saved.then(|| SavedScope {
            provider,
            condition: if target.is_some() {
                "idle_empty"
            } else {
                "always"
            }
            .into(),
        }),
        id: Uuid::new_v4(),
        source,
        trigger: trigger.into(),
        action: action.into(),
        target,
        enabled: true,
    };
    rows.push(row(SetRule(Box::new(rule)), "Enable this rule"));
    rows
}

impl DaedalusApp {
    pub(super) fn open_automation(&mut self) {
        if let Some(workspace_id) = self.state.active_workspace_id {
            self.request_automation(ActionRequest::AutomationStatus { workspace_id });
        }
    }

    fn request_automation(&mut self, request: ActionRequest) {
        let Some(connection) = self.state.daemon_features.automation else {
            return;
        };
        self.open_session_choices(vec![row(Notice, "Updating automation…")]);
        if !self.send_command(UiCommand::Automation {
            request: Box::new(request),
            session: self.state.action_palette.session(),
            connection,
        }) {
            self.state.action_palette.close();
            self.show_toast("Reconnect to use automation.", true);
        }
    }

    pub(super) fn receive_automation(
        &mut self,
        workspace_id: WorkspaceId,
        session: u64,
        connection: Uuid,
        result: Result<AutomationState, String>,
    ) {
        let palette = &mut self.state.action_palette;
        if !palette.is_automation()
            || palette.session() != session
            || palette.context.0 != Some(workspace_id)
            || self.state.active_workspace_id != Some(workspace_id)
            || self.state.daemon_features.automation != Some(connection)
            || self.state.connection != ConnectionState::Connected
        {
            return;
        }
        let rows = match result {
            Ok(state) => overview(state),
            Err(message) => {
                let mut rows = vec![row(Refresh, "Retry status")];
                details(&mut rows, &message);
                rows
            }
        };
        self.open_session_choices(rows);
    }

    pub(super) fn activate_automation(&mut self, choice: AutomationChoice) {
        let Some(workspace_id) = self.state.action_palette.context.0 else {
            return;
        };
        if self.state.active_workspace_id != Some(workspace_id)
            || self.state.daemon_features.automation.is_none()
            || self.state.connection != ConnectionState::Connected
        {
            self.state.action_palette.close();
            return;
        }
        let rows = match choice {
            Notice => return,
            Refresh => return self.open_automation(),
            New | Saved => {
                let saved = choice == Saved;
                vec![
                    row(Refresh, "Back to automation"),
                    row(
                        Sources(ForwardFailure, saved),
                        if saved {
                            "Runner failed → Submit trace"
                        } else {
                            "Runner failed → Forward trace"
                        },
                    ),
                    row(Sources(RecordFailure, saved), "Runner failed → Record"),
                    row(Sources(RecordBlocked, saved), "Needs attention → Record"),
                    row(Sources(RecordDone, saved), "Completed → Record"),
                ]
            }
            Sources(kind, saved) => self.terminals_for_rule(kind, None, saved),
            Targets(source, saved) => self.terminals_for_rule(ForwardFailure, Some(source), saved),
            Review(kind, source, target, saved) => {
                let provider = target
                    .and_then(|id| self.state.panes.get(&id))
                    .and_then(|pane| pane.summary.launch_preset.as_deref())
                    .and_then(daedalus_proto::canonical_agent_preset)
                    .filter(|name| *name != "shell")
                    .map(str::to_owned);
                review(kind, source, target, saved, provider)
            }
            SetRule(rule) => {
                return self.request_automation(ActionRequest::AutomationRule {
                    workspace_id,
                    rule: *rule,
                });
            }
            ReviewStop(parent, helper) => vec![
                row(Refresh, "Cancel"),
                row(Notice, format!("When #{} exits…", parent.short())),
                row(Notice, "The helper will also stop."),
                row(
                    Lifetime(helper, true),
                    format!("Stop #{} with parent", helper.short()),
                ),
            ],
            Lifetime(helper, stop_with_parent) => {
                return self.request_automation(ActionRequest::AutomationLifetime {
                    workspace_id,
                    helper,
                    stop_with_parent,
                });
            }
        };
        self.open_session_choices(rows);
    }

    fn terminals_for_rule(
        &self,
        kind: RuleKind,
        source: Option<PaneId>,
        saved: bool,
    ) -> Vec<SessionAction> {
        let mut rows = vec![row(if saved { Saved } else { New }, "Back to rule types")];
        let (role, prompt) = match (source, kind) {
            (Some(_), _) => (Some(PaneRole::Agent), "Choose target Agent"),
            (None, ForwardFailure | RecordFailure) => {
                (Some(PaneRole::Runner), "Choose source Runner")
            }
            _ => (None, "Choose source terminal"),
        };
        rows.push(row(Notice, prompt));
        if let Some(workspace) = self.state.active_workspace() {
            for pane in self.state.workspace_panes(workspace) {
                if matches!(pane.status, PaneStatus::Exited { .. })
                    || role.is_some_and(|required| pane.role != required)
                {
                    continue;
                }
                let choice = match source {
                    Some(runner) => Review(kind, runner, Some(pane.id), saved),
                    None if kind == ForwardFailure => Targets(pane.id, saved),
                    None => Review(kind, pane.id, None, saved),
                };
                let name = pane
                    .assignment_id
                    .as_deref()
                    .unwrap_or_else(|| pane.role.label());
                rows.push(row(choice, format!("#{} · {name}", pane.id.short())));
            }
        }
        if rows.len() == 2 {
            rows.push(row(Notice, "No matching live terminals"));
        }
        rows
    }
}
