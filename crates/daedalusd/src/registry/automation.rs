//! Rules live on the workspace and are never restored with the session.
use super::Registry;
use crate::event_broadcast::Observation;
use daedalus_proto::actions_v2::{AutomationReport, AutomationRule, AutomationState};
use daedalus_proto::{
    AgentState, FailureTrace, PaneId, PaneRole, PaneStatus, ProgramState, ProtoError, ServerEvent,
    WorkspaceId,
};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, broadcast::error::RecvError};

#[derive(Default)]
pub(super) struct Rules(Vec<Entry>);

struct Entry {
    rule: AutomationRule,
    since: Instant,
    observed: Option<Instant>,
    missed: u64,
    last: Option<AutomationReport>,
}

impl Entry {
    fn report(&mut self, at: Option<Instant>, message: String) {
        self.observed = at;
        self.last = Some(AutomationReport {
            rule: self.rule.id,
            at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            message,
        });
    }

    fn outcome(&self) -> Option<AutomationReport> {
        let mut report = self.last.clone()?;
        if self.missed != 0 {
            report.message.push_str(&format!(
                " The daemon missed {} events. This rule may have missed a trigger.",
                self.missed
            ));
        }
        Some(report)
    }
}

fn same_route(a: &AutomationRule, b: &AutomationRule) -> bool {
    a.source == b.source && a.trigger == b.trigger && a.action == b.action && a.target == b.target
}

impl Registry {
    async fn rules(&self, id: WorkspaceId) -> Result<Arc<Mutex<Rules>>, ProtoError> {
        self.workspaces
            .read()
            .await
            .get(&id)
            .map(|w| w.automation.clone())
            .ok_or(ProtoError::WorkspaceNotFound(id))
    }

    pub(crate) async fn automation_status(
        &self,
        id: WorkspaceId,
    ) -> Result<AutomationState, ProtoError> {
        let helpers = self.helper_links(id).await?;
        let rules = self.rules(id).await?;
        let entries = rules.lock().await;
        Ok(AutomationState {
            rules: entries.0.iter().map(|e| e.rule.clone()).collect(),
            reports: entries.0.iter().filter_map(Entry::outcome).collect(),
            helpers,
        })
    }

