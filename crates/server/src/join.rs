use super::*;
use crate::login_token::Token;
use hyperidle_http::{Address, Client, ClientRequest, Config, Headers, form_decode};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, OnceCell};

const MAX_PROVIDER_BODY: usize = 256 * 1024;
/// The one body read before anyone has signed in; a logout token is a few kilobytes.
const MAX_LOGOUT_BODY: usize = 128 << 10;
/// How long the provider's keys are kept, and how soon a token of none of them asks again.
const KEEP_KEYS: Duration = Duration::from_secs(600);
const ASK_AGAIN: Duration = Duration::from_secs(30);

struct Provider {
    issuer: String,
    auth: String,
    token: String,
    keys: String,
}

type Keys = Arc<Vec<Value>>;

#[derive(Default)]
struct KeyCache {
    kept: Option<(Instant, Keys)>,
    pending: Arc<OnceCell<Result<Keys, Failure>>>,
}

#[derive(Clone)]
pub(super) struct SignIn {
    pub(super) issuer: String,
    allow_loopback_http: bool,
    client_id: String,
    http: Client,
    provider: Arc<OnceCell<Provider>>,
    keys: Arc<Mutex<KeyCache>>,
}

fn valid_url(input: &str, allow_loopback_http: bool) -> bool {
    if input.is_empty() || input != input.trim() || input.chars().any(char::is_control) {
        return false;
    }
    Address::parse(input).is_some_and(|url| {
        !url.credentials
            && url.fragment.is_none()
            && (url.secure || (allow_loopback_http && matches!(&*url.host, "127.0.0.1" | "[::1]")))
    })
}

fn bad_provider() -> Failure {
    (
        502,
        json!({"error":"The sign-in service did not answer.","code":"INTERNAL_ERROR"}),
    )
}

fn denied() -> Failure {
    (
        401,
        json!({"error":"Sign in again. The provider could not verify your account.","code":"UNAUTHORIZED"}),
    )
}

fn invalid(message: &str) -> Failure {
    (400, json!({"error":message,"code":"VALIDATION_ERROR"}))
}

fn needs_team() -> Failure {
    (
        409,
        json!({"error":"This server is new: name your company.","code":"CONFLICT","details":{"needsTeam":true}}),
    )
}

fn is_blank(text: &str) -> bool {
    text.chars()
        .all(|c| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn bearer_token(headers: &Headers) -> Option<&str> {
    let mut values = headers.all("authorization");
    values
        .next()
        .and_then(visible)
        .and_then(|s| s.strip_prefix("Bearer "))
        .filter(|_| values.next().is_none())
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
        // A company's server may reach its sign-in service only through a proxy.
        let http = Client::new(Config {
            timeout: Some(Duration::from_secs(8)),
            keep: Some(Duration::from_secs(90)),
            env_proxy: true,
            ..Config::default()
        });
        Ok(Self {
            allow_loopback_http: issuer.starts_with("http://"),
            issuer: issuer.into(),
            client_id: id.into(),
            http,
            provider: Default::default(),
            keys: Default::default(),
        })
    }

    async fn fetch(&self, url: &str) -> Result<Value, Failure> {
        let response = self
            .http
            .send(&ClientRequest::get(url))
            .await
            .map_err(|_| bad_provider())?;
        if !(200..300).contains(&response.status()) {
            return Err(bad_provider());
        }
        let bytes = response
            .bytes(MAX_PROVIDER_BODY)
            .await
            .map_err(|_| bad_provider())?;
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

    /// The provider's keys, asked for no longer ago than `oldest`: a stranger's made-up tokens
    /// must not make us flood the provider.
    async fn keys(&self, url: &str, oldest: Duration) -> Result<Keys, Failure> {
        let pending = {
            let mut cache = self.keys.lock().await;
            if let Some((at, keys)) = &cache.kept
                && at.elapsed() < oldest
            {
                return Ok(keys.clone());
            }
            if cache.pending.initialized() {
                cache.pending = Default::default();
            }
            cache.pending.clone()
        };
        // Share even a failed answer, without making a still-current key wait for the network.
        pending
            .get_or_init(|| async {
                let Value::Array(keys) = self.fetch(url).await?["keys"].take() else {
                    return Err(bad_provider());
                };
                if !keys.iter().all(Value::is_object) {
                    return Err(bad_provider());
                }
                let keys = Arc::new(keys);
                self.keys.lock().await.kept = Some((Instant::now(), keys.clone()));
                Ok(keys)
            })
            .await
            .clone()
    }

    async fn verified(&self, token: &str, logout: bool) -> Result<Value, Failure> {
        let provider = self.discover().await?;
        let token = Token::read(token).ok_or_else(denied)?;
        let mut keys = self.keys(&provider.keys, KEEP_KEYS).await?;
        if !keys.iter().any(|key| token.matches(key)) {
            keys = self.keys(&provider.keys, ASK_AGAIN).await?;
        }
        let known = keys.iter().any(|key| token.signed_by(key));
        known
            .then(|| token.claims(&provider.issuer, &self.client_id, logout))
            .flatten()
            .ok_or_else(denied)
    }
}

pub(super) async fn discover(config: &SignIn) -> Result<Value, Failure> {
    let p = config.discover().await?;
    Ok(json!({"clientId":config.client_id,"authorizationEndpoint":p.auth,"tokenEndpoint":p.token}))
}

fn claim<'a>(claims: &'a Value, name: &str) -> Option<&'a str> {
    claims[name].as_str().filter(|s| !s.trim().is_empty())
}

