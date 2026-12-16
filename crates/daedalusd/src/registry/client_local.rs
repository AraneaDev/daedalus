use daedalus_proto::ProtoError;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::actions_v2::client_local::{
    ClientCommand, ClientReply, ClientSession, ClientType, Completion, MAX_TEXT_BYTES, Output,
    Prompt, Receipt, Status, valid_alert, valid_basename, valid_feedback,
};
use daedalus_proto::actions_v2::{ActionCall, ActionKind, ActionRequest, ActionValue};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

const MAX_SESSIONS: usize = 64;
const MAX_REQUESTS: usize = 256;
const VIEW_TTL: Duration = Duration::from_secs(5);
const APPROVAL_TTL: Duration = Duration::from_secs(60);
const RESULT_TTL: Duration = Duration::from_secs(300);
const BROWSER_LEASE: Duration = Duration::from_secs(90);

type CommandResult = (ClientReply, Option<(ActionKind, ActionOrigin)>);

#[derive(Clone, Default)]
pub(crate) struct ClientLocal(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    sessions: HashMap<Uuid, Session>,
    requests: HashMap<Uuid, Request>,
}

struct Session {
    owner: Uuid,
    info: ClientSession,
    lease: Option<Instant>,
}

struct Request {
    session: Uuid,
    approval: Uuid,
    receipt: Receipt,
    fingerprint: [u8; 32],
    origin: ActionOrigin,
    action: ActionKind,
    payload: Option<ActionRequest>,
    status: Status,
    deadline: Instant,
}

impl Request {
    fn settle(&mut self, status: Status, at: Instant) {
        self.status = status;
        self.payload = None;
        self.deadline = at + RESULT_TTL;
    }
}

pub(crate) struct DesktopRegistration {
    local: ClientLocal,
    pub(crate) owner: Uuid,
    pub(crate) session_id: Uuid,
}

impl Drop for DesktopRegistration {
    fn drop(&mut self) {
        self.local.lock().disconnect(self.owner, Instant::now());
    }
}

impl ClientLocal {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub(crate) fn register_desktop(&self, id: Uuid) -> Result<DesktopRegistration, ProtoError> {
        let owner = self.register(id, ClientType::Desktop, true)?;
        Ok(DesktopRegistration {
            local: self.clone(),
            session_id: id,
            owner,
        })
    }

    pub(crate) fn register_browser(&self, id: Uuid, clipboard: bool) -> Result<Uuid, ProtoError> {
        self.register(id, ClientType::Browser, clipboard)
    }

    fn register(&self, id: Uuid, kind: ClientType, clipboard: bool) -> Result<Uuid, ProtoError> {
        let now = Instant::now();
        let mut state = self.lock();
        state.sweep(now);
        if id.is_nil() || state.sessions.contains_key(&id) || state.sessions.len() >= MAX_SESSIONS {
            return Err(invalid("Cannot register this client session."));
        }
        let owner = Uuid::new_v4();
        let mut capabilities = Vec::new();
        if clipboard {
            capabilities.extend(["clipboard.read_text", "clipboard.write_text"]);
        }
        capabilities.extend(["file.pick_open", "file.pick_save", "app.open_url"]);
        if kind == ClientType::Desktop {
            capabilities.push("app.open_editor");
        }
        state.sessions.insert(
            id,
            Session {
                owner,
                lease: (kind == ClientType::Browser).then_some(now + BROWSER_LEASE),
                info: ClientSession {
                    session_id: id,
                    client_type: kind,
                    capabilities: capabilities.into_iter().map(str::to_owned).collect(),
                },
            },
        );
        Ok(owner)
    }

    pub(crate) fn browser_connected(&self, id: Uuid) -> bool {
        let mut state = self.lock();
        state.sweep(Instant::now());
        state
            .sessions
            .get(&id)
            .is_some_and(|session| session.info.client_type == ClientType::Browser)
    }

