use hyperidle_domain::base64;
use hyperidle_domain::sha::Sha256;
use hyperidle_http::{Head, Response};
use reqwest::{Client, StatusCode, Url, header::HeaderValue};
use serde_json::{Value, json};
use std::{sync::Mutex, time::Duration};
use tokio::{net::TcpListener, sync::oneshot};

// The identity provider knows this one address.
const CALLBACK_PORT: u16 = 52817;
/// Largest JSON response read from a remote server or identity provider.
const MAX_RESPONSE: usize = 4 * 1024 * 1024;

async fn read_json(mut res: reqwest::Response) -> Option<Value> {
    if res
        .content_length()
        .is_some_and(|len| len > MAX_RESPONSE as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        if chunk.len() > MAX_RESPONSE - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

#[derive(Clone)]
pub struct Login {
    http: Client,
    base: String,
    token: String,
}

pub struct Account {
    pub address: String,
    pub team: String,
    pub person: String,
    pub key: String,
}

#[derive(Debug, PartialEq)]
pub enum Error {
    Address,
    Unavailable,
    Busy,
    Denied,
    Revoked,
    Timeout,
    /// A new server asks for its company's name, in its own words.
    Company(String),
    /// The server no longer takes the sign-in.
    Expired(String),
    Identity,
    /// The server at this address could not be reached.
    Unanswered(String),
    NoSignIn,
    SignInService,
    /// The words the sign-in service or the server gave.
    Refused(String),
    Unfinished,
    Listen,
    NoToken,
    Outdated {
        app: String,
        server: String,
    },
}

/// The sentence a person who is joining reads.
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unanswered(address) => return write!(f, "{address} did not answer."),
            Self::Outdated { app, server } => {
                return write!(
                    f,
                    "Please update HyperIdle to work with this server. (desktop: {app}, server: {server})"
                );
            }
            Self::Refused(words) | Self::Company(words) | Self::Expired(words) => words,
            Self::Address => "That is not a server address.",
            Self::NoSignIn => "This server has no sign-in, so nobody can join it.",
            Self::SignInService => "The server's sign-in service did not answer.",
            Self::Unfinished => "The sign-in did not finish.",
            Self::Timeout => "The sign-in took too long.",
            Self::Busy => {
                "Another program is using the port HyperIdle needs to sign you in. Close it and try again."
            }
            Self::Listen => "HyperIdle could not start listening for the sign-in. Try again.",
            Self::NoToken => "The sign-in service gave no ID token.",
            Self::Denied => "Sign-in was declined. Try again.",
            Self::Unavailable
            | Self::Revoked
            | Self::Identity => "Couldn’t sign in. Check the address and try again.",
        })
    }
}

fn parse_url(s: &str, allow_any_http: bool) -> Result<Url, Error> {
    if s != s.trim() || s.bytes().any(|b| b.is_ascii_control()) {
        return Err(Error::Address);
    }
    let url = Url::parse(s).map_err(|_| Error::Address)?;
    let scheme_ok = match url.scheme() {
        "https" => true,
        "http" if allow_any_http => true,
        "http" => matches!(url.host_str(), Some("127.0.0.1" | "[::1]")),
        _ => false,
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !scheme_ok
        || url.host_str().is_none()
    {
        return Err(Error::Address);
    }
    Ok(url)
}

pub fn address(s: &str) -> Result<String, Error> {
    let s = s.trim();
    let url = if s.contains("://") {
        parse_url(s, true)?
    } else if s.starts_with('/') || s.starts_with('\\') {
        return Err(Error::Address);
    } else {
        parse_url(&format!("https://{s}"), true)?
    };
    if url.query().is_some() {
        return Err(Error::Address);
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

fn non_empty<'a>(data: &'a Value, key: &str) -> Option<&'a str> {
    data[key].as_str().filter(|v| !v.trim().is_empty())
}

fn valid_field<'a>(data: &'a Value, key: &str) -> Option<&'a str> {
    data[key]
        .as_str()
        .filter(|v| !v.is_empty() && *v == v.trim() && !v.chars().any(char::is_control))
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic())
}

