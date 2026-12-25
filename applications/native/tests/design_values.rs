//! Refuses colours, text styles, spacing and shadows that are not tokens. The old app's
//! `design-css-gate` did this for colours in CSS; undefined token names need no check here, the
//! compiler refuses them.
//!
//! `design_values.txt` counts the raw values that are left, per file. Lower it with
//! `LOWER_DESIGN_VALUES=1 cargo test -p hyperidle-native --test design_values`.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

const TOKENS: &str = "src/design/tokens.rs";
const LIST: &str = "tests/design_values.txt";

const COLOUR: &str = "a colour of design::theme()";
const TEXT: &str = "a text style token (t_title, t_body, t_label…)";
const SPACE: &str = "a spacing token (sp_1…sp_9)";
const RADIUS: &str = "a radius token (r_sm, r, r_lg)";
const LINE: &str = "the line width token (line_w)";
const SHADOW: &str = "a shadow token (sh_1, sh_2, sh_3)";
const BLUR: &str = "the glass_blur token";

#[derive(Debug, PartialEq)]
struct Finding {
    line: usize,
    what: String,
    instead: &'static str,
}

/// The arguments of a call that must not hold a number: all of them, or those listed.
fn size_arguments(method: &str) -> Option<(Option<&'static [usize]>, &'static str)> {
    let method = method.strip_prefix("set_").unwrap_or(method);
    Some(match method {
        "padding"
        | "px"
        | "py"
        | "pt"
        | "pr"
        | "pb"
        | "pl"
        | "mx"
        | "my"
        | "mt"
        | "mr"
        | "mb"
        | "ml"
        | "gap"
        | "gaps"
        | "code_padding"
        | "code_spacing"
        | "scroll_padding"
        | "scroll_padding_sides" => (None, SPACE),
        "bg" => (Some(&[1]), SPACE),
        "radius" | "corners" | "clip_rounded" | "clip_corners" | "hover_radius"
        | "group_radius" | "span_radius" | "focus_ring_radius" => (None, RADIUS),
        "border"
        | "border_sides"
        | "border_gradient"
        | "border_linear_gradient"
        | "effect_fallback_border"
        | "text_stroke" => (Some(&[0]), LINE),
        "outline" | "focus_ring" | "focus_within_ring" | "focus_visible_within_ring" => {
            (Some(&[0, 1]), LINE)
        }
        "focus_ring_for" => (Some(&[1, 2]), LINE),
        "shadow" => (Some(&[0, 1]), SHADOW),
        "drop_shadow" | "text_shadow" => (Some(&[0, 1, 2]), SHADOW),
        "blur" | "live_blur" | "backdrop_blur" => (None, BLUR),
        "lh" | "tracking" | "weight" | "optical_size" => (None, TEXT),
        "alpha" => (None, COLOUR),
        _ => return None,
    })
}

const COLOUR_MAKERS: &[&str] = &[
    "srgb",
    "srgba",
    "srgb_u8",
    "srgba_u8",
    "p3",
    "p3a",
    "from_oklab",
    "from_oklab_mapped",
    "from_oklab_unclamped",
    "WHITE",
    "BLACK",
];

struct Token<'a> {
    text: &'a str,
    line: usize,
}

