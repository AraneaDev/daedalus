use serde::{Deserialize, Serialize};

// Keep the observed pure-mode session form narrow. It is an opaque,
// case-sensitive identifier, never a project, prefix or latest selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct OpenCodeId([u8; 30]);

impl OpenCodeId {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let bytes: [u8; 30] = text.as_bytes().try_into().ok()?;
        (bytes.starts_with(b"ses_")
            && bytes[4..16]
                .iter()
                .all(|&b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && bytes[16..].iter().all(u8::is_ascii_alphanumeric))
        .then_some(Self(bytes))
    }

    pub(super) fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).expect("validated ASCII session ID")
    }
}

impl TryFrom<String> for OpenCodeId {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or("invalid OpenCode session ID")
    }
}

impl From<OpenCodeId> for String {
    fn from(id: OpenCodeId) -> Self {
        id.as_str().into()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use crate::recovery::{SavedPane, Scope, Session, validated_resume};
    use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
    use std::{collections::HashMap, path::Path};

    const EARLIER: &str = "ses_d81f820afffe6Wn5rAODr7zn44";
    const LATER: &str = "ses_d81f7d0ceffes7WSdb5TAxd90E";

    fn recognize(argv: &[&str]) -> Option<Session> {
        let args = argv.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(crate::agent_detector::session_provider(PaneRole::Agent, Some(&args)).is_none());
        Session::recognize(PaneRole::Agent, Some(&args))
    }

    #[test]
    fn resume_provider_identity_opencode_only_accepts_direct_pure_session() {
        for id in [EARLIER, LATER] {
            let session = recognize(&["opencode", "--pure", "--session", id]).unwrap();
            assert_eq!(session.argv(), ["opencode", "--pure", "--session", id]);
            assert_eq!(session.label(), format!("OpenCode · --pure --session {id}"));
            assert!(validated_resume("opencode", id).is_none());
        }
        for args in [
            vec!["/usr/bin/opencode", "--pure", "--session", EARLIER],
            vec!["./opencode", "--pure", "--session", EARLIER],
            vec!["opencode", "--session", EARLIER],
            vec!["opencode", "--pure", "-s", EARLIER],
            vec!["opencode", "--pure", "--continue"],
            vec!["opencode", "--pure", "--session", EARLIER, "--fork"],
            vec![
                "opencode",
                "--pure",
                "--session",
                EARLIER,
                "--session",
                LATER,
            ],
            vec!["opencode", "--pure", "--session", "latest"],
            vec!["opencode", "--pure", "--session", "ses_d81f820afffe"],
            vec![
                "opencode",
                "--pure",
                "--session",
                "ses_d81f820afffe6Wn5rAODr7zn4;",
            ],
            vec![
                "opencode",
                "--pure",
                "--session",
                "ses_Z81f820afffe6Wn5rAODr7zn44",
            ],
            vec![
                "opencode",
                "--pure",
                "--session",
                "ses_d81f820afffe6Wn5rAODr7zn440",
            ],
        ] {
            assert!(recognize(&args).is_none());
        }
    }

    #[test]
    fn resume_provider_identity_opencode_rechecks_storage_and_saved_id() {
        let overrides = [
            "OPENCODE_DB",
            "OPENCODE_WORKSPACE_ID",
            "OPENCODE_DISABLE_CHANNEL_DB",
            "OPENCODE_CONFIG_DIR",
            "OPENCODE_CONFIG",
        ];
        if overrides.iter().any(|key| std::env::var_os(key).is_some()) {
            // Isolate the fixture without changing other tests' process environment.
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            for key in overrides {
                child.env_remove(key);
            }
            assert!(
                child
                    .arg("resume_provider_identity_opencode_rechecks_storage_and_saved_id")
                    .status()
                    .unwrap()
                    .success()
            );
            return;
        }
        let root = Path::new("/project");
        let ws = WorkspaceId::new();
        let pane = PaneId::new();
        let env = HashMap::from([
            ("HOME".into(), "/home/local".into()),
            ("XDG_DATA_HOME".into(), "/data".into()),
            ("XDG_CONFIG_HOME".into(), "/config".into()),
        ]);
        let session = recognize(&["opencode", "--pure", "--session", EARLIER]).unwrap();
        let scope = Scope::capture(ws, pane, root, root, "opencode", &env).unwrap();
        let mut wire = serde_json::json!({
            "id": pane, "role": PaneRole::Agent, "cwd": root, "name": "agent",
            "bound_session": session, "binding": scope.bind(session).unwrap()
        });
        let saved: SavedPane = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(saved.verified_session(ws, root, &env), Some(session));
        assert_eq!(saved.verified_session(WorkspaceId::new(), root, &env), None);
        for key in [
            "HOME",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "OPENCODE_CONFIG_DIR",
        ] {
            let mut changed = env.clone();
            changed.insert(key.into(), "/different".into());
            assert_eq!(saved.verified_session(ws, root, &changed), None);
        }
        for (key, value) in [
            ("OPENCODE_DB", ":memory:"),
            ("OPENCODE_DB", "/other/store.db"),
            ("OPENCODE_WORKSPACE_ID", "other"),
            ("OPENCODE_DISABLE_CHANNEL_DB", "false"),
        ] {
            let mut changed = env.clone();
            changed.insert(key.into(), value.into());
            assert!(Scope::capture(ws, pane, root, root, "opencode", &changed).is_none());
            assert_eq!(saved.verified_session(ws, root, &changed), None);
        }
        wire["bound_session"]["OpenCode"] = LATER.into();
        let mut changed: SavedPane = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(changed.verified_session(ws, root, &env), None);
        changed.resume = Some(session);
        changed.cwd = "/different".into();
        assert_eq!(changed.verified_session(ws, root, &env), None);
        wire["bound_session"]["OpenCode"] = "ses_invalid".into();
        let invalid: SavedPane = serde_json::from_value(wire).unwrap();
        assert_eq!(invalid.resume, None);
    }
}
