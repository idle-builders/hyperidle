mod support;
use axum::{Json, Router, http::StatusCode, routing::get};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as URL};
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
    _dir: tempfile::TempDir,
    key: std::path::PathBuf,
    issuer: String,
    fail_discovery: Arc<AtomicBool>,
    fail_keys: Arc<AtomicBool>,
}

impl Idp {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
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
        let n = URL.encode(
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect::<Vec<_>>(),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        let metadata = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/authorize"),
            "token_endpoint": format!("{issuer}/token"),
            "jwks_uri": format!("{issuer}/keys"),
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
            "aud": "desktop",
            "exp": time::OffsetDateTime::now_utc().unix_timestamp() + 600,
            "name": "Ada",
            "email": "Ada@Example.org",
            "email_verified": true,
        });
        claims
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let data = format!(
            "{}.{}",
            URL.encode(br#"{"alg":"RS256","kid":"one"}"#),
            URL.encode(claims.to_string())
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
        format!("{data}.{}", URL.encode(sig.stdout))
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

        let (a, db) = connect(&format!("{issuer}/"), true).await;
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

        // Rejected tokens: expired, exp==now, future nbf, unverified email, wrong/array iss, wrong aud, empty sub, forged, HS256.
        let now_ts = time::OffsetDateTime::now_utc().unix_timestamp();
        for bad in [
            json!({"exp": 1}),
            json!({"exp": now_ts}),
            json!({"nbf": now_ts + 60}),
            json!({"email_verified": false}),
            json!({"email_verified": "true"}),
            json!({"email": "   "}),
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
            URL.encode(br#"{"alg":"HS256","kid":"one"}"#),
            URL.encode(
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

        // Oversized body returns JSON 413 PAYLOAD_TOO_LARGE (not plain text).
        let socket = tokio::net::TcpStream::connect(a).await.unwrap();
        let (mut rx, mut tx) = socket.into_split();
        let auth_hdr = format!(
            "POST /api/join HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
        );
        let writer = tokio::spawn(async move {
            let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, auth_hdr.as_bytes()).await;
            let chunk = [b' '; 65_536];
            for _ in 0..32 {
                let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, b"10000\r\n").await;
                let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, &chunk).await;
                let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, b"\r\n").await;
            }
            let _ = tokio::io::AsyncWriteExt::write_all(&mut tx, b"1\r\n \r\n").await;
            let _ = tokio::io::AsyncWriteExt::flush(&mut tx).await;
        });
        let mut raw_413 = String::new();
        let _ = tokio::io::AsyncReadExt::read_to_string(&mut rx, &mut raw_413).await;
        let _ = writer.await;
        let (head_413, body_413) = raw_413
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("expected HTTP 413 response, got {raw_413:?}"));
        assert_eq!(head_413.split_whitespace().nth(1), Some("413"));
        assert_eq!(
            serde_json::from_str::<Value>(body_413)
                .unwrap_or_else(|e| panic!("non-JSON 413: {e}: {body_413:?}")),
            json!({"error": "Request body too large", "code": "PAYLOAD_TOO_LARGE"})
        );

        let (status, v) = post(a, &token, json!({})).await;
        assert_eq!(status, 409);
        assert_eq!(v["details"]["needsTeam"], true);

        // Concurrent first join for same person: one user, one team, distinct keys, only last key works.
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
        let mut codes = [auth(&x.1).await, auth(&y.1).await];
        codes.sort();
        assert_eq!(codes, [200, 401]);
        assert_eq!(
            support::action(a, "open_user", y.1["key"].as_str(), json!({}))
                .await
                .0,
            auth(&y.1).await
        );

        // Concurrent rotation for an existing person: both succeed, exactly one key remains valid.
        let (r1, r2) = tokio::join!(post(a, &token, json!({})), post(b, &token, json!({})));
        assert_eq!((r1.0, r2.0), (200, 200));
        assert_ne!(r1.1["key"], r2.1["key"]);
        let mut rot_codes = [auth(&r1.1).await, auth(&r2.1).await];
        rot_codes.sort();
        assert_eq!(rot_codes, [200, 401]);
        let ada_key = if auth(&r1.1).await == 200 {
            r1.1["key"].as_str().unwrap().to_owned()
        } else {
            r2.1["key"].as_str().unwrap().to_owned()
        };

        // Blank name falls back to trimmed email; email whitespace is trimmed on storage.
        let other = idp.sign(json!({
            "email": " Other@Example.org ",
            "name": "   ",
            "sub": "456",
        }));
        assert_eq!(post(a, &other, json!({})).await.0, 200);
        let db_read = db.read().await;
        let rows = db_read
            .query(
                "SELECT u.email, u.name, u.role, t.name
                 FROM users u
                 JOIN user_teams ut ON ut.user_id = u.id
                 JOIN teams t ON t.id = ut.team_id
                 WHERE u.kind = 'human'
                 ORDER BY u.email",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get::<_, String>(0), "ada@example.org");
        assert_eq!(rows[0].get::<_, String>(1), "Ada");
        assert_eq!(rows[0].get::<_, String>(2), "founder");
        assert_eq!(rows[1].get::<_, String>(0), "other@example.org");
        assert_eq!(rows[1].get::<_, String>(1), "other@example.org");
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
                "ALTER TABLE users ADD CONSTRAINT no_more CHECK (email IS DISTINCT FROM 'third@example.org')",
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
            503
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
        // Rollback on existing user rotation failure preserves the previous working key.
        db_read
            .batch_execute(
                "ALTER TABLE users ADD CONSTRAINT freeze_ada CHECK (email IS DISTINCT FROM 'ada@example.org') NOT VALID",
            )
            .await
            .unwrap();
        assert_eq!(post(b, &token, json!({})).await.0, 503);
        db_read
            .batch_execute("ALTER TABLE users DROP CONSTRAINT freeze_ada")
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
            .query_one(
                "SELECT role FROM users WHERE email = 'ada@example.org'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(role, "founder");
    });
}
