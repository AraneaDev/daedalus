mod launch;

use std::collections::HashMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const BASH_INIT_SCRIPT: &str = include_str!("shell_integration/bash-init.bash");

const ZSH_INIT_SCRIPT: &str = include_str!("shell_integration/zshrc");

const FISH_INIT_SCRIPT: &str = include_str!("shell_integration/daedalus.fish");

const POWERSHELL_INIT_SCRIPT: &str = include_str!("shell_integration/daedalus.ps1");

#[derive(Debug, Clone)]
pub struct ShellIntegration {
    shell_dir: PathBuf,
    bash_rc: PathBuf,
    zsh_dir: PathBuf,
    powershell_script: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellLaunchSpec {
    pub direct: bool,
    pub program: String,
    pub args: Vec<String>,
    pub extra_env: HashMap<String, String>,
}

impl ShellIntegration {
    #[cfg(test)]
    pub fn prepare(runtime_dir: &Path) -> std::io::Result<Self> {
        Self::prepare_with_state_path(runtime_dir, None)
    }

    pub(crate) fn prepare_with_state_path(
        runtime_dir: &Path,
        state: Option<&Path>,
    ) -> std::io::Result<Self> {
        let shell_dir = runtime_dir.join("shell");
        let zsh_dir = shell_dir.join("zsh");
        let fish_dir = shell_dir.join("fish");
        let fish_vendor_dir = fish_dir.join("vendor_conf.d");
        let powershell_dir = shell_dir.join("powershell");
        fs::create_dir_all(&zsh_dir)?;
        fs::create_dir_all(&fish_vendor_dir)?;
        fs::create_dir_all(&powershell_dir)?;
        let bash_rc = shell_dir.join("bash-init.sh");
        let powershell_script = powershell_dir.join("daedalus.ps1");
        let assets = [
            (&bash_rc, BASH_INIT_SCRIPT),
            (&zsh_dir.join(".zshrc"), ZSH_INIT_SCRIPT),
            (&fish_vendor_dir.join("daedalus.fish"), FISH_INIT_SCRIPT),
            (&powershell_script, POWERSHELL_INIT_SCRIPT),
        ];
        if state.is_some_and(|state| {
            assets
                .iter()
                .any(|(path, _)| crate::persistence::same_file_destination(path, state, true))
        }) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Choose a state file path distinct from the generated shell assets.",
            ));
        }
        for (path, _) in &assets {
            match fs::metadata(path) {
                Ok(metadata) if !metadata.is_file() => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        format!("Generated shell asset path is occupied: {}", path.display()),
                    ));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        #[cfg(unix)]
        {
            fs::set_permissions(&shell_dir, fs::Permissions::from_mode(0o700))?;
            fs::set_permissions(&zsh_dir, fs::Permissions::from_mode(0o700))?;
            fs::set_permissions(&fish_dir, fs::Permissions::from_mode(0o700))?;
            fs::set_permissions(&fish_vendor_dir, fs::Permissions::from_mode(0o700))?;
            fs::set_permissions(&powershell_dir, fs::Permissions::from_mode(0o700))?;
        }

        for (path, contents) in assets {
            crate::persistence::write_bytes_atomic(path, contents.as_bytes())?;
        }

        Ok(Self {
            shell_dir,
            bash_rc,
            zsh_dir,
            powershell_script,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch::{build_fish_xdg_data_dirs, resolve_windows_default_shell};
    use tempfile::TempDir;

    #[cfg(unix)]
    #[test]
    fn shell_assets_preserve_a_configured_state_alias() {
        let dir = TempDir::new().unwrap();
        let shell = dir.path().join("shell");
        fs::create_dir(&shell).unwrap();
        let asset = shell.join("bash-init.sh");
        fs::write(&asset, "previous state").unwrap();
        let state = dir.path().join("state.json");
        std::os::unix::fs::symlink(&asset, &state).unwrap();

        assert_eq!(
            ShellIntegration::prepare_with_state_path(dir.path(), Some(&state))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidInput,
        );
        assert_eq!(fs::read_to_string(&state).unwrap(), "previous state");
    }

    #[cfg(unix)]
    #[test]
    fn shell_assets_do_not_create_the_target_of_a_dangling_state_alias() {
        let dir = TempDir::new().unwrap();
        let state = dir.path().join("state.json");
        std::os::unix::fs::symlink("shell/bash-init.sh", &state).unwrap();

        assert_eq!(
            ShellIntegration::prepare_with_state_path(dir.path(), Some(&state))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidInput,
        );
        assert!(!dir.path().join("shell/bash-init.sh").exists());
    }

    #[cfg(unix)]
    #[test]
    fn shell_asset_setup_preserves_a_socket_at_an_old_custom_endpoint() {
        for use_alias in [false, true] {
            let dir = TempDir::new().unwrap();
            let shell = dir.path().join("shell");
            fs::create_dir(&shell).unwrap();
            let asset = shell.join("bash-init.sh");
            let endpoint = if use_alias {
                let endpoint = dir.path().join("events.sock");
                std::os::unix::fs::symlink(&endpoint, &asset).unwrap();
                endpoint
            } else {
                asset.clone()
            };
            let _listener = std::os::unix::net::UnixListener::bind(&endpoint).unwrap();

            assert_eq!(
                ShellIntegration::prepare(dir.path()).unwrap_err().kind(),
                std::io::ErrorKind::AlreadyExists,
            );
            assert!(std::os::unix::net::UnixStream::connect(&asset).is_ok());
            assert!(!shell.join("zsh/.zshrc").exists());
        }
    }

    #[test]
    fn prepares_scripts_and_builds_specs_for_bash_zsh_and_direct_agents() {
        let dir = TempDir::new().unwrap();
        let integration = ShellIntegration::prepare(dir.path()).unwrap();

        let bash = integration.build_launch_spec(None, Some("/bin/bash"));
        assert_eq!(bash.program, "/bin/bash");
        assert_eq!(bash.args[0], "--rcfile");
        assert!(Path::new(&bash.args[1]).exists());

        let zsh = integration.build_launch_spec(None, Some("/usr/bin/zsh"));
        assert_eq!(zsh.program, "/usr/bin/zsh");
        assert_eq!(zsh.args, vec!["-i"]);
        assert!(
            Path::new(zsh.extra_env.get("ZDOTDIR").unwrap())
                .join(".zshrc")
                .exists()
        );

        let fish = integration.build_launch_spec(None, Some("/usr/bin/fish"));
        assert_eq!(fish.program, "/usr/bin/fish");
        assert_eq!(fish.args, vec!["-i"]);
        let xdg_data_dirs = fish.extra_env.get("XDG_DATA_DIRS").unwrap();
        let expected_shell_dir = dir.path().join("shell");
        assert!(
            xdg_data_dirs.starts_with(&format!("{}:", expected_shell_dir.display())),
            "unexpected XDG_DATA_DIRS: {xdg_data_dirs}"
        );
        let fish_script_path = expected_shell_dir
            .join("fish")
            .join("vendor_conf.d")
            .join("daedalus.fish");
        assert!(fish_script_path.is_file());
        let fish_script = fs::read_to_string(&fish_script_path).unwrap();
        assert!(fish_script.contains("133;A"));
        assert!(fish_script.contains("133;B"));
        assert!(fish_script.contains("133;C"));
        assert!(fish_script.contains("133;D;%d"));
        assert!(fish_script.contains("7;file://"));
        assert!(fish_script.contains("fish_preexec"));
        assert!(fish_script.contains("fish_postexec"));
        assert!(fish_script.contains("fish_prompt"));

        let agy = integration
            .build_launch_spec(Some(&["agy".to_string(), "--version".to_string()]), None);
        assert_eq!(agy.program, "agy");
        assert_eq!(agy.args, vec!["--version"]);
        assert!(agy.extra_env.is_empty());
    }

    #[test]
    fn fish_xdg_data_dirs_prepends_or_uses_standard_fallback() {
        let shell_dir = Path::new("/run/user/1000/daedalus/shell");
        assert_eq!(
            build_fish_xdg_data_dirs(shell_dir, Some("/custom/share:/usr/share")),
            "/run/user/1000/daedalus/shell:/custom/share:/usr/share"
        );
        assert_eq!(
            build_fish_xdg_data_dirs(shell_dir, Some("")),
            "/run/user/1000/daedalus/shell:/usr/local/share:/usr/share"
        );
        assert_eq!(
            build_fish_xdg_data_dirs(shell_dir, None),
            "/run/user/1000/daedalus/shell:/usr/local/share:/usr/share"
        );
    }

    #[test]
    fn powershell_path_encoding_preserves_unc_and_local_roots() {
        let dir = TempDir::new().unwrap();
        let integration = ShellIntegration::prepare(dir.path()).unwrap();
        let mut command =
            std::process::Command::new(if cfg!(windows) { "powershell" } else { "pwsh" });
        if cfg!(windows) {
            command.args(["-ExecutionPolicy", "Bypass"]);
        }
        let output = command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                r#"
. $env:DAEDALUS_TEST_POWERSHELL_SCRIPT
$ErrorActionPreference = 'Stop'
foreach ($path in @('\\server\share name\literal%20;é', 'C:\Users\Résumé folder', '/tmp/literal%20;é')) {
    Write-Output ("file://prompt-host" + (__daedalus_ps_encode_path $path))
}
"#,
            ])
            .env("DAEDALUS_TEST_POWERSHELL_SCRIPT", &integration.powershell_script)
            .output();
        let output = match output {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            output => output.unwrap(),
        };
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .collect::<Vec<_>>(),
            [
                "file://prompt-host//server/share%20name/literal%2520%3B%C3%A9",
                "file://prompt-host/C:/Users/R%C3%A9sum%C3%A9%20folder",
                "file://prompt-host/tmp/literal%2520%3B%C3%A9",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn powershell_prompt_attributes_only_current_native_exit_codes() {
        let dir = TempDir::new().unwrap();
        let integration = ShellIntegration::prepare(dir.path()).unwrap();
        let output = std::process::Command::new("pwsh")
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                r#"
. $env:DAEDALUS_TEST_POWERSHELL_SCRIPT
$ErrorActionPreference = 'Stop'
prompt | Out-Null
& '/bin/sh' -c 'exit 7'
prompt | Out-Null
& '/bin/sh' -c 'exit 7'
prompt | Out-Null
Get-Item -LiteralPath $env:DAEDALUS_TEST_MISSING -ErrorAction SilentlyContinue
prompt | Out-Null
[Console]::WriteLine("LASTEXITCODE=$global:LASTEXITCODE")
"#,
            ])
            .env(
                "DAEDALUS_TEST_POWERSHELL_SCRIPT",
                &integration.powershell_script,
            )
            .env("DAEDALUS_TEST_MISSING", dir.path().join("missing"))
            .output();
        let output = match output {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            output => output.unwrap(),
        };
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Without a command history, only a changed native exit code can be attributed.
        let statuses: Vec<_> = stdout
            .match_indices("\x1b]133;D;")
            .map(|(index, _)| {
                stdout[index + "\x1b]133;D;".len()..]
                    .split('\x07')
                    .next()
                    .unwrap()
            })
            .collect();
        assert_eq!(statuses, ["7", "1", "1"], "{stdout:?}");
        assert!(stdout.contains("LASTEXITCODE=7"));
    }

    #[cfg(unix)]
    #[test]
    fn powershell_interactive_prompt_distinguishes_repeated_native_and_cmdlet_failures() {
        use daedalus_vt::SemanticEvent::CommandFinished;
        let Ok(shell) = std::process::Command::new("pwsh").arg("--version").output() else {
            return;
        };
        assert!(shell.status.success());

        const PROMPT_END: &[u8] = b"\x1b]133;B\x07";
        let ShellRun { events, .. } = run_interactive_shell(
            "pwsh",
            "",
            &[
                (&[PROMPT_END], b"& '/bin/sh' -c 'exit 7'\r"),
                (&[PROMPT_END], b"& '/bin/sh' -c 'exit 7'\r"),
                (
                    &[PROMPT_END],
                    b"Get-Item -LiteralPath './missing' -ErrorAction SilentlyContinue\r",
                ),
                (&[PROMPT_END], b"& '/bin/sh' (throw 'before executing')\r"),
                (
                    &[PROMPT_END],
                    b"if ($global:LASTEXITCODE -eq 7) { 'preserved' } else { throw 'changed' }\r",
                ),
                (&[PROMPT_END], b""),
            ],
        );
        let codes = events
            .into_iter()
            .filter_map(|event| match event {
                CommandFinished { exit_code } => Some(exit_code),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(codes, [7, 7, 1, 1, 0]);
    }

    #[test]
    fn prepares_powershell_script_and_builds_launch_specs_for_pwsh_and_powershell() {
        let dir = TempDir::new().unwrap();
        let integration = ShellIntegration::prepare(dir.path()).unwrap();

        let expected_ps1 = dir
            .path()
            .join("shell")
            .join("powershell")
            .join("daedalus.ps1");
        assert!(expected_ps1.is_file());
        let ps1_contents = fs::read_to_string(&expected_ps1).unwrap();
        assert!(ps1_contents.contains("133;A"));
        assert!(ps1_contents.contains("133;B"));
        assert!(ps1_contents.contains("133;C"));
        assert!(ps1_contents.contains("133;D;"));
        assert!(ps1_contents.contains("7;file://"));
        assert!(ps1_contents.contains("PSReadLine"));

        let pwsh_win =
            integration.build_launch_spec(None, Some(r"C:\Program Files\PowerShell\7\pwsh.exe"));
        assert_eq!(pwsh_win.program, r"C:\Program Files\PowerShell\7\pwsh.exe");
        assert_eq!(
            pwsh_win.args,
            vec![
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-NoLogo".to_string(),
                "-NoExit".to_string(),
                "-File".to_string(),
                expected_ps1.to_string_lossy().into_owned(),
            ]
        );
        assert!(pwsh_win.extra_env.is_empty());

        let powershell_exe = integration.build_launch_spec(None, Some("PowerShell.EXE"));
        assert_eq!(powershell_exe.program, "PowerShell.EXE");
        assert_eq!(
            powershell_exe.args,
            vec![
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-NoLogo".to_string(),
                "-NoExit".to_string(),
                "-File".to_string(),
                expected_ps1.to_string_lossy().into_owned(),
            ]
        );

        let pwsh_unix = integration.build_launch_spec(None, Some("/usr/bin/pwsh"));
        assert_eq!(pwsh_unix.program, "/usr/bin/pwsh");
        assert!(pwsh_unix.args.ends_with(&[
            "-NoLogo".to_string(),
            "-NoExit".to_string(),
            "-File".to_string(),
            expected_ps1.to_string_lossy().into_owned(),
        ]));
    }

    #[test]
    fn windows_default_shell_prefers_pwsh_then_powershell_then_comspec() {
        let dir = TempDir::new().unwrap();
        let empty_dir = dir.path().join("empty");
        fs::create_dir_all(&empty_dir).unwrap();

        assert_eq!(
            resolve_windows_default_shell(
                Some(r"C:\Program Files\Git\bin\bash.exe"),
                Some(r"C:\Windows\System32\cmd.exe"),
                Some(empty_dir.as_os_str()),
            ),
            r"C:\Program Files\Git\bin\bash.exe"
        );
        assert_eq!(
            resolve_windows_default_shell(
                None,
                Some(r"C:\Windows\System32\cmd.exe"),
                Some(empty_dir.as_os_str()),
            ),
            r"C:\Windows\System32\cmd.exe"
        );
        assert_eq!(
            resolve_windows_default_shell(None, Some(""), Some(empty_dir.as_os_str())),
            "powershell.exe"
        );

        let ps_dir = dir.path().join("ps");
        fs::create_dir_all(&ps_dir).unwrap();
        fs::write(ps_dir.join("powershell.exe"), b"").unwrap();
        assert_eq!(
            resolve_windows_default_shell(
                None,
                Some(r"C:\Windows\System32\cmd.exe"),
                Some(ps_dir.as_os_str()),
            ),
            ps_dir.join("powershell.exe").to_string_lossy()
        );

        fs::write(ps_dir.join("pwsh.exe"), b"").unwrap();
        assert_eq!(
            resolve_windows_default_shell(
                None,
                Some(r"C:\Windows\System32\cmd.exe"),
                Some(ps_dir.as_os_str()),
            ),
            ps_dir.join("pwsh.exe").to_string_lossy()
        );
    }

    #[cfg(unix)]
    fn assert_shell_cwd_reports_uri(shell: &str, args: &[&str], script: &str) {
        use daedalus_vt::{SemanticEvent, VtConfig, create_vt_engine};
        use std::process::Command;

        match Command::new(shell).arg("--version").output() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            result => assert!(result.unwrap().status.success()),
        }

        let temp = TempDir::new().unwrap();
        let integration = temp.path().join("integration");
        fs::write(&integration, script).unwrap();
        for name in ["ordinary", "literal%20; space 雪\nnext"] {
            let cwd = temp.path().join(name);
            fs::create_dir(&cwd).unwrap();
            let cwd = cwd.canonicalize().unwrap();
            let output = Command::new(shell)
                .args(args)
                .current_dir(&cwd)
                .env("DAEDALUS_TEST_SCRIPT", &integration)
                .env("DAEDALUS_ORIG_ZDOTDIR", temp.path())
                .env("HOME", temp.path())
                .env("TERM", "xterm")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{shell} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let mut vt = create_vt_engine(VtConfig::default());
            let events = vt.feed(&output.stdout);
            assert!(
                events.iter().any(
                    |event| matches!(event, SemanticEvent::CwdChanged { path, .. } if path == &cwd)
                ),
                "{shell} did not report {cwd:?}: {events:?}"
            );
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, SemanticEvent::CommandExecuted))
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn zsh_osc7_round_trips_literal_path_bytes() {
        assert_shell_cwd_reports_uri(
            "zsh",
            &[
                "-fc",
                r#"source "$DAEDALUS_TEST_SCRIPT" && __daedalus_precmd && __daedalus_preexec"#,
            ],
            ZSH_INIT_SCRIPT,
        );
    }

    #[cfg(unix)]
    #[test]
    fn fish_osc7_round_trips_literal_path_bytes() {
        assert_shell_cwd_reports_uri(
            "fish",
            &[
                "--no-config",
                "-ic",
                r#"source "$DAEDALUS_TEST_SCRIPT"; and emit fish_prompt; and emit fish_preexec"#,
            ],
            FISH_INIT_SCRIPT,
        );
    }

    #[cfg(unix)]
    const CWD_OSC: &[u8] = b"\x1b]7;";

    #[cfg(unix)]
    type ShellStep = (&'static [&'static [u8]], &'static [u8]);

    #[cfg(unix)]
    struct ShellRun {
        events: Vec<daedalus_vt::SemanticEvent>,
        cwd: PathBuf,
        output: String,
        debug_log: String,
    }

    #[cfg(unix)]
    fn run_bash_with_bashrc(bashrc_contents: &str) -> ShellRun {
        run_interactive_shell(
            "/bin/bash",
            bashrc_contents,
            &[(&[CWD_OSC], b"echo hello_prompt_cmd\n"), (&[CWD_OSC], b"")],
        )
    }

    #[cfg(unix)]
    fn run_interactive_shell(shell: &str, rc: &str, steps: &[ShellStep]) -> ShellRun {
        use daedalus_vt::{VtConfig, create_vt_engine};
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        use std::io::{Read, Write};
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let dir = TempDir::new().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let fake_home = dir.path().join("home");
        fs::create_dir_all(&fake_home).unwrap();
        fs::write(fake_home.join(".hushlogin"), "").unwrap();
        let is_zsh = shell.ends_with("zsh");
        fs::write(
            fake_home.join(if is_zsh { ".zshrc" } else { ".bashrc" }),
            rc,
        )
        .unwrap();

        let integration = ShellIntegration::prepare(dir.path()).unwrap();
        let mut launch = integration.build_launch_spec(None, Some(shell));
        if is_zsh {
            launch.extra_env.insert(
                "DAEDALUS_ORIG_ZDOTDIR".into(),
                fake_home.to_string_lossy().into_owned(),
            );
        }
        let mut env = HashMap::new();
        env.insert("HOME".to_string(), fake_home.to_string_lossy().into_owned());
        env.insert("PS1".to_string(), "$ ".to_string());

        // Start the shell the way a pane's process does, without the supervisor:
        // the supervisor depends on this module, so the tests stay below it.
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut command = CommandBuilder::new(&launch.program);
        command.args(&launch.args);
        command.cwd(&cwd);
        command.env("TERM", "xterm-256color");
        for (key, value) in env.iter().chain(&launch.extra_env) {
            command.env(key, value);
        }
        let mut child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let mut writer = pair.master.take_writer().unwrap();

        let mut reader = pair.master.try_clone_reader().unwrap();
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });

        let mut vt = create_vt_engine(VtConfig::default());
        let mut all_events = Vec::new();
        let mut output = Vec::new();
        let mut next = 0;
        let mut step_start = 0;

        // Give each expected prompt time to arrive, even on a busy coverage runner.
        let step_timeout = Duration::from_secs(10);
        let mut deadline = Instant::now() + step_timeout;
        while next < steps.len() && Instant::now() < deadline {
            let Ok(chunk) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            else {
                break;
            };
            for event in vt.feed(&chunk) {
                if let daedalus_vt::SemanticEvent::TerminalReply(bytes) = &event {
                    writer.write_all(bytes).unwrap();
                    writer.flush().unwrap();
                }
                all_events.push(event);
            }
            output.extend_from_slice(&chunk);
            let (markers, input) = steps[next];
            if markers.iter().any(|marker| {
                output[step_start..]
                    .windows(marker.len())
                    .any(|window| window == *marker)
            }) {
                if !input.is_empty() {
                    writer.write_all(input).unwrap();
                    writer.flush().unwrap();
                }
                next += 1;
                step_start = output.len();
                deadline = Instant::now() + step_timeout;
            }
        }

        drop(writer);
        drop(pair.master);
        let _ = child.kill();
        let _ = child.wait();
        let output = String::from_utf8_lossy(&output).into_owned();
        assert_eq!(
            next,
            steps.len(),
            "{shell} stopped at step {next}: {output:?}; events: {all_events:?}"
        );
        let debug_log = fs::read_to_string(fake_home.join("debug.log")).unwrap_or_default();
        ShellRun {
            events: all_events,
            cwd,
            output,
            debug_log,
        }
    }

    #[cfg(unix)]
    fn assert_shell_pairs_command_markers(shell: &str, rc: &str) {
        use daedalus_vt::SemanticEvent::{self, CommandExecuted, CommandFinished};

        const PROMPT_END: &[u8] = b"\x1b]133;B\x07";
        const PASTE_ENABLED: &[u8] = b"\x1b[?2004h";
        let mut steps: Vec<ShellStep> = vec![
            (&[PROMPT_END], b"false\n"),
            (&[PROMPT_END], b"\n"),
            (
                &[PROMPT_END],
                b"sh -c 'printf \"\\122\\105\\101\\104\\131\\n\"; exec sleep 15'\n",
            ),
            (&[b"READY\r\n"], b"\x03"),
        ];
        if shell.ends_with("bash") {
            // Readline can redraw before it finishes recovering from an idle interrupt.
            // Send it last and accept either kind of redraw across Bash versions.
            steps.push((&[PROMPT_END], b"\x03"));
            steps.push((&[PROMPT_END, PASTE_ENABLED], b""));
        } else {
            // Queue an edit and ZLE's send-break key together. A readiness
            // widget can acknowledge before it returns, racing with SIGINT.
            steps.push((&[PASTE_ENABLED], b"false\x07"));
            steps.push((&[PROMPT_END], b""));
        }
        let ShellRun {
            events,
            cwd,
            output,
            ..
        } = run_interactive_shell(shell, rc, &steps);
        let commands: Vec<_> = events
            .iter()
            .filter(|event| matches!(event, CommandExecuted | CommandFinished { .. }))
            .collect();
        assert_eq!(
            commands,
            [
                &CommandExecuted,
                &CommandFinished { exit_code: 1 },
                &CommandExecuted,
                &CommandFinished { exit_code: 130 },
            ],
            "{shell} transcript: {output:?}; events: {events:?}"
        );
        let prompts = events
            .iter()
            .filter(|event| matches!(event, SemanticEvent::PromptStart))
            .count();
        let cwd_reports: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                SemanticEvent::CwdChanged { path, .. } => Some(path),
                _ => None,
            })
            .collect();
        // A Readline redraw can reprint PS1's OSC 133 without running the OSC 7
        // prompt hook. Require repeated reports of the actual working directory.
        assert!(
            prompts >= 3 && cwd_reports.len() >= 3 && cwd_reports.iter().all(|path| **path == cwd),
            "{shell} reported {prompts} prompts and cwd {cwd_reports:?}, expected {cwd:?}: {output:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bash_finish_markers_require_an_executed_command() {
        assert_shell_pairs_command_markers("/bin/bash", "bind 'set enable-bracketed-paste on'\n");
    }

    #[cfg(unix)]
    #[test]
    fn zsh_finish_markers_require_an_executed_command() {
        match std::process::Command::new("zsh").arg("--version").output() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            result => assert!(result.unwrap().status.success()),
        }
        assert_shell_pairs_command_markers(
            "zsh",
            r#"
if [[ -n "${DAEDALUS_TEST_ZSH_MODULE_PATH:-}" ]]; then
    module_path=("$DAEDALUS_TEST_ZSH_MODULE_PATH" "$module_path[@]")
fi
zle_bracketed_paste=($'\e[?2004h' $'\e[?2004l')
bindkey -e
bindkey '^G' send-break
"#,
        );
    }

    #[cfg(unix)]
    #[test]
    fn bash_init_keeps_existing_debug_trap_and_reports_cwd() {
        use daedalus_vt::SemanticEvent;

        let ShellRun {
            events, debug_log, ..
        } = run_bash_with_bashrc(
            r#"trap 'printf "%s
" "$BASH_COMMAND" >> "$HOME/debug.log"' DEBUG"#,
        );
        assert!(
            debug_log
                .lines()
                .any(|line| line == "echo hello_prompt_cmd"),
            "the user DEBUG trap missed the command: {debug_log}"
        );
        assert!(
            events
                .iter()
                .filter(|event| matches!(event, SemanticEvent::CwdChanged { .. }))
                .count()
                >= 2
        );
        assert!(
            events
                .iter()
                .all(|event| matches!(event, SemanticEvent::CwdChanged { .. }))
        );
    }

    #[cfg(unix)]
    #[test]
    fn bash_init_preserves_user_prompt_command_without_spurious_preexec() {
        use daedalus_vt::SemanticEvent;

        for bashrc in [
            "__user_prompt_hook() { printf ''; }\nPROMPT_COMMAND='__user_prompt_hook'\n",
            "__user_prompt_hook() { printf ''; }\nPROMPT_COMMAND=('__user_prompt_hook')\n",
        ] {
            let ShellRun { events, .. } = run_bash_with_bashrc(bashrc);
            let first_prompt_idx = events
                .iter()
                .position(|e| matches!(e, SemanticEvent::PromptStart))
                .expect("expected initial PromptStart");
            // No CommandExecuted (133;C) may be emitted during initial PROMPT_COMMAND execution
            assert!(
                !events[..first_prompt_idx]
                    .iter()
                    .any(|e| matches!(e, SemanticEvent::CommandExecuted)),
                "spurious CommandExecuted before first prompt: {events:?}"
            );
            // The real command must emit CommandExecuted and CommandFinished { exit_code: 0 }
            let cmd_exec_idx = events
                .iter()
                .position(|e| matches!(e, SemanticEvent::CommandExecuted))
                .expect("expected CommandExecuted for real command");
            assert!(
                cmd_exec_idx > first_prompt_idx,
                "CommandExecuted should occur after initial prompt: {events:?}"
            );
            assert!(
                events[cmd_exec_idx..]
                    .iter()
                    .any(|e| matches!(e, SemanticEvent::CommandFinished { exit_code: 0 })),
                "expected CommandFinished(0) after CommandExecuted: {events:?}"
            );
        }
    }
}
