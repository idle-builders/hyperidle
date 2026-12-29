use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};

fn build(out: &Path, base: &str) -> bool {
    Command::new(env!("CARGO_BIN_EXE_hyperidle-website"))
        .arg(out)
        .env("HYPERIDLE_SITE_BASE", base)
        .status()
        .unwrap()
        .success()
}

fn collect_html_files(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_html_files(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "html") {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            out.insert(rel);
        }
    }
}

fn extract_attr_values(html: &str, attr: &str) -> Vec<String> {
    let needle = format!("{attr}=\"");
    let mut values = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find(&needle) {
        let after = &rest[pos + needle.len()..];
        let Some(end) = after.find('"') else {
            break;
        };
        values.push(after[..end].to_owned());
        rest = &after[end + 1..];
    }
    values
}

#[test]
fn published_site() {
    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    let out = dir.path().join("dist");

    let expected_pages: BTreeSet<String> = [
        "index.html",
        "docs/index.html",
        "docs/deployment/index.html",
        "docs/deployment/laptop/index.html",
        "docs/deployment/releases/index.html",
        "docs/deployment/self-hosting/index.html",
        "docs/deployment/shared-backend/index.html",
        "docs/guides/developer/commands/index.html",
        "docs/guides/developer/getting-started/index.html",
        "docs/guides/developer/index.html",
        "docs/guides/developer/linting-and-formatting/index.html",
        "docs/guides/developer/mock-data-policy/index.html",
        "docs/guides/developer/testing/index.html",
        "docs/guides/user/agents/index.html",
        "docs/guides/user/conversations/index.html",
        "docs/guides/user/getting-started/index.html",
        "docs/guides/user/index.html",
        "docs/guides/user/knowledge/index.html",
        "docs/guides/user/running-your-team/index.html",
        "docs/guides/user/the-interface/index.html",
        "docs/guides/user/work/index.html",
        "docs/guides/user/your-page/index.html",
        "docs/product/how-knowledge-compounds/index.html",
        "docs/product/how-work-flows/index.html",
        "docs/product/index.html",
        "docs/product/what-is-hyperidle/index.html",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    let foreign = dir.path().join("foreign");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("notes"), "mine").unwrap();
    assert!(!build(&foreign, "/"));
    assert_eq!(fs::read_to_string(foreign.join("notes")).unwrap(), "mine");
    assert!(build(&out, "/"));
    // Seed a stale file to verify rebuilds clean old output.
    fs::create_dir_all(out.join("docs/deleted-page")).unwrap();
    fs::write(out.join("docs/deleted-page/index.html"), "stale").unwrap();

    for (raw_base, prefix) in [
        ("/", "/"),
        ("/studio", "/studio/"),
        ("/studio/", "/studio/"),
    ] {
        assert!(build(&out, raw_base), "build failed for {raw_base}");

        // Stale output must be removed on clean build.
        assert!(!out.join("docs/deleted-page").exists());

        // Exact set of 26 HTML pages.
        let mut actual_pages = BTreeSet::new();
        collect_html_files(&out, &out, &mut actual_pages);
        assert_eq!(
            actual_pages, expected_pages,
            "page set mismatch for {raw_base}"
        );

        let read = |name: &str| fs::read_to_string(out.join(name).join("index.html")).unwrap();
        let home = read("");
        assert!(home.contains(
            "<title>HyperIdle — The agentic operating system for AI-first teams</title>"
        ));
        assert!(
            home.contains("<meta name=\"description\" content=\"Work with AI agents in HyperIdle.")
        );
        assert!(home.contains(&format!(
            "href=\"{prefix}docs/guides/user/getting-started/\""
        )));
        assert!(home.contains(&format!("href=\"{prefix}styles/site.css\"")));
        assert!(home.contains("id=\"capabilities\""));
        // What the menu and the reveal scripts, and screen readers, rely on.
        for wanted in [
            "aria-expanded=\"false\" aria-controls=\"menu\"",
            "id=\"menu\" aria-hidden=\"true\"",
            "<div class=\"caps-grid\" data-stagger>",
            "document.body.style.overflow",
            "new IntersectionObserver",
        ] {
            assert!(home.contains(wanted), "home misses {wanted}");
        }

        let docs_hub = read("docs");
        assert!(docs_hub.contains("<title>Documentation — HyperIdle</title>"));
        assert!(docs_hub.contains("<meta name=\"description\" content=\"Install HyperIdle,"));
        // Sidebar and hub preserve the four sections in exact order.
        let hub_order: Vec<usize> = [
            "id=\"hub-installation\">Installation</h2>",
            "id=\"hub-user-guide\">User Guide</h2>",
            "id=\"hub-developer-guide\">Developer Guide</h2>",
            "id=\"hub-concepts\">Concepts</h2>",
        ]
        .iter()
        .map(|needle| {
            docs_hub
                .find(needle)
                .unwrap_or_else(|| panic!("docs hub misses {needle}"))
        })
        .collect();
        assert!(
            hub_order.windows(2).all(|w| w[0] < w[1]),
            "hub section order drifted"
        );

        let page = read("docs/guides/user/getting-started");
        assert!(page.contains("<title>Getting started — HyperIdle Docs</title>"));
        assert!(page.contains("<span class=\"docs-menu-here\">Getting started</span>"));
        assert!(page.contains("<span class=\"here\">Installation</span>"));
        assert!(page.contains("aria-current=\"page\""));
        assert!(page.contains(&format!("href=\"{prefix}docs/guides/user/\"")));
        assert!(read("docs/product").contains("id=\"product-documentation\""));
        assert!(
            read("docs/guides/developer/commands").contains("<div class=\"table-wrap\"><table>")
        );
        // Rendered code blocks keep keyboard focusability and syntax colouring.
        let setup = read("docs/guides/developer/getting-started");
        assert!(setup.contains(
            "<pre class=\"code\" tabindex=\"0\"><code><span class=\"tk-e\">git</span> <span class=\"tk-s\">clone</span> <span class=\"tk-c\">--branch</span>"
        ));
        let self_hosting = read("docs/deployment/self-hosting");
        assert!(self_hosting.contains(
            "<pre class=\"code\" tabindex=\"0\"><code>&lt;<span class=\"tk-e\">VirtualHost</span>"
        ));

        // Verify all font assets referenced by site.css exist on disk, and all four stylesheets are bundled.
        let css = fs::read_to_string(out.join("styles/site.css")).unwrap();
        for rule in [
            "--code-bg:",
            "@font-face",
            ".menu.open",
            ".docs-layout",
            ".prose pre.code",
            ".tk-e",
        ] {
            assert!(css.contains(rule), "bundled site.css misses {rule}");
        }
        let mut font_count = 0;
        let mut css_rest = css.as_str();
        while let Some(pos) = css_rest.find("url(") {
            let after = &css_rest[pos + 4..];
            let end = after.find(')').unwrap();
            let raw = after[..end].trim().trim_matches('"').trim_matches('\'');
            let asset = out.join("styles").join(raw);
            assert!(
                asset.is_file(),
                "missing CSS asset {raw} -> {}",
                asset.display()
            );
            font_count += 1;
            css_rest = &after[end + 1..];
        }
        assert_eq!(font_count, 6);
        assert!(out.join("OFL-LICENSE.txt").is_file());

        // Verify every internal link and fragment across all 26 pages resolves.
        let mut route_ids: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut route_hrefs: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for rel in &actual_pages {
            let html = fs::read_to_string(out.join(rel)).unwrap();
            let route = if rel == "index.html" {
                prefix.to_owned()
            } else {
                format!("{prefix}{}", rel.strip_suffix("index.html").unwrap())
            };
            let ids: BTreeSet<String> = extract_attr_values(&html, "id").into_iter().collect();
            let hrefs = extract_attr_values(&html, "href");
            route_ids.insert(route.clone(), ids);
            route_hrefs.insert(route, hrefs);
        }

        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (route, hrefs) in &route_hrefs {
            for href in hrefs {
                // Links into the repository name a file that is there.
                if let Some(file) = ["blob", "tree"].iter().find_map(|kind| {
                    href.strip_prefix(&format!(
                        "https://github.com/idle-builders/hyperidle/{kind}/rust/"
                    ))
                }) {
                    let file = file.split(['?', '#']).next().unwrap();
                    assert!(repo.join(file).exists(), "no {file}, linked on {route}");
                }
                if href.starts_with("http://")
                    || href.starts_with("https://")
                    || href.starts_with("data:")
                    || href.starts_with("mailto:")
                {
                    continue;
                }
                if let Some(frag) = href.strip_prefix('#') {
                    assert!(
                        route_ids[route].contains(frag),
                        "broken self fragment #{frag} on {route}"
                    );
                    continue;
                }
                let Some(rel_under_base) = href.strip_prefix(prefix) else {
                    panic!("internal href {href} on {route} missing base prefix {prefix}");
                };
                let (path_part, frag) = rel_under_base
                    .split_once('#')
                    .map_or((rel_under_base, None), |(p, f)| (p, Some(f)));
                let target_route = format!("{prefix}{path_part}");
                if let Some(ids) = route_ids.get(&target_route) {
                    if let Some(f) = frag {
                        assert!(
                            ids.contains(f),
                            "broken fragment {href} on {route} (target {target_route})"
                        );
                    }
                } else {
                    assert!(
                        out.join(path_part).is_file(),
                        "broken internal href {href} on {route}"
                    );
                }
            }
        }
    }

    for bad in ["broken", "", "//evil.com/", "/a/../b/", "/a\"b/"] {
        assert!(!build(&out, bad), "expected failure for base {bad}");
    }
    // Failed builds must not wipe the previously built output.
    assert!(out.join("index.html").is_file());
}
