use crate::agent_token::{self, AgentKey};
use crate::credential_bytes::constant_time_eq;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::{ClientMessage, ProtoError, WorkspaceId};
use sha2::{Digest, Sha256};
use std::io;

#[derive(Default)]
pub(super) struct Credentials {
    named: Option<daedalus_proto::NamedServer>,
    shared: Option<String>,
    human: Option<String>,
    automation: Option<String>,
    /// Checks the workspace-scoped tokens agent panes receive.
    agent_key: Option<AgentKey>,
}

/// What an RPC connection may do once authenticated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grant {
    owner_digest: Option<[u8; 32]>,
    pub(super) origin: ActionOrigin,
    /// Set for an agent pane token: only agent and plan actions in this workspace.
    pub(super) workspace: Option<WorkspaceId>,
}

impl Grant {
    pub(super) fn is_machine_owner(self) -> bool {
        self.origin == ActionOrigin::HumanAuthenticated && self.workspace.is_none()
    }

    pub(super) fn require_file_owner(self) -> Result<(), ProtoError> {
        if self.is_machine_owner() {
            Ok(())
        } else {
            Err(ProtoError::Unauthorized(
                "Machine files require an authenticated owner.".into(),
            ))
        }
    }

    pub(super) fn full(origin: ActionOrigin) -> Self {
        Self {
            origin,
            workspace: None,
            owner_digest: None,
        }
    }
}

impl Credentials {
    pub(super) fn shared(shared: Option<String>) -> Self {
        Self {
            agent_key: AgentKey::from_daemon_token(shared.as_deref()),
            shared,
            ..Self::default()
        }
    }

    /// Authenticates an RPC token, including an agent pane's workspace-scoped one. Agents
    /// act as automation, so they can propose plans but not create or approve them.
    pub(super) fn grant_ipc(&self, token: &str) -> Result<Grant, ProtoError> {
        if self.named.is_some() && token.starts_with("downer.") {
            let grant = Grant {
                owner_digest: Some(Sha256::digest(token.as_bytes()).into()),
                ..Grant::full(ActionOrigin::HumanAuthenticated)
            };
            self.revalidate(grant)?;
            return Ok(grant);
        }
        self.authenticate_ipc(token)
            .map(Grant::full)
            .or_else(|error| {
                self.agent_key
                    .as_ref()
                    .and_then(|key| key.verify(token))
                    .map(|workspace| Grant {
                        origin: ActionOrigin::AutomationAuthenticated,
                        workspace: Some(workspace),
                        owner_digest: None,
                    })
                    .ok_or(error)
            })
    }

