//! Release versions and their order, as semver.org 2.0.0 writes them.
use std::{cmp::Ordering, fmt};

/// `1.2.3-rc.1+build`. `==` also tells builds apart, the order does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: String,
    build: String,
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

fn number(text: &str) -> Option<u64> {
    (digits(text) && (text == "0" || !text.starts_with('0')))
        .then(|| text.parse().ok())
        .flatten()
}

/// Dot-separated names. Where `plain`, a number among them starts with no zero.
fn names(text: &str, plain: bool) -> bool {
    text.split('.').all(|name| {
        !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !(plain && digits(name) && name.len() > 1 && name.starts_with('0'))
    })
}

/// Numbers come before words and go by value, which without leading zeros is length, then text.
fn rank(name: &str) -> (bool, usize, &str) {
    let number = digits(name);
    (!number, if number { name.len() } else { 0 }, name)
}

impl Version {
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        const BAD: &str = "not a semantic version";
        let (rest, build) = match text.split_once('+') {
            Some((rest, build)) if names(build, false) => (rest, build),
            Some(_) => return Err(BAD),
            None => (text, ""),
        };
        let (core, pre) = match rest.split_once('-') {
            Some((core, pre)) if names(pre, true) => (core, pre),
            Some(_) => return Err(BAD),
            None => (rest, ""),
        };
        let mut parts = core.split('.').map(number);
        let mut next = || parts.next().flatten().ok_or(BAD);
        let core = [next()?, next()?, next()?];
        if parts.next().is_some() {
            return Err(BAD);
        }
        Ok(Self {
            core,
            pre: pre.into(),
            build: build.into(),
        })
    }

    /// The order of semver.org §11: a pre-release comes before its release.
    pub fn cmp_precedence(&self, other: &Self) -> Ordering {
        (self.core, self.pre.is_empty())
            .cmp(&(other.core, other.pre.is_empty()))
            .then_with(|| {
                let theirs = other.pre.split('.').map(rank);
                self.pre.split('.').map(rank).cmp(theirs)
            })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.core;
        write!(f, "{major}.{minor}.{patch}")?;
        for (mark, names) in [('-', &self.pre), ('+', &self.build)] {
            if !names.is_empty() {
                write!(f, "{mark}{names}")?;
            }
        }
        Ok(())
    }
}

/// `rc` of `0.1.0-rc.1`, empty for a stable release.
pub fn kind(version: &Version) -> &str {
    version.pre.split('.').next().unwrap_or_default()
}

pub fn is_prerelease(version: &Version) -> bool {
    !version.pre.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    fn read(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn versions_stand_in_the_order_the_rules_give() {
        // The first ten are the example of semver.org §11.
        let rising = [
            "0.9.9",
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "2.0.0",
            "2.1.0",
            "2.1.1-0",
            "2.1.1-9",
            "2.1.1-10",
            "2.1.1-99999999999999999999",
            "2.1.1--",
            "2.1.1-A",
            "2.1.1-a",
            "2.1.1-a-1",
            "2.1.1",
            "2.10.0",
            "10.0.0",
        ];
        for (i, a) in rising.iter().enumerate() {
            for (j, b) in rising.iter().enumerate() {
                assert_eq!(read(a).cmp_precedence(&read(b)), i.cmp(&j), "{a} {b}");
            }
        }
    }

    #[test]
    fn build_metadata_is_kept_but_does_not_order() {
        let (a, b) = (read("1.0.0-rc.1+001"), read("1.0.0-rc.1+exp.sha-5"));
        assert_eq!(a.cmp_precedence(&b), Ordering::Equal);
        assert!(a != b && a != read("1.0.0-rc.1"));
        assert_eq!(a.to_string(), "1.0.0-rc.1+001");
    }

    #[test]
    fn a_version_reads_back_as_written_and_names_its_kind() {
        for (text, name, pre) in [
            ("0.0.0", "", false),
            ("0.1.0-rc.1", "rc", true),
            ("1.2.3-nightly-2.x+b", "nightly-2", true),
            ("1.2.3+rc.1", "", false),
            ("18446744073709551615.0.0", "", false),
        ] {
            let version = read(text);
            assert_eq!(version.to_string(), text);
            assert_eq!(kind(&version), name, "{text}");
            assert_eq!(is_prerelease(&version), pre, "{text}");
        }
    }

    #[test]
    fn what_is_not_a_version_is_refused() {
        for text in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            " 1.2.3",
            "1.2.3 ",
            "01.2.3",
            "1.02.3",
            "1.2.03",
            "+1.2.3",
            "-1.2.3",
            "1..3",
            "a.b.c",
            "1.2.3-",
            "1.2.3+",
            "1.2.3-01",
            "1.2.3-a..b",
            "1.2.3-a_b",
            "1.2.3-é",
            "1.2.3+a+b",
            "1.2.3-a+",
            "1.2.3+a..b",
            "18446744073709551616.0.0",
        ] {
            assert!(Version::parse(text).is_err(), "{text:?}");
        }
    }
}