/// Splits Rust source into words, numbers and single signs, leaving out comments and the
/// contents of strings and characters. Also gives the comment that ends each line.
fn lex(source: &str) -> (Vec<Token<'_>>, HashMap<usize, &str>) {
    let bytes = source.as_bytes();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let word = |b: u8| b == b'_' || b.is_ascii_alphanumeric() || !b.is_ascii();
    let (mut tokens, mut comments) = (Vec::new(), HashMap::new());
    let (mut i, mut line) = (0, 1);
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b'/' if at(i + 1) == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                comments.insert(line, &source[start..i]);
                continue;
            }
            b'/' if at(i + 1) == b'*' => {
                let mut depth = 0;
                loop {
                    match (at(i), at(i + 1)) {
                        (b'/', b'*') => (depth, i) = (depth + 1, i + 2),
                        (b'*', b'/') => (depth, i) = (depth - 1, i + 2),
                        _ => i += 1,
                    }
                    if depth == 0 || i >= bytes.len() {
                        break;
                    }
                }
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            // A character, not a lifetime.
            b'\'' if at(i + 1) == b'\\' => {
                i += 3;
                while i < bytes.len() && bytes[i] != b'\'' {
                    i += 1;
                }
                i += 1;
            }
            b'\'' => {
                let width = source[i + 1..].chars().next().map_or(1, char::len_utf8);
                i += if at(i + 1 + width) == b'\'' {
                    width + 2
                } else {
                    1
                };
            }
            b'0'..=b'9' => {
                while word(at(i)) {
                    i += 1;
                }
                // `1.` and `1.5`, but neither the range `1..` nor the call `1.max(2)`.
                if at(i) == b'.'
                    && at(i + 1) != b'.'
                    && !(word(at(i + 1)) && !at(i + 1).is_ascii_digit())
                {
                    i += 1;
                    while word(at(i)) {
                        i += 1;
                    }
                }
                // Signed exponent: `1.0e-2`, `0.0e+5`.
                if matches!(bytes[i - 1], b'e' | b'E')
                    && matches!(at(i), b'+' | b'-')
                    && at(i + 1).is_ascii_digit()
                {
                    i += 1;
                    while word(at(i)) {
                        i += 1;
                    }
                }
                tokens.push(Token {
                    text: &source[start..i],
                    line,
                });
            }
            b if word(b) => {
                while word(at(i)) {
                    i += 1;
                }
                // A raw string: r"…", br#"…"#.
                let hashes = bytes[i..].iter().take_while(|&&b| b == b'#').count();
                if matches!(&source[start..i], "r" | "br" | "cr") && at(i + hashes) == b'"' {
                    let close = format!("\"{}", "#".repeat(hashes));
                    let body = i + hashes + 1;
                    i = source[body..]
                        .find(&close)
                        .map_or(bytes.len(), |n| body + n + close.len());
                } else {
                    tokens.push(Token {
                        text: &source[start..i],
                        line,
                    });
                    continue;
                }
            }
            b if b.is_ascii_whitespace() => i += 1,
            _ => {
                i += 1;
                tokens.push(Token {
                    text: &source[start..i],
                    line,
                });
            }
        }
        i = i.min(bytes.len());
        line += bytes[start..i].iter().filter(|&&b| b == b'\n').count();
    }
    (tokens, comments)
}

fn is_number_but_zero(text: &str) -> bool {
    if !text.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        let digits = hex.split(['u', 'i']).next().unwrap_or(hex);
        return digits
            .chars()
            .any(|c| matches!(c, '1'..='9' | 'a'..='f' | 'A'..='F'));
    }
    let digits = text.split(['e', 'E', 'f', 'u', 'i']).next().unwrap_or(text);
    digits.chars().any(|c| matches!(c, '1'..='9'))
}

fn tok<'a>(tokens: &[Token<'a>], i: usize) -> &'a str {
    tokens.get(i).map_or("", |t| t.text)
}

/// The index after the bracket that closes the one at `open`.
fn after_closing(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        match token.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// Whether `target` appears at bracket depth 0 within `tokens[start..end]`.
fn top_level_contains(tokens: &[Token], start: usize, end: usize, target: &str) -> bool {
    let mut depth = 0usize;
    for token in &tokens[start.min(tokens.len())..end.min(tokens.len())] {
        match token.text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            t if depth == 0 && t == target => return true,
            _ => {}
        }
    }
    false
}

/// Whether `#[…]` at `i` marks test-only code (`#[test]`, `#[cfg(test)]`, `#[cfg(all(…, test))]`).
fn is_test_attr(tokens: &[Token], i: usize) -> bool {
    if tok(tokens, i) != "#" || tok(tokens, i + 1) != "[" {
        return false;
    }
    let inner_end = after_closing(tokens, i + 1).saturating_sub(1);
    if inner_end == i + 3 && tok(tokens, i + 2) == "test" {
        return true;
    }
    if tok(tokens, i + 2) != "cfg" || tok(tokens, i + 3) != "(" {
        return false;
    }
    (inner_end == i + 6 && tok(tokens, i + 4) == "test")
        || (tok(tokens, i + 4) == "all"
            && tok(tokens, i + 5) == "("
            && after_closing(tokens, i + 5) == inner_end.saturating_sub(1)
            && top_level_contains(tokens, i + 6, inner_end.saturating_sub(2), "test"))
}

