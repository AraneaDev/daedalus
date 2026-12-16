//! The command line one team agent starts with: its client, model, permissions and brief.

use daedalus_proto::agent_team::{AgentClient, AgentSpec, Permissions};
use daedalus_proto::programs::{ProgramPreset, ProgramReadiness, StopKey, SubmitKey};
use daedalus_proto::{WorkspaceManifest, canonical_agent_preset};
use std::ffi::OsStr;

/// How a client takes its first prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PromptArg {
    /// The last positional argument.
    Positional,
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
    /// Whether the client takes `--` to end its options, so a positional brief that starts
    /// with a dash still reads as the prompt. Codex does (clap says so); Claude was not
    /// confirmed to, and its brief always starts with "[daedalus]" instead.
    pub end_of_options: bool,
}

pub(crate) fn client_flags(client: AgentClient) -> ClientFlags {
    match client {
        AgentClient::Claude => ClientFlags {
            model: "--model",
            auto_approve: &["--permission-mode", "auto"],
            prompt: PromptArg::Positional,
            end_of_options: false,
        },
        AgentClient::Codex => ClientFlags {
            model: "--model",
            auto_approve: &["--approve-for-me"],
            prompt: PromptArg::Positional,
            end_of_options: true,
        },
        AgentClient::Agy => ClientFlags {
            model: "--model",
            auto_approve: &["--mode", "auto"],
            prompt: PromptArg::Typed,
            end_of_options: false,
        },
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LaunchInput {
    pub readiness: Option<ProgramReadiness>,
    pub submit_key: SubmitKey,
    pub stop_key: Option<StopKey>,
    pub paste_delay_ms: u16,
}

impl From<&ProgramPreset> for LaunchInput {
    fn from(program: &ProgramPreset) -> Self {
        Self {
            readiness: program.readiness,
            submit_key: program.submit_key.unwrap_or_default(),
            stop_key: program.stop_key,
            paste_delay_ms: program.paste_delay_ms.unwrap_or_default(),
        }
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
    pub input: LaunchInput,
}

pub(crate) fn role_program<'a>(
    spec: &AgentSpec,
    manifest: Option<&'a WorkspaceManifest>,
) -> Option<&'a ProgramPreset> {
    let key = spec.role.strip_prefix("template-")?;
    let manifest = manifest?;
    let role = manifest
        .role_templates
        .iter()
        .find(|r| r.role.eq_ignore_ascii_case(key))?;
    manifest.programs.iter().find(|p| p.matches(&role.program))
}

/// Only an explicit template role selects project instructions. Resolve before creating a worktree.
pub(crate) fn role_launch(
    spec: &AgentSpec,
    manifest: Option<&WorkspaceManifest>,
    brief: String,
) -> Result<Option<Launch>, String> {
    let Some(key) = spec.role.strip_prefix("template-") else {
        return Ok(None);
    };
    let builtin = daedalus_proto::programs::RoleTemplate::builtin(key);
    let template = builtin
        .as_ref()
        .or_else(|| {
            manifest?
                .role_templates
                .iter()
                .find(|role| role.role.eq_ignore_ascii_case(key))
        })
        .ok_or_else(|| format!("Unknown role template {key}"))?;
    let programs = manifest.map_or(&[][..], |m| m.programs.as_slice());
    let argv = daedalus_proto::programs::program_argv(programs, &template.program)
        .ok_or_else(|| format!("Unknown program {}", template.program))?;
    let brief = format!(
        "{brief}\n{}\nFirst task: {}",
        template.instructions, template.task
    );
    let program = role_program(spec, manifest);
    let input = program.map(LaunchInput::from).unwrap_or_default();
    if program.is_some_and(ProgramPreset::generic_agent) {
        return Ok(Some(Launch {
            argv,
            preset: "generic",
            typed_brief: Some(brief),
            input,
        }));
    }
    if argv
        .first()
        .and_then(|p| daedalus_proto::agent_launch_preset(p))
        != Some(spec.client.id())
    {
        return Err(format!(
            "Choose the client for {} before starting {}",
            template.program, spec.role
        ));
    }
    let settings = WorkspaceManifest {
        agent_preset: Some(spec.client.id().into()),
        agent_command: Some(argv),
        ..Default::default()
    };
    // Keep instructions and the first task in a single paste after this launch becomes idle.
    Ok(Some(Launch {
        input,
        ..launch(spec, Some(&settings), brief, false)
    }))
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
        .unwrap_or_else(|| {
            daedalus_proto::programs::program_argv(&[], spec.client.id())
                .expect("team client has a program")
        });
    // A line `cmd.exe` parses again carries no text it would read: validation already keeps
    // the model to plain characters, and a model that is not stays off such a line.
    if let Some(model) = spec
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .filter(|m| brief_on_command_line || cmd_inert(m))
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
            if flags.end_of_options {
                argv.push("--".to_owned());
            }
            argv.push(brief);
            None
        }
    };
    Launch {
        argv,
        preset: spec.client.id(),
        typed_brief,
        input: LaunchInput::default(),
    }
}