    pub(crate) async fn set_automation_rule(
        &self,
        id: WorkspaceId,
        rule: AutomationRule,
    ) -> Result<(), ProtoError> {
        let _lifecycle = self.lock_workspace_lifecycle(id).await?;
        let rules = self.rules(id).await?;
        let mut entries = rules.lock().await;
        let existing = entries.0.iter().position(|e| e.rule.id == rule.id);
        // A person can still disable an existing route after a terminal closes.
        if let Some(i) = existing
            && same_route(&entries.0[i].rule, &rule)
            && (!rule.enabled || entries.0[i].rule.enabled)
        {
            entries.0[i].rule.enabled = rule.enabled;
            return Ok(());
        }
        let invalid = || {
            ProtoError::InvalidRequest(
                "Choose a live source and a supported automation route in this workspace.".into(),
            )
        };
        if rule.id.is_nil()
            || !matches!(rule.trigger.as_str(), "runner_failed" | "blocked" | "done")
        {
            return Err(invalid());
        }
        let source = self.get_pane(rule.source).await?;
        if source.workspace_id() != id
            || (rule.trigger == "runner_failed" && source.role() != PaneRole::Runner)
            || matches!(source.summary().await?.status, PaneStatus::Exited { .. })
        {
            return Err(invalid());
        }
        match (rule.action.as_str(), rule.target) {
            ("record", None) => {}
            ("forward_failure", Some(target)) if rule.trigger == "runner_failed" => {
                let agent = self.get_pane(target).await?;
                if agent.workspace_id() != id
                    || agent.role() != PaneRole::Agent
                    || matches!(agent.summary().await?.status, PaneStatus::Exited { .. })
                {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
        if rule.enabled
            && entries
                .0
                .iter()
                .any(|e| e.rule.id != rule.id && e.rule.enabled && same_route(&e.rule, &rule))
        {
            return Err(ProtoError::InvalidRequest(
                "This automation route is already enabled.".into(),
            ));
        }
        let mut entry = Entry {
            rule,
            since: Instant::now(),
            observed: None,
            missed: 0,
            last: None,
        };
        if let Some(i) = existing {
            if same_route(&entries.0[i].rule, &entry.rule) {
                entry.last = entries.0[i].last.take();
                entry.missed = entries.0[i].missed;
            }
            entries.0[i] = entry;
        } else {
            entries.0.push(entry);
        }
        Ok(())
    }

    /// One receiver per registry. Connections and replay cursors never enter this path.
    pub(crate) fn start_automation(self: &Arc<Self>) {
        let Some(mut events) = self.event_tx.listen() else {
            return;
        };
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut missed = 0u64;
            loop {
                let event = events.recv().await;
                let Some(registry) = weak.upgrade() else {
                    break;
                };
                let (at, observation) = match event {
                    Ok(event) => event,
                    Err(RecvError::Closed) => break,
                    Err(RecvError::Lagged(count)) => {
                        tracing::warn!(count, "automation missed live observations");
                        missed = missed.saturating_add(count);
                        continue;
                    }
                };
                if missed != 0 {
                    registry.report_gap(at, missed).await;
                    registry
                        .observe_helpers(&ServerEvent::WorkspaceMembershipChanged)
                        .await;
                    missed = 0;
                }
                match observation {
                    Observation::Event(event) => {
                        if let ServerEvent::AgentStateChanged {
                            pane_id,
                            state: AgentState::WaitingForApproval | AgentState::Error,
                            ..
                        } = &*event
                        {
                            registry.run_rules(at, *pane_id, "blocked", None).await;
                        }
                        if let ServerEvent::PaneExited { pane_id, exit_code } = &*event {
                            registry.observe_exit(*pane_id, *exit_code).await;
                        }
                        registry.observe_helpers(&event).await;
                    }
                    Observation::Program(source, state) => {
                        match state {
                            ProgramState::Blocked => {
                                registry.run_rules(at, source, "blocked", None).await
                            }
                            ProgramState::Done => {
                                registry.run_rules(at, source, "done", None).await
                            }
                            _ => {}
                        }
                        registry.observe_helper_program(source, state).await;
                    }
                    Observation::Failure(source, trace) => {
                        registry
                            .run_rules(at, source, "runner_failed", trace.as_deref())
                            .await
                    }
                }
            }
        });
    }

    // The shared queue loses pane IDs on overflow. Flag every potentially
    // affected route and keep the warning visible across later successes.
    async fn report_gap(&self, resumed: Instant, count: u64) {
        let workspaces: Vec<_> = self
            .workspaces
            .read()
            .await
            .values()
            .map(|w| w.automation.clone())
            .collect();
        for rules in workspaces {
            for entry in &mut rules.lock().await.0 {
                if entry.rule.enabled && entry.since <= resumed {
                    entry.missed = entry.missed.saturating_add(count);
                    entry.report(None, "Event queue overflow.".into());
                }
            }
        }
    }

    async fn run_rules(
        &self,
        at: Instant,
        source: PaneId,
        trigger: &str,
        trace: Option<&FailureTrace>,
    ) {
        let Ok(pane) = self.get_pane(source).await else {
            return;
        };
        let id = pane.workspace_id();
        let Ok(lifecycle) = self.lock_workspace_lifecycle(id).await else {
            return;
        };
        let Ok(rules) = self.rules(id).await else {
            return;
        };
        if self.get_pane(source).await.is_err()
            || (trigger == "runner_failed" && pane.role() != PaneRole::Runner)
        {
            return;
        }
        let mut entries = rules.lock().await;
        let applies = |rule: &AutomationRule| {
            rule.enabled && rule.source == source && rule.trigger == trigger
        };
        let mut writers = None;
        let _guard = if trace.is_some()
            && entries
                .0
                .iter()
                .any(|e| applies(&e.rule) && e.rule.target.is_some())
        {
            match self.agent_bus.tracked_writer_panes(id, lifecycle).await {
                Ok((panes, guard)) => {
                    writers = Some(panes);
                    guard
                }
                Err(_) => return,
            }
        } else {
            lifecycle
        };
        for entry in &mut entries.0 {
            let rule = &entry.rule;
            if !applies(rule) || at < entry.since {
                continue;
            }
            let message = match (rule.target, trace) {
                (None, _) => format!("Recorded {trigger}."),
                (Some(_), None) => "Skipped because this failure trace was superseded.".into(),
                (Some(target), Some(_))
                    if writers.as_ref().is_some_and(|w| w.contains(&target)) =>
                {
                    "Skipped because this Agent holds a write task.".into()
                }
                (Some(target), Some(trace)) => self
                    .queue_failure(id, target, trace, &rules, rule.id, at)
                    .await
                    .into(),
            };
            entry.report(Some(at), message);
        }
    }

    async fn queue_failure(
        &self,
        id: WorkspaceId,
        target: PaneId,
        trace: &FailureTrace,
        rules: &Arc<Mutex<Rules>>,
        rule: uuid::Uuid,
        at: Instant,
    ) -> &'static str {
        const UNAVAILABLE: &str = "Skipped because the selected Agent is unavailable.";
        let Ok(agent) = self.get_pane(target).await else {
            return UNAVAILABLE;
        };
        if agent.workspace_id() != id || agent.role() != PaneRole::Agent {
            return UNAVAILABLE;
        }
        let Ok(summary) = agent.summary().await else {
            return UNAVAILABLE;
        };
        if matches!(summary.status, PaneStatus::Exited { .. }) {
            return UNAVAILABLE;
        }
        if summary.agent_state == Some(AgentState::WaitingForApproval)
            || summary
                .program_status
                .is_some_and(|s| s.state == ProgramState::Blocked)
        {
            return "Skipped because the Agent needs a reply.";
        }
        // Never submit or count this as user activity. Do not wait on a full
        // PTY while holding the workspace lifecycle lock.
        match agent
            .queue_paste(
                daedalus_proto::single_line_paste(trace.prompt_text().as_bytes()),
                false,
                false,
            )
            .await
        {
            Ok(reply) => {
                let rules = Arc::downgrade(rules);
                tokio::spawn(async move {
                    let message = match reply.await {
                        Ok(Ok(())) => "Forwarded the failure trace without Enter.",
                        _ => "Could not forward the failure trace.",
                    };
                    if let Some(rules) = rules.upgrade()
                        && let Some(entry) = rules
                            .lock()
                            .await
                            .0
                            .iter_mut()
                            .find(|e| e.rule.id == rule && e.observed == Some(at))
                        && let Some(last) = &mut entry.last
                    {
                        last.message = message.into();
                    }
                });
                "Queued the failure trace without Enter."
            }
            Err(_) => UNAVAILABLE,
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
