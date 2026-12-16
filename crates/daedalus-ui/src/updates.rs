//! Desktop updates and explicit live daemon handoff.
mod control;
pub(super) use control::Controller;
#[cfg(target_os = "linux")]
mod daemon_stage;
#[cfg(target_os = "linux")]
mod live;
mod notes;
mod portable;

use super::{AppEvent, DaedalusApp};
use daedalus_ui::input::UpdateCommand;
use daedalus_ui::links::{DetectedLink, open_link};
use reqwest::blocking::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/AraneaDev/daedalus/releases/latest";
const NOTES: &str = "https://github.com/AraneaDev/daedalus/releases/latest";
const DOWNLOAD: &str = "https://github.com/AraneaDev/daedalus/releases/download";

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, Debug)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    #[default]
    Manual,
    Notify,
    Automatic,
    PackageManager,
}

fn data_dir() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let (key, folder) = ("LOCALAPPDATA", "Daedalus");
    #[cfg(not(windows))]
    let (key, folder) = ("HOME", ".local/share/daedalus");
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(folder))
        .ok_or_else(|| io::Error::other("Missing user data directory"))
}

impl Mode {
    fn load(dir: &Path) -> io::Result<Self> {
        match std::fs::read(dir.join("update-mode.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::Manual),
            Err(e) => Err(e),
        }
    }

    fn save(self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, &self)?;
        file.persist(dir.join("update-mode.json"))?;
        Ok(())
    }

    fn checks(self, manual: bool) -> bool {
        match self {
            Self::PackageManager => false,
            Self::Manual => manual,
            _ => true,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Manual => "Manual checks only",
            Self::Notify => "Notify only",
            Self::Automatic => "Automatic for managed portable installs",
            Self::PackageManager => "Package manager (checks disabled)",
        }
    }
}

const INTERVAL: Duration = Duration::from_secs(6 * 3600);
const PREVIEW: &str = "https://api.github.com/repos/AraneaDev/daedalus/releases?per_page=30";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Channel {
    Stable,
    Preview,
}

impl Channel {
    fn load(dir: &Path) -> io::Result<Self> {
        match std::fs::read(dir.join("update-channel.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::Stable),
            Err(e) => Err(e),
        }
    }
    fn save(self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, &self)?;
        file.persist(dir.join("update-channel.json"))?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Request {
    Poll,
    Check,
    Download,
}
impl Request {
    fn manual(self) -> bool {
        self != Self::Poll
    }
}

#[derive(Clone, Copy, Debug)]
struct Policy {
    mode: Mode,
    channel: Channel,
    request: Request,
}
impl Policy {
    fn active(self, dir: &Path) -> io::Result<bool> {
        Ok(self.mode.checks(self.request.manual())
            && Mode::load(dir)? == self.mode
            && Channel::load(dir)? == self.channel)
    }
}

pub(super) enum Outcome {
    #[cfg(target_os = "linux")]
    ReviewDaemon(Box<live::Review>),
    Message(String),
    Ready(PathBuf, Version),
}

fn executable() -> io::Result<PathBuf> {
    Ok(daedalus_proto::strip_windows_verbatim_prefix(
        std::env::current_exe()?,
    ))
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn newer(bytes: &[u8], current: &str, channel: Channel) -> io::Result<Option<Version>> {
    let installed = Version::parse(current).map_err(io::Error::other)?;
    if channel == Channel::Preview {
        let releases: Vec<Release> = serde_json::from_slice(bytes)?;
        return Ok(releases
            .into_iter()
            .filter(|r| !r.draft)
            .filter_map(|r| {
                let v = Version::parse(r.tag_name.strip_prefix('v')?).ok()?;
                (v.build.is_empty() && v > installed).then_some(v)
            })
            .max());
    }
    let release: Release = serde_json::from_slice(bytes)?;
    let version = release
        .tag_name
        .strip_prefix('v')
        .and_then(|v| Version::parse(v).ok())
        .filter(|v| v.pre.is_empty() && v.build.is_empty() && !release.draft && !release.prerelease)
        .ok_or_else(|| io::Error::other("Expected a stable release"))?;
    Ok((version > installed).then_some(version))
}

fn fetch(client: &Client, url: &str) -> io::Result<reqwest::blocking::Response> {
    let response = client.get(url).send().map_err(io::Error::other)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(io::Error::other(format!(
            "Release server returned {}",
            response.status()
        )));
    }
    Ok(response)
}

fn release_client() -> io::Result<Client> {
    Client::builder()
        .user_agent(concat!("daedalus-ui/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(io::Error::other)
}

fn check(
    dir: &Path,
    exe: &Path,
    policy: Policy,
    host: &daedalus_proto::hosts::MachineEndpoint,
) -> io::Result<Option<Outcome>> {
    let client = release_client()?;

    check_release(
        dir,
        exe,
        policy,
        |url| fetch(&client, url),
        || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(daedalus_proto::hosts::monitor_host(host))
                .map(|_| ())
                .map_err(io::Error::other)
        },
    )
}

fn check_release<R: Read>(
    dir: &Path,
    exe: &Path,
    policy: Policy,
    fetch: impl Fn(&str) -> io::Result<R>,
    check_server: impl FnOnce() -> io::Result<()>,
) -> io::Result<Option<Outcome>> {
    if !policy.active(dir)? {
        return Ok(None);
    }
    let Policy {
        mode,
        channel,
        request,
    } = policy;
    let download = request == Request::Download
        || (request == Request::Poll
            && mode == Mode::Automatic
            && portable::managed(dir, exe).is_ok());
    let original = if download {
        portable::managed(dir, exe)?;
        Some(portable::installed_hash(exe)?)
    } else {
        None
    };
    let mut metadata = vec![];
    fetch(match channel {
        Channel::Stable => LATEST,
        Channel::Preview => PREVIEW,
    })?
    .take(4 * 1024 * 1024)
    .read_to_end(&mut metadata)?;
    let Some(version) = newer(&metadata, env!("CARGO_PKG_VERSION"), channel)? else {
        return Ok(request
            .manual()
            .then(|| Outcome::Message("Desktop client is up to date".into())));
    };
    if !policy.active(dir)? {
        return Ok(None);
    }
    let Some(original) = original else {
        return Ok(Some(Outcome::Message(format!(
            "Client {version} available · Open release notes in the command palette"
        ))));
    };
    let name = portable::asset(&version)?;
    let url = format!("{DOWNLOAD}/v{version}/{name}");
    let mut api = String::new();
    fetch(&format!("{url}.api"))?
        .take(32)
        .read_to_string(&mut api)?;
    if api.trim() != daedalus_proto::actions::VERSION.to_string() {
        return Err(io::Error::other(
            "Incompatible client action API · Update client and daemon together",
        ));
    }
    check_server()?;
    let mut checksum = String::new();
    fetch(&format!("{url}.sha256"))?
        .take(512)
        .read_to_string(&mut checksum)?;
    portable::install(dir, exe, &name, &checksum, original, fetch(&url)?, policy)?;
    Ok(Some(Outcome::Ready(exe.to_owned(), version)))
}

#[cfg(test)]
mod tests;
