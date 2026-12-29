mod highlight;
mod links;
mod nav;

use hyperidle_domain::dates;
use nav::NAV;
use pulldown_cmark::{
    CodeBlockKind, Event, HeadingLevel, MetadataBlockKind, Options, Parser, Tag, TagEnd, html,
};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn page(base: &str, title: &str, description: Option<&str>, body: &str) -> String {
    let year = dates::utc(SystemTime::now()).year.to_string();
    let title = escape(title);
    let desc = description
        .map(|s| format!(r#"<meta name="description" content="{}">"#, escape(s)))
        .unwrap_or_default();
    let template = include_str!("page.html");
    let mut out = String::with_capacity(template.len() + body.len());
    let mut rest = template;
    while let Some(start) = rest.find("@@") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("@@") {
            match &after[..end] {
                "year" => out.push_str(&year),
                "title" => out.push_str(&title),
                "description" => out.push_str(&desc),
                "base" => out.push_str(base),
                "body" => out.push_str(body),
                other => {
                    out.push_str("@@");
                    out.push_str(other);
                    out.push_str("@@");
                }
            }
            rest = &after[end + 2..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn frontmatter_title(yaml: &str) -> Option<String> {
    for line in yaml.lines() {
        let Some(value) = line.trim().strip_prefix("title:") else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let unquoted = if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            value[1..value.len() - 1]
                .replace("\\\"", "\"")
                .replace("\\\\", "\\")
        } else if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
            value[1..value.len() - 1].replace("''", "'")
        } else {
            value.to_owned()
        };
        return Some(unquoted);
    }
    None
}

fn docs(base: &str, current: &str, article: Option<&str>) -> String {
    let mut menu = String::new();
    let mut hub = String::new();
    let section = nav::section(current);
    let here = section
        .and_then(|s| s.items.iter().find(|item| item.0 == current))
        .map_or("Documentation", |item| item.1);
    for group in NAV {
        let title = escape(group.title);
        let slug = group.slug;
        let mut items = String::new();
        for &(id, label) in group.items {
            let active = if id == current {
                r#" aria-current="page""#
            } else {
                ""
            };
            items += &format!(
                r#"<li><a href="{}"{active}>{}</a></li>"#,
                nav::url(id, base),
                escape(label)
            );
        }
        menu += &format!(
            r#"<div class="docs-menu-section"><p class="docs-menu-h">{title}</p><ul>{items}</ul></div>"#
        );
        hub += &format!(
            r#"<section class="docs-hub-section" aria-labelledby="hub-{slug}"><h2 id="hub-{slug}">{title}</h2><p class="docs-hub-blurb">{}</p><ul>{items}</ul></section>"#,
            escape(group.about)
        );
    }
    let content = match article {
        Some(html) => {
            let crumb=section.map(|s|format!(r#"<span class="sep" aria-hidden="true">/</span><span class="here">{}</span>"#,escape(s.title))).unwrap_or_default();
            format!(
                r#"<p class="doc-crumb"><a href="{base}docs/">Documentation</a>{crumb}</p><article class="prose">{html}</article>"#
            )
        }
        None => format!(
            r#"<p class="doc-crumb"><span class="here">Documentation</span></p>
        <div class="prose"><h1>Documentation</h1><p>Install HyperIdle, run your team, and understand the product. Rendered from the source docs — ground truth, not brochureware. Start with <a href="{base}docs/guides/user/getting-started/">Getting started</a>.</p></div>
        <div class="docs-hub">{hub}</div>"#
        ),
    };
    format!(
        r#"<div class="container docs-layout"><details class="docs-menu" open>
        <summary class="docs-menu-toggle"><span class="docs-menu-cap">CONTENTS</span><span class="docs-menu-here">{}</span><span class="docs-menu-caret" aria-hidden="true">▾</span></summary>
        <nav class="docs-menu-nav" aria-label="Documentation">{menu}</nav></details>
        <div class="docs-main">{content}</div></div>"#,
        escape(here)
    )
}

fn render(
    md: &str,
    source: &str,
    base: &str,
    files: &BTreeMap<String, String>,
) -> Result<(String, String)> {
    let raw_events: Vec<_> = Parser::new_ext(
        md,
        Options::ENABLE_SMART_PUNCTUATION
            | Options::ENABLE_TABLES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS,
    )
    .collect();
    let mut events = Vec::with_capacity(raw_events.len());
    let mut in_yaml = false;
    let mut yaml_buf = String::new();
    let mut meta_title = None;
    for event in raw_events {
        match event {
            Event::Start(Tag::MetadataBlock(MetadataBlockKind::YamlStyle)) => {
                in_yaml = true;
                yaml_buf.clear();
            }
            Event::End(TagEnd::MetadataBlock(MetadataBlockKind::YamlStyle)) => {
                in_yaml = false;
                if meta_title.is_none() {
                    meta_title = frontmatter_title(&yaml_buf);
                }
            }
            Event::Text(text) if in_yaml => yaml_buf.push_str(&text),
            _ if in_yaml => {}
            other => events.push(other),
        }
    }
    let mut headings = HashSet::new();
    let mut h1_title = None;
    for i in 0..events.len() {
        if let Event::Start(Tag::Heading { level, .. }) = events[i] {
            let text: String = events[i + 1..]
                .iter()
                .take_while(|e| !matches!(e, Event::End(TagEnd::Heading(_))))
                .filter_map(|e| match e {
                    Event::Text(v) | Event::Code(v) => Some(v.as_ref()),
                    Event::SoftBreak | Event::HardBreak => Some(" "),
                    _ => None,
                })
                .collect();
            if level == HeadingLevel::H1 && h1_title.is_none() {
                h1_title = Some(text.clone())
            }
            let slug: String = text
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
                .map(|c| if c == ' ' { '-' } else { c })
                .collect();
            let mut unique = slug.clone();
            let mut n = 0;
            while !headings.insert(unique.clone()) {
                n += 1;
                unique = format!("{slug}-{n}");
            }
            if let Event::Start(Tag::Heading { id, .. }) = &mut events[i] {
                *id = Some(unique.into());
            }
        }
        if let Event::Start(Tag::Link { dest_url, .. }) = &mut events[i]
            && let Some(url) = links::href(dest_url, source, base)
        {
            if let Some(id) = url.strip_prefix(base).and_then(|s| s.strip_prefix("docs/")) {
                let id = id.split(['?', '#']).next().unwrap().trim_end_matches('/');
                if !files.contains_key(id) {
                    return Err(format!("Broken link in {source} to {dest_url}").into());
                }
            }
            *dest_url = url.into();
        }
    }
    let mut wrapped = Vec::with_capacity(events.len());
    let mut code: Option<(String, String)> = None;
    for event in events {
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let language = match &kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or(""),
                    CodeBlockKind::Indented => "",
                };
                code = Some((language.to_owned(), String::new()));
            }
            Event::Text(text) if code.is_some() => code.as_mut().unwrap().1.push_str(&text),
            Event::End(TagEnd::CodeBlock) => {
                let (language, text) = code.take().ok_or("Unopened code block")?;
                wrapped.push(Event::Html(highlight::block(&language, &text).into()));
            }
            Event::Start(Tag::Table(_)) => {
                wrapped.push(Event::Html(r#"<div class="table-wrap">"#.into()));
                wrapped.push(event);
            }
            Event::End(TagEnd::Table) => {
                wrapped.push(event);
                wrapped.push(Event::Html("</div>".into()));
            }
            other => wrapped.push(other),
        }
    }
    let mut body = String::new();
    html::push_html(&mut body, wrapped.into_iter());
    Ok((
        meta_title.or(h1_title).unwrap_or_else(|| links::id(source)),
        body,
    ))
}

fn write(dir: &Path, name: &str, body: &str) -> Result<()> {
    let path = dir.join(name);
    fs::create_dir_all(&path)?;
    fs::write(path.join("index.html"), body)?;
    Ok(())
}

fn copy_dir_files(src: &Path, dst: &Path, ext_filter: Option<&str>) -> Result<usize> {
    fs::create_dir_all(dst)?;
    let mut copied = 0;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            copied += copy_dir_files(&path, &dst.join(&name), ext_filter)?;
        } else if path.is_file()
            && ext_filter.is_none_or(|ext| path.extension().is_some_and(|e| e == ext))
        {
            fs::copy(&path, dst.join(&name))?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn main() -> Result<()> {
    let site = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = site.parent().unwrap().parent().unwrap();
    let out = env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| site.join("dist"));
    let base = links::base(&env::var("HYPERIDLE_SITE_BASE").unwrap_or_else(|_| "/".into()))?;
    let mut files = BTreeMap::new();
    for section in links::SECTIONS {
        let before = files.len();
        for entry in fs::read_dir(root.join(section))? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|ext| ext == "md") {
                let name = entry.file_name();
                let name = name.to_str().ok_or("Invalid filename")?;
                let source = format!("{section}/{name}");
                if files.insert(links::id(&source), source.clone()).is_some() {
                    return Err(format!("Duplicate route for {source}").into());
                }
            }
        }
        if files.len() == before {
            return Err(format!("No documents in {section}").into());
        }
    }
    for &(id, _) in NAV.iter().flat_map(|s| s.items) {
        if !files.contains_key(id) {
            return Err(format!("Missing navigation page {id}").into());
        }
    }
    let mut pages = Vec::new();
    for (id, source) in &files {
        let (title, body) = render(
            &fs::read_to_string(root.join(source))?,
            source,
            &base,
            &files,
        )?;
        pages.push((
            format!("docs/{id}"),
            page(
                &base,
                &format!("{title} — HyperIdle Docs"),
                None,
                &docs(&base, id, Some(&body)),
            ),
        ));
    }
    pages.push(("docs".into(),page(&base,"Documentation — HyperIdle",Some("Install HyperIdle, run your team, and understand the product — user guide, developer guide, and concepts rendered from the source docs."),&docs(&base,"",None))));
    pages.push(("".into(),page(&base,"HyperIdle — The agentic operating system for AI-first teams",Some("Work with AI agents in HyperIdle. Run agents on your Mac with the desktop app and your own harness, and host a shared workspace on your own server."),&include_str!("home.html").replace("@@base@@",&base))));
    let marker = out.join(".hyperidle-site");
    if out.exists() {
        let canon = fs::canonicalize(&out)?;
        if out.is_symlink()
            || (fs::read_dir(&out)?.next().is_some()
                && fs::read_to_string(&marker).as_deref().ok() != Some("hyperidle-website\n"))
            || canon.parent().is_none()
            || canon == fs::canonicalize(root)?
            || canon == fs::canonicalize(site)?
        {
            return Err(format!(
                "Refusing to clean unsafe output directory {}",
                out.display()
            )
            .into());
        }
        fs::remove_dir_all(&out)?;
    }
    fs::create_dir_all(&out)?;
    fs::write(marker, "hyperidle-website\n")?;
    for (name, body) in &pages {
        write(&out, name, body)?
    }
    fs::create_dir_all(out.join("styles"))?;
    fs::write(
        out.join("styles/site.css"),
        [
            include_str!("styles/tokens.css"),
            include_str!("styles/fonts.css"),
            include_str!("styles/site.css"),
            include_str!("styles/docs.css"),
        ]
        .join("\n"),
    )?;
    if copy_dir_files(
        &site.join("src/assets/fonts"),
        &out.join("assets/fonts"),
        Some("woff2"),
    )? == 0
    {
        return Err("No font assets found".into());
    }
    copy_dir_files(&site.join("public"), &out, None)?;
    println!("Built {} pages in {}", pages.len(), out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_files() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("product".into(), "docs/product/index.md".into()),
            (
                "product/how-work-flows".into(),
                "docs/product/how-work-flows.md".into(),
            ),
        ])
    }

    #[test]
    fn strips_yaml_frontmatter_and_prefers_its_title() {
        let md = "---\ntitle: \"Frontmatter Title\"\n---\n\n# Body Heading\n\nHello.\n";
        let (title, html) = render(md, "docs/product/index.md", "/", &sample_files()).unwrap();
        assert_eq!(title, "Frontmatter Title");
        assert!(
            !html.contains("Frontmatter Title"),
            "frontmatter leaked into body: {html}"
        );
        assert!(!html.contains("<hr"), "frontmatter rendered as hr: {html}");
        assert!(html.contains(r#"<h1 id="body-heading">Body Heading</h1>"#));
    }

    #[test]
    fn wraps_markdown_tables_without_corrupting_raw_html_tables() {
        let md =
            "| A | B |\n| - | - |\n| 1 | 2 |\n\n<table class=\"raw\"><tr><td>x</td></tr></table>\n";
        let (_, html) = render(md, "docs/product/index.md", "/", &sample_files()).unwrap();
        assert_eq!(html.matches("<div class=\"table-wrap\">").count(), 1);
        assert_eq!(html.matches("</div>").count(), 1);
        assert!(html.contains("<table class=\"raw\"><tr><td>x</td></tr></table>"));
    }

    #[test]
    fn preserves_space_across_multiline_heading_breaks() {
        let md = "Hello\nWorld\n=====\n";
        let (title, html) = render(md, "docs/product/index.md", "/", &sample_files()).unwrap();
        assert_eq!(title, "Hello World");
        assert!(html.contains(r#"<h1 id="hello-world">"#), "got: {html}");
    }

    #[test]
    fn does_not_reexpand_template_tokens_in_title_or_description() {
        let html = page(
            "/studio/",
            "Using @@base@@ & <script>",
            Some("Desc with @@base@@ & \"quotes\""),
            "<p>Body</p>",
        );
        assert!(html.contains("<title>Using @@base@@ &amp; &lt;script&gt;</title>"));
        assert!(html.contains(
            r#"<meta name="description" content="Desc with @@base@@ &amp; &quot;quotes&quot;">"#
        ));
        assert!(html.contains(r#"href="/studio/styles/site.css""#));
    }

    #[test]
    fn renders_markdown_headings_notes_lists_footnotes_and_inline_html() {
        let md = "\
# Top

## Using `cargo test` and [links](./how-work-flows.md)

## C++ & Rust: `a/b` — foo -- bar

## Duplicate heading

## Duplicate heading

## Heading with <span>HTML</span> inside

> [!NOTE]
> Plain blockquote text.

- Outer
  - Inner
    1. One
  - [x] Done

Ref[^1] and <kbd>Cmd+K</kbd>.

[^1]: Footnote body.
";
        let (title, html) = render(md, "docs/product/index.md", "/", &sample_files()).unwrap();
        assert_eq!(title, "Top");
        assert!(
            html.contains(
                r#"<h2 id="using-cargo-test-and-links">Using <code>cargo test</code> and <a href="/docs/product/how-work-flows/">links</a></h2>"#
            ),
            "got: {html}"
        );
        assert!(
            html.contains(r#"<h2 id="c--rust-ab--foo--bar">"#),
            "got: {html}"
        );
        assert!(html.contains(r#"<h2 id="duplicate-heading">Duplicate heading</h2>"#));
        assert!(html.contains(r#"<h2 id="duplicate-heading-1">Duplicate heading</h2>"#));
        assert!(html.contains(
            r#"<h2 id="heading-with-html-inside">Heading with <span>HTML</span> inside</h2>"#
        ));
        // [!NOTE] stays a plain blockquote like Astro (no GFM alert rewrite).
        assert!(
            html.contains("<blockquote>\n<p>[!NOTE]\nPlain blockquote text.</p>\n</blockquote>"),
            "got: {html}"
        );
        assert!(!html.contains("markdown-alert-"));
        assert!(html.contains("<ul>\n<li>Outer\n<ul>\n<li>Inner\n<ol>\n<li>One</li>"));
        assert!(html.contains(r#"<input disabled="" type="checkbox" checked=""/>"#));
        assert!(html.contains("<kbd>Cmd+K</kbd>"));
        assert!(html.contains(r##"<a href="#1">1</a>"##));
        assert!(html.contains(r#"id="1""#));
    }

    #[test]
    fn rejects_broken_internal_doc_links_even_with_query() {
        let md = "[bad](./missing.md?v=1#top)\n";
        assert!(render(md, "docs/product/index.md", "/", &sample_files()).is_err());

        let md_ok = "[ok](./how-work-flows.md?v=1#top)\n";
        let (_, html) =
            render(md_ok, "docs/product/index.md", "/studio/", &sample_files()).unwrap();
        assert!(html.contains(r#"href="/studio/docs/product/how-work-flows/?v=1#top""#));
    }

    #[test]
    fn wraps_nested_tables_and_leaves_tableless_pages_alone() {
        let md = "> | A |\n> | - |\n> | 1 |\n";
        let (_, html) = render(md, "docs/product/index.md", "/", &sample_files()).unwrap();
        assert!(
            html.contains("<div class=\"table-wrap\"><table>"),
            "got: {html}"
        );

        let (_, html) = render("Text.\n", "docs/product/index.md", "/", &sample_files()).unwrap();
        assert_eq!(html, "<p>Text.</p>\n");
    }
}