    pub(crate) fn unavailable(&self, id: Uuid, action: &str) -> Option<&'static str> {
        let mut state = self.lock();
        state.sweep(Instant::now());
        match state.sessions.get(&id) {
            None => Some("Select a connected client window or tab."),
            Some(session)
                if !session
                    .info
                    .capabilities
                    .iter()
                    .any(|entry| entry == action) =>
            {
                Some("The selected client does not support this operation.")
            }
            Some(_) => None,
        }
    }

    pub(crate) fn execute(
        &self,
        call: ActionCall,
        origin: ActionOrigin,
    ) -> Result<ActionValue, ProtoError> {
        let now = Instant::now();
        let mut state = self.lock();
        state.sweep(now);
        match call.request {
            ActionRequest::ListClientSessions {} => {
                let mut sessions: Vec<_> =
                    state.sessions.values().map(|s| s.info.clone()).collect();
                sessions.sort_unstable_by_key(|session| session.session_id);
                Ok(ActionValue::ClientSessions(sessions))
            }
            ActionRequest::ClientRequestStatus { receipt } => state
                .requests
                .values()
                .find(|request| request.receipt == receipt)
                .map(|request| ActionValue::ClientStatus(request.status.clone()))
                .ok_or_else(|| denied("Unknown client request receipt.")),
            _ => state
                .submit(call, origin, now)
                .map(ActionValue::ClientReceipt),
        }
    }

    // A caller can only inspect a pending navigation on its own registration.
    pub(super) fn pending_view(
        &self,
        owner: Uuid,
        client: ClientType,
        approval: Uuid,
    ) -> Option<(daedalus_proto::WorkspaceId, daedalus_proto::PaneId, u64)> {
        let state = self.lock();
        let request = state.requests.values().find(|r| r.approval == approval)?;
        let session = state.sessions.get(&request.session)?;
        if session.owner != owner || session.info.client_type != client {
            return None;
        }
        match request.payload.as_ref()? {
            ActionRequest::PaneView {
                workspace_id,
                pane_id,
                revision,
                ..
            } => Some((*workspace_id, *pane_id, *revision)),
            _ => None,
        }
    }

    pub(crate) fn command(
        &self,
        owner: Uuid,
        client: ClientType,
        command: ClientCommand,
    ) -> Result<CommandResult, ProtoError> {
        let now = Instant::now();
        let mut state = self.lock();
        state.sweep(now);
        let (id, session) = state
            .sessions
            .iter_mut()
            .find(|(_, session)| session.owner == owner && session.info.client_type == client)
            .ok_or_else(|| denied("Unknown client registration."))?;
        let id = *id;
        if client == ClientType::Browser {
            session.lease = Some(now + BROWSER_LEASE);
        }
        if command == ClientCommand::Disconnect {
            state.disconnect(owner, now);
            return Ok((ClientReply::Ok, None));
        }
        if command == ClientCommand::PollInteractive {
            for action in [ActionKind::NotificationShow, ActionKind::FeedbackDraft] {
                if !session.info.capabilities.iter().any(|id| id == action.id()) {
                    session.info.capabilities.push(action.id().into());
                }
            }
        }
        if matches!(
            command,
            ClientCommand::PollViewer | ClientCommand::PollInteractive
        ) && !session
            .info
            .capabilities
            .iter()
            .any(|id| id == ActionKind::PaneView.id())
        {
            session
                .info
                .capabilities
                .push(ActionKind::PaneView.id().into());
        }
        if matches!(
            command,
            ClientCommand::Poll | ClientCommand::PollViewer | ClientCommand::PollInteractive
        ) {
            let prompt = state
                .requests
                .values()
                .filter(|request| request.session == id && request.status == Status::Pending)
                .min_by_key(|request| request.deadline)
                .and_then(|request| {
                    Some(Prompt {
                        approval_id: request.approval,
                        requester: request.origin,
                        request: request.payload.clone()?,
                        expires_in_ms: request.deadline.saturating_duration_since(now).as_millis()
                            as u64,
                    })
                });
            return Ok((ClientReply::Prompt(prompt.map(Box::new)), None));
        }
        let approval = match command {
            ClientCommand::Begin { approval_id }
            | ClientCommand::Decline { approval_id }
            | ClientCommand::Finish { approval_id, .. } => approval_id,
            ClientCommand::Poll
            | ClientCommand::PollViewer
            | ClientCommand::PollInteractive
            | ClientCommand::Disconnect => {
                unreachable!()
            }
        };
        let request = state
            .requests
            .values_mut()
            .find(|request| request.session == id && request.approval == approval)
            .ok_or_else(|| denied("Unknown approval for this client."))?;
        let mut event = None;
        match command {
            ClientCommand::Begin { .. } if request.status == Status::Pending => {
                request.status = Status::Running;
                request.payload = None;
            }
            ClientCommand::Decline { .. } if request.status == Status::Pending => {
                request.settle(Status::Declined, now);
            }
            ClientCommand::Finish { outcome, .. } if request.status == Status::Running => {
                let status = match outcome {
                    Completion::Completed(output) => {
                        if let Err(error) = validate_output(request.action, client, &output) {
                            // The client may already have acted, so the outcome is unknown;
                            // settle it as a browser disconnect would, rather than leave it Running.
                            request.settle(Status::Indeterminate, now);
                            return Err(error);
                        }
                        event = Some((request.action, request.origin));
                        Status::Completed(output)
                    }
                    Completion::Cancelled => Status::Cancelled,
                    Completion::Failed(error) => Status::Failed(error),
                };
                request.settle(status, now);
            }
            _ => return Err(invalid("This client approval is no longer actionable.")),
        }
        Ok((ClientReply::Ok, event))
    }

    pub(crate) fn sweep(&self) {
        self.lock().sweep(Instant::now());
    }
}

