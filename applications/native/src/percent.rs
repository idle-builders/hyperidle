//! Percent-encoding as URLs carry it (RFC 3986).
/// Every byte but an ASCII letter or digit is written as `%XX`.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// A `%` that two hex digits do not follow stays as it is.
pub fn decode(text: &str) -> Vec<u8> {
    let digit = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
    let mut rest = text.as_bytes();
    let mut out = Vec::with_capacity(rest.len());
    while let Some((&byte, after)) = rest.split_first() {
        match (byte, digit(after.first()), digit(after.get(1))) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                rest = &after[2..];
            }
            _ => {
                out.push(byte);
                rest = after;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_but_letters_and_digits_is_written_as_hex() {
        for (text, written) in [
            ("", ""),
            ("azAZ09", "azAZ09"),
            (" -._~", "%20%2D%2E%5F%7E"),
            ("a+b/c=d&e#f?%", "a%2Bb%2Fc%3Dd%26e%23f%3F%25"),
            ("é€\0\n", "%C3%A9%E2%82%AC%00%0A"),
        ] {
            assert_eq!(encode(text), written, "{text:?}");
        }
    }

    #[test]
    fn what_is_not_an_escape_is_read_as_it_stands() {
        for (text, read) in [
            ("", &b""[..]),
            ("a%20b+c", b"a b+c"),
            ("%c3%A9%FF%00", &[0xc3, 0xa9, 0xff, 0]),
            ("100%", b"100%"),
            ("%2", b"%2"),
            ("%zz%2g", b"%zz%2g"),
            ("%%41%4%41", b"%A%4A"),
            ("é%41", "éA".as_bytes()),
        ] {
            assert_eq!(decode(text), read, "{text:?}");
        }
    }
}
