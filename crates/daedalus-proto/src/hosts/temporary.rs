//! An opaque address lets the foreground and background RPC clients open
//! independent streams without putting executable arguments in endpoint paths.
use super::{scrub_credentials, valid_name, validate_token_env};
use crate::transport::IpcStream;
use serde::Deserialize;
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{LazyLock, Mutex},
};
use uuid::Uuid;

static TRANSPORTS: LazyLock<Mutex<HashMap<Uuid, Vec<String>>>> = LazyLock::new(Mutex::default);
const PREFIX: &str = "temporary://";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    name: String,
    argv: Vec<String>,
    token_env: Option<String>,
}

/// Registration is explicit, never deserialized from the saved SSH directory.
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
        if !valid_name(&name) {
            return Err("Invalid or reserved temporary machine name".into());
        }
        if let Some(key) = &token_env {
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
        let id = Uuid::new_v4();
        TRANSPORTS
            .lock()
            .expect("transport registry")
            .insert(id, argv);
        Ok(Self {
            id,
            name,
            token_env,
        })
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
    let argv = key
        .parse::<Uuid>()
        .ok()
        .and_then(|id| {
            TRANSPORTS
                .lock()
                .expect("transport registry")
                .get(&id)
                .cloned()
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Temporary profile expired"))?;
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
