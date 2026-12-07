//! Byte helpers that make clipboard text safe to send to a terminal.

const BRACKETED_PASTE_FORBIDDEN: &[&[u8]] = &[
    b"\x1b[201~",
    b"\x1b[200~",
    // U+009B (8-bit CSI) encoded as UTF-8.
    b"\xc2\x9b201~",
    b"\xc2\x9b200~",
    b"\x9b201~",
    b"\x9b200~",
];

/// True when `data[i]` is a continuation byte of a valid UTF-8 character, so a
/// 0x9B there is text (`Û` is C3 9B) rather than a raw 8-bit CSI.
fn is_inside_utf8_char(data: &[u8], i: usize) -> bool {
    for back in 1..=3.min(i) {
        let start = i - back;
        let width = match data[start] {
            0x80..=0xBF => continue,
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => return false,
        };
        return width > back
            && data
                .get(start..start + width)
                .is_some_and(|ch| std::str::from_utf8(ch).is_ok());
    }
    false
}

fn strip_bracketed_paste_markers(data: &[u8]) -> Vec<u8> {
    let mut current = data.to_vec();
    loop {
        let mut next = Vec::with_capacity(current.len());
        let mut i = 0;
        let mut removed = false;
        while i < current.len() {
            if let Some(marker) = BRACKETED_PASTE_FORBIDDEN
                .iter()
                .find(|m| current[i..].starts_with(m))
                .filter(|m| m[0] != 0x9b || !is_inside_utf8_char(&current, i))
            {
                i += marker.len();
                removed = true;
            } else {
                next.push(current[i]);
                i += 1;
            }
        }
        if !removed {
            return next;
        }
        current = next;
    }
}

/// Paste safely when the terminal does not support bracketed input. Line
/// breaks and tabs become spaces so an untrusted clipboard cannot submit input.
pub fn single_line_paste(data: &[u8]) -> Vec<u8> {
    let data = strip_bracketed_paste_markers(data);
    let text = String::from_utf8_lossy(&data).replace("\r\n", "\n");
    text.chars()
        .filter_map(|ch| match ch {
            '\r' | '\n' | '\t' => Some(' '),
            ch if ch.is_control() => None,
            ch => Some(ch),
        })
        .collect::<String>()
        .into_bytes()
}

/// Wraps input bytes in XTerm bracketed paste markers (`ESC [ 200 ~` ... `ESC [ 201 ~`)
/// so interactive CLI agents (`claude`, `codex`, `agy`) receive multi-line prompts or
/// failure traces without premature newline submission.
///
/// Any embedded 7-bit or 8-bit bracketed paste markers are iteratively stripped first
/// to prevent breakout / command injection.
pub fn wrap_bracketed_paste(data: &[u8]) -> Vec<u8> {
    let sanitized = strip_bracketed_paste_markers(data);
    let mut out = Vec::with_capacity(sanitized.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(&sanitized);
    out.extend_from_slice(b"\x1b[201~");
    out
}
