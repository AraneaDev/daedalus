use crate::bridge::UiCommand;
use crate::view_preferences::{endpoint_scope, read, write};
use daedalus_proto::WorkspaceId;
use daedalus_proto::actions::action_label;
use daedalus_proto::actions_v2::{ActionEvent, EventCursor, EventPage};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const RETAINED: usize = 120;

#[derive(Default, Deserialize, Serialize)]
struct StoredFeed {
    cursor: Option<EventCursor>,
    events: Vec<ActionEvent>,
    gap: bool,
}

pub struct ActionFeed {
    path: PathBuf,
    saved: StoredFeed,
    supported: bool,
    live_epoch: Option<uuid::Uuid>,
    pending: Option<u64>,
    serial: u64,
    deadline: Instant,
}

impl ActionFeed {
    pub fn new(profile: &Path, endpoint: &Path) -> Self {
        let path = profile
            .with_added_extension("history")
            .join(endpoint_scope(endpoint))
            .join("actions.json");
        Self {
            saved: read(&path).unwrap_or_default(),
            path,
            supported: false,
            live_epoch: None,
            pending: None,
            serial: 0,
            deadline: Instant::now(),
        }
    }

    pub fn connection(&mut self, supported: bool, epoch: Option<uuid::Uuid>) {
        // The persisted cursor can belong to a prior daemon at this endpoint.
        self.live_epoch = epoch;
        self.supported = supported;
        self.pending = None;
        self.deadline = Instant::now();
    }

    pub fn live_epoch(&self) -> Option<uuid::Uuid> {
        self.live_epoch
    }

    pub fn supported(&self) -> bool {
        self.supported
    }

    pub fn deadline(&self) -> Option<Instant> {
        (self.supported && self.pending.is_none()).then_some(self.deadline)
    }

    pub fn request(&mut self, now: Instant) -> Option<UiCommand> {
        if self.deadline()? > now {
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        let token = self.serial;
        self.pending = Some(token);
        Some(UiCommand::ReadActionEvents {
            token,
            after: self.saved.cursor,
        })
    }

    pub fn received(&mut self, token: u64, page: Result<EventPage, String>) -> bool {
        if self.pending != Some(token) {
            return false;
        }
        self.pending = None;
        self.deadline = Instant::now() + Duration::from_secs(if page.is_ok() { 2 } else { 5 });
        let Ok(page) = page else {
            return false;
        };
        // A background transport can resolve to a different daemon.
        if self
            .live_epoch
            .is_some_and(|epoch| epoch != page.cursor.epoch)
        {
            return false;
        }
        let changed = self.saved.cursor != Some(page.cursor) || page.gap;
        if !changed {
            return false;
        }
        if page.gap
            || self
                .saved
                .cursor
                .is_some_and(|saved| saved.epoch != page.cursor.epoch)
        {
            self.saved.events.clear();
            self.saved.gap = true;
        }
        let last = self
            .saved
            .events
            .last()
            .map_or(0, |event| event.cursor.sequence);
        self.saved
            .events
            .extend(page.events.into_iter().filter(|event| {
                event.cursor.epoch == page.cursor.epoch && event.cursor.sequence > last
            }));
        if self.saved.events.len() > RETAINED {
            self.saved
                .events
                .drain(..self.saved.events.len() - RETAINED);
        }
        self.saved.cursor = Some(page.cursor);
        if let Err(error) = write(&self.path, &self.saved) {
            tracing::warn!(%error, "Could not persist the workbench action feed");
        }
        true
    }

    pub fn rows(&self, workspace: WorkspaceId) -> impl Iterator<Item = String> + '_ {
        self.saved
            .gap
            .then_some("Earlier activity is unavailable.".to_owned())
            .into_iter()
            .chain(
                self.saved
                    .events
                    .iter()
                    .rev()
                    .filter(move |event| {
                        event.workspace_id == Some(workspace) || event.workspace_id.is_none()
                    })
                    .map(|event| format!("{} · {}", event.action, event.origin.label())),
            )
    }

    pub fn sidebar_rows(&self, workspace: WorkspaceId) -> Vec<String> {
        self.saved
            .events
            .iter()
            .rev()
            .filter(|event| event.workspace_id == Some(workspace))
            .take(10)
            .map(|event| format!("{} · {}", action_label(&event.action), event.origin.label()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::actions::ActionOrigin;
    use uuid::Uuid;

    #[test]
    fn background_pages_cannot_change_the_foreground_identity() {
        let dir = tempfile::tempdir().unwrap();
        let mut feed = ActionFeed::new(&dir.path().join("profile"), Path::new("socket"));
        let foreground = Uuid::new_v4();
        feed.connection(true, Some(foreground));
        let UiCommand::ReadActionEvents { token, .. } = feed.request(Instant::now()).unwrap()
        else {
            panic!()
        };
        let page = EventPage {
            cursor: EventCursor {
                epoch: Uuid::new_v4(),
                sequence: 1,
            },
            events: vec![],
            gap: true,
        };
        assert!(!feed.received(token, Ok(page)));
        assert_eq!(feed.live_epoch(), Some(foreground));
        assert_eq!(feed.saved.cursor, None);
    }

    #[test]
    fn feed_restores_cursor_and_discards_stale_replies_after_a_gap() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let endpoint = Path::new("socket");
        let mut feed = ActionFeed::new(&profile, endpoint);
        let ws = WorkspaceId::new();
        let cursor = EventCursor {
            epoch: Uuid::new_v4(),
            sequence: 8,
        };
        feed.connection(true, Some(cursor.epoch));
        let UiCommand::ReadActionEvents { token, after: None } =
            feed.request(Instant::now()).unwrap()
        else {
            panic!()
        };
        let page = EventPage {
            cursor,
            events: vec![ActionEvent {
                cursor,
                workspace_id: Some(ws),
                action: "widget.pin".into(),
                origin: ActionOrigin::HumanAuthenticated,
            }],
            gap: false,
        };
        assert!(feed.received(token, Ok(page.clone())));
        assert_eq!(
            feed.sidebar_rows(ws),
            ["Changed widget pin · Human (authenticated)"]
        );
        assert!(feed.sidebar_rows(WorkspaceId::new()).is_empty());
        let mut fresh = ActionFeed::new(&profile, endpoint);
        assert_eq!(feed.live_epoch(), Some(cursor.epoch));
        feed.connection(false, None);
        assert_eq!(feed.live_epoch(), None);
        fresh.connection(true, None);
        assert_eq!(fresh.live_epoch(), None);
        let UiCommand::ReadActionEvents {
            token: pending,
            after,
        } = fresh.request(Instant::now()).unwrap()
        else {
            panic!()
        };
        assert_eq!(after, Some(cursor));
        assert_eq!(
            fresh.rows(ws).next().as_deref(),
            Some("widget.pin · Human (authenticated)")
        );
        assert!(!fresh.received(pending + 1, Ok(page)));
        assert!(fresh.received(
            pending,
            Ok(EventPage {
                cursor: EventCursor {
                    epoch: Uuid::new_v4(),
                    sequence: 0
                },
                gap: true,
                events: Vec::new()
            })
        ));
        assert_eq!(
            fresh.rows(ws).collect::<Vec<_>>(),
            ["Earlier activity is unavailable."]
        );
    }
}
