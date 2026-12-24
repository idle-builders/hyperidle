use super::*;
use axum::{body::Bytes, extract::rejection::BytesRejection, http::HeaderMap};
use jsonwebtoken::{
    Algorithm, DecodingKey, Header, Validation, decode, decode_header,
    jwk::{Jwk, KeyOperations, PublicKeyUse},
};
use reqwest::{Client, Url};
use std::time::Duration;
use tokio::sync::OnceCell;

const MAX_PROVIDER_BODY: usize = 256 * 1024;

struct Provider {
    issuer: String,
    auth: String,
    token: String,
    keys: String,
}

#[derive(Clone)]
pub(super) struct SignIn {
    issuer: String,
    allow_loopback_http: bool,
    client_id: String,
    http: Client,
    provider: Arc<OnceCell<Provider>>,
}

fn valid_url(input: &str, allow_loopback_http: bool) -> bool {
    if input.is_empty() || input != input.trim() || input.chars().any(char::is_control) {
        return false;
    }
    Url::parse(input).is_ok_and(|url| {
        url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && (url.scheme() == "https"
                || (allow_loopback_http
                    && url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))))
    })
}

fn bad_provider() -> Failure {
    (
        StatusCode::BAD_GATEWAY,
        Json(json!({"error":"The sign-in service did not answer.","code":"INTERNAL_ERROR"})),
    )
}

fn denied() -> Failure {
    (
        StatusCode::UNAUTHORIZED,
        Json(
            json!({"error":"Sign in again: the sign-in did not prove your email.","code":"UNAUTHORIZED"}),
        ),
    )
}

fn invalid(message: &str) -> Failure {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":message,"code":"VALIDATION_ERROR"})),
    )
}

fn needs_team() -> Failure {
    (
        StatusCode::CONFLICT,
        Json(
            json!({"error":"This server is new: name your company.","code":"CONFLICT","details":{"needsTeam":true}}),
        ),
    )
}

fn is_blank(text: &str) -> bool {
    text.chars()
        .all(|c| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn is_signing_key(key: &Jwk, header: &Header) -> bool {
    let c = &key.common;
    !(header.kid.is_some() && header.kid != c.key_id
        || c.public_key_use
            .as_ref()
            .is_some_and(|u| *u != PublicKeyUse::Signature)
        || c.key_operations
            .as_ref()
            .is_some_and(|ops| !ops.contains(&KeyOperations::Verify))
        || c.key_algorithm
            .as_ref()
            .is_some_and(|alg| alg.to_string() != format!("{:?}", header.alg)))
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all("authorization").iter();
    values
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .filter(|_| values.next().is_none())
}

fn read_body(body: Result<Bytes, BytesRejection>) -> Result<Bytes, Failure> {
    body.map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({"error":"Request body too large","code":"PAYLOAD_TOO_LARGE"})),
            )
        } else {
            invalid("Name your company.")
        }
    })
}

fn parse_company(bytes: &[u8]) -> Result<Option<String>, Failure> {
    let input: Value = serde_json::from_slice(bytes).unwrap_or_else(|_| json!({}));
    let company = start::field(&input, "company");
    if !input.is_object() || (input.get("company").is_some() && company.is_none()) {
        return Err(invalid("Name your company."));
    }
    Ok(company)
}

