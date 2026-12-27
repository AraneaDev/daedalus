//! An inbox credential belongs to one window and one trusted bridge. Each
//! workspace has at most one RPC in flight, so snapshots cannot overtake marks.
use super::{HashMap, HashSet, Uuid, VecDeque, WorkspaceId};
use crate::bridge::UiCommand;
use daedalus_proto::rpc::{InboxCredential, InboxRead, InboxReads, InboxReceipt};
use std::sync::Arc;

#[derive(Debug, Clone, Copy)]
pub struct InboxConnection {
    pub bridge: Uuid,
    pub epoch: Uuid,
    pub connection: Uuid,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Shared,
    Independent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    Rejected,
    Expired,
    Unavailable,
}

#[derive(Debug, Default)]
struct WorkspaceReads {
    independent: HashSet<InboxReceipt>,
    done: HashMap<daedalus_proto::PaneId, VecDeque<u64>>,
    confirmed: HashSet<InboxReceipt>,
    pending: VecDeque<InboxReceipt>,
    ticket: Option<(Uuid, Option<InboxReceipt>)>,
    retry: bool,
    refresh: bool,
}

#[derive(Debug, Default)]
pub struct WindowReads {
    bridge: Option<(Uuid, Uuid)>,
    connection: Option<Uuid>,
    credential: Option<Arc<InboxCredential>>,
    mode: Mode,
    verified: bool,
    rejected: bool,
    cursor: usize,
    workspaces: HashMap<WorkspaceId, WorkspaceReads>,
}

impl WindowReads {
    pub fn capability(&mut self, trusted: Option<InboxConnection>) {
        self.disconnect();
        let bridge = trusted.map(|t| (t.bridge, t.epoch));
        if self.bridge != bridge {
            self.sign_out();
        }
        self.bridge = bridge;
        self.connection = trusted.map(|t| t.connection);
    }

    pub(super) fn disconnect(&mut self) {
        self.connection = None;
        for reads in self.workspaces.values_mut() {
            reads.ticket = None;
            reads.retry = false;
        }
    }

    pub fn verified(&self) -> bool {
        self.verified
    }

    pub fn can_sign_in(&self) -> bool {
        self.connection.is_some() && self.credential.is_none()
    }

    pub fn sign_in(&mut self, key: InboxCredential) {
        if self.can_sign_in() {
            self.sign_out();
            if key
                .0
                .strip_prefix("dinbox.")
                .is_some_and(|id| Uuid::try_parse(id).is_ok())
            {
                self.credential = Some(Arc::new(key));
            } else {
                self.rejected = true;
            }
        }
    }

    pub fn sign_out(&mut self) {
        *self = Self {
            bridge: self.bridge,
            connection: self.connection,
            ..Default::default()
        };
    }

    pub fn toggle(&mut self) {
        if let Some(key) = &self.credential
            && self.verified
        {
            // Invalidate queued commands (weak references) and all reply tickets.
            self.credential = Some(Arc::new((**key).clone()));
            for w in self.workspaces.values_mut() {
                *w = WorkspaceReads {
                    independent: std::mem::take(&mut w.independent),
                    done: std::mem::take(&mut w.done),
                    ..Default::default()
                };
            }
            self.mode = match self.mode {
                Mode::Independent => Mode::Shared,
                Mode::Shared => Mode::Independent,
            };
        }
    }

    fn shared(&self) -> bool {
        self.mode == Mode::Shared && self.credential.is_some()
    }

