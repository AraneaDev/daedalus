use crate::bridge::UiCommand;
use crate::view_preferences::{endpoint_scope, read, write};
use daedalus_proto::WorkspaceId;
use daedalus_proto::actions::ActionOrigin;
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
            pending: None,
            serial: 0,
            deadline: Instant::now(),
        }
    }

    pub fn connection(&mut self, supported: bool) {
        self.supported = supported;
        self.pending = None;
        self.deadline = Instant::now();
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
                    .map(|event| format!("{} · {}", event.action, origin_label(event.origin))),
            )
    }

    pub fn sidebar_rows(&self, workspace: WorkspaceId) -> Vec<String> {
        self.saved
            .events
            .iter()
            .rev()
            .filter(|event| event.workspace_id == Some(workspace))
            .take(10)
            .map(|event| {
                let origin = match event.origin {
                    ActionOrigin::DesktopDeclared => "Desktop (declared)",
                    ActionOrigin::CliDeclared => "CLI (declared)",
                    ActionOrigin::Http => "HTTP",
                    ActionOrigin::HumanAuthenticated => "Human (authenticated)",
                    ActionOrigin::AutomationAuthenticated => "Automation (authenticated)",
                    ActionOrigin::DaemonBackground => "Daemon (background)",
                    origin => origin_label(origin),
                };
                format!("{} · {origin}", action_label(&event.action))
            })
            .collect()
    }
}

fn action_label(action: &str) -> &str {
    match action {
        "workspace.create_manual" | "workspace.create" => "Opened workspace",
        "workspace.create_and_provision" => "Created workspace",
        "workspace.close" => "Closed workspace",
        "workspace.provision" => "Started default terminals",
        "worktree.create" => "Opened worktree",
        "setup.save_and_launch" => "Saved terminal setup",
        "setup.launch_assignment" => "Started saved terminal",
        "setup.launch_reviewed" => "Launched terminal assignments",
        "setup.launch_runner" => "Started saved runner",
        "setup.install" => "Started installer",
        "terminal.spawn" => "Started terminal",
        "terminal.close" => "Closed terminal",
        "terminal.input" | "terminal.send_bytes" => "Sent terminal input",
        "terminal.paste" => "Pasted terminal input",
        "terminal.resize" => "Resized terminal",
        "terminal.take_resize_ownership" => "Took control of terminal size",
        "terminal.replace_agent" => "Replaced agent",
        "terminal.forward_failure" => "Forwarded failure",
        "workspace.run_manifest_action" => "Ran project action",
        "settings.update" => "Updated shared settings",
        "widget.create" => "Added widget",
        "widget.update" => "Updated widget",
        "widget.duplicate" => "Duplicated widget",
        "widget.remove" => "Removed widget",
        "widget.move" => "Moved widget",
        "widget.pin" => "Changed widget pin",
        "widget.refresh" => "Refreshed widget",
        "widget.activate" | "widget.invoke" => "Ran widget action",
        "widget.template.update" => "Updated widget templates",
        "sharing.apply_import" => "Imported workspace settings",
        "sharing.apply_creation" => "Created workspace from shared settings",
        "agent.join" => "Registered participant",
        "agent.leave" => "Removed participant",
        "agent.select_orchestrator" => "Selected orchestrator",
        "agent.set_approval_mode" => "Updated approval mode",
        "agent.dispatch" | "agent.dispatch_checked" => "Requested task",
        "agent.approve" => "Approved task",
        "agent.reject" => "Rejected task",
        "agent.claim" => "Claimed task",
        "agent.finish" => "Finished task",
        "agent.cancel" => "Canceled task",
        "agent.send" => "Sent agent message",
        "agent.plan.apply" => "Updated goal plan",
        "status.publish" => "Published external status",
        "status.clear" => "Cleared external status",
        "status.set_agent" => "Updated agent state",
        _ => action,
    }
}

pub fn origin_label(origin: ActionOrigin) -> &'static str {
    match origin {
        ActionOrigin::DaemonRpc => "Daemon RPC",
        ActionOrigin::DesktopDeclared => "Desktop client",
        ActionOrigin::CliDeclared => "CLI client",
        ActionOrigin::Http => "HTTP client",
        ActionOrigin::HumanAuthenticated => "Authenticated human",
        ActionOrigin::AutomationAuthenticated => "Authenticated automation",
        ActionOrigin::LocalHook => "Local status hook",
        ActionOrigin::DaemonBackground => "Daemon background",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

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
        feed.connection(true);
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
        fresh.connection(true);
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
            Some("widget.pin · Authenticated human")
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
