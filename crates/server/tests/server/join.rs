use crate::sockets;
use crate::support;
use axum::{Json, Router, http::StatusCode, routing::get};
use futures_util::{SinkExt, StreamExt};
use hyperidle_domain::base64::encode_url;
use hyperidle_http::{Client, ClientRequest, form_encode};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use support::raw_path;
use tokio_tungstenite::tungstenite::Message;

const FORM: &str = "application/x-www-form-urlencoded";

async fn app(router: Router) -> SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    addr
}

async fn post(addr: SocketAddr, token: &str, body: Value) -> (u16, Value) {
    raw_path(
        addr,
        "POST",
        "/api/join",
        &[
            ("Authorization", &format!("Bearer {token}")),
            ("Content-Type", "application/json"),
        ],
        &body.to_string(),
    )
    .await
}

struct Idp {
    _dir: hyperidle_domain::temp::TempDir,
    key: std::path::PathBuf,
    issuer: String,
    fail_discovery: Arc<AtomicBool>,
    fail_keys: Arc<AtomicBool>,
}

impl Idp {
    async fn start() -> Self {
        Self::with_suffix("").await
    }
    async fn with_suffix(suffix: &str) -> Self {
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        let key = dir.path().join("private.pem");
        assert!(
            Command::new("openssl")
                .args(["genrsa", "-out"])
                .arg(&key)
                .arg("2048")
                .output()
                .unwrap()
                .status
                .success()
        );
        let modulus = Command::new("openssl")
            .args(["rsa", "-in"])
            .arg(&key)
            .args(["-modulus", "-noout"])
            .output()
            .unwrap()
            .stdout;
        let hex = std::str::from_utf8(&modulus)
            .unwrap()
            .trim()
            .strip_prefix("Modulus=")
            .unwrap();
        let n = encode_url(
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect::<Vec<_>>(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let issuer = format!("{base}{suffix}");
        let metadata = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "jwks_uri": format!("{base}/keys"),
        });
        // Include an unsupported X25519 encryption key alongside the valid RS256 signing key.
        let keys = json!({
            "keys": [
                {"kid": "enc-1", "use": "enc", "kty": "OKP", "crv": "X25519", "x": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},
                {"kid": "one", "use": "sig", "alg": "RS256", "kty": "RSA", "n": n, "e": "AQAB"},
            ]
        });
        let fail_discovery = Arc::new(AtomicBool::new(false));
        let fail_keys = Arc::new(AtomicBool::new(false));
        let fd = fail_discovery.clone();
        let fk = fail_keys.clone();
        tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new()
                    .route(
                        "/.well-known/openid-configuration",
                        get(move || {
                            let metadata = metadata.clone();
                            let fd = fd.clone();
                            async move {
                                if fd.load(Ordering::Relaxed) {
                                    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({})))
                                } else {
                                    (StatusCode::OK, Json(metadata))
                                }
                            }
                        }),
                    )
                    .route(
                        "/keys",
                        get(move || {
                            let keys = keys.clone();
                            let fk = fk.clone();
                            async move {
                                if fk.load(Ordering::Relaxed) {
                                    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({})))
                                } else {
                                    (StatusCode::OK, Json(keys))
                                }
                            }
                        }),
                    ),
            )
            .await
            .unwrap()
        });
        Self {
            _dir: dir,
            key,
            issuer,
            fail_discovery,
            fail_keys,
        }
    }

    fn sign(&self, extra: Value) -> String {
        let mut claims = json!({
            "iss": self.issuer,
            "sub": "123",
            "iat": unix_seconds(),
            "aud": "desktop",
            "exp": unix_seconds() + 600,
            "name": "Ada",
            "email": "Ada@Example.org",
            "email_verified": true,
        });
        claims
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.sign_claims(claims)
    }

    fn sign_claims(&self, claims: Value) -> String {
        let data = format!(
            "{}.{}",
            encode_url(br#"{"alg":"RS256","kid":"one"}"#),
            encode_url(claims.to_string())
        );
        let path = self._dir.path().join("message");
        std::fs::write(&path, &data).unwrap();
        let sig = Command::new("openssl")
            .args(["dgst", "-sha256", "-sign"])
            .arg(&self.key)
            .arg(path)
            .output()
            .unwrap();
        assert!(sig.status.success());
        format!("{data}.{}", encode_url(sig.stdout))
    }
}

