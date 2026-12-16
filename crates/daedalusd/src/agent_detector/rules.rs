use super::provider::{Provider, Settings, Source};
use super::signed;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

pub(super) const MAX_BYTES: usize = 64 * 1024;
type Cache = Result<Option<(u64, String)>, String>;
type Layer = Option<(u64, Settings)>;

fn local_path() -> PathBuf {
    daedalus_proto::default_config_file_path().with_file_name("providers.toml")
}

fn local(path: &Path) -> Result<Layer, String> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot open providers.toml ({e})")),
    };
    let mut text = String::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("cannot read providers.toml ({e})"))?;
    let settings = Settings::parse(&text)
        .map_err(|e| format!("providers.toml contains invalid rules ({e})"))?;
    let hash: [u8; 32] = Sha256::digest(text.as_bytes()).into();
    Ok(Some((
        u64::from_be_bytes(hash[..8].try_into().unwrap()),
        settings,
    )))
}

#[derive(PartialEq, Eq)]
struct SignedLayer {
    version: u64,
    digest: [u8; 32],
    settings: Settings,
}

fn cached(cache: Cache) -> Result<Option<SignedLayer>, String> {
    cache?
        .map(|(version, text)| {
            Ok(SignedLayer {
                version,
                digest: Sha256::digest(text.as_bytes()).into(),
                settings: Settings::parse(&text)?,
            })
        })
        .transpose()
}

#[derive(PartialEq, Eq)]
pub(super) struct Rules {
    local: Layer,
    signed: Option<SignedLayer>,
}

impl Rules {
    // At startup a broken layer must not hide valid rules from other sources.
    pub(super) fn startup(path: &Path, cache: Cache) -> Self {
        fn ignore<T>(error: String) -> Option<T> {
            tracing::warn!(%error, "ignoring invalid agent provider settings");
            None
        }
        Self {
            local: local(path).unwrap_or_else(ignore),
            signed: cached(cache).unwrap_or_else(ignore),
        }
    }

    pub(super) fn signed_version(&self) -> Option<u64> {
        self.signed.as_ref().map(|layer| layer.version)
    }

    pub(super) fn updated(&self, path: &Path, cache: Cache) -> Result<Self, String> {
        let next = Self {
            local: local(path)?,
            signed: cached(cache)?,
        };
        if next.signed_version() < self.signed_version() {
            return Err("signed rule version missing or older than active rules".into());
        }
        if next.signed_version() == self.signed_version() && next.signed != self.signed {
            return Err("changed signed rules require a newer version".into());
        }
        Ok(next)
    }

    pub(super) fn resolve(&self, argv: &[String]) -> Option<Provider> {
        self.local
            .as_ref()
            .and_then(|(v, rules)| rules.select(argv, |i| Source::Local(*v, i)))
            .or_else(|| {
                self.signed.as_ref().and_then(|layer| {
                    layer
                        .settings
                        .select(argv, |i| Source::Signed(layer.version, i))
                })
            })
            .or_else(|| Provider::bundled(argv))
    }
}

pub(super) struct Store(RwLock<Arc<Rules>>);

impl Store {
    fn new(rules: Rules) -> Self {
        Self(RwLock::new(Arc::new(rules)))
    }

    pub(super) fn snapshot(&self) -> Arc<Rules> {
        self.0.read().unwrap().clone()
    }

    fn reload(&self, path: &Path, cache: Cache) -> Result<String, String> {
        let next = self.snapshot().updated(path, cache)?;
        Ok(self.publish(next))
    }

    // UPDATE serializes writers from snapshot selection through publication.
    fn publish(&self, next: Rules) -> String {
        let summary = format!(
            "Detection rules reloaded. Local {}. Signed {}. Bundled {}.",
            next.local
                .as_ref()
                .map_or_else(|| "absent".into(), |(v, _)| format!("{v:016x}")),
            next.signed_version()
                .map_or_else(|| "absent".into(), |v| v.to_string()),
            env!("CARGO_PKG_VERSION")
        );
        let mut current = self.0.write().unwrap();
        if **current != next {
            *current = Arc::new(next);
        }
        summary
    }
}

pub(super) static ACTIVE: LazyLock<Arc<Store>> =
    LazyLock::new(|| Arc::new(Store::new(Rules::startup(&local_path(), signed::cached()))));

static UPDATE: Mutex<()> = Mutex::new(());

pub fn reload_rules() -> Result<String, String> {
    let _guard = UPDATE.lock().unwrap();
    ACTIVE.reload(&local_path(), signed::cached())
}

pub fn fetch_rules() -> Result<String, String> {
    let _guard = UPDATE.lock().unwrap();
    let store = LazyLock::force(&ACTIVE);
    let next = signed::fetch(&store.snapshot())?;
    Ok(store.publish(next))
}

#[cfg(test)]
mod tests {
    use super::super::{AgentState, AgentStateDetector, explain_screen};
    use super::*;
    use std::time::Instant;

