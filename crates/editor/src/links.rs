//! Which pasted words are web addresses, as the old editor's `linkifyjs` finds them.

use std::collections::HashSet;
use std::sync::LazyLock;

/// The top-level domains, from linkifyjs.
const TLDS: &str = include_str!("tlds.txt");

fn top_level(domain: &str) -> bool {
    static KNOWN: LazyLock<HashSet<&str>> = LazyLock::new(|| TLDS.split_whitespace().collect());
    KNOWN.contains(domain)
}

/// What the text is read as before addresses are looked for: linkifyjs' tokens.
#[derive(Clone, Copy, PartialEq)]
enum Token {
    Num,
    AsciiNum,
    AlphaNum,
    Word,
    UWord,
    Tld,
    UTld,
    Scheme,
    SlashScheme,
    Localhost,
    Emoji,
    Newline,
    Space,
    Open(u8),
    Close(u8),
    At,
    Colon,
    Dot,
    Hyphen,
    Slash,
    Query,
    Tilde,
    /// `,`, `!`, `"` and `;`: in an address, never at its end.
    Stop,
    Percent,
    /// Any other sign: an address may end on it.
    Symbol,
    /// `&*\\`^$=|+#_`, which may also stand before the `@` of a mail address.
    Sign,
    Apostrophe,
}

/// `(`, `)` and their like, as pairs.
const OPEN: &str = "{[(<（「『＜";
const CLOSE: &str = "}])>）」』＞";

fn emoji(c: char) -> bool {
    matches!(u32::from(c), 0x2600..=0x27bf | 0x1f000..=0x1faff)
}

/// The token at the front of `text`, and its length.
fn token(text: &str) -> (Token, usize) {
    let c = text.chars().next().expect("a character");
    let run = |is: &dyn Fn(char) -> bool| text.find(|c| !is(c)).unwrap_or(text.len());
    if let Some(i) = OPEN.chars().position(|o| o == c) {
        return (Token::Open(i as u8), c.len_utf8());
    }
    if let Some(i) = CLOSE.chars().position(|o| o == c) {
        return (Token::Close(i as u8), c.len_utf8());
    }
    let one = match c {
        '\n' => Some(Token::Newline),
        '@' => Some(Token::At),
        ':' => Some(Token::Colon),
        '.' => Some(Token::Dot),
        '-' => Some(Token::Hyphen),
        '/' => Some(Token::Slash),
        '?' => Some(Token::Query),
        '~' => Some(Token::Tilde),
        '\'' => Some(Token::Apostrophe),
        ',' | '!' | '"' | ';' => Some(Token::Stop),
        '%' => Some(Token::Percent),
        '&' | '*' | '\\' | '`' | '^' | '$' | '=' | '|' | '+' | '#' | '_' => Some(Token::Sign),
        _ => None,
    };
    if let Some(one) = one {
        return (one, c.len_utf8());
    }
    if text.starts_with("\r\n") {
        return (Token::Newline, 2);
    }
    if c.is_whitespace() || c == '\u{fffc}' {
        let more = |c: char| (c.is_whitespace() && c != '\r' && c != '\n') || c == '\u{fffc}';
        let rest = &text[c.len_utf8()..];
        let len = rest.find(|c| !more(c)).unwrap_or(rest.len());
        return (Token::Space, c.len_utf8() + len);
    }
    let ascii = |c: char| c.is_ascii_alphanumeric();
    let foreign = |c: char| c.is_alphabetic() && !c.is_ascii();
    if c.is_ascii_digit() {
        let digits = run(&|c| c.is_ascii_digit());
        return match text[digits..].chars().next() {
            Some(c) if c.is_ascii_alphabetic() => (Token::AsciiNum, run(&ascii)),
            Some(c) if c.is_alphabetic() => {
                (Token::AlphaNum, run(&|c| c.is_ascii_digit() || foreign(c)))
            }
            _ => (Token::Num, digits),
        };
    }
    if c.is_ascii_alphabetic() {
        let len = run(&ascii);
        let word = text[..len].to_ascii_lowercase();
        let kind = match word.as_str() {
            _ if word.bytes().any(|b| b.is_ascii_digit()) => Token::AsciiNum,
            "file" | "mailto" => Token::Scheme,
            "http" | "https" | "ftp" | "ftps" => Token::SlashScheme,
            "localhost" => Token::Localhost,
            _ if top_level(&word) => Token::Tld,
            _ => Token::Word,
        };
        return (kind, len);
    }
    if c.is_alphabetic() {
        let len = run(&|c| c.is_ascii_digit() || foreign(c));
        let kind = if text[..len].bytes().any(|b| b.is_ascii_digit()) {
            Token::AlphaNum
        } else if top_level(&text[..len]) {
            Token::UTld
        } else {
            Token::UWord
        };
        return (kind, len);
    }
    if emoji(c) {
        let len = run(&|c| emoji(c) || c == '\u{fe0f}' || c == '\u{200d}');
        return (Token::Emoji, len);
    }
    (Token::Symbol, c.len_utf8())
}

