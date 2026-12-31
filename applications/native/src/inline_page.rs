use hyperidle_domain::base64;

fn valid_param_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b',' | b'=' | b'"'))
}

fn valid_charset(value: &str) -> bool {
    let unquoted = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(value);
    matches!(unquoted, "utf-8" | "utf8" | "us-ascii" | "ascii")
}

/// The HTML an inline `data:text/html` address carries.
pub fn page(url: &str) -> Option<String> {
    let (scheme, data) = url.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("data") {
        return None;
    }
    let (metadata, payload) = data.split_once(',')?;
    let metadata = metadata.to_ascii_lowercase();
    let mut fields = metadata.split(';');
    if fields.next()? != "text/html" {
        return None;
    }

    let mut fields = fields.peekable();
    let mut is_base64 = false;
    while let Some(raw_field) = fields.next() {
        let field = raw_field.trim_matches([' ', '\t']);
        if field == "base64" && fields.peek().is_none() {
            is_base64 = true;
        } else if let Some((name, value)) = field.split_once('=') {
            let name = name.trim_matches([' ', '\t']);
            let value = value.trim_matches([' ', '\t']);
            if !valid_param_name(name) || value.is_empty() {
                return None;
            }
            if name == "charset" && !valid_charset(value) {
                return None;
            }
        } else {
            return None;
        }
    }

    // The percent decoder preserves malformed escapes, so check them first.
    for (index, _) in payload.match_indices('%') {
        let digits = payload.as_bytes().get(index + 1..index + 3)?;
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
    }
    let decoded = crate::percent::decode(payload);
    let bytes = if is_base64 {
        let compact: Vec<u8> = decoded
            .into_iter()
            .filter(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c))
            .collect();
        base64::decode(compact)?
    } else {
        decoded
    };
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::page;

    #[test]
    fn decodes_html() {
        for url in [
            "DATA:TEXT/HTML;charset=UTF-8,%3Cb%3Ecaf%C3%A9+%3C/b%3E",
            "data:text/html; charset=\"utf-8\",%3Cb%3Ecaf%C3%A9+%3C/b%3E",
            "data:text/html;BASE64,PGI%2BY2Fmw6krPC9iPg%3D%3D",
            "data:text/html; charset=utf-8; base64,PGI+\nY2Fmw6kr\r\nPC9iPg==",
            "data:text/html;base64,PGI+%0AY2Fmw6kr%0APC9iPg==",
        ] {
            assert_eq!(page(url).as_deref(), Some("<b>café+</b>"), "{url}");
        }
        assert_eq!(
            page("data:text/html;charset=us-ascii,<b>ok</b>").as_deref(),
            Some("<b>ok</b>")
        );
    }

    #[test]
    fn rejects_invalid_inputs() {
        for url in [
            "https://example.com",
            "data:text/plain,hi",
            "data:text/html",
            "data:text/html,%GG",
            "data:text/html,%FF",
            "data:text/html,%ED%A0%80",
            "data:text/html;base64,???=",
            "data:text/html;base64,/w==",
            "data:text/html;base64,7aCA",
            "data:text/html;base64;charset=utf-8,PGI+",
            "data:text/html;charset=iso-8859-1,<b>hi</b>",
            "data:text/html;charset=utf-16,hello",
            "data:text/html; charset=latin1,caf%C3%A9",
            "data:text/html;charset=\"iso-8859-1\",hi",
            "data:text/html;charset=\"utf-8,hi",
            "data:text/html;charset=utf-8;charset=latin1,hi",
            "data:image/png,hi",
            "data:text/html,%0",
            "data:text/html;base64,a",
        ] {
            assert_eq!(page(url), None, "{url}");
        }
    }
}
