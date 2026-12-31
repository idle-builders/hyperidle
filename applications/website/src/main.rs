mod article;
mod highlight;
mod links;
mod nav;

use article::render;
use hyperidle_domain::dates;
use nav::NAV;
use std::{
    collections::BTreeMap,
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
        if article.is_none() {
            hub += &format!(
                r#"<section class="docs-hub-section" aria-labelledby="hub-{slug}"><h2 id="hub-{slug}">{title}</h2><p class="docs-hub-blurb">{}</p><ul>{items}</ul></section>"#,
                escape(group.about)
            );
        }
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
    fn renders_headings_quotes_lists_and_shows_html_as_text() {
        let md = "\
# Top

## Using `cargo test` and [links](./how-work-flows.md)

## C++ & Rust: `a/b` — foo -- bar

## Duplicate heading

## Duplicate heading

## In <team>

> [!NOTE]
> Plain blockquote text.

- Outer
  - Inner
    1. One

It's \"yes\" -- or 'no'... <kbd>Cmd+K</kbd>.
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
        assert!(
            html.contains(r#"<h2 id="in-team">In &lt;team&gt;</h2>"#),
            "got: {html}"
        );
        // [!NOTE] stays a plain blockquote like Astro (no GFM alert rewrite).
        assert!(
            html.contains("<blockquote>\n<p>[!NOTE]\nPlain blockquote text.</p>\n</blockquote>"),
            "got: {html}"
        );
        assert!(!html.contains("markdown-alert-"));
        assert!(html.contains("<ul>\n<li>Outer\n<ul>\n<li>Inner\n<ol>\n<li>One</li>"));
        assert!(
            html.contains("<p>It’s “yes” – or ‘no’… &lt;kbd&gt;Cmd+K&lt;/kbd&gt;.</p>"),
            "got: {html}"
        );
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
