pub(crate) mod brief;
mod state;

use crate::persistence::write_json_atomic;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Event, Reply, Request};
use daedalus_proto::agent_plan::{self, Command};
use daedalus_proto::{AgentState, PaneId, ProtoError, WorkspaceId};
use state::State;
pub(crate) use state::{TeamOp, TeamOpReply};
use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::OwnedMutexGuard;

type WorkspaceState = Arc<Mutex<Option<State>>>;

#[derive(Default)]
pub(crate) struct PaneAvailability {
    pub online: HashSet<PaneId>,
    pub stopped: HashSet<PaneId>,
    pub present: HashSet<PaneId>,
    /// The detected agent client (`claude`, `codex`, `agy`) of each pane launched as one.
    pub presets: HashMap<PaneId, String>,
    /// When each pane last produced output, in Unix milliseconds.
    pub last_output: HashMap<PaneId, u64>,
    /// The detected agent state of each pane that has one.
    pub states: HashMap<PaneId, AgentState>,
    /// The last non-blank screen line of each pane that has one.
    pub last_lines: HashMap<PaneId, String>,
}

/// What one write recorded, for the nudger: the new events, and the board and lead after it.
pub(crate) struct Feed {
    pub events: Vec<Event>,
    pub board: Board,
    pub lead: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Store {
    directory: Option<PathBuf>,
    states: Arc<Mutex<HashMap<WorkspaceId, WorkspaceState>>>,
}

impl Store {
    pub(crate) fn new(directory: Option<PathBuf>) -> Self {
        Self {
            directory,
            states: Default::default(),
        }
    }

    pub(crate) fn completed_tasks(
        &self,
        id: WorkspaceId,
    ) -> Result<Vec<(uuid::Uuid, u64)>, ProtoError> {
        self.transact(id, |state| Ok((state.completed_tasks().collect(), None)))
            .map(|(tasks, _)| tasks)
    }

    pub(crate) async fn request(
        &self,
        id: WorkspaceId,
        request: Request,
        expected_mode: Option<ApprovalMode>,
        panes: PaneAvailability,
        lifecycle: OwnedMutexGuard<()>,
    ) -> Result<(Reply, bool, Option<Feed>, OwnedMutexGuard<()>), ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            // The guard moves into the task, so a cancelled RPC still holds it until the
            // transaction ends. It comes back out so the caller can hand the feed to the
            // nudger before the next write on this workspace starts.
            let (reply, committed, feed) =
                store.apply_feeding(id, request, expected_mode, &panes)?;
            Ok((reply, committed, feed, lifecycle))
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    /// Retires the cache after the workspace has been removed from the registry.
    /// Disk data is discardable only after a durable close.
    pub(crate) fn retire(&self, id: WorkspaceId, discard_snapshot: bool) -> io::Result<()> {
        self.states
            .lock()
            .map_err(|_| io::Error::other("Agent bus storage lock failed"))?
            .remove(&id);
        if discard_snapshot
            && let Some(path) = self.snapshot_path(id)
            && let Err(error) = std::fs::remove_file(&path)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(io::Error::new(
                error.kind(),
                format!("could not remove {}: {error}", path.display()),
            ));
        }
        Ok(())
    }

    fn snapshot_path(&self, id: WorkspaceId) -> Option<PathBuf> {
        self.directory
            .as_ref()
            .map(|directory| directory.join(format!("{id}.json")))
    }

    #[cfg(test)]
    fn apply(
        &self,
        id: WorkspaceId,
        request: Request,
        online: &HashSet<PaneId>,
    ) -> Result<Reply, ProtoError> {
        let panes = PaneAvailability {
            online: online.clone(),
            ..Default::default()
        };
        self.apply_with(id, request, &panes)
    }

    #[cfg(test)]
    fn apply_with(
        &self,
        id: WorkspaceId,
        request: Request,
        panes: &PaneAvailability,
    ) -> Result<Reply, ProtoError> {
        self.apply_tracked(id, request, None, panes)
            .map(|(reply, _)| reply)
    }

    #[cfg(test)]
    fn apply_tracked(
        &self,
        id: WorkspaceId,
        request: Request,
        expected_mode: Option<ApprovalMode>,
        panes: &PaneAvailability,
    ) -> Result<(Reply, bool), ProtoError> {
        self.apply_feeding(id, request, expected_mode, panes)
            .map(|(reply, committed, _)| (reply, committed))
    }

    fn apply_feeding(
        &self,
        id: WorkspaceId,
        request: Request,
        expected_mode: Option<ApprovalMode>,
        panes: &PaneAvailability,
    ) -> Result<(Reply, bool, Option<Feed>), ProtoError> {
        self.transact(id, |state| {
            if let Some(mode) = expected_mode {
                state.require_approval_mode(mode)?;
            }
            if !request.is_write() {
                return state
                    .read(&request, panes)
                    .map(|reply| ((reply, false, None), None));
            }
            let set_nudges = matches!(request, Request::SetNudges { .. });
            let mut next = state.clone();
            let reply = next.write(request, panes)?;
            let recorded = next.sequence != state.sequence;
            // Profiles and read cursors change without a timeline event. They are
            // saved, but only a changed nudge switch counts as a committed action.
            let saved = recorded || next.unrecorded_changes(state);
            let committed = recorded || (set_nudges && saved);
            let feed = saved.then(|| next.feed(state.sequence, panes));
            Ok(((reply, committed, feed), saved.then_some(next)))
        })
        .map(|(result, _)| result)
    }