/// Removes items under `#[test]`, `#[cfg(test)]`, or `#[cfg(all(…, test, …))]`.
fn without_tests(mut tokens: Vec<Token<'_>>) -> Vec<Token<'_>> {
    let mut i = 0;
    while i < tokens.len() {
        if !is_test_attr(&tokens, i) {
            i += 1;
            continue;
        }
        let mut end = after_closing(&tokens, i + 1);
        while tok(&tokens, end) == "#" && tok(&tokens, end + 1) == "[" {
            end = after_closing(&tokens, end + 1);
        }
        while end < tokens.len() {
            match tokens[end].text {
                "(" | "[" => end = after_closing(&tokens, end),
                "{" => {
                    end = after_closing(&tokens, end);
                    break;
                }
                ";" => {
                    end += 1;
                    break;
                }
                _ => end += 1,
            }
        }
        tokens.drain(i..end);
    }
    tokens
}

/// Whether `tokens[i]` opens a struct literal `Name { … }` (not a pattern, return type or `impl`).
fn is_struct_literal(tokens: &[Token], i: usize) -> bool {
    if tok(tokens, i + 1) != "{" {
        return false;
    }
    let mut head = i;
    while head >= 2 && tok(tokens, head - 1) == ":" && tok(tokens, head - 2) == ":" {
        head = head.saturating_sub(3);
    }
    if matches!(
        tok(tokens, head.wrapping_sub(1)),
        "struct" | "impl" | "for" | ">"
    ) {
        return false;
    }
    let end = after_closing(tokens, i + 1);
    if matches!(tok(tokens, end), "=" | "=>") {
        return false;
    }
    let mut depth = 0usize;
    for j in i + 2..end.saturating_sub(1) {
        match tokens[j].text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            ":" if depth == 0 => return true,
            "." if depth == 0 && tok(tokens, j + 1) == "." && j + 2 < end.saturating_sub(1) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Whether the number at `j` is a tuple/slice index, comparison operand, or scaling factor
/// (`t.sp_2 * 2.`, `2. * t.sp_2`, `t.sp_4 / 2.`).
fn is_benign_number(tokens: &[Token], j: usize) -> bool {
    let prev = tok(tokens, j.wrapping_sub(1));
    let next = tok(tokens, j + 1);
    if prev == "."
        || (prev == "["
            && next == "]"
            && !matches!(
                tok(tokens, j.wrapping_sub(2)),
                "(" | "{" | "," | "=" | "return" | "else"
            ))
    {
        return true;
    }
    let before = if prev == "-" {
        j.wrapping_sub(2)
    } else {
        j.wrapping_sub(1)
    };
    let lhs_op = tok(tokens, before);
    let lhs_val = tok(tokens, before.wrapping_sub(1));
    let rhs_val = if tok(tokens, j + 2) == "-" {
        tok(tokens, j + 3)
    } else {
        tok(tokens, j + 2)
    };
    let is_num = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
    if (matches!(lhs_op, "*" | "/") && !is_num(lhs_val)) || (next == "*" && !is_num(rhs_val)) {
        return true;
    }
    matches!(lhs_op, "<" | ">")
        || (lhs_op == "=" && matches!(lhs_val, "=" | "!" | "<" | ">"))
        || matches!(next, "<" | ">")
        || (matches!(next, "=" | "!") && tok(tokens, j + 2) == "=")
}

/// Local `const NAME: f32 = <non-zero number>;` names, caught when passed to a size method.
fn raw_f32_consts<'a>(tokens: &[Token<'a>]) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    for i in 0..tokens.len() {
        if tok(tokens, i) == "const"
            && tok(tokens, i + 2) == ":"
            && tok(tokens, i + 3) == "f32"
            && tok(tokens, i + 4) == "="
        {
            let offset = usize::from(tok(tokens, i + 5) == "-");
            if tok(tokens, i + 6 + offset) == ";" && is_number_but_zero(tok(tokens, i + 5 + offset))
            {
                names.insert(tok(tokens, i + 1));
            }
        }
    }
    names
}

