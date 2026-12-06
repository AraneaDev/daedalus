use super::widget_refresh::{ScheduledRefresh, WidgetSchedule};
use crate::registry::Registry;
use daedalus_proto::{ProtoError, WorkspaceId};
use std::collections::{HashMap, HashSet, VecDeque, hash_map::Entry as MapEntry};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::{Id, JoinError, JoinHandle, JoinSet};

const MAX_WORKBENCH_READS: usize = 8;

#[derive(Default)]
struct WorkbenchReads {
    // Requests coalesce by workspace until its read completes. The queue
    // preserves admission order when more workspaces are due than can start.
    pending: HashMap<WorkspaceId, ScheduledRefresh>,
    queue: VecDeque<WorkspaceId>,
    active: HashMap<Id, WorkspaceId>,
    failing: HashSet<WorkspaceId>,
    // Keep an unread runner completion until the next regular scheduling request.
    deferred_runners: HashSet<WorkspaceId>,
    jobs: JoinSet<Result<Option<WidgetSchedule>, ProtoError>>,
}

impl WorkbenchReads {
    fn request_timers(&mut self, workspaces: Vec<WorkspaceId>) {
        self.retain_registered(&workspaces);
        for id in workspaces {
            self.request(id, ScheduledRefresh::Timer);
        }
    }

    fn retain_registered(&mut self, workspaces: &[WorkspaceId]) {
        let registered: HashSet<_> = workspaces.iter().copied().collect();
        self.queue.retain(|id| registered.contains(id));
        self.pending.retain(|id, _| registered.contains(id));
        self.failing.retain(|id| registered.contains(id));
        self.deferred_runners.retain(|id| registered.contains(id));
    }