impl SignIn {
    pub(super) fn new(issuer: &str, id: &str) -> Result<Self, &'static str> {
        if !valid_url(issuer, true)
            || issuer.contains('?')
            || id.trim().is_empty()
            || id.chars().any(char::is_control)
        {
            return Err("Invalid sign-in configuration");
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| "Cannot start sign-in")?;
        Ok(Self {
            allow_loopback_http: issuer.starts_with("http://"),
            issuer: issuer.trim_end_matches('/').into(),
            client_id: id.into(),
            http,
            provider: Default::default(),
        })
    }

    async fn fetch(&self, url: &str) -> Result<Value, Failure> {
        let mut response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|_| bad_provider())?;
        if !response.status().is_success() {
            return Err(bad_provider());
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_PROVIDER_BODY as u64)
        {
            return Err(bad_provider());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| bad_provider())? {
            if bytes.len().saturating_add(chunk.len()) > MAX_PROVIDER_BODY {
                return Err(bad_provider());
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| bad_provider())
    }

    async fn discover(&self) -> Result<&Provider, Failure> {
        self.provider
            .get_or_try_init(|| async {
                let metadata = self
                    .fetch(&format!("{}/.well-known/openid-configuration", self.issuer))
                    .await?;
                let endpoint = |name: &str| {
                    metadata[name]
                        .as_str()
                        .filter(|s| valid_url(s, self.allow_loopback_http))
                        .map(str::to_owned)
                        .ok_or_else(bad_provider)
                };
                let issuer = endpoint("issuer")?;
                if issuer.contains('?') || issuer.trim_end_matches('/') != self.issuer {
                    return Err(bad_provider());
                }
                Ok(Provider {
                    issuer,
                    auth: endpoint("authorization_endpoint")?,
                    token: endpoint("token_endpoint")?,
                    keys: endpoint("jwks_uri")?,
                })
            })
            .await
    }

    async fn identity(&self, token: &str) -> Result<Value, Failure> {
        let provider = self.discover().await?;
        let header = decode_header(token).map_err(|_| denied())?;
        if matches!(
            header.alg,
            Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512
        ) {
            return Err(denied());
        }
        let jwks = self.fetch(&provider.keys).await?;
        let raw_keys = jwks["keys"].as_array().ok_or_else(bad_provider)?;
        let mut validation = Validation::new(header.alg);
        validation.set_issuer(&[&provider.issuer]);
        validation.set_audience(&[&self.client_id]);
        validation.set_required_spec_claims(&["iss", "aud", "exp", "sub"]);
        validation.leeway = 0;
        validation.reject_tokens_expiring_in_less_than = 1;
        validation.validate_nbf = true;
        for entry in raw_keys {
            let Ok(key) = serde_json::from_value::<Jwk>(entry.clone()) else {
                continue;
            };
            if !is_signing_key(&key, &header) {
                continue;
            }
            if let Ok(decoding_key) = DecodingKey::from_jwk(&key)
                && let Ok(token_data) = decode::<Value>(token, &decoding_key, &validation)
                && token_data.claims["iss"].as_str() == Some(provider.issuer.as_str())
                && token_data.claims["sub"]
                    .as_str()
                    .is_some_and(|sub| !sub.trim().is_empty())
                && token_data.claims["email_verified"] == true
                && token_data.claims["email"]
                    .as_str()
                    .is_some_and(|email| !email.trim().is_empty())
            {
                return Ok(token_data.claims);
            }
        }
        Err(denied())
    }
}

pub(super) fn routes(config: SignIn) -> Router<Workspace> {
    Router::new()
        .route("/join", get(discover).post(join))
        .layer(Extension(config))
}

async fn discover(Extension(config): Extension<SignIn>) -> Result<Json<Value>, Failure> {
    let p = config.discover().await?;
    Ok(Json(
        json!({"clientId":config.client_id,"authorizationEndpoint":p.auth,"tokenEndpoint":p.token}),
    ))
}

