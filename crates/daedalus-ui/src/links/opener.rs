use super::{DetectedLink, is_safe_http_url};
use std::path::Path;
use std::process::{Command, Stdio};

/// The operating system whose opener and command-line conventions apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    MacOs,
    Windows,
    /// Linux, the BSDs and any other target: `xdg-open` and POSIX-style backslash escapes.
    Other,
}

impl HostOs {
    /// The OS this binary was compiled for.
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Other
        }
    }
}

/// Splits an editor command template into argv tokens respecting single/double quotes and
/// (on non-Windows targets) backslash escapes without invoking a shell.
pub(super) fn split_command_tokens_for_os(input: &str, os: HostOs) -> Vec<String> {
    let is_windows = os == HostOs::Windows;
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    if let Some(&next) = chars.peek()
                        && (next == '"' || (!is_windows && next == '\\'))
                    {
                        current.push(chars.next().unwrap());
                    } else {
                        current.push(ch);
                    }
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_token = true;
                }
                '\\' if !is_windows => {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    current.push(ch);
                    in_token = true;
                }
            },
            Some(_) => unreachable!(),
        }
    }

    if in_token {
        tokens.push(current);
    }

    tokens
}

/// Returns the platform's default system opener binary
/// (`open` on macOS, `explorer.exe` on Windows, `xdg-open` elsewhere).
pub fn default_system_opener_for_os(os: HostOs) -> &'static str {
    match os {
        HostOs::MacOs => "open",
        HostOs::Windows => "explorer.exe",
        HostOs::Other => "xdg-open",
    }
}

/// The invocation that opens `url` in the default browser.
///
/// On Windows `explorer.exe` opens a URL with a query string as a folder window, so the URL goes
/// to the shell's protocol handler instead, which starts the default browser.
fn url_open_command(url: &str, os: HostOs) -> (String, Vec<String>) {
    match os {
        HostOs::Windows => (
            "rundll32.exe".to_string(),
            vec!["url.dll,FileProtocolHandler".to_string(), url.to_string()],
        ),
        HostOs::MacOs | HostOs::Other => (
            default_system_opener_for_os(os).to_string(),
            vec![url.to_string()],
        ),
    }
}

pub(super) fn build_open_command_with_env(
    link: &DetectedLink,
    editor: Option<&str>,
    visual_env: Option<&str>,
    editor_env: Option<&str>,
    os: HostOs,
) -> Option<(String, Vec<String>)> {
    let system_opener = default_system_opener_for_os(os);
    match link {
        DetectedLink::Url(url) => {
            if !is_safe_http_url(url) {
                return None;
            }
            Some(url_open_command(url, os))
        }
        DetectedLink::File { path, line, col } => {
            let path_str = path.to_string_lossy().into_owned();
            let Some(editor_cmd) = choose_editor(editor, visual_env, editor_env) else {
                return Some((system_opener.to_string(), vec![path_str]));
            };

            let tokens = split_command_tokens_for_os(editor_cmd, os);
            let Some((program, rest)) = tokens.split_first() else {
                return Some((system_opener.to_string(), vec![path_str]));
            };

            let has_placeholders = rest
                .iter()
                .any(|t| t.contains("{path}") || t.contains("{line}") || t.contains("{col}"));
            if has_placeholders {
                let args = substitute_placeholders(rest, path_str, *line, *col);
                return Some((program.clone(), args));
            }

            let mut args = rest.to_vec();
            let basename = editor_basename(program, os);
            args.extend(editor_goto_args(&basename, path_str, *line, *col));
            Some((program.clone(), args))
        }
    }
}

/// The first non-blank editor command among the configured editor, `$VISUAL` and `$EDITOR`.
fn choose_editor<'a>(
    editor: Option<&'a str>,
    visual_env: Option<&'a str>,
    editor_env: Option<&'a str>,
) -> Option<&'a str> {
    [editor, visual_env, editor_env]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())
}

