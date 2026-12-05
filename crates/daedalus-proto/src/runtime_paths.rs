use std::path::{Path, PathBuf};

const MAX_UNIX_SOCKET_PATH_BYTES: usize = 96;

#[cfg(any(not(unix), test))]
fn sanitize_user_tag(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return "user".to_string();
    };
    let sanitized: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "user".to_string()
    } else {
        sanitized
    }
}

#[cfg(unix)]
fn current_user_tag() -> String {
    nix::unistd::Uid::current().as_raw().to_string()
}

#[cfg(not(unix))]
fn current_user_tag() -> String {
    sanitize_user_tag(std::env::var("USERNAME").ok().as_deref())
}

fn resolve_runtime_dir_with_limit(
    xdg: Option<&str>,
    temp_dir: &Path,
    user_tag: impl std::fmt::Display,
    max_socket_bytes: usize,
) -> PathBuf {
    if let Some(xdg) = xdg
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("daedalus");
    }
    let dir_name = format!("daedalus-{user_tag}");
    let candidate = temp_dir.join(&dir_name);
    if candidate.join("daedalusd.sock").as_os_str().len() > max_socket_bytes {
        PathBuf::from("/tmp").join(dir_name)
    } else {
        candidate
    }
}

fn resolve_runtime_dir(xdg: Option<&str>) -> PathBuf {
    resolve_runtime_dir_with_limit(
        xdg,
        &std::env::temp_dir(),
        current_user_tag(),
        MAX_UNIX_SOCKET_PATH_BYTES,
    )
}

pub fn default_runtime_dir() -> PathBuf {
    resolve_runtime_dir(std::env::var("XDG_RUNTIME_DIR").ok().as_deref())
}

pub fn default_socket_path() -> PathBuf {
    #[cfg(windows)]
    {
        resolve_windows_socket_path(
            std::env::var("DAEDALUS_SOCKET").ok().as_deref(),
            &current_user_tag(),
            "daedalusd",
        )
    }
    #[cfg(not(windows))]
    {
        if let Ok(sock) = std::env::var("DAEDALUS_SOCKET")
            && !sock.is_empty()
        {
            return PathBuf::from(sock);
        }
        default_runtime_dir().join("daedalusd.sock")
    }
}

#[cfg(any(unix, test))]
fn resolve_events_socket_path(env_override: Option<&str>, xdg: Option<&str>) -> PathBuf {
    if let Some(sock) = env_override
        && !sock.is_empty()
    {
        return PathBuf::from(sock);
    }
    resolve_runtime_dir(xdg).join("events.sock")
}

#[cfg(any(windows, test))]
fn resolve_windows_socket_path(
    env_override: Option<&str>,
    user_tag: &str,
    pipe_suffix: &str,
) -> PathBuf {
    if let Some(sock) = env_override
        && !sock.is_empty()
    {
        return PathBuf::from(sock);
    }
    PathBuf::from(format!(r"\\.\pipe\daedalus-{user_tag}-{pipe_suffix}"))
}

pub fn default_events_socket_path() -> PathBuf {
    #[cfg(windows)]
    {
        resolve_windows_socket_path(
            std::env::var("DAEDALUS_EVENTS_SOCKET").ok().as_deref(),
            &current_user_tag(),
            "events",
        )
    }
    #[cfg(not(windows))]
    {
        resolve_events_socket_path(
            std::env::var("DAEDALUS_EVENTS_SOCKET").ok().as_deref(),
            std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
        )
    }
}

fn resolve_user_file_path(
    env_override: Option<&str>,
    xdg_dir: Option<&str>,
    home: Option<&str>,
    home_rel: &[&str],
    filename: &str,
) -> PathBuf {
    if let Some(path) = env_override
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    if let Some(xdg) = xdg_dir
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("daedalus").join(filename);
    }
    if let Some(home_dir) = home
        && !home_dir.is_empty()
    {
        let mut path = PathBuf::from(home_dir);
        for segment in home_rel {
            path.push(segment);
        }
        return path.join("daedalus").join(filename);
    }
    std::env::temp_dir()
        .join(format!("daedalus-{}", current_user_tag()))
        .join(filename)
}

fn resolve_state_file_path(
    env_override: Option<&str>,
    xdg_state_home: Option<&str>,
    home: Option<&str>,
) -> PathBuf {
    resolve_user_file_path(
        env_override,
        xdg_state_home,
        home,
        &[".local", "state"],
        "state.json",
    )
}

pub fn default_state_file_path() -> PathBuf {
    #[cfg(windows)]
    {
        resolve_state_file_path(
            std::env::var("DAEDALUS_STATE_FILE").ok().as_deref(),
            std::env::var("LOCALAPPDATA").ok().as_deref(),
            std::env::var("USERPROFILE").ok().as_deref(),
        )
    }
    #[cfg(not(windows))]
    {
        resolve_state_file_path(
            std::env::var("DAEDALUS_STATE_FILE").ok().as_deref(),
            std::env::var("XDG_STATE_HOME").ok().as_deref(),
            std::env::var("HOME").ok().as_deref(),
        )
    }
}