#[test]
#[ignore = "disposable PostgreSQL"]
fn join() {
    support::migrated(async |url, schema| {
        let idp = Idp::start().await;
        let issuer = &idp.issuer;
        let connect = async |issuer_cfg: &str, shared: bool| {
            let (db, c) = url
                .parse::<tokio_postgres::Config>()
                .unwrap()
                .dbname(schema)
                .connect(tokio_postgres::NoTls)
                .await
                .unwrap();
            tokio::spawn(c);
            let db = Arc::new(tokio::sync::RwLock::new(db));
            let inbox = hyperidle_server::Inbox::new(db.clone());
            let router = if shared {
                hyperidle_server::shared_router(inbox, "deployment", "1", issuer_cfg, "desktop")
                    .unwrap()
            } else {
                hyperidle_server::router(inbox, "deployment", "1").unwrap()
            };
            (app(router).await, db)
        };

        // Invalid sign-in configs rejected upfront (including whitespace/control chars and non-loopback HTTP).
        let (cfg_db, cfg_conn) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(cfg_conn);
        let cfg_inbox = hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(cfg_db)));
        for (bad_issuer, bad_client) in [
            ("http://example.com", "desktop"),
            ("https://example.com?x=1", "desktop"),
            (" https://example.com ", "desktop"),
            ("https://example.com\n", "desktop"),
            ("https://example.com", "   "),
            ("https://example.com", "desktop\n"),
        ] {
            assert!(
                hyperidle_server::shared_router(
                    cfg_inbox.clone(),
                    "deployment",
                    "1",
                    bad_issuer,
                    bad_client,
                )
                .is_err(),
                "expected config rejection for ({bad_issuer:?}, {bad_client:?})"
            );
        }

        let (a, db) = connect(issuer, true).await;
        let (b, _) = connect(issuer, true).await;
        let (private, _) = connect(issuer, false).await;

        // Private profile never exposes /api/join; shared profile never exposes /api/start.
        assert_eq!(raw_path(private, "GET", "/api/join", &[], "").await.0, 401);
        assert_eq!(
            raw_path(
                private,
                "GET",
                "/api/join",
                &[("X-API-Key", "deployment")],
                ""
            )
            .await
            .0,
            404
        );
        assert_eq!(
            raw_path(
                private,
                "POST",
                "/api/join",
                &[("X-API-Key", "deployment")],
                "{}"
            )
            .await
            .0,
            404
        );
        assert_eq!(raw_path(a, "POST", "/api/start", &[], "{}").await.0, 401);
        assert_eq!(
            raw_path(
                a,
                "POST",
                "/api/start",
                &[("X-API-Key", "deployment")],
                r#"{"name":"Ada","company":"Studio"}"#
            )
            .await
            .0,
            404
        );

        // Discovery failure returns 502 and recovers on next request once provider answers.
        idp.fail_discovery.store(true, Ordering::Relaxed);
        assert_eq!(raw_path(a, "GET", "/api/join", &[], "").await.0, 502);
        idp.fail_discovery.store(false, Ordering::Relaxed);
        assert_eq!(
            raw_path(a, "GET", "/api/join", &[], "").await,
            (
                200,
                json!({
                    "clientId": "desktop",
                    "authorizationEndpoint": format!("{issuer}/authorize"),
                    "tokenEndpoint": format!("{issuer}/token"),
                })
            )
        );

        // JWKS fetch failure returns 502 and recovers on next request.
        idp.fail_keys.store(true, Ordering::Relaxed);
        assert_eq!(post(a, &idp.sign(json!({})), json!({})).await.0, 502);
        idp.fail_keys.store(false, Ordering::Relaxed);

        // Rejected tokens: expired, exp==now, future nbf, wrong/array iss, wrong aud, empty sub, forged, HS256.
        let now_ts = unix_seconds();
        for bad in [
            json!({"exp": 1}),
            json!({"exp": now_ts}),
            json!({"nbf": now_ts + 60}),
            json!({"iss": "other"}),
            json!({"iss": ["https://evil.example", issuer]}),
            json!({"aud": "other"}),
            json!({"sub": ""}),
            json!({"sub": "   "}),
        ] {
            assert_eq!(
                post(a, &idp.sign(bad.clone()), json!({})).await.0,
                401,
                "expected 401 for claims {bad}"
            );
        }
        // Symmetric alg=HS256 rejected without accepting forged token.
        let hs_token = format!(
            "{}.{}.sig",
            encode_url(br#"{"alg":"HS256","kid":"one"}"#),
            encode_url(
                json!({
                    "iss": issuer,
                    "sub": "123",
                    "aud": "desktop",
                    "exp": now_ts + 600,
                    "email": "ada@example.org",
                    "email_verified": true,
                })
                .to_string()
            )
        );
        assert_eq!(post(a, &hs_token, json!({})).await.0, 401);
        // Team deployment key alone cannot call /api/join without Bearer JWT.
        assert_eq!(
            raw_path(
                a,
                "POST",
                "/api/join",
                &[
                    ("X-API-Key", "deployment"),
                    ("Content-Type", "application/json")
                ],
                r#"{"company":"Studio"}"#,
            )
            .await
            .0,
            401
        );

        let token = idp.sign(json!({}));
        assert_eq!(post(a, &format!("{token}x"), json!({})).await.0, 401);
        assert_eq!(post(a, &token, json!({"company": " "})).await.0, 400);

        // Unauthenticated POST /api/join must refuse with 401 before reading the body.
        {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut client = tokio::net::TcpStream::connect(a).await.unwrap();
            client
                .write_all(
                    b"POST /api/join HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 10000000\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            let mut response = String::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                client.read_to_string(&mut response),
            )
            .await
            .expect("unauthenticated POST /api/join must not wait for body")
            .unwrap();
            let status: u16 = response.split_whitespace().nth(1).unwrap().parse().unwrap();
            assert_eq!(status, 401, "{response}");
        }

        // Unauthenticated backchannel logout stays bounded by the default 2 MiB body limit.
        {
            use tokio::io::AsyncWriteExt;
            let huge = format!("logout_token={}", "a".repeat(2_500_000));
            let mut client = tokio::net::TcpStream::connect(a).await.unwrap();
            let head = format!(
                "POST /api/auth/backchannel-logout HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                huge.len()
            );
            client.write_all(head.as_bytes()).await.unwrap();
            // The server stops reading once the 2 MiB limit trips, so write_all may see EPIPE/ECONNRESET.
            let _ = client.write_all(huge.as_bytes()).await;
            let mut status_line = String::new();
            tokio::io::AsyncBufReadExt::read_line(
                &mut tokio::io::BufReader::new(client),
                &mut status_line,
            )
            .await
            .unwrap();
            let status: u16 = status_line
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(status, 400, "{status_line}");
        }

        // No size limit on an authenticated join: a long body is read and judged by its fields.
        let long = json!({"company": " ", "padding": "a".repeat(3_000_000)});
        assert_eq!(post(a, &token, long).await.0, 400);

        let (status, v) = post(a, &token, json!({})).await;
        assert_eq!(status, 409);
        assert_eq!(v["details"]["needsTeam"], true);

        // Concurrent first join for same person: one user, one team, distinct keys, both Macs work.
        let (x, y) = tokio::join!(
            post(a, &token, json!({"company": "Studio"})),
            post(b, &token, json!({"company": "Studio"}))
        );
        assert_eq!((x.0, y.0), (200, 200));
        assert_ne!(x.1["key"], y.1["key"]);
        let auth = async |v: &Value| {
            raw_path(
                a,
                "GET",
                "/api/health/auth",
                &[("X-API-Key", v["key"].as_str().unwrap())],
                "",
            )
            .await
            .0
        };
        assert_eq!([auth(&x.1).await, auth(&y.1).await], [200, 200]);
        let one = x.1["key"].as_str().unwrap();
        let two = y.1["key"].as_str().unwrap();
        let mut first = sockets::ws_connect(a, one, &["tasks"]).await;
        let mut second = sockets::ws_connect(a, two, &["tasks"]).await;
        let ticket = raw_path(a, "POST", "/api/auth/ws-token", &[("X-API-Key", one)], "{}")
            .await
            .1;
        let ada_key = two.to_owned();
        let again = post(b, &token, json!({})).await;
        assert_eq!(again.0, 200);
        assert_eq!(auth(&x.1).await, 200);
        let revoke = async |key: &str| {
            raw_path(b, "POST", "/api/auth/sign-out", &[("X-API-Key", key)], "{}").await
        };
        assert_eq!(revoke("deployment").await.0, 403);
        assert_eq!(revoke(one).await, (200, json!({"ok":true})));
        assert_eq!(revoke(one).await.0, 401);
        assert_eq!(
            [auth(&x.1).await, auth(&y.1).await, auth(&again.1).await],
            [401, 200, 200]
        );
        assert_eq!(
            support::action(a, "open_user", Some(two), json!({}))
                .await
                .0,
            200
        );
        assert_eq!(
            raw_path(
                a,
                "GET",
                &format!("/api/ws?token={}", ticket["token"].as_str().unwrap()),
                &[],
                ""
            )
            .await
            .0,
            401
        );
        let msg = Message::Text(
            json!({"type":"subscribe","topic":"users"})
                .to_string()
                .into(),
        );
        first.send(msg.clone()).await.unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), first.next())
                .await
                .unwrap(),
            None | Some(Ok(Message::Close(_)))
        ));
        second.send(msg).await.unwrap();
        assert_eq!(sockets::next_ws(&mut second).await["type"], "subscribed");
        sockets::expect_no_ws(&mut second).await;
        drop(sockets::ws_connect(b, two, &["tasks"]).await);
        drop(second);

        // Prefer username over a blank name. Ignore any email claims.
        let other = idp.sign(json!({
            "email": " Other@Example.org ", "email_verified":false,
            "name": "   ", "preferred_username":"other",
            "sub": "456",
        }));
        let other_login = post(a, &other, json!({})).await;
        assert_eq!(other_login.0, 200);
        // A lost confirmation can be retried from the native client.
        for _ in 0..2 {
            hyperidle_connect::sign_out(
                &format!("http://{a}"),
                "1.0.0",
                again.1["key"].as_str().unwrap(),
            )
            .await
            .unwrap();
        }
        assert_eq!(auth(&again.1).await, 401);
        assert_eq!(auth(&y.1).await, 200);
        assert_eq!(auth(&other_login.1).await, 200);
        let db_read = db.read().await;
        let rows = db_read
            .query(
                "SELECT u.oidc_subject, u.name, u.role, t.name
                 FROM users u
                 JOIN user_teams ut ON ut.user_id = u.id
                 JOIN teams t ON t.id = ut.team_id
                 WHERE u.kind = 'human'
                 ORDER BY u.oidc_subject",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get::<_, String>(0), "123");
        assert_eq!(rows[0].get::<_, String>(1), "Ada");
        assert_eq!(rows[0].get::<_, String>(2), "founder");
        assert_eq!(rows[1].get::<_, String>(0), "456");
        assert_eq!(rows[1].get::<_, String>(1), "other");
        assert_eq!(rows[1].get::<_, String>(2), "member");
        assert!(rows.iter().all(|r| r.get::<_, String>(3) == "Studio"));

        // Rollback on create failure leaves no orphan user/changes and keeps server connection healthy.
        let changes_before: i64 = db_read
            .query_one("SELECT count(*) FROM changes", &[])
            .await
            .unwrap()
            .get(0);
        db_read
            .batch_execute(
                "ALTER TABLE users ADD CONSTRAINT no_more CHECK (oidc_subject IS DISTINCT FROM '789')",
            )
            .await
            .unwrap();
        assert_eq!(
            post(
                b,
                &idp.sign(json!({"email": "third@example.org", "name": "Third", "sub": "789"})),
                json!({})
            )
            .await
            .0,
            500
        );
        assert_eq!(
            db_read
                .query_one("SELECT count(*) FROM users WHERE kind='human'", &[])
                .await
                .unwrap()
                .get::<_, i64>(0),
            2
        );
        assert_eq!(
            db_read
                .query_one("SELECT count(*) FROM changes", &[])
                .await
                .unwrap()
                .get::<_, i64>(0),
            changes_before
        );
        // Rollback on device registration failure preserves the previous working key.
        db_read
            .batch_execute(
                "ALTER TABLE device_sessions ADD CONSTRAINT freeze_ada CHECK (false) NOT VALID",
            )
            .await
            .unwrap();
        assert_eq!(post(b, &token, json!({})).await.0, 500);
        db_read
            .batch_execute("ALTER TABLE device_sessions DROP CONSTRAINT freeze_ada")
            .await
            .unwrap();
        assert_eq!(
            raw_path(b, "GET", "/api/health/auth", &[("X-API-Key", &ada_key)], "")
                .await
                .0,
            200
        );
        // Team deployment key remains nobody in shared mode.
        let team_open = support::action(a, "open_user", Some("deployment"), json!({})).await;
        assert_eq!(
            (team_open.0, team_open.1["data"]["user"].clone()),
            (200, Value::Null)
        );

        drop(db_read);
        let person = async |server, token: String| {
            let (status, response) = post(server, &token, json!({})).await;
            assert_eq!(status, 200);
            let key = response["key"].as_str().unwrap();
            let result =
                raw_path(server, "GET", "/api/health/auth", &[("X-API-Key", key)], "").await;
            assert_eq!(result.0, 200);
            result.1["userId"].as_str().unwrap().to_string()
        };
        let first = person(a, token.clone()).await;
        assert_eq!(
            first,
            person(b, idp.sign(json!({"email":"new@example.org"}))).await
        );
        let recycled = person(a, idp.sign(json!({"sub":"new-subject"}))).await;
        assert_ne!(first, recycled);
        let agent = support::action(
            a,
            "edit_user",
            Some(&ada_key),
            json!({"kind":"ai","name":"Switch","teams":["Studio"]}),
        )
        .await
        .1["data"]["user"]["id"]
            .clone();
        let taken = support::action(
            a,
            "edit_user",
            Some(&ada_key),
            json!({"id":agent,"key":"new"}),
        )
        .await
        .1;
        let agent_key = taken["data"]["key"].as_str().unwrap();
        let (mismatch, _) = connect(&format!("{issuer}/"), true).await;
        for key in [&ada_key[..], agent_key] {
            assert_eq!(
                raw_path(
                    mismatch,
                    "GET",
                    "/api/health/auth",
                    &[("X-API-Key", key)],
                    ""
                )
                .await
                .0,
                401
            );
        }
        assert_eq!(raw_path(mismatch, "GET", "/api/join", &[], "").await.0, 502);
        let second_provider = Idp::start().await;
        let (alt, _) = connect(&second_provider.issuer, true).await;
        assert_eq!(
            raw_path(
                alt,
                "GET",
                "/api/health/auth",
                &[("X-API-Key", &ada_key)],
                ""
            )
            .await
            .0,
            401
        );
        assert_ne!(first, person(alt, second_provider.sign(json!({}))).await);
        let now = unix_seconds();
        assert!(
            db.read()
                .await
                .query_one(
                    "SELECT key_hash IS NULL AND runner_device_hash IS NULL FROM users WHERE id=$1",
                    &[&agent.as_str().unwrap()]
                )
                .await
                .unwrap()
                .get::<_, bool>(0)
        );
        let minimal = idp
            .sign_claims(json!({"iss":issuer,"sub":"123","aud":"desktop","iat":now,"exp":now+300}));
        assert_eq!(first, person(a, minimal).await);
    });
}

