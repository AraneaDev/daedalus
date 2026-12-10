//! The command line one team agent starts with: its client, model, permissions and brief.

use daedalus_proto::agent_team::{AgentClient, AgentSpec, Permissions};
use daedalus_proto::{WorkspaceManifest, canonical_agent_preset};
use std::ffi::OsStr;
use std::path::Path;

/// How a client takes its first prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromptArg {
    /// The last positional argument.
    Positional,
    /// The argument after this flag.
    Flag(&'static str),
    /// Not on the command line: the brief is typed into the pane once the client is up. Agy's
    /// `--prompt-interactive` was never seen to keep the session open after its answer.
    Typed,
}

/// The flags one client understands, confirmed against the installed clients.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ClientFlags {
    pub model: &'static str,
    pub auto_approve: &'static [&'static str],
    pub prompt: PromptArg,
}

pub(crate) fn client_flags(client: AgentClient) -> ClientFlags {
    match client {
        AgentClient::Claude => ClientFlags {
            model: "--model",
            auto_approve: &["--permission-mode", "auto"],
            prompt: PromptArg::Positional,
        },
        AgentClient::Codex => ClientFlags {
            model: "--model",
            auto_approve: &["--approve-for-me"],
            prompt: PromptArg::Positional,
        },
        AgentClient::Agy => ClientFlags {
            model: "--model",
            auto_approve: &["--mode", "auto"],
            prompt: PromptArg::Typed,
        },
    }
}

/// What to run for one agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Launch {
    pub argv: Vec<String>,
    /// The client's launch preset, which makes the pane a known client.
    pub preset: &'static str,
    /// The brief to type into the pane once the client is up, when it is not on the command line.
    pub typed_brief: Option<String>,
}

/// The command for `spec`. The workspace's own agent command is the base only for the client it
/// names, so a Codex row on a Claude workspace still starts `codex`.
pub(crate) fn launch(
    spec: &AgentSpec,
    manifest: Option<&WorkspaceManifest>,
    brief: String,
    brief_on_command_line: bool,
) -> Launch {
    let flags = client_flags(spec.client);
    let mut argv = manifest
        .filter(|manifest| {
            manifest
                .agent_preset
                .as_deref()
                .and_then(canonical_agent_preset)
                == Some(spec.client.id())
        })
        .and_then(|manifest| manifest.agent_command.clone())
        .filter(|command| !command.is_empty())
        .unwrap_or_else(|| vec![spec.client.id().to_owned()]);
    if let Some(model) = spec
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        argv.push(flags.model.to_owned());
        argv.push(model.to_owned());
    }
    if spec.permissions == Permissions::AutoApprove {
        argv.extend(flags.auto_approve.iter().map(|arg| (*arg).to_owned()));
    }
    let typed_brief = match flags.prompt {
        PromptArg::Typed => Some(brief),
        _ if !brief_on_command_line => Some(brief),
        PromptArg::Positional => {
            argv.push(brief);
            None
        }
        PromptArg::Flag(flag) => {
            argv.push(flag.to_owned());
            argv.push(brief);
            None
        }
    };
    Launch {
        argv,
        preset: spec.client.id(),
        typed_brief,
    }
}

