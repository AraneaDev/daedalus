//! Desktop-only updates. No daemon commands, relaunch or privilege escalation.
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

impl DaedalusApp {
    pub(super) fn update_command(&mut self, command: UpdateCommand) {
        use UpdateCommand::*;
        let mode = match command {
            Check => return self.start_update_check(true),
            Notes => {
                if let Err(e) = open_link(&DetectedLink::Url(NOTES.into()), None) {
                    self.show_toast(format!("Cannot open release notes · {e}"), true);
                }
                return;
            }
            Status => None,
            Manual => Some(Mode::Manual),
            Notify => Some(Mode::Notify),
            Automatic => Some(Mode::Automatic),
            PackageManager => Some(Mode::PackageManager),
        };
        let result = data_dir().and_then(|dir| {
            let Some(mode) = mode else {
                return Mode::load(&dir);
            };
            if mode == Mode::Automatic {
                portable::managed(
                    &dir,
                    &daedalus_proto::strip_windows_verbatim_prefix(std::env::current_exe()?),
                )?;
            }
            mode.save(&dir)?;
            Ok(mode)
        });
        match result {
            Ok(mode) => self.show_toast(format!("Client updates · {}", mode.description()), false),
            Err(e) => self.show_toast(format!("Client updates · {e}"), true),
        }
    }

    pub(super) fn start_update_check(&mut self, manual: bool) {
        if self.checking_updates {
            self.show_toast("Already checking for client updates", false);
            return;
        }
        let Some(proxy) = self.proxy.clone() else {
            return;
        };
        let Ok(dir) = data_dir() else {
            if manual {
                self.show_toast("Missing user data directory", true);
            }
            return;
        };
        let Ok(mode) = Mode::load(&dir) else {
            self.show_toast(
                "Cannot read update mode · Choose a mode in Client updates",
                true,
            );
            return;
        };
        if !mode.checks(manual) {
            if manual {
                self.show_toast("Package manager mode · Client checks disabled", false);
            }
            return;
        }
        self.checking_updates = true;
        if manual {
            self.show_toast("Checking for client updates…", false);
        }
        std::thread::spawn(move || {
            let result = check(&dir, mode, manual).map_err(|e| e.to_string());
            let _ = proxy.send_event(AppEvent::UpdateFinished(result));
        });
    }

    pub(super) fn update_finished(&mut self, result: Result<Option<String>, String>) {
        self.checking_updates = false;
        match result {
            Ok(Some(message)) => self.show_toast(message, false),
            Ok(None) => {}
            Err(e) => self.show_toast(format!("Client update failed · {e}"), true),
        }
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn newer(bytes: &[u8], current: &str) -> io::Result<Option<Version>> {
    let release: Release = serde_json::from_slice(bytes)?;
    let version = release
        .tag_name
        .strip_prefix('v')
        .and_then(|v| Version::parse(v).ok())
        .filter(|v| v.pre.is_empty() && v.build.is_empty() && !release.draft && !release.prerelease)
        .ok_or_else(|| io::Error::other("Expected a stable release"))?;
    let installed = Version::parse(current).map_err(io::Error::other)?;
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

fn check(dir: &Path, mode: Mode, manual: bool) -> io::Result<Option<String>> {
    let client = Client::builder()
        .user_agent(concat!("daedalus-ui/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(io::Error::other)?;
    let exe = daedalus_proto::strip_windows_verbatim_prefix(std::env::current_exe()?);
    check_release(dir, &exe, mode, manual, |url| fetch(&client, url))
}

fn check_release<R: Read>(
    dir: &Path,
    exe: &Path,
    mode: Mode,
    manual: bool,
    fetch: impl Fn(&str) -> io::Result<R>,
) -> io::Result<Option<String>> {
    if !mode.checks(manual) || Mode::load(dir)? != mode {
        return Ok(None);
    }
    let original = if !manual && mode == Mode::Automatic && portable::managed(dir, exe).is_ok() {
        Some(portable::installed_hash(exe)?)
    } else {
        None
    };
    let mut metadata = vec![];
    fetch(LATEST)?
        .take(1024 * 1024)
        .read_to_end(&mut metadata)?;
    let Some(version) = newer(&metadata, env!("CARGO_PKG_VERSION"))? else {
        return Ok(manual.then(|| "Desktop client is up to date".into()));
    };
    if Mode::load(dir)? != mode {
        return Ok(None);
    }
    let Some(original) = original else {
        return Ok(Some(format!(
            "Client {version} available · Open release notes in the command palette"
        )));
    };
    let name = portable::asset(&version)?;
    let url = format!("{DOWNLOAD}/v{version}/{name}");
    let mut checksum = String::new();
    fetch(&format!("{url}.sha256"))?
        .take(512)
        .read_to_string(&mut checksum)?;
    portable::install(dir, exe, &name, &checksum, original, fetch(&url)?)?;
    Ok(Some(format!(
        "Client {version} ready for next launch · See release notes"
    )))
}

#[cfg(test)]
mod tests;
