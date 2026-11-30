use crate::client::ClientError;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn read_input(path: &Path) -> Result<String, ClientError> {
    if path == Path::new("-") {
        let mut text = String::new();
        std::io::stdin().lock().read_to_string(&mut text)?;
        Ok(text)
    } else {
        Ok(std::fs::read_to_string(path)?)
    }
}

pub(super) struct EditedDocument {
    folder: tempfile::TempDir,
    path: PathBuf,
}

impl EditedDocument {
    pub(super) fn text(&self) -> Result<String, ClientError> {
        Ok(std::fs::read_to_string(&self.path)?)
    }

    pub(super) fn finish(self, result: Result<(), ClientError>) -> Result<(), ClientError> {
        if result.is_err() && self.path.is_file() {
            let _ = self.folder.keep();
            eprintln!("Edited draft saved to {}", self.path.display());
        }
        result
    }
}

pub(super) fn edit_text(text: &str) -> Result<EditedDocument, ClientError> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("definition.toml");
    std::fs::write(&path, text)?;
    let configured = |name| {
        std::env::var_os(name)
            .filter(|value| !value.to_str().is_some_and(|text| text.trim().is_empty()))
    };
    let editor = configured("VISUAL")
        .or_else(|| configured("EDITOR"))
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad.exe".into()
            } else {
                "vi".into()
            }
        });
    if !editor_command(&editor)?.arg(&path).status()?.success() {
        return Err("The editor exited before saving a definition.".into());
    }
    Ok(EditedDocument { folder, path })
}

fn editor_command(configured: &OsStr) -> Result<Command, ClientError> {
    // An existing literal executable path need not be quoted, even if it
    // contains spaces. Also preserve native paths that are not valid UTF-8.
    let mut command = match configured
        .to_str()
        .filter(|_| !Path::new(configured).is_file())
    {
        None => Command::new(configured),
        Some(text) => {
            #[cfg(windows)]
            let words = split_windows_arguments(text);
            #[cfg(not(windows))]
            let words = shell_words::split(text).map_err(|_| ());
            let mut words = words
                .map_err(|_| "Could not parse editor command arguments. Check the quotes.")?
                .into_iter();
            let executable = words
                .next()
                .filter(|program| !program.is_empty())
                .ok_or("The editor command does not specify an executable.")?;
            let mut command = Command::new(executable);
            command.args(words);
            command
        }
    };
    command.env_remove("DAEDALUS_AUTH_TOKEN");
    Ok(command)
}

#[cfg(any(windows, test))]
fn split_windows_arguments(text: &str) -> Result<Vec<String>, ()> {
    // Match Windows argv quoting so unquoted path separators and backslashes
    // inside quoted paths both survive. No shell expansion is performed.
    let mut chars = text.chars().peekable();
    let mut words = Vec::new();
    while chars.peek().is_some() {
        if chars.next_if(|ch| matches!(ch, ' ' | '\t')).is_some() {
            continue;
        }
        let mut word = String::new();
        let mut quoted = false;
        while chars.peek().is_some() {
            let mut slashes = 0;
            while chars.next_if_eq(&'\\').is_some() {
                slashes += 1;
            }
            if chars.next_if_eq(&'"').is_some() {
                word.extend(std::iter::repeat_n('\\', slashes / 2));
                if slashes % 2 == 1 || (quoted && chars.next_if_eq(&'"').is_some()) {
                    word.push('"');
                } else {
                    quoted = !quoted;
                }
            } else {
                word.extend(std::iter::repeat_n('\\', slashes));
                match chars.next() {
                    None => break,
                    Some(' ' | '\t') if !quoted => break,
                    Some(ch) => word.push(ch),
                }
            }
        }
        if quoted {
            return Err(());
        }
        words.push(word);
    }
    Ok(words)
}

pub(super) fn write_output(path: Option<&Path>, text: &str) -> Result<(), ClientError> {
    match path.filter(|path| *path != Path::new("-")) {
        Some(path) => std::fs::write(path, text)?,
        None => print!("{text}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_commands_exclude_the_daemon_token() {
        let executable = std::env::current_exe().unwrap();
        for editor in [executable.as_os_str(), OsStr::new("editor --wait")] {
            let command = editor_command(editor).unwrap();
            assert_eq!(
                command
                    .get_envs()
                    .find(|(key, _)| *key == "DAEDALUS_AUTH_TOKEN"),
                Some((OsStr::new("DAEDALUS_AUTH_TOKEN"), None))
            );
        }
    }

    #[test]
    fn windows_editor_arguments_preserve_paths_quotes_and_empty_arguments() {
        let input = r#""C:\Program Files\editor.exe" --wait C:\docs\file "title with spaces" "" "literal\"quote""#;
        assert_eq!(
            split_windows_arguments(input).unwrap(),
            [
                r"C:\Program Files\editor.exe",
                "--wait",
                r"C:\docs\file",
                "title with spaces",
                "",
                "literal\"quote",
            ]
        );
        assert!(split_windows_arguments(r#"editor "unfinished"#).is_err());
    }
}
