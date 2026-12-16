//! Terminal records keep the original string list on disk and on the wire.

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 38
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

fn pair(label: &str) -> Option<(&str, &str)> {
    let (key, value) = label.split_once('=')?;
    (valid_key(key) && !value.is_empty() && value.trim() == value).then_some((key, value))
}

fn check_label(label: &str) -> Result<(), String> {
    if label.is_empty() || label.trim() != label || label.chars().count() > 40
        || label.chars().any(|c| c.is_control() || matches!(c, ',' | '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
        return Err("Use labels of 1–40 characters without commas, controls or surrounding whitespace.".into());
    }
    Ok(())
}

/// Normalize a mixed list from a terminal record editor, retaining flat labels.
/// Older flat labels could contain arbitrary equals signs. Only allow those
/// spellings through when the same label already belongs to this terminal.
pub fn normalize_terminal_labels(
    labels: &[String],
    existing: &[String],
) -> Result<Vec<String>, String> {
    let mut result = Vec::<String>::new();
    for label in labels {
        check_label(label)?;
        if let Some((key, _)) = pair(label) {
            let same_key =
                |old: &String| pair(old).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key));
            if let Some(index) = result.iter().position(same_key) {
                // Older peers treated distinct values for one key as unrelated flat labels.
                let preserve = existing.contains(label)
                    && existing.contains(&result[index])
                    && !result.contains(label);
                if !preserve {
                    result.retain(|old| !same_key(old));
                    result.insert(index, label.clone());
                    continue;
                }
            }
        } else if label.contains('=') && !existing.contains(label) {
            return Err("Use key=value with a nonempty value and letters A–Z, digits, dots, underscores or hyphens in the key.".into());
        } else if result
            .iter()
            .any(|old| old.to_lowercase() == label.to_lowercase())
        {
            return Err("Use distinct terminal labels.".into());
        }
        if result.len() >= 8 {
            return Err("Use up to eight terminal labels.".into());
        }
        result.push(label.clone());
    }
    Ok(result)
}

/// Parse launch labels or list filters. Repeating a key replaces its value.
pub fn terminal_labels(labels: &[String]) -> Result<Vec<String>, String> {
    if labels.iter().any(|label| !label.contains('=')) {
        return Err("Use key=value for each terminal label.".into());
    }
    normalize_terminal_labels(labels, &[])
}

/// All requested pairs must match on the same terminal.
pub fn matches_terminal_labels(labels: &[String], filters: &[String]) -> bool {
    filters.iter().all(|filter| {
        pair(filter).is_some_and(|(key, value)| {
            labels.iter().any(|label| {
                pair(label).is_some_and(|(k, v)| k.eq_ignore_ascii_case(key) && v == value)
            })
        })
    })
}

/// Change one key without losing flat labels or modifying the input on error.
pub fn edit_terminal_label(
    labels: &mut Vec<String>,
    key: &str,
    value: Option<&str>,
) -> Result<(), String> {
    if !valid_key(key) {
        return Err(
            "Use a label key with letters A–Z, digits, dots, underscores or hyphens.".into(),
        );
    }
    let mut next = labels.clone();
    let same_key = |label: &String| pair(label).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key));
    let position = next.iter().position(same_key).unwrap_or(next.len());
    next.retain(|label| !same_key(label));
    if let Some(value) = value {
        let label = format!("{key}={value}");
        if pair(&label).is_none() {
            return Err("Use a nonempty label value without surrounding whitespace.".into());
        }
        next.insert(position, label);
    }
    *labels = normalize_terminal_labels(&next, labels)?;
    Ok(())
}
