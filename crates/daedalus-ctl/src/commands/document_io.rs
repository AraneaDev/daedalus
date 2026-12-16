use crate::client::ClientError;
use daedalus_proto::MAX_FRAME_SIZE;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn read_input(path: &Path) -> Result<String, ClientError> {
    if path == Path::new("-") {
        Ok(read_document(io::stdin().lock())?)
    } else {
        Ok(read_document(fs::File::open(path)?)?)
    }
}

fn read_document(input: impl Read) -> io::Result<String> {
    String::from_utf8(read_limited(input, MAX_FRAME_SIZE)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

pub(super) fn read_limited(input: impl Read, max_bytes: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!("Document exceeds the maximum input size of {max_bytes} bytes."),
        ));
    }
    Ok(bytes)
}

pub(super) struct EditedDocument {
    folder: tempfile::TempDir,
    path: PathBuf,
}

impl EditedDocument {
    pub(super) fn text(&self) -> Result<String, ClientError> {
        Ok(read_document(fs::File::open(&self.path)?)?)
    }

    pub(super) fn finish(self, result: Result<(), ClientError>) -> Result<(), ClientError> {
        if result.is_err() && self.path.is_file() {
            eprintln!("Edited draft saved to {}", self.keep().display());
        }
        result
    }

    fn keep(self) -> PathBuf {
        let _ = self.folder.keep();
        self.path
    }
}

pub(super) fn edit_text(text: &str) -> Result<EditedDocument, ClientError> {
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
    run_editor(editor_command(&editor)?, text)
}

fn run_editor(mut editor: Command, text: &str) -> Result<EditedDocument, ClientError> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("definition.toml");
    fs::write(&path, text)?;
    let edited = EditedDocument { folder, path };
    let failure = match editor.arg(&edited.path).status() {
        Ok(status) if status.success() => return Ok(edited),
        Ok(status) => format!("The editor exited unsuccessfully ({status})."),
        Err(error) => format!("Could not run the editor: {error}."),
    };
    match fs::File::open(&edited.path).and_then(|file| read_limited(file, text.len())) {
        Ok(bytes) if bytes == text.as_bytes() => Err(failure.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(failure.into()),
        _ => {
            let path = edited.keep();
            Err(format!("{failure} Edited draft saved to {}", path.display()).into())
        }
    }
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
    daedalus_proto::hosts::scrub_credentials(&mut command);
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
        Some(path) => save_output_file(path, text)?,
        None => io::stdout().lock().write_all(text.as_bytes())?,
    }
    Ok(())
}

fn save_output_file(path: &Path, text: &str) -> io::Result<()> {
    let (destination, permissions) = match fs::canonicalize(path) {
        Ok(target) => {
            let metadata = fs::metadata(&target)?;
            if !metadata.is_file() {
                return fs::write(target, text);
            }
            // Verify that this caller could write the existing file.
            fs::OpenOptions::new().write(true).open(&target)?;
            (target, Some(metadata.permissions()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            (resolve_missing_output_path(path)?, None)
        }
        Err(error) => return Err(error),
    };
    let directory = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    staged.write_all(text.as_bytes())?;
    if let Some(permissions) = &permissions {
        staged.as_file().set_permissions(permissions.clone())?;
    }
    staged.as_file().sync_all()?;
    if permissions.is_some() {
        staged.persist(destination)?;
    } else {
        staged.persist_noclobber(destination)?;
    }
    Ok(())
}

fn resolve_missing_output_path(path: &Path) -> io::Result<PathBuf> {
    const MAX_SYMLINKS: usize = 40;
    let mut target = path.to_path_buf();
    for _ in 0..=MAX_SYMLINKS {
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.is_symlink() => {
                let link = fs::read_link(&target)?;
                // Relative link targets are interpreted from the link's own directory.
                target = target.parent().unwrap_or_else(|| Path::new(".")).join(link);
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("Export destination {} now exists.", target.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(target),
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("Too many symlinks in export path {}.", path.display()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_read_uses_one_extra_byte_to_detect_stream_overflow() {
        assert_eq!(read_limited("é".as_bytes(), 2).unwrap(), "é".as_bytes());
        let mut input = io::Cursor::new(b"abcdef");
        assert_eq!(
            read_limited(&mut input, 2).unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
        assert_eq!(input.position(), 3);
    }

    #[test]
    fn oversized_files_are_rejected_and_an_oversized_draft_remains_available() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("definition.toml");
        let length = MAX_FRAME_SIZE as u64 + 1;
        fs::File::create(&path).unwrap().set_len(length).unwrap();
        let too_large = |error: &ClientError| {
            error
                .downcast_ref::<io::Error>()
                .is_some_and(|error| error.kind() == io::ErrorKind::FileTooLarge)
        };
        assert!(read_input(&path).is_err_and(|error| too_large(&error)));

        let edited = EditedDocument {
            folder,
            path: path.clone(),
        };
        let Err(error) = edited.text() else {
            panic!("oversized draft should fail");
        };
        assert!(too_large(&error));
        assert!(edited.finish(Err(error)).is_err());
        let retained_length = fs::metadata(&path).unwrap().len();
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
        assert_eq!(retained_length, length);
    }

    #[cfg(unix)]
    #[test]
    fn editor_failure_preserves_a_changed_draft() {
        let directory = tempfile::tempdir().unwrap();
        let path_note = directory.path().join("draft-path");
        let mut editor = Command::new("sh");
        editor
            .arg("-c")
            .arg("printf '%s' \"$2\" > \"$1\"; printf '%s' edited > \"$2\"; exit 1")
            .arg("fixture-editor")
            .arg(&path_note);
        let result = run_editor(editor, "initial");
        let path = PathBuf::from(fs::read_to_string(path_note).unwrap());
        let recovered = fs::read_to_string(&path);
        if path.is_file() {
            fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
        assert!(
            result
                .err()
                .unwrap()
                .to_string()
                .contains(&*path.to_string_lossy())
        );
        assert_eq!(recovered.unwrap(), "edited");
    }

    #[cfg(unix)]
    #[test]
    fn file_exports_replace_the_destination_after_writing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("backup.toml");
        fs::write(&path, "original backup").unwrap();
        let mut previous = fs::File::open(&path).unwrap();
        write_output(Some(&path), "updated").unwrap();
        let mut untouched = String::new();
        previous.read_to_string(&mut untouched).unwrap();
        assert_eq!(untouched, "original backup");
        assert_eq!(fs::read_to_string(path).unwrap(), "updated");
    }

    #[cfg(unix)]
    #[test]
    fn file_exports_create_the_target_of_a_dangling_symlink_chain() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let alias = directory.path().join("export.toml");
        let aliases = directory.path().join("aliases");
        fs::create_dir(&aliases).unwrap();
        let leaf = aliases.join("leaf.toml");
        symlink("aliases/leaf.toml", &alias).unwrap();
        symlink("../backup.toml", &leaf).unwrap();

        write_output(Some(&alias), "first export").unwrap();
        assert_eq!(
            fs::read_to_string(directory.path().join("backup.toml")).unwrap(),
            "first export"
        );
        write_output(Some(&alias), "second export").unwrap();
        assert_eq!(
            fs::read_to_string(directory.path().join("backup.toml")).unwrap(),
            "second export"
        );
        assert_eq!(
            fs::read_link(alias).unwrap(),
            Path::new("aliases/leaf.toml")
        );
        assert_eq!(fs::read_link(leaf).unwrap(), Path::new("../backup.toml"));
    }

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
