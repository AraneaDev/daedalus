use std::collections::HashMap;
use std::io;
use std::path::Path;

#[derive(Debug, Default)]
pub(super) struct EnvScanResult {
    pub(super) all_vars: HashMap<String, String>,
    pub(super) port_vars: Vec<(String, u16)>,
    pub(super) url_vars: Vec<(String, String, u16)>,
}

pub(super) fn scan_env_file(root_dir: &Path) -> io::Result<EnvScanResult> {
    let env_path = root_dir.join(".env");
    let example_path = root_dir.join(".env.example");
    let target = if env_path.is_file() {
        env_path
    } else if example_path.is_file() {
        example_path
    } else {
        return Ok(EnvScanResult::default());
    };

    let contents = crate::file_read::read_repo_config(&target)?;
    let mut scan = EnvScanResult {
        all_vars: contents.lines().filter_map(parse_dotenv_line).collect(),
        ..EnvScanResult::default()
    };
    for (key, value) in &scan.all_vars {
        if key == "PORT" || key.ends_with("_PORT") {
            if let Ok(port) = value.parse::<u16>()
                && port > 0
            {
                scan.port_vars.push((key.clone(), port));
            }
        } else if key.ends_with("_URL")
            && let Some(port) = extract_localhost_url_port(value)
        {
            scan.url_vars.push((key.clone(), value.clone(), port));
        }
    }

    Ok(scan)
}

fn parse_dotenv_line(raw: &str) -> Option<(String, String)> {
    let mut line = raw.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    if let Some(rest) = line.strip_prefix("export ") {
        line = rest.trim_start();
    }
    let (key, raw_val) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }

    let parsed_val = strip_matching_quotes(raw_val.trim())
        .unwrap_or_else(|| strip_inline_comment(raw_val).trim())
        .to_string();

    Some((key.to_string(), parsed_val))
}

fn strip_matching_quotes(val: &str) -> Option<&str> {
    let quote = val.chars().next().filter(|ch| matches!(ch, '\'' | '"'))?;
    let content = &val[1..];
    let mut escaped = false;
    for (index, ch) in content.char_indices() {
        if !escaped && ch == quote {
            let tail = &content[index + 1..];
            return (tail.is_empty()
                || tail.starts_with(char::is_whitespace) && tail.trim_start().starts_with('#'))
            .then_some(&content[..index]);
        }
        escaped = !escaped && ch == '\\';
    }
    None
}

fn strip_inline_comment(val: &str) -> &str {
    let comment_start = val.char_indices().find_map(|(index, ch)| {
        (ch == '#' && val[..index].ends_with(char::is_whitespace)).then_some(index)
    });
    &val[..comment_start.unwrap_or(val.len())]
}

/// Finds the byte range `(start..end)` of the port in a URL whose host is `localhost` or `127.0.0.1`.
fn find_localhost_url_port_span(url: &str) -> Option<(usize, usize, u16)> {
    let scheme_idx = url.find("://")?;
    let authority_start = scheme_idx + 3;
    let rest = &url[authority_start..];
    let authority_end = authority_start + rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &url[authority_start..authority_end];

    let (host_port_offset, host_port) = match authority.rfind('@') {
        Some(at_idx) => (authority_start + at_idx + 1, &authority[at_idx + 1..]),
        None => (authority_start, authority),
    };

    let (host, port_str) = host_port.split_once(':')?;
    if !host.eq_ignore_ascii_case("localhost") && host != "127.0.0.1" {
        return None;
    }
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
    let port_start = host_port_offset + host.len() + 1;
    let port_end = port_start + port_str.len();
    Some((port_start, port_end, port))
}

fn extract_localhost_url_port(url: &str) -> Option<u16> {
    find_localhost_url_port_span(url).map(|(_, _, port)| port)
}

pub(super) fn rewrite_localhost_url_port(url: &str, offset: u16) -> Option<String> {
    let (start, end, port) = find_localhost_url_port_span(url)?;
    let new_port = port.checked_add(offset)?;
    let mut out = String::with_capacity(url.len() + 4);
    out.push_str(&url[..start]);
    out.push_str(&new_port.to_string());
    out.push_str(&url[end..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_dotenv_remaps_only_the_final_value_of_each_key() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join(".env"),
            "PORT=3000\nPORT=\nAPI_PORT=4000\nAPI_PORT=5000\nDATABASE_URL=http://localhost:3000/db\nDATABASE_URL=https://example.com/db\n",
        )
        .unwrap();

        let scan = scan_env_file(directory.path()).unwrap();

        assert_eq!(scan.all_vars["PORT"], "");
        assert_eq!(scan.port_vars, [("API_PORT".into(), 5000)]);
        assert!(scan.url_vars.is_empty());
    }

    #[test]
    fn audit_dotenv_preserves_quoted_values_before_inline_comments() {
        for (line, value) in [
            ("PORT=\"8123\" # assigned port", "8123"),
            ("PORT='8123'\t# assigned port", "8123"),
            (
                "PORT=\"contains # literally\" # outside",
                "contains # literally",
            ),
            ("PORT=8123\t# unquoted", "8123"),
            ("PORT=8123#literal", "8123#literal"),
        ] {
            assert_eq!(parse_dotenv_line(line), Some(("PORT".into(), value.into())));
        }
    }
}
