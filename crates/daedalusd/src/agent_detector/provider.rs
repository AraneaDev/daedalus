use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Provider {
    command: Vec<String>,
    prompts: Vec<String>,
    #[serde(default)]
    ignore: Vec<String>,
    #[serde(skip)]
    ignoring_line: bool,
    #[serde(skip)]
    pub(super) source: Source,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Source {
    #[default]
    Bundled,
    Local(u64, usize),
    Signed(u64, usize),
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    provider: Vec<Provider>,
}

pub(super) fn validate(text: &str) -> Result<(), &'static str> {
    Settings::parse(text).map(|_| ())
}

impl Settings {
    pub(super) fn parse(text: &str) -> Result<Self, &'static str> {
        if text.len() > super::rules::MAX_BYTES {
            return Err("expected at most 64 KiB");
        }
        let mut settings: Settings =
            toml::from_str(text).map_err(|_| "invalid provider schema or syntax")?;
        if settings.provider.is_empty() {
            return Err("expected at least one provider");
        }
        for rule in &mut settings.provider {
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
            for pattern in rule.prompts.iter_mut().chain(&mut rule.ignore) {
                pattern.make_ascii_lowercase();
            }
        }
        Ok(settings)
    }

    pub(super) fn select(
        &self,
        argv: &[String],
        source: impl FnOnce(usize) -> Source,
    ) -> Option<Provider> {
        let (executable, args) = argv.split_first()?;
        let name = Path::new(executable).file_name()?.to_str()?;
        let (index, rule) =
            self.provider.iter().enumerate().find(|(_, rule)| {
                name == rule.command[0] && args.starts_with(&rule.command[1..])
            })?;
        let mut rule = rule.clone();
        rule.source = source(index + 1);
        Some(rule)
    }
}

impl Provider {
    #[cfg(test)]
    pub(super) fn select(text: &str, argv: &[String]) -> Result<Option<Self>, &'static str> {
        Ok(Settings::parse(text)?.select(argv, |i| Source::Local(1, i)))
    }

    pub(super) fn bundled(argv: &[String]) -> Option<Self> {
        let name = daedalus_proto::diagnostic_provider(argv.first()?)?;
        let specific: &[&str] = match name {
            "claude" => &["do you want to make this edit", "yes, allow all edits"],
            "codex" => &[
                "would you like to run the following command",
                "yes, proceed (y)",
            ],
            "agy" => &["allow this action?", "accept these changes?"],
            // Additional CLIs use the shared prompt patterns unless the owner
            // supplies matching rules. Recognition alone never grants a hook.
            _ => &[],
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
            source: Source::Bundled,
        })
    }

    pub(super) fn explanation(&self) -> String {
        match self.source {
            Source::Local(_, index) => format!(
                "providers.toml rule {index} matched the executable and {} leading arguments",
                self.command.len() - 1
            ),
            Source::Signed(version, index) => {
                format!("Signed rule {index} (version {version}) matched the command")
            }
            Source::Bundled if daedalus_proto::agent_launch_preset(&self.command[0]).is_none() => {
                format!(
                    "{} uses shared prompt patterns. Configure providers.toml for specific prompts",
                    self.command[0]
                )
            }
            Source::Bundled => format!(
                "Built-in {} prompts matched the executable",
                self.command[0]
            ),
        }
    }

    pub(super) fn evidence(&self) -> String {
        let name = daedalus_proto::diagnostic_provider(&self.command[0]).unwrap_or("custom");
        match self.source {
            Source::Local(version, index) => {
                format!("provider={name} source=providers.toml version={version:016x} rule={index}")
            }
            Source::Signed(version, index) => {
                format!("provider={name} source=signed-cache version={version} rule={index}")
            }
            Source::Bundled => format!(
                "provider={name} source=bundled version={}",
                env!("CARGO_PKG_VERSION")
            ),
        }
    }

    pub(super) fn fallback(&self) -> &'static str {
        match self.source {
            Source::Local(..) => "none",
            Source::Signed(..) => "no matching local rule",
            Source::Bundled if daedalus_proto::agent_launch_preset(&self.command[0]).is_none() => {
                "shared prompts, no matching local or signed rule"
            }
            Source::Bundled => "no matching local or signed rule",
        }
    }

    /// Keep a long ignored line suppressed even if its marker has already
    /// fallen outside the bounded replay window.
    pub(super) fn inherit_filter(&mut self, previous: &Self) -> bool {
        if self.ignore != previous.ignore {
            return false;
        }
        self.ignoring_line = previous.ignoring_line;
        true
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

    pub(super) fn patterns(&self) -> impl Iterator<Item = &str> {
        self.prompts.iter().map(String::as_str)
    }

    #[cfg(test)]
    fn matches(&self, lower: &str) -> bool {
        self.patterns().any(|s| lower.contains(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(path: &Path, argv: &[String]) -> Option<Provider> {
        super::super::rules::Rules::startup(path, Ok(None)).resolve(argv)
    }

    #[test]
    fn local_prefix_replaces_builtin_without_exposing_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("providers.toml");
        for (program, prompt) in [
            ("codex.exe", "yes, proceed (y)"),
            ("agy", "accept these changes?"),
            ("/bin/claude", "do you want to make this edit"),
        ] {
            let rule = resolve(&path, &[program.into()]).unwrap();
            assert!(rule.matches(prompt));
            assert!(rule.explanation().starts_with("Built-in"));
        }
        let argv = ["agy".into(), "private".into()];
        std::fs::write(
            &path,
            "[[provider]]\ncommand=['agy','private']\nprompts=['local?']",
        )
        .unwrap();
        let rule = resolve(&path, &argv).unwrap();
        assert!(rule.matches("local?"));
        assert!(!rule.matches("accept these changes?"));
        assert!(rule.explanation().contains("rule 1"));
        assert!(!rule.explanation().contains("private"));
        assert!(
            resolve(&path, &argv[..1])
                .unwrap()
                .matches("accept these changes?")
        );
        std::fs::write(&path, "broken").unwrap();
        assert!(
            resolve(&path, &argv)
                .unwrap()
                .matches("accept these changes?")
        );
        assert!(resolve(&path, &["custom".into()]).is_none());
    }
}