    /// Return the current pane only if the participant can leave. The caller keeps
    /// the lifecycle guard through terminal shutdown and the actual Leave request.
    pub(crate) async fn check_leave(
        &self,
        id: WorkspaceId,
        name: String,
        lifecycle: OwnedMutexGuard<()>,
    ) -> Result<(PaneId, OwnedMutexGuard<()>), ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let (pane, _) = store.transact(id, |state| Ok((state.check_leave(&name)?, None)))?;
            Ok((pane, lifecycle))
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    pub(crate) async fn tracked_writer_panes(
        &self,
        id: WorkspaceId,
        lifecycle: OwnedMutexGuard<()>,
    ) -> Result<(HashSet<PaneId>, OwnedMutexGuard<()>), ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            // Keep workspace retirement behind this cache load even if the RPC is cancelled.
            let (panes, _) = store.transact(id, |state| {
                Ok((state.tracked_writer_panes().collect(), None))
            })?;
            Ok((panes, lifecycle))
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    pub(crate) async fn plan(
        &self,
        id: WorkspaceId,
        command: Option<(Command, ActionOrigin)>,
        panes: PaneAvailability,
        lifecycle: OwnedMutexGuard<()>,
    ) -> Result<(agent_plan::Reply, bool, Option<Feed>, OwnedMutexGuard<()>), ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            // Returned with the result, like `request`, so the feed is noted under the guard.
            let (reply, changed, feed) = store.transact_plan(id, command, &panes)?;
            Ok((reply, changed, feed, lifecycle))
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    /// Changes the team record. Like `request`, the guard comes back with the feed so the
    /// nudger notes it before the next write on the workspace.
    pub(crate) async fn team(
        &self,
        id: WorkspaceId,
        op: TeamOp,
        panes: PaneAvailability,
        lifecycle: OwnedMutexGuard<()>,
    ) -> Result<(TeamOpReply, Option<Feed>, OwnedMutexGuard<()>), ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let (reply, feed) = store.transact_team(id, op, &panes)?;
            Ok((reply, feed, lifecycle))
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    fn transact_team(
        &self,
        id: WorkspaceId,
        op: TeamOp,
        panes: &PaneAvailability,
    ) -> Result<(TeamOpReply, Option<Feed>), ProtoError> {
        self.transact(id, |state| {
            let mut next = state.clone();
            let (reply, changed) = next.team_write(op, panes)?;
            let feed = changed.then(|| next.feed(state.sequence, panes));
            Ok(((reply, feed), changed.then_some(next)))
        })
        .map(|(result, _)| result)
    }

    /// Changes the saved state as an edit of its file on disk would, without any checks.
    #[cfg(all(test, unix))]
    pub(crate) fn edit_saved(&self, id: WorkspaceId, edit: impl FnOnce(&mut serde_json::Value)) {
        self.transact(id, |state| {
            let mut saved = serde_json::to_value(state).expect("state serializes");
            edit(&mut saved);
            let edited = serde_json::from_value(saved).expect("edited state loads");
            Ok(((), Some(edited)))
        })
        .expect("edited state is saved");
    }

    #[cfg(test)]
    fn apply_team(
        &self,
        id: WorkspaceId,
        op: TeamOp,
        panes: &PaneAvailability,
    ) -> Result<TeamOpReply, ProtoError> {
        self.transact_team(id, op, panes).map(|(reply, _)| reply)
    }

    pub(crate) async fn note_pane_stopped(
        &self,
        id: WorkspaceId,
        pane: PaneId,
    ) -> Result<(), ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            // A live pane could only have obtained a managed claim from a
            // workspace whose state has already loaded in this process.
            let entry = store
                .states
                .lock()
                .map_err(|_| ProtoError::Internal("Agent bus storage lock failed".into()))?
                .get(&id)
                .cloned();
            let Some(entry) = entry else { return Ok(()) };
            if entry
                .lock()
                .map_err(|_| ProtoError::Internal("Agent bus workspace lock failed".into()))?
                .is_none()
            {
                return Ok(());
            }
            store
                .transact(id, |state| {
                    let mut next = state.clone();
                    let changed = next.note_plan_pane_stopped(pane);
                    Ok(((), changed.then_some(next)))
                })
                .map(|_| ())
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    #[cfg(test)]
    fn apply_plan(
        &self,
        id: WorkspaceId,
        command: Option<(Command, ActionOrigin)>,
        online: &HashSet<PaneId>,
        exited: &HashSet<PaneId>,
    ) -> Result<(agent_plan::Reply, bool), ProtoError> {
        let (reply, changed, _) = self.transact_plan(
            id,
            command,
            &PaneAvailability {
                online: online.clone(),
                stopped: exited.clone(),
                present: online.union(exited).copied().collect(),
                ..Default::default()
            },
        )?;
        Ok((reply, changed))
    }

