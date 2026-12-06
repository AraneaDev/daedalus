use super::git_command::{GIT_PROBE_TIMEOUT, run_git_with_timeout_for};
use daedalus_proto::strip_windows_verbatim_prefix;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;

const MAX_FAILURE_CONTEXT_BYTES: usize = 4096;

fn truncate_utf8_with_suffix(mut text: String, max_bytes: usize, suffix: &str) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let target = max_bytes.saturating_sub(suffix.len());
    let mut cut = target.min(text.len());
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text.push_str(suffix);
    text
}

/// The captured directory may provide more specific Git context than the workspace root.
pub(crate) fn workspace_git_failure_context(
    checkout_root: &Path,
    captured_dir: Option<&Path>,
) -> (Option<String>, Option<String>) {
    let Ok(root) = fs::canonicalize(checkout_root).map(strip_windows_verbatim_prefix) else {
        return (None, None);
    };
    if root != checkout_root {
        return (None, None);
    }
    let captured = captured_dir
        .filter(|path| path.is_absolute())
        .and_then(|path| fs::canonicalize(path).ok())
        .map(strip_windows_verbatim_prefix)
        .filter(|path| path != &root && path.starts_with(&root));
    captured
        .and_then(|path| probe_git_failure_context(&path))
        .or_else(|| probe_git_failure_context(&root))
        .unwrap_or_default()
}

/// Captures the branch and bounded status and diff summary for a failure trace.
#[cfg(test)]
pub fn git_failure_context(path: &Path) -> (Option<String>, Option<String>) {
    probe_git_failure_context(path).unwrap_or_default()
}

// A detached, clean repository is valid Git context even when both values are empty.
fn probe_git_failure_context(path: &Path) -> Option<(Option<String>, Option<String>)> {
    if !path.is_dir() {
        return None;
    }

    let branch = {
        let args = [
            OsStr::new("symbolic-ref"),
            OsStr::new("--short"),
            OsStr::new("HEAD"),
        ];
        run_git_with_timeout_for(path, &args, GIT_PROBE_TIMEOUT)
            .ok()
            .filter(|out| out.status.success())
            .map(|out| out.stdout.trim().to_string())
            .filter(|b| !b.is_empty())
    };

    let status_args = [
        OsStr::new("--no-optional-locks"),
        OsStr::new("status"),
        OsStr::new("--short"),
    ];
    let Ok(status_out) = run_git_with_timeout_for(path, &status_args, GIT_PROBE_TIMEOUT) else {
        return branch.map(|branch| (Some(branch), None));
    };
    if !status_out.status.success() {
        return branch.map(|branch| (Some(branch), None));
    }

    // Git diff can refresh the index even with optional locks disabled.
    let diff_args = [
        OsStr::new("--no-optional-locks"),
        OsStr::new("-c"),
        OsStr::new("diff.autoRefreshIndex=false"),
        OsStr::new("diff"),
        OsStr::new("--stat"),
    ];
    let diff_out = run_git_with_timeout_for(path, &diff_args, GIT_PROBE_TIMEOUT)
        .ok()
        .filter(|out| out.status.success());

    let status_trimmed = status_out.stdout.trim_end();
    let diff_trimmed = diff_out
        .as_ref()
        .map(|out| out.stdout.trim_end())
        .unwrap_or("");

    let mut combined = String::new();
    if !status_trimmed.is_empty() {
        combined.push_str(status_trimmed);
    }
    if !diff_trimmed.is_empty() {
        if !combined.is_empty() {
            combined.push_str("\n\n");
        }
        combined.push_str(diff_trimmed);
    }

    if combined.is_empty() {
        return Some((branch, None));
    }

    let bounded =
        truncate_utf8_with_suffix(combined, MAX_FAILURE_CONTEXT_BYTES, "\n...[truncated]");
    Some((branch, Some(bounded)))
}

#[cfg(test)]
mod tests {
    use super::super::tests::init_temp_repo;
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn git_failure_context_does_not_refresh_the_checkout_index() {
        use std::fs::OpenOptions;
        use std::time::{Duration, UNIX_EPOCH};
        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "readonly-context");
        let index = repo.join(".git/index");
        let expected = fs::read(&index).unwrap();
        OpenOptions::new()
            .write(true)
            .open(repo.join("README.md"))
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_010))
            .unwrap();
        OpenOptions::new()
            .write(true)
            .open(&index)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000))
            .unwrap();
        assert_eq!(git_failure_context(&repo), (Some("main".into()), None));
        assert_eq!(fs::read(&index).unwrap(), expected);
    }

    #[test]
    fn git_failure_context_captures_branch_and_bounded_diff_stat() {
        let non_git = TempDir::new().unwrap();
        assert_eq!(git_failure_context(non_git.path()), (None, None));

        let root = TempDir::new().unwrap();
        let repo = init_temp_repo(root.path(), "ctx-app");
        assert_eq!(git_failure_context(&repo), (Some("main".to_string()), None));

        std::fs::write(repo.join("README.md"), "# modified\nsecond line\n").unwrap();
        std::fs::write(repo.join("extra.txt"), "new file\n").unwrap();
        let (branch, diff_stat) = git_failure_context(&repo);
        assert_eq!(branch.as_deref(), Some("main"));
        let stat = diff_stat.expect("dirty repo should have failure context");
        assert!(stat.contains("README.md"));
        assert!(stat.contains("extra.txt"));
        assert!(stat.len() <= MAX_FAILURE_CONTEXT_BYTES);

        // Verify truncation helper respects byte limit and UTF-8 boundaries
        let long = "é".repeat(3000); // 6000 bytes
        let truncated =
            truncate_utf8_with_suffix(long, MAX_FAILURE_CONTEXT_BYTES, "\n...[truncated]");
        assert!(truncated.len() <= MAX_FAILURE_CONTEXT_BYTES);
        assert!(truncated.ends_with("\n...[truncated]"));
    }
}
