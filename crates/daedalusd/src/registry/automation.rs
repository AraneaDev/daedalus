//! Saved routes belong to the private workspace recovery snapshot.
//! Observations and outcomes remain local to one daemon lifetime.
use super::Registry;
use crate::event_broadcast::Observation;
use daedalus_proto::actions_v2::{AutomationReport, AutomationRule, AutomationState};
use daedalus_proto::{
    AgentState, FailureTrace, PaneId, PaneRole, PaneStatus, ProgramState, ProtoError, ServerEvent,
    WorkspaceId,
};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, broadcast::error::RecvError, oneshot};

pub(super) struct Observer {
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct Rules(Vec<Entry>);

impl Rules {
    // Recovery is authoritative even if a caller disconnected during the atomic save.
    fn synchronize(&mut self, saved: &[AutomationRule], since: Instant) {
        self.0
            .retain(|entry| entry.rule.saved.is_none() || saved.contains(&entry.rule));
        for rule in saved {
            if rule.saved.is_some()
                && !self.0.iter().any(|entry| {
                    entry.rule.id == rule.id
                        || (entry.rule.enabled && rule.enabled && same_route(&entry.rule, rule))
                })
            {
                self.0.push(Entry {
                    rule: rule.clone(),
                    since,
                    observed: None,
                    failure_ms: None,
                    missed: 0,
                    last: None,
                });
            }
        }
    }
}

struct Entry {
    rule: AutomationRule,
    since: Instant,
    observed: Option<Instant>,
    failure_ms: Option<u64>,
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

    async fn synchronized_rules(
        &self,
        id: WorkspaceId,
        rules: &Arc<Mutex<Rules>>,
    ) -> Result<tokio::sync::OwnedMutexGuard<Rules>, ProtoError> {
        let mut entries = rules.clone().lock_owned().await;
        let workspaces = self.workspaces.read().await;
        let ws = workspaces
            .get(&id)
            .ok_or(ProtoError::WorkspaceNotFound(id))?;
        entries.synchronize(&ws.recovery.rules, ws.automation_started);
        Ok(entries)
    }

    pub(crate) async fn automation_status(
        &self,
        id: WorkspaceId,
    ) -> Result<AutomationState, ProtoError> {
        // Legacy readers reject additional fields and only understand paste without Enter.
        let mut state = self.saved_automation_status(id).await?;
        state.saving_available = false;
        state.rules.retain(|rule| rule.saved.is_none());
        state
            .reports
            .retain(|report| state.rules.iter().any(|rule| rule.id == report.rule));
        Ok(state)
    }