/// Whether `program` would start through a Windows `.bat` or `.cmd` shim. `cmd.exe` re-parses the
/// command line, so a brief cannot travel as one argument there. A program with an extension is
/// judged by it. Otherwise the first `PATH` hit, in `PATHEXT` order, decides.
pub(crate) fn cmd_shim(program: &str, path: Option<&OsStr>, pathext: Option<&str>) -> bool {
    let is_shim = |name: &str| {
        Path::new(name)
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"))
    };
    if Path::new(program).extension().is_some() {
        return is_shim(program);
    }
    let pathext = pathext.unwrap_or(".COM;.EXE;.BAT;.CMD");
    let extensions: Vec<&str> = pathext.split(';').filter(|ext| !ext.is_empty()).collect();
    let Some(path) = path else {
        return false;
    };
    for dir in std::env::split_paths(path) {
        for ext in &extensions {
            // Windows file names are case-insensitive. Other systems get both spellings.
            for ext in [(*ext).to_owned(), ext.to_ascii_lowercase()] {
                let candidate = format!("{program}{ext}");
                if dir.join(&candidate).is_file() {
                    return is_shim(&candidate);
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::agent_team::Place;

    const BRIEF: &str = "[daedalus] the brief";

    fn spec(client: AgentClient, model: Option<&str>, permissions: Permissions) -> AgentSpec {
        AgentSpec {
            name: "builder-1".into(),
            role: "builder".into(),
            client,
            model: model.map(str::to_owned),
            place: Place::default(),
            permissions,
            orchestrator: false,
        }
    }

    fn argv(spec: &AgentSpec) -> Vec<String> {
        launch(spec, None, BRIEF.into(), true).argv
    }

    #[test]
    fn each_client_gets_its_model_permission_and_prompt_flags() {
        let claude = spec(AgentClient::Claude, Some("opus"), Permissions::AutoApprove);
        assert_eq!(
            argv(&claude),
            [
                "claude",
                "--model",
                "opus",
                "--permission-mode",
                "auto",
                BRIEF
            ]
        );
        let codex = spec(
            AgentClient::Codex,
            Some("gpt-6.2-sol"),
            Permissions::ClientDefault,
        );
        assert_eq!(argv(&codex), ["codex", "--model", "gpt-6.2-sol", BRIEF]);
        let agy = spec(
            AgentClient::Agy,
            Some("gemini-4-neon-high"),
            Permissions::ClientDefault,
        );
        assert_eq!(argv(&agy), ["agy", "--model", "gemini-4-neon-high"]);
        let typed = launch(&agy, None, BRIEF.into(), true);
        assert_eq!(typed.typed_brief.as_deref(), Some(BRIEF));
        let agy_auto = spec(AgentClient::Agy, None, Permissions::AutoApprove);
        assert_eq!(argv(&agy_auto), ["agy", "--mode", "auto"]);
        let codex_auto = spec(AgentClient::Codex, None, Permissions::AutoApprove);
        assert_eq!(argv(&codex_auto), ["codex", "--approve-for-me", BRIEF]);
        let plain = spec(AgentClient::Claude, Some("  "), Permissions::ClientDefault);
        assert_eq!(argv(&plain), ["claude", BRIEF]);
        for client in AgentClient::ALL {
            let launched = launch(
                &spec(client, None, Permissions::ClientDefault),
                None,
                BRIEF.into(),
                true,
            );
            assert_eq!(launched.preset, client.id());
            // Agy's brief is typed into its terminal, the others take it as an argument.
            let typed = (client == AgentClient::Agy).then(|| BRIEF.to_owned());
            assert_eq!(launched.typed_brief, typed);
        }
    }

    #[test]
    fn the_workspace_agent_command_is_used_only_for_its_own_client() {
        let manifest = WorkspaceManifest {
            agent_preset: Some("agy".into()),
            agent_command: Some(vec!["agy".into(), "--fast".into()]),
            ..Default::default()
        };
        let agy = spec(AgentClient::Agy, Some("m"), Permissions::ClientDefault);
        assert_eq!(
            launch(&agy, Some(&manifest), BRIEF.into(), true).argv,
            ["agy", "--fast", "--model", "m"]
        );
        let claude = spec(
            AgentClient::Claude,
            Some("opus"),
            Permissions::ClientDefault,
        );
        assert_eq!(
            launch(&claude, Some(&manifest), BRIEF.into(), true).argv,
            ["claude", "--model", "opus", BRIEF]
        );
    }

    #[test]
    fn a_windows_cmd_shim_gets_the_brief_typed_instead() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(a.path().join("codex.cmd"), "").unwrap();
        std::fs::write(b.path().join("codex.exe"), "").unwrap();
        let cmd_first = std::env::join_paths([a.path(), b.path()]).unwrap();
        let exe_first = std::env::join_paths([b.path(), a.path()]).unwrap();
        assert!(cmd_shim("codex", Some(&cmd_first), None));
        assert!(!cmd_shim("codex", Some(&exe_first), None));
        assert!(!cmd_shim("codex", None, None));
        assert!(!cmd_shim("claude.exe", Some(&cmd_first), None));
        assert!(cmd_shim("agy.bat", None, None));
        assert!(cmd_shim("agy.CMD", None, None));

        let codex = spec(AgentClient::Codex, Some("m"), Permissions::ClientDefault);
        let typed = launch(&codex, None, BRIEF.into(), false);
        assert_eq!(typed.argv, ["codex", "--model", "m"]);
        assert_eq!(typed.typed_brief.as_deref(), Some(BRIEF));
    }
}