/// Programs that parse the rest of their command line again, as a shell would: anything after
/// them can chain, redirect or expand.
const REPARSING_WRAPPERS: [&str; 3] = ["cmd", "powershell", "pwsh"];

/// Whether the command line of `argv` is parsed again on Windows, so a brief cannot travel on it
/// as one argument. Only a real executable started directly takes it as written. `cmd.exe`
/// re-parses the line of a `.bat` or `.cmd` shim, a wrapper such as `cmd /c claude` or
/// PowerShell parses its arguments again, and a script runs through a host that does. A program
/// with a `PATHEXT` extension is judged by it; any other name, dotted ones such as `claude-1.2`
/// included, by its first `PATH` hit in `PATHEXT` order. A program that cannot be found counts as
/// parsed again.
pub(crate) fn reparses_command_line(
    argv: &[String],
    path: Option<&OsStr>,
    pathext: Option<&str>,
) -> bool {
    let Some(program) = argv.first() else {
        return true;
    };
    let pathext = pathext.unwrap_or(".COM;.EXE;.BAT;.CMD");
    let extensions: Vec<&str> = pathext.split(';').filter(|ext| !ext.is_empty()).collect();
    // Windows names are case-insensitive, and either slash separates a directory.
    let file = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    let direct = |file: &str| file.ends_with(".exe") || file.ends_with(".com");
    let stem = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".com"))
        .unwrap_or(&file);
    if REPARSING_WRAPPERS.contains(&stem) {
        return true;
    }
    let listed = |file: &str| {
        extensions
            .iter()
            .any(|ext| file.ends_with(&ext.to_ascii_lowercase()))
    };
    if listed(&file) || direct(&file) {
        return !direct(&file);
    }
    let Some(path) = path else {
        return true;
    };
    for dir in std::env::split_paths(path) {
        for ext in &extensions {
            // Other systems than Windows get both spellings.
            for ext in [(*ext).to_owned(), ext.to_ascii_lowercase()] {
                let candidate = format!("{program}{ext}");
                if dir.join(&candidate).is_file() {
                    return !direct(&candidate.to_ascii_lowercase());
                }
            }
        }
    }
    true
}

/// Characters `cmd.exe` gives a meaning on a command line: they chain, pipe, redirect, escape,
/// expand variables, quote or group.
const CMD_SPECIAL: [char; 10] = ['&', '|', '<', '>', '^', '%', '"', '!', '(', ')'];