/// The raw values in one file. In the design system a number may stand where the old CSS has
/// it too, when its line ends with a comment naming the rule: `// app.css .kbd`.
fn findings(source: &str, in_design: bool) -> Vec<Finding> {
    let (tokens, comments) = lex(source);
    let tokens = without_tests(tokens);
    let defines_hex = tokens
        .windows(2)
        .any(|w| w[0].text == "fn" && w[1].text == "hex");
    let raw_consts = raw_f32_consts(&tokens);
    let mut reported = HashSet::new();
    let mut found = Vec::new();
    let mut check_args =
        |found: &mut Vec<Finding>, open: usize, name: &str, wanted: Option<&[usize]>, instead| {
            let close = after_closing(&tokens, open);
            let (mut argument, mut depth) = (0usize, 0usize);
            for j in open + 1..close.saturating_sub(1) {
                let part = &tokens[j];
                match part.text {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" => depth = depth.saturating_sub(1),
                    "," if depth == 0 => argument += 1,
                    t if (is_number_but_zero(t)
                        || (raw_consts.contains(t)
                            && !matches!(tok(&tokens, j.wrapping_sub(1)), "." | ":")))
                        && !is_benign_number(&tokens, j) =>
                    {
                        let named = comments
                            .get(&part.line)
                            .is_some_and(|c| c.contains(".css "));
                        if wanted.is_none_or(|w| w.contains(&argument))
                            && !(in_design && named)
                            && reported.insert(j)
                        {
                            found.push(Finding {
                                line: part.line,
                                what: format!("{name}({t})"),
                                instead,
                            });
                        }
                    }
                    _ => {}
                }
            }
        };
    for (i, token) in tokens.iter().enumerate() {
        let path = tok(&tokens, i + 1) == ":" && tok(&tokens, i + 2) == ":";
        let member = tok(&tokens, i + 3);
        let push = |found: &mut Vec<Finding>, what: String, instead| {
            found.push(Finding {
                line: token.line,
                what,
                instead,
            });
        };
        match token.text {
            "Color" if path && COLOUR_MAKERS.contains(&member) => {
                push(&mut found, format!("Color::{member}"), COLOUR);
            }
            "Color" if is_struct_literal(&tokens, i) => {
                push(&mut found, "Color { … }".into(), COLOUR);
            }
            "rune" | "color" if path && member == "hex" => {
                push(&mut found, "hex".into(), COLOUR);
            }
            "hex"
                if !defines_hex
                    && tok(&tokens, i + 1) == "("
                    && !matches!(tok(&tokens, i.wrapping_sub(1)), "fn" | "." | ":") =>
            {
                push(&mut found, "hex".into(), COLOUR);
            }
            "oklch" | "oklcha" | "oklch_mapped" | "oklcha_mapped" | "oklch_wide"
            | "oklcha_wide"
                if tok(&tokens, i + 1) == "(" =>
            {
                push(&mut found, token.text.into(), COLOUR);
            }
            "TextStyle" if path && member == "new" => {
                push(&mut found, "TextStyle::new".into(), TEXT);
            }
            "TextStyle" if is_struct_literal(&tokens, i) => {
                push(&mut found, "TextStyle { … }".into(), TEXT);
            }
            "Shadow" if path && member == "core_animation" => {
                push(&mut found, "Shadow::core_animation".into(), SHADOW);
            }
            "Shadow" | "TextShadow"
                if (path && member == "new") || is_struct_literal(&tokens, i) =>
            {
                push(&mut found, token.text.into(), SHADOW);
            }
            "Outline" if is_struct_literal(&tokens, i) => {
                push(&mut found, "Outline".into(), LINE);
            }
            "TextStroke" if (path && member == "new") || is_struct_literal(&tokens, i) => {
                push(&mut found, "TextStroke".into(), LINE);
            }
            "BackdropBlur" if path && member == "new" && tok(&tokens, i + 4) == "(" => {
                check_args(&mut found, i + 4, "BackdropBlur::new", None, BLUR);
            }
            "." if tok(&tokens, i + 2) == "(" => {
                let method = tok(&tokens, i + 1);
                let (wanted, instead) = if method == "size" {
                    // 1-arg `Span::size(f32)` sets text size; 2-arg `El::size(w, h)` is box size.
                    let close = after_closing(&tokens, i + 2);
                    if top_level_contains(&tokens, i + 3, close.saturating_sub(1), ",") {
                        continue;
                    }
                    (None, TEXT)
                } else if let Some(spec) = size_arguments(method) {
                    spec
                } else {
                    continue;
                };
                check_args(&mut found, i + 2, &format!(".{method}"), wanted, instead);
            }
            _ => {}
        }
    }
    found
}

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

