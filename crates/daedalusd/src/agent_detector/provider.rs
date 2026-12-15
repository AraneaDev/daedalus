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
    #[serde(skip)]
    local_rule: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    provider: Vec<Provider>,
}

impl Provider {
    pub fn load(argv: &[String]) -> Option<Self> {
        let path = daedalus_proto::default_config_file_path().with_file_name("providers.toml");
        Self::resolve(&path, argv)
    }

    fn resolve(path: &Path, argv: &[String]) -> Option<Self> {
        match Self::read(path, argv) {
            Ok(Some(provider)) => return Some(provider),
            Ok(None) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "ignoring invalid agent provider settings");
            }
        }
        let name = daedalus_proto::agent_launch_preset(argv.first()?)?;
        let specific = match name {
            "claude" => &["do you want to make this edit", "yes, allow all edits"],
            "codex" => &[
                "would you like to run the following command",
                "yes, proceed (y)",
            ],
            "agy" => &["allow this action?", "accept these changes?"],
            _ => return None,
        };
        Some(Self {
            command: vec![name.into()],
            prompts: super::INPUT_PROMPT_PATTERNS
                .iter()
                .chain(specific)
                .map(|p| (*p).into())
                .collect(),
            ignore: Vec::new(),
            ignoring_line: false,
            local_rule: None,
        })
    }

    pub(super) fn explanation(&self) -> String {
        match self.local_rule {
            Some(index) => format!(
                "providers.toml rule {index} matched the executable and {} leading arguments",
                self.command.len() - 1
            ),
            None => format!(
                "Built-in {} prompts matched the executable",
                self.command[0]
            ),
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
        for (index, mut rule) in settings.provider.into_iter().enumerate() {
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
                rule.local_rule = Some(index + 1);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_prefix_replaces_builtin_without_exposing_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("providers.toml");
        for (program, prompt) in [
            ("codex.exe", "yes, proceed (y)"),
            ("agy", "accept these changes?"),
            ("/bin/claude", "do you want to make this edit"),
        ] {
            let rule = Provider::resolve(&path, &[program.into()]).unwrap();
            assert!(rule.matches(prompt));
            assert!(rule.explanation().starts_with("Built-in"));
        }
        let argv = ["agy".into(), "private".into()];
        std::fs::write(
            &path,
            "[[provider]]\ncommand=['agy','private']\nprompts=['local?']",
        )
        .unwrap();
        let rule = Provider::resolve(&path, &argv).unwrap();
        assert!(rule.matches("local?"));
        assert!(!rule.matches("accept these changes?"));
        assert!(rule.explanation().contains("rule 1"));
        assert!(!rule.explanation().contains("private"));
        assert!(
            Provider::resolve(&path, &argv[..1])
                .unwrap()
                .matches("accept these changes?")
        );
        std::fs::write(&path, "broken").unwrap();
        assert!(
            Provider::resolve(&path, &argv)
                .unwrap()
                .matches("accept these changes?")
        );
        assert!(Provider::resolve(&path, &["custom".into()]).is_none());
    }
}