/// Whether `text` passes through a `cmd.exe` command line as itself.
pub(crate) fn cmd_inert(text: &str) -> bool {
    !text.contains(CMD_SPECIAL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_bus::brief::{Roster, RosterMember, brief_for};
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
    fn role_program_preserves_argv_and_queues_one_combined_first_task() {
        let manifest = crate::manifest::parse_project_manifest(
            r#"
[[programs]]
id = "review"
aliases = ["local"]
icon = "R"
argv = ["codex", "--profile", "two words"]
[[role_templates]]
role = "inspect"
program = "local"
instructions = "Read the tests."
task = "Report gaps."
"#,
        )
        .unwrap()
        .workspace_manifest;
        let mut agent = spec(
            AgentClient::Codex,
            Some("model"),
            Permissions::ClientDefault,
        );
        assert_eq!(role_launch(&agent, Some(&manifest), BRIEF.into()), Ok(None));
        agent.role = "template-review".into();
        assert!(
            role_launch(&agent, None, BRIEF.into())
                .unwrap()
                .unwrap()
                .typed_brief
                .unwrap()
                .contains("Check the current diff")
        );
        agent.role = "template-inspect".into();
        let plan = role_launch(&agent, Some(&manifest), BRIEF.into())
            .unwrap()
            .unwrap();
        assert_eq!(
            plan.argv,
            ["codex", "--profile", "two words", "--model", "model"]
        );
        assert_eq!(
            plan.typed_brief.unwrap(),
            format!("{BRIEF}\nRead the tests.\nFirst task: Report gaps.")
        );
        agent.client = AgentClient::Claude;
        assert!(role_launch(&agent, Some(&manifest), BRIEF.into()).is_err());
        assert!(role_launch(&agent, None, BRIEF.into()).is_err());
    }

    #[test]
    fn template_ready_once_generic_program_uses_only_saved_arguments() {
        let source = r#"
[[programs]]
id = "review"
icon = "R"
argv = ["local-agent", "--profile", "two words"]
readiness = "status"
submit_key = "ctrl-j"
stop_key = "ctrl-c"
paste_delay_ms = 5000
[[role_templates]]
role = "inspect"
program = "review"
instructions = "Read the tests."
task = "Report gaps."
"#;
        let parse = crate::manifest::parse_project_manifest;
        let manifest = parse(source).unwrap().workspace_manifest;
        let mut agent = spec(AgentClient::Claude, Some("opus"), Permissions::AutoApprove);
        agent.role = "template-inspect".into();
        let plan = role_launch(&agent, Some(&manifest), BRIEF.into())
            .unwrap()
            .unwrap();
        assert_eq!(plan.argv, ["local-agent", "--profile", "two words"]);
        assert_eq!(plan.preset, "generic");
        assert_eq!(plan.input.readiness, Some(ProgramReadiness::Status));
        assert_eq!(plan.input.submit_key, SubmitKey::CtrlJ);
        assert_eq!(plan.input.stop_key, Some(StopKey::CtrlC));
        assert_eq!(plan.input.paste_delay_ms, 5000);
        assert_eq!(
            plan.typed_brief.unwrap(),
            format!("{BRIEF}\nRead the tests.\nFirst task: Report gaps.")
        );
        for (old, new) in [
            ("local-agent", "bash"),
            ("5000", "5001"),
            ("ctrl-c", "enter"),
            ("ctrl-j", "escape"),
            ("status", "instant"),
            ("readiness = \"status\"", ""),
        ] {
            assert!(parse(&source.replace(old, new)).is_err(), "{old}");
        }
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
        // Codex ends its options with `--`, so its brief is never read as one.
        assert_eq!(
            argv(&codex),
            ["codex", "--model", "gpt-6.2-sol", "--", BRIEF]
        );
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
        assert_eq!(
            argv(&codex_auto),
            ["codex", "--approve-for-me", "--", BRIEF]
        );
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
    fn a_brief_on_the_command_line_is_never_read_as_an_option() {
        // Codex takes `--`, so even a dash-led brief reaches it unchanged.
        let codex = spec(AgentClient::Codex, None, Permissions::ClientDefault);
        assert_eq!(
            launch(&codex, None, "--help me".into(), true).argv,
            ["codex", "--", "--help me"]
        );
        // Claude is not confirmed to take `--`: its brief goes bare, and every brief starts
        // with the fixed "[daedalus]" prefix, whatever the agent, role, model or goal.
        let roster = Roster {
            lead: Some("-lead".into()),
            members: vec![RosterMember {
                name: "-x".into(),
                client: Some("claude".into()),
                model: Some("-m".into()),
            }],
            goal: Some("--goal".into()),
            extra_agents: 1,
        };
        for name in ["-x", "-lead", "--help"] {
            let brief = brief_for(&roster, name);
            assert!(brief.starts_with("[daedalus] "), "{brief}");
            for client in [AgentClient::Claude, AgentClient::Codex] {
                let launched = launch(
                    &spec(client, None, Permissions::ClientDefault),
                    None,
                    brief.clone(),
                    true,
                );
                assert_eq!(launched.argv.last(), Some(&brief));
            }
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

    /// A PATH of one directory holding `files`.
    fn path_with(files: &[&str]) -> (tempfile::TempDir, std::ffi::OsString) {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        let path = std::env::join_paths([dir.path()]).unwrap();
        (dir, path)
    }

    fn reparses(argv: &[&str], path: Option<&OsStr>) -> bool {
        let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_owned()).collect();
        reparses_command_line(&argv, path, None)
    }

    #[test]
    fn a_windows_cmd_shim_gets_the_brief_typed_instead() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(a.path().join("codex.cmd"), "").unwrap();
        std::fs::write(b.path().join("codex.exe"), "").unwrap();
        let cmd_first = std::env::join_paths([a.path(), b.path()]).unwrap();
        let exe_first = std::env::join_paths([b.path(), a.path()]).unwrap();
        assert!(reparses(&["codex"], Some(&cmd_first)));
        assert!(!reparses(&["codex"], Some(&exe_first)));
        assert!(!reparses(&["claude.exe"], Some(&cmd_first)));
        assert!(reparses(&["agy.bat"], None));
        assert!(reparses(&["agy.CMD"], None));

        let codex = spec(AgentClient::Codex, Some("m"), Permissions::ClientDefault);
        let typed = launch(&codex, None, BRIEF.into(), false);
        assert_eq!(typed.argv, ["codex", "--model", "m"]);
        assert_eq!(typed.typed_brief.as_deref(), Some(BRIEF));
    }

    #[test]
    fn a_wrapper_that_parses_its_arguments_again_gets_the_brief_typed() {
        let (_dir, path) = path_with(&["cmd.exe", "powershell.exe", "pwsh.exe", "claude.exe"]);
        for argv in [
            &["cmd", "/c", "claude"][..],
            &["cmd.exe", "/c", "claude"],
            &["CMD.EXE", "/C", "claude"],
            &[r"C:\Windows\System32\cmd.exe", "/c", "claude"],
            &["powershell", "-Command", "claude"],
            &["pwsh.exe", "-c", "claude"],
        ] {
            assert!(reparses(argv, Some(&path)), "{argv:?}");
        }
        assert!(!reparses(&["claude"], Some(&path)));
        assert!(!reparses(&["claude", "--fast"], Some(&path)));
    }

    #[test]
    fn a_dotted_program_name_is_looked_up_rather_than_judged_by_its_dot() {
        let (_shim, shim_path) = path_with(&["claude-1.2.cmd"]);
        assert!(reparses(&["claude-1.2"], Some(&shim_path)));
        let (_exe, exe_path) = path_with(&["claude-1.2.exe"]);
        assert!(!reparses(&["claude-1.2"], Some(&exe_path)));
        // A script PATHEXT runs through a host that parses the line again.
        let (_script, script_path) = path_with(&["claude.ps1"]);
        let argv = vec!["claude".to_owned()];
        assert!(reparses_command_line(
            &argv,
            Some(&script_path),
            Some(".COM;.EXE;.BAT;.CMD;.PS1")
        ));
        assert!(!reparses(&["claude.COM"], None));
    }

    #[test]
    fn a_program_that_cannot_be_found_gets_the_brief_typed() {
        // Only a real executable is known to take the brief as one argument.
        assert!(reparses(&["codex"], None));
        let (_empty, empty) = path_with(&[]);
        assert!(reparses(&["codex"], Some(&empty)));
        assert!(reparses(&[], None));
    }

    #[test]
    fn cmd_special_characters_are_told_apart_from_plain_text() {
        for text in [
            "a&b", "a|b", "a<b", "a>b", "a^b", "%PATH%", "a\"b", "!x!", "(a)",
        ] {
            assert!(!cmd_inert(text), "{text}");
        }
        for text in ["opus", "gpt-6.2-sol", "anthropic/claude:opus@v1+x[1m]", ""] {
            assert!(cmd_inert(text), "{text}");
        }
    }

    #[test]
    fn a_line_cmd_parses_again_carries_no_cmd_special_characters() {
        // The model is the one free text left on such a line. Validation already limits it to
        // inert characters; the launch drops one that is not, rather than let cmd.exe read it.
        let unsafe_model = spec(
            AgentClient::Claude,
            Some("opus&calc"),
            Permissions::ClientDefault,
        );
        let typed = launch(
            &unsafe_model,
            None,
            "[daedalus] a & b | c > d %X%".into(),
            false,
        );
        assert_eq!(typed.argv, ["claude"]);
        assert!(typed.argv.iter().all(|arg| cmd_inert(arg)));
        assert_eq!(
            typed.typed_brief.as_deref(),
            Some("[daedalus] a & b | c > d %X%")
        );
        // A direct executable takes both as they are: no cmd.exe reads its line.
        assert_eq!(
            launch(&unsafe_model, None, BRIEF.into(), true).argv,
            ["claude", "--model", "opus&calc", BRIEF]
        );
    }
}