/// Every source file of the app that may not hold raw values, with what it holds anyway.
fn scan(root: &Path) -> BTreeMap<String, Vec<Finding>> {
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    let files: Vec<(String, PathBuf)> = files
        .into_iter()
        .map(|file| {
            let name = file.strip_prefix(root).unwrap().to_str().unwrap().into();
            (name, file)
        })
        .filter(|(name, _): &(String, _)| {
            let file = name.rsplit('/').next().unwrap();
            name != TOKENS && file != "tests.rs" && !file.ends_with("_tests.rs")
        })
        .collect();
    assert!(
        !files.is_empty(),
        "no source files under {}",
        root.display()
    );
    files
        .into_iter()
        .map(|(name, file)| {
            let source = fs::read_to_string(file).unwrap();
            let in_design = name.starts_with("src/design/");
            (name, findings(&source, in_design))
        })
        .collect()
}

fn read_list(text: &str) -> BTreeMap<String, usize> {
    text.lines()
        .map(|line| {
            let (path, count) = line.rsplit_once(' ').expect("`path count` in the list");
            (path.into(), count.parse().expect("a count in the list"))
        })
        .collect()
}

/// The list with every count brought down to what is there; none goes up and none is new.
fn lowered(
    list: &BTreeMap<String, usize>,
    found: &BTreeMap<String, Vec<Finding>>,
) -> BTreeMap<String, usize> {
    list.iter()
        .map(|(path, &count)| (path.clone(), count.min(found.get(path).map_or(0, Vec::len))))
        .filter(|&(_, count)| count > 0)
        .collect()
}

/// What is wrong when the files and the list disagree.
fn complaints(
    list: &BTreeMap<String, usize>,
    found: &BTreeMap<String, Vec<Finding>>,
) -> Vec<String> {
    let mut complaints = Vec::new();
    for (path, values) in found {
        let allowed = list.get(path).copied().unwrap_or(0);
        if values.len() > allowed {
            complaints.push(format!(
                "{path} has {} raw values, {allowed} allowed:",
                values.len()
            ));
            complaints.extend(
                values
                    .iter()
                    .map(|f| format!("  {path}:{} {}: use {}", f.line, f.what, f.instead)),
            );
        }
    }
    for (path, &allowed) in list {
        let count = found.get(path).map_or(0, Vec::len);
        if count < allowed {
            complaints.push(format!(
                "{path} has {count} raw values, the list says {allowed}: lower the number in \
                 {LIST}, or run with LOWER_DESIGN_VALUES=1"
            ));
        }
    }
    complaints
}

#[test]
fn no_file_has_more_raw_values_than_listed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let found = scan(root);
    let mut list = read_list(&fs::read_to_string(root.join(LIST)).unwrap());
    if std::env::var_os("LOWER_DESIGN_VALUES").is_some() {
        list = lowered(&list, &found);
        let text: String = list.iter().map(|(p, c)| format!("{p} {c}\n")).collect();
        fs::write(root.join(LIST), text).unwrap();
    }
    let complaints = complaints(&list, &found);
    assert!(complaints.is_empty(), "\n{}\n", complaints.join("\n"));
}

/// The findings as `line what`.
fn found(source: &str) -> Vec<String> {
    findings(source, false)
        .iter()
        .map(|f| format!("{} {}", f.line, f.what))
        .collect()
}

