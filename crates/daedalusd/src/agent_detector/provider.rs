use serde::Deserialize;
use std::{io::Read, path::Path};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Provider {
    command: Vec<String>,
    prompts: Vec<String>,
    #[serde(default)]
    ignore: Vec<String>,
    #[serde(skip)]
    ignoring_line: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    provider: Vec<Provider>,
}

impl Provider {
    pub fn load(argv: &[String]) -> Option<Self> {
        let path = daedalus_proto::default_config_file_path().with_file_name("providers.toml");
        match Self::read(&path, argv) {
            Ok(provider) => provider,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "ignoring invalid agent provider settings");
                None
            }
        }
    }

    fn read(path: &Path, argv: &[String]) -> std::io::Result<Option<Self>> {
        const MAX_BYTES: u64 = 64 * 1024;
        let mut text = String::new();
        std::fs::File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_string(&mut text)?;
        if text.len() as u64 > MAX_BYTES {
            return Err(std::io::Error::other("expected at most 64 KiB"));
        }
        Self::select(&text, argv).map_err(std::io::Error::other)
    }

    pub fn select(text: &str, argv: &[String]) -> Result<Option<Self>, &'static str> {
        let settings: Settings =
            toml::from_str(text).map_err(|_| "invalid providers.toml schema or syntax")?;
        let Some((executable, args)) = argv.split_first() else {
            return Ok(None);
        };
        let name = Path::new(executable).file_name().and_then(|n| n.to_str());
        let mut selected = None;
        for mut rule in settings.provider {
            if rule.command.is_empty()
                || rule.prompts.is_empty()
                || rule
                    .command
                    .iter()
                    .chain(&rule.prompts)
                    .chain(&rule.ignore)
                    .any(|s| s.trim().is_empty() || s.chars().any(char::is_control))
            {
                return Err("expected non-empty command and prompts with single-line values");
            }
            if rule
                .prompts
                .iter()
                .chain(&rule.ignore)
                .any(|s| s.len() > super::APPROVAL_WINDOW_BYTES)
            {
                return Err("prompt and ignore phrases must fit the 384-byte detection window");
            }
            if selected.is_none()
                && name == Some(rule.command[0].as_str())
                && args.starts_with(&rule.command[1..])
            {
                for pattern in rule.prompts.iter_mut().chain(&mut rule.ignore) {
                    pattern.make_ascii_lowercase();
                }
                selected = Some(rule);
            }
        }
        Ok(selected)
    }

    /// Discard ignored lines before trimming the prompt window. Remember a
    /// matched prefix across arbitrary PTY reads without storing a long line.
    pub fn filter(&mut self, tail: &mut String, chunk: String) -> String {
        if self.ignore.is_empty() {
            return chunk;
        }
        let mut visible = String::new();
        let start = tail.rfind('\n').map_or(0, |i| i + 1);
        for (index, line) in chunk.split_inclusive('\n').enumerate() {
            if !self.ignoring_line {
                let mut lower = if index == 0 {
                    tail[start..].to_owned()
                } else {
                    String::new()
                };
                lower.push_str(line);
                lower.make_ascii_lowercase();
                self.ignoring_line = self.ignore.iter().any(|s| lower.contains(s));
            }
            if self.ignoring_line {
                if index == 0 {
                    tail.truncate(start);
                }
                if line.ends_with('\n') {
                    visible.push('\n');
                    self.ignoring_line = false;
                }
            } else {
                visible.push_str(line);
            }
        }
        visible
    }

    pub fn matches(&self, lower: &str) -> bool {
        self.prompts.iter().any(|s| lower.contains(s))
    }
}
