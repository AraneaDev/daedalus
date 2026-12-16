//! An opaque address lets the foreground and background RPC clients open
//! independent streams without putting executable arguments in endpoint paths.
use super::{HostBook, scrub_credentials, valid_name, validate_token_env};
use crate::transport::IpcStream;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{LazyLock, Mutex},
};
use uuid::Uuid;

#[derive(Clone)]
enum Transport {
    Temporary(Vec<String>),
    Reviewed(PathBuf, SavedLauncher),
}

static TRANSPORTS: LazyLock<Mutex<HashMap<Uuid, Transport>>> = LazyLock::new(Mutex::default);
const PREFIX: &str = "temporary://";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    name: String,
    argv: Vec<String>,
    token_env: Option<String>,
}

fn validate_spec(name: &str, argv: &[String], token_env: Option<&str>) -> Result<(), String> {
    if !valid_name(name) {
        return Err("Invalid or reserved machine name".into());
    }
    if let Some(key) = token_env {
        validate_token_env(key)?;
    }
    if argv.first().is_none_or(|program| program.trim().is_empty())
        || argv.iter().any(|arg| arg.contains('\0'))
    {
        return Err("Expected a transport executable and separate arguments".into());
    }
    // Windows dispatches batch files through cmd.exe even with Command::args.
    #[cfg(windows)]
    if matches!(Path::new(&argv[0]).extension().and_then(|ext| ext.to_str()),
            Some(ext) if ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        return Err("Use a native transport executable".into());
    }
    Ok(())
}

/// A catalog entry has no executable endpoint. Only an explicit registration
/// after review grants a fresh, revocable address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedLauncher {
    pub id: Uuid,
    pub name: String,
    pub argv: Vec<String>,
    pub token_env: Option<String>,
}

impl SavedLauncher {
    pub fn parse(json: &str) -> Result<Self, String> {
        let Spec {
            name,
            argv,
            token_env,
        } = serde_json::from_str(json)
            .map_err(|_| "Expected launcher JSON with name, argv and optional token_env")?;
        let launcher = Self {
            id: Uuid::new_v4(),
            name,
            argv,
            token_env,
        };
        launcher.validate()?;
        Ok(launcher)
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        validate_spec(&self.name, &self.argv, self.token_env.as_deref())?;
        if self.id.is_nil()
            || self
                .argv
                .iter()
                .any(|arg| arg.chars().any(char::is_control))
        {
            return Err("Invalid launcher ID or control character in argument".into());
        }
        if credential_arguments(&self.argv)
            || self.argv.iter().any(|arg| contains_credential(arg))
            || contains_credential(&self.name)
        {
            return Err(
                "Do not save credentials in a launcher. Use token_env or external authentication."
                    .into(),
            );
        }
        Ok(())
    }

    /// JSON quoting preserves argument boundaries, including empty arguments.
    pub fn preview(&self) -> String {
        serde_json::to_string(&self.argv).expect("string array")
    }

    pub fn register(&self, profile: &Path) -> Result<TemporaryProfile, String> {
        self.validate()?;
        Ok(TemporaryProfile::activate(
            self.name.clone(),
            Transport::Reviewed(profile.into(), self.clone()),
            self.token_env.clone(),
        ))
    }
}

fn credential_arguments(argv: &[String]) -> bool {
    argv.iter().enumerate().any(|(i, program)| {
        let basename = program
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let program = basename.strip_suffix(".exe").unwrap_or(&basename);
        let options: &[&str] = match program {
            "sshpass" | "mysql" | "mariadb" | "redis-cli" => &["-p", "-a"],
            "docker" | "podman" if argv.get(i + 1).is_some_and(|arg| arg == "login") => &["-p"],
            "curl" => &["-u", "-U", "--user", "--proxy-user"],
            "http" | "https" => &["-a", "--auth"],
            _ => return false,
        };
        argv[i + 1..]
            .iter()
            .take_while(|arg| arg.as_str() != "--")
            .any(|arg| {
                options.iter().any(|flag| {
                    arg == flag
                        || if flag.starts_with("--") {
                            arg.strip_prefix(flag).is_some_and(|v| v.starts_with('='))
                        } else {
                            // Short options may be grouped, including an attached value.
                            !arg.starts_with("--")
                                && arg.strip_prefix('-').is_some_and(|group| {
                                    sensitive_short_option(program, group, &flag[1..])
                                })
                        }
                })
            })
    })
}

