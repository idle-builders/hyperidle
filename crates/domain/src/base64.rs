//! Base64 as RFC 4648 writes it.
const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// The standard alphabet, with padding.
pub fn encode(bytes: impl AsRef<[u8]>) -> String {
    let mut out = with(STANDARD, bytes.as_ref());
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

/// The URL alphabet, without padding.
pub fn encode_url(bytes: impl AsRef<[u8]>) -> String {
    with(URL, bytes.as_ref())
}

fn with(alphabet: &[u8; 64], bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut word = [0; 4];
        word[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(word);
        for i in 0..=chunk.len() {
            out.push(alphabet[(bits >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

/// The URL alphabet, without padding. As strict as [`decode`].
pub fn decode_url(text: impl AsRef<[u8]>) -> Option<Vec<u8>> {
    let mut standard = Vec::with_capacity(text.as_ref().len() + 3);
    for &byte in text.as_ref() {
        standard.push(match byte {
            b'-' => b'+',
            b'_' => b'/',
            b'+' | b'/' | b'=' => return None,
            byte => byte,
        });
    }
    while !standard.len().is_multiple_of(4) {
        standard.push(b'=');
    }
    decode(standard)
}

/// The standard alphabet. Refuses missing or extra padding, stray bits and every other byte.
pub fn decode(text: impl AsRef<[u8]>) -> Option<Vec<u8>> {
    let text = text.as_ref();
    let padding = text.iter().rev().take_while(|b| **b == b'=').count();
    if !text.len().is_multiple_of(4) || padding > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut held) = (0u32, 0);
    for &byte in &text[..text.len() - padding] {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
            bits &= (1 << held) - 1;
        }
    }
    (bits == 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values_are_written_for_urls_without_padding() {
        for (bytes, text) in [
            (&b""[..], ""),
            (b"f", "Zg"),
            (b"fo", "Zm8"),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg"),
            (b"fooba", "Zm9vYmE"),
            (b"foobar", "Zm9vYmFy"),
            (&[0xfb, 0xff, 0xbf], "-_-_"),
            (&[0; 32], "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        ] {
            assert_eq!(encode_url(bytes), text);
        }
    }

    #[test]
    fn url_text_is_read_only_without_padding_and_stray_bits() {
        for (text, bytes) in [
            ("", &b""[..]),
            ("Zg", b"f"),
            ("Zm9vYmE", b"fooba"),
            ("-_-_", &[0xfb, 0xff, 0xbf]),
        ] {
            assert_eq!(decode_url(text).as_deref(), Some(bytes), "{text}");
        }
        for text in ["Zg==", "Zg=", "Z", "Zh", "+/+/", "Zm9v\n", "Zm 9"] {
            assert_eq!(decode_url(text), None, "{text:?}");
        }
    }

    #[test]
    fn known_values_are_read_and_anything_loose_is_refused() {
        for (text, bytes) in [
            ("", &b""[..]),
            ("Zg==", b"f"),
            ("Zm8=", b"fo"),
            ("Zm9v", b"foo"),
            ("Zm9vYg==", b"foob"),
            ("Zm9vYmE=", b"fooba"),
            ("Zm9vYmFy", b"foobar"),
            ("+/+/", &[0xfb, 0xff, 0xbf]),
        ] {
            assert_eq!(decode(text).as_deref(), Some(bytes), "{text}");
            assert_eq!(encode(bytes), text);
        }
        for text in [
            "Zg", "Zg=", "Zg===", "Zm8", "Zm9v=", "Zm9v====", "=", "====", "Z===", "Zm9vZ", "Zh==",
            "Zm9=", "Z=g=", "Zg==Zg==", " Zg==", "Zg==\n", "Zm9 v", "Zm9v\n", "-_-_",
        ] {
            assert_eq!(decode(text), None, "{text:?}");
        }
    }
}
