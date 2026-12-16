//! Local account and profile continuity. A provider can still refuse a session
//! after a sign-in change inside that profile. Never inspect credentials.
use super::{SavedPane, Session};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_AGE_SECONDS: u64 = 30 * 24 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scope([u8; 32]);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Binding {
    issued: u64,
    digest: [u8; 32],
}

fn now() -> Option<u64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
}

// An absent optional profile uses the provider default. Ambiguous overrides
// or a non-Unicode inherited path must disable resume instead.
fn profile_value(
    env: &HashMap<String, String>,
    key: &str,
    windows: bool,
) -> Result<Option<String>, ()> {
    let value = if windows {
        let mut matches = env
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(key));
        let first = matches.next().map(|(_, value)| value);
        if matches.next().is_some() {
            return Err(());
        }
        first
    } else {
        env.get(key)
    };
    if let Some(value) = value {
        return Ok(Some(value.clone()));
    }
    std::env::var_os(key)
        .map(|value| value.into_string().map_err(|_| ()))
        .transpose()
}

fn opencode_storage_overridden(
    env: &HashMap<String, String>,
    inherited: impl Fn(&str) -> bool,
) -> bool {
    [
        "OPENCODE_DB",
        "OPENCODE_WORKSPACE_ID",
        "OPENCODE_DISABLE_CHANNEL_DB",
    ]
    .iter()
    .any(|&key| env.contains_key(key) || inherited(key))
}

impl Scope {
    pub(crate) fn capture(
        workspace: WorkspaceId,
        pane: PaneId,
        root: &Path,
        cwd: &Path,
        provider: &str,
        env: &HashMap<String, String>,
    ) -> Option<Self> {
        #[cfg(unix)]
        let (account, host) = (
            nix::unistd::geteuid().to_string(),
            nix::unistd::gethostname().ok()?.into_string().ok()?,
        );
        #[cfg(windows)]
        let (account, host) = (
            format!(
                "{}\\{}",
                std::env::var("USERDOMAIN").ok()?,
                std::env::var("USERNAME").ok()?
            ),
            std::env::var("COMPUTERNAME").ok()?,
        );
        if host.is_empty() || account.is_empty() {
            return None;
        }
        let profile = |key: &str| profile_value(env, key, cfg!(windows)).ok();
        let home = profile(if cfg!(windows) { "USERPROFILE" } else { "HOME" })??;
        if home.is_empty() {
            return None;
        }
        let config = match provider {
            "codex" => profile("CODEX_HOME")?,
            "claude" => profile("CLAUDE_CONFIG_DIR")?,
            "agy" => profile("XDG_CONFIG_HOME")?,
            "opencode" if cfg!(target_os = "linux") => {
                if opencode_storage_overridden(env, |key| std::env::var_os(key).is_some()) {
                    return None;
                }
                Some(
                    serde_json::to_string(&(
                        profile("XDG_DATA_HOME")?,
                        profile("XDG_CONFIG_HOME")?,
                        profile("OPENCODE_CONFIG_DIR")?,
                        profile("OPENCODE_CONFIG")?,
                    ))
                    .ok()?,
                )
            }
            _ => return None,
        };
        let local = (account, host, home, config);
        Self::from_local(workspace, pane, root, cwd, provider, &local)
    }

    fn from_local(
        workspace: WorkspaceId,
        pane: PaneId,
        root: &Path,
        cwd: &Path,
        provider: &str,
        local: &(String, String, String, Option<String>),
    ) -> Option<Self> {
        let bytes = serde_json::to_vec(&(workspace, pane, root, cwd, provider, local)).ok()?;
        Some(Self(Sha256::digest(bytes).into()))
    }

    pub(crate) fn bind(self, session: Session) -> Option<Binding> {
        Some(self.at(session, now()?))
    }

    fn at(self, session: Session, issued: u64) -> Binding {
        let mut hash = Sha256::new();
        hash.update(self.0);
        hash.update(issued.to_be_bytes());
        hash.update(session.provider());
        match session {
            Session::Codex(id) | Session::Claude(id) | Session::Agy(id) => {
                hash.update(id.as_bytes())
            }
            Session::OpenCode(id) => hash.update(id.as_str().as_bytes()),
        }
        Binding {
            issued,
            digest: hash.finalize().into(),
        }
    }

    fn accepts(self, session: Session, binding: &Binding, time: u64) -> bool {
        time.checked_sub(binding.issued)
            .is_some_and(|age| age < MAX_AGE_SECONDS)
            && self.at(session, binding.issued) == *binding
    }
}