/// Where the reading of an address stands: linkifyjs' parser.
#[derive(Clone, Copy, PartialEq)]
enum State {
    Start,
    Domain,
    Scheme,
    SlashScheme,
    Local,
    LocalAt,
    LocalDot,
    MailDomain,
    MailDot,
    MailHyphen,
    /// A whole mail address.
    Mail,
    Hyphen,
    Dot,
    /// A whole address: a name with a known ending.
    Named,
    Colon,
    /// A whole address with a port.
    Port,
    /// A whole address with more after it, and the same with what cannot end it behind.
    Url,
    Trail,
    /// Inside a bracket of the address: at what may end it, or not.
    Inside(u8, bool),
    SchemeColon,
    SlashColon,
    OneSlash,
    Prefix,
}

fn next(state: State, t: Token) -> Option<State> {
    use State as S;
    use Token as T;
    let domain = matches!(
        t,
        T::Num
            | T::AsciiNum
            | T::AlphaNum
            | T::Word
            | T::UWord
            | T::Tld
            | T::UTld
            | T::Scheme
            | T::SlashScheme
            | T::Localhost
            | T::Emoji
    );
    let ending = matches!(t, T::Tld | T::UTld);
    // What a mail address may hold before its `@`, besides names.
    let local = matches!(
        t,
        T::Sign
            | T::Apostrophe
            | T::Query
            | T::Slash
            | T::Symbol
            | T::Tilde
            | T::Percent
            | T::Hyphen
    ) || matches!(t, T::Open(0) | T::Close(0));
    // What may end the path of an address, and what may not.
    let ends = domain
        || matches!(
            t,
            T::At | T::Sign | T::Hyphen | T::Slash | T::Symbol | T::Tilde
        );
    let goes_on = matches!(
        t,
        T::Apostrophe
            | T::Colon
            | T::Dot
            | T::Stop
            | T::Percent
            | T::Query
            | T::Open(_)
            | T::Close(_)
    );
    let localpart = |t: Token| match t {
        T::At => Some(S::LocalAt),
        T::Dot => Some(S::LocalDot),
        _ if domain || local => Some(S::Local),
        _ => None,
    };
    let after_name = || match t {
        T::Dot => Some(S::Dot),
        T::Hyphen => Some(S::Hyphen),
        T::At => Some(S::LocalAt),
        _ if domain => Some(S::Domain),
        _ if local => Some(S::Local),
        _ => None,
    };
    match state {
        S::Start => match t {
            T::Localhost => Some(S::Named),
            T::Scheme => Some(S::Scheme),
            T::SlashScheme => Some(S::SlashScheme),
            T::Tilde => Some(S::Local),
            _ => domain.then_some(S::Domain),
        },
        S::Domain => after_name(),
        S::Scheme | S::SlashScheme => match t {
            T::At => Some(S::LocalAt),
            T::Dot => Some(S::Dot),
            T::Hyphen => Some(S::Hyphen),
            T::Colon if state == S::Scheme => Some(S::SchemeColon),
            T::Colon => Some(S::SlashColon),
            _ => domain.then_some(S::Domain),
        },
        S::Local => localpart(t),
        S::LocalDot => (domain || local).then_some(S::Local),
        S::LocalAt if t == T::Localhost => Some(S::Mail),
        S::LocalAt => domain.then_some(S::MailDomain),
        S::MailDomain | S::Mail => match t {
            T::Dot => Some(S::MailDot),
            T::Hyphen => Some(S::MailHyphen),
            _ => domain.then_some(S::MailDomain),
        },
        S::MailDot if ending => Some(S::Mail),
        S::MailDot => domain.then_some(S::MailDomain),
        S::MailHyphen if t == T::Hyphen => Some(S::MailHyphen),
        S::MailHyphen => domain.then_some(S::MailDomain),
        S::Hyphen if t == T::Hyphen => Some(S::Hyphen),
        S::Hyphen if domain => Some(S::Domain),
        S::Hyphen => localpart(t),
        S::Dot if ending => Some(S::Named),
        S::Dot if domain => Some(S::Domain),
        S::Dot => local.then_some(S::Local),
        S::Named => match t {
            T::Colon => Some(S::Colon),
            T::Slash => Some(S::Url),
            _ => after_name(),
        },
        S::Colon => (t == T::Num).then_some(S::Port),
        S::Port => (t == T::Slash).then_some(S::Url),
        S::Url | S::Trail => match t {
            T::Open(pair) => Some(S::Inside(pair, false)),
            _ if goes_on => Some(S::Trail),
            _ => ends.then_some(S::Url),
        },
        S::Inside(pair, _) => match t {
            T::Close(c) if c == pair => Some(S::Url),
            _ if goes_on => Some(S::Inside(pair, false)),
            _ => ends.then_some(S::Inside(pair, true)),
        },
        S::SchemeColon => (domain || matches!(t, T::Slash | T::Query)).then_some(S::Url),
        S::SlashColon => (t == T::Slash).then_some(S::OneSlash),
        S::OneSlash => (t == T::Slash).then_some(S::Prefix),
        S::Prefix => (ends || matches!(t, T::Slash | T::Percent)).then_some(S::Url),
    }
}