#[test]
#[ignore = "disposable PostgreSQL"]
fn discovery_rejects_redirect() {
    support::migrated(async |url, schema| {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        let body = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/authorize"),
            "token_endpoint": format!("{issuer}/token"),
            "jwks_uri": format!("{issuer}/keys"),
        });
        tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/.well-known/openid-configuration",
                    get(move || {
                        let body = body.clone();
                        async move { (StatusCode::FOUND, Json(body)) }
                    }),
                ),
            )
            .await
            .unwrap()
        });
        let (db, c) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(c);
        let inbox = hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db)));
        let addr =
            app(
                hyperidle_server::shared_router(inbox, "deployment", "1", &issuer, "desktop")
                    .unwrap(),
            )
            .await;
        assert_eq!(raw_path(addr, "GET", "/api/join", &[], "").await.0, 502);
    });
}

#[test]
#[ignore = "disposable PostgreSQL"]
fn first_human_with_preexisting_global_team_is_founder() {
    support::migrated(async |url, schema| {
        let idp = Idp::start().await;
        let (db, c) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(c);
        db.execute(
            "INSERT INTO teams (id, name, created_at, is_global) VALUES ('team-global', 'Preseeded', '2025-01-01T00:00:00.000Z', true)",
            &[],
        )
        .await
        .unwrap();
        let db = Arc::new(tokio::sync::RwLock::new(db));
        let inbox = hyperidle_server::Inbox::new(db.clone());
        let addr =
            app(
                hyperidle_server::shared_router(inbox, "deployment", "1", &idp.issuer, "desktop")
                    .unwrap(),
            )
            .await;

        let (status, body) = post(addr, &idp.sign(json!({})), json!({})).await;
        assert_eq!(status, 200, "{body}");
        let role: String = db
            .read()
            .await
            .query_one("SELECT role FROM users WHERE oidc_subject = '123'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(role, "founder");
    });
}

#[test]
#[ignore = "disposable PostgreSQL"]
fn concurrent_existing_joins_same_process_close_and_sign_out_race() {
    support::migrated(async |url, schema| {
        let idp = Idp::start().await;
        let issuer = &idp.issuer;
        let connect = async || {
            let (db, c) = url
                .parse::<tokio_postgres::Config>()
                .unwrap()
                .dbname(schema)
                .connect(tokio_postgres::NoTls)
                .await
                .unwrap();
            tokio::spawn(c);
            let db = Arc::new(tokio::sync::RwLock::new(db));
            let inbox = hyperidle_server::Inbox::new(db.clone());
            let router =
                hyperidle_server::shared_router(inbox, "deployment", "1", issuer, "desktop")
                    .unwrap();
            (app(router).await, db)
        };
        let (a, db) = connect().await;
        let (b, _) = connect().await;
        let token = idp.sign(json!({}));

        let (st, first_join) = post(a, &token, json!({"company": "Studio"})).await;
        assert_eq!(st, 200, "{first_join}");
        let key1 = first_join["key"].as_str().unwrap().to_owned();

        // Concurrent subsequent joins by the same existing person across two servers both work.
        let (r2, r3) = tokio::join!(post(a, &token, json!({})), post(b, &token, json!({})));
        assert_eq!((r2.0, r3.0), (200, 200));
        let key2 = r2.1["key"].as_str().unwrap().to_owned();
        let key3 = r3.1["key"].as_str().unwrap().to_owned();
        assert_ne!(key1, key2);
        assert_ne!(key1, key3);
        assert_ne!(key2, key3);
        for key in [&key1, &key2, &key3] {
            for addr in [a, b] {
                assert_eq!(
                    raw_path(addr, "GET", "/api/health/auth", &[("X-API-Key", key)], "")
                        .await
                        .0,
                    200
                );
            }
        }

        // Cross-process sign-out on `b` closes `key1`'s open WS on `a` on event delivery without
        // leaking the event, while `key2`'s WS on `a` stays open and receives the event.
        let team_id: String = db
            .read()
            .await
            .query_one("SELECT id FROM teams WHERE is_global", &[])
            .await
            .unwrap()
            .get(0);
        let mut ws1 = sockets::ws_connect(a, &key1, &["tasks"]).await;
        let mut ws2 = sockets::ws_connect(a, &key2, &["tasks"]).await;
        assert_eq!(
            raw_path(b, "POST", "/api/auth/sign-out", &[("X-API-Key", &key1)], "").await,
            (200, json!({"ok": true}))
        );
        let (task_st, task_body) = support::action(
            a,
            "edit_task",
            Some(&key2),
            json!({"teamId": team_id, "title": "After sign-out"}),
        )
        .await;
        assert_eq!(task_st, 200, "{task_body}");
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), ws1.next())
                .await
                .expect("revoked ws1 should close on event delivery"),
            None | Some(Ok(Message::Close(_)))
        ));
        let ev = sockets::next_ws(&mut ws2).await;
        assert_eq!(ev["type"], "update");
        assert_eq!(ev["topic"], "tasks");

        // Same-process sign-out proactively closes an idle open WS (even subscribed to no topics),
        // without closing sibling device `ws2`.
        let mut ws3_idle = sockets::ws_connect(a, &key3, &[]).await;
        assert_eq!(
            raw_path(a, "POST", "/api/auth/sign-out", &[("X-API-Key", &key3)], "").await,
            (200, json!({"ok": true}))
        );
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), ws3_idle.next())
                .await
                .expect("same-process sign-out should proactively close idle WS"),
            None | Some(Ok(Message::Close(_)))
        ));
        let (task2_st, task2_body) = support::action(
            a,
            "edit_task",
            Some(&key2),
            json!({"teamId": team_id, "title": "Sibling still live"}),
        )
        .await;
        assert_eq!(task2_st, 200, "{task2_body}");
        assert_eq!(sockets::next_ws(&mut ws2).await["topic"], "tasks");
        drop(ws2);

        // Concurrent sign-out for the same device across two servers must return [200, 401], never 403.
        let (st4, j4) = post(a, &token, json!({})).await;
        assert_eq!(st4, 200);
        let key4 = j4["key"].as_str().unwrap().to_owned();
        let (mut lock_db, lock_conn) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(lock_conn);
        let tx = lock_db.transaction().await.unwrap();
        assert!(
            tx.query_opt(
                "SELECT 1 FROM device_sessions WHERE key_hash=encode(sha256(convert_to($1,'UTF8')),'hex') FOR UPDATE",
                &[&key4],
            )
            .await
            .unwrap()
            .is_some()
        );
        let k4a = key4.clone();
        let k4b = key4.clone();
        let h1 = tokio::spawn(async move {
            raw_path(a, "POST", "/api/auth/sign-out", &[("X-API-Key", &k4a)], "").await
        });
        let h2 = tokio::spawn(async move {
            raw_path(b, "POST", "/api/auth/sign-out", &[("X-API-Key", &k4b)], "").await
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                // The row lock spans this transaction. Refresh PostgreSQL’s activity
                // snapshot so a late second request is visible to the next poll.
                tx.batch_execute("SELECT pg_stat_clear_snapshot()").await.unwrap();
                let waiting: i64 = tx
                    .query_one(
                        "SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock' AND query LIKE 'DELETE FROM device_sessions%'",
                        &[],
                    )
                    .await
                    .unwrap()
                    .get(0);
                if waiting >= 2 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("both sign-out requests should reach DELETE");
        tx.commit().await.unwrap();
        let (s1, s2) = (h1.await.unwrap().0, h2.await.unwrap().0);
        let mut codes = [s1, s2];
        codes.sort();
        assert_eq!(codes, [200, 401]);
    });
}