    /// Never reuse a daemon role credential as a personal inbox credential.
    pub(super) fn check_inbox(
        &self,
        grant: Grant,
        key: &daedalus_proto::rpc::InboxCredential,
    ) -> Result<(), ProtoError> {
        self.revalidate(grant)?;
        if grant.workspace.is_some()
            || grant.origin == ActionOrigin::AutomationAuthenticated
            || self.authenticate(key.0.as_bytes()).is_some()
        {
            return Err(ProtoError::Unauthorized(
                "A separate personal inbox credential is required.".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn configure_named(
        &mut self,
        server: daedalus_proto::NamedServer,
    ) -> io::Result<()> {
        if self.shared.as_deref() != Some(server.token()?.as_str())
            || self.human.is_some()
            || self.automation.is_some()
        {
            return Err(io::Error::other("invalid named daemon credentials"));
        }
        self.named = Some(server);
        Ok(())
    }

    pub(super) fn revalidate(&self, grant: Grant) -> Result<(), ProtoError> {
        if let Some(server) = &self.named
            && grant.origin == ActionOrigin::HumanAuthenticated
        {
            let current = server.owner_token().ok();
            if !grant
                .owner_digest
                .zip(current)
                .is_some_and(|(digest, token)| {
                    constant_time_eq(&digest, &Sha256::digest(token.as_bytes()))
                })
            {
                return Err(ProtoError::Unauthorized(
                    "invalid named owner credential".into(),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn job_owner(
        &self,
        grant: Grant,
        native: bool,
    ) -> Result<crate::registry::jobs::JobOwner, ProtoError> {
        use crate::registry::jobs::JobOwner;
        self.revalidate(grant)?;
        if grant.workspace.is_none() {
            if let Some(digest) = grant.owner_digest {
                return Ok(JobOwner::Token(digest));
            }
            // These are the same unscoped credentials that can spawn a terminal.
            let credential = match grant.origin {
                ActionOrigin::DaemonRpc if self.shared.is_none() && native => {
                    return Ok(JobOwner::Local);
                }
                ActionOrigin::DaemonRpc => self.shared.as_ref(),
                ActionOrigin::HumanAuthenticated => self.human.as_ref(),
                ActionOrigin::AutomationAuthenticated => self.automation.as_ref(),
                _ => None,
            };
            if let Some(token) = credential
                && self.named.as_ref().is_none_or(|server| {
                    server
                        .token()
                        .is_ok_and(|current| constant_time_eq(current.as_bytes(), token.as_bytes()))
                })
            {
                return Ok(JobOwner::Token(Sha256::digest(token.as_bytes()).into()));
            }
        }
        Err(ProtoError::Unauthorized(
            "Jobs require a trusted terminal connection.".into(),
        ))
    }

    pub(super) fn configure_roles(
        &mut self,
        human: Option<String>,
        automation: Option<String>,
    ) -> io::Result<()> {
        if self.named.is_some() {
            return Err(io::Error::other(
                "named servers manage their own credentials",
            ));
        }
        let values = [
            self.shared.as_deref(),
            human.as_deref(),
            automation.as_deref(),
        ];
        if [human.as_deref(), automation.as_deref()]
            .into_iter()
            .flatten()
            .any(|token| token.trim().is_empty())
            || [(0, 1), (0, 2), (1, 2)].into_iter().any(|(left, right)| {
                values[left]
                    .zip(values[right])
                    .is_some_and(|(a, b)| constant_time_eq(a.as_bytes(), b.as_bytes()))
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Action credentials must be nonblank and distinct from each other and the shared token.",
            ));
        }
        self.human = human;
        self.automation = automation;
        Ok(())
    }

    pub(super) fn default_ipc_origin(&self) -> Option<ActionOrigin> {
        self.shared.is_none().then_some(ActionOrigin::DaemonRpc)
    }

    pub(super) fn authenticate_ipc(&self, token: &str) -> Result<ActionOrigin, ProtoError> {
        if self.shared.is_none() && self.human.is_none() && self.automation.is_none() {
            return Ok(ActionOrigin::DaemonRpc);
        }
        self.authenticate(token.as_bytes())
            .ok_or_else(|| ProtoError::Unauthorized("invalid authentication token".into()))
    }

    pub(super) fn longest_ipc_token_len(&self) -> usize {
        [&self.shared, &self.human, &self.automation]
            .into_iter()
            .filter_map(|token| token.as_ref().map(String::len))
            .chain(self.named.as_ref().map(|_| "downer.".len() + 36))
            .chain(self.agent_key.as_ref().map(|_| agent_token::TOKEN_LEN))
            .max()
            .unwrap_or(0)
    }

    pub(super) fn authenticate(&self, token: &[u8]) -> Option<ActionOrigin> {
        let matches = |candidate: Option<&String>| {
            candidate.is_some_and(|candidate| constant_time_eq(token, candidate.as_bytes()))
        };
        let human = matches(self.human.as_ref());
        let automation = matches(self.automation.as_ref());
        let shared = matches(self.shared.as_ref());
        if human {
            Some(ActionOrigin::HumanAuthenticated)
        } else if automation {
            Some(ActionOrigin::AutomationAuthenticated)
        } else if shared {
            Some(ActionOrigin::DaemonRpc)
        } else {
            None
        }
    }
}

/// Whether an agent pane's token, scoped to `workspace`, may send `payload`. It reaches the
/// agent bus and goal plans of its own workspace, and nothing that sets policy or decides
/// on a task: approving, rejecting and the approval mode stay with the person.
pub(super) fn agent_scope_allows(payload: &ClientMessage, workspace: WorkspaceId) -> bool {
    use daedalus_proto::actions_v2::ActionRequest as Action;
    use daedalus_proto::agent_bus::Request as Bus;
    match payload {
        ClientMessage::Ping => true,
        ClientMessage::AgentBus {
            workspace_id,
            request,
        } => {
            *workspace_id == workspace
                && !matches!(
                    request,
                    Bus::Approve { .. } | Bus::Reject { .. } | Bus::SetApprovalMode { .. }
                )
                && !sends_as_person(payload)
        }
        ClientMessage::ExecuteActionV2(call) => match &call.request {
            // An agent speaks under its own name, never as the person.
            Action::AgentSend { .. } if sends_as_person(payload) => false,
            Action::AgentJoin { workspace_id, .. }
            | Action::AgentLeave { workspace_id, .. }
            | Action::AgentSelectOrchestrator { workspace_id, .. }
            | Action::AgentList { workspace_id }
            | Action::AgentBoard { workspace_id }
            | Action::AutomationStatus { workspace_id }
            | Action::AgentPlanGet { workspace_id }
            | Action::AgentPlanApply { workspace_id, .. }
            | Action::AgentDispatch { workspace_id, .. }
            | Action::AgentDispatchChecked { workspace_id, .. }
            | Action::AgentClaim { workspace_id, .. }
            | Action::AgentFinish { workspace_id, .. }
            | Action::AgentCancel { workspace_id, .. }
            | Action::AgentSend { workspace_id, .. }
            | Action::AgentSetNudges { workspace_id, .. }
            | Action::AgentRequest { workspace_id, .. }
            | Action::AgentReadInbox { workspace_id, .. }
            | Action::AgentPeekInbox { workspace_id, .. }
            | Action::AgentInbox { workspace_id, .. }
            | Action::AgentTimeline { workspace_id, .. } => *workspace_id == workspace,
            _ => false,
        },
        _ => false,
    }
}

/// Whether `payload` sends a message as the person, on the agent bus or as `agent.send`.
pub(super) fn sends_as_person(payload: &ClientMessage) -> bool {
    use daedalus_proto::actions_v2::ActionRequest as Action;
    use daedalus_proto::agent_bus::{PERSON, Request as Bus};
    match payload {
        ClientMessage::AgentBus {
            request: Bus::Send { from, .. },
            ..
        } => from == PERSON,
        ClientMessage::ExecuteActionV2(call) => {
            matches!(&call.request, Action::AgentSend { from, .. } if from == PERSON)
        }
        _ => false,
    }
}

#[cfg(test)]
#[test]
fn distinct_credentials_resolve_roles_without_promoting_shared_tokens() {
    let mut credentials = Credentials::shared(Some("shared key".into()));
    assert!(
        credentials
            .configure_roles(Some("shared key".into()), None)
            .is_err()
    );
    assert!(
        credentials
            .configure_roles(Some("same".into()), Some("same".into()))
            .is_err()
    );
    credentials
        .configure_roles(Some("reader".into()), Some("runner".into()))
        .unwrap();
    assert_eq!(
        credentials.authenticate(b"reader"),
        Some(ActionOrigin::HumanAuthenticated)
    );
    assert_eq!(
        credentials.authenticate(b"runner"),
        Some(ActionOrigin::AutomationAuthenticated)
    );
    assert_eq!(
        credentials.authenticate(b"shared key"),
        Some(ActionOrigin::DaemonRpc)
    );
    assert_eq!(credentials.authenticate(b"missing"), None);
}

#[cfg(test)]
#[test]
fn ipc_origin_and_explicit_authentication_follow_the_credential_configuration() {
    let mut credentials = Credentials::default();
    assert_eq!(
        credentials.default_ipc_origin(),
        Some(ActionOrigin::DaemonRpc)
    );
    assert_eq!(
        credentials.authenticate_ipc("legacy").unwrap(),
        ActionOrigin::DaemonRpc
    );

    credentials
        .configure_roles(Some("reader".into()), None)
        .unwrap();
    assert_eq!(
        credentials.default_ipc_origin(),
        Some(ActionOrigin::DaemonRpc)
    );
    assert_eq!(
        credentials.authenticate_ipc("reader").unwrap(),
        ActionOrigin::HumanAuthenticated
    );
    assert!(matches!(
        credentials.authenticate_ipc("unknown"),
        Err(ProtoError::Unauthorized(_))
    ));

    credentials
        .configure_roles(None, Some("runner".into()))
        .unwrap();
    assert_eq!(
        credentials.authenticate_ipc("runner").unwrap(),
        ActionOrigin::AutomationAuthenticated
    );
    assert!(matches!(
        credentials.authenticate_ipc("unknown"),
        Err(ProtoError::Unauthorized(_))
    ));

    let credentials = Credentials::shared(Some("shared key".into()));
    assert_eq!(credentials.default_ipc_origin(), None);
    assert_eq!(
        credentials.authenticate_ipc("shared key").unwrap(),
        ActionOrigin::DaemonRpc
    );
}

#[cfg(test)]
#[test]
fn only_authenticated_humans_can_transfer_machine_files() {
    let mut credentials = Credentials::shared(Some("shared".into()));
    credentials
        .configure_roles(Some("owner".into()), Some("automation".into()))
        .unwrap();
    assert!(
        credentials
            .grant_ipc("owner")
            .unwrap()
            .require_file_owner()
            .is_ok()
    );
    for token in ["shared", "automation"] {
        assert!(
            credentials
                .grant_ipc(token)
                .unwrap()
                .require_file_owner()
                .is_err()
        );
    }
    assert!(
        Credentials::default()
            .grant_ipc("owner")
            .unwrap()
            .require_file_owner()
            .is_err()
    );
}

#[cfg(test)]
#[test]
fn owner_file_platform_named_rotation() {
    use daedalus_proto::NamedServer;
    use std::{fs, process::Command};

    // Put the runtime override in a child so other tests cannot observe it.
    if std::env::var_os("DAEDALUS_TEST_NAMED_OWNER").is_none() {
        #[cfg(unix)]
        let temp = {
            use std::os::unix::fs::MetadataExt;
            let uid = std::env::temp_dir().metadata().unwrap().uid();
            if uid == 0 || uid == nix::unistd::geteuid().as_raw() {
                tempfile::tempdir().unwrap()
            } else {
                tempfile::tempdir_in(".").unwrap()
            }
        };
        #[cfg(not(unix))]
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "server::action_auth::owner_file_platform_named_rotation",
            ])
            .env("XDG_RUNTIME_DIR", &root)
            .env("DAEDALUS_TEST_NAMED_OWNER", &root)
            .output()
            .unwrap();
        assert!(
            output.status.success() && root.join("done").exists(),
            "{output:?}"
        );
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("DAEDALUS_TEST_NAMED_OWNER").unwrap());
    assert_eq!(daedalus_proto::default_runtime_dir(), root.join("daedalus"));
    let blue = NamedServer::new("blue").unwrap();
    let red = NamedServer::new("red").unwrap();
    for dir in [root.join("daedalus"), blue.runtime_dir(), red.runtime_dir()] {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir).unwrap();
    }
    for server in [&blue, &red] {
        fs::write(server.token_path(), uuid::Uuid::new_v4().to_string()).unwrap();
    }
    let shared = blue.token().unwrap();
    let mut credentials = Credentials::shared(Some(shared.clone()));
    credentials.configure_named(blue.clone()).unwrap();
    assert!(blue.provision_owner(true).is_err());
    blue.provision_owner(false).unwrap();
    assert!(blue.provision_owner(false).is_err());
    let first = blue.owner_token().unwrap();
    assert!(credentials.authenticate(first.as_bytes()).is_none());
    assert!(
        credentials
            .grant_ipc(&shared)
            .unwrap()
            .require_file_owner()
            .is_err()
    );
    let grant = credentials.grant_ipc(&first).unwrap();
    grant.require_file_owner().unwrap();
    credentials.revalidate(grant).unwrap();
    let path = blue.runtime_dir().join("owner.token");
    let other = red.runtime_dir().join("owner.token");
    fs::copy(&path, &other).unwrap();
    assert!(red.owner_token().is_err());
    fs::remove_file(other).unwrap();
    red.provision_owner(false).unwrap();
    assert!(credentials.grant_ipc(&red.owner_token().unwrap()).is_err());
    #[cfg(unix)]
    super::connection::tests::check_queued_owner(&blue);
    blue.provision_owner(true).unwrap();
    assert!(credentials.revalidate(grant).is_err());
    assert!(credentials.grant_ipc(&first).is_err());
    let next = credentials.grant_ipc(&blue.owner_token().unwrap()).unwrap();
    let credentials = std::sync::Arc::new(credentials);
    super::connection::check_owner_stream(credentials.clone(), grant, 0);
    super::connection::check_owner_stream(credentials.clone(), next, 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(credentials.revalidate(next).is_err());
    }
    fs::remove_file(path).unwrap();
    assert!(credentials.revalidate(next).is_err());
    fs::write(root.join("done"), b"").unwrap();
}
