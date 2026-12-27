//! Local account and profile continuity. A provider can still refuse a session
//! after a sign-in change inside that profile. Never inspect credentials.
use super::{SavedPane, Session};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_AGE_SECONDS: u64 = 30 * 24 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    evidence: [u8; 32],
    pane: PaneId,
}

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

// Keep only a digest of local evidence. Never open credentials or inspect
// profile contents. Rotation is a reason to require manual selection, even
// if it was a token refresh. A keychain-only switch cannot be observed here.
#[derive(Serialize)]
struct FileStamp {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    modified: SystemTime,
    size: u64,
}

impl FileStamp {
    fn new(metadata: std::fs::Metadata) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        metadata.is_file().then_some(())?;
        Some(Self {
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
            modified: metadata.modified().ok()?,
            size: metadata.len(),
        })
    }
}

fn account_stamp(path: &Path) -> Option<Option<FileStamp>> {
    if !path.is_absolute() {
        return None;
    }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => FileStamp::new(metadata).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
    }
}

// Resume launches a bare program. Only grant a reporter or bind a direct
// session if that lookup selects the same executable as the original argv.
#[cfg(unix)]
fn executable(
    program: &str,
    provider: &str,
    cwd: &Path,
    env: &HashMap<String, String>,
) -> Option<(PathBuf, FileStamp)> {
    use std::path::Component;
    let original = Path::new(program);
    // portable-pty searches PATH for tools/name, whereas systemd launches
    // it relative to cwd. Only explicit ./ and ../ paths agree on both.
    if program.ends_with(".exe")
        || (program != provider
            && original.is_relative()
            && !matches!(
                original.components().next(),
                Some(Component::CurDir | Component::ParentDir)
            ))
    {
        return None;
    }
    let path = profile_value(env, "PATH", false).ok()??;
    let selected = std::env::split_paths(&path)
        .map(|dir| cwd.join(dir).join(provider))
        .find(|candidate| {
            !candidate.is_dir()
                && nix::unistd::access(candidate, nix::unistd::AccessFlags::X_OK).is_ok()
        })?
        .canonicalize()
        .ok()?;
    if program != provider && cwd.join(original).canonicalize().ok()? != selected {
        return None;
    }
    let stamp = FileStamp::new(selected.metadata().ok()?)?;
    Some((selected, stamp))
}

#[cfg(windows)]
fn executable(
    program: &str,
    provider: &str,
    _cwd: &Path,
    env: &HashMap<String, String>,
) -> Option<(PathBuf, FileStamp)> {
    // The launcher merges machine and user registry values into PATH.
    let mut command = portable_pty::CommandBuilder::new(program);
    for key in ["PATH", "PATHEXT"] {
        let mut overrides = env.iter().filter(|(k, _)| k.eq_ignore_ascii_case(key));
        if let Some((_, value)) = overrides.next() {
            if overrides.next().is_some() {
                return None;
            }
            command.env(key, value);
        }
    }
    let path = std::env::split_paths(command.get_env("PATH")?).collect::<Vec<_>>();
    let extensions = std::env::split_paths(
        command
            .get_env("PATHEXT")
            .unwrap_or_else(|| std::ffi::OsStr::new(".EXE")),
    )
    .collect::<Vec<_>>();
    let selected = windows_program(provider, &path, &extensions)?;
    if program != provider && windows_program(program, &path, &extensions)? != selected {
        return None;
    }
    let stamp = FileStamp::new(selected.metadata().ok()?)?;
    Some((selected, stamp))
}

// Match portable-pty's exact-name then PATHEXT order in each directory.
// Stop at the first match, even if it is an unsupported script or directory.
#[cfg(any(windows, test))]
fn windows_program(program: &str, path: &[PathBuf], extensions: &[PathBuf]) -> Option<PathBuf> {
    let name = Path::new(program);
    if name.is_relative() && name.file_name()? != name.as_os_str() {
        return None;
    }
    for dir in path {
        if !dir.is_absolute() {
            return None;
        }
        let candidate = dir.join(name);
        if candidate.exists() {
            if !candidate.extension()?.to_str()?.eq_ignore_ascii_case("exe") {
                return None;
            }
            return candidate.canonicalize().ok();
        }
        for ext in extensions {
            let suffix = ext.to_str()?.strip_prefix('.')?;
            if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return None;
            }
            let file = candidate.with_extension(suffix);
            if file.exists() {
                return suffix
                    .eq_ignore_ascii_case("exe")
                    .then(|| file.canonicalize().ok())?;
            }
        }
    }
    None
}