#[test]
#[ignore = "disposable PostgreSQL"]
fn credentials_stay_distinct_across_local_shared_agent_and_deployment() {
    support::migrated(async |url, schema| {
        let idp = Idp::start().await;
        let issuer = &idp.issuer;
        let connect = async |shared: bool| {
            let (db, c) = url
                .parse::<tokio_postgres::Config>()
                .unwrap()
                .dbname(schema)
                .connect(tokio_postgres::NoTls)
                .await
                .unwrap();
            tokio::spawn(c);
            let db = Arc::new(tokio::sync::RwLock::new(db));
            let inbox = hyperidle_server::Inbox::new(db.clone());
            let router = if shared {
                hyperidle_server::shared_router(inbox, "deployment", "1", issuer, "desktop")
                    .unwrap()
            } else {
                hyperidle_server::router(inbox, "deployment", "1").unwrap()
            };
            (app(router).await, db)
        };
        let (shared, db) = connect(true).await;
        let (private, _) = connect(false).await;

        let token = idp.sign(json!({}));
        let (st, joined) = post(shared, &token, json!({"company": "Studio"})).await;
        assert_eq!(st, 200, "{joined}");
        let shared_key = joined["key"].as_str().unwrap().to_owned();
        let (st, me) = raw_path(
            shared,
            "GET",
            "/api/health/auth",
            &[("X-API-Key", &shared_key)],
            "",
        )
        .await;
        assert_eq!(st, 200);
        let ada_id = me["userId"].as_str().unwrap().to_owned();

        // Create an AI agent owned by Ada and mint its agent key.
        let (st, created_agent) = support::action(
            shared,
            "edit_user",
            Some(&shared_key),
            json!({"kind": "ai", "name": "Helper", "ownerUserId": ada_id, "teams": ["Studio"]}),
        )
        .await;
        assert_eq!(st, 200, "{created_agent}");
        let agent_id = created_agent["data"]["user"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let (st, keyed_agent) = support::action(
            shared,
            "edit_user",
            Some(&shared_key),
            json!({"id": agent_id, "key": "new"}),
        )
        .await;
        assert_eq!(st, 200, "{keyed_agent}");
        let agent_key = keyed_agent["data"]["key"].as_str().unwrap().to_owned();

        // Insert a local-mode human credential (key_hash on users).
        db.read()
            .await
            .execute(
                "INSERT INTO users(id,name,kind,role,status,created_at,key_hash)
                 VALUES('local-human','Local','human','founder','active','2025',encode(sha256('local-human-key'),'hex'))",
                &[],
            )
            .await
            .unwrap();

        let auth = async |addr, key: &str| {
            raw_path(addr, "GET", "/api/health/auth", &[("X-API-Key", key)], "").await
        };
        let logout = async |addr, key: &str| {
            raw_path(
                addr,
                "POST",
                "/api/auth/sign-out",
                &[("X-API-Key", key)],
                "",
            )
            .await
        };
        assert_eq!(auth(private, &shared_key).await.0, 401);
        assert_eq!(auth(shared, "local-human-key").await.0, 401);
        assert_eq!(logout(private, "local-human-key").await.0, 403);
        let mut agent_ws = sockets::ws_connect(shared, &agent_key, &["tasks"]).await;
        for addr in [shared, private] {
            for (key, user) in [(&*agent_key, &*agent_id), ("deployment", "")] {
                let (status, body) = auth(addr, key).await;
                assert_eq!((status, body["userId"].as_str()), (200, Some(user)));
                assert_eq!(logout(addr, key).await.0, 403);
            }
        }
        assert_eq!(logout(shared, &shared_key).await, (200, json!({"ok":true})));
        assert_eq!(auth(shared, &shared_key).await.0, 401);
        assert_eq!(auth(shared, &agent_key).await.0, 401);
        assert_eq!(auth(private, "local-human-key").await.0, 200);
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), agent_ws.next())
                .await
                .unwrap(),
            None | Some(Ok(Message::Close(_)))
        ));
    });
}

