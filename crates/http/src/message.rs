//! Heads and bodies as bytes: nothing here reads or writes a socket, so a server, a client and a
//! protocol that takes over a connection share it. https://www.rfc-editor.org/rfc/rfc9112.html
use std::{fmt::Write, time::SystemTime};

/// The longest head that is read, and the most fields in one.
pub const MAX_HEAD: usize = 96 * 1024;
const MAX_FIELDS: usize = 100;
const MAX_METHOD: usize = 64;
const MAX_TARGET: usize = 65_534;
/// The longest chunk-size line, and all trailer lines together.
const MAX_LINE: usize = 16 * 1024;

/// Why bytes are not a message, as the status that says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bad {
    Syntax = 400,
    Target = 414,
    TooLarge = 431,
}

/// The fields of a head in the order sent, their names in lower case.
#[derive(Debug, Default, PartialEq)]
pub struct Headers(Vec<(String, Vec<u8>)>);

impl Headers {
    fn of(fields: &[httparse::Header]) -> Self {
        Self(
            fields
                .iter()
                .map(|field| (field.name.to_ascii_lowercase(), field.value.to_vec()))
                .collect(),
        )
    }

    /// Every value sent under `name`, which is in lower case.
    pub fn all<'a>(&'a self, name: &'a str) -> impl DoubleEndedIterator<Item = &'a [u8]> {
        self.0
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, v)| v.as_slice())
    }

    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.0
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_slice())
    }

    /// Whether a comma list in any field `name` holds `token`, in any case.
    pub fn has(&self, name: &str, token: &str) -> bool {
        self.all(name)
            .flat_map(|value| value.split(|b| *b == b','))
            .any(|item| item.trim_ascii().eq_ignore_ascii_case(token.as_bytes()))
    }
}

#[derive(Default, PartialEq)]
pub struct Head {
    pub method: String,
    pub target: String,
    /// HTTP/1.1, not 1.0.
    pub http11: bool,
    pub headers: Headers,
}

/// Method and path only: a query or a field may hold a key or a ticket.
impl std::fmt::Debug for Head {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.method, self.path())
    }
}

impl Head {
    /// The target's path. A target may name the server too: `http://host/path`.
    pub fn path(&self) -> &str {
        let target = self.target.split(['?', '#']).next().unwrap_or_default();
        match target.split_once("://") {
            Some((_, rest)) if !target.starts_with('/') => {
                rest.find('/').map_or("/", |start| &rest[start..])
            }
            _ => target,
        }
    }

    /// What follows the `?`.
    pub fn query(&self) -> Option<&str> {
        let target = self.target.split('#').next().unwrap_or_default();
        target.split_once('?').map(|(_, query)| query)
    }

    /// Whether the connection serves another request after this one.
    pub fn keeps_alive(&self) -> bool {
        !self.headers.has("connection", "close")
            && (self.http11 || self.headers.has("connection", "keep-alive"))
    }

    /// Where a request's body ends. Refuses what two readers could take differently.
    pub fn framing(&self) -> Result<Framing, Bad> {
        let mut hosts = self.headers.all("host");
        let host = hosts.next();
        if hosts.next().is_some() || (self.http11 && host.is_none()) {
            return Err(Bad::Syntax);
        }
        if let Some(host) = host {
            if !valid_host(host) {
                return Err(Bad::Syntax);
            }
            if let Some(authority) = absolute_authority(&self.target)
                && !authority.as_bytes().eq_ignore_ascii_case(host)
            {
                return Err(Bad::Syntax);
            }
        }
        Ok(body_fields(&self.headers, self.http11)?.unwrap_or(Framing::Length(0)))
    }
}

fn is_token(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b))
}

fn valid_host(host: &[u8]) -> bool {
    !host.is_empty()
        && host
            .iter()
            .all(|&b| (0x21..=0x7e).contains(&b) && !matches!(b, b'@' | b'/' | b'\\' | b'?' | b'#'))
}

fn absolute_authority(target: &str) -> Option<&str> {
    let (scheme, rest) = target.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    valid_host(authority.as_bytes()).then_some(authority)
}