fn required<'a>(data: &'a Value, key: &str) -> Result<&'a str, Error> {
    non_empty(data, key).ok_or(Error::Unavailable)
}

fn provider_config<'a>(base: &str, provider: &'a Value) -> Result<(&'a str, Url, Url), Error> {
    let client = required(provider, "clientId")?;
    let auth = parse_url(required(provider, "authorizationEndpoint")?, false)?;
    let token_url = parse_url(required(provider, "tokenEndpoint")?, false)?;
    if base.starts_with("https://") && (auth.scheme() != "https" || token_url.scheme() != "https") {
        return Err(Error::Address);
    }
    Ok((client, auth, token_url))
}

fn random<const N: usize>() -> Result<String, Error> {
    let mut data = [0; N];
    hyperidle_domain::random::fill(&mut data).map_err(|_| Error::Unavailable)?;
    Ok(base64::encode_url(data))
}

async fn credential_read(request: reqwest::RequestBuilder) -> Result<Value, Error> {
    let response = request.send().await.map_err(|_| Error::Unavailable)?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Err(Error::Revoked);
    }
    decode_response(response).await
}
async fn decode_response(res: reqwest::Response) -> Result<Value, Error> {
    match res.status() {
        StatusCode::OK => read_json(res).await.ok_or(Error::Unavailable),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::Denied),
        _ => Err(Error::Unavailable),
    }
}

/// A request to the server itself, so that silence can name the address.
async fn ask(request: reqwest::RequestBuilder, base: &str) -> Result<reqwest::Response, Error> {
    request
        .send()
        .await
        .map_err(|_| Error::Unanswered(base.to_owned()))
}

async fn authorize(
    mut url: Url,
    client: &str,
    verifier: &str,
    port: u16,
    browser: impl FnOnce(Url) -> Result<(), Error>,
) -> Result<(String, String), Error> {
    let state = random::<16>()?;
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AddrInUse => Error::Busy,
            _ => Error::Listen,
        })?;
    let port = listener.local_addr().map_err(|_| Error::Listen)?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    url.query_pairs_mut().clear().extend_pairs([
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", redirect.as_str()),
        ("scope", "openid profile"),
        ("prompt", "select_account"),
        (
            "code_challenge",
            &base64::encode_url(Sha256::digest(verifier)),
        ),
        ("code_challenge_method", "S256"),
        ("state", &state),
    ]);
    let (tx, rx) = oneshot::channel();
    let tx = Mutex::new(Some(tx));
    let expected_host = format!("127.0.0.1:{port}");
    let server = hyperidle_http::serve(listener, std::future::pending(), move |request| {
        let response = callback(&request.head, &expected_host, &state, &tx);
        Box::pin(std::future::ready(response))
    });
    browser(url)?;
    // Keep the listener in this future so dropping an attempt immediately frees the fixed port.
    tokio::select! {
        () = server => Err(Error::Listen),
        _ = tokio::time::sleep(Duration::from_secs(300)) => Err(Error::Timeout),
        result = rx => Ok((result.unwrap_or(Err(Error::Unfinished))?, redirect)),
    }
}

type Code = oneshot::Sender<Result<String, Error>>;