#[test]
fn every_kind_of_raw_value_is_found_with_its_line() {
    for (source, what) in [
        ("Color::srgb(0x123456)", "Color::srgb"),
        ("Color::srgba(0x123456ff)", "Color::srgba"),
        ("rune::Color::srgb_u8(1, 2, 3)", "Color::srgb_u8"),
        ("Color::srgba_u8(1, 2, 3, 4)", "Color::srgba_u8"),
        ("Color::p3(1., 0., 0.)", "Color::p3"),
        ("Color::p3a(1., 0., 0., 1.)", "Color::p3a"),
        ("Color::from_oklab([0.5, 0., 0., 1.])", "Color::from_oklab"),
        ("Color::WHITE", "Color::WHITE"),
        ("Color::BLACK", "Color::BLACK"),
        ("Color { r: 1., g: 1., b: 1., a: 1. }", "Color { … }"),
        ("Color { a: 0.5, ..t.ink }", "Color { … }"),
        ("rune::hex(\"#fff\")", "hex"),
        ("hex(\"#fff\")", "hex"),
        ("oklch(0.5, 0.1, 20.)", "oklch"),
        ("t.ink.alpha(0.5)", ".alpha(0.5)"),
        ("TextStyle::new(19., 650.)", "TextStyle::new"),
        ("TextStyle { size: 3., ..base }", "TextStyle { … }"),
        (
            "TextStyle { weight: 600., size: 18., ..base }",
            "TextStyle { … }",
        ),
        ("TextStyle { line_height: 24., ..base }", "TextStyle { … }"),
        ("Span::new(0, 5).size(18.)", ".size(18.)"),
        ("Span::new(0, 5).bg(t.sunk, 2.)", ".bg(2.)"),
        ("t.t_body.lh(24.)", ".lh(24.)"),
        ("t.t_body.optical_size(18.)", ".optical_size(18.)"),
        ("span.weight(650.)", ".weight(650.)"),
        ("el.padding(5.)", ".padding(5.)"),
        ("el.padding(8)", ".padding(8)"),
        ("el.px(12f32)", ".px(12f32)"),
        ("el.px(0xf as f32)", ".px(0xf)"),
        ("el.mt(-4.0)", ".mt(4.0)"),
        ("el.set_gap(8.)", ".set_gap(8.)"),
        ("el.radius(if on { 6. } else { 0. })", ".radius(6.)"),
        ("el.padding(t.sp_2 + 4.)", ".padding(4.)"),
        ("el.padding({ let x = 8.; x })", ".padding(8.)"),
        ("el.border(1., t.line)", ".border(1.)"),
        (
            "Outline { width: 2., offset: 1., color: t.line }",
            "Outline",
        ),
        ("TextStroke::new(2., t.line)", "TextStroke"),
        ("el.focus_ring(0., 2., t.accent)", ".focus_ring(2.)"),
        ("el.shadow(0., 3., t.line)", ".shadow(3.)"),
        ("Shadow { y: 1., ..Shadow::default() }", "Shadow"),
        ("Shadow { y, blur, color, ..Shadow::default() }", "Shadow"),
        (
            "Shadow::core_animation(0., 1., 2., t.line)",
            "Shadow::core_animation",
        ),
        ("TextShadow::new(0., 1., 2., ink)", "TextShadow"),
        ("el.blur(16.)", ".blur(16.)"),
        ("el.backdrop_blur(16.)", ".backdrop_blur(16.)"),
        (
            "el.backdrop_blur(BackdropBlur::new(16.))",
            ".backdrop_blur(16.)",
        ),
        ("let b = BackdropBlur::new(16.);", "BackdropBlur::new(16.)"),
        ("vec![el.padding(8.)]", ".padding(8.)"),
    ] {
        assert_eq!(
            found(&format!("\n{source};")),
            [format!("2 {what}")],
            "{source}"
        );
    }
    assert_eq!(found("const GAP: f32 = 8.;\nel.gap(GAP);"), ["2 .gap(GAP)"]);
    assert_eq!(
        found("el.padding(2. * 4.);"),
        ["1 .padding(2.)", "1 .padding(4.)"]
    );
    assert_eq!(
        found("el.gaps(\n    4.,\n    8.,\n)"),
        ["2 .gaps(4.)", "3 .gaps(8.)"]
    );
}