pub(super) async fn provider_logout(
    ws: &Workspace,
    config: &SignIn,
    request: &mut Request,
) -> Result<(), Failure> {
    let bad = || invalid("Invalid logout token.");
    let is_form = request
        .head
        .headers
        .get("content-type")
        .is_some_and(|v| v.starts_with(b"application/x-www-form-urlencoded"));
    if !is_form {
        return Err(bad());
    }
    let body = request.body(MAX_LOGOUT_BODY).await.map_err(|_| bad())?;
    let fields = form_decode(&String::from_utf8_lossy(&body));
    let mut tokens = fields.iter().filter(|(name, _)| name == "logout_token");
    let (_, token) = tokens.next().ok_or_else(bad)?;
    if tokens.next().is_some() {
        return Err(bad());
    }
    let claims = config
        .verified(token, true)
        .await
        .map_err(|err| if err.0 == 401 { bad() } else { err })?;
    let issued = claims["iat"].as_i64().ok_or_else(bad)?;
    let now =
        (hyperidle_domain::dates::unix_nanos(std::time::SystemTime::now()) / 1_000_000_000) as i64;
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
    let tx = db.transaction().await.map_err(crate::internal)?;
    // Serialize with join so an old ID token cannot recreate a revoked session.
    tx.batch_execute("LOCK TABLE users IN SHARE ROW EXCLUSIVE MODE")
        .await
        .map_err(crate::internal)?;
    let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] =
        &[&claim(&claims, "iss").ok_or_else(bad)?, &sub, &sid, &issued];
    tx.execute(
        "INSERT INTO provider_logouts(issuer,subject,sid,issued) VALUES ($1,$2,$3,$4)
         ON CONFLICT (issuer,subject,sid) DO UPDATE
         SET issued=greatest(provider_logouts.issued,excluded.issued)",
        params,
    )
    .await
    .map_err(crate::internal)?;
    let rows = tx
        .query(
            "DELETE FROM device_sessions WHERE issuer=$1 AND ($2::text IS NULL OR subject=$2)
             AND ($3::text IS NULL OR sid=$3) AND issued<=$4 RETURNING key_hash",
            params,
        )
        .await
        .map_err(crate::internal)?;
    let hashes = rows.into_iter().map(|r| r.get(0)).collect();
    finish_logout(tx, ws, hashes).await?;
    Ok(())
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
        .map_err(crate::internal)?;
    let ids: Vec<String> = agents.iter().map(|r| r.get(1)).collect();
    let topics = crate::sessions::stop_agents(&tx, &ids, &now())
        .await
        .map_err(crate::internal)?;
    hashes.extend(
        agents
            .into_iter()
            .filter_map(|r| r.get::<_, Option<String>>(0)),
    );
    tx.commit().await.map_err(crate::internal)?;
    if !ids.is_empty() {
        ws.inbox.changed("users".into());
    }
    for topic in topics {
        ws.inbox.changed(topic);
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
        .map_err(crate::internal)?;
    let (sub, sid, issued) = session;
    if tx
        .query_opt(
            "SELECT 1 FROM provider_logouts WHERE issuer=$1 AND (subject IS NULL OR subject=$2)
             AND (sid IS NULL OR sid=$3) AND issued >= $4 LIMIT 1",
            &[&issuer, &sub, &sid, &issued],
        )
        .await
        .map_err(crate::internal)?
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
        .map_err(crate::internal)?;
    let mut created = None;
    let id = if let Some(row) = known {
        row.get::<_, String>(0)
    } else {
        let team = tx
            .query_opt("SELECT name FROM teams WHERE is_global", &[])
            .await
            .map_err(crate::internal)?;
        let has_human = tx
            .query_opt("SELECT 1 FROM users WHERE kind='human' LIMIT 1", &[])
            .await
            .map_err(crate::internal)?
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
            _ => server_error(),
        })?;
        let id = saved.data["user"]["id"]
            .as_str()
            .ok_or_else(|| crate::unexpected("join: created user missing id"))?
            .to_owned();
        tx.execute(
            "UPDATE users SET oidc_issuer=$2,oidc_subject=$3 WHERE id=$1",
            &[&id, &issuer, &sub],
        )
        .await
        .map_err(crate::internal)?;
        created = Some(saved);
        id
    };
    let (key, hash) = user_edit::new_key().map_err(|_| crate::server_error())?;
    tx.execute(
        "INSERT INTO device_sessions(user_id,key_hash,issuer,subject,sid,issued) VALUES ($1,$2,$3,$4,$5,$6)",
        &[&id, &hash, &issuer, &sub, &sid, &issued],
    )
    .await
    .map_err(crate::internal)?;
    Ok((key, created))
}