/// Answers the browser that the sign-in page sent back.
fn callback(head: &Head, expected_host: &str, state: &str, tx: &Mutex<Option<Code>>) -> Response {
    if !head
        .headers
        .get("host")
        .is_some_and(|h| h.eq_ignore_ascii_case(expected_host.as_bytes()))
    {
        return Response::new(403);
    }
    if head.path() != "/callback" {
        return Response::new(404);
    }
    if head.method != "GET" {
        return Response::new(405).with("allow", "GET");
    }
    let fail = Response::text(400, "Sign-in did not finish.");
    let mut query = Url::parse("http://127.0.0.1/").expect("a fixed URL");
    query.set_query(head.query());
    let q: Vec<(String, String)> = query.query_pairs().into_owned().collect();
    let mut states = q
        .iter()
        .filter(|(k, _)| k == "state")
        .map(|(_, v)| v.as_str());
    let state_ok = match (states.next(), states.next()) {
        (Some(got), None) => hyperidle_domain::same_bytes(got.as_bytes(), state.as_bytes()),
        _ => false,
    };
    if !state_ok {
        return fail;
    }
    let value = |name: &str| q.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    let mut codes = q
        .iter()
        .filter(|(k, _)| k == "code")
        .map(|(_, v)| v.as_str());
    let code = match (value("error"), codes.next(), codes.next()) {
        (None, Some(c), None) if !c.trim().is_empty() => Ok(c.to_owned()),
        (Some(error), ..) if !error.is_empty() => Err(Error::Refused(
            value("error_description")
                .map(str::trim)
                .filter(|words| !words.is_empty())
                .map_or_else(|| format!("Sign-in denied: {error}"), str::to_owned),
        )),
        _ => Err(Error::Unfinished),
    };
    let Some(sender) = tx.lock().unwrap().take() else {
        return fail;
    };
    let ok = code.is_ok();
    if sender.send(code).is_err() || !ok {
        return fail;
    }
    Response::text(200, "Signed in. You can close this tab.")
}

impl Login {
    pub async fn start(
        server: &str,
        browser: impl FnOnce(Url) -> Result<(), Error>,
    ) -> Result<Self, Error> {
        Self::start_at(server, CALLBACK_PORT, browser).await
    }