    fn transact_plan(
        &self,
        id: WorkspaceId,
        command: Option<(Command, ActionOrigin)>,
        panes: &PaneAvailability,
    ) -> Result<(agent_plan::Reply, bool, Option<Feed>), ProtoError> {
        self.transact(id, |state| {
            let Some((command, origin)) = command else {
                return Ok(((state.plan_read(panes), None), None));
            };
            let mut next = state.clone();
            let (reply, changed) = next.plan_write(command, origin, panes)?;
            let feed = changed.then(|| next.feed(state.sequence, panes));
            Ok(((reply, feed), changed.then_some(next)))
        })
        .map(|((reply, feed), changed)| (reply, changed, feed))
    }

    /// Records that `name`'s brief could not be typed in time, while `name` is still on the board.
    pub(crate) async fn note_brief_undelivered(
        &self,
        id: WorkspaceId,
        name: String,
        brief: String,
        lifecycle: OwnedMutexGuard<()>,
    ) -> Result<(), ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let _lifecycle = lifecycle;
            store
                .transact(id, |state| {
                    let mut next = state.clone();
                    let recorded = next.brief_undelivered(name, brief)?;
                    Ok(((), recorded.then_some(next)))
                })
                .map(|_| ())
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
    }

    fn transact<T>(
        &self,
        id: WorkspaceId,
        apply: impl FnOnce(&State) -> Result<(T, Option<State>), ProtoError>,
    ) -> Result<(T, bool), ProtoError> {
        let entry = self
            .states
            .lock()
            .map_err(|_| ProtoError::Internal("Agent bus storage lock failed".into()))?
            .entry(id)
            .or_default()
            .clone();
        let path = self.snapshot_path(id);
        let mut slot = entry
            .lock()
            .map_err(|_| ProtoError::Internal("Agent bus workspace lock failed".into()))?;
        let state = match slot.as_mut() {
            Some(state) => state,
            None => slot.insert(load_state(path.as_deref())?),
        };
        let (reply, next) = apply(state)?;
        let changed = next.is_some();
        if let Some(next) = next {
            if let Some(path) = &path {
                write_json_atomic(path, &next).map_err(io_error)?;
            }
            *state = next;
        }
        Ok((reply, changed))
    }
}

fn load_state(path: Option<&Path>) -> Result<State, ProtoError> {
    let Some(path) = path else {
        return Ok(State::default());
    };
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(|mut state: State| {
                state.seed_read_cursors();
                state
            })
            .map_err(|error| {
                ProtoError::IoError(format!(
                    "Invalid agent bus data in {}: {error}",
                    path.display()
                ))
            }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(State::default()),
        Err(error) => Err(io_error(error)),
    }
}

