//! Small helpers that reproduce the Python reference's text handling, so documents match byte for byte.

use serde_json::Value;

/// `str.splitlines()`: Python splits on more than `\n` (form feed, the separators, NEL, the Unicode line and
/// paragraph separators), and a trailing break does not add an empty last line.
pub fn splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let is_break = matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
        if !is_break {
            continue;
        }
        lines.push(&text[start..i]);
        let mut end = i + c.len_utf8();
        if c == '\r'
            && let Some(&(j, '\n')) = chars.peek()
        {
            chars.next();
            end = j + 1;
        }
        start = end;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `str.isdigit()` for what the policy accepts: ASCII digits only (Python also accepts other Unicode digits,
/// which could then not be converted; refusing them is the safer reading).
pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `round(x, 1)`: Rust's `{:.1}` formatting rounds the exact binary value half to even, as Python does.
pub fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
}

/// Python's `str(value)` for a decoded JSON value.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitlines_matches_python() {
        assert_eq!(splitlines("a\nb\n"), ["a", "b"]);
        assert_eq!(splitlines("a\r\nb\rc"), ["a", "b", "c"]);
        assert_eq!(splitlines("a\n\nb"), ["a", "", "b"]);
        assert_eq!(splitlines(""), Vec::<&str>::new());
        assert_eq!(splitlines("x\u{2028}y\x0cz"), ["x", "y", "z"]);
        assert_eq!(splitlines("\n"), [""]);
    }

    #[test]
    fn round_and_str() {
        assert_eq!(round1(2.25), 2.2);
        assert_eq!(round1(12.3456), 12.3);
        assert_eq!(py_str(&serde_json::json!(371)), "371");
        assert_eq!(py_str(&Value::Null), "None");
        assert!(is_digits("20") && !is_digits("") && !is_digits("2x"));
    }
}