    pub(super) fn heading(&self) -> &'static str {
        if self.credential.is_none() {
            if self.connection.is_none() {
                "Local only · Sharing unavailable"
            } else if self.rejected {
                "Local · Sign-in rejected · F2 retry"
            } else {
                "Local only · F2 sign in"
            }
        } else if self.mode == Mode::Independent {
            "Independent · F3 share · F4 sign out"
        } else if self.connection.is_none() || self.workspaces.values().any(|w| w.retry) {
            "Sync paused · Retrying · F4 sign out"
        } else if !self.verified {
            "Signing in… · F4 cancel"
        } else {
            "Shared · F3 independent · F4 sign out"
        }
    }

    pub(super) fn retain(&mut self, workspaces: &[super::WorkspaceView]) {
        self.workspaces.retain(|id, reads| {
            let Some(ws) = workspaces.iter().find(|ws| ws.id == *id) else {
                return false;
            };
            reads.done.retain(|pane, _| ws.panes.contains(pane));
            true
        });
    }

    pub(super) fn contains(&self, id: WorkspaceId, item: InboxReceipt, local: bool) -> bool {
        if !self.verified {
            return local;
        }
        self.workspaces.get(&id).is_some_and(|w| match self.mode {
            Mode::Independent => match item {
                InboxReceipt::Done { pane_id, revision } => w
                    .done
                    .get(&pane_id)
                    .is_some_and(|items| items.contains(&revision)),
                InboxReceipt::Board { .. } => w.independent.contains(&item),
            },
            Mode::Shared => w.confirmed.contains(&item) || w.pending.contains(&item),
        })
    }

    pub(super) fn retain_board(&mut self, id: WorkspaceId, live: &HashSet<super::Receipt>) {
        if let Some(w) = self.workspaces.get_mut(&id) {
            w.independent.retain(|item| match item {
                InboxReceipt::Board { sequence, task_id } => live.contains(&(*sequence, *task_id)),
                _ => true,
            });
        }
    }

    /// The signed-out window keeps its own receipts, separate from both
    /// signed-in modes. A sign-out drops even independent account marks.
    pub(super) fn mark(&mut self, id: WorkspaceId, item: InboxReceipt) -> bool {
        if !self.verified {
            return false;
        }
        if self.mode == Mode::Independent {
            let w = self.workspaces.entry(id).or_default();
            // Different report IDs can coexist in a pane. A clear can
            // reveal an older Done revision after a newer one was read.
            if let InboxReceipt::Done { pane_id, revision } = item {
                // Match the VT program report limit for a long-lived terminal.
                let revisions = w.done.entry(pane_id).or_default();
                revisions.retain(|r| *r != revision);
                revisions.push_back(revision);
                if revisions.len() > 256 {
                    revisions.pop_front();
                }
            } else {
                w.independent.insert(item);
            }
        } else if !self.contains(id, item, false) {
            self.workspaces
                .entry(id)
                .or_default()
                .pending
                .push_back(item);
        }
        true
    }

    /// Leave room on the foreground RPC queue for terminal input. A pending
    /// mark returns the full snapshot, satisfying the scheduled refresh too.
    pub fn requests(
        &mut self,
        workspaces: &[super::WorkspaceView],
        refresh: bool,
    ) -> Vec<UiCommand> {
        if !self.shared() || self.connection.is_none() {
            return Vec::new();
        }
        let busy = self
            .workspaces
            .values()
            .filter(|w| w.ticket.is_some())
            .count();
        if refresh {
            for ws in workspaces {
                let w = self.workspaces.entry(ws.id).or_default();
                w.refresh = w.ticket.is_none();
            }
        }
        let mut commands = Vec::new();
        for _ in 0..workspaces.len() {
            if busy + commands.len() >= 2 {
                break;
            }
            self.cursor %= workspaces.len();
            let id = workspaces[self.cursor].id;
            self.cursor += 1;
            if let Some(command) = self.request(id, false) {
                commands.push(command);
            }
        }
        commands
    }

    fn request(&mut self, workspace_id: WorkspaceId, refresh: bool) -> Option<UiCommand> {
        if !self.shared() {
            return None;
        }
        let connection = self.connection?;
        let w = self.workspaces.entry(workspace_id).or_default();
        if w.ticket.is_some() || (!refresh && !w.refresh && (w.retry || w.pending.is_empty())) {
            return None;
        }
        w.refresh = false;
        let item = w.pending.front().copied();
        let ticket = Uuid::new_v4();
        w.ticket = Some((ticket, item));
        Some(UiCommand::InboxRead {
            connection,
            credential: Arc::downgrade(self.credential.as_ref()?),
            ticket,
            request: match item {
                None => InboxRead::List { workspace_id },
                Some(receipt) => InboxRead::Mark {
                    workspace_id,
                    receipt,
                },
            },
        })
    }

    pub fn receive(
        &mut self,
        id: WorkspaceId,
        ticket: Uuid,
        result: Result<InboxReads, ReadError>,
    ) -> bool {
        let Some(w) = self.workspaces.get_mut(&id) else {
            return false;
        };
        let Some((_, item)) = w.ticket.filter(|(active, _)| *active == ticket) else {
            return false;
        };
        w.ticket = None;
        w.retry = result == Err(ReadError::Unavailable);
        if item.is_some() && !w.retry {
            w.pending.pop_front();
        }
        match result {
            Ok(reads) => {
                self.verified = true;
                w.confirmed = reads.receipts.into_iter().collect();
                w.pending.retain(|item| !w.confirmed.contains(item));
            }
            Err(ReadError::Rejected) => {
                self.sign_out();
                self.rejected = true;
            }
            Err(ReadError::Expired | ReadError::Unavailable) => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::PaneId;

    #[test]
    fn inbox_reads_retry_same_daemon_only_and_reject_stale_acknowledgements() {
        let mut reads = WindowReads::default();
        let id = WorkspaceId::new();
        let trusted = InboxConnection {
            bridge: Uuid::new_v4(),
            epoch: Uuid::new_v4(),
            connection: Uuid::new_v4(),
        };
        let item = InboxReceipt::Done {
            pane_id: PaneId::new(),
            revision: 2,
        };
        let key = || InboxCredential(format!("dinbox.{}", Uuid::new_v4()));
        reads.sign_in(key());
        assert!(reads.request(id, true).is_none());
        reads.capability(Some(trusted));
        reads.sign_in(key());
        let Some(UiCommand::InboxRead { ticket, .. }) = reads.request(id, true) else {
            panic!()
        };
        reads.receive(id, ticket, Ok(InboxReads::default()));
        assert!(reads.mark(id, item));
        let Some(UiCommand::InboxRead { ticket, .. }) = reads.request(id, false) else {
            panic!()
        };
        reads.receive(id, ticket, Err(ReadError::Unavailable));
        assert!(reads.request(id, false).is_none());
        let Some(UiCommand::InboxRead { ticket: late, .. }) = reads.request(id, true) else {
            panic!()
        };
        reads.disconnect();
        assert!(reads.request(id, true).is_none());
        let new = Uuid::new_v4();
        reads.capability(Some(InboxConnection {
            connection: new,
            ..trusted
        }));
        let Some(UiCommand::InboxRead {
            ticket,
            connection,
            request,
            ..
        }) = reads.request(id, true)
        else {
            panic!()
        };
        assert_eq!(connection, new);
        assert_eq!(
            request,
            InboxRead::Mark {
                workspace_id: id,
                receipt: item
            }
        );
        assert!(!reads.receive(id, late, Err(ReadError::Rejected)));
        assert!(reads.contains(id, item, false));
        reads.receive(id, ticket, Err(ReadError::Rejected));
        assert!(reads.can_sign_in());
        assert!(!reads.contains(id, item, false));
        reads.sign_in(key());
        let Some(UiCommand::InboxRead { credential, .. }) = reads.request(id, true) else {
            panic!()
        };
        reads.capability(Some(InboxConnection {
            epoch: Uuid::new_v4(),
            ..trusted
        }));
        assert!(credential.upgrade().is_none());
        assert!(reads.request(id, true).is_none());
    }

    #[test]
    fn inbox_reads_independent_done_retains_a_revealed_revision() {
        let mut reads = WindowReads {
            verified: true,
            mode: Mode::Independent,
            ..Default::default()
        };
        let ws = WorkspaceId::new();
        let pane_id = daedalus_proto::PaneId::new();
        let done = |revision| InboxReceipt::Done { pane_id, revision };
        assert!(reads.mark(ws, done(5)));
        assert!(reads.mark(ws, done(8)));
        assert!(reads.contains(ws, done(5), false));
        assert!(reads.contains(ws, done(8), false));
        assert!(!reads.contains(ws, done(9), false));
        for n in 9..=264 {
            reads.mark(ws, done(n));
        }
        assert!(!reads.contains(ws, done(8), false));
        assert!(reads.contains(ws, done(9), false));
    }
}