#[cfg(target_os = "macos")]
#[path = "../support/shared_https.rs"]
mod shared_https;

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn provider_logout() {
    support::migrated(async |url, schema| {
        let idp = Idp::with_suffix("/").await;
        let (db, driver) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(driver);
        let inbox = hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db)));
        let addr =
            app(
                hyperidle_server::shared_router(inbox, "deployment", "1", &idp.issuer, "desktop")
                    .unwrap(),
            )
            .await;
        let now = unix_seconds();
        let login = async |sid: &str, sub: &str, iat: i64| {
            let token = idp
                .sign(json!({"sid":sid,"sub":sub,"iat":iat,"email":format!("{sub}@example.org")}));
            post(addr, &token, json!({"company":"Studio"})).await
        };
        let key = async |sid: &str, sub: &str| {
            login(sid, sub, now - 2).await.1["key"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let a = key("a", "ada").await;
        let b = key("b", "ada").await;
        let c = key("c", "bob").await;
        let probe = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(probe.1);
        let create = async |name: &str| {
            let res = support::action(
                addr,
                "edit_user",
                Some(&a),
                json!({"kind":"ai","name":name,"teams":["Studio"],"key":"new"}),
            )
            .await;
            res.1["data"]["user"]["id"].as_str().unwrap().to_owned()
        };
        let take = async |key: &str, id: &str| {
            let res =
                support::action(addr, "edit_user", Some(key), json!({"id":id,"key":"new"})).await;
            res.1["data"]["key"].as_str().unwrap().to_owned()
        };
        let bot = create("Helper").await;
        let held = take(&a, &bot).await;
        let moved = create("Moved").await;
        let _old = take(&a, &moved).await;
        let on_b = take(&b, &moved).await;
        probe.0.execute("INSERT INTO agent_sessions(id,agent_id,state,attempt) VALUES ('s1',$1,'running',1),('s2',$2,'running',1)",&[&bot,&moved]).await.unwrap();
        let mut socket = sockets::ws_connect(addr, &a, &[]).await;
        let auth = async |k: &str| {
            raw_path(addr, "GET", "/api/health/auth", &[("X-API-Key", k)], "")
                .await
                .0
        };
        let logout = async |extra: Value| {
            let mut payload = json!({
                "iss": idp.issuer, "aud": "desktop", "iat":now, "jti":"one",
                "events":{"http://schemas.openid.net/event/backchannel-logout":{}}
            });
            payload
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let token = idp.sign_claims(payload);
            let url = format!("http://{addr}/api/auth/backchannel-logout");
            let response = Client::default()
                .send(
                    &ClientRequest::post(url)
                        .content(FORM, form_encode([("logout_token", &*token)])),
                )
                .await
                .unwrap();
            let kept = response.head().headers.get("cache-control");
            assert_eq!(kept, Some(&b"no-store"[..]));
            response.status()
        };
        let url = format!("http://{addr}/api/auth/backchannel-logout");
        let twice = form_encode([("logout_token", "x"), ("logout_token", "y")]);
        for request in [
            ClientRequest::post(&url),
            ClientRequest::post(&url).content(FORM, twice),
        ] {
            let response = Client::default().send(&request).await.unwrap();
            assert_eq!(response.status(), 400);
            let body = response.bytes(4096).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap()["error"],
                "Invalid logout token."
            );
        }
        idp.fail_keys.store(true, Ordering::Relaxed);
        assert_eq!(logout(json!({"sub":"ada"})).await, 502);
        idp.fail_keys.store(false, Ordering::Relaxed);
        for bad in [
            json!({"sub":"ada","events":{}}),
            json!({}),
            json!({"sub":"ada","exp":now-10}),
            json!({"sub":"ada","iat":now+1000}),
            json!({"sub":"ada","jti":" "}),
            json!({"sub":"ada","iss":"different"}),
            json!({"sub":"ada","nonce":"bad"}),
            json!({"sub":"ada","aud":"different"}),
            json!({"sub":"ada","iat":now-3600}),
            json!({"sub":"ada","sid":null}),
        ] {
            assert_eq!(logout(bad).await, 400);
        }
        assert_eq!(auth(&a).await, 200);
        assert_eq!(auth(&held).await, 200);
        assert_eq!(logout(json!({"sid":"a"})).await, 200);
        assert_eq!((auth(&held).await, auth(&on_b).await), (401, 200));
        assert_eq!(probe.0.query_one("SELECT count(*) FROM agent_sessions WHERE (id='s1' AND state='ended' AND outcome='stopped' AND ended_at IS NOT NULL) OR (id='s2' AND state='running')",&[]).await.unwrap().get::<_,i64>(0),2);
        assert_eq!(
            (auth(&a).await, auth(&b).await, auth(&c).await),
            (401, 200, 200)
        );
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), socket.next())
                .await
                .unwrap(),
            None | Some(Ok(Message::Close(_)))
        ));
        assert_eq!(
            raw_path(addr, "POST", "/api/auth/ws-token", &[("X-API-Key", &a)], "")
                .await
                .0,
            401
        );
        assert_eq!(login("a", "ada", now - 2).await.0, 401);
        assert_eq!(logout(json!({"jti":"two","sub":"ada"})).await, 200);
        assert_eq!((auth(&b).await, auth(&c).await), (401, 200));
        assert_eq!(auth(&on_b).await, 401);
        let fresh = login("new", "ada", now + 1).await.1;
        assert_eq!(logout(json!({"jti":"two","sub":"ada"})).await, 200);
        assert_eq!(auth(fresh["key"].as_str().unwrap()).await, 200);
    })
}

fn unix_seconds() -> i64 {
    let now = std::time::SystemTime::now();
    (hyperidle_domain::dates::unix_nanos(now) / 1_000_000_000) as i64
}
