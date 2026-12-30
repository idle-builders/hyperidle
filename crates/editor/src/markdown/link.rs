//! Link addresses, titles, labels and character references, as markdown-it and its `mdurl`,
//! `punycode.js` and `entities` read them.

use std::fmt::Write as _;
use std::sync::OnceLock;

/// The HTML standard's named references, `name hex…`, those that need no `;` also without it.
fn entities() -> &'static [(&'static str, String)] {
    static TABLE: OnceLock<Vec<(&str, String)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table: Vec<(&str, String)> = include_str!("entities.txt")
            .lines()
            .map(|line| {
                let (name, points) = line.split_once(' ').unwrap();
                let value = points
                    .split(' ')
                    .filter_map(|p| char::from_u32(u32::from_str_radix(p, 16).ok()?))
                    .collect();
                (name, value)
            })
            .collect();
        table.sort_unstable_by_key(|e| e.0);
        table
    })
}

/// What `name;` stands for, `name` without the `&`.
pub(super) fn named(name: &str) -> Option<&'static str> {
    let table = entities();
    let at = table.binary_search_by_key(&name, |e| e.0).ok()?;
    Some(&table[at].1)
}

/// The longest reference needing no `;` that `name` starts with, and its length.
fn legacy(name: &str) -> Option<(&'static str, usize)> {
    (2..=name.len().min(6))
        .rev()
        .find_map(|n| Some((named(&name[..n])?, n)))
}

/// A numeric reference's character, if HTML allows it.
pub(super) fn numbered(code: u32) -> Option<char> {
    let bad = matches!(code, 0..=8 | 0xb | 0xe..=0x1f | 0x7f..=0x9f | 0xfdd0..=0xfdef)
        || code & 0xfffe == 0xfffe;
    char::from_u32(code).filter(|_| !bad)
}