fn sensitive_short_option(program: &str, group: &str, flag: &str) -> bool {
    // These curl options consume the rest of the group as a value.
    if program == "curl"
        && let Some((flags, value)) = group.split_once(['o', 'A', 'X', 'd', 'H'])
    {
        return flags.contains(flag) || contains_credential(value);
    }
    group.contains(flag)
}

// Screen common credential flags, assignments, headers, URL userinfo and
// access-token formats. An arbitrary positional string cannot be classified.
fn contains_credential(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.split_whitespace().any(|word| {
        let authority = word.rsplit_once("://").map_or(word, |(_, rest)| rest);
        if authority
            .split_once('@')
            .is_some_and(|(user, _)| user.contains(':') || word.contains("://"))
        {
            return true;
        }
        word.split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '_'))
            .any(|part| {
                let part = part.trim_start_matches('-');
                [
                    "ghp_",
                    "github_pat_",
                    "glpat-",
                    "sk-",
                    "xoxb-",
                    "flyv1",
                    "fmo_",
                ]
                .iter()
                .any(|prefix| part.starts_with(prefix))
                    || part.split(['-', '_']).any(|segment| {
                        matches!(
                            segment,
                            "token"
                                | "auth"
                                | "pass"
                                | "pwd"
                                | "password"
                                | "passwd"
                                | "passphrase"
                                | "secret"
                                | "authorization"
                                | "bearer"
                                | "credential"
                                | "credentials"
                                | "apikey"
                                | "accesstoken"
                                | "cookie"
                        )
                    })
                    || [
                        "api-key",
                        "api_key",
                        "private-key",
                        "private_key",
                        "access_key",
                        "access-key",
                    ]
                    .iter()
                    .any(|key| part.contains(key))
            })
    })
}

/// Registration is explicit, never deserialized from the saved machine directory.
/// Dropping the owner revokes the address for all future connections.
pub struct TemporaryProfile {
    id: Uuid,
    pub name: String,
    pub token_env: Option<String>,
}

impl TemporaryProfile {
    pub fn register(json: &str) -> Result<Self, String> {
        let Spec {
            name,
            argv,
            token_env,
        } = serde_json::from_str(json).map_err(
            |_| "Expected temporary profile JSON with name, argv and optional token_env",
        )?;
        validate_spec(&name, &argv, token_env.as_deref())?;
        Ok(Self::activate(name, Transport::Temporary(argv), token_env))
    }

    fn activate(name: String, transport: Transport, token_env: Option<String>) -> Self {
        let id = Uuid::new_v4();
        TRANSPORTS
            .lock()
            .expect("transport registry")
            .insert(id, transport);
        Self {
            id,
            name,
            token_env,
        }
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn endpoint(&self) -> PathBuf {
        format!("{PREFIX}{}", self.id).into()
    }
}

impl Drop for TemporaryProfile {
    fn drop(&mut self) {
        TRANSPORTS
            .lock()
            .expect("transport registry")
            .remove(&self.id);
    }
}

pub(crate) fn connect_temporary(endpoint: &Path) -> Option<io::Result<IpcStream>> {
    let key = endpoint.to_str()?.strip_prefix(PREFIX)?;
    Some(open(key))
}

fn open(key: &str) -> io::Result<IpcStream> {
    let expired = || io::Error::new(io::ErrorKind::NotFound, "Temporary profile expired");
    let id = key.parse::<Uuid>().map_err(|_| expired())?;
    let transport = TRANSPORTS
        .lock()
        .expect("transport registry")
        .get(&id)
        .cloned()
        .ok_or_else(expired)?;
    let argv = match transport {
        Transport::Temporary(argv) => argv,
        Transport::Reviewed(profile, reviewed) => {
            // A bridge can retry between catalog reloads. Never revive an old
            // approval after observing a change, even if the file is restored.
            if !HostBook::load(&profile).is_ok_and(|book| book.launchers.contains(&reviewed)) {
                TRANSPORTS.lock().expect("transport registry").remove(&id);
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Launcher changed. Review it again.",
                ));
            }
            reviewed.argv
        }
    };
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    scrub_credentials(&mut command);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    let child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()?;
    Ok(IpcStream::from_process(child))
}