/// Whether a line ends in a lone LF, where another reader may not end it. httparse takes one;
/// it refuses a lone CR itself.
fn has_lone_lf(bytes: &[u8]) -> bool {
    bytes.windows(2).any(|w| w[1] == b'\n' && w[0] != b'\r')
}

/// The request head at the start of `buf` and its length; `None` when more bytes are needed.
pub fn request_head(buf: &[u8]) -> Result<Option<(Head, usize)>, Bad> {
    if matches!(buf.first(), Some(b'\r' | b'\n')) {
        return Err(Bad::Syntax);
    }
    let mut fields = [httparse::EMPTY_HEADER; MAX_FIELDS];
    let mut request = httparse::Request::new(&mut fields);
    let length = match request.parse(buf) {
        Ok(httparse::Status::Complete(length)) if length <= MAX_HEAD => {
            if has_lone_lf(&buf[..length]) {
                return Err(Bad::Syntax);
            }
            length
        }
        Ok(httparse::Status::Partial) if buf.len() < MAX_HEAD => {
            if has_lone_lf(buf) {
                return Err(Bad::Syntax);
            }
            return Ok(None);
        }
        Ok(_) | Err(httparse::Error::TooManyHeaders) => return Err(Bad::TooLarge),
        Err(_) => return Err(Bad::Syntax),
    };
    let (Some(method), Some(target), Some(version)) =
        (request.method, request.path, request.version)
    else {
        return Err(Bad::Syntax);
    };
    if method.len() > MAX_METHOD {
        return Err(Bad::Syntax);
    }
    if target.len() > MAX_TARGET {
        return Err(Bad::Target);
    }
    // Visible ASCII only, no fragment; a path, an http(s) address, or `*`.
    if !target
        .bytes()
        .all(|b| (0x21..=0x7e).contains(&b) && b != b'#')
        || !(target.starts_with('/') || target == "*" || absolute_authority(target).is_some())
    {
        return Err(Bad::Syntax);
    }
    let head = Head {
        method: method.to_owned(),
        target: target.to_owned(),
        http11: version == 1,
        headers: Headers::of(request.headers),
    };
    Ok(Some((head, length)))
}

/// The head of an answer.
#[derive(Debug, Default, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub reason: String,
    /// HTTP/1.1, not 1.0.
    pub http11: bool,
    pub headers: Headers,
}

impl Answer {
    /// Whether the connection serves another request once this answer is read.
    pub fn keeps_alive(&self) -> bool {
        !self.headers.has("connection", "close")
            && (self.http11 || self.headers.has("connection", "keep-alive"))
    }

    /// Where the body of an answer to `method` ends; `None` when only closing the connection
    /// ends it. Refuses what two readers could take differently.
    pub fn framing(&self, method: &str) -> Result<Option<Framing>, Bad> {
        if method == "HEAD" || matches!(self.status, 100..=199 | 304) {
            return Ok(Some(Framing::Length(0)));
        }
        if self.status == 204 {
            return match body_fields(&self.headers, self.http11)? {
                None | Some(Framing::Length(0)) => Ok(Some(Framing::Length(0))),
                _ => Err(Bad::Syntax),
            };
        }
        match body_fields(&self.headers, self.http11)? {
            Some(Framing::Chunked) => {
                let coding = self.headers.get("transfer-encoding").unwrap_or_default();
                // Another coding would have to be undone, and none is asked for.
                if !coding.eq_ignore_ascii_case(b"chunked") {
                    return Err(Bad::Syntax);
                }
                Ok(Some(Framing::Chunked))
            }
            framing => Ok(framing),
        }
    }
}

/// The answer's head at the start of `buf` and its length; `None` when more bytes are needed.
pub fn answer_head(buf: &[u8]) -> Result<Option<(Answer, usize)>, Bad> {
    if matches!(buf.first(), Some(b'\r' | b'\n')) {
        return Err(Bad::Syntax);
    }
    let mut fields = [httparse::EMPTY_HEADER; MAX_FIELDS];
    let mut answer = httparse::Response::new(&mut fields);
    let length = match answer.parse(buf) {
        Ok(httparse::Status::Complete(length)) if length <= MAX_HEAD => {
            if has_lone_lf(&buf[..length]) {
                return Err(Bad::Syntax);
            }
            length
        }
        Ok(httparse::Status::Partial) if buf.len() < MAX_HEAD => {
            if has_lone_lf(buf) {
                return Err(Bad::Syntax);
            }
            return Ok(None);
        }
        Ok(_) | Err(httparse::Error::TooManyHeaders) => return Err(Bad::TooLarge),
        Err(_) => return Err(Bad::Syntax),
    };
    let (Some(status @ 100..=599), Some(version)) = (answer.code, answer.version) else {
        return Err(Bad::Syntax);
    };
    let head = Answer {
        status,
        reason: answer.reason.unwrap_or_default().to_owned(),
        http11: version == 1,
        headers: Headers::of(answer.headers),
    };
    Ok(Some((head, length)))
}