impl State {
    fn submit(
        &mut self,
        call: ActionCall,
        origin: ActionOrigin,
        now: Instant,
    ) -> Result<Receipt, ProtoError> {
        let id = call
            .request_id
            .filter(|id| !id.is_nil())
            .ok_or_else(|| invalid("A non-nil request_id is required."))?;
        let session = call
            .session_id
            .filter(|id| !id.is_nil())
            .ok_or_else(|| invalid("A non-nil target session_id is required."))?;
        validate_input(&call.request)?;
        let encoded = serde_json::to_vec(&call).map_err(|_| invalid("Invalid client request."))?;
        let fingerprint = Sha256::digest(encoded).into();
        if let Some(existing) = self.requests.get(&id) {
            if existing.fingerprint == fingerprint && existing.origin == origin {
                return Ok(existing.receipt.clone());
            }
            return Err(invalid(
                "This request_id is already in use by a different client request.",
            ));
        }
        let action = call.request.kind();
        let target = self
            .sessions
            .get(&session)
            .ok_or_else(|| invalid("The target client is disconnected."))?;
        if !target
            .info
            .capabilities
            .iter()
            .any(|entry| entry == action.id())
        {
            return Err(invalid(
                "The target client does not support this operation.",
            ));
        }
        if self.requests.len() >= MAX_REQUESTS {
            return Err(invalid("The client request queue is full."));
        }
        let receipt = Receipt(Uuid::new_v4());
        self.requests.insert(
            id,
            Request {
                session,
                approval: Uuid::new_v4(),
                receipt: receipt.clone(),
                fingerprint,
                origin,
                action,
                payload: Some(call.request),
                status: Status::Pending,
                deadline: now
                    + if matches!(
                        action,
                        ActionKind::PaneView
                            | ActionKind::NotificationShow
                            | ActionKind::FeedbackDraft
                    ) {
                        VIEW_TTL
                    } else {
                        APPROVAL_TTL
                    },
            },
        );
        Ok(receipt)
    }

    fn disconnect(&mut self, owner: Uuid, now: Instant) {
        self.sessions.retain(|_, session| session.owner != owner);
        self.settle_disconnected(now);
    }

    fn settle_disconnected(&mut self, now: Instant) {
        for request in self.requests.values_mut() {
            if !self.sessions.contains_key(&request.session) {
                match request.status {
                    Status::Pending => request.settle(Status::Cancelled, now),
                    Status::Running => request.settle(Status::Indeterminate, now),
                    _ => {}
                }
            }
        }
    }

    fn sweep(&mut self, now: Instant) {
        self.requests.retain(|_, request| {
            if (request.status == Status::Running
                && !matches!(
                    request.action,
                    ActionKind::PaneView | ActionKind::NotificationShow | ActionKind::FeedbackDraft
                ))
                || request.deadline > now
            {
                return true;
            }
            match request.status {
                Status::Running => request.settle(Status::Indeterminate, request.deadline),
                Status::Expired => return false,
                _ => request.settle(Status::Expired, request.deadline),
            }
            request.deadline > now
        });
        self.sessions
            .retain(|_, session| session.lease.is_none_or(|deadline| deadline > now));
        self.settle_disconnected(now);
    }
}

