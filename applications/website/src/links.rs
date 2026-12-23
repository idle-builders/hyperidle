pub const SECTIONS: &[&str] = &[
    "docs/product",
    "docs/guides/user",
    "docs/guides/developer",
    "docs/deployment",
];

pub fn base(raw: &str) -> Result<String, String> {
    let trimmed =
        raw.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
    if trimmed.is_empty() {
        return Err("HYPERIDLE_SITE_BASE must not be empty — use \"/\" for a domain root.".into());
    }
    if !trimmed.starts_with('/') {
        return Err(format!(
            "HYPERIDLE_SITE_BASE must start with \"/\": got \"{trimmed}\"."
        ));
    }

    let mut normalized = trimmed.to_owned();
    if !normalized.ends_with('/') {
        normalized.push('/');
    }
    if !normalized
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/-._~".contains(&b))
        || normalized.contains("//")
        || normalized.split('/').any(|s| matches!(s, "." | ".."))
    {
        return Err(format!("Invalid HYPERIDLE_SITE_BASE path: \"{trimmed}\"."));
    }
    Ok(normalized)
}

pub fn id(entry: &str) -> String {
    let entry = entry.strip_prefix("docs/").unwrap_or(entry);
    let entry = entry.strip_suffix(".md").unwrap_or(entry);
    entry.strip_suffix("/index").unwrap_or(entry).to_owned()
}

pub fn href(raw: &str, source: &str, base: &str) -> Option<String> {
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.starts_with('#')
        || raw.starts_with('?')
        || has_scheme(raw)
    {
        return None;
    }

    let (target, suffix) = raw
        .find(['?', '#'])
        .map_or((raw, ""), |index| raw.split_at(index));
    let directory = source
        .trim_end_matches('/')
        .rsplit_once('/')
        .map_or("", |(dir, _)| dir);
    let mut segments = Vec::new();
    for part in directory.split('/').chain(target.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            _ => segments.push(part),
        }
    }
    let resolved = segments.join("/");

    if SECTIONS.iter().any(|section| {
        resolved.strip_prefix(section).is_some_and(|rest| {
            rest.is_empty()
                || rest
                    .strip_prefix('/')
                    .is_some_and(|file| !file.contains('/') && file.ends_with(".md"))
        })
    }) {
        let route = if resolved.ends_with(".md") {
            id(&resolved)
        } else {
            resolved["docs/".len()..].to_owned()
        };
        return Some(format!("{base}docs/{route}/{suffix}"));
    }

    let is_dir = target.ends_with('/') || !segments.last().is_some_and(|name| name.contains('.'));
    let kind = if is_dir { "tree" } else { "blob" };
    Some(format!(
        "https://github.com/idle-builders/hyperidle/{kind}/main/{resolved}{suffix}"
    ))
}

fn has_scheme(raw: &str) -> bool {
    raw.split_once(':').is_some_and(|(scheme, _)| {
        let mut bytes = scheme.bytes();
        bytes
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_base_paths() {
        for (raw, expected) in [
            ("/", "/"),
            ("/hyperidle", "/hyperidle/"),
            ("/hyperidle/", "/hyperidle/"),
            ("  /site/  ", "/site/"),
        ] {
            assert_eq!(base(raw).unwrap(), expected);
        }
        assert!(base("").unwrap_err().contains("must not be empty"));
        assert!(base("hyperidle/").unwrap_err().contains("must start with"));
        for bad in [
            "//evil.com/",
            "/a//b/",
            "/a/../b/",
            "/./site/",
            "/a\"b/",
            "/site?x=1",
            "/site#frag",
        ] {
            assert!(base(bad).is_err(), "expected invalid base to fail: {bad}");
        }
    }

    #[test]
    fn derives_document_ids() {
        for (entry, expected) in [
            (
                "docs/product/what-is-hyperidle.md",
                "product/what-is-hyperidle",
            ),
            ("docs/product/index.md", "product"),
            ("docs/guides/user/agents.md", "guides/user/agents"),
        ] {
            assert_eq!(id(entry), expected);
        }
    }

    #[test]
    fn maps_rendered_links() {
        for (raw, source, base, expected) in [
            (
                "how-work-flows.md",
                "docs/product/index.md",
                "/",
                "/docs/product/how-work-flows/",
            ),
            (
                "./what-is-hyperidle.md",
                "docs/product/index.md",
                "/",
                "/docs/product/what-is-hyperidle/",
            ),
            (
                "index.md",
                "docs/product/what-is-hyperidle.md",
                "/",
                "/docs/product/",
            ),
            (
                "./index.md",
                "docs/product/index.md",
                "/hyperidle/",
                "/hyperidle/docs/product/",
            ),
            (
                "../../deployment/laptop.md",
                "docs/guides/user/getting-started.md",
                "/",
                "/docs/deployment/laptop/",
            ),
            (
                "../../deployment/index.md",
                "docs/guides/user/getting-started.md",
                "/",
                "/docs/deployment/",
            ),
            (
                "../guides/developer/getting-started.md",
                "docs/deployment/index.md",
                "/",
                "/docs/guides/developer/getting-started/",
            ),
            (
                "./your-page.md#the-box",
                "docs/guides/user/agents.md",
                "/",
                "/docs/guides/user/your-page/#the-box",
            ),
            (
                "how-work-flows.md?ref=1#tasks",
                "docs/product/index.md",
                "/",
                "/docs/product/how-work-flows/?ref=1#tasks",
            ),
            (
                "../../deployment/",
                "docs/guides/user/getting-started.md",
                "/",
                "/docs/deployment/",
            ),
        ] {
            assert_eq!(href(raw, source, base).as_deref(), Some(expected));
        }
    }

    #[test]
    fn maps_other_repo_links_to_github() {
        for (raw, source, expected) in [
            (
                "../../agent-layer/agent-model.md",
                "docs/guides/user/agents.md",
                "blob/main/docs/agent-layer/agent-model.md",
            ),
            (
                "../../../CLAUDE.md#production-and-development-files",
                "docs/guides/developer/testing.md",
                "blob/main/CLAUDE.md#production-and-development-files",
            ),
            (
                "../objects/",
                "docs/product/how-knowledge-compounds.md",
                "tree/main/docs/objects",
            ),
            (
                "../../../.claude/",
                "docs/guides/developer/index.md",
                "tree/main/.claude",
            ),
            (
                "./.vitepress/config.ts",
                "docs/product/index.md",
                "blob/main/docs/product/.vitepress/config.ts",
            ),
            (
                "../product-other/index.md",
                "docs/product/index.md",
                "blob/main/docs/product-other/index.md",
            ),
        ] {
            assert_eq!(
                href(raw, source, "/").unwrap(),
                format!("https://github.com/idle-builders/hyperidle/{expected}")
            );
        }
    }

    #[test]
    fn leaves_unmapped_links_untouched() {
        for raw in [
            "/docs/user/",
            "//example.com/x.md",
            "https://example.com/x.md",
            "http://localhost:5173",
            "MAILTO:user@example.com",
            "#section",
            "?tab=1",
            "",
            "../../../../outside.md",
        ] {
            assert_eq!(href(raw, "docs/product/index.md", "/"), None, "{raw}");
        }
    }
}