impl Scope {
    pub(crate) fn capture(
        workspace: WorkspaceId,
        pane: PaneId,
        root: &Path,
        cwd: &Path,
        program: &str,
        env: &HashMap<String, String>,
    ) -> Option<Self> {
        let provider = super::session_program(program, &[])?;
        let binary = executable(program, provider, cwd, env)?;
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
            #[cfg(target_os = "linux")]
            "pi" if profile("PI_CODING_AGENT_DIR")?.is_none() => None,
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
        let profile_dir = |default: &str| {
            config
                .as_ref()
                .map(PathBuf::from)
                .unwrap_or_else(|| Path::new(&home).join(default))
        };
        let credentials = match provider {
            #[cfg(target_os = "linux")]
            "pi" => account_stamp(&profile_dir(".pi/agent").join("auth.json"))?,
            "codex" => account_stamp(&profile_dir(".codex").join("auth.json"))?,
            "claude" => account_stamp(&profile_dir(".claude").join(".credentials.json"))?,
            "opencode" => {
                let data = profile("XDG_DATA_HOME")?
                    .map(PathBuf::from)
                    .unwrap_or_else(|| Path::new(&home).join(".local/share"));
                account_stamp(&data.join("opencode/auth.json"))?
            }
            _ => None,
        };
        let local = (account, host, home, config);
        let scope = Self::from_local(workspace, pane, root, cwd, provider, &local)?;
        // A replaced directory can have the same spelling. Its contents and
        // timestamps may legitimately change throughout the session.
        #[cfg(unix)]
        let directory = |path: &Path| {
            use std::os::unix::fs::MetadataExt;
            let metadata = path.metadata().ok()?;
            metadata
                .is_dir()
                .then_some((metadata.dev(), metadata.ino()))
        };
        #[cfg(windows)]
        let directory = |path: &Path| path.canonicalize().ok();
        let evidence = serde_json::to_vec(&(
            scope.evidence,
            binary,
            credentials,
            directory(root)?,
            directory(cwd)?,
        ))
        .ok()?;
        Some(Self {
            evidence: Sha256::digest(evidence).into(),
            pane,
        })
    }

