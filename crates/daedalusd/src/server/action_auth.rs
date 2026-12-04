use super::constant_time_eq;
use daedalus_proto::ProtoError;
use daedalus_proto::actions::ActionOrigin;
use std::io;

#[derive(Default)]
pub(super) struct Credentials {
    shared: Option<String>,
    human: Option<String>,
    automation: Option<String>,
}

impl Credentials {
    pub(super) fn shared(shared: Option<String>) -> Self {
        Self {
            shared,
            ..Self::default()
        }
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
