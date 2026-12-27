//! Per-profile machine directory shared by the desktop and command line.
mod diagnostics;
mod temporary;
use crate::remote::SshTarget;
pub use diagnostics::{
    DiagnosedHost, HostDiagnostic, MachineEndpoint, check_protocol, diagnose_host, diagnose_stream,
    login_command, monitor_host,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
pub(crate) use temporary::connect_temporary;
pub use temporary::{SavedLauncher, TemporaryProfile};
use uuid::Uuid;

pub const TOKEN_ENV_PREFIX: &str = "DAEDALUS_HOST_TOKEN_";

/// Both the SSH client and external editors must run without daemon credentials.
pub fn scrub_credentials(command: &mut std::process::Command) {
    command
        .env_remove("DAEDALUS_AUTH_TOKEN")
        .env_remove("DAEDALUS_HUMAN_TOKEN")
        .env_remove("DAEDALUS_AUTOMATION_TOKEN");
    for (key, _) in std::env::vars_os() {
        if key
            .as_encoded_bytes()
            .get(..TOKEN_ENV_PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(TOKEN_ENV_PREFIX.as_bytes()))
        {
            command.env_remove(key);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedHost {
    pub id: Uuid,
    pub name: String,
    pub endpoint: String,
    pub token_env: Option<String>,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostBook {
    pub hosts: Vec<SavedHost>,
    /// Inert until the user reviews and registers a launch in this process.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launchers: Vec<SavedLauncher>,
}

#[derive(Clone, Debug)]
pub enum HostEdit {
    SaveLauncher(SavedLauncher),
    ReplaceLauncher(SavedLauncher),
    Add {
        name: String,
        endpoint: String,
        token_env: Option<String>,
    },
    TokenVariable {
        id: Uuid,
        token_env: Option<String>,
    },
    Rename {
        id: Uuid,
        name: String,
    },
    Remove {
        id: Uuid,
    },
    Enable {
        id: Uuid,
        enabled: bool,
    },
    Import {
        path: PathBuf,
    },
}

fn literal(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn valid_host(value: &str) -> bool {
    literal(value) || value.parse::<std::net::Ipv6Addr>().is_ok()
}

fn endpoint_key(endpoint: &str) -> Result<(Option<String>, String, Option<u16>, String), String> {
    let invalid = "expected an SSH endpoint without passwords or extra parameters";
    let target = SshTarget::parse(endpoint).map_err(|_| invalid)?;
    if !valid_host(&target.host)
        || target.user.as_deref().is_some_and(|u| !literal(u))
        || endpoint.contains('#')
    {
        return Err(invalid.into());
    }
    let forward = target.remote_forward_spec();
    if !forward.starts_with('/') {
        let (host, _) = forward.rsplit_once(':').ok_or(invalid)?;
        let host = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host);
        if !valid_host(host) {
            return Err(invalid.into());
        }
    }
    Ok((
        target.user,
        target.host.to_ascii_lowercase(),
        target.port,
        forward,
    ))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && !name.starts_with('-')
        && !name.chars().any(char::is_control)
        && !["Local", "Primary"]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
}

fn validate_token_env(key: &str) -> Result<(), String> {
    let suffix = key.strip_prefix(TOKEN_ENV_PREFIX).unwrap_or_default();
    if suffix.is_empty()
        || !suffix
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return Err(format!(
            "expected a variable name starting with {TOKEN_ENV_PREFIX}"
        ));
    }
    Ok(())
}

impl HostBook {
    pub fn load(profile: &Path) -> Result<Self, String> {
        let path = profile.with_extension("hosts.json");
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let book: Self = serde_json::from_slice(&bytes).map_err(|e| {
            format!(
                "invalid host directory at line {} column {}",
                e.line(),
                e.column()
            )
        })?;
        book.validate()?;
        Ok(book)
    }

    fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        let mut endpoints = HashSet::new();
        for launcher in &self.launchers {
            launcher.validate()?;
            if !ids.insert(launcher.id) || !names.insert(launcher.name.to_lowercase()) {
                return Err("Duplicate machine ID or name".into());
            }
        }
        for host in &self.hosts {
            if host.id.is_nil() || !ids.insert(host.id) {
                return Err("invalid or duplicate host ID".into());
            }
            if !valid_name(&host.name) || !names.insert(host.name.to_lowercase()) {
                return Err("invalid, reserved or duplicate host name".into());
            }
            if !endpoints.insert(endpoint_key(&host.endpoint)?) {
                return Err("duplicate SSH endpoint".into());
            }
            if let Some(key) = &host.token_env {
                validate_token_env(key)?;
            }
        }
        Ok(())
    }

    pub fn edit(profile: &Path, edit: HostEdit) -> Result<Self, String> {
        Self::edit_if_current(profile, edit, None)
    }

    /// Check picker edits against the reviewed catalog while holding the writer lock.
    pub fn edit_if_current(
        profile: &Path,
        edit: HostEdit,
        expected: Option<&Self>,
    ) -> Result<Self, String> {
        Self::edit_checked(profile, edit, expected, |_| Ok(()))
    }

    pub fn edit_checked(
        profile: &Path,
        edit: HostEdit,
        expected: Option<&Self>,
        validate: impl FnOnce(&Self) -> Result<(), String>,
    ) -> Result<Self, String> {
        let path = profile.with_extension("hosts.json");
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        // Do not hold the catalog lock while reading an external file.
        let config = match &edit {
            HostEdit::Import { path } => {
                fs::read_to_string(path).map_err(|e| format!("cannot read SSH config: {e}"))?
            }
            _ => String::new(),
        };
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        // Keep a stable lock inode across atomic replacements, including on Windows.
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let lock = options
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        let mut book = Self::load(profile)?;
        if expected.is_some_and(|snapshot| snapshot != &book) {
            return Err("Machines changed. Reopen Machines to review the saved hosts.".into());
        }
        let index = |id| {
            book.hosts
                .iter()
                .position(|h| h.id == id)
                .ok_or("host no longer exists")
        };
        let launcher_index = |id| book.launchers.iter().position(|launcher| launcher.id == id);
        match edit {
            HostEdit::SaveLauncher(launcher) => book.launchers.push(launcher),
            HostEdit::ReplaceLauncher(launcher) => {
                let i = launcher_index(launcher.id).ok_or("Launcher no longer exists")?;
                book.launchers[i] = launcher;
            }
            HostEdit::Add {
                name,
                endpoint,
                token_env,
            } => book.hosts.push(SavedHost {
                id: Uuid::new_v4(),
                name,
                endpoint,
                token_env,
                enabled: true,
            }),
            HostEdit::TokenVariable { id, token_env } => {
                if let Some(i) = launcher_index(id) {
                    book.launchers[i].token_env = token_env;
                } else {
                    let i = index(id)?;
                    book.hosts[i].token_env = token_env;
                }
            }
            HostEdit::Rename { id, name } => {
                if let Some(i) = launcher_index(id) {
                    book.launchers[i].name = name;
                } else {
                    let i = index(id)?;
                    book.hosts[i].name = name;
                }
            }
            HostEdit::Remove { id } => {
                if let Some(i) = launcher_index(id) {
                    book.launchers.remove(i);
                } else {
                    book.hosts.remove(index(id)?);
                }
            }
            HostEdit::Enable { id, enabled } => {
                let i = index(id)?;
                book.hosts[i].enabled = enabled;
            }
            HostEdit::Import { .. } => book.import(&config)?,
        }
        book.validate()?;
        validate(&book)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut temp, &book).map_err(|e| e.to_string())?;
        temp.flush()
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        temp.persist(path).map_err(|e| e.to_string())?;
        Ok(book)
    }

    fn import(&mut self, config: &str) -> Result<(), String> {
        let mut names: HashSet<_> = self.hosts.iter().map(|h| h.name.to_lowercase()).collect();
        names.extend(
            self.launchers
                .iter()
                .map(|launcher| launcher.name.to_lowercase()),
        );
        let mut endpoints = self
            .hosts
            .iter()
            .map(|h| endpoint_key(&h.endpoint))
            .collect::<Result<HashSet<_>, _>>()?;
        for line in config.lines() {
            let line = line.trim();
            let Some((keyword, rest)) = line.split_once([' ', '\t', '=']) else {
                continue;
            };
            if !keyword.eq_ignore_ascii_case("Host") {
                continue;
            }
            let rest = rest.trim_start();
            for alias in rest
                .strip_prefix('=')
                .unwrap_or(rest)
                .split_ascii_whitespace()
            {
                // Stop at comments or syntax that would require reconstructing
                // quoted/escaped words. Never import pieces of such words.
                if alias.starts_with('#') || alias.contains(['"', '\'', '\\']) {
                    break;
                }
                if !literal(alias) || !valid_name(alias) {
                    continue;
                }
                let endpoint = format!("ssh://{alias}");
                let key = endpoint_key(&endpoint)?;
                if names.contains(&alias.to_lowercase()) || endpoints.contains(&key) {
                    continue;
                }
                names.insert(alias.to_lowercase());
                endpoints.insert(key);
                self.hosts.push(SavedHost {
                    id: Uuid::new_v4(),
                    name: alias.into(),
                    endpoint,
                    token_env: None,
                    enabled: false,
                });
            }
        }
        Ok(())
    }
}
