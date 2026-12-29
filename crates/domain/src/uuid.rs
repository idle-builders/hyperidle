//! Random UUIDs (RFC 9562, version 4) in their hyphenated form.
use std::io;

pub fn v4() -> io::Result<String> {
    let mut b = [0; 16];
    crate::random::fill(&mut b)?;
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let mut id = String::with_capacity(36);
    for (i, byte) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        id.push_str(&format!("{byte:02x}"));
    }
    Ok(id)
}

/// 8-4-4-4-12 hex digits of either case, and no other form.
pub fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_hyphenated_form_is_read() {
        for id in [
            "5da661a5-412b-4ce3-b486-d8ca0bfba719",
            "5DA661A5-412B-4CE3-B486-D8CA0BFBA719",
            "00000000-0000-0000-0000-000000000000",
        ] {
            assert!(is_uuid(id), "{id}");
        }
        for id in [
            "",
            "5da661a5412b4ce3b486d8ca0bfba719",
            "{5da661a5-412b-4ce3-b486-d8ca0bfba719}",
            "urn:uuid:5da661a5-412b-4ce3-b486-d8ca0bfba719",
            "5da661a5-412b-4ce3-b486-d8ca0bfba71g",
            "5da661a5-412b-4ce3-b486-d8ca0bfba71",
            "5da661a5-412b-4ce3-b486-d8ca0bfba719\n",
            "5da661a-5412b-4ce3-b486-d8ca0bfba719",
            "5da661a5-412b-4ce3-b486+d8ca0bfba719",
            "5da661a5-412b-4ce3-b486-d8ca0bfba7é",
        ] {
            assert!(!is_uuid(id), "{id:?}");
        }
    }

    #[test]
    fn a_new_one_is_version_4_in_lower_case_and_unlike_the_last() {
        let (a, b) = (v4().unwrap(), v4().unwrap());
        assert!(is_uuid(&a) && a != b, "{a} {b}");
        assert_eq!(&a[14..15], "4");
        assert!(matches!(&a[19..20], "8" | "9" | "a" | "b"), "{a}");
        assert_eq!(a, a.to_ascii_lowercase());
    }
}