    pub(crate) async fn saved_automation_status(
        &self,
        id: WorkspaceId,
    ) -> Result<AutomationState, ProtoError> {
        let helpers = self.helper_links(id).await?;
        let rules = self.rules(id).await?;
        let entries = self.synchronized_rules(id, &rules).await?;
        Ok(AutomationState {
            saving_available: self.state_store.is_some(),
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
        let mut entries = self.synchronized_rules(id, &rules).await?;
        let existing = entries.0.iter().position(|e| e.rule.id == rule.id);
        if existing.is_some_and(|i| {
            entries.0[i].rule.saved != rule.saved
                || (rule.saved.is_some() && !same_route(&entries.0[i].rule, &rule))
        }) {
            return Err(ProtoError::InvalidRequest(
                "Refresh the automation preview before editing this rule.".into(),
            ));
        }
        // A person can still disable an existing route after a terminal closes.
        if let Some(i) = existing
            && same_route(&entries.0[i].rule, &rule)
            && (!rule.enabled || entries.0[i].rule.enabled)
        {
            if rule.saved.is_some() {
                self.save_rule(id, &rule).await?;
            }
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
        if let Some(scope) = &rule.saved {
            match (
                rule.action.as_str(),
                scope.condition.as_str(),
                &scope.provider,
            ) {
                ("record", "always", None) => {}
                ("submit_failure", "idle_empty", Some(_)) => {}
                _ => return Err(invalid()),
            }
        }
        match (rule.action.as_str(), rule.target) {
            ("record", None) => {}
            ("forward_failure" | "submit_failure", Some(target))
                if rule.trigger == "runner_failed" =>
            {
                let agent = self.get_pane(target).await?;
                if rule.action == "submit_failure" {
                    let preset = agent.summary().await?.launch_preset;
                    let client =
                        super::agent_bridge::agent_client(preset.as_deref()).ok_or_else(invalid)?;
                    if rule
                        .saved
                        .as_ref()
                        .and_then(|scope| scope.provider.as_deref())
                        != Some(client)
                    {
                        return Err(invalid());
                    }
                }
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
        if rule.saved.is_some() {
            self.save_rule(id, &rule).await?;
        }
        let mut entry = Entry {
            rule,
            since: Instant::now(),
            observed: None,
            failure_ms: None,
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

    async fn save_rule(&self, id: WorkspaceId, rule: &AutomationRule) -> Result<(), ProtoError> {
        if self.state_store.is_none() {
            return Err(ProtoError::InvalidRequest(
                "Saving rules requires a private state file.".into(),
            ));
        }
        self.edit_recovery(id, |recovery, _| {
            if let Some(previous) = recovery.rules.iter_mut().find(|r| r.id == rule.id) {
                *previous = rule.clone();
            } else {
                if recovery.rules.len() >= 128 {
                    return Err(ProtoError::InvalidRequest(
                        "This workspace already has 128 saved rules.".into(),
                    ));
                }
                recovery.rules.push(rule.clone());
            }
            Ok(())
        })
        .await?;
        Ok(())
    }

    /// One receiver per registry. Connections and replay cursors never enter this path.
    pub(crate) fn start_automation(self: &Arc<Self>) {
        let Some(mut events) = self.event_tx.listen() else {
            return;
        };
        let weak = Arc::downgrade(self);
        let (stop, mut shutdown) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut missed = 0u64;
            loop {
                let event = tokio::select! {
                    biased;
                    _ = &mut shutdown => break,
                    event = events.recv() => event,
                };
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
        // listen() grants the receiver to exactly one caller.
        self.automation_observer.get_or_init(|| {
            Mutex::new(Some(Observer {
                stop: Some(stop),
                task,
            }))
        });
    }

    /// Finish any in-flight exit save before shutdown removes workspaces from
    /// memory. The final recovery refresh captures exits still in the queue.
    pub(super) async fn stop_automation(&self) {
        let Some(observer) = self.automation_observer.get() else {
            return;
        };
        let mut guard = observer.lock().await;
        if let Some(worker) = guard.as_mut() {
            if let Some(stop) = worker.stop.take() {
                let _ = stop.send(());
            }
            if let Err(error) = (&mut worker.task).await {
                tracing::warn!(%error, "automation observer failed");
            }
            *guard = None;
        }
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
        let Ok(mut entries) = self.synchronized_rules(id, &rules).await else {
            return;
        };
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
            if !applies(rule) || at < entry.since || entry.observed.is_some_and(|seen| at <= seen) {
                continue;
            }
            if rule.saved.is_some()
                && let Some(trace) = trace
            {
                if entry.failure_ms == Some(trace.captured_at_ms) {
                    continue;
                }
                entry.failure_ms = Some(trace.captured_at_ms);
            }
            let message = match (rule.target, trace) {
                (None, _) => format!("Recorded {trigger}."),
                (Some(_), None) => "Skipped because this failure trace was superseded.".into(),
                (Some(target), Some(_))
                    if writers.as_ref().is_some_and(|w| w.contains(&target)) =>
                {
                    "Skipped because this Agent holds a write task.".into()
                }
                (Some(target), Some(trace)) if rule.saved.is_some() => {
                    self.submit_saved_failure(id, rule, target, trace).await
                }
                (Some(target), Some(trace)) => self
                    .queue_failure(id, target, trace, &rules, rule.id, at)
                    .await
                    .into(),
            };
            entry.report(Some(at), message);
        }
    }

    async fn submit_saved_failure(
        &self,
        id: WorkspaceId,
        rule: &AutomationRule,
        target: PaneId,
        trace: &FailureTrace,
    ) -> String {
        const STALE: &str = "Skipped because the saved Agent or provider is unavailable.";
        let Ok(agent) = self.get_pane(target).await else {
            return STALE.into();
        };
        let Ok(summary) = agent.summary().await else {
            return STALE.into();
        };
        let Some(provider) = super::agent_bridge::agent_client(summary.launch_preset.as_deref())
        else {
            return STALE.into();
        };
        if agent.workspace_id() != id
            || agent.role() != PaneRole::Agent
            || trace.pane_id != rule.source
            || rule.trigger != "runner_failed"
            || rule.action != "submit_failure"
            || !rule.saved.as_ref().is_some_and(|scope| {
                scope.condition == "idle_empty" && scope.provider.as_deref() == Some(provider)
            })
        {
            return STALE.into();
        }
        let prompt = daedalus_proto::single_line_paste(trace.prompt_text().as_bytes());
        // Bound the time the workspace lifecycle waits for a slow PTY.
        // A timed-out write may still complete. Never retry this observation.
        let delivery = agent.guarded_prompt(String::from_utf8_lossy(&prompt).into_owned());
        match tokio::time::timeout(std::time::Duration::from_secs(3), delivery).await {
            Ok(Ok(turn)) => format!("Submitted failure to {provider} · turn {turn}"),
            Err(_) => "Submission unconfirmed. Inspect the Agent before retrying.".into(),
            Ok(Err(_)) => {
                "Skipped because guarded input was unavailable. Check the Agent state and draft."
                    .into()
            }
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
