use once_cell::sync::Lazy;
use regex::Regex;

static UNSAFE_CHARS: Lazy<Regex> = Lazy::new(|| Regex::new(r#"[<>:"/\\|?*\x00-\x1f]"#).unwrap());
static RESERVED_WIN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)").unwrap());
static RANGE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^bytes=(\d*)-(\d*)$").unwrap());

pub fn safe_name(title: &str, ext: &str) -> String {
    let raw = if title.is_empty() { "audio" } else { title };
    let replaced = UNSAFE_CHARS.replace_all(raw, "_");
    let sliced: String = replaced.chars().take(150).collect();
    let trimmed = sliced.trim().trim_end_matches(|c| c == '.' || c == ' ');
    let mut name = if trimmed.is_empty() {
        "audio".to_string()
    } else {
        trimmed.to_string()
    };
    if RESERVED_WIN.is_match(&name) {
        name = format!("_{name}");
    }
    format!("{name}.{ext}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

pub fn range_header(value: &str, size: u64) -> Option<ByteRange> {
    if size == 0 {
        return None;
    }
    let caps = RANGE_RE.captures(value)?;
    let s1 = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let s2 = caps.get(2).map(|m| m.as_str()).unwrap_or("");
    if s1.is_empty() && s2.is_empty() {
        return None;
    }
    let (start, end) = if !s1.is_empty() {
        let st: u64 = s1.parse().ok()?;
        let en: u64 = if !s2.is_empty() {
            s2.parse().ok()?
        } else {
            size.saturating_sub(1)
        };
        (st, en)
    } else {
        let suffix: u64 = s2.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        (size.saturating_sub(suffix), size.saturating_sub(1))
    };
    if start >= size || start > end {
        return None;
    }
    Some(ByteRange {
        start,
        end: end.min(size - 1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_safe_name_and_ranges() {
        assert_eq!(safe_name("A/B: C?.", "mp3"), "A_B_ C_.mp3");
        assert_eq!(safe_name("CON", "wav"), "_CON.wav");
        assert_eq!(
            range_header("bytes=5-9", 10),
            Some(ByteRange { start: 5, end: 9 })
        );
        assert_eq!(
            range_header("bytes=-3", 10),
            Some(ByteRange { start: 7, end: 9 })
        );
        assert_eq!(range_header("bytes=10-", 10), None);
    }
}