/// The body a head's fields announce, if they announce one.
fn body_fields(headers: &Headers, http11: bool) -> Result<Option<Framing>, Bad> {
    let mut lengths = headers.all("content-length");
    let length = lengths.next();
    if lengths.next().is_some() {
        return Err(Bad::Syntax);
    }
    let mut codings = headers.all("transfer-encoding");
    if let Some(coding) = codings.next() {
        let chunked = coding.trim_ascii().eq_ignore_ascii_case(b"chunked");
        if !http11 || length.is_some() || codings.next().is_some() || !chunked {
            return Err(Bad::Syntax);
        }
        return Ok(Some(Framing::Chunked));
    }
    let Some(length) = length else {
        return Ok(None);
    };
    // Digits only: `parse` alone would take a sign.
    if !length.iter().all(u8::is_ascii_digit) {
        return Err(Bad::Syntax);
    }
    str::from_utf8(length)
        .ok()
        .and_then(|digits| digits.parse().ok())
        .map(|length| Some(Framing::Length(length)))
        .ok_or(Bad::Syntax)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    /// No body is a length of 0.
    Length(u64),
    Chunked,
}

/// Takes a body out of the bytes that carry it.
#[derive(Debug)]
pub struct Decoder {
    state: State,
    /// Cumulative chunk-extension bytes across the whole body.
    ext_read: usize,
}

#[derive(Debug)]
enum State {
    Length(u64),
    /// Bytes already scanned in the current chunk-size line.
    ChunkSize(usize),
    ChunkData(u64),
    ChunkEnd,
    /// The trailer bytes read so far, and bytes scanned in the current trailer line.
    Trailers(usize, usize),
    Done,
}

impl Decoder {
    pub fn new(framing: Framing) -> Self {
        Self {
            state: match framing {
                Framing::Length(0) => State::Done,
                Framing::Length(length) => State::Length(length),
                Framing::Chunked => State::ChunkSize(0),
            },
            ext_read: 0,
        }
    }

    /// Whether the body has ended: what follows belongs to the next message.
    pub fn done(&self) -> bool {
        matches!(self.state, State::Done)
    }

    /// Remaining known body or chunk length, if announced.
    pub fn remaining_length(&self) -> Option<u64> {
        match self.state {
            State::Length(left) | State::ChunkData(left) => Some(left),
            _ => None,
        }
    }