fn io_error(error: io::Error) -> ProtoError {
    ProtoError::IoError(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::agent_bus::{ApprovalMode, EventKind, Outcome};

    #[cfg(unix)]
    #[test]
    fn blocked_snapshot_read_allows_another_workspace_to_progress() {
        use std::io::Write;
        use std::sync::mpsc;
        use std::time::Duration;

        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let blocked = WorkspaceId::new();
        let fifo = directory.path().join(format!("{blocked}.json"));
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();

        let reader = store.clone();
        let blocked_read =
            std::thread::spawn(move || reader.apply(blocked, Request::List, &HashSet::new()));
        // Opening the writer waits for the first workspace to start reading.
        let mut writer = std::fs::OpenOptions::new().write(true).open(fifo).unwrap();
        let (send, receive) = mpsc::channel();
        let other_read = std::thread::spawn(move || {
            let result = store.apply(WorkspaceId::new(), Request::List, &HashSet::new());
            send.send(result).unwrap();
        });
        let result = receive.recv_timeout(Duration::from_secs(3));
        // Unblock both threads before reporting a regression.
        writer
            .write_all(&serde_json::to_vec(&State::default()).unwrap())
            .unwrap();
        drop(writer);
        blocked_read.join().unwrap().unwrap();
        other_read.join().unwrap();
        assert!(matches!(result, Ok(Ok(Reply::Members { .. }))));
    }

    #[test]
    fn concurrent_joins_save_both_membership_updates() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let workspace = WorkspaceId::new();
        let ready = std::sync::Barrier::new(2);
        let mut sequences = std::thread::scope(|scope| {
            let joins = ["lead", "worker"].map(|name| {
                let ready = &ready;
                let store = &store;
                scope.spawn(move || {
                    let pane = PaneId::new();
                    ready.wait();
                    let reply = store
                        .apply(
                            workspace,
                            Request::Join {
                                name: name.into(),
                                pane,
                                model: None,
                                client: None,
                                deliver_brief: false,
                            },
                            &[pane].into(),
                        )
                        .unwrap();
                    let Reply::Updated { sequence, .. } = reply else {
                        panic!("expected a membership update");
                    };
                    sequence
                })
            });
            joins.map(|join| join.join().unwrap())
        });
        sequences.sort_unstable();
        assert_eq!(sequences, [1, 2]);

        let reopened = Store::new(Some(directory.path().to_owned()));
        let Reply::Members { participants, .. } = reopened
            .apply(workspace, Request::List, &HashSet::new())
            .unwrap()
        else {
            panic!("expected membership");
        };
        let names: Vec<_> = participants
            .iter()
            .map(|member| member.name.as_str())
            .collect();
        assert_eq!(names, ["lead", "worker"]);
    }

    #[test]
    fn participants_saved_before_read_cursors_start_with_nothing_unread() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let workspace = WorkspaceId::new();
        let (lead, builder) = (PaneId::new(), PaneId::new());
        let online: HashSet<_> = [lead, builder].into();
        for (name, pane) in [("lead", lead), ("builder", builder)] {
            store
                .apply(
                    workspace,
                    Request::Join {
                        name: name.into(),
                        pane,
                        model: None,
                        client: None,
                        deliver_brief: false,
                    },
                    &online,
                )
                .unwrap();
        }
        let send = || Request::Send {
            from: "lead".into(),
            to: "builder".into(),
            text: "old news".into(),
        };
        store.apply(workspace, send(), &online).unwrap();
        // The state file as a daemon from before read cursors wrote it.
        let snapshot = directory.path().join(format!("{workspace}.json"));
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&snapshot).unwrap()).unwrap();
        saved
            .as_object_mut()
            .unwrap()
            .remove("read_cursors")
            .unwrap();
        std::fs::write(&snapshot, serde_json::to_vec(&saved).unwrap()).unwrap();

        let mut state = load_state(Some(&snapshot)).unwrap();
        assert!(state.unread("builder").is_empty());
        let panes = PaneAvailability {
            online,
            ..Default::default()
        };
        state.write(send(), &panes).unwrap();
        assert_eq!(state.unread("builder").len(), 1);
    }

    #[test]
    fn unreadable_snapshot_can_be_loaded_again_after_repair() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let workspace = WorkspaceId::new();
        let snapshot = directory.path().join(format!("{workspace}.json"));
        std::fs::write(&snapshot, b"invalid snapshot").unwrap();
        assert!(matches!(
            store.apply(workspace, Request::List, &HashSet::new()),
            Err(ProtoError::IoError(_))
        ));
        std::fs::remove_file(snapshot).unwrap();
        assert!(matches!(
            store.apply(workspace, Request::List, &HashSet::new()),
            Ok(Reply::Members { participants, .. }) if participants.is_empty()
        ));
    }

    #[test]
    fn dispatch_cannot_be_claimed_without_approval_by_default() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let workspace = WorkspaceId::new();
        let lead = PaneId::new();
        let worker = PaneId::new();
        let online = [lead, worker].into();
        let request = |request| store.apply(workspace, request, &online).unwrap();
        for (name, pane) in [("lead", lead), ("worker", worker)] {
            request(Request::Join {
                name: name.into(),
                pane,
                model: None,
                client: None,
                deliver_brief: false,
            });
        }
        request(Request::SelectOrchestrator {
            name: "lead".into(),
        });
        let Reply::Proposed { task } = request(Request::Dispatch {
            from: "lead".into(),
            to: "worker".into(),
            goal: "Implement".into(),
            done_when: "Verified".into(),
            artifacts: vec![],
        }) else {
            panic!("expected a pending proposal");
        };
        assert!(matches!(
            request(Request::Claim {
                name: "worker".into()
            }),
            Reply::Claimed { task: None }
        ));

        request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        });
        drop(store);
        let restarted = Store::new(Some(directory.path().to_owned()));
        let request = |request| restarted.apply(workspace, request, &online).unwrap();
        let Reply::Board(board) = request(Request::Board) else {
            panic!("expected board snapshot");
        };
        assert_eq!(board.mode, ApprovalMode::AutoStart);
        assert_eq!(board.proposals, std::slice::from_ref(&task));
        assert!(board.tasks.is_empty());

        assert!(matches!(
            request(Request::Claim {
                name: "worker".into()
            }),
            Reply::Claimed { task: None }
        ));
        assert_eq!(
            request(Request::Approve { task: task.id }),
            Reply::Dispatched { task: task.clone() }
        );
        assert!(
            matches!(request(Request::Claim { name: "worker".into() }), Reply::Claimed { task: Some(claimed) } if claimed.id == task.id && claimed.claimed)
        );
    }

    #[test]
    fn queued_and_claimed_tasks_resume_under_the_same_name_after_restart() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = WorkspaceId::new();
        let lead = PaneId::new();
        let initial_worker = PaneId::new();
        let online = [lead, initial_worker].into();
        let store = Store::new(Some(directory.path().to_owned()));
        let request = |request| store.apply(workspace, request, &online).unwrap();
        request(Request::SetApprovalMode {
            mode: ApprovalMode::AutoStart,
        });
        for (name, pane) in [("lead", lead), ("worker", initial_worker)] {
            request(Request::Join {
                name: name.into(),
                pane,
                model: None,
                client: None,
                deliver_brief: false,
            });
        }
        request(Request::SelectOrchestrator {
            name: "lead".into(),
        });
        let assign = |goal: &str| {
            let Reply::Dispatched { task } = request(Request::Dispatch {
                from: "lead".into(),
                to: "worker".into(),
                goal: goal.into(),
                done_when: "Verified".into(),
                artifacts: vec![],
            }) else {
                panic!("expected a task");
            };
            task.id
        };
        let active = assign("Implement");
        let queued = assign("Review");
        request(Request::Claim {
            name: "worker".into(),
        });
        let resumed_pane = PaneId::new();
        let restarted = Store::new(Some(directory.path().to_owned()));
        let online = [lead, resumed_pane].into();
        let request = |request| restarted.apply(workspace, request, &online).unwrap();
        request(Request::Join {
            name: "worker".into(),
            pane: resumed_pane,
            model: None,
            client: None,
            deliver_brief: false,
        });
        for _ in 0..2 {
            assert!(
                matches!(request(Request::Claim { name: "worker".into() }), Reply::Claimed { task: Some(task) } if task.id == active && task.claimed)
            );
        }
        let finished = Request::Finish {
            name: "worker".into(),
            task: active,
            outcome: Outcome::Completed,
            result: "Verified at commit abc123".into(),
        };
        assert_eq!(request(finished.clone()), request(finished));
        assert!(
            matches!(request(Request::Claim { name: "worker".into() }), Reply::Claimed { task: Some(task) } if task.id == queued)
        );
        let lead_only = [lead].into();
        assert!(
            restarted
                .apply(
                    workspace,
                    Request::Leave {
                        name: "worker".into()
                    },
                    &lead_only
                )
                .is_err()
        );
        restarted
            .apply(
                workspace,
                Request::Cancel {
                    from: "lead".into(),
                    task: queued,
                },
                &lead_only,
            )
            .unwrap();
        restarted
            .apply(
                workspace,
                Request::Leave {
                    name: "worker".into(),
                },
                &lead_only,
            )
            .unwrap();
        assert!(
            matches!(request(Request::List), Reply::Members { participants, .. } if participants.len() == 1)
        );
        let Reply::Timeline { page } = request(Request::Timeline { after: 0 }) else {
            panic!("expected timeline");
        };
        assert_eq!(page.events.iter().filter(|event| matches!(event.kind, EventKind::TaskClaimed { task, .. } if task == active)).count(), 1);
        assert_eq!(page.events.iter().filter(|event| matches!(event.kind, EventKind::TaskFinished { task, .. } if task == active)).count(), 1);
        assert!(page.events.iter().any(
            |event| matches!(event.kind, EventKind::TaskCancelled { task, .. } if task == queued)
        ));
        assert!(
            matches!(restarted.apply(WorkspaceId::new(), Request::Timeline { after: 0 }, &online).unwrap(), Reply::Timeline { page } if page.events.is_empty())
        );
    }

    #[test]
    fn failed_save_leaves_the_previous_membership_intact() {
        let directory = tempfile::tempdir().unwrap();
        let blocked = directory.path().join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        let store = Store::new(Some(blocked.clone()));
        let workspace = WorkspaceId::new();
        let pane = PaneId::new();
        let online = [pane].into();
        store.apply(workspace, Request::List, &online).unwrap();
        std::fs::remove_dir(&blocked).unwrap();
        std::fs::write(&blocked, "not a directory").unwrap();
        assert!(matches!(
            store.apply(
                workspace,
                Request::Join {
                    name: "worker".into(),
                    pane,
                    model: None,
                    client: None,
                    deliver_brief: false,
                },
                &online
            ),
            Err(ProtoError::IoError(_))
        ));
        assert_eq!(
            store.apply(workspace, Request::List, &online).unwrap(),
            Reply::Members {
                orchestrator: None,
                participants: vec![]
            }
        );
    }
    fn agent_panes(online: &[PaneId], presets: &[(PaneId, &str)]) -> PaneAvailability {
        PaneAvailability {
            online: online.iter().copied().collect(),
            presets: presets
                .iter()
                .map(|(pane, client)| (*pane, (*client).to_owned()))
                .collect(),
            ..Default::default()
        }
    }

    fn join(name: &str, pane: PaneId, model: Option<&str>, client: Option<&str>) -> Request {
        Request::Join {
            name: name.into(),
            pane,
            model: model.map(str::to_owned),
            client: client.map(str::to_owned),
            deliver_brief: false,
        }
    }

    fn board_participant(
        store: &Store,
        workspace: WorkspaceId,
        panes: &PaneAvailability,
        name: &str,
    ) -> daedalus_proto::agent_bus::Participant {
        let Reply::Board(board) = store.apply_with(workspace, Request::Board, panes).unwrap()
        else {
            panic!("expected a board");
        };
        board
            .participants
            .into_iter()
            .find(|participant| participant.name == name)
            .unwrap_or_else(|| panic!("{name} is not on the board"))
    }

    fn read_inbox(
        store: &Store,
        workspace: WorkspaceId,
        panes: &PaneAvailability,
        name: &str,
    ) -> usize {
        let Reply::Inbox { messages, .. } = store
            .apply_with(workspace, Request::ReadInbox { name: name.into() }, panes)
            .unwrap()
        else {
            panic!("expected an inbox");
        };
        messages.events.len()
    }

    #[test]
    fn join_records_detected_client_and_reported_model() {
        let store = Store::new(None);
        let workspace = WorkspaceId::new();
        let pane = PaneId::new();
        let panes = agent_panes(&[pane], &[(pane, "claude")]);
        store
            .apply_with(
                workspace,
                join("lead", pane, Some(" Opus 5.5 "), None),
                &panes,
            )
            .unwrap();
        let lead = board_participant(&store, workspace, &panes, "lead");
        assert_eq!(lead.client.as_deref(), Some("claude"));
        assert_eq!(lead.model.as_deref(), Some("Opus 5.5"));
        assert!(lead.nudges);
    }

    #[test]
    fn an_empty_name_joins_under_the_client_name_made_unique() {
        let store = Store::new(None);
        let workspace = WorkspaceId::new();
        let [first, second, shell] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let panes = agent_panes(
            &[first, second, shell],
            &[(first, "claude"), (second, "claude")],
        );
        for (pane, expected) in [(first, "claude"), (second, "claude-2"), (shell, "agent")] {
            let reply = store
                .apply_with(workspace, join("", pane, None, None), &panes)
                .unwrap();
            assert!(
                matches!(&reply, Reply::Updated { joined_as: Some(name), .. } if name == expected),
                "{reply:?}"
            );
            assert_eq!(
                board_participant(&store, workspace, &panes, expected).pane,
                pane
            );
        }
    }

    #[test]
    fn rejoining_from_the_same_pane_updates_the_model_without_an_event_or_brief() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let workspace = WorkspaceId::new();
        let pane = PaneId::new();
        let panes = agent_panes(&[pane], &[(pane, "claude")]);
        let Reply::Updated { sequence, .. } = store
            .apply_with(workspace, join("lead", pane, Some("Opus 5"), None), &panes)
            .unwrap()
        else {
            panic!("expected a join");
        };
        let rejoined = store
            .apply_with(
                workspace,
                join("lead", pane, Some("Opus 5.5"), Some("codex")),
                &panes,
            )
            .unwrap();
        assert_eq!(
            rejoined,
            Reply::Updated {
                sequence,
                joined_as: Some("lead".into()),
                brief: None,
            }
        );
        // `dae join --model` without a name reaches the same participant.
        store
            .apply_with(workspace, join("", pane, Some("Opus 5.6"), None), &panes)
            .unwrap();
        let reopened = Store::new(Some(directory.path().to_owned()));
        let lead = board_participant(&reopened, workspace, &panes, "lead");
        assert_eq!(lead.model.as_deref(), Some("Opus 5.6"));
        assert_eq!(lead.client.as_deref(), Some("claude"));

        // A shell pane takes the client it reports.
        let shell = PaneId::new();
        let panes = agent_panes(&[pane, shell], &[(pane, "claude")]);
        store
            .apply_with(
                workspace,
                join("helper", shell, None, Some("Codex")),
                &panes,
            )
            .unwrap();
        let helper = board_participant(&store, workspace, &panes, "helper");
        assert_eq!(helper.client.as_deref(), Some("codex"));
    }

    #[test]
    fn joining_returns_the_brief_naming_the_lead_and_team() {
        let store = Store::new(None);
        let workspace = WorkspaceId::new();
        let [lead, codex, builder] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let panes = agent_panes(
            &[lead, codex, builder],
            &[(lead, "claude"), (codex, "codex")],
        );
        let request = |request| store.apply_with(workspace, request, &panes).unwrap();
        request(join("lead", lead, Some("Opus 5.5"), None));
        request(Request::SelectOrchestrator {
            name: "lead".into(),
        });
        request(join("builder-2", codex, None, None));
        let Reply::Updated {
            brief: Some(brief), ..
        } = request(join("builder-1", builder, None, None))
        else {
            panic!("expected a brief");
        };
        assert!(brief.contains("You are builder-1"), "{brief}");
        assert!(brief.contains("Lead: lead (Claude · Opus 5.5)"), "{brief}");
        assert!(brief.contains("Team: builder-2 (Codex)."), "{brief}");
        assert!(brief.contains("dae next"), "{brief}");
    }

    #[test]
    fn a_model_longer_than_64_characters_is_refused() {
        let store = Store::new(None);
        let workspace = WorkspaceId::new();
        let pane = PaneId::new();
        let panes = agent_panes(&[pane], &[]);
        let long = "m".repeat(65);
        assert!(matches!(
            store.apply_with(workspace, join("lead", pane, Some(&long), None), &panes),
            Err(ProtoError::InvalidRequest(_))
        ));
        let longest = "é".repeat(64);
        store
            .apply_with(workspace, join("lead", pane, Some(&longest), None), &panes)
            .unwrap();
        let lead = board_participant(&store, workspace, &panes, "lead");
        assert_eq!(lead.model, Some(longest));
    }

    #[test]
    fn peek_inbox_stops_when_the_original_pane_leaves_and_preserves_unread_messages() {
        let store = Store::new(None);
        let id = WorkspaceId::new();
        let [lead, worker] = [PaneId::new(), PaneId::new()];
        let panes = agent_panes(&[lead, worker], &[]);
        let request = |request| store.apply_with(id, request, &panes).unwrap();
        request(join("lead", lead, None, None));
        request(join("worker", worker, None, None));
        let peek = Request::PeekInbox { pane: lead };
        assert!(!peek.is_write());
        assert!(
            matches!(request(peek.clone()), Reply::Inbox { messages, .. } if messages.events.is_empty())
        );
        request(Request::Send {
            from: "worker".into(),
            to: "lead".into(),
            text: "finished".into(),
        });
        assert!(
            matches!(request(peek.clone()), Reply::Inbox { messages, .. } if messages.events.len() == 1)
        );
        assert!(
            store
                .apply_with(id, peek, &agent_panes(&[worker], &[]))
                .is_err()
        );
        assert_eq!(read_inbox(&store, id, &panes, "lead"), 1);
    }

    #[test]
    fn read_inbox_returns_only_unread_messages_and_advances_the_cursor() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let workspace = WorkspaceId::new();
        let [lead, worker] = [PaneId::new(), PaneId::new()];
        let panes = agent_panes(&[lead, worker], &[]);
        let request =
            |store: &Store, request| store.apply_with(workspace, request, &panes).unwrap();
        request(&store, join("lead", lead, None, None));
        request(&store, join("worker", worker, None, None));
        let send = |store: &Store, text: &str| {
            request(
                store,
                Request::Send {
                    from: "lead".into(),
                    to: "worker".into(),
                    text: text.into(),
                },
            )
        };
        send(&store, "first");
        send(&store, "second");
        assert_eq!(read_inbox(&store, workspace, &panes, "worker"), 2);
        assert_eq!(read_inbox(&store, workspace, &panes, "worker"), 0);
        send(&store, "third");
        let reopened = Store::new(Some(directory.path().to_owned()));
        assert_eq!(read_inbox(&reopened, workspace, &panes, "worker"), 1);
        // Inbox is a plain read and leaves the cursor alone.
        send(&reopened, "fourth");
        request(
            &reopened,
            Request::Inbox {
                name: "worker".into(),
                after: 0,
            },
        );
        assert_eq!(read_inbox(&reopened, workspace, &panes, "worker"), 1);
    }

    #[test]
    fn helper_mail_is_pane_bound_across_reconnect_and_never_queues_a_nudge() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let id = WorkspaceId::new();
        let [parent, replacement, peer] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let panes = agent_panes(&[parent, peer], &[]);
        store
            .apply_with(id, join("lead", parent, None, None), &panes)
            .unwrap();
        store
            .apply_with(id, join("peer", peer, None, None), &panes)
            .unwrap();
        let (_, feed) = store
            .transact_team(
                id,
                TeamOp::HelperReport {
                    parent,
                    to: "lead".into(),
                    text: "Helper docs exited.".into(),
                },
                &panes,
            )
            .unwrap();
        assert!(feed.unwrap().events.is_empty());
        let inbox = |store: &Store, panes: &PaneAvailability| {
            let Reply::Inbox { messages, .. } = store
                .apply_with(
                    id,
                    Request::Inbox {
                        name: "lead".into(),
                        after: 0,
                    },
                    panes,
                )
                .unwrap()
            else {
                panic!("expected inbox")
            };
            messages.events
        };
        assert_eq!(inbox(&store, &panes).len(), 1);
        store
            .apply_with(
                id,
                Request::Send {
                    from: "peer".into(),
                    to: "lead".into(),
                    text: "Ordinary mail".into(),
                },
                &panes,
            )
            .unwrap();
        let reopened = Store::new(Some(directory.path().to_owned()));
        let panes = agent_panes(&[replacement, peer], &[]);
        reopened
            .apply_with(id, join("lead", replacement, None, None), &panes)
            .unwrap();
        let mail = inbox(&reopened, &panes);
        assert_eq!(mail.len(), 1);
        assert!(
            matches!(&mail[0].kind, daedalus_proto::agent_bus::EventKind::Message { text, .. } if text == "Ordinary mail")
        );
        assert_eq!(read_inbox(&reopened, id, &panes, "lead"), 1);
    }

    #[test]
    fn set_nudges_and_leave_keep_profiles_consistent() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let workspace = WorkspaceId::new();
        let [lead, worker] = [PaneId::new(), PaneId::new()];
        let panes = agent_panes(&[lead, worker], &[]);
        let request = |request| store.apply_with(workspace, request, &panes).unwrap();
        request(join("lead", lead, None, None));
        request(join("worker", worker, Some("GPT"), None));
        let (_, committed) = store
            .apply_tracked(
                workspace,
                Request::SetNudges {
                    name: "worker".into(),
                    enabled: false,
                },
                None,
                &panes,
            )
            .unwrap();
        assert!(committed, "a changed switch is recorded as an action");
        let reopened = Store::new(Some(directory.path().to_owned()));
        assert!(!board_participant(&reopened, workspace, &panes, "worker").nudges);

        request(Request::Send {
            from: "lead".into(),
            to: "worker".into(),
            text: "before leaving".into(),
        });
        request(Request::Leave {
            name: "worker".into(),
        });
        request(join("worker", worker, None, None));
        let rejoined = board_participant(&store, workspace, &panes, "worker");
        assert!(rejoined.nudges);
        assert_eq!(rejoined.model, None);
        assert_eq!(read_inbox(&store, workspace, &panes, "worker"), 0);
        assert!(matches!(
            store.apply_with(
                workspace,
                Request::SetNudges {
                    name: "nobody".into(),
                    enabled: true,
                },
                &panes
            ),
            Err(ProtoError::InvalidRequest(_))
        ));
    }

    fn timeline(store: &Store, workspace: WorkspaceId, panes: &PaneAvailability) -> Vec<Event> {
        let Reply::Timeline { page } = store
            .apply_with(workspace, Request::Timeline { after: 0 }, panes)
            .unwrap()
        else {
            panic!("expected a timeline");
        };
        page.events
    }

    #[test]
    fn events_and_tasks_carry_the_time_they_were_recorded() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(Some(directory.path().to_owned()));
        let workspace = WorkspaceId::new();
        let [lead, worker] = [PaneId::new(), PaneId::new()];
        let panes = agent_panes(&[lead, worker], &[]);
        let request = |request| store.apply_with(workspace, request, &panes).unwrap();
        request(join("lead", lead, None, None));
        request(join("worker", worker, None, None));
        request(Request::SelectOrchestrator {
            name: "lead".into(),
        });
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let Reply::Proposed { task: proposed } = request(Request::Dispatch {
            from: "lead".into(),
            to: "worker".into(),
            goal: "Implement".into(),
            done_when: "Verified".into(),
            artifacts: vec![],
        }) else {
            panic!("expected a proposal");
        };
        assert!(proposed.created_at_ms >= before, "{proposed:?}");
        assert_eq!(proposed.claimed_at_ms, None);
        // Approval moves the task and keeps its age.
        let Reply::Dispatched { task: queued } = request(Request::Approve { task: proposed.id })
        else {
            panic!("expected a queued task");
        };
        assert_eq!(queued.created_at_ms, proposed.created_at_ms);
        let Reply::Claimed {
            task: Some(claimed),
        } = request(Request::Claim {
            name: "worker".into(),
        })
        else {
            panic!("expected a claim");
        };
        let claimed_at = claimed.claimed_at_ms.expect("a claim time");
        assert!(claimed_at >= claimed.created_at_ms);
        assert_eq!(claimed.created_at_ms, proposed.created_at_ms);
        let events = timeline(&store, workspace, &panes);
        assert!(!events.is_empty());
        assert!(events.iter().all(|event| event.at_ms > 0), "{events:?}");

        let reopened = Store::new(Some(directory.path().to_owned()));
        assert_eq!(timeline(&reopened, workspace, &panes), events);
        let Reply::Board(board) = reopened
            .apply_with(workspace, Request::Board, &panes)
            .unwrap()
        else {
            panic!("expected a board");
        };
        assert_eq!(board.tasks, [claimed]);
    }

    fn inbox_texts(
        store: &Store,
        workspace: WorkspaceId,
        panes: &PaneAvailability,
        name: &str,
    ) -> Vec<String> {
        let Reply::Inbox { messages, .. } = store
            .apply_with(
                workspace,
                Request::Inbox {
                    name: name.into(),
                    after: 0,
                },
                panes,
            )
            .unwrap()
        else {
            panic!("expected an inbox");
        };
        messages
            .events
            .into_iter()
            .filter_map(|event| match event.kind {
                EventKind::Message { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_person_and_the_team_are_message_parties() {
        use daedalus_proto::agent_bus::{PERSON, TEAM};
        let store = Store::new(None);
        let workspace = WorkspaceId::new();
        let [lead, builder, docs] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let panes = agent_panes(&[lead, builder, docs], &[]);
        let request = |request| store.apply_with(workspace, request, &panes);
        for (name, pane) in [("lead", lead), ("builder", builder), ("docs", docs)] {
            request(join(name, pane, None, None)).unwrap();
        }
        let send = |from: &str, to: &str, text: &str| {
            request(Request::Send {
                from: from.into(),
                to: to.into(),
                text: text.into(),
            })
        };
        send(PERSON, "builder", "from the person").unwrap();
        send("lead", TEAM, "to the team").unwrap();
        send("docs", PERSON, "to the person").unwrap();
        assert_eq!(
            send(PERSON, PERSON, "to myself"),
            Err(ProtoError::InvalidRequest(
                "The person cannot send a message to the person.".into()
            ))
        );
        // The team is somewhere to send to, never someone sending.
        assert!(matches!(
            send(TEAM, "builder", "as the team"),
            Err(ProtoError::InvalidRequest(_))
        ));

        assert_eq!(
            inbox_texts(&store, workspace, &panes, "builder"),
            ["from the person", "to the team"]
        );
        assert_eq!(
            inbox_texts(&store, workspace, &panes, "docs"),
            ["to the team"]
        );
        // The sender does not get its own team message back.
        assert!(inbox_texts(&store, workspace, &panes, "lead").is_empty());
        assert_eq!(read_inbox(&store, workspace, &panes, "builder"), 2);
        assert_eq!(read_inbox(&store, workspace, &panes, "lead"), 0);

        let to_person: Vec<_> = timeline(&store, workspace, &panes)
            .into_iter()
            .filter(|event| {
                matches!(&event.kind, EventKind::Message { from, to, .. } if from == "docs" && to == PERSON)
            })
            .collect();
        assert_eq!(to_person.len(), 1);
    }

    #[test]
    fn person_team_and_you_are_reserved_names() {
        let store = Store::new(None);
        let workspace = WorkspaceId::new();
        let pane = PaneId::new();
        let panes = agent_panes(&[pane], &[]);
        for name in ["person", "team", "Team", "you", "You", "YOU"] {
            assert_eq!(
                store.apply_with(workspace, join(name, pane, None, None), &panes),
                Err(ProtoError::InvalidRequest(format!(
                    "{name} is reserved. Choose another name."
                )))
            );
        }
        store
            .apply_with(workspace, join("teammate", pane, None, None), &panes)
            .unwrap();
    }
}

#[cfg(test)]
mod plan_tests;

#[cfg(test)]
mod team_tests;