pub(super) async fn sign_out(
    ws: &Workspace,
    Person {
        id,
        hash,
        credential,
    }: Person,
) -> Result<Value, Failure> {
    if ws.issuer.is_none() || credential != Credential::Device || id.is_empty() {
        return Err((403, json!({"error":"A shared sign-in is required"})));
    }
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    tx.batch_execute("LOCK TABLE users IN ROW EXCLUSIVE MODE")
        .await
        .map_err(crate::internal)?;
    if tx
        .execute(
            "DELETE FROM device_sessions WHERE user_id=$1 AND key_hash=$2",
            &[&id, &hash],
        )
        .await
        .map_err(crate::internal)?
        == 0
    {
        return Err(unauthorized());
    }
    finish_logout(tx, ws, vec![hash]).await?;
    Ok(json!({"ok":true}))
}

pub(super) async fn join(
    ws: &Workspace,
    config: &SignIn,
    request: &mut Request,
) -> Result<Value, Failure> {
    let token = bearer_token(&request.head.headers).ok_or_else(denied)?;
    let identity = config.verified(token, false).await?;
    let bytes = request
        .body(crate::MAX_BODY)
        .await
        .map_err(|_| invalid("Name your company."))?;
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
    let tx = db.transaction().await.map_err(crate::internal)?;
    let (key, created) = match join_tx(&tx, issuer, session, name, company).await {
        Ok(result) => result,
        Err(err) => {
            tx.rollback().await.map_err(crate::internal)?;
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
        .map_err(crate::internal)?;
    if stale.is_empty() {
        tx.commit().await.map_err(crate::internal)?;
    } else {
        finish_logout(tx, ws, stale.into_iter().map(|r| r.get(0)).collect()).await?;
    }
    drop(db);
    if let Some(saved) = created {
        saved.publish(&ws.inbox);
    }
    Ok(json!({"key":key}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_sign_ins_share_a_failed_refresh_and_the_next_can_retry() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let login = SignIn::new(&url, "app").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let server = tokio::spawn(hyperidle_http::serve(
            listener,
            std::future::pending(),
            move |_| {
                let reply = match count.fetch_add(1, Ordering::Relaxed) {
                    0 => Response::new(503),
                    1 => Response::new(200).body("application/json", r#"{"keys":[null]}"#),
                    _ => Response::new(200).body("application/json", r#"{"keys":[{"kid":"new"}]}"#),
                };
                Box::pin(async move { reply })
            },
        ));
        let get = || login.keys(&url, KEEP_KEYS);
        let (a, b) = tokio::join!(get(), get());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!((a.unwrap_err().0, b.unwrap_err().0), (502, 502));
        assert_eq!(get().await.unwrap_err().0, 502);
        assert_eq!(get().await.unwrap()[0]["kid"], "new");
        server.abort();
    }

    #[tokio::test]
    async fn a_bad_signature_with_a_known_key_does_not_need_the_provider() {
        let login = SignIn::new("http://127.0.0.1:0", "app").unwrap();
        login
            .provider
            .set(Provider {
                issuer: login.issuer.clone(),
                auth: String::new(),
                token: String::new(),
                keys: String::new(),
            })
            .ok()
            .unwrap();
        let examples: Value = serde_json::from_str(include_str!("signature/rfc7515.json")).unwrap();
        let key = examples[0]["key"].clone();
        login.keys.lock().await.kept = Some((Instant::now() - ASK_AGAIN, Arc::new(vec![key])));
        let token = examples[0]["token"].as_str().unwrap();
        let invalid = format!("{}.AA", token.rsplit_once('.').unwrap().0);
        assert_eq!(login.verified(&invalid, false).await.unwrap_err(), denied());
    }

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
