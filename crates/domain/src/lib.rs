//! Pure business rules shared by HyperIdle applications.

pub mod access;
pub mod app_page;
pub mod base64;
pub mod dates;
pub mod dependencies;
pub mod log;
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
