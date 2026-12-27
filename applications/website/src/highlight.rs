//! The old site coloured code with Shiki (github-dark). This covers the two
//! languages the docs use, `sh` and `apache`; others stay uncoloured.

use crate::escape;

pub fn block(language: &str, code: &str) -> String {
    let code = code.strip_suffix('\n').unwrap_or(code);
    let lines: Vec<String> = code
        .split('\n')
        .map(|line| match language {
            "sh" | "bash" => shell(line),
            "apache" => apache(line),
            _ => escape(line),
        })
        .collect();
    format!(
        r#"<pre class="code" tabindex="0"><code>{}</code></pre>"#,
        lines.join("\n")
    )
}

fn token(class: char, text: &str) -> String {
    format!(r#"<span class="tk-{class}">{}</span>"#, escape(text))
}

fn is_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
        && word.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// The next word and the rest of the line. Quoted spaces do not end a word.
fn word(line: &str) -> (&str, &str) {
    let mut quote = None;
    let end = line.find(|c: char| {
        match quote {
            Some(open) if c == open => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            _ => {}
        }
        quote.is_none() && c.is_whitespace()
    });
    line.split_at(end.unwrap_or(line.len()))
}

/// `text` in one colour, its `$VARIABLES` left in the plain one.
fn with_variables(class: char, mut text: &str) -> String {
    let mut out = String::new();
    while let Some(start) = text.find('$') {
        let name = text[start + 1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(text.len(), |length| start + 1 + length);
        if start > 0 {
            out += &token(class, &text[..start]);
        }
        out += &escape(&text[start..name]);
        text = &text[name..];
    }
    if !text.is_empty() {
        out += &token(class, text);
    }
    out
}

fn assignment(word: &str) -> Option<String> {
    let (name, value) = word.split_once('=')?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let value = if is_number(value) {
        token('c', value)
    } else {
        with_variables('s', value)
    };
    Some(format!("{name}{}{value}", token('k', "=")))
}

fn shell(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    let (mut command, mut export) = (true, false);
    loop {
        let trimmed = rest.trim_start();
        out += &rest[..rest.len() - trimmed.len()];
        if trimmed.is_empty() {
            return out;
        }
        if trimmed.starts_with('#') {
            return out + &token('m', trimmed);
        }
        let (next, after) = word(trimmed);
        rest = after;
        out += &match assignment(next).filter(|_| command || export) {
            Some(assigned) => assigned,
            None if command && next == "export" => {
                export = true;
                token('k', next)
            }
            None if command && next == "cd" => token('c', next),
            None if command => with_variables('e', next),
            None if next.starts_with('-') || is_number(next) => token('c', next),
            None => with_variables('s', next),
        };
        command = false;
    }
}

fn apache(line: &str) -> String {
    let body = line.trim_start();
    let indent = &line[..line.len() - body.len()];
    if let Some(tag) = body.strip_prefix('<') {
        let (open, tag) = tag.strip_prefix('/').map_or(("<", tag), |t| ("</", t));
        let (tag, close) = tag.strip_suffix('>').map_or((tag, ""), |t| (t, ">"));
        let (name, argument) = tag.split_at(tag.find(' ').unwrap_or(tag.len()));
        let argument = if argument.is_empty() {
            String::new()
        } else {
            token('s', argument)
        };
        let (open, close) = (escape(open), escape(close));
        return format!("{indent}{open}{}{argument}{close}", token('e', name));
    }
    if body.starts_with('#') {
        return token('m', line);
    }
    let mut words = body.split(' ');
    let name = words.next().unwrap_or_default();
    if name.is_empty() {
        return escape(line);
    }
    let mut out = token('k', &format!("{indent}{name}"));
    for next in words {
        out.push(' ');
        out += &match next {
            "on" | "off" | "On" | "Off" => token('e', next),
            _ if is_number(next) => token('c', next),
            _ => escape(next),
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected colours are those of the old site's build (Shiki, github-dark).
    fn marked(language: &str, code: &str) -> String {
        let html = block(language, code);
        let body = html
            .split_once("<code>")
            .unwrap()
            .1
            .strip_suffix("</code></pre>")
            .unwrap();
        body.replace("<span class=\"tk-", "{")
            .replace("\">", ":")
            .replace("</span>", "}")
            .replace("&quot;", "\"")
    }

    #[test]
    fn colours_shell_like_the_old_site() {
        for (code, expected) in [
            (
                "shasum -a 256 -c SHA256SUMS\n",
                "{e:shasum} {c:-a} {c:256} {c:-c} {s:SHA256SUMS}",
            ),
            (
                "export MACOSX_DEPLOYMENT_TARGET=14.0\ncd hyperidle",
                "{k:export} MACOSX_DEPLOYMENT_TARGET{k:=}{c:14.0}\n{c:cd} {s:hyperidle}",
            ),
            (
                "profile=\"$HOME/Studio\"",
                "profile{k:=}{s:\"}$HOME{s:/Studio\"}",
            ),
            (
                "\"$launcher\" join \"$profile\" https://a.example",
                "{e:\"}$launcher{e:\"} {s:join} {s:\"}$profile{s:\"} {s:https://a.example}",
            ),
            (
                "\"/My App/bin\" stop -- # done <now>",
                "{e:\"/My App/bin\"} {s:stop} {c:--} {m:# done &lt;now&gt;}",
            ),
        ] {
            assert_eq!(marked("sh", code), expected, "{code}");
        }
    }

    #[test]
    fn colours_apache_like_the_old_site() {
        assert_eq!(
            marked(
                "apache",
                "<VirtualHost *:443>\n    SSLEngine on\n    Define PORT 3001\n</VirtualHost>\n"
            ),
            "&lt;{e:VirtualHost}{s: *:443}&gt;\n{k:    SSLEngine} {e:on}\n{k:    Define} PORT {c:3001}\n&lt;/{e:VirtualHost}&gt;"
        );
    }

    #[test]
    fn keeps_code_reachable_by_keyboard_and_plain_languages_uncoloured() {
        assert_eq!(
            block("", "a < b\n"),
            "<pre class=\"code\" tabindex=\"0\"><code>a &lt; b</code></pre>"
        );
    }
}