fn resolve_config_file_path(
    env_override: Option<&str>,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
) -> PathBuf {
    resolve_user_file_path(
        env_override,
        xdg_config_home,
        home,
        &[".config"],
        "config.toml",
    )
}

pub fn default_config_file_path() -> PathBuf {
    #[cfg(windows)]
    {
        resolve_config_file_path(
            std::env::var("DAEDALUS_CONFIG").ok().as_deref(),
            std::env::var("APPDATA").ok().as_deref(),
            std::env::var("USERPROFILE").ok().as_deref(),
        )
    }
    #[cfg(not(windows))]
    {
        resolve_config_file_path(
            std::env::var("DAEDALUS_CONFIG").ok().as_deref(),
            std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
            std::env::var("HOME").ok().as_deref(),
        )
    }
}

/// Strips Windows verbatim path prefixes (`\\?\UNC\` -> `\\` and `\\?\` -> ``) produced by
/// `std::fs::canonicalize`, leaving non-verbatim and Unix paths unchanged.
pub fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    if let Some(raw) = path.to_str() {
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_dir_uses_xdg_or_uid_fallback() {
        assert_eq!(
            resolve_runtime_dir(Some("/run/user/1234")),
            PathBuf::from("/run/user/1234/daedalus")
        );
        let uid = current_user_tag();
        let candidate = std::env::temp_dir().join(format!("daedalus-{uid}"));
        let expected_fallback =
            if candidate.join("daedalusd.sock").as_os_str().len() > MAX_UNIX_SOCKET_PATH_BYTES {
                PathBuf::from("/tmp").join(format!("daedalus-{uid}"))
            } else {
                candidate
            };
        assert_eq!(resolve_runtime_dir(None), expected_fallback);
        assert_eq!(resolve_runtime_dir(Some("")), expected_fallback);
    }

    #[test]
    fn runtime_dir_falls_back_to_tmp_when_temp_dir_exceeds_socket_limit() {
        let short_tmp = Path::new("/tmp");
        assert_eq!(
            resolve_runtime_dir_with_limit(None, short_tmp, 501, MAX_UNIX_SOCKET_PATH_BYTES),
            PathBuf::from("/tmp/daedalus-501")
        );

        let long_macos_tmp = Path::new(
            "/var/folders/ab/cdefghijklmnopqrstuvwxyz0123456789_very_long_per_user_temp_dir/T",
        );
        assert!(
            long_macos_tmp
                .join("daedalus-501/daedalusd.sock")
                .as_os_str()
                .len()
                > MAX_UNIX_SOCKET_PATH_BYTES
        );
        assert_eq!(
            resolve_runtime_dir_with_limit(None, long_macos_tmp, 501, MAX_UNIX_SOCKET_PATH_BYTES),
            PathBuf::from("/tmp/daedalus-501")
        );

        // XDG_RUNTIME_DIR takes precedence regardless of temp_dir length.
        assert_eq!(
            resolve_runtime_dir_with_limit(
                Some("/run/user/501"),
                long_macos_tmp,
                501,
                MAX_UNIX_SOCKET_PATH_BYTES,
            ),
            PathBuf::from("/run/user/501/daedalus")
        );

        // Exact boundary check: 96 bytes stays, 97 bytes falls back to /tmp.
        let suffix_len = "daedalus-501/daedalusd.sock".len();
        let exact_96_dir = PathBuf::from(format!(
            "/{}",
            "a".repeat(MAX_UNIX_SOCKET_PATH_BYTES - suffix_len - 2)
        ));
        assert_eq!(
            exact_96_dir
                .join("daedalus-501/daedalusd.sock")
                .as_os_str()
                .len(),
            MAX_UNIX_SOCKET_PATH_BYTES
        );
        assert_eq!(
            resolve_runtime_dir_with_limit(None, &exact_96_dir, 501, MAX_UNIX_SOCKET_PATH_BYTES),
            exact_96_dir.join("daedalus-501")
        );

        let over_97_dir = PathBuf::from(format!(
            "/{}",
            "a".repeat(MAX_UNIX_SOCKET_PATH_BYTES - suffix_len - 1)
        ));
        assert_eq!(
            over_97_dir
                .join("daedalus-501/daedalusd.sock")
                .as_os_str()
                .len(),
            MAX_UNIX_SOCKET_PATH_BYTES + 1
        );
        assert_eq!(
            resolve_runtime_dir_with_limit(None, &over_97_dir, 501, MAX_UNIX_SOCKET_PATH_BYTES),
            PathBuf::from("/tmp/daedalus-501")
        );
    }

    #[test]
    fn events_socket_path_uses_override_or_runtime_dir() {
        assert_eq!(
            resolve_events_socket_path(Some("/tmp/custom-events.sock"), Some("/run/user/1000")),
            PathBuf::from("/tmp/custom-events.sock")
        );
        assert_eq!(
            resolve_events_socket_path(Some(""), Some("/run/user/1000")),
            PathBuf::from("/run/user/1000/daedalus/events.sock")
        );
        assert_eq!(
            resolve_events_socket_path(None, Some("/run/user/1000")),
            PathBuf::from("/run/user/1000/daedalus/events.sock")
        );
    }

    #[test]
    fn resolves_state_and_config_file_paths() {
        assert_eq!(
            resolve_state_file_path(
                Some("/tmp/custom-state.json"),
                Some("/xdg/state"),
                Some("/home/alice"),
            ),
            PathBuf::from("/tmp/custom-state.json")
        );
        assert_eq!(
            resolve_state_file_path(Some(""), Some("/xdg/state"), Some("/home/alice")),
            PathBuf::from("/xdg/state/daedalus/state.json")
        );
        assert_eq!(
            resolve_state_file_path(None, Some(""), Some("/home/alice")),
            PathBuf::from("/home/alice/.local/state/daedalus/state.json")
        );

        assert_eq!(
            resolve_config_file_path(
                Some("/tmp/custom-config.toml"),
                Some("/xdg/config"),
                Some("/home/alice"),
            ),
            PathBuf::from("/tmp/custom-config.toml")
        );
        assert_eq!(
            resolve_config_file_path(Some(""), Some("/xdg/config"), Some("/home/alice")),
            PathBuf::from("/xdg/config/daedalus/config.toml")
        );
        assert_eq!(
            resolve_config_file_path(None, None, Some("/home/alice")),
            PathBuf::from("/home/alice/.config/daedalus/config.toml")
        );

        let fallback_prefix = std::env::temp_dir().join(format!("daedalus-{}", current_user_tag()));
        assert_eq!(
            resolve_state_file_path(None, None, None),
            fallback_prefix.join("state.json")
        );
        assert_eq!(
            resolve_config_file_path(None, None, Some("")),
            fallback_prefix.join("config.toml")
        );
    }

    #[test]
    fn sanitizes_windows_user_tags() {
        assert_eq!(sanitize_user_tag(Some("Alice")), "Alice");
        assert_eq!(sanitize_user_tag(Some("Alice Smith")), "Alice_Smith");
        assert_eq!(sanitize_user_tag(Some("tim-1_2")), "tim-1_2");
        assert_eq!(sanitize_user_tag(Some("  ")), "user");
        assert_eq!(sanitize_user_tag(None), "user");
    }

    #[test]
    fn resolves_windows_socket_and_user_paths() {
        assert_eq!(
            resolve_windows_socket_path(None, "Alice", "daedalusd"),
            PathBuf::from(r"\\.\pipe\daedalus-Alice-daedalusd")
        );
        assert_eq!(
            resolve_windows_socket_path(Some(""), "Alice", "events"),
            PathBuf::from(r"\\.\pipe\daedalus-Alice-events")
        );
        assert_eq!(
            resolve_windows_socket_path(Some("tcp://127.0.0.1:7777"), "Alice", "daedalusd"),
            PathBuf::from("tcp://127.0.0.1:7777")
        );
        assert_eq!(
            resolve_windows_socket_path(Some(r"\\.\pipe\custom"), "Alice", "events"),
            PathBuf::from(r"\\.\pipe\custom")
        );

        let app_data = r"C:\Users\Alice\AppData\Roaming";
        let local_app_data = r"C:\Users\Alice\AppData\Local";
        let user_profile = r"C:\Users\Alice";

        assert_eq!(
            resolve_config_file_path(
                Some(r"D:\custom\config.toml"),
                Some(app_data),
                Some(user_profile),
            ),
            PathBuf::from(r"D:\custom\config.toml")
        );
        assert_eq!(
            resolve_config_file_path(Some(""), Some(app_data), Some(user_profile)),
            PathBuf::from(app_data).join("daedalus").join("config.toml")
        );
        assert_eq!(
            resolve_config_file_path(None, None, Some(user_profile)),
            PathBuf::from(user_profile)
                .join(".config")
                .join("daedalus")
                .join("config.toml")
        );

        assert_eq!(
            resolve_state_file_path(
                Some(r"D:\custom\state.json"),
                Some(local_app_data),
                Some(user_profile),
            ),
            PathBuf::from(r"D:\custom\state.json")
        );
        assert_eq!(
            resolve_state_file_path(Some(""), Some(local_app_data), Some(user_profile)),
            PathBuf::from(local_app_data)
                .join("daedalus")
                .join("state.json")
        );
        assert_eq!(
            resolve_state_file_path(None, Some(""), Some(user_profile)),
            PathBuf::from(user_profile)
                .join(".local")
                .join("state")
                .join("daedalus")
                .join("state.json")
        );
    }

    #[test]
    fn strip_windows_verbatim_prefix_normalizes_drive_and_unc_paths() {
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from(r"\\?\C:\Users\tim\repo")),
            PathBuf::from(r"C:\Users\tim\repo")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\repo")),
            PathBuf::from(r"\\server\share\repo")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from(r"C:\Users\tim\repo")),
            PathBuf::from(r"C:\Users\tim\repo")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from("/home/tim/repo")),
            PathBuf::from("/home/tim/repo")
        );
    }
}
