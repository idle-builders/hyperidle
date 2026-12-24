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
    pub(super) issuer: String,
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
            json!({"error":"Sign in again. The provider could not verify your account.","code":"UNAUTHORIZED"}),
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
            issuer: issuer.into(),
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
                    .fetch(&format!(
                        "{}/.well-known/openid-configuration",
                        self.issuer.trim_end_matches('/')
                    ))
                    .await?;
                let endpoint = |name: &str| {
                    metadata[name]
                        .as_str()
                        .filter(|s| valid_url(s, self.allow_loopback_http))
                        .map(str::to_owned)
                        .ok_or_else(bad_provider)
                };
                let issuer = endpoint("issuer")?;
                if issuer.contains('?') || issuer != self.issuer {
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

    async fn verified(&self, token: &str, logout: bool) -> Result<Value, Failure> {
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
        if logout {
            validation.set_required_spec_claims(&["iss", "aud"]);
        } else {
            validation.set_required_spec_claims(&["iss", "aud", "exp", "sub"]);
        }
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
        .route(
            "/auth/backchannel-logout",
            axum::routing::post(provider_logout).layer(axum::middleware::map_response(
                async |mut response: axum::response::Response| {
                    response.headers_mut().insert(
                        "cache-control",
                        axum::http::HeaderValue::from_static("no-store"),
                    );
                    response
                },
            )),
        )
        .layer(Extension(config))
}

async fn discover(Extension(config): Extension<SignIn>) -> Result<Json<Value>, Failure> {
    let p = config.discover().await?;
    Ok(Json(
        json!({"clientId":config.client_id,"authorizationEndpoint":p.auth,"tokenEndpoint":p.token}),
    ))
}

fn claim<'a>(claims: &'a Value, name: &str) -> Option<&'a str> {
    claims[name].as_str().filter(|s| !s.trim().is_empty())
}

async fn provider_logout(
    State(ws): State<Workspace>,
    Extension(config): Extension<SignIn>,
    form: Result<axum::Form<Vec<(String, String)>>, axum::extract::rejection::FormRejection>,
) -> Result<StatusCode, Failure> {
    let bad = || invalid("Invalid logout token.");
    let axum::Form(fields) = form.map_err(|_| bad())?;
    let mut tokens = fields.iter().filter(|(name, _)| name == "logout_token");
    let (_, token) = tokens.next().ok_or_else(bad)?;
    if tokens.next().is_some() {
        return Err(bad());
    }
    let claims = config.verified(token, true).await.map_err(|err| {
        if err.0 == StatusCode::UNAUTHORIZED {
            bad()
        } else {
            err
        }
    })?;
    let issued = claims["iat"].as_i64().ok_or_else(bad)?;
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let sub = claim(&claims, "sub");
    let sid = claim(&claims, "sid");
    if !(now - 300..=now + 60).contains(&issued)
        || claim(&claims, "jti").is_none()
        || claims.get("nonce").is_some()
        || !claims["events"]["http://schemas.openid.net/event/backchannel-logout"].is_object()
        || (sub.is_none() && sid.is_none())
        || claims.get("sub").is_some() != sub.is_some()
        || claims.get("sid").is_some() != sid.is_some()
    {
        return Err(bad());
    }
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(|_| unavailable())?;
    // Serialize with join so an old ID token cannot recreate a revoked session.
    tx.batch_execute("LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE")
        .await
        .map_err(|_| unavailable())?;
    let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] =
        &[&claim(&claims, "iss").ok_or_else(bad)?, &sub, &sid, &issued];
    tx.execute(
        "INSERT INTO provider_logouts(issuer,subject,sid,issued) VALUES ($1,$2,$3,$4)
         ON CONFLICT (issuer,subject,sid) DO UPDATE
         SET issued=greatest(provider_logouts.issued,excluded.issued)",
        params,
    )
    .await
    .map_err(|_| unavailable())?;
    let rows = tx
        .query(
            "DELETE FROM device_sessions WHERE issuer=$1 AND ($2::text IS NULL OR subject=$2)
             AND ($3::text IS NULL OR sid=$3) AND issued<=$4 RETURNING key_hash",
            params,
        )
        .await
        .map_err(|_| unavailable())?;
    let hashes = rows.into_iter().map(|r| r.get(0)).collect();
    finish_logout(tx, &ws, hashes).await?;
    Ok(StatusCode::OK)
}

