use super::widget_refresh::{ScheduledRefresh, WidgetSchedule};
use crate::registry::Registry;
use daedalus_proto::{PaneId, PaneRole, ServerEvent, WorkspaceId};
use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry as MapEntry};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::{Id, JoinError, JoinHandle, JoinSet};
use tokio::time::Instant;

const MAX_WORKBENCH_READS: usize = 8;

#[derive(Default)]
struct WorkbenchReads {
    // Requests coalesce by workspace until its read completes. The queue
    // preserves admission order when more workspaces are due than can start.
    pending: HashMap<WorkspaceId, ScheduledRefresh>,
    queue: VecDeque<WorkspaceId>,
    active: HashMap<Id, WorkspaceId>,
    jobs: JoinSet<Option<WidgetSchedule>>,
}

impl WorkbenchReads {
    fn request_timers(&mut self, workspaces: Vec<WorkspaceId>) {
        let registered: HashSet<_> = workspaces.iter().copied().collect();
        self.queue.retain(|id| {
            if registered.contains(id) {
                true
            } else {
                self.pending.remove(id);
                false
            }
        });
        for id in workspaces {
            self.request(id, ScheduledRefresh::Timer);
        }
    }

    fn request(&mut self, id: WorkspaceId, refresh: ScheduledRefresh) {
        match self.pending.entry(id) {
            MapEntry::Occupied(mut entry) => {
                if *entry.get() != refresh {
                    entry.insert(ScheduledRefresh::TimerAndRunner);
                }
            }
            MapEntry::Vacant(entry) => {
                entry.insert(refresh);
                self.queue.push_back(id);
            }
        }
    }

    fn start_ready(&mut self, registry: &Arc<Registry>) {
        while self.jobs.len() < MAX_WORKBENCH_READS {
            let Some(id) = self.queue.pop_front() else {
                return;
            };
            let registry = Arc::clone(registry);
            let job = self
                .jobs
                .spawn(async move { registry.load_widget_schedule(id).await });
            self.active.insert(job.id(), id);
        }
    }

    fn finish(
        &mut self,
        result: Result<(Id, Option<WidgetSchedule>), JoinError>,
        jobs: &mut JoinSet<()>,
    ) {
        let task_id = result.as_ref().map_or_else(JoinError::id, |(id, _)| *id);
        let Some(id) = self.active.remove(&task_id) else {
            return;
        };
        if let Some(refresh) = self.pending.remove(&id)
            && let Ok((_, Some(schedule))) = result
        {
            schedule.schedule(refresh, jobs);
        }
    }
}

pub(crate) fn spawn(
    registry: Arc<Registry>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    let mut events = registry.subscribe_events();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut jobs = JoinSet::new();
        let mut reads = WorkbenchReads::default();
        let mut runner_completions: HashMap<PaneId, Instant> = HashMap::new();
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = tick.tick() => {
                    reads.request_timers(registry.scheduled_widget_workspaces().await);
                }
                read = reads.jobs.join_next_with_id(), if !reads.jobs.is_empty() => {
                    if let Some(read) = read {
                        reads.finish(read, &mut jobs);
                    }
                }
                _ = jobs.join_next(), if !jobs.is_empty() => {}
                event = events.recv() => {
                    let pane_id = match event {
                        Ok(ServerEvent::CommandFinished { pane_id, .. }) => Some((pane_id, false)),
                        Ok(ServerEvent::PaneExited { pane_id, .. }) => Some((pane_id, true)),
                        _ => None,
                    };
                    if let Some((pane_id, exited)) = pane_id
                        && let Ok(pane) = registry.get_pane(pane_id).await
                        && pane.role() == PaneRole::Runner
                    {
                        runner_completions.retain(|_, finished| finished.elapsed() < Duration::from_millis(250));
                        if exited && runner_completions.remove(&pane_id).is_some() { continue; }
                        if !exited { runner_completions.insert(pane_id, Instant::now()); }
                        reads.request(pane.workspace_id(), ScheduledRefresh::Runner);
                    }
                }
            }
            reads.start_ready(&registry);
        }
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn timer_and_runner_requests_share_a_workbench_read_without_losing_either_trigger() {
        let id = WorkspaceId::new();
        let mut reads = WorkbenchReads::default();
        reads.request(id, ScheduledRefresh::Timer);
        reads.request(id, ScheduledRefresh::Runner);
        let closed = WorkspaceId::new();
        reads.request(closed, ScheduledRefresh::Runner);
        reads.request_timers(vec![id]);
        assert!(!reads.pending.contains_key(&closed));
        assert_eq!(reads.queue.len(), 1);
        let refresh = reads.pending[&id];
        assert_eq!(refresh, ScheduledRefresh::TimerAndRunner);
    }
}