    fn request(&mut self, id: WorkspaceId, refresh: ScheduledRefresh) {
        let refresh = if self.deferred_runners.remove(&id) && refresh == ScheduledRefresh::Timer {
            ScheduledRefresh::TimerAndRunner
        } else {
            refresh
        };
        match self.pending.entry(id) {
            MapEntry::Occupied(mut entry) => {
                if *entry.get() != refresh {
                    entry.insert(ScheduledRefresh::TimerAndRunner);
                }
            }
            MapEntry::Vacant(entry) => {
                entry.insert(refresh);
                // A workspace that left and re-entered the schedule mid-read has no
                // pending entry but still has its read in flight; that read's
                // `finish` takes this request, so queueing a second read would race it.
                if !self.active.values().any(|active| *active == id) {
                    self.queue.push_back(id);
                }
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
        result: Result<(Id, Result<Option<WidgetSchedule>, ProtoError>), JoinError>,
        jobs: &mut JoinSet<()>,
    ) {
        let task_id = result.as_ref().map_or_else(JoinError::id, |(id, _)| *id);
        let id = self.active.remove(&task_id);
        let result = match result {
            Ok((_, result)) => result,
            Err(error) => {
                if let Some(id) = id
                    && let Some(refresh) = self.pending.remove(&id)
                {
                    self.defer_runner(id, refresh);
                }
                report_join_failure("schedule_read", id, error);
                return;
            }
        };
        let Some(id) = id else { return };
        let Some(refresh) = self.pending.remove(&id) else {
            return;
        };
        match result {
            Ok(schedule) => {
                self.failing.remove(&id);
                if let Some(schedule) = schedule {
                    schedule.schedule(refresh, jobs);
                }
            }
            Err(error) => {
                self.defer_runner(id, refresh);
                if self.failing.insert(id) {
                    // Storage errors can contain paths and snippets of saved data.
                    let reason = match error {
                        ProtoError::IoError(_) => "storage_io",
                        _ => "internal",
                    };
                    tracing::warn!(workspace_id = %id, reason, "widget scheduler could not load a workbench");
                }
            }
        }
    }

    fn defer_runner(&mut self, id: WorkspaceId, refresh: ScheduledRefresh) {
        if refresh != ScheduledRefresh::Timer {
            self.deferred_runners.insert(id);
        }
    }

    async fn drain_on_shutdown(&mut self, jobs: &mut JoinSet<()>) {
        self.jobs.abort_all();
        jobs.abort_all();
        // A task may already have panicked when shutdown wins the select.
        // Successful reads are discarded and shutdown cancellations are expected.
        while let Some(read) = self.jobs.join_next().await {
            if let Err(error) = read
                && error.is_panic()
            {
                let workspace = self.active.remove(&error.id());
                report_join_failure("schedule_read", workspace, error);
            }
        }
        while let Some(job) = jobs.join_next().await {
            if let Err(error) = job
                && error.is_panic()
            {
                report_join_failure("command_refresh", None, error);
            }
        }
    }
}

fn report_join_failure(task: &'static str, workspace: Option<WorkspaceId>, error: JoinError) {
    // A panic payload can contain command arguments, output, or paths.
    let reason = if error.is_panic() {
        "panic"
    } else {
        "cancelled"
    };
    tracing::warn!(
        task,
        task_id = %error.id(),
        workspace_id = workspace.map(tracing::field::display),
        reason,
        "widget scheduler task failed"
    );
}

pub(crate) fn spawn(
    registry: Arc<Registry>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut jobs = JoinSet::new();
        let mut reads = WorkbenchReads::default();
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
                job = jobs.join_next(), if !jobs.is_empty() => {
                    if let Some(Err(error)) = job {
                        report_join_failure("command_refresh", None, error);
                    }
                }
                _ = registry.workspace_membership_changed() => {
                    reads.retain_registered(&registry.scheduled_widget_workspaces().await);
                }
                completed = registry.runner_completions().next() => {
                    for workspace in completed {
                        reads.request(workspace, ScheduledRefresh::Runner);
                    }
                }
            }
            reads.start_ready(&registry);
        }
        reads.drain_on_shutdown(&mut jobs).await;
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::test_support::{command_source, wait_for};
    use super::*;
    use crate::registry::WorktreeRemoval;
    use crate::supervisor::{IsolationMode, Supervisor};
    use daedalus_proto::workbench::{WidgetSource, WorkbenchState, WorkspaceDocument};
    use std::io::{self, Write};
    use std::sync::Mutex;

    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn capture_diagnostics() -> (tracing::Dispatch, Arc<Mutex<Vec<u8>>>) {
        let output = Arc::new(Mutex::new(Vec::new()));
        let captured = output.clone();
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || Capture(captured.clone()))
            .finish();
        (tracing::Dispatch::new(subscriber), output)
    }

    #[tokio::test]
    async fn widget_schedule_reports_each_storage_failure_streak_and_retries() {
        use super::super::store::WorkbenchStore;

        let dir = tempfile::tempdir().unwrap();
        let storage = dir.path().join("private-storage");
        std::fs::create_dir(&storage).unwrap();
        let (events, _) = tokio::sync::broadcast::channel(16);
        let mut registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            crate::shell_integration::ShellIntegration::prepare(dir.path()).unwrap(),
            events,
        );
        registry.set_workbench_store(WorkbenchStore::new(Some(storage.clone())));
        let id = registry
            .create_workspace("Storage".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap()
            .id;
        let path = storage.join(format!("{id}.json"));
        let registry = Arc::new(registry);
        let mut reads = WorkbenchReads::default();
        let mut jobs = JoinSet::new();
        let (dispatch, output) = capture_diagnostics();
        let healthy = serde_json::to_string(&WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Repaired".into()),
            repo_baseline: None,
        })
        .unwrap();

        let cold_reads = registry.workbench_cold_reads();
        for (data, evict) in [
            (r#"{"revision":"private-data"}"#, false),
            ("{", false),
            (&healthy, false),
            ("{", true),
            ("{", false),
        ] {
            if evict {
                // Force a new disk read after the repaired document was cached.
                registry.evict_workbench_workspace(id);
            }
            std::fs::write(&path, data).unwrap();
            reads.request_timers(vec![id]);
            reads.start_ready(&registry);
            let result = reads.jobs.join_next_with_id().await.unwrap();
            tracing::dispatcher::with_default(&dispatch, || reads.finish(result, &mut jobs));
        }

        assert_eq!(registry.workbench_cold_reads() - cold_reads, 5);
        registry
            .close_workspace(id, false, WorktreeRemoval::Keep)
            .await
            .unwrap();
        reads.retain_registered(&registry.scheduled_widget_workspaces().await);
        assert!(reads.failing.is_empty());
        let output = String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert_eq!(
            output.matches(&format!("workspace_id={id}")).count(),
            2,
            "{output}"
        );
        assert!(!output.contains("private-storage"), "{output}");
        assert!(!output.contains("private-data"), "{output}");
    }

    #[tokio::test]
    async fn widget_schedule_reports_a_panicked_read_task_without_its_payload() {
        let id = WorkspaceId::new();
        let mut reads = WorkbenchReads::default();
        reads.request(id, ScheduledRefresh::Timer);
        assert_eq!(reads.queue.pop_front(), Some(id));
        let task = reads.jobs.spawn(async { panic!("private-reason") });
        reads.active.insert(task.id(), id);
        let result = reads.jobs.join_next_with_id().await.unwrap();
        let (dispatch, output) = capture_diagnostics();
        tracing::dispatcher::with_default(&dispatch, || reads.finish(result, &mut JoinSet::new()));

        assert!(!reads.pending.contains_key(&id));
        let output = String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert!(output.contains(&format!("workspace_id={id}")), "{output}");
        assert!(output.contains("panic"), "{output}");
        assert!(!output.contains("private-reason"), "{output}");
    }

    #[tokio::test]
    async fn widget_scheduler_shutdown_reports_completed_panics_and_ignores_cancellation() {
        use std::future::pending;
        use tracing::instrument::WithSubscriber;

        let id = WorkspaceId::new();
        let mut reads = WorkbenchReads::default();
        let read = reads.jobs.spawn(async { panic!("private-read") });
        reads.active.insert(read.id(), id);
        reads.jobs.spawn(pending());
        let mut jobs = JoinSet::new();
        let command = jobs.spawn(async { panic!("private-command") });
        jobs.spawn(pending());
        wait_for(|| read.is_finished() && command.is_finished()).await;

        let (dispatch, output) = capture_diagnostics();
        reads
            .drain_on_shutdown(&mut jobs)
            .with_subscriber(dispatch)
            .await;

        assert!(reads.jobs.is_empty());
        assert!(jobs.is_empty());
        let output = String::from_utf8(output.lock().unwrap().clone()).unwrap();
        assert!(output.contains(&format!("workspace_id={id}")), "{output}");
        assert!(output.contains("schedule_read"), "{output}");
        assert!(output.contains("command_refresh"), "{output}");
        assert_eq!(output.matches("reason=\"panic\"").count(), 2, "{output}");
        assert!(!output.contains("cancelled"), "{output}");
        assert!(!output.contains("private-read"), "{output}");
        assert!(!output.contains("private-command"), "{output}");
    }

    #[tokio::test]
    async fn widget_schedule_retries_runner_refresh_after_a_transient_read_failure() {
        use super::super::store::WorkbenchStore;
        use daedalus_proto::workbench::{WidgetDefinition, WidgetInstance};

        let dir = tempfile::tempdir().unwrap();
        let (events, _) = tokio::sync::broadcast::channel(16);
        let mut registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            crate::shell_integration::ShellIntegration::prepare(dir.path()).unwrap(),
            events,
        );
        registry.set_workbench_store(WorkbenchStore::new(Some(dir.path().into())));
        let id = registry
            .create_workspace("Retry".into(), dir.path().into(), HashMap::new())
            .await
            .unwrap()
            .id;
        let registry = Arc::new(registry);

        let mut runner = command_source("runner", "echo run >> runner-runs");
        let WidgetSource::Command { refresh, .. } = &mut runner.source else {
            unreachable!();
        };
        refresh.interval_seconds = None;
        let mut timer = command_source("timer", "touch timer-ran");
        let WidgetSource::Command { refresh, .. } = &mut timer.source else {
            unreachable!();
        };
        refresh.on_runner_completion = false;
        let mut document = WorkspaceDocument::new("Retry".into());
        document.widgets.push(WidgetInstance {
            id: "fixture".into(),
            name: "Fixture".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                sources: vec![runner, timer],
                ..WidgetDefinition::default()
            }),
        });
        let healthy = serde_json::to_string(&WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        })
        .unwrap();
        let path = dir.path().join(format!("{id}.json"));
        let mut jobs = JoinSet::new();
        let mut reads = WorkbenchReads::default();
        std::fs::write(&path, "{").unwrap();
        for _ in 0..3 {
            reads.request(id, ScheduledRefresh::Runner);
        }
        reads.start_ready(&registry);
        let result = reads.jobs.join_next_with_id().await.unwrap();
        assert!(matches!(result, Ok((_, Err(ProtoError::IoError(_))))));
        // Register the warning callsite with a subscriber even when this test
        // reaches it before the diagnostics test running on another thread.
        let (dispatch, _) = capture_diagnostics();
        tracing::dispatcher::with_default(&dispatch, || reads.finish(result, &mut jobs));
        reads.start_ready(&registry);
        assert!(
            reads.jobs.is_empty(),
            "the retry must wait for a new scheduling request"
        );
        assert!(jobs.is_empty());

        std::fs::write(&path, healthy).unwrap();
        for _ in 0..2 {
            reads.request_timers(vec![id]);
            reads.start_ready(&registry);
            let result = reads.jobs.join_next_with_id().await.unwrap();
            reads.finish(result, &mut jobs);
            while let Some(result) = jobs.join_next().await {
                result.unwrap();
            }
        }
        assert!(dir.path().join("timer-ran").is_file());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("runner-runs")).unwrap_or_default(),
            "run\n"
        );
    }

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

    #[tokio::test]
    async fn a_workspace_that_re_enters_the_schedule_mid_read_keeps_one_read() {
        let id = WorkspaceId::new();
        let mut reads = WorkbenchReads::default();
        reads.request(id, ScheduledRefresh::Timer);
        assert_eq!(reads.queue.pop_front(), Some(id));
        let task = reads.jobs.spawn(async { Ok(None) });
        reads.active.insert(task.id(), id);

        reads.retain_registered(&[]);
        reads.retain_registered(&[id]);
        reads.request(id, ScheduledRefresh::Runner);

        assert!(
            reads.queue.is_empty(),
            "a second read must not queue while the first is active"
        );
        // The in-flight read carries the new request to `finish`.
        assert_eq!(reads.pending[&id], ScheduledRefresh::Runner);

        let result = reads.jobs.join_next_with_id().await.unwrap();
        reads.finish(result, &mut JoinSet::new());
        assert!(reads.active.is_empty());
        assert!(!reads.pending.contains_key(&id));
        assert!(reads.queue.is_empty());
    }
}
