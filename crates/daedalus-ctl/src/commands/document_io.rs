use crate::client::ClientError;
use std::io::Read;
use std::path::{Path, PathBuf};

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
    let editor = std::env::var_os("VISUAL")
        .or_else(|| std::env::var_os("EDITOR"))
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad.exe".into()
            } else {
                "vi".into()
            }
        });
    if !std::process::Command::new(editor)
        .arg(&path)
        .status()?
        .success()
    {
        return Err("The editor exited before saving a definition.".into());
    }
    Ok(EditedDocument { folder, path })
}

pub(super) fn write_output(path: Option<&Path>, text: &str) -> Result<(), ClientError> {
    match path.filter(|path| *path != Path::new("-")) {
        Some(path) => std::fs::write(path, text)?,
        None => print!("{text}"),
    }
    Ok(())
}
