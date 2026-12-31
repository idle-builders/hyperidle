//! `http` and `https` addresses, read as browsers read them (https://url.spec.whatwg.org/),
//! and the `name=value&...` text of queries and forms. A host name that is not ASCII needs
//! `parse_with`: the tables that turn it into its `xn--` form are the system's.
use std::{fmt::Write, net::Ipv4Addr, net::Ipv6Addr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub secure: bool,
    /// Lower case; an IPv6 address in its brackets.
    pub host: String,
    /// Only when it is not the scheme's usual one.
    pub port: Option<u16>,
    /// Begins with `/`.
    pub path: String,
    /// Without the `?`.
    pub query: Option<String>,
    /// Without the `#`.
    pub fragment: Option<String>,
    /// A user name or password stood before the host. Neither is kept.
    pub credentials: bool,
}

impl Address {
    pub fn parse(input: &str) -> Option<Self> {
        Self::parse_with(input, |_| None)
    }

    /// `ascii` turns a host name that is not ASCII into the one to use.
    pub fn parse_with(input: &str, ascii: impl FnOnce(&str) -> Option<String>) -> Option<Self> {
        let input: String = input
            .trim_matches(|c| c <= ' ')
            .chars()
            .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
            .collect();
        let (scheme, rest) = input.split_once(':')?;
        let secure = if scheme.eq_ignore_ascii_case("https") {
            true
        } else if scheme.eq_ignore_ascii_case("http") {
            false
        } else {
            return None;
        };
        let rest = rest.trim_start_matches(['/', '\\']);
        let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
        let (mut authority, rest) = rest.split_at(end);
        let mut credentials = false;
        if let Some((user, host)) = authority.rsplit_once('@') {
            credentials = !matches!(user, "" | ":");
            authority = host;
            if host.is_empty() {
                return None;
            }
        }
        // The port follows the first colon that no brackets hold.
        let mut inside = false;
        let colon = authority.bytes().position(|b| {
            inside = (inside || b == b'[') && b != b']';
            b == b':' && !inside
        });
        let (host, port) = match colon {
            Some(at) => (&authority[..at], &authority[at + 1..]),
            None => (authority, ""),
        };
        let host = host_name(host, ascii)?;
        if !port.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port = match port {
            "" => None,
            port => Some(port.parse::<u16>().ok()?),
        }
        .filter(|port| *port != if secure { 443 } else { 80 });

        let (rest, fragment) = match rest.split_once('#') {
            Some((rest, fragment)) => (rest, Some(fragment)),
            None => (rest, None),
        };
        let (path, query) = match rest.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (rest, None),
        };
        Some(Self {
            secure,
            host,
            port,
            path: path_of(path),
            query: query.map(|q| encode(q, |b| matches!(b, b'"' | b'#' | b'<' | b'>' | b'\''))),
            fragment: fragment.map(|f| encode(f, |b| matches!(b, b'"' | b'<' | b'>' | b'`'))),
            credentials,
        })
    }

    pub fn scheme(&self) -> &'static str {
        if self.secure { "https" } else { "http" }
    }

    pub fn port_or_default(&self) -> u16 {
        self.port.unwrap_or(if self.secure { 443 } else { 80 })
    }

    /// The host as a connection and a certificate name it: no brackets.
    pub fn bare_host(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }

    /// The host and, when unusual, the port: as a `Host` field and `location.host` have it.
    pub fn host_port(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.host),
            None => self.host.clone(),
        }
    }

    /// The path with its query: what a request asks for.
    pub fn target(&self) -> String {
        match &self.query {
            Some(query) => format!("{}?{query}", self.path),
            None => self.path.clone(),
        }
    }
}

/// The whole address, without credentials.
impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}://{}{}",
            self.scheme(),
            self.host_port(),
            self.target()
        )?;
        match &self.fragment {
            Some(fragment) => write!(f, "#{fragment}"),
            None => Ok(()),
        }
    }
}

fn host_name(host: &str, ascii: impl FnOnce(&str) -> Option<String>) -> Option<String> {
    if let Some(inner) = host.strip_prefix('[') {
        let address: Ipv6Addr = inner.strip_suffix(']')?.parse().ok()?;
        return Some(format!("[{}]", ipv6(address)));
    }
    let decoded = percent_decode(host);
    let mut name = if decoded.is_ascii() {
        String::from_utf8(decoded).ok()?
    } else {
        ascii(std::str::from_utf8(&decoded).ok()?)?
    };
    name.make_ascii_lowercase();
    let forbidden = |b: u8| b <= b' ' || b >= 0x7f || b"#/:<>?@[\\]^|%".contains(&b);
    if name.is_empty() || name.bytes().any(forbidden) {
        return None;
    }
    // A name whose last label is a number is an IPv4 address, in any of its old spellings.
    let mut labels = name.strip_suffix('.').unwrap_or(&name).rsplit('.');
    let last = labels.next().unwrap_or_default();
    let numeric = !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit());
    if numeric || number(last).is_some() {
        return ipv4(&name).map(|address| address.to_string());
    }
    Some(name)
}