fn validate_input(request: &ActionRequest) -> Result<(), ProtoError> {
    match request {
        ActionRequest::NotificationShow {
            event_id,
            title,
            body,
            corner,
            ..
        } if !valid_alert(event_id, title, body, corner.as_deref()) => {
            Err(invalid("Invalid notification fields or placement."))
        }
        ActionRequest::FeedbackDraft { origin, text } if !valid_feedback(origin, text) => {
            Err(invalid("Invalid feedback draft or origin."))
        }
        ActionRequest::ClipboardWriteText { text } | ActionRequest::PickSave { text, .. }
            if text.len() > MAX_TEXT_BYTES =>
        {
            Err(invalid("Text exceeds 256 KiB."))
        }
        ActionRequest::PickSave { basename, .. } if !valid_basename(basename) => {
            Err(invalid("Provide a TOML basename."))
        }
        ActionRequest::OpenUrl { url }
            if url.len() > 8192
                || !url.split_once("://").is_some_and(|(scheme, _)| {
                    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
                })
                || url.contains('\\')
                || url.chars().any(|ch| ch.is_control() || ch.is_whitespace())
                || url::Url::parse(url).ok().is_none_or(|url| {
                    !matches!(url.scheme(), "http" | "https") || !url.has_host()
                }) =>
        {
            Err(invalid("Provide an HTTP or HTTPS URL."))
        }
        ActionRequest::OpenEditor { path, line, column }
            if path.as_os_str().len() > 8192
                || path
                    .to_str()
                    .is_none_or(|path| path.is_empty() || path.chars().any(char::is_control))
                || *line == Some(0)
                || *column == Some(0) =>
        {
            Err(invalid("Provide a file path and positive location."))
        }
        _ => Ok(()),
    }
}

fn validate_output(
    action: ActionKind,
    client: ClientType,
    output: &Output,
) -> Result<(), ProtoError> {
    use ActionKind::*;
    let valid = match (action, output) {
        (ClipboardReadText, Output::ClipboardText { text }) => text.len() <= MAX_TEXT_BYTES,
        (PickOpen, Output::SelectedFile { basename, text }) => {
            valid_basename(basename) && text.len() <= MAX_TEXT_BYTES
        }
        (
            ClipboardWriteText | OpenUrl | OpenEditor | PickSave | PaneView | FeedbackDraft
            | NotificationShow,
            Output::Done,
        ) => true,
        (PickSave, Output::DownloadStarted) => client == ClientType::Browser,
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(invalid("Invalid client result."))
    }
}

fn invalid(message: &str) -> ProtoError {
    ProtoError::InvalidRequest(message.into())
}