    /// One step through `input`: how many of its bytes are used up, and the body bytes among
    /// them. Nothing used up means more input is needed, or that the body has ended.
    pub fn decode<'a>(&mut self, input: &'a [u8]) -> Result<(usize, &'a [u8]), Bad> {
        const NONE: &[u8] = &[];
        match self.state {
            State::Done => Ok((0, NONE)),
            State::Length(left) | State::ChunkData(left) => {
                let take = input.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                let left = left - take as u64;
                self.state = match self.state {
                    State::Length(_) if left == 0 => State::Done,
                    State::Length(_) => State::Length(left),
                    _ if left == 0 => State::ChunkEnd,
                    _ => State::ChunkData(left),
                };
                Ok((take, &input[..take]))
            }
            State::ChunkEnd => match input {
                [b'\r', b'\n', ..] => {
                    self.state = State::ChunkSize(0);
                    Ok((2, NONE))
                }
                [] | [b'\r'] => Ok((0, NONE)),
                _ => Err(Bad::Syntax),
            },
            State::ChunkSize(ref mut scanned) => {
                let Some(length) = line(input, MAX_LINE, scanned)? else {
                    return Ok((0, NONE));
                };
                let head = &input[..length - 2];
                // httparse reads an empty size as 0, which would end the body.
                if head.is_empty()
                    || !head[0].is_ascii_hexdigit()
                    || head.iter().any(|&b| b.is_ascii_control() && b != b'\t')
                {
                    return Err(Bad::Syntax);
                }
                let hex_len = head.iter().take_while(|b| b.is_ascii_hexdigit()).count();
                let ext = head.len() - hex_len;
                if ext > MAX_LINE - self.ext_read {
                    return Err(Bad::Syntax);
                }
                let Ok(httparse::Status::Complete((used, size))) =
                    httparse::parse_chunk_size(&input[..length])
                else {
                    return Err(Bad::Syntax);
                };
                if used != length {
                    return Err(Bad::Syntax);
                }
                self.ext_read += ext;
                self.state = match size {
                    0 => State::Trailers(0, 0),
                    size => State::ChunkData(size),
                };
                Ok((used, NONE))
            }
            State::Trailers(read, ref mut scanned) => {
                let Some(length) = line(input, MAX_LINE - read, scanned)? else {
                    return Ok((0, NONE));
                };
                if length == 2 {
                    self.state = State::Done;
                } else {
                    let field = &input[..length - 2];
                    let Some(colon) = field.iter().position(|&b| b == b':') else {
                        return Err(Bad::Syntax);
                    };
                    if !is_token(&field[..colon])
                        || field[colon + 1..]
                            .iter()
                            .any(|&b| b.is_ascii_control() && b != b'\t')
                    {
                        return Err(Bad::Syntax);
                    }
                    self.state = State::Trailers(read + length, 0);
                }
                Ok((length, NONE))
            }
        }
    }
}

/// The length of the CRLF line at the start of `input`, if all of it is there. A lone CR or LF
/// is refused: some readers would end the line at it.
fn line(input: &[u8], max: usize, scanned: &mut usize) -> Result<Option<usize>, Bad> {
    let input = &input[..input.len().min(max)];
    let end = input[*scanned..]
        .iter()
        .position(|b| matches!(b, b'\r' | b'\n'))
        .map_or(input.len(), |at| *scanned + at);
    match &input[end..] {
        [b'\r', b'\n', ..] => {
            *scanned = 0;
            Ok(Some(end + 2))
        }
        [] | [b'\r'] if input.len() < max => {
            *scanned = end;
            Ok(None)
        }
        _ => Err(Bad::Syntax),
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        422 => "Unprocessable Entity",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "",
    }
}

/// A response's head, with the length of the body that follows it and whether the connection
/// stays open after it.
pub fn response_head(
    status: u16,
    http11: bool,
    fields: &[(&str, String)],
    length: usize,
    keep_alive: bool,
) -> String {
    let version = if http11 { "1.1" } else { "1.0" };
    let mut head = format!("HTTP/{version} {status} {}\r\n", reason(status));
    for (name, value) in fields {
        if !is_token(name.as_bytes())
            || name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("transfer-encoding")
            || name.eq_ignore_ascii_case("connection")
            || name.eq_ignore_ascii_case("date")
            || value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
        {
            continue;
        }
        let _ = write!(head, "{name}: {value}\r\n");
    }
    if !(100..200).contains(&status) && !matches!(status, 204 | 304) {
        let _ = write!(head, "content-length: {length}\r\n");
    }
    // Only what the version would not assume by itself.
    match (http11, keep_alive) {
        (true, false) => head.push_str("connection: close\r\n"),
        (false, true) => head.push_str("connection: keep-alive\r\n"),
        _ => {}
    }
    let _ = write!(head, "date: {}\r\n\r\n", date(SystemTime::now()));
    head
}

/// A moment as RFC 9110 writes it: `Sun, 06 Nov 1994 08:49:37 GMT`.
fn date(at: SystemTime) -> String {
    let utc = hyperidle_domain::dates::utc(at);
    let weekday = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][usize::from(utc.weekday)];
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][usize::from(utc.month) - 1];
    format!(
        "{weekday}, {:02} {month} {:04} {:02}:{:02}:{:02} GMT",
        utc.day, utc.year, utc.hour, utc.minute, utc.second
    )
}

#[cfg(test)]
pub(crate) mod tests;