const SKIP: usize = 128;

/// The addresses in `text`: where each starts and ends, and the address it links to.
pub(crate) fn find(text: &str) -> Vec<(usize, usize, String)> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let (kind, len) = token(&text[at..]);
        tokens.push((kind, at, at + len));
        at += len;
    }
    let mut out = Vec::new();
    let mut first = 0;
    while first < tokens.len() {
        let mut state = State::Start;
        let mut found = None;
        let mut endless = false;
        for (i, &(kind, _, _)) in tokens.iter().enumerate().skip(first) {
            let Some(to) = next(state, kind) else {
                break;
            };
            state = to;
            // No address is this long before it first could end: without the limit a run of
            // "a.a.a." is read over again from each of its words.
            if found.is_none() && i - first > 2 * SKIP {
                endless = true;
                break;
            }
            let whole = matches!(
                state,
                State::Mail | State::Named | State::Port | State::Url | State::Inside(_, true)
            );
            if whole {
                found = Some((i, state));
            }
        }
        let Some((last, state)) = found else {
            first += if endless { SKIP } else { 1 };
            continue;
        };
        let (start, end) = (tokens[first].1, tokens[last].2);
        let value = &text[start..end];
        let protocol = tokens[first].0 != Token::Localhost
            && tokens.get(first + 1).is_some_and(|t| t.0 == Token::Colon);
        let href = if state == State::Mail {
            format!("mailto:{value}")
        } else if protocol {
            value.to_owned()
        } else {
            format!("http://{value}")
        };
        out.push((start, end, href));
        first = last + 1;
    }
    out
}

/// Whether TipTap makes a link of this on its own: not a bare number address.
pub(crate) fn auto(address: &str) -> bool {
    let scheme = address.split_once(':').is_some_and(|(s, rest)| {
        !s.is_empty()
            && s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
            && (rest.starts_with("//") || !address.contains('@'))
    });
    if scheme {
        return true;
    }
    let host = address.rsplit('@').next().unwrap_or(address);
    let host = host.split(['/', '?', '#', ':']).next().unwrap_or("");
    let number = host.split('.').count() == 4
        && host
            .split('.')
            .all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()));
    !number && host.contains('.')
}
