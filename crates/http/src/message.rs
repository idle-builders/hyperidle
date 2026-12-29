//! Heads and bodies as bytes: nothing here reads or writes a socket, so a server, a client and a
//! protocol that takes over a connection share it. https://www.rfc-editor.org/rfc/rfc9112.html
use std::{fmt::Write, time::SystemTime};

/// The longest head that is read, and the most fields in one.
pub const MAX_HEAD: usize = 8192 + 4096 * 100;
const MAX_FIELDS: usize = 100;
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
    /// Every value sent under `name`, which is in lower case.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a [u8]> {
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

#[derive(Debug, Default, PartialEq)]
pub struct Head {
    pub method: String,
    pub target: String,
    /// HTTP/1.1, not 1.0.
    pub http11: bool,
    pub headers: Headers,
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
        let hosts = self.headers.all("host").count();
        if hosts > 1 || self.http11 && hosts == 0 {
            return Err(Bad::Syntax);
        }
        let mut lengths = self.headers.all("content-length");
        let length = lengths.next();
        if lengths.next().is_some() {
            return Err(Bad::Syntax);
        }
        let mut codings = self.headers.all("transfer-encoding");
        if let Some(coding) = codings.next() {
            let chunked_last = coding
                .rsplit(|b| *b == b',')
                .next()
                .is_some_and(|last| last.trim_ascii().eq_ignore_ascii_case(b"chunked"));
            if !self.http11 || length.is_some() || codings.next().is_some() || !chunked_last {
                return Err(Bad::Syntax);
            }
            return Ok(Framing::Chunked);
        }
        let Some(length) = length else {
            return Ok(Framing::Length(0));
        };
        // Digits only: `parse` alone would take a sign.
        if !length.iter().all(u8::is_ascii_digit) {
            return Err(Bad::Syntax);
        }
        str::from_utf8(length)
            .ok()
            .and_then(|digits| digits.parse().ok())
            .map(Framing::Length)
            .ok_or(Bad::Syntax)
    }
}

/// The request head at the start of `buf` and its length; `None` when more bytes are needed.
pub fn request_head(buf: &[u8]) -> Result<Option<(Head, usize)>, Bad> {
    let mut fields = [httparse::EMPTY_HEADER; MAX_FIELDS];
    let mut request = httparse::Request::new(&mut fields);
    let length = match request.parse(buf) {
        Ok(httparse::Status::Complete(length)) if length <= MAX_HEAD => length,
        Ok(httparse::Status::Partial) if buf.len() < MAX_HEAD => return Ok(None),
        Ok(_) | Err(httparse::Error::TooManyHeaders) => return Err(Bad::TooLarge),
        Err(_) => return Err(Bad::Syntax),
    };
    let (Some(method), Some(target), Some(version)) =
        (request.method, request.path, request.version)
    else {
        return Err(Bad::Syntax);
    };
    if target.len() > MAX_TARGET {
        return Err(Bad::Target);
    }
    // A path, the whole address, or `*`.
    if !(target.starts_with('/') || target == "*" || target.contains("://")) {
        return Err(Bad::Syntax);
    }
    let headers = request
        .headers
        .iter()
        .map(|field| (field.name.to_ascii_lowercase(), field.value.to_vec()))
        .collect();
    let head = Head {
        method: method.to_owned(),
        target: target.to_owned(),
        http11: version == 1,
        headers: Headers(headers),
    };
    Ok(Some((head, length)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    /// No body is a length of 0.
    Length(u64),
    Chunked,
}

/// Takes a body out of the bytes that carry it.
#[derive(Debug)]
pub struct Decoder(State);

#[derive(Debug)]
enum State {
    Length(u64),
    ChunkSize,
    ChunkData(u64),
    ChunkEnd,
    /// The trailer bytes read so far.
    Trailers(usize),
    Done,
}

impl Decoder {
    pub fn new(framing: Framing) -> Self {
        Self(match framing {
            Framing::Length(0) => State::Done,
            Framing::Length(length) => State::Length(length),
            Framing::Chunked => State::ChunkSize,
        })
    }

    /// Whether the body has ended: what follows belongs to the next message.
    pub fn done(&self) -> bool {
        matches!(self.0, State::Done)
    }

    /// One step through `input`: how many of its bytes are used up, and the body bytes among
    /// them. Nothing used up means more input is needed, or that the body has ended.
    pub fn decode<'a>(&mut self, input: &'a [u8]) -> Result<(usize, &'a [u8]), Bad> {
        const NONE: &[u8] = &[];
        match self.0 {
            State::Done => Ok((0, NONE)),
            State::Length(left) | State::ChunkData(left) => {
                let take = input.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                let left = left - take as u64;
                self.0 = match self.0 {
                    State::Length(_) if left == 0 => State::Done,
                    State::Length(_) => State::Length(left),
                    _ if left == 0 => State::ChunkEnd,
                    _ => State::ChunkData(left),
                };
                Ok((take, &input[..take]))
            }
            State::ChunkEnd => match input {
                [b'\r', b'\n', ..] => {
                    self.0 = State::ChunkSize;
                    Ok((2, NONE))
                }
                [] | [b'\r'] => Ok((0, NONE)),
                _ => Err(Bad::Syntax),
            },
            State::ChunkSize => {
                let Some(length) = line(input, MAX_LINE)? else {
                    return Ok((0, NONE));
                };
                // httparse reads an empty size as 0, which would end the body.
                if !input[0].is_ascii_hexdigit() {
                    return Err(Bad::Syntax);
                }
                let Ok(httparse::Status::Complete((used, size))) =
                    httparse::parse_chunk_size(&input[..length])
                else {
                    return Err(Bad::Syntax);
                };
                self.0 = match size {
                    0 => State::Trailers(0),
                    size => State::ChunkData(size),
                };
                Ok((used, NONE))
            }
            State::Trailers(read) => {
                let Some(length) = line(input, MAX_LINE - read)? else {
                    return Ok((0, NONE));
                };
                self.0 = match length {
                    2 => State::Done,
                    // Trailer fields are passed over, but must look like fields.
                    _ if input[..length].contains(&b':') => State::Trailers(read + length),
                    _ => return Err(Bad::Syntax),
                };
                Ok((length, NONE))
            }
        }
    }
}

/// The length of the CRLF line at the start of `input`, if all of it is there. A lone line feed
/// is refused: some readers would end the line at it.
fn line(input: &[u8], max: usize) -> Result<Option<usize>, Bad> {
    match input.iter().take(max).position(|b| *b == b'\n') {
        Some(end) if end > 0 && input[end - 1] == b'\r' => Ok(Some(end + 1)),
        Some(_) => Err(Bad::Syntax),
        None if input.len() < max => Ok(None),
        None => Err(Bad::Syntax),
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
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
        if value.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            continue;
        }
        let _ = write!(head, "{name}: {value}\r\n");
    }
    let _ = write!(head, "content-length: {length}\r\n");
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