    pub(crate) fn with_session(
        self,
        session: Session,
        env: &HashMap<String, String>,
        cwd: &Path,
    ) -> Option<Self> {
        #[cfg(target_os = "linux")]
        if let Session::Pi(id) = session {
            let home = profile_value(env, "HOME", false).ok()??;
            let (device, inode) = super::pi::record(Path::new(&home), cwd, id)?;
            let mut hash = Sha256::new();
            hash.update(self.evidence);
            hash.update(device.to_be_bytes());
            hash.update(inode.to_be_bytes());
            return Some(Self {
                evidence: hash.finalize().into(),
                ..self
            });
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (session, env, cwd);
        Some(self)
    }

    fn from_local(
        workspace: WorkspaceId,
        pane: PaneId,
        root: &Path,
        cwd: &Path,
        provider: &str,
        local: &(String, String, String, Option<String>),
    ) -> Option<Self> {
        let bytes = serde_json::to_vec(&(workspace, root, cwd, provider, local)).ok()?;
        Some(Self {
            evidence: Sha256::digest(bytes).into(),
            pane,
        })
    }

    pub(crate) fn bind(self, session: Session) -> Option<Binding> {
        Some(self.at(session, now()?))
    }

    fn at(self, session: Session, issued: u64) -> Binding {
        let mut hash = Sha256::new();
        hash.update(self.evidence);
        hash.update(self.pane.0.as_bytes());
        hash.update(issued.to_be_bytes());
        hash.update(session.provider());
        match session {
            Session::Codex(id) | Session::Claude(id) | Session::Agy(id) => {
                hash.update(id.as_bytes())
            }
            #[cfg(target_os = "linux")]
            Session::Pi(id) => hash.update(id.as_bytes()),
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
        self.verified_scope(workspace, root, env)
            .map(|(session, _)| session)
    }

    fn verified_scope(
        &self,
        workspace: WorkspaceId,
        root: &Path,
        env: &HashMap<String, String>,
    ) -> Option<(Session, Scope)> {
        if self.role != PaneRole::Agent {
            return None;
        }
        let session = self.resume?;
        let scope = Scope::capture(workspace, self.id, root, &self.cwd, session.provider(), env)?
            .with_session(session, env, &self.cwd)?;
        scope
            .accepts(session, self.binding.as_ref()?, now()?)
            .then_some((session, scope))
    }

    // Only the pane identifier changes. Never re-read the profile or session
    // record to issue a binding for evidence that was not just verified.
    pub(crate) fn replacement_session(
        &self,
        workspace: WorkspaceId,
        root: &Path,
        env: &HashMap<String, String>,
        pane: PaneId,
    ) -> Option<(Session, Binding)> {
        let (session, scope) = self.verified_scope(workspace, root, env)?;
        let binding = Scope { pane, ..scope }.bind(session)?;
        Some((session, binding))
    }
}

#[cfg(test)]
pub(super) fn provider_fixture(provider: &str) -> (tempfile::TempDir, HashMap<String, String>) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir
        .path()
        .join(format!("{provider}{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&file, "fixture").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = dir.path().display().to_string();
    (dir, HashMap::from([("PATH".into(), path)]))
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
            let valid = |age: u64| scope.accepts(session, &binding, 100 + age);
            assert!(valid(2_591_999));
            assert!(!valid(2_592_000));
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
    fn resume_provider_identity_windows_path_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let earlier = dir.path().join("earlier");
        let later = dir.path().join("later");
        std::fs::create_dir(&earlier).unwrap();
        std::fs::create_dir(&later).unwrap();
        let path = [earlier.clone(), later.clone()];
        let extensions = [PathBuf::from(".cmd"), PathBuf::from(".exe")];
        let resolve = || windows_program("codex", &path, &extensions);
        let exe = later.join("codex.exe");
        std::fs::write(&exe, "").unwrap();
        assert_eq!(resolve(), exe.canonicalize().ok());
        std::fs::write(earlier.join("codex"), "").unwrap();
        assert!(resolve().is_none());
        std::fs::rename(earlier.join("codex"), earlier.join("codex.cmd")).unwrap();
        assert!(resolve().is_none());
        std::fs::write(earlier.join("codex.exe"), "").unwrap();
        assert!(resolve().is_none());
        assert_eq!(
            windows_program("codex.exe", &path, &extensions),
            earlier.join("codex.exe").canonicalize().ok()
        );
    }

    #[cfg(unix)]
    #[test]
    fn resume_provider_identity_rejects_path_searched_relative_program() {
        let (dir, env) = provider_fixture("codex");
        let bin = dir.path();
        let cwd = bin.join("project");
        std::fs::create_dir(&cwd).unwrap();
        std::os::unix::fs::symlink(bin, cwd.join("tools")).unwrap();
        std::fs::create_dir(bin.join("tools")).unwrap();
        std::fs::copy(bin.join("codex"), bin.join("tools/codex")).unwrap();
        assert!(executable("./tools/codex", "codex", &cwd, &env).is_some());
        assert!(executable("tools/codex", "codex", &cwd, &env).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn resume_provider_identity_rejects_replaced_directory() {
        let (dir, mut env) = provider_fixture("codex");
        let root = dir.path();
        env.insert("CODEX_HOME".into(), root.display().to_string());
        let cwd = root.join("project");
        std::fs::create_dir(&cwd).unwrap();
        let ws = WorkspaceId::new();
        let pane = PaneId::new();
        let capture = || Scope::capture(ws, pane, root, &cwd, "codex", &env).unwrap();
        assert!(Scope::capture(ws, pane, root, &cwd, "codex.exe", &env).is_none());
        let original = capture();
        std::fs::write(cwd.join("work"), "changes").unwrap();
        assert_eq!(capture(), original);
        std::fs::rename(&cwd, root.join("moved")).unwrap();
        std::fs::create_dir(&cwd).unwrap();
        assert_ne!(capture(), original);
    }

    #[test]
    fn resume_provider_identity_rejects_unbound_or_substituted_saved_sessions() {
        let ws = WorkspaceId::new();
        let (dir, mut env) = provider_fixture("codex");
        let root = dir.path();
        let session = Session::Codex(Uuid::new_v4());
        let mut saved: SavedPane = serde_json::from_value(serde_json::json!({
            "id": PaneId::new(), "role": PaneRole::Agent, "cwd": root,
            "name": "agent", "resume": session
        }))
        .unwrap();
        env.insert(
            "CODEX_HOME".into(),
            root.join("profiles/initial").display().to_string(),
        );
        assert!(saved.resume.is_none());
        saved.resume = Some(session);
        assert_eq!(saved.verified_session(ws, root, &env), None);
        let scope = Scope::capture(ws, saved.id, root, root, session.provider(), &env).unwrap();
        saved.binding = scope.bind(session);
        let wire = serde_json::to_value(&saved).unwrap();
        assert!(wire.get("resume").is_none());
        assert!(!wire.to_string().contains("initial"));
        let mut saved: SavedPane = serde_json::from_value(wire).unwrap();
        assert_eq!(saved.verified_session(ws, root, &env), Some(session));
        let mut changed = env.clone();
        changed.insert(
            "CODEX_HOME".into(),
            root.join("other/profile").display().to_string(),
        );
        assert_eq!(saved.verified_session(ws, root, &changed), None);
        saved.resume = Some(Session::Claude(Uuid::new_v4()));
        assert_eq!(saved.verified_session(ws, root, &env), None);
    }
}