fn denied(message: &str) -> ProtoError {
    ProtoError::Unauthorized(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(session: Uuid, request: ActionRequest) -> ActionCall {
        ActionCall {
            session_id: Some(session),
            request_id: Some(Uuid::new_v4()),
            request,
        }
    }

    #[test]
    fn interactive_viewer_rejects_malformed_and_unsupported_requests() {
        let local = ClientLocal::default();
        let id = Uuid::new_v4();
        let target = local.register_desktop(id).unwrap();
        let submit = |request| local.execute(call(id, request), ActionOrigin::HumanAuthenticated);
        let poll = |command| {
            local
                .command(target.owner, ClientType::Desktop, command)
                .unwrap()
        };
        let draft = |origin: &str, text: &str| ActionRequest::FeedbackDraft {
            origin: origin.into(),
            text: text.into(),
        };
        poll(ClientCommand::PollViewer);
        assert!(submit(draft("agent", "a")).is_err());
        poll(ClientCommand::PollInteractive);
        assert!(submit(draft("unknown", "a")).is_err());
        assert!(submit(draft("person", &"é".repeat(2049))).is_err());
        assert!(submit(draft("person", "\u{202e}")).is_err());
        assert!(
            submit(ActionRequest::NotificationShow {
                event_id: "id".into(),
                title: "test".into(),
                body: "bad\nbody".into(),
                corner: None,
                sound: None,
            })
            .is_err()
        );
        assert!(submit(draft("agent", "line 1\nline 2")).is_ok());
    }

    #[test]
    fn pane_view_target() {
        let local = ClientLocal::default();
        let id = Uuid::new_v4();
        let target = local.register_desktop(id).unwrap();
        let other = local.register_desktop(Uuid::new_v4()).unwrap();
        let origin = ActionOrigin::HumanAuthenticated;
        let view = || {
            call(
                id,
                ActionRequest::PaneView {
                    workspace_id: daedalus_proto::WorkspaceId::new(),
                    pane_id: daedalus_proto::PaneId::new(),
                    revision: 1,
                    zoom: Some(true),
                },
            )
        };
        let send = |owner, command| local.command(owner, ClientType::Desktop, command);
        assert!(local.execute(view(), origin).is_err());
        send(target.owner, ClientCommand::PollViewer).unwrap();
        let first = view();
        local.execute(first.clone(), origin).unwrap();
        assert_eq!(
            send(other.owner, ClientCommand::PollViewer).unwrap().0,
            ClientReply::Prompt(None)
        );
        let ClientReply::Prompt(Some(prompt)) =
            send(target.owner, ClientCommand::PollViewer).unwrap().0
        else {
            panic!("missing navigation")
        };
        assert_eq!(prompt.request, first.request);
        assert!(prompt.expires_in_ms <= 5000);
        let begin = ClientCommand::Begin {
            approval_id: prompt.approval_id,
        };
        assert!(send(other.owner, begin.clone()).is_err());
        send(target.owner, begin).unwrap();
        let mut state = local.lock();
        let key = first.request_id.unwrap();
        let deadline = state.requests[&key].deadline;
        state.sweep(deadline);
        assert_eq!(state.requests[&key].status, Status::Indeterminate);
        drop(state);
        let pending = view();
        local.execute(pending.clone(), origin).unwrap();
        drop(target);
        assert_eq!(
            local.lock().requests[&pending.request_id.unwrap()].status,
            Status::Cancelled
        );
        assert!(local.execute(view(), origin).is_err());
    }

    #[test]
    fn client_local_expiry_erases_results_preserves_receipts_and_revokes_stale_approvals() {
        let local = ClientLocal::default();
        let id = Uuid::new_v4();
        let owner = local.register_desktop(id).unwrap();
        let call = call(id, ActionRequest::ClipboardReadText {});
        let origin = ActionOrigin::AutomationAuthenticated;
        let ActionValue::ClientReceipt(receipt) = local.execute(call.clone(), origin).unwrap()
        else {
            panic!("receipt")
        };
        let (ClientReply::Prompt(Some(prompt)), None) = local
            .command(owner.owner, ClientType::Desktop, ClientCommand::Poll)
            .unwrap()
        else {
            panic!("prompt")
        };
        let initial = local.lock().requests[&call.request_id.unwrap()].deadline;
        local.lock().sweep(initial);
        assert!(
            local
                .command(
                    owner.owner,
                    ClientType::Desktop,
                    ClientCommand::Begin {
                        approval_id: prompt.approval_id
                    }
                )
                .is_err()
        );
        let poll = ActionCall {
            session_id: None,
            request_id: None,
            request: ActionRequest::ClientRequestStatus {
                receipt: receipt.clone(),
            },
        };
        assert_eq!(
            local.execute(poll.clone(), origin).unwrap(),
            ActionValue::ClientStatus(Status::Expired)
        );
        assert_eq!(
            local.execute(call, origin).unwrap(),
            ActionValue::ClientReceipt(receipt)
        );
        local.lock().sweep(initial + RESULT_TTL);
        assert!(local.execute(poll, origin).is_err());
    }

    #[test]
    fn client_local_completed_text_is_erased_after_five_minutes() {
        let local = ClientLocal::default();
        let id = Uuid::new_v4();
        let owner = local.register_desktop(id).unwrap();
        let call = call(id, ActionRequest::ClipboardReadText {});
        let origin = ActionOrigin::DaemonRpc;
        let ActionValue::ClientReceipt(receipt) = local.execute(call.clone(), origin).unwrap()
        else {
            panic!("receipt")
        };
        let (ClientReply::Prompt(Some(prompt)), _) = local
            .command(owner.owner, ClientType::Desktop, ClientCommand::Poll)
            .unwrap()
        else {
            panic!("prompt")
        };
        let approval_id = prompt.approval_id;
        local
            .command(
                owner.owner,
                ClientType::Desktop,
                ClientCommand::Begin { approval_id },
            )
            .unwrap();
        let command = |text: String| ClientCommand::Finish {
            approval_id,
            outcome: Completion::Completed(Output::ClipboardText { text }),
        };
        assert_eq!(
            local
                .command(owner.owner, ClientType::Desktop, command("private".into()))
                .unwrap()
                .1,
            Some((ActionKind::ClipboardReadText, origin))
        );
        assert!(
            local
                .command(owner.owner, ClientType::Desktop, command("repeat".into()))
                .is_err()
        );
        let deadline = local.lock().requests[&call.request_id.unwrap()].deadline;
        local.lock().sweep(deadline);
        assert_eq!(
            local
                .execute(
                    ActionCall {
                        session_id: None,
                        request_id: None,
                        request: ActionRequest::ClientRequestStatus { receipt }
                    },
                    origin
                )
                .unwrap(),
            ActionValue::ClientStatus(Status::Expired)
        );
    }

    #[test]
    fn browser_lease_loss_marks_running_work_indeterminate() {
        let local = ClientLocal::default();
        let id = Uuid::new_v4();
        let credential = local.register_browser(id, false).unwrap();
        assert!(local.unavailable(id, "clipboard.read_text").is_some());
        assert!(local.unavailable(id, "app.open_editor").is_some());
        assert!(local.unavailable(id, "file.pick_open").is_none());
        let call = call(
            id,
            ActionRequest::OpenUrl {
                url: "https://example.com".into(),
            },
        );
        let origin = ActionOrigin::Http;
        let ActionValue::ClientReceipt(receipt) = local.execute(call, origin).unwrap() else {
            panic!("receipt")
        };
        let (ClientReply::Prompt(Some(prompt)), _) = local
            .command(credential, ClientType::Browser, ClientCommand::Poll)
            .unwrap()
        else {
            panic!("prompt")
        };
        let approval_id = prompt.approval_id;
        assert!(
            local
                .command(
                    credential,
                    ClientType::Desktop,
                    ClientCommand::Begin { approval_id }
                )
                .is_err()
        );
        local
            .command(
                credential,
                ClientType::Browser,
                ClientCommand::Begin { approval_id },
            )
            .unwrap();
        let deadline = local.lock().sessions[&id].lease.unwrap();
        local.lock().sweep(deadline);
        assert_eq!(
            local
                .execute(
                    ActionCall {
                        session_id: None,
                        request_id: None,
                        request: ActionRequest::ClientRequestStatus { receipt }
                    },
                    origin
                )
                .unwrap(),
            ActionValue::ClientStatus(Status::Indeterminate)
        );
        assert!(
            local
                .command(
                    credential,
                    ClientType::Browser,
                    ClientCommand::Finish {
                        approval_id,
                        outcome: Completion::Completed(Output::Done)
                    }
                )
                .is_err()
        );
    }

    #[test]
    fn client_local_refused_result_settles_the_request() {
        let local = ClientLocal::default();
        let id = Uuid::new_v4();
        let owner = local.register_desktop(id).unwrap();
        let call = call(id, ActionRequest::ClipboardReadText {});
        let origin = ActionOrigin::DaemonRpc;
        let ActionValue::ClientReceipt(receipt) = local.execute(call.clone(), origin).unwrap()
        else {
            panic!("receipt")
        };
        let (ClientReply::Prompt(Some(prompt)), _) = local
            .command(owner.owner, ClientType::Desktop, ClientCommand::Poll)
            .unwrap()
        else {
            panic!("prompt")
        };
        let approval_id = prompt.approval_id;
        local
            .command(
                owner.owner,
                ClientType::Desktop,
                ClientCommand::Begin { approval_id },
            )
            .unwrap();
        // An oversized result is refused.
        assert!(
            local
                .command(
                    owner.owner,
                    ClientType::Desktop,
                    ClientCommand::Finish {
                        approval_id,
                        outcome: Completion::Completed(Output::ClipboardText {
                            text: "é".repeat(MAX_TEXT_BYTES / 2 + 1),
                        }),
                    }
                )
                .is_err()
        );
        let status = ActionCall {
            session_id: None,
            request_id: None,
            request: ActionRequest::ClientRequestStatus { receipt },
        };
        assert_eq!(
            local.execute(status.clone(), origin).unwrap(),
            ActionValue::ClientStatus(Status::Indeterminate)
        );
        // The settled request expires like any other result instead of staying Running.
        let deadline = local.lock().requests[&call.request_id.unwrap()].deadline;
        local.lock().sweep(deadline);
        assert_eq!(
            local.execute(status, origin).unwrap(),
            ActionValue::ClientStatus(Status::Expired)
        );
    }
}
