//! Workspace-scoped tokens for agent panes.
//!
//! The daemon strips its own token from the panes it starts, so an agent in a Daedalus
//! terminal could not reach the agent bus over TCP. Each agent pane instead receives a token
//! that names its workspace and carries an HMAC-SHA256 of that workspace, keyed by a value
//! derived from the daemon token. The daemon verifies it without storing anything, so a pane
//! that outlives a daemon restart keeps working, and the token is useless for any other
//! workspace or for anything but agent and plan actions.

use crate::credential_bytes::constant_time_eq;
use daedalus_proto::WorkspaceId;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

const PREFIX: &str = "dagent.";
const KEY_CONTEXT: &[u8] = b"daedalus agent pane token v1\0";
const BLOCK: usize = 64;

/// The length of every agent token: prefix, workspace UUID, separator and hex MAC.
pub(crate) const TOKEN_LEN: usize = PREFIX.len() + 36 + 1 + 64;

/// Signs and checks agent pane tokens. Derived from the daemon token, never equal to it.
#[derive(Clone)]
pub struct AgentKey([u8; 32]);

impl std::fmt::Debug for AgentKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AgentKey(..)")
    }
}

impl AgentKey {
    /// Derives the key from the daemon token; `None` without one, since a daemon that
    /// needs no token has nothing to scope.
    pub fn from_daemon_token(token: Option<&str>) -> Option<Self> {
        let token = token.filter(|token| !token.trim().is_empty())?;
        Some(Self(
            Sha256::new()
                .chain_update(KEY_CONTEXT)
                .chain_update(token.as_bytes())
                .finalize()
                .into(),
        ))
    }

    /// The token an agent pane in `workspace` receives.
    pub fn token(&self, workspace: WorkspaceId) -> String {
        let mut token = String::with_capacity(TOKEN_LEN);
        token.push_str(PREFIX);
        token.push_str(&workspace.0.hyphenated().to_string());
        token.push('.');
        for byte in self.mac(workspace) {
            let _ = write!(token, "{byte:02x}");
        }
        token
    }

    /// The workspace a valid agent token is scoped to.
    pub fn verify(&self, token: &str) -> Option<WorkspaceId> {
        if token.len() != TOKEN_LEN {
            return None;
        }
        let workspace = token
            .strip_prefix(PREFIX)?
            .split_once('.')
            .and_then(|(id, _)| id.parse().ok())
            .map(WorkspaceId)?;
        constant_time_eq(token.as_bytes(), self.token(workspace).as_bytes()).then_some(workspace)
    }

    fn mac(&self, workspace: WorkspaceId) -> [u8; 32] {
        hmac_sha256(&self.0, workspace.0.as_bytes())
    }
}

/// HMAC-SHA256 (RFC 2104) for a key no longer than one block.
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    debug_assert!(key.len() <= BLOCK);
    let mut inner_pad = [0x36u8; BLOCK];
    let mut outer_pad = [0x5cu8; BLOCK];
    for (index, byte) in key.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }
    let inner = Sha256::new()
        .chain_update(inner_pad)
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(outer_pad)
        .chain_update(inner)
        .finalize()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_verifies_only_for_its_own_workspace_and_key() {
        let key = AgentKey::from_daemon_token(Some("daemon secret")).unwrap();
        let workspace = WorkspaceId::new();
        let token = key.token(workspace);
        assert_eq!(token.len(), TOKEN_LEN);
        assert!(!token.contains("daemon secret"));
        assert_eq!(key.verify(&token), Some(workspace));

        let other = key.token(WorkspaceId::new());
        let forged = format!(
            "{}{}",
            &token[..PREFIX.len() + 37],
            &other[PREFIX.len() + 37..]
        );
        assert_eq!(key.verify(&forged), None, "a MAC from another workspace");
        let mut tampered = token.clone().into_bytes();
        let last = tampered.len() - 1;
        tampered[last] = if tampered[last] == b'0' { b'1' } else { b'0' };
        assert_eq!(key.verify(std::str::from_utf8(&tampered).unwrap()), None);

        let rotated = AgentKey::from_daemon_token(Some("rotated secret")).unwrap();
        assert_eq!(
            rotated.verify(&token),
            None,
            "a new daemon token retires old ones"
        );
        for malformed in [
            "",
            "daemon secret",
            "dagent.",
            &token[1..],
            &format!("{token}0"),
        ] {
            assert_eq!(key.verify(malformed), None, "{malformed:?}");
        }
    }

    #[test]
    fn no_daemon_token_means_no_agent_key() {
        assert!(AgentKey::from_daemon_token(None).is_none());
        assert!(AgentKey::from_daemon_token(Some("  ")).is_none());
    }

    #[test]
    fn the_mac_matches_rfc_4231_hmac_sha256() {
        // RFC 4231, test case 2.
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex = mac.iter().fold(String::new(), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        });
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