impl SavedPane {
    pub(crate) fn verified_session(
        &self,
        workspace: WorkspaceId,
        root: &Path,
        env: &HashMap<String, String>,
    ) -> Option<Session> {
        if self.role != PaneRole::Agent {
            return None;
        }
        let session = self.resume?;
        let scope = Scope::capture(workspace, self.id, root, &self.cwd, session.provider(), env)?;
        scope
            .accepts(session, self.binding.as_ref()?, now()?)
            .then_some(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery::validated_resume;
    use uuid::Uuid;

    #[test]
    fn resume_provider_identity_opencode_rejects_inherited_database_and_workspace_selectors() {
        let env = HashMap::new();
        assert!(!opencode_storage_overridden(&env, |_| false));
        for key in [
            "OPENCODE_DB",
            "OPENCODE_WORKSPACE_ID",
            "OPENCODE_DISABLE_CHANNEL_DB",
        ] {
            assert!(opencode_storage_overridden(&env, |candidate| candidate == key));
        }
    }

    #[test]
    fn resume_provider_identity_windows_profile_overrides_are_case_insensitive() {
        for key in [
            "USERPROFILE",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "XDG_CONFIG_HOME",
        ] {
            let mut env = HashMap::from([(key.to_ascii_lowercase(), "override".into())]);
            assert_eq!(profile_value(&env, key, true), Ok(Some("override".into())));
            env.insert(key.into(), "second".into());
            assert!(profile_value(&env, key, true).is_err());
            assert_eq!(profile_value(&env, key, false), Ok(Some("second".into())));
        }
    }

    #[test]
    fn resume_provider_identity_checks_account_host_workspace_and_expiry() {
        let ws = WorkspaceId::new();
        let pane = PaneId::new();
        let root = Path::new("/project");
        let cwd = root.join("nested");
        let id = Uuid::new_v4().to_string();
        for (provider, verb) in [
            ("codex", "resume"),
            ("claude", "--resume"),
            ("agy", "--conversation"),
        ] {
            let session = validated_resume(provider, &id).unwrap();
            assert_eq!(session.argv(), [provider, verb, id.as_str()]);
            let local = (
                "user".into(),
                "host".into(),
                "/home/user".into(),
                Some("profile".into()),
            );
            let capture = |workspace, pane, cwd: &Path, location| {
                Scope::from_local(workspace, pane, root, cwd, provider, location).unwrap()
            };
            let scope = capture(ws, pane, &cwd, &local);
            let binding = scope.at(session, 100);
            assert!(scope.accepts(session, &binding, 99 + MAX_AGE_SECONDS));
            assert!(!scope.accepts(session, &binding, 100 + MAX_AGE_SECONDS));
            assert!(!scope.accepts(session, &binding, 99));
            let other = validated_resume(provider, &Uuid::new_v4().to_string()).unwrap();
            assert!(!scope.accepts(other, &binding, 101));
            let mut account = local.clone();
            account.0 = "other".into();
            let mut host = local.clone();
            host.1 = "other".into();
            let mut profile = local.clone();
            profile.3 = None;
            for changed in [
                capture(WorkspaceId::new(), pane, &cwd, &local),
                capture(ws, PaneId::new(), &cwd, &local),
                capture(ws, pane, root, &local),
                capture(ws, pane, &cwd, &account),
                capture(ws, pane, &cwd, &host),
                capture(ws, pane, &cwd, &profile),
            ] {
                assert!(!changed.accepts(session, &binding, 101));
            }
        }
        assert!(validated_resume("unknown", &id).is_none());
    }

    #[test]
    fn resume_provider_identity_rejects_unbound_or_substituted_saved_sessions() {
        let ws = WorkspaceId::new();
        let root = Path::new("/project");
        let session = Session::Codex(Uuid::new_v4());
        let mut saved: SavedPane = serde_json::from_value(serde_json::json!({
            "id": PaneId::new(), "role": PaneRole::Agent, "cwd": root,
            "name": "agent", "resume": session
        }))
        .unwrap();
        let env = HashMap::from([("CODEX_HOME".into(), "/profiles/initial".into())]);
        assert!(saved.resume.is_none());
        saved.resume = Some(session);
        assert_eq!(saved.verified_session(ws, root, &env), None);
        let scope = Scope::capture(ws, saved.id, root, root, session.provider(), &env).unwrap();
        saved.binding = scope.bind(session);
        let wire = serde_json::to_value(&saved).unwrap();
        assert!(wire.get("resume").is_none());
        assert!(!wire.to_string().contains("/profiles/initial"));
        let mut saved: SavedPane = serde_json::from_value(wire).unwrap();
        assert_eq!(saved.verified_session(ws, root, &env), Some(session));
        let changed = HashMap::from([("CODEX_HOME".into(), "/other/profile".into())]);
        assert_eq!(saved.verified_session(ws, root, &changed), None);
        saved.resume = Some(Session::Claude(Uuid::new_v4()));
        assert_eq!(saved.verified_session(ws, root, &env), None);
    }
}