/// Replaces `{path}`, `{line}` and `{col}` in each template argument (line and column
/// default to 1), appending the path when no argument mentions `{path}`.
fn substitute_placeholders(
    rest: &[String],
    path_str: String,
    line: Option<u32>,
    col: Option<u32>,
) -> Vec<String> {
    let line_str = line.unwrap_or(1).to_string();
    let col_str = col.unwrap_or(1).to_string();
    let mut had_path = false;
    let mut args = Vec::with_capacity(rest.len() + 1);
    for arg in rest {
        if arg.contains("{path}") {
            had_path = true;
        }
        let substituted = arg
            .replace("{line}", &line_str)
            .replace("{col}", &col_str)
            .replace("{path}", &path_str);
        args.push(substituted);
    }
    if !had_path {
        args.push(path_str);
    }
    args
}

/// The lower-cased file name of `program` without a Windows `.exe`/`.cmd`/`.bat` suffix.
fn editor_basename(program: &str, os: HostOs) -> String {
    let raw_name = if os == HostOs::Windows {
        program.rsplit(['/', '\\']).next()
    } else {
        Path::new(program).file_name().and_then(|n| n.to_str())
    };
    let basename = raw_name.unwrap_or(program).to_ascii_lowercase();
    basename
        .strip_suffix(".exe")
        .or_else(|| basename.strip_suffix(".cmd"))
        .or_else(|| basename.strip_suffix(".bat"))
        .unwrap_or(&basename)
        .to_string()
}

/// The trailing arguments that open `path` at `line`/`col` in a known editor.
fn editor_goto_args(
    basename: &str,
    path_str: String,
    line: Option<u32>,
    col: Option<u32>,
) -> Vec<String> {
    match basename {
        "code" | "code-insiders" | "codium" | "cursor" | "windsurf" => match line {
            Some(l) => vec!["--goto".to_string(), path_line_col(&path_str, l, col)],
            None => vec![path_str],
        },
        "hx" | "helix" | "zed" | "subl" | "sublime_text" => match line {
            Some(l) => vec![path_line_col(&path_str, l, col)],
            None => vec![path_str],
        },
        "nvim" | "vim" | "vi" | "nano" | "emacs" | "emacsclient" | "kate" => match line {
            Some(l) => vec![format!("+{l}"), path_str],
            None => vec![path_str],
        },
        _ => vec![path_str],
    }
}

/// `path:line`, or `path:line:col` when a column is known.
fn path_line_col(path_str: &str, line: u32, col: Option<u32>) -> String {
    let mut target = format!("{path_str}:{line}");
    if let Some(c) = col {
        target.push_str(&format!(":{c}"));
    }
    target
}

/// Builds the `(program, argv)` invocation for opening `link` without invoking a shell.
///
/// Uses `editor`, falling back to `$VISUAL`, `$EDITOR`, and finally the platform opener
/// (`open` on macOS, `explorer.exe` on Windows, `xdg-open` elsewhere).
pub fn build_open_command(
    link: &DetectedLink,
    editor: Option<&str>,
) -> Option<(String, Vec<String>)> {
    let visual_env = std::env::var("VISUAL").ok();
    let editor_env = std::env::var("EDITOR").ok();
    build_open_command_with_env(
        link,
        editor,
        visual_env.as_deref(),
        editor_env.as_deref(),
        HostOs::current(),
    )
}

/// Spawns the external opener (`open` on macOS, `explorer.exe` on Windows, `xdg-open` on Linux,
/// or configured editor) for `link` directly via `Command::new(program).args(args)` without shell
/// interpolation.
pub fn open_link(link: &DetectedLink, editor: Option<&str>) -> std::io::Result<()> {
    let Some((program, args)) = build_open_command(link, editor) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unsupported link target",
        ));
    };

    Command::new(&program)
        .args(&args)
        .env_remove("DAEDALUS_AUTH_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    Ok(())
}