#[test]
fn tokens_zero_and_plain_sizes_pass() {
    let source = "
        const WIDTH: f32 = 348.;
        fn hex(bytes: &[u8]) -> usize { bytes.len() }
        fn part(t: Theme, ink: Color, n: usize, pair: (f32, f32), pads: &[f32]) -> rune::Color {
            let Color { r, .. } = ink;
            let TextStyle { size, .. } = t.t_body;
            let _ = hex(&[]);
            el.padding(t.sp_2).gap(0.).px(0.0e0).py(0.0e-5).mt(-0.).radius(t.r_sm)
                .border(t.line_w, t.line).px(t.sp_1).font(t.t_body).box_shadow(t.sh_1[0])
                .color(ink.alpha(0.)).color(ink.alpha(fade))
                .padding(t.sp_2 * 2.).gap(2. * t.sp_1).px(t.sp_4 / 2.).border(t.line_w * 2., t.line)
                .padding(if n > 1 { t.sp_2 } else { t.sp_1 }).gap(pair.1).px(pads[1])
                .backdrop_blur(BackdropBlur::new(sigma).saturate(saturate))
                .w(WIDTH).h(22.).size(40., 22.).absolute(12., 4.).padding(self.0.sp_1);
            LineFill::new(0, 5).bg(t.sunk);
            Color::TRANSPARENT
        }
        impl Shadow for Card {}
    ";
    assert_eq!(found(source), [] as [String; 0]);
}

#[test]
fn comments_and_strings_do_not_count() {
    let source = r##"
        // Color::srgb(0x000000)
        /* el.padding(5.) /* nested */ TextStyle::new(1., 2.) */
        let a = "Color::srgb(1) .gap(3.) \" .gap(3.)";
        let b = r#"a " .radius(6.)"#;
        let c = ('"', '\'', b'"');
        fn d<'a>(x: &'a str) {}
    "##;
    assert_eq!(found(source), [] as [String; 0]);
    assert_eq!(found(&format!("{source} el.gap(3.)")), ["8 .gap(3.)"]);
}

#[test]
fn test_modules_do_not_count() {
    let source = r#"
        #[cfg(test)]
        mod tests { fn a() { el.padding(5.); } }
        #[cfg(test)]
        pub(crate) mod hidden { fn a() { el.padding(5.); } }
        #[cfg(all(target_os = "macos", test))]
        pub mod more { fn c() { el.gap(2.); } }
        #[cfg(test)]
        pub(crate) fn helper() { el.padding(5.); }
        #[test]
        fn standalone() { el.padding(5.); }
        #[cfg(test)]
        mod elsewhere;
        #[cfg(any(debug_assertions, test))]
        fn kept() { el.padding(9.); }
        #[cfg(all(not(test), target_os = "macos"))]
        fn also_kept() { el.padding(10.); }
        fn b() { el.padding(7.); }
    "#;
    assert_eq!(
        found(source),
        ["15 .padding(9.)", "17 .padding(10.)", "18 .padding(7.)"]
    );
}

#[test]
fn the_design_system_may_name_the_old_rule() {
    let named = "el.px(5.) // app.css .kbd";
    assert!(findings(named, true).is_empty());
    assert_eq!(findings(named, false).len(), 1);
    assert_eq!(findings("el.px(5.)", true).len(), 1);
    assert_eq!(findings("el.px(5.) // the key cap", true).len(), 1);
    assert_eq!(findings("Color::WHITE // app.css .kbd", true).len(), 1);
}

#[test]
fn the_list_only_shrinks() {
    let found = BTreeMap::from([
        ("more".into(), findings("el.gap(1.).gap(2.)", false)),
        ("fewer".into(), findings("el.gap(1.)", false)),
        ("new".into(), findings("el.gap(1.)", false)),
    ]);
    let list = read_list("more 1\nfewer 3\ngone 2\n");
    let said = complaints(&list, &found).join("\n");
    assert!(said.contains("more has 2 raw values, 1 allowed"), "{said}");
    assert!(said.contains("new has 1 raw values, 0 allowed"), "{said}");
    assert!(
        said.contains("new:1 .gap(1.): use a spacing token"),
        "{said}"
    );
    assert!(
        said.contains("fewer has 1 raw values, the list says 3: lower"),
        "{said}"
    );
    assert!(said.contains("gone has 0 raw values"), "{said}");
    assert_eq!(lowered(&list, &found), read_list("more 1\nfewer 1\n"));
}
