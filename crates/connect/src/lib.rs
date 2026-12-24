pub mod huddle;
use axum::{
    Router,
    extract::Query,
    http::{HeaderValue, StatusCode},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as URL};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::oneshot};

const CALLBACK: &str = "http://127.0.0.1:52817/callback";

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
    Version,
    Busy,
    Denied,
    Revoked,
    Timeout,
    Company,
    Identity,
}

fn endpoint(s: &str) -> Result<Url, Error> {
    if s != s.trim() || s.bytes().any(|b| b.is_ascii_control()) {
        return Err(Error::Address);
    }
    let url = Url::parse(s).map_err(|_| Error::Address)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !(url.scheme() == "https"
            || url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "[::1]")))
    {
        return Err(Error::Address);
    }
    Ok(url)
}

pub fn address(s: &str) -> Result<String, Error> {
    let s = s.trim();
    let url = if s.contains("://") {
        endpoint(s)?
    } else if s.starts_with('/') || s.starts_with('\\') {
        return Err(Error::Address);
    } else {
        endpoint(&format!("https://{s}"))?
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
    let auth = endpoint(required(provider, "authorizationEndpoint")?)?;
    let token_url = endpoint(required(provider, "tokenEndpoint")?)?;
    if base.starts_with("https://") && (auth.scheme() != "https" || token_url.scheme() != "https") {
        return Err(Error::Address);
    }
    Ok((client, auth, token_url))
}

fn random<const N: usize>() -> Result<String, Error> {
    let mut data = [0; N];
    getrandom::fill(&mut data).map_err(|_| Error::Unavailable)?;
    Ok(URL.encode(data))
}

async fn read(request: reqwest::RequestBuilder) -> Result<Value, Error> {
    read_response(request, false).await
}

async fn read_response(
    request: reqwest::RequestBuilder,
    allow_company: bool,
) -> Result<Value, Error> {
    decode_response(
        request.send().await.map_err(|_| Error::Unavailable)?,
        allow_company,
    )
    .await
}

async fn credential_read(request: reqwest::RequestBuilder) -> Result<Value, Error> {
    let response = request.send().await.map_err(|_| Error::Unavailable)?;
    if response.status() == StatusCode::UNAUTHORIZED {
        return Err(Error::Revoked);
    }
    decode_response(response, false).await
}
async fn decode_response(res: reqwest::Response, allow_company: bool) -> Result<Value, Error> {
    match res.status() {
        StatusCode::OK => res.json().await.map_err(|_| Error::Unavailable),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Error::Denied),
        StatusCode::CONFLICT
            if allow_company
                && res
                    .json::<Value>()
                    .await
                    .is_ok_and(|v| v["details"]["needsTeam"] == true) =>
        {
            Err(Error::Company)
        }
        _ => Err(Error::Unavailable),
    }
}

async fn authorize(
    mut url: Url,
    client: &str,
    verifier: &str,
    browser: impl FnOnce(Url) -> Result<(), Error>,
) -> Result<String, Error> {
    let state = random::<16>()?;
    url.query_pairs_mut().clear().extend_pairs([
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", CALLBACK),
        ("scope", "openid email profile"),
        ("prompt", "select_account"),
        ("code_challenge", &URL.encode(Sha256::digest(verifier))),
        ("code_challenge_method", "S256"),
        ("state", &state),
    ]);
    let listener = TcpListener::bind("127.0.0.1:52817")
        .await
        .map_err(|_| Error::Busy)?;
    let (tx, rx) = oneshot::channel();
    let tx = Arc::new(Mutex::new(Some(tx)));
    let handler = Router::new().route(
        "/callback",
        get(move |Query(q): Query<Vec<(String, String)>>| async move {
            let fail = (StatusCode::BAD_REQUEST, "Sign-in did not finish.");
            let mut states = q
                .iter()
                .filter(|(k, _)| k == "state")
                .map(|(_, v)| v.as_str());
            if states.next() != Some(state.as_str()) || states.next().is_some() {
                return fail;
            }
            let has_error = q.iter().any(|(k, _)| k == "error");
            let mut codes = q
                .iter()
                .filter(|(k, _)| k == "code")
                .map(|(_, v)| v.as_str());
            let code = match (has_error, codes.next(), codes.next()) {
                (false, Some(c), None) if !c.trim().is_empty() => Some(c.to_owned()),
                _ => None,
            };
            let Some(sender) = tx.lock().unwrap().take() else {
                return fail;
            };
            let ok = code.is_some();
            if sender.send(code).is_err() || !ok {
                return fail;
            }
            (StatusCode::OK, "Signed in. You can close this tab.")
        }),
    );
    browser(url)?;
    // Keep the listener in this future so dropping an attempt immediately frees the fixed port.
    tokio::select! {
        _ = axum::serve(listener, handler) => Err(Error::Unavailable),
        _ = tokio::time::sleep(Duration::from_secs(300)) => Err(Error::Timeout),
        result = rx => result.ok().flatten().ok_or(Error::Denied),
    }
}

impl Login {
    pub async fn start(
        server: &str,
        version: &str,
        browser: impl FnOnce(Url) -> Result<(), Error>,
    ) -> Result<Self, Error> {
        let (http, base) = connect(server, version).await?;
        let provider = read(http.get(format!("{base}/api/join"))).await?;
        let (client, auth, token_url) = provider_config(&base, &provider)?;
        let verifier = random::<32>()?;
        let code = authorize(auth, client, &verifier, browser).await?;
        let reply = read(http.post(token_url).form(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", CALLBACK),
            ("client_id", client),
            ("code_verifier", &verifier),
        ]))
        .await?;
        let token = required(&reply, "id_token")?;
        if HeaderValue::from_str(token).is_err() {
            return Err(Error::Unavailable);
        }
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
        let joined = read_response(
            self.http
                .post(format!("{base}/api/join"))
                .bearer_auth(&self.token)
                .json(&data),
            true,
        )
        .await?;
        let key = required(&joined, "key")?;
        if !valid_key(key) {
            return Err(Error::Unavailable);
        }
        account(&self.http, base, key).await.map_err(|e| {
            if e == Error::Revoked {
                Error::Denied
            } else {
                e
            }
        })
    }
}
async fn connect(server: &str, version: &str) -> Result<(Client, String), Error> {
    let base = address(server)?;
    let http = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .no_proxy()
        .build()
        .map_err(|_| Error::Unavailable)?;
    let status = read(http.get(format!("{base}/api/health"))).await?;
    if status["status"] != "ok" {
        return Err(Error::Unavailable);
    }
    if !hyperidle_domain::version_fits(version.trim(), required(&status, "version")?.trim()) {
        return Err(Error::Version);
    }
    Ok((http, base))
}
pub async fn sign_out(server: &str, version: &str, key: &str) -> Result<(), Error> {
    if address(server)? != server {
        return Err(Error::Address);
    }
    if !valid_key(key) {
        return Err(Error::Identity);
    }
    let (http, base) = connect(server, version).await?;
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
            if reply
                .json::<Value>()
                .await
                .is_ok_and(|data| data["ok"] == true) =>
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
    let (http, base) = connect(server, version).await?;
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
