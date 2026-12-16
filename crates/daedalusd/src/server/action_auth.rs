use super::constant_time_eq;
use crate::agent_token::{self, AgentKey};
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::{ProtoError, WorkspaceId};
use std::io;

#[derive(Default)]
pub(super) struct Credentials {
    shared: Option<String>,
    human: Option<String>,
    automation: Option<String>,
    /// Checks the workspace-scoped tokens agent panes receive.
    agent_key: Option<AgentKey>,
}

/// What an RPC connection may do once authenticated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grant {
    pub(super) origin: ActionOrigin,
    /// Set for an agent pane token: only agent and plan actions in this workspace.
    pub(super) workspace: Option<WorkspaceId>,
}

impl Grant {
    #[cfg(unix)]
    pub(super) fn require_file_owner(self) -> Result<(), ProtoError> {
        if self == Self::full(ActionOrigin::HumanAuthenticated) {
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
        self.authenticate_ipc(token)
            .map(Grant::full)
            .or_else(|error| {
                self.agent_key
                    .as_ref()
                    .and_then(|key| key.verify(token))
                    .map(|workspace| Grant {
                        origin: ActionOrigin::AutomationAuthenticated,
                        workspace: Some(workspace),
                    })
                    .ok_or(error)
            })
    }

    pub(super) fn configure_roles(
        &mut self,
        human: Option<String>,
        automation: Option<String>,
    ) -> io::Result<()> {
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

#[cfg(all(test, unix))]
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