/// Backslash escapes and character references undone, as in addresses, titles and fence names.
pub(super) fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['\\', '&']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let bytes = rest.as_bytes();
        if bytes[0] == b'\\' {
            if bytes.get(1).is_some_and(u8::is_ascii_punctuation) {
                out.push(bytes[1] as char);
                rest = &rest[2..];
            } else {
                out.push('\\');
                rest = &rest[1..];
            }
            continue;
        }
        // `&`, a letter or `#`, up to 31 letters and digits, `;`.
        let length = bytes[1..]
            .iter()
            .take(33)
            .take_while(|c| c.is_ascii_alphanumeric() || **c == b'#')
            .count();
        let name = &rest[1..1 + length];
        if !(2..=32).contains(&length)
            || name.starts_with(|c: char| c.is_ascii_digit())
            || bytes.get(1 + length) != Some(&b';')
            || name[1..].contains('#')
        {
            out.push('&');
            rest = &rest[1..];
            continue;
        }
        let end = length + 2;
        if let Some(code) = name.strip_prefix('#') {
            let (digits, radix) = match code.strip_prefix(['x', 'X']) {
                Some(hex) => (hex, 16),
                None => (code, 10),
            };
            let value = (1..=8)
                .contains(&digits.len())
                .then(|| u32::from_str_radix(digits, radix).ok())
                .flatten();
            match value {
                Some(value) => match numbered(value) {
                    Some(c) => out.push(c),
                    None => out.push_str(&rest[..end]),
                },
                None => out.push_str(&rest[..end]),
            }
        } else if let Some(value) = named(&format!("{name};")) {
            out.push_str(value);
        } else if let Some((value, used)) = legacy(name) {
            out.push_str(value);
            out.push_str(&rest[1 + used..end]);
        } else {
            out.push_str(&rest[..end]);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The address at `start`, unescaped, and where it ends.
pub(super) fn destination(src: &str, start: usize, max: usize) -> Option<(String, usize)> {
    let bytes = src.as_bytes();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let mut pos = start;
    if at(pos) == b'<' {
        pos += 1;
        while pos < max {
            match at(pos) {
                b'\n' | b'<' => return None,
                b'>' => return Some((unescape(&src[start + 1..pos]), pos + 1)),
                b'\\' if pos + 1 < max => pos += 2,
                _ => pos += 1,
            }
        }
        return None;
    }
    let mut level = 0;
    while pos < max {
        match at(pos) {
            0..=b' ' | 0x7f => break,
            b'\\' if pos + 1 < max => {
                pos += if at(pos + 1) == b' ' { 1 } else { 2 };
                continue;
            }
            b'(' => {
                level += 1;
                if level > 32 {
                    return None;
                }
            }
            b')' if level == 0 => break,
            b')' => level -= 1,
            _ => {}
        }
        pos += 1;
    }
    (start != pos && level == 0).then(|| (unescape(&src[start..pos]), pos))
}

#[derive(Default)]
pub(super) struct Title {
    pub ok: bool,
    /// It may close on a later line.
    pub goes_on: bool,
    pub end: usize,
    pub text: String,
    closer: u8,
}

/// The title at `start`, or the rest of one that an earlier line began.
pub(super) fn title(src: &str, start: usize, max: usize, before: Option<Title>) -> Title {
    let bytes = src.as_bytes();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let mut state = Title::default();
    let (mut start, mut pos) = (start, start);
    if let Some(before) = before {
        (state.text, state.closer) = (before.text, before.closer);
    } else {
        if pos >= max || !matches!(at(pos), b'"' | b'\'' | b'(') {
            return state;
        }
        state.closer = if at(pos) == b'(' { b')' } else { at(pos) };
        start += 1;
        pos += 1;
    }
    while pos < max {
        let c = at(pos);
        if c == state.closer {
            state.end = pos + 1;
            state.text += &unescape(&src[start..pos]);
            state.ok = true;
            return state;
        } else if c == b'(' && state.closer == b')' {
            return state;
        } else if c == b'\\' && pos + 1 < max {
            pos += 1;
        }
        pos += 1;
    }
    state.goes_on = true;
    state.text += &unescape(&src[start..max]);
    state
}

/// The form under which a label finds its definition.
pub(super) fn label(text: &str) -> String {
    let words: Vec<&str> = text
        .split(super::is_js_space)
        .filter(|w| !w.is_empty())
        .collect();
    words.join(" ").to_lowercase().to_uppercase()
}

/// Whether the old reader makes a link of this address at all.
pub(super) fn allowed(url: &str) -> bool {
    let url = url.trim_matches(super::is_js_space).to_ascii_lowercase();
    let refused = ["vbscript:", "javascript:", "file:", "data:"];
    let pictures = ["gif;", "png;", "jpeg;", "webp;"];
    !refused.iter().any(|p| url.starts_with(p))
        || url
            .strip_prefix("data:image/")
            .is_some_and(|rest| pictures.iter().any(|p| rest.starts_with(p)))
}

/// Where the host name of an address stands, if it is one that is written in Punycode.
fn host(url: &str) -> Option<(usize, usize)> {
    let scheme = url
        .find(':')
        .filter(|&n| {
            n > 0
                && url[..n]
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
        })
        .map_or(0, |n| n + 1);
    if !matches!(&url[..scheme], "" | "http:" | "https:" | "mailto:") {
        return None;
    }
    let slashes = url[scheme..].starts_with("//");
    // Without `//`, only a scheme that is not followed by a path names a host.
    if !slashes && &url[..scheme] != "mailto:" {
        return None;
    }
    let mut from = scheme + if slashes { 2 } else { 0 };
    let ends = url[from..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |n| from + n);
    if let Some(n) = url[from..ends].rfind('@') {
        from += n + 1;
    }
    let length = url[from..]
        .find(|c: char| c.is_ascii() && !(c.is_ascii_alphanumeric() || "+_-.".contains(c)))
        .unwrap_or(url.len() - from);
    Some((from, from + length))
}

/// `url` with the labels of its host name changed by `label`.
fn recode(url: &str, label: impl Fn(&str) -> Option<String>) -> String {
    match host(url) {
        Some((from, to)) if from < to && to - from <= 255 => {
            let labels: Vec<String> = url[from..to]
                .split(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'])
                .map(|l| label(l).unwrap_or_else(|| l.to_owned()))
                .collect();
            format!("{}{}{}", &url[..from], labels.join("."), &url[to..])
        }
        _ => url.to_owned(),
    }
}

/// An address as markdown-it keeps it: an international host name in Punycode, unsafe
/// characters percent-encoded.
pub(super) fn normalize(url: &str) -> String {
    let url = url.trim_matches(super::is_js_space);
    let url = recode(url, |l| {
        (!l.is_ascii()).then(|| punycode(l).map(|p| format!("xn--{p}")))?
    });
    let bytes = url.as_bytes();
    let mut out = String::with_capacity(url.len());
    for (i, &c) in bytes.iter().enumerate() {
        let escape = c == b'%'
            && bytes
                .get(i + 1..i + 3)
                .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
        if c.is_ascii_alphanumeric() || b";/?:@&=+$,-_.!~*'()#".contains(&c) || escape {
            out.push(c as char);
        } else {
            let _ = write!(out, "%{c:02X}");
        }
    }
    out
}

/// An address as markdown-it shows it in an autolink's words.
pub(super) fn readable(url: &str) -> String {
    let url = recode(url.trim_matches(super::is_js_space), |l| {
        unpunycode(l.strip_prefix("xn--")?)
    });
    let bytes = url.as_bytes();
    let escape = |i: usize| {
        let hex = bytes.get(i..i + 3).filter(|h| h[0] == b'%')?;
        u8::from_str_radix(std::str::from_utf8(&hex[1..]).ok()?, 16).ok()
    };
    let mut out: Vec<u8> = Vec::with_capacity(url.len());
    let mut i = 0;
    while i < bytes.len() {
        match escape(i) {
            // These stay written as they are: they mean something in an address.
            Some(c) if !b";/?:@&=+$,#%".contains(&c) => {
                out.push(c);
                i += 3;
            }
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn adapt(mut delta: u32, points: u32, first: bool) -> u32 {
    delta /= if first { 700 } else { 2 };
    delta += delta / points;
    let mut k = 0;
    while delta > 455 {
        delta /= 35;
        k += 36;
    }
    k + 36 * delta / (delta + 38)
}

/// RFC 3492.
fn punycode(label: &str) -> Option<String> {
    let digit = |d: u32| char::from(b"abcdefghijklmnopqrstuvwxyz0123456789"[d as usize]);
    let points: Vec<u32> = label.chars().map(u32::from).collect();
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias, mut done) = (128u32, 0u32, 72u32, basic);
    while (done as usize) < points.len() {
        let next = points.iter().copied().filter(|&c| c >= n).min()?;
        delta = delta.checked_add((next - n).checked_mul(done + 1)?)?;
        n = next;
        for &c in &points {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let (mut q, mut k) = (delta, 36u32);
                loop {
                    let t = k.saturating_sub(bias).clamp(1, 26);
                    if q < t {
                        break;
                    }
                    out.push(digit(t + (q - t) % (36 - t)));
                    q = (q - t) / (36 - t);
                    k += 36;
                }
                out.push(digit(q));
                bias = adapt(delta, done + 1, done == basic);
                delta = 0;
                done += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n += 1;
    }
    Some(out)
}

fn unpunycode(label: &str) -> Option<String> {
    let (basic, rest) = label.rsplit_once('-').unwrap_or(("", label));
    let mut out: Vec<char> = basic.chars().collect();
    let mut digits = rest.bytes();
    let (mut n, mut i, mut bias) = (128u32, 0u32, 72u32);
    let mut pending = digits.next();
    while pending.is_some() {
        let (start, mut weight, mut k) = (i, 1u32, 36u32);
        loop {
            let c = pending?;
            pending = digits.next();
            let d = match c.to_ascii_lowercase() {
                c @ b'a'..=b'z' => u32::from(c - b'a'),
                c @ b'0'..=b'9' => u32::from(c - b'0') + 26,
                _ => return None,
            };
            i = i.checked_add(d.checked_mul(weight)?)?;
            let t = k.saturating_sub(bias).clamp(1, 26);
            if d < t {
                break;
            }
            weight = weight.checked_mul(36 - t)?;
            k += 36;
        }
        let points = out.len() as u32 + 1;
        bias = adapt(i - start, points, start == 0);
        n = n.checked_add(i / points)?;
        i %= points;
        out.insert(i as usize, char::from_u32(n)?);
        i += 1;
    }
    Some(out.into_iter().collect())
}