/// `0x1f`, `017` or `23`. Too large for an address counts as `u64::MAX`.
fn number(text: &str) -> Option<u64> {
    let (digits, radix) = match text.as_bytes() {
        [b'0', b'x' | b'X', ..] => (&text[2..], 16),
        [b'0', _, ..] => (&text[1..], 8),
        [] => return None,
        _ => (text, 10),
    };
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    if digits.is_empty() {
        return Some(0);
    }
    Some(u64::from_str_radix(digits, radix).unwrap_or(u64::MAX))
}

fn ipv4(name: &str) -> Option<Ipv4Addr> {
    let name = name.strip_suffix('.').unwrap_or(name);
    // One more than an address has tells that there are too many.
    let parts = name.split('.').take(5).map(number);
    let mut numbers = parts.collect::<Option<Vec<_>>>()?;
    if numbers.len() > 4 {
        return None;
    }
    // The last number fills whatever the others left.
    let last = numbers.pop()?;
    if last > u64::from(u32::MAX) >> (8 * numbers.len()) || numbers.iter().any(|n| *n > 255) {
        return None;
    }
    let value = numbers
        .iter()
        .enumerate()
        .fold(last, |sum, (i, n)| sum + (n << (8 * (3 - i))));
    u32::try_from(value).ok().map(Ipv4Addr::from)
}

/// Unlike `Ipv6Addr`'s own text, never with a dotted IPv4 tail.
fn ipv6(address: Ipv6Addr) -> String {
    let pieces = address.segments();
    // The first of the longest runs of two or more zeros becomes `::`.
    let (mut at, mut length, mut i) = (8, 1, 0);
    while i < 8 {
        let run = pieces[i..].iter().take_while(|p| **p == 0).count();
        if run > length {
            (at, length) = (i, run);
        }
        i += run.max(1);
    }
    let join = |pieces: &[u16]| {
        pieces
            .iter()
            .map(|p| format!("{p:x}"))
            .collect::<Vec<_>>()
            .join(":")
    };
    if at == 8 {
        join(&pieces)
    } else {
        format!("{}::{}", join(&pieces[..at]), join(&pieces[at + length..]))
    }
}

/// A path with `.` and `..` resolved and `\` read as `/`.
fn path_of(path: &str) -> String {
    let encoded = encode(path, |b| {
        matches!(
            b,
            b'"' | b'#' | b'<' | b'>' | b'?' | b'^' | b'`' | b'{' | b'}'
        )
    });
    let mut kept: Vec<&str> = Vec::new();
    let mut segments = encoded
        .strip_prefix(['/', '\\'])
        .unwrap_or(&encoded)
        .split(['/', '\\'])
        .peekable();
    while let Some(segment) = segments.next() {
        let dots = segment.to_ascii_lowercase().replace("%2e", ".");
        match dots.as_str() {
            "." | ".." => {
                if dots == ".." {
                    kept.pop();
                }
                if segments.peek().is_none() {
                    kept.push("");
                }
            }
            _ => kept.push(segment),
        }
    }
    format!("/{}", kept.join("/"))
}

/// Percent-encodes controls, spaces, what is not ASCII and the bytes `also` names.
fn encode(text: &str, also: impl Fn(u8) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b <= b' ' || b >= 0x7f || also(b) {
            let _ = write!(out, "%{b:02X}");
        } else {
            out.push(char::from(b));
        }
    }
    out
}

/// `%41` becomes its byte; a `%` not followed by two hex digits stays.
pub fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let hex = |i: usize| bytes.get(i).and_then(|b| char::from(*b).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (b, ..) => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

/// `name=value&...`, as a form posts it and a query carries it.
pub fn form_encode<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::new();
    let push = |out: &mut String, text: &str| {
        for b in text.bytes() {
            match b {
                b' ' => out.push('+'),
                b'*' | b'-' | b'.' | b'_' => out.push(char::from(b)),
                b if b.is_ascii_alphanumeric() => out.push(char::from(b)),
                b => {
                    let _ = write!(out, "%{b:02X}");
                }
            }
        }
    };
    for (name, value) in pairs {
        if !out.is_empty() {
            out.push('&');
        }
        push(&mut out, name);
        out.push('=');
        push(&mut out, value);
    }
    out
}

pub fn form_decode(text: &str) -> Vec<(String, String)> {
    let decode =
        |part: &str| String::from_utf8_lossy(&percent_decode(&part.replace('+', " "))).into_owned();
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(name), decode(value))
        })
        .collect()
}

#[cfg(test)]
mod tests;
