use super::{Recap, RecapEntry, replay::excerpt};
use crate::bridge::UiEvent;
use crate::pane_view::PaneViewState;
use daedalus_proto::types::Workspace;
use daedalus_proto::{
    ActivityKind, ContainerHealth, ExternalStatus, GitWorkspaceStatus, PaneId, PaneRole,
    PortMapping, ServerEvent,
};
use std::collections::HashMap;

fn short_label(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(80)
        .collect()
}

impl Recap {
    pub(super) fn observe_live(
        &mut self,
        event: &UiEvent,
        workspaces: &[Workspace<PaneId>],
        panes: &HashMap<PaneId, PaneViewState>,
    ) {
        let workspace = |id| workspaces.iter().find(|ws| ws.id == id);
        let pane = |id: PaneId| panes.get(&id).map(|view| &view.summary);
        match event {
            UiEvent::AgentStateChanged {
                workspace_id,
                pane_id,
                state,
            } => {
                if pane(*pane_id).and_then(|p| p.agent_state) != Some(*state) {
                    self.record(*workspace_id, Some(*pane_id), || {
                        state.activity_label().into()
                    });
                }
            }
            UiEvent::WorkspaceRuntimeUpdated {
                workspace_id,
                bound_ports,
                containers,
                git_status,
                git_branch,
            } => {
                if let Some(ws) = workspace(*workspace_id) {
                    self.runtime_changes(ws, bound_ports, containers, git_status, git_branch);
                }
            }
            UiEvent::ServerEvent(ServerEvent::GridDelta(delta)) => {
                if let Some(view) = panes.get(&delta.pane_id)
                    && (view.last_seq == 0 || delta.seq > view.last_seq)
                    && delta.history_generation >= view.history_generation
                    && view.summary.role == PaneRole::Agent
                    && self.visible() != Some(view.summary.workspace_id)
                    && let Some(visit) = self.visits.get_mut(&view.summary.workspace_id)
                {
                    if let Some(line) = delta.dirty_rows.iter().rev().find_map(excerpt) {
                        visit.agent_line = Some(RecapEntry {
                            label: line,
                            pane: Some(delta.pane_id),
                        });
                    } else if visit.agent_line.is_none() {
                        visit.agent_line = Some(RecapEntry {
                            label: "Agent pane produced output".into(),
                            pane: Some(delta.pane_id),
                        });
                    }
                }
            }
            UiEvent::ServerEvent(ServerEvent::ResyncRequired { pane_id }) => {
                if let Some(p) = pane(*pane_id)
                    && self.visible() != Some(p.workspace_id)
                    && let Some(visit) = self.visits.get_mut(&p.workspace_id)
                {
                    visit.gap = true;
                }
            }
            UiEvent::ServerEvent(ServerEvent::CommandFinished {
                pane_id, exit_code, ..
            }) => {
                if let Some(p) = pane(*pane_id) {
                    self.record(p.workspace_id, Some(*pane_id), || {
                        ActivityKind::Command {
                            pane_id: *pane_id,
                            role: p.role,
                            exit_code: *exit_code,
                        }
                        .to_string()
                    });
                }
            }
            UiEvent::ServerEvent(ServerEvent::PaneExited { pane_id, exit_code }) => {
                if let Some(p) = pane(*pane_id) {
                    self.record(p.workspace_id, Some(*pane_id), || {
                        ActivityKind::Exit {
                            pane_id: *pane_id,
                            role: p.role,
                            exit_code: *exit_code,
                        }
                        .to_string()
                    });
                }
            }
            UiEvent::ServerEvent(ServerEvent::ExternalStatusUpdated {
                workspace_id,
                status,
            }) if workspace(*workspace_id).is_some_and(|ws| status_is_new(ws, status)) => {
                self.record(*workspace_id, status.pane_id, || {
                    if status.label.trim().is_empty() {
                        return format!("{} cleared status", short_label(&status.source));
                    }
                    format!(
                        "{} reported {}",
                        short_label(&status.source),
                        short_label(&status.label)
                    )
                });
            }
            _ => {}
        }
    }
    fn runtime_changes(
        &mut self,
        ws: &Workspace<PaneId>,
        bound_ports: &[PortMapping],
        containers: &[ContainerHealth],
        git_status: &Option<GitWorkspaceStatus>,
        git_branch: &Option<String>,
    ) {
        if ws.git_branch != *git_branch || ws.git_status != *git_status {
            self.record(ws.id, None, || "Git status changed".into());
        }
        if ws.bound_ports != *bound_ports {
            self.record(ws.id, None, || {
                ActivityKind::Ports {
                    bound: bound_ports.len(),
                }
                .to_string()
            });
        }
        if ws.containers != *containers {
            self.record(ws.id, None, || {
                container_change_label(&ws.containers, containers)
            });
        }
    }
}

/// The first container that appeared or changed, else the first that left.
fn container_change_label(old: &[ContainerHealth], new: &[ContainerHealth]) -> String {
    if let Some(changed) = new.iter().find(|c| !old.contains(c)) {
        let name = changed.service.as_deref().unwrap_or(&changed.name);
        let status = changed.health.as_deref().unwrap_or(&changed.state);
        format!("{} reported {}", short_label(name), short_label(status))
    } else if let Some(removed) = old.iter().find(|c| !new.contains(c)) {
        format!("{} left inventory", short_label(&removed.name))
    } else {
        "Container inventory updated".into()
    }
}

/// A status is new unless the workspace already holds a newer one from the
/// same source, or the same label, level and detail.
fn status_is_new(ws: &Workspace<PaneId>, status: &ExternalStatus) -> bool {
    !ws.external_statuses.iter().any(|old| {
        old.source == status.source
            && old.pane_id == status.pane_id
            && old.sequence.is_some() == status.sequence.is_some()
            && (old.sequence > status.sequence
                || (old.sequence.is_none() && old.updated_at_ms > status.updated_at_ms)
                || (old.label == status.label
                    && old.level == status.level
                    && old.detail == status.detail))
    })
}