    #[test]
    fn detector_rule_version_live_and_saved_evidence_is_identical_and_private() {
        let argv = ["unknown-private-exe".into(), "secret-argument".into()];
        let bytes = b"secret-screen\n\x1b[32mAllow?\x1b[0m";
        let mut detector = AgentStateDetector::new();
        detector.configure(&argv);
        for chunk in bytes.chunks(3) {
            detector.observe_output(chunk, Instant::now());
        }
        let evidence = explain_screen(&argv, bytes);
        assert_eq!(detector.explanation(), evidence);
        assert!(evidence.contains("provider=generic source=bundled version="));
        assert!(evidence.contains("region=tail[14..20] state=WaitingForApproval"));
        assert!(evidence.contains("fallback=no matching provider"));
        assert!(
            !evidence.contains("secret")
                && !evidence.contains("private")
                && !evidence.contains("Allow")
        );
        assert!(explain_screen(&argv, b"secret").contains("region=none state=Thinking"));
    }

    #[test]
    fn detector_rule_version_reload_during_override_rechecks_at_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("providers.toml");
        let store = Arc::new(Store::new(Rules::startup(&path, Ok(None))));
        let mut live = AgentStateDetector::new();
        live.bind(&["demo".into()], store.clone());
        let now = Instant::now();
        let ttl = std::time::Duration::from_secs(5);
        live.set_override(AgentState::Idle, now, ttl);
        let mut late = live.clone();
        live.observe_output(b"new?", now);
        std::fs::write(&path, "[[provider]]\ncommand=['demo']\nprompts=['new?']").unwrap();
        store.reload(&path, Ok(None)).unwrap();
        assert_eq!(live.observe_tick(now), None);
        assert_eq!(late.observe_tick(now), None);
        assert_eq!(late.observe_output(b"new?", now), None);
        for detector in [&mut live, &mut late] {
            assert_eq!(detector.state(), AgentState::Idle);
            assert_eq!(
                detector.observe_tick(now + ttl),
                Some(AgentState::WaitingForApproval)
            );
            assert_eq!(detector.observe_tick(now + ttl), None);
        }
    }

    #[test]
    fn detector_rule_version_reload_keeps_ignored_line_past_replay_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("providers.toml");
        let rule = "[[provider]]\ncommand=['demo']\nprompts=['Allow?']\nignore=['example:']";
        std::fs::write(&path, rule).unwrap();
        let store = Arc::new(Store::new(Rules::startup(&path, Ok(None))));
        let mut live = AgentStateDetector::new();
        live.bind(&["demo".into()], store.clone());
        let now = Instant::now();
        live.observe_output(
            format!("example:{}Allow?", "x".repeat(2100)).as_bytes(),
            now,
        );
        std::fs::write(
            &path,
            format!("{rule}\n[[provider]]\ncommand=['other']\nprompts=['ok?']"),
        )
        .unwrap();
        store.reload(&path, Ok(None)).unwrap();
        assert_eq!(live.observe_tick(now), None);
        assert_eq!(live.observe_output(b"Allow?", now), None);
        assert!(live.explanation().contains("region=none"));
        assert_eq!(
            live.observe_output(b"\nAllow?", now),
            Some(AgentState::WaitingForApproval)
        );
    }

    #[test]
    fn detector_rule_version_layer_precedence_refresh_and_offline_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("providers.toml");
        let argv = ["codex".into(), "secret".into()];
        let cache = |v| {
            Ok(Some((
                v,
                "[[provider]]\ncommand=['codex']\nprompts=['new?']".into(),
            )))
        };
        let store = Arc::new(Store::new(Rules::startup(&path, Ok(None))));
        let mut live = AgentStateDetector::new();
        live.bind(&argv, store.clone());
        let now = Instant::now();
        live.observe_output(b"new?", now);
        assert!(live.explanation().contains("source=bundled"));
        store.reload(&path, cache(8)).unwrap();
        let signed = live.explanation();
        let original = store.snapshot();
        store.reload(&path, cache(8)).unwrap();
        assert!(Arc::ptr_eq(&original, &store.snapshot()));
        let changed = "[[provider]]\ncommand=['codex']\nprompts=['different?']";
        assert!(store.reload(&path, Ok(Some((8, changed.into())))).is_err());
        assert!(Arc::ptr_eq(&original, &store.snapshot()));
        assert!(signed.contains("source=signed-cache version=8"));
        assert_eq!(live.observe_tick(now), Some(AgentState::WaitingForApproval));
        assert_eq!(live.observe_tick(now), None);
        std::fs::write(
            &path,
            "[[provider]]\ncommand=['codex','secret']\nprompts=['local?']\nignore=['new?']",
        )
        .unwrap();
        store.reload(&path, cache(8)).unwrap();
        assert_eq!(live.observe_output(b"\n", now), Some(AgentState::Thinking));
        let local = live.explanation();
        assert!(local.contains("source=providers.toml version="));
        assert!(!local.contains("secret"));
        assert!(local.contains("region=none"));
        assert!(store.reload(&path, cache(7)).is_err());
        assert!(
            store
                .reload(&path, Err("invalid signature".into()))
                .is_err()
        );
        assert!(store.reload(&path, Ok(Some((9, "bad".into())))).is_err());
        std::fs::write(&path, "broken").unwrap();
        assert!(store.reload(&path, cache(9)).is_err());
        assert_eq!(live.explanation(), local);
        let mut restart = AgentStateDetector::new();
        restart.bind(&argv, Arc::new(Store::new(Rules::startup(&path, cache(8)))));
        restart.observe_output(b"new?", now);
        assert_eq!(restart.explanation(), signed);
    }
}