async fn join_tx(
    tx: &tokio_postgres::Transaction<'_>,
    email: &str,
    name: &str,
    company: Option<String>,
) -> Result<(String, Option<user_edit::Saved>), Failure> {
    tx.batch_execute("LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE")
        .await
        .map_err(|_| unavailable())?;
    let known = tx
        .query_opt(
            "SELECT id FROM users WHERE kind='human' AND email=$1",
            &[&email],
        )
        .await
        .map_err(|_| unavailable())?;
    let mut created = None;
    let id = if let Some(row) = known {
        row.get::<_, String>(0)
    } else {
        let team = tx
            .query_opt("SELECT name FROM teams WHERE is_global", &[])
            .await
            .map_err(|_| unavailable())?;
        let has_human = tx
            .query_opt("SELECT 1 FROM users WHERE kind='human' LIMIT 1", &[])
            .await
            .map_err(|_| unavailable())?
            .is_some();
        let role = if has_human { "member" } else { "founder" };
        let company = team
            .map(|row| row.get::<_, String>(0))
            .or(company)
            .ok_or_else(needs_team)?;
        let saved = user_edit::write(
            tx,
            "",
            &json!({"kind":"human","role":role,"name":name,"teams":[company]}),
            &now(),
        )
        .await
        .map_err(|e| match e {
            user_edit::Error::Problems(p) => invalid(
                p.first()
                    .and_then(|v| v["message"].as_str())
                    .unwrap_or("You were not made."),
            ),
            _ => unavailable(),
        })?;
        let id = saved.data["user"]["id"]
            .as_str()
            .ok_or_else(unavailable)?
            .to_owned();
        tx.execute("UPDATE users SET email=$2 WHERE id=$1", &[&id, &email])
            .await
            .map_err(|_| unavailable())?;
        created = Some(saved);
        id
    };
    let (key, hash) = user_edit::new_key().map_err(|_| unavailable())?;
    tx.execute(
        "INSERT INTO device_sessions(user_id,key_hash) VALUES ($1,$2)",
        &[&id, &hash],
    )
    .await
    .map_err(|_| unavailable())?;
    Ok((key, created))
}

pub(super) async fn sign_out(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(id, hash)): Extension<AuthenticatedUser>,
    Extension(credential): Extension<Credential>,
) -> Result<Json<Value>, Failure> {
    if !ws.shared || credential != Credential::Device || id.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"A shared sign-in is required"})),
        ));
    }
    if ws
        .inbox
        .db
        .read()
        .await
        .execute(
            "DELETE FROM device_sessions WHERE user_id=$1 AND key_hash=$2",
            &[&id, &hash],
        )
        .await
        .map_err(|_| unavailable())?
        == 0
    {
        return Err(unauthorized());
    }
    ws.inbox.revoke(&hash);
    Ok(Json(json!({"ok":true})))
}

async fn join(
    State(ws): State<Workspace>,
    Extension(config): Extension<SignIn>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let token = bearer_token(&headers).ok_or_else(denied)?;
    let bytes = read_body(body)?;
    let identity = config.identity(token).await?;
    let company = parse_company(&bytes)?;
    let email = identity["email"]
        .as_str()
        .ok_or_else(denied)?
        .trim()
        .to_lowercase();
    let name = identity["name"]
        .as_str()
        .filter(|n| !is_blank(n))
        .unwrap_or(&email);
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(|_| unavailable())?;
    let (key, created) = match join_tx(&tx, &email, name, company).await {
        Ok(result) => result,
        Err(err) => {
            tx.rollback().await.map_err(|_| unavailable())?;
            return Err(err);
        }
    };
    tx.commit().await.map_err(|_| unavailable())?;
    drop(db);
    if let Some(saved) = created {
        for (recipient, id) in saved.notices {
            ws.inbox.inserted(recipient, id)
        }
        for topic in saved.topics {
            ws.inbox.changed(topic)
        }
    }
    Ok(Json(json!({"key":key})))
}

#[cfg(test)]
mod tests {
    use super::valid_url;

    #[test]
    fn url_validation_rejects_downgrade_whitespace_and_control_chars() {
        assert!(valid_url("https://idp.example.com/auth", false));
        assert!(!valid_url("http://127.0.0.1:8080/keys", false));
        assert!(valid_url("http://127.0.0.1:8080/keys", true));
        assert!(valid_url("http://[::1]:8080/keys", true));
        assert!(!valid_url("http://example.com/keys", true));
        assert!(!valid_url(" https://idp.example.com", true));
        assert!(!valid_url("https://idp.example.com\n", true));
        assert!(!valid_url("https://user@idp.example.com", true));
        assert!(!valid_url("https://idp.example.com#frag", true));
    }
}