    /// `start` with the callback on another port; 0 takes a free one. For tests, which must not
    /// meet each other or a running app on the one port.
    #[doc(hidden)]
    pub async fn start_at(
        server: &str,
        port: u16,
        browser: impl FnOnce(Url) -> Result<(), Error>,
    ) -> Result<Self, Error> {
        let (http, mut base) = client(server)?;
        // The desktop removed one slash. Any left belong to the join path.
        base.push_str(&server[server.trim_end_matches('/').len()..]);
        let found = ask(http.get(format!("{base}/api/join")), &base).await?;
        let provider: Value = match found.status() {
            StatusCode::OK => read_json(found).await.ok_or(Error::SignInService)?,
            StatusCode::NOT_FOUND => return Err(Error::NoSignIn),
            _ => return Err(Error::SignInService),
        };
        // The desktop checks the version on opening the signed-in workspace.
        let (client, auth, token_url) = provider_config(&base, &provider)?;
        let verifier = random::<32>()?;
        let (code, redirect) = authorize(auth, client, &verifier, port, browser).await?;
        let token_reply = http
            .post(token_url)
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", &redirect),
                ("client_id", client),
                ("code_verifier", &verifier),
            ])
            .send()
            .await
            // The old app showed its runtime's own words here.
            .map_err(|_| Error::Refused("fetch failed".into()))?;
        let reply: Value = read_json(token_reply).await.unwrap_or_default();
        let token = non_empty(&reply, "id_token")
            .filter(|token| HeaderValue::from_str(token).is_ok())
            .ok_or(Error::NoToken)?;
        Ok(Self {
            http,
            base,
            token: token.to_owned(),
        })
    }

    pub async fn join(&self, company: Option<&str>) -> Result<Account, Error> {
        let data = match company.map(str::trim).filter(|c| !c.is_empty()) {
            Some(company) => json!({ "company": company }),
            None => json!({}),
        };
        let base = &self.base;
        let request = self
            .http
            .post(format!("{base}/api/join"))
            .bearer_auth(&self.token)
            .json(&data);
        let reply = ask(request, base).await?;
        let status = reply.status();
        let joined: Value = read_json(reply).await.unwrap_or_default();
        let Some(key) = non_empty(&joined, "key").filter(|_| status == StatusCode::OK) else {
            let words = joined["error"].as_str().unwrap_or("That did not work.");
            return Err(if joined["details"]["needsTeam"] == true {
                Error::Company(words.to_owned())
            } else if status == StatusCode::UNAUTHORIZED {
                Error::Expired(words.to_owned())
            } else {
                Error::Refused(words.to_owned())
            });
        };
        if !valid_key(key) {
            return Err(Error::Unavailable);
        }
        account(&self.http, base.trim_end_matches('/'), key)
            .await
            .map_err(|e| {
                if e == Error::Revoked {
                    Error::Denied
                } else {
                    e
                }
            })
    }
}
fn client(server: &str) -> Result<(Client, String), Error> {
    let base = address(server)?;
    let http = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .no_proxy()
        .build()
        .map_err(|_| Error::Unavailable)?;
    Ok((http, base))
}
async fn check_version(http: &Client, base: &str, version: &str) -> Result<(), Error> {
    let health = ask(http.get(format!("{base}/api/health")), base).await?;
    let status = decode_response(health).await?;
    if status["status"] != "ok" {
        return Err(Error::Unavailable);
    }
    // A server that names no version is not held to one.
    let (app, server) = (version.trim(), status["version"].as_str().map(str::trim));
    match server {
        Some(server) if !hyperidle_domain::version_fits(app, server) => Err(Error::Outdated {
            app: app.to_owned(),
            server: server.to_owned(),
        }),
        _ => Ok(()),
    }
}
pub async fn sign_out(server: &str, version: &str, key: &str) -> Result<(), Error> {
    if address(server)? != server {
        return Err(Error::Address);
    }
    if !valid_key(key) {
        return Err(Error::Identity);
    }
    let (http, base) = client(server)?;
    check_version(&http, &base, version).await?;
    let reply = http
        .post(format!("{base}/api/auth/sign-out"))
        .header("X-API-Key", key)
        .send()
        .await
        .map_err(|_| Error::Unavailable)?;
    match reply.status() {
        StatusCode::UNAUTHORIZED => Ok(()),
        StatusCode::FORBIDDEN => Err(Error::Denied),
        StatusCode::OK
            if read_json(reply)
                .await
                .is_some_and(|data| data["ok"] == true) =>
        {
            Ok(())
        }
        _ => Err(Error::Unavailable),
    }
}
pub async fn verify(
    server: &str,
    version: &str,
    key: &str,
    person: &str,
    team: &str,
) -> Result<(), Error> {
    if address(server)? != server {
        return Err(Error::Address);
    }
    if !valid_key(key) {
        return Err(Error::Identity);
    }
    let (http, base) = client(server)?;
    check_version(&http, &base, version).await?;
    let found = account(&http, &base, key).await?;
    if found.address != server || found.person != person || found.team != team {
        return Err(Error::Identity);
    }
    Ok(())
}
async fn account(http: &Client, base: &str, key: &str) -> Result<Account, Error> {
    if !valid_key(key) {
        return Err(Error::Identity);
    }
    let auth = credential_read(
        http.get(format!("{base}/api/health/auth"))
            .header("X-API-Key", key),
    )
    .await?;
    if auth["status"] != "ok" {
        return Err(Error::Identity);
    }
    let person = valid_field(&auth, "userId").ok_or(Error::Identity)?;
    let current = credential_read(
        http.post(format!("{base}/api/actions/open_user"))
            .header("X-API-Key", key)
            .json(&json!({})),
    )
    .await?;
    let user = &current["data"]["user"];
    if current["ok"] != true || user["id"] != person || user["kind"] != "human" {
        return Err(Error::Identity);
    }
    let mut globals = user["teams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["isGlobal"] == true);
    let team = match (globals.next(), globals.next()) {
        (Some(t), None) => valid_field(t, "id"),
        _ => None,
    }
    .ok_or(Error::Identity)?;
    Ok(Account {
        address: base.to_owned(),
        team: team.into(),
        person: person.into(),
        key: key.into(),
    })
}

#[cfg(test)]
mod tests;
