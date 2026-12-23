use base64::{Engine as _, engine::general_purpose::STANDARD};
use percent_encoding::percent_decode_str;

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

pub fn page(kind: &str, url: &str) -> Option<String> {
    let (scheme, data) = url.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("data") {
        return None;
    }
    let (metadata, payload) = data.split_once(',')?;
    let metadata = metadata.to_ascii_lowercase();
    let mut fields = metadata.split(';');
    let media_type = fields.next()?;
    match kind {
        "preview" if media_type == "text/html" => {}
        "image"
            if matches!(
                media_type,
                "image/png"
                    | "image/gif"
                    | "image/jpeg"
                    | "image/webp"
                    | "image/svg+xml"
                    | "image/avif"
                    | "image/bmp"
                    | "image/x-icon"
                    | "image/vnd.microsoft.icon"
                    | "image/apng"
                    | "image/tiff"
            ) => {}
        _ => return None,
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
    let decoded: Vec<u8> = percent_decode_str(payload).collect();
    let bytes = if is_base64 {
        let compact: Vec<u8> = decoded
            .into_iter()
            .filter(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c))
            .collect();
        STANDARD.decode(compact).ok()?
    } else {
        decoded
    };
    if kind == "preview" {
        return String::from_utf8(bytes).ok();
    }
    if bytes.is_empty() || (media_type == "image/svg+xml" && std::str::from_utf8(&bytes).is_err()) {
        return None;
    }

    let mut source = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            '&' => source.push_str("&amp;"),
            '"' => source.push_str("&quot;"),
            '\'' => source.push_str("&#39;"),
            '<' => source.push_str("&lt;"),
            '>' => source.push_str("&gt;"),
            _ => source.push(ch),
        }
    }
    Some(format!(
        r#"<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><style>body{{margin:0;display:grid;place-items:center;min-height:100vh}}img{{max-width:100%;max-height:100vh;object-fit:contain}}</style><img src="{source}" alt="">"#
    ))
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
            assert_eq!(
                page("preview", url).as_deref(),
                Some("<b>café+</b>"),
                "{url}"
            );
        }
        assert_eq!(
            page("preview", "data:text/html;charset=us-ascii,<b>ok</b>").as_deref(),
            Some("<b>ok</b>")
        );
    }

    #[test]
    fn wraps_images() {
        let html = page("image", "data:image/svg+xml,<svg title=\"a&b'\"/>").unwrap();
        assert!(
            html.contains("src=\"data:image/svg+xml,&lt;svg title=&quot;a&amp;b&#39;&quot;/&gt;\"")
        );
        assert!(html.contains("max-width:100%"));
        for format in ["png", "gif", "jpeg", "webp", "avif"] {
            let url = format!("data:image/{format};base64,AA==");
            assert!(page("image", &url).unwrap().contains(&url));
        }
        let wrapped = "data:image/png;base64,iVBORw0K\nGgo=";
        assert!(page("image", wrapped).unwrap().contains(wrapped));
    }

    #[test]
    fn rejects_invalid_inputs() {
        for (kind, url) in [
            ("other", "data:text/html,hi"),
            ("preview", "https://example.com"),
            ("preview", "data:text/plain,hi"),
            ("preview", "data:text/html"),
            ("preview", "data:text/html,%GG"),
            ("preview", "data:text/html,%FF"),
            ("preview", "data:text/html,%ED%A0%80"),
            ("preview", "data:text/html;base64,???="),
            ("preview", "data:text/html;base64,/w=="),
            ("preview", "data:text/html;base64,7aCA"),
            ("preview", "data:text/html;base64;charset=utf-8,PGI+"),
            ("preview", "data:text/html;charset=iso-8859-1,<b>hi</b>"),
            ("preview", "data:text/html;charset=utf-16,hello"),
            ("preview", "data:text/html; charset=latin1,caf%C3%A9"),
            ("preview", "data:text/html;charset=\"iso-8859-1\",hi"),
            ("preview", "data:text/html;charset=\"utf-8,hi"),
            ("preview", "data:text/html;charset=utf-8;charset=latin1,hi"),
            ("image", "data:text/html,hi"),
            ("image", "data:image/unknown,hi"),
            ("image", "data:image/png,%0"),
            ("image", "data:image/png;base64,"),
            ("image", "data:image/png;base64, \n\t"),
            ("image", "data:image/png;base64,a"),
            ("image", "data:image/svg+xml,%FF"),
            ("image", "data:image/svg+xml;base64,/w=="),
            ("image", "data:image/svg+xml;charset=iso-8859-1,<svg/>"),
        ] {
            assert_eq!(page(kind, url), None, "{kind} {url}");
        }
    }
}
