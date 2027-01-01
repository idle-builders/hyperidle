//! Pure business rules shared by HyperIdle applications.

pub mod access;
pub mod app_page;
pub mod base64;
pub mod dates;
pub mod log;
pub mod merge;
pub mod needs;
pub mod plugin_manifest;
#[cfg(unix)]
pub mod random;
pub mod sha;
#[cfg(feature = "sort")]
pub mod sort;
pub mod startup;
#[cfg(unix)]
pub mod temp;
pub mod transitions;
#[cfg(unix)]
pub mod uuid;

/// What every person is told about from the start.
pub const PERSON_REASONS: [&str; 4] = [
    "review.raised_for_me",
    "mention.of_me",
    "started.done_or_stuck",
    "followed.changed",
];

/// What JavaScript's `\s` and `trim()` call white space: it takes the BOM and leaves NEL.
pub fn js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// Byte range in the original text, even when lowercasing expands a letter such as İ.
pub fn find_lowercase(text: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    let at = text.to_lowercase().find(needle)?;
    if needle.is_empty() || text.is_ascii() {
        return Some(at..at + needle.len());
    }
    let mut lower = 0;
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if lower <= at {
            start = i;
        }
        lower += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        if lower >= at + needle.len() {
            return Some(start..i + c.len_utf8());
        }
    }
    None
}

/// A locked file, unlocked when dropped. Closing it is not enough: a program another thread is
/// starting right now still has a copy of it, and the lock with it.
pub struct Lock(pub std::fs::File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// A stored name or address: something, with no space around it and no control characters.
pub fn valid_field(s: &str) -> bool {
    !s.is_empty() && s == s.trim() && !s.chars().any(char::is_control)
}

/// An API key: printable ASCII with no spaces.
pub fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic())
}

/// Unknown versions are allowed so development builds can connect.
pub fn version_fits(client: &str, server: &str) -> bool {
    fn major(version: &str) -> Option<&str> {
        let (prefix, _) = version.split_once('.')?;
        (!prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit())).then_some(prefix)
    }

    match (major(client), major(server)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// Compares a secret with what was sent. The time taken must not tell how much of it matched: no
/// early exit, and `black_box` keeps the compiler from adding one.
pub fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    let differs = a
        .iter()
        .zip(b)
        .fold(0, |all, (x, y)| std::hint::black_box(all | (x ^ y)));
    a.len() == b.len() && differs == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn white_space_is_javascripts() {
        let trim = |text: &'static str| text.trim_matches(js_space);
        assert_eq!(trim("\u{feff}\u{1680}\u{2029}text\u{202f}\u{2007}"), "text");
        assert_eq!(
            trim(" \u{85}\u{180e}text\u{200b} "),
            "\u{85}\u{180e}text\u{200b}"
        );
        assert_eq!(trim("\t\r\n\u{b}\u{c}"), "");
    }
    #[test]
    fn only_the_same_bytes_are_the_same() {
        let hash: [u8; 32] = std::array::from_fn(|i| i as u8);
        assert!(same_bytes(&hash, &hash));
        for (at, bit) in [(0, 1), (0, 0x80), (15, 4), (31, 1), (31, 0x80)] {
            let mut other = hash;
            other[at] ^= bit;
            assert!(!same_bytes(&hash, &other), "byte {at}");
        }
        // Differences that would cancel out if they were added up.
        let mut other = hash;
        (other[1], other[2]) = (hash[2], hash[1]);
        assert!(!same_bytes(&hash, &other));
        assert!(!same_bytes(&hash, &hash[..31]) && !same_bytes(&hash[..0], &hash));
    }
    #[test]
    fn the_chart_names_the_version_of_the_app() {
        const CHART: &str = include_str!("../../../deploy/chart/Chart.yaml");
        let line = format!("\nappVersion: \"{}\"\n", env!("CARGO_PKG_VERSION"));
        assert!(CHART.contains(&line), "raise both together: {line}");
    }
    #[test]
    fn version_compatibility_uses_only_known_major_strings() {
        for (a, b, fits) in [
            ("1.0.0-rc.7", "1.2", true),
            ("1.x", "2.x", false),
            ("01.", "1.", false),
            ("", "2.", true),
            ("1", "2.", true),
            ("dev", "2.", true),
            (".", "2.", true),
        ] {
            assert_eq!(version_fits(a, b), fits);
            assert_eq!(version_fits(b, a), fits);
        }
    }
}