async fn finish_logout(
    tx: tokio_postgres::Transaction<'_>,
    ws: &Workspace,
    mut hashes: Vec<String>,
) -> Result<(), Failure> {
    let agents = tx
        .query(
            "UPDATE users SET key_hash=NULL,runner_device_hash=NULL
        WHERE kind='ai' AND runner_device_hash=ANY($1) RETURNING old.key_hash,id",
            &[&hashes],
        )
        .await
        .map_err(|_| unavailable())?;
    let ids: Vec<String> = agents.iter().map(|r| r.get(1)).collect();
    let at = now();
    let ended=tx.query("UPDATE agent_sessions SET state='ended',outcome='stopped',ended_at=$2
        WHERE agent_id=ANY($1) AND state IN ('queued','running') RETURNING task_id,thread_id,agent_id",&[&ids,&at]).await.map_err(|_|unavailable())?;
    for row in &ended {
        if let Some(task) = row.get::<_, Option<String>>(0) {
            tx.execute("UPDATE task_dispatch_attempts SET status='cancelled',updated_at=$3 WHERE task_id=$1 AND agent_id=$2 AND status IN ('requested','running')",&[&task,&row.get::<_,String>(2),&at]).await.map_err(|_|unavailable())?;
        }
    }
    hashes.extend(
        agents
            .into_iter()
            .filter_map(|r| r.get::<_, Option<String>>(0)),
    );
    tx.commit().await.map_err(|_| unavailable())?;
    if !ids.is_empty() {
        ws.inbox.changed("users".into());
    }
    if !ended.is_empty() {
        ws.inbox.changed("sessions:running".into());
    }
    for row in ended {
        for (i, kind) in [(0, "task"), (1, "thread")] {
            if let Some(id) = row.get::<_, Option<String>>(i) {
                ws.inbox.changed(format!("{kind}:{id}"));
            }
        }
    }
    for hash in hashes {
        ws.inbox.revoke(&hash);
    }
    Ok(())
}

async fn join_tx(
    tx: &tokio_postgres::Transaction<'_>,
    issuer: &str,
    session: (&str, Option<&str>, i64),
    name: &str,
    company: Option<String>,
) -> Result<(String, Option<user_edit::Saved>), Failure> {
    tx.batch_execute("LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE")
        .await
        .map_err(|_| unavailable())?;
    let (sub, sid, issued) = session;
    if tx
        .query_opt(
            "SELECT 1 FROM provider_logouts WHERE issuer=$1 AND (subject IS NULL OR subject=$2)
             AND (sid IS NULL OR sid=$3) AND issued >= $4 LIMIT 1",
            &[&issuer, &sub, &sid, &issued],
        )
        .await
        .map_err(|_| unavailable())?
        .is_some()
    {
        return Err(denied());
    }
    let known = tx
        .query_opt(
            "SELECT id FROM users WHERE kind='human' AND oidc_issuer=$1 AND oidc_subject=$2",
            &[&issuer, &sub],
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
        tx.execute(
            "UPDATE users SET oidc_issuer=$2,oidc_subject=$3 WHERE id=$1",
            &[&id, &issuer, &sub],
        )
        .await
        .map_err(|_| unavailable())?;
        created = Some(saved);
        id
    };
    let (key, hash) = user_edit::new_key().map_err(|_| unavailable())?;
    tx.execute(
        "INSERT INTO device_sessions(user_id,key_hash,issuer,subject,sid,issued) VALUES ($1,$2,$3,$4,$5,$6)",
        &[&id, &hash, &issuer, &sub, &sid, &issued],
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
    if ws.issuer.is_none() || credential != Credential::Device || id.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"A shared sign-in is required"})),
        ));
    }
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(|_| unavailable())?;
    tx.batch_execute("LOCK TABLE users IN ROW EXCLUSIVE MODE")
        .await
        .map_err(|_| unavailable())?;
    if tx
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
    finish_logout(tx, &ws, vec![hash]).await?;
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
    let identity = config.verified(token, false).await?;
    if identity.get("events").is_some()
        || (identity.get("sid").is_some() && claim(&identity, "sid").is_none())
    {
        return Err(denied());
    }
    let session = (
        claim(&identity, "sub").ok_or_else(denied)?,
        claim(&identity, "sid"),
        identity["iat"].as_i64().ok_or_else(denied)?,
    );
    let issuer = claim(&identity, "iss").ok_or_else(denied)?;
    let company = parse_company(&bytes)?;
    let name = ["name", "preferred_username"]
        .into_iter()
        .filter_map(|key| identity[key].as_str())
        .find(|s| !is_blank(s))
        .unwrap_or("Member");
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(|_| unavailable())?;
    let (key, created) = match join_tx(&tx, issuer, session, name, company).await {
        Ok(result) => result,
        Err(err) => {
            tx.rollback().await.map_err(|_| unavailable())?;
            return Err(err);
        }
    };
    // Only a successful sign-in proves the replacement provider is working.
    // The users lock taken by join_tx also serializes this with claims and logout.
    let stale = tx
        .query(
            "DELETE FROM device_sessions WHERE issuer<>$1 RETURNING key_hash",
            &[&issuer],
        )
        .await
        .map_err(|_| unavailable())?;
    if stale.is_empty() {
        tx.commit().await.map_err(|_| unavailable())?;
    } else {
        finish_logout(tx, &ws, stale.into_iter().map(|r| r.get(0)).collect()).await?;
    }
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
