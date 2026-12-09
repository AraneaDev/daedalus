mod state;

use crate::persistence::write_json_atomic;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{ApprovalMode, Reply, Request};
use daedalus_proto::agent_plan::{self, Command};
use daedalus_proto::{PaneId, ProtoError, WorkspaceId};
use state::State;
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

    pub(crate) async fn request(
        &self,
        id: WorkspaceId,
        request: Request,
        expected_mode: Option<ApprovalMode>,
        online: HashSet<PaneId>,
        lifecycle: OwnedMutexGuard<()>,
    ) -> Result<(Reply, bool), ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            // The RPC can be cancelled while its blocking transaction is still running.
            let _lifecycle = lifecycle;
            store.apply_tracked(id, request, expected_mode, &online)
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
        self.apply_tracked(id, request, None, online)
            .map(|(reply, _)| reply)
    }

    fn apply_tracked(
        &self,
        id: WorkspaceId,
        request: Request,
        expected_mode: Option<ApprovalMode>,
        online: &HashSet<PaneId>,
    ) -> Result<(Reply, bool), ProtoError> {
        self.transact(id, |state| {
            if let Some(mode) = expected_mode {
                state.require_approval_mode(mode)?;
            }
            if !request.is_write() {
                return state.read(&request, online).map(|reply| (reply, None));
            }
            let mut next = state.clone();
            let reply = next.write(request, online)?;
            let changed = next.sequence != state.sequence;
            Ok((reply, changed.then_some(next)))
        })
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
    ) -> Result<(agent_plan::Reply, bool), ProtoError> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let _lifecycle = lifecycle;
            store.transact_plan(id, command, &panes)
        })
        .await
        .map_err(|error| ProtoError::Internal(error.to_string()))?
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
        self.transact_plan(
            id,
            command,
            &PaneAvailability {
                online: online.clone(),
                stopped: exited.clone(),
                present: online.union(exited).copied().collect(),
            },
        )
    }

    fn transact_plan(
        &self,
        id: WorkspaceId,
        command: Option<(Command, ActionOrigin)>,
        panes: &PaneAvailability,
    ) -> Result<(agent_plan::Reply, bool), ProtoError> {
        self.transact(id, |state| {
            let Some((command, origin)) = command else {
                return Ok((state.plan_read(panes), None));
            };
            let mut next = state.clone();
            let (reply, changed) = next.plan_write(command, origin, panes)?;
            Ok((reply, changed.then_some(next)))
        })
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
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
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
}

#[cfg(test)]
mod plan_tests;
