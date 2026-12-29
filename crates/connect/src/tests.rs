use super::*;
use hyperidle_http::{Head, Response};
use std::{
    collections::HashMap,
    future::Future,
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
};

/// Where the sign-in page is told to send the browser back to.
fn callback(url: &Url) -> String {
    let found = url.query_pairs().find(|(k, _)| k == "redirect_uri");
    found.unwrap().1.into_owned()
}

/// The host and port a callback address is served on.
fn listens_on(callback: &str) -> &str {
    callback
        .trim_start_matches("http://")
        .trim_end_matches("/callback")
}

/// `Login::start` on a free callback port: the app's own one may be taken.
async fn sign_in(
    base: &str,
    browser: impl FnOnce(Url) -> Result<(), Error>,
) -> Result<Login, Error> {
    Login::start_at(base, 0, browser).await
}

type Answer = Box<dyn Fn(&Head, &[u8]) -> Response + Send + Sync>;

/// A stand-in service: what each "METHOD /path" answers. Anything else is not found.
#[derive(Default)]
struct Service(Vec<(String, Answer)>);

impl Service {
    fn on(
        mut self,
        route: impl Into<String>,
        answer: impl Fn(&Head, &[u8]) -> Response + Send + Sync + 'static,
    ) -> Self {
        self.0.push((route.into(), Box::new(answer)));
        self
    }

    /// Answers `route` with the same words every time.
    fn says(self, route: impl Into<String>, status: u16, words: Value) -> Self {
        self.on(route, move |_, _| reply(status, &words))
    }

    fn serve(self, listener: TcpListener) {
        let routes = Arc::new(self);
        tokio::spawn(hyperidle_http::serve(
            listener,
            std::future::pending(),
            move |request| {
                let routes = routes.clone();
                Box::pin(async move {
                    let body = request.body(64 * 1024).await.unwrap();
                    let asked = format!("{} {}", request.head.method, request.head.path());
                    match routes.0.iter().find(|(route, _)| *route == asked) {
                        Some((_, answer)) => answer(&request.head, &body),
                        None => Response::new(404),
                    }
                })
            },
        ));
    }

    async fn spawn(self) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        self.serve(listener);
        base
    }
}

fn reply(status: u16, words: &Value) -> Response {
    Response::new(status).body("application/json", words.to_string())
}

fn header<'a>(head: &'a Head, name: &str) -> &'a str {
    str::from_utf8(head.headers.get(name).unwrap_or_default()).unwrap()
}

fn ok_health(version: &'static str) -> Service {
    Service::default().says(
        "GET /api/health",
        200,
        json!({"status": "ok", "version": version}),
    )
}

#[test]
fn address_normalizes_and_rejects_invalid_inputs() {
    assert_eq!(address("example.com"), Ok("https://example.com".into()));
    assert_eq!(
        address("  https://example.com/team///  "),
        Ok("https://example.com/team".into())
    );
    assert_eq!(
        address("http://127.0.0.1:3001/"),
        Ok("http://127.0.0.1:3001".into())
    );
    assert_eq!(
        address("http://[::1]:3001/"),
        Ok("http://[::1]:3001".into())
    );
    assert_eq!(
        address("http://example.org"),
        Ok("http://example.org".into())
    );
    assert_eq!(
        address("http://localhost:3001/"),
        Ok("http://localhost:3001".into())
    );

    for bad in [
        "",
        "   ",
        "ftp://example.com",
        "javascript:alert(1)",
        "https://user@example.com",
        "https://:pass@example.com",
        "https://example.com?x=1",
        "https://example.com#frag",
        "//example.com",
        "/example.com",
        "\\\\example.com",
        "https://ex\nample.com",
        "https://example.com/a\tb",
    ] {
        assert_eq!(
            address(bad),
            Err(Error::Address),
            "expected Address error for {bad:?}"
        );
    }
}

#[tokio::test]
async fn browser_login_s256_stale_callbacks_cancellation_and_needs_team_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fields = json!({
        "clientId": "desktop",
        "authorizationEndpoint": format!("{base}/authorize?ignored=1"),
        "tokenEndpoint": format!("{base}/token"),
    });
    let expected = Arc::new(Mutex::new(String::new()));
    let challenge = expected.clone();
    let asked = Arc::new(Mutex::new(String::new()));
    let redirect = asked.clone();
    Service::default()
        .says(
            "GET /api/health",
            200,
            json!({"status": "ok", "version": "1.1"}),
        )
        .says("GET /api/join", 200, fields)
        .on("POST /api/join", |head, body| {
            assert_eq!(header(head, "authorization"), "Bearer signed");
            let data: Value = serde_json::from_slice(body).unwrap();
            if let Some(company) = data.get("company") {
                let Some(name) = company.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                    return reply(400, &json!({"error": "Name your company."}));
                };
                if name == "Studio" {
                    return reply(200, &json!({"key": "person-key"}));
                }
            }
            reply(409, &json!({"details": {"needsTeam": true}}))
        })
        .on("POST /token", move |_, body| {
            let mut form = Url::parse("http://form/").unwrap();
            form.set_query(Some(str::from_utf8(body).unwrap()));
            let f: HashMap<String, String> = form.query_pairs().into_owned().collect();
            assert_eq!(f["code"], "code+here");
            assert_eq!(f["client_id"], "desktop");
            assert_eq!(f["grant_type"], "authorization_code");
            assert_eq!(f["redirect_uri"], *redirect.lock().unwrap());
            assert_eq!(f["code_verifier"].len(), 43);
            assert_eq!(
                base64::encode_url(Sha256::digest(&f["code_verifier"])),
                *challenge.lock().unwrap()
            );
            reply(200, &json!({"id_token": "signed"}))
        })
        .on("GET /api/health/auth", |head, _| {
            assert_eq!(header(head, "x-api-key"), "person-key");
            reply(200, &json!({"status": "ok", "userId": "ada"}))
        })
        .on("POST /api/actions/open_user", |head, _| {
            assert_eq!(header(head, "x-api-key"), "person-key");
            reply(
                200,
                &json!({
                    "ok": true,
                    "data": {
                        "user": {
                            "id": "ada",
                            "kind": "human",
                            "teams": [{"id": "global", "isGlobal": true}]
                        }
                    }
                }),
            )
        })
        .serve(listener);

    assert!(matches!(
        Login::start("ftp://example.org", |_| panic!()).await,
        Err(Error::Address)
    ));
    let outdated = |server: &str| Error::Outdated {
        app: "2.0".into(),
        server: server.into(),
    };
    assert_eq!(
        sign_in(&base, |_| Err(Error::Busy)).await.err(),
        Some(Error::Busy)
    );
    // `start` wants the one address the identity provider knows. Busy says the same when the
    // running app, or another test run, has it just now.
    let refused = Login::start(&base, |url| {
        assert_eq!(callback(&url), "http://127.0.0.1:52817/callback");
        Err(Error::Unavailable)
    })
    .await
    .err();
    assert!(matches!(refused, Some(Error::Unavailable | Error::Busy)));

    // Direct future drop (not just task abort) immediately frees the fixed callback port.
    let stale = {
        let seen = Arc::new(Mutex::new(None));
        let capture = seen.clone();
        let mut fut = pin!(sign_in(&base, move |url| {
            *capture.lock().unwrap() = Some(url);
            Ok(())
        }));
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Pending => {
                    if let Some(url) = seen.lock().unwrap().take() {
                        break url;
                    }
                    tokio::task::yield_now().await;
                }
                Poll::Ready(res) => panic!("expected pending login, got {}", res.is_ok()),
            }
        }
    };
    // Immediately bindable right after dropping fut, without awaiting anything else.
    drop(
        TcpListener::bind(listens_on(&callback(&stale)))
            .await
            .unwrap(),
    );

    let stale_state = stale
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let callback_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
    let task_slot = callback_task.clone();
    let used = asked.clone();
    let login = sign_in(&base, move |url| {
        let callback = callback(&url);
        *used.lock().unwrap() = callback.clone();
        let q = url.query_pairs().into_owned().collect::<HashMap<_, _>>();
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["client_id"], "desktop");
        assert_eq!(q["scope"], "openid profile");
        assert_eq!(q["prompt"], "select_account");
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["redirect_uri"], callback);
        assert!(!q.contains_key("ignored"));
        *expected.lock().unwrap() = q["code_challenge"].clone();
        assert_ne!(q["state"], stale_state);
        *task_slot.lock().unwrap() = Some(tokio::spawn(async move {
            let http = Client::builder().no_proxy().build().unwrap();
            // Non-callback path returns 404 and keeps waiting.
            assert_eq!(
                http.get(callback.trim_end_matches("callback"))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                404
            );
            // Stale code callback returns 400 and keeps waiting.
            assert_eq!(
                http.get(format!("{callback}?state={stale_state}&code=old"))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                400
            );
            // Stale error callback returns 400 and keeps waiting.
            assert_eq!(
                http.get(format!(
                    "{callback}?state={stale_state}&error=access_denied"
                ))
                .send()
                .await
                .unwrap()
                .status(),
                400
            );
            // Duplicate state (stale + current, or current + extra) must be rejected as 400 without consuming login.
            for dup in [
                format!(
                    "{callback}?state={stale_state}&state={}&code=hijack",
                    q["state"]
                ),
                format!("{callback}?state={}&state=extra&code=hijack", q["state"]),
            ] {
                assert_eq!(http.get(dup).send().await.unwrap().status(), 400);
            }
            // Valid callback finishes the login with 200.
            let ok = http
                .get(format!("{callback}?state={}&code=code%2Bhere", q["state"]))
                .send()
                .await
                .unwrap();
            assert_eq!(ok.status(), 200);
            assert_eq!(
                ok.text().await.unwrap(),
                "Signed in. You can close this tab."
            );
        }));
        Ok(())
    })
    .await
    .unwrap();
    callback_task.lock().unwrap().take().unwrap().await.unwrap();

    // Retry needsTeam: omitted or blank company returns Company, then trimmed name succeeds.
    assert!(matches!(login.join(None).await, Err(Error::Company(_))));
    assert!(matches!(
        login.join(Some("   ")).await,
        Err(Error::Company(_))
    ));
    let account = login.join(Some("  Studio  ")).await.unwrap();
    verify(&base, "1.0", "person-key", "ada", "global")
        .await
        .unwrap();
    assert_eq!(
        verify(&base, "1.0", "person-key", "ada", "other").await,
        Err(Error::Identity)
    );
    assert_eq!(
        verify(&base, "1.0", "person-key", "other", "global").await,
        Err(Error::Identity)
    );
    assert_eq!(
        verify(&base, "2.0", "person-key", "ada", "global").await,
        Err(outdated("1.1"))
    );
    assert_eq!(
        (account.address, account.team, account.person, account.key),
        (base, "global".into(), "ada".into(), "person-key".into())
    );
    let used = asked.lock().unwrap().clone();
    TcpListener::bind(listens_on(&used)).await.unwrap();
}

#[tokio::test]
async fn version_checks_reject_whitespace_padded_mismatch_and_bad_health() {
    let joinable = |service: Service| service.says("GET /api/join", 200, json!({}));
    // Whitespace-padded incompatible major version must not bypass version_fits.
    let padded = joinable(ok_health(" 2.0 ")).spawn().await;
    for app in ["1.0", " 1.0 "] {
        assert_eq!(
            verify(&padded, app, "key", "ada", "global").await.err(),
            Some(Error::Outdated {
                app: "1.0".into(),
                server: "2.0".into()
            })
        );
    }

    // A server that names no version is not held to one.
    let unversioned = Service::default()
        .says("GET /api/health", 200, json!({"status": "ok"}))
        .says("POST /api/auth/sign-out", 200, json!({"ok": true}))
        .spawn()
        .await;
    assert_eq!(sign_out(&unversioned, "1.0", "person-key").await, Ok(()));

    let bad_status = joinable(Service::default().says(
        "GET /api/health",
        200,
        json!({"status": "degraded", "version": "1.0"}),
    ))
    .spawn()
    .await;
    assert!(matches!(
        verify(&bad_status, "1.0", "key", "ada", "global").await,
        Err(Error::Unavailable)
    ));

    // 409 needsTeam on /api/health must not be misclassified as Error::Company.
    let conflict_health = joinable(Service::default().says(
        "GET /api/health",
        409,
        json!({"details": {"needsTeam": true}}),
    ))
    .spawn()
    .await;
    assert!(matches!(
        verify(&conflict_health, "1.0", "key", "ada", "global").await,
        Err(Error::Unavailable)
    ));
}

#[tokio::test]
async fn malformed_provider_fails_before_opening_browser() {
    let cases = [
        (
            json!({"authorizationEndpoint": "https://id.example.com/a", "tokenEndpoint": "https://id.example.com/t"}),
            Error::Unavailable,
        ),
        (
            json!({"clientId": "   ", "authorizationEndpoint": "https://id.example.com/a", "tokenEndpoint": "https://id.example.com/t"}),
            Error::Unavailable,
        ),
        (
            json!({"clientId": "d", "authorizationEndpoint": "", "tokenEndpoint": "https://id.example.com/t"}),
            Error::Unavailable,
        ),
        (
            json!({"clientId": "d", "authorizationEndpoint": "https://id.example.com/a"}),
            Error::Unavailable,
        ),
        (
            json!({"clientId": "d", "authorizationEndpoint": "http://evil.example.com/a", "tokenEndpoint": "https://id.example.com/t"}),
            Error::Address,
        ),
        (
            json!({"clientId": "d", "authorizationEndpoint": "https://id.example.com/a", "tokenEndpoint": "http://evil.example.com/t"}),
            Error::Address,
        ),
        (
            json!({"clientId": "d", "authorizationEndpoint": "javascript:alert(1)", "tokenEndpoint": "https://id.example.com/t"}),
            Error::Address,
        ),
        (
            json!({"clientId": "d", "authorizationEndpoint": "https://user:pass@id.example.com/a", "tokenEndpoint": "https://id.example.com/t"}),
            Error::Address,
        ),
        (
            json!({"clientId": "d", "authorizationEndpoint": "https://id.example.com/a#frag", "tokenEndpoint": "https://id.example.com/t"}),
            Error::Address,
        ),
        (
            json!({"clientId": "d", "authorizationEndpoint": "https://id.example.com/au\nth", "tokenEndpoint": "https://id.example.com/t"}),
            Error::Address,
        ),
        (
            json!({"clientId": "d", "authorizationEndpoint": "https://id.example.com/a", "tokenEndpoint": "https://id.example.com/to\rken"}),
            Error::Address,
        ),
    ];

    for (payload, expected) in cases {
        let base = ok_health("1.0")
            .says("GET /api/join", 200, payload)
            .spawn()
            .await;
        let err = Login::start(&base, |_| panic!("browser must not open")).await;
        assert!(
            matches!(err, Err(ref e) if e == &expected),
            "got {:?}",
            err.err()
        );
    }

    // 404 or 409-needsTeam on GET /api/join is never a request for a company name.
    for (status, expected) in [(404, Error::NoSignIn), (409, Error::SignInService)] {
        let base = ok_health("1.0")
            .says(
                "GET /api/join",
                status,
                json!({"details": {"needsTeam": true}}),
            )
            .spawn()
            .await;
        assert_eq!(
            Login::start(&base, |_| panic!()).await.err(),
            Some(expected)
        );
    }

    // Remote HTTPS servers must not point OAuth endpoints at loopback HTTP (SSRF guard).
    for (auth, token) in [
        ("http://127.0.0.1:8080/a", "https://id.example.com/t"),
        ("https://id.example.com/a", "http://127.0.0.1:8080/t"),
        ("http://[::1]:8080/a", "https://id.example.com/t"),
        ("https://id.example.com/a", "http://[::1]:8080/t"),
    ] {
        let p = json!({"clientId": "d", "authorizationEndpoint": auth, "tokenEndpoint": token});
        assert_eq!(
            provider_config("https://team.example.com", &p).err(),
            Some(Error::Address)
        );
    }
    let valid_https = json!({
        "clientId": "d",
        "authorizationEndpoint": "https://id.example.com/a",
        "tokenEndpoint": "https://id.example.com/t"
    });
    assert!(provider_config("https://team.example.com", &valid_https).is_ok());
}

#[tokio::test]
async fn callback_failures_busy_port_and_bad_token_exchange() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let token_reply: Arc<Mutex<(u16, Value)>> =
        Arc::new(Mutex::new((200, json!({"id_token": "signed"}))));
    let reply_state = token_reply.clone();
    let fields = json!({
        "clientId": "desktop",
        "authorizationEndpoint": format!("{base}/authorize"),
        "tokenEndpoint": format!("{base}/token"),
    });
    ok_health("1.0")
        .says("GET /api/join", 200, fields)
        .on("POST /token", move |_, _| {
            let (status, body) = reply_state.lock().unwrap().clone();
            reply(status, &body)
        })
        .serve(listener);

    // Busy fixed callback port fails with Busy and does not open browser.
    let blocker = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let taken = blocker.local_addr().unwrap().port();
    assert!(matches!(
        Login::start_at(&base, taken, |_| panic!(
            "browser must not open when port is busy"
        ))
        .await,
        Err(Error::Busy)
    ));
    drop(blocker);
    assert_eq!(
        Error::Busy.to_string(),
        "Another program is using the port HyperIdle needs to sign you in. Close it and try again."
    );

    // Browser launch error frees the callback port immediately.
    let mut used = String::new();
    assert!(matches!(
        sign_in(&base, |url| {
            used = callback(&url);
            Err(Error::Unavailable)
        })
        .await,
        Err(Error::Unavailable)
    ));
    drop(TcpListener::bind(listens_on(&used)).await.unwrap());

    // Valid-state denial cases: provider error, missing code, whitespace code, code+error, duplicate code.
    let denied = || Error::Refused("Sign-in denied: access_denied".into());
    for (suffix, expected) in [
        ("error=access_denied", denied()),
        ("", Error::Unfinished),
        ("code=%20%20", Error::Unfinished),
        ("code=ok&error=access_denied", denied()),
        ("code=first&code=second", Error::Unfinished),
    ] {
        let task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
        let slot = task.clone();
        let used = Arc::new(Mutex::new(String::new()));
        let seen = used.clone();
        let res = sign_in(&base, move |url| {
            let callback = callback(&url);
            *seen.lock().unwrap() = callback.clone();
            let state = url
                .query_pairs()
                .find(|(k, _)| k == "state")
                .unwrap()
                .1
                .into_owned();
            let query = if suffix.is_empty() {
                format!("state={state}")
            } else {
                format!("state={state}&{suffix}")
            };
            *slot.lock().unwrap() = Some(tokio::spawn(async move {
                let http = Client::builder().no_proxy().build().unwrap();
                let resp = http
                    .get(format!("{callback}?{query}"))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(resp.status(), 400, "suffix={suffix}");
            }));
            Ok(())
        })
        .await;
        task.lock().unwrap().take().unwrap().await.unwrap();
        assert!(
            matches!(res, Err(ref e) if e == &expected),
            "suffix={suffix} got {:?}",
            res.err()
        );
        let used = used.lock().unwrap().clone();
        drop(TcpListener::bind(listens_on(&used)).await.unwrap());
    }

    // Token endpoint replies without a usable ID token.
    for (status, body) in [
        (200, json!({"id_token": "bad\r\ntoken"})),
        (409, json!({"details": {"needsTeam": true}})),
        (401, json!({"error": "invalid_client"})),
    ] {
        *token_reply.lock().unwrap() = (status, body);
        let task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
        let slot = task.clone();
        let used = Arc::new(Mutex::new(String::new()));
        let seen = used.clone();
        let res = sign_in(&base, move |url| {
            let callback = callback(&url);
            *seen.lock().unwrap() = callback.clone();
            let state = url
                .query_pairs()
                .find(|(k, _)| k == "state")
                .unwrap()
                .1
                .into_owned();
            *slot.lock().unwrap() = Some(tokio::spawn(async move {
                let http = Client::builder().no_proxy().build().unwrap();
                let resp = http
                    .get(format!("{callback}?state={state}&code=ok"))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(resp.status(), 200);
            }));
            Ok(())
        })
        .await;
        task.lock().unwrap().take().unwrap().await.unwrap();
        assert!(matches!(res, Err(Error::NoToken)), "got {:?}", res.err());
    }
}

#[tokio::test]
async fn signed_in_identity_checks_reject_invalid_accounts() {
    struct Scenario {
        name: &'static str,
        auth: (StatusCode, Value),
        open_user: (StatusCode, Value),
        expected: Error,
        expect_open_user_called: bool,
    }

    let scenarios = [
        Scenario {
            name: "deployment key (empty userId)",
            auth: (StatusCode::OK, json!({"status": "ok", "userId": ""})),
            open_user: (StatusCode::OK, json!({"ok": true, "data": {"user": null}})),
            expected: Error::Identity,
            expect_open_user_called: false,
        },
        Scenario {
            name: "auth status not ok",
            auth: (StatusCode::OK, json!({"status": "bad", "userId": "ada"})),
            open_user: (
                StatusCode::OK,
                json!({"ok": true, "data": {"user": {"id": "ada", "kind": "human", "teams": [{"id": "g", "isGlobal": true}]}}}),
            ),
            expected: Error::Identity,
            expect_open_user_called: false,
        },
        Scenario {
            name: "open_user ok false",
            auth: (StatusCode::OK, json!({"status": "ok", "userId": "ada"})),
            open_user: (
                StatusCode::OK,
                json!({"ok": false, "data": {"user": {"id": "ada", "kind": "human", "teams": [{"id": "g", "isGlobal": true}]}}}),
            ),
            expected: Error::Identity,
            expect_open_user_called: true,
        },
        Scenario {
            name: "mismatched user id",
            auth: (StatusCode::OK, json!({"status": "ok", "userId": "ada"})),
            open_user: (
                StatusCode::OK,
                json!({"ok": true, "data": {"user": {"id": "bob", "kind": "human", "teams": [{"id": "g", "isGlobal": true}]}}}),
            ),
            expected: Error::Identity,
            expect_open_user_called: true,
        },
        Scenario {
            name: "non-human user",
            auth: (StatusCode::OK, json!({"status": "ok", "userId": "mira"})),
            open_user: (
                StatusCode::OK,
                json!({"ok": true, "data": {"user": {"id": "mira", "kind": "ai", "teams": [{"id": "g", "isGlobal": true}]}}}),
            ),
            expected: Error::Identity,
            expect_open_user_called: true,
        },
        Scenario {
            name: "no global team",
            auth: (StatusCode::OK, json!({"status": "ok", "userId": "ada"})),
            open_user: (
                StatusCode::OK,
                json!({"ok": true, "data": {"user": {"id": "ada", "kind": "human", "teams": [{"id": "sub", "isGlobal": false}]}}}),
            ),
            expected: Error::Identity,
            expect_open_user_called: true,
        },
        Scenario {
            name: "global team blank id",
            auth: (StatusCode::OK, json!({"status": "ok", "userId": "ada"})),
            open_user: (
                StatusCode::OK,
                json!({"ok": true, "data": {"user": {"id": "ada", "kind": "human", "teams": [{"id": "   ", "isGlobal": true}]}}}),
            ),
            expected: Error::Identity,
            expect_open_user_called: true,
        },
        Scenario {
            name: "409 needsTeam on health/auth is Unavailable",
            auth: (
                StatusCode::CONFLICT,
                json!({"details": {"needsTeam": true}}),
            ),
            open_user: (StatusCode::OK, json!({})),
            expected: Error::Unavailable,
            expect_open_user_called: false,
        },
        Scenario {
            name: "409 needsTeam on open_user is Unavailable",
            auth: (StatusCode::OK, json!({"status": "ok", "userId": "ada"})),
            open_user: (
                StatusCode::CONFLICT,
                json!({"details": {"needsTeam": true}}),
            ),
            expected: Error::Unavailable,
            expect_open_user_called: true,
        },
        Scenario {
            name: "401 on health/auth is Denied",
            auth: (StatusCode::UNAUTHORIZED, json!({"error": "nope"})),
            open_user: (StatusCode::OK, json!({})),
            expected: Error::Denied,
            expect_open_user_called: false,
        },
    ];

    for scenario in scenarios {
        let open_called = Arc::new(AtomicBool::new(false));
        let open_flag = open_called.clone();
        let auth_resp = scenario.auth;
        let open_resp = scenario.open_user;
        let base = Service::default()
            .says("POST /api/join", 200, json!({"key": "person-key"}))
            .says("GET /api/health/auth", auth_resp.0.as_u16(), auth_resp.1)
            .on("POST /api/actions/open_user", move |_, _| {
                open_flag.store(true, Ordering::SeqCst);
                reply(open_resp.0.as_u16(), &open_resp.1)
            })
            .spawn()
            .await;
        let login = Login {
            http: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
                .unwrap(),
            base,
            token: "signed".into(),
        };
        let err = login.join(None).await.err();
        assert_eq!(err, Some(scenario.expected), "scenario: {}", scenario.name);
        assert_eq!(
            open_called.load(Ordering::SeqCst),
            scenario.expect_open_user_called,
            "open_user call mismatch for scenario: {}",
            scenario.name
        );
    }

    // A refused join passes on the server's own words, or says it did not work.
    let join_calls = Arc::new(AtomicUsize::new(0));
    let counter = join_calls.clone();
    let base = Service::default()
        .on("POST /api/join", move |_, _| {
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                reply(409, &json!({"details": {"needsTeam": false}}))
            } else {
                reply(401, &json!({"error": "expired"}))
            }
        })
        .spawn()
        .await;
    let login = Login {
        http: Client::builder().no_proxy().build().unwrap(),
        base,
        token: "signed".into(),
    };
    for error in [
        Error::Refused("That did not work.".into()),
        Error::Expired("expired".into()),
    ] {
        assert_eq!(login.join(None).await.err(), Some(error));
    }
}

#[tokio::test]
async fn verify_rejects_non_canonical_address_bad_keys_and_malformed_identity() {
    let hit = Arc::new(AtomicBool::new(false));
    let hit_health = hit.clone();
    let user = |id: &str, teams: Value| json!({"ok": true, "data": {"user": {"id": id, "kind": "human", "teams": teams}}});
    let global = || json!([{"id": "global", "isGlobal": true}]);
    let base = Service::default()
        .on("GET /api/health", move |_, _| {
            hit_health.store(true, Ordering::SeqCst);
            reply(200, &json!({"status": "ok", "version": "1.1"}))
        })
        .on("GET /api/health/auth", |head, _| {
            match header(head, "x-api-key") {
                "blocked-key" => reply(403, &json!({})),
                "person-key" => reply(200, &json!({"status": "ok", "userId": "ada"})),
                _ => reply(401, &json!({"error": "denied"})),
            }
        })
        .says(
            "POST /api/actions/open_user",
            200,
            user(
                "ada",
                json!([{"id": "sub", "isGlobal": false}, {"id": "global", "isGlobal": true}]),
            ),
        )
        .spawn()
        .await;

    // Non-canonical server URLs must fail with Address BEFORE any network call.
    assert_eq!(
        verify(&format!("{base}/"), "1.0", "person-key", "ada", "global").await,
        Err(Error::Address)
    );
    assert_eq!(
        verify("example.com", "1.0", "person-key", "ada", "global").await,
        Err(Error::Address)
    );
    assert_eq!(
        verify("ftp://example.org", "1.0", "person-key", "ada", "global").await,
        Err(Error::Address)
    );
    assert!(
        !hit.load(Ordering::SeqCst),
        "non-canonical address must fail before contacting server"
    );

    // Invalid keys must fail with Identity BEFORE contacting server.
    for bad_key in ["", "   ", "bad key", "bad\nkey"] {
        assert_eq!(
            verify(&base, "1.0", bad_key, "ada", "global").await,
            Err(Error::Identity),
            "expected Identity error for bad key {bad_key:?}"
        );
    }
    assert!(
        !hit.load(Ordering::SeqCst),
        "malformed key must fail before contacting server"
    );

    // Valid verify finds the global team even when non-global teams appear first.
    verify(&base, "1.0", "person-key", "ada", "global")
        .await
        .unwrap();
    // Non-global team id must be rejected.
    assert_eq!(
        verify(&base, "1.0", "person-key", "ada", "sub").await,
        Err(Error::Identity)
    );
    // Only a rejected credential invalidates a saved login.
    assert_eq!(
        verify(&base, "1.0", "revoked-key", "ada", "global").await,
        Err(Error::Revoked)
    );
    assert_eq!(
        verify(&base, "1.0", "blocked-key", "ada", "global").await,
        Err(Error::Denied)
    );

    // Redirect on /api/health is rejected as Unavailable.
    let redirect = Service::default()
        .on("GET /api/health", |_, _| {
            Response::new(302).with("location", "https://other.example")
        })
        .spawn()
        .await;
    assert_eq!(
        verify(&redirect, "1.0", "person-key", "ada", "global").await,
        Err(Error::Unavailable)
    );

    // Ambiguous multiple global teams and whitespace-padded userId/teamId/key are rejected.
    let multi_global = ok_health("1.0")
        .says(
            "GET /api/health/auth",
            200,
            json!({"status": "ok", "userId": "ada"}),
        )
        .says(
            "POST /api/actions/open_user",
            200,
            user(
                "ada",
                json!([{"id": "global-a", "isGlobal": true}, {"id": "global-b", "isGlobal": true}]),
            ),
        )
        .spawn()
        .await;
    assert_eq!(
        verify(&multi_global, "1.0", "person-key", "ada", "global-a").await,
        Err(Error::Identity)
    );

    let padded_user = ok_health("1.0")
        .says(
            "GET /api/health/auth",
            200,
            json!({"status": "ok", "userId": " ada "}),
        )
        .says("POST /api/actions/open_user", 200, user(" ada ", global()))
        .spawn()
        .await;
    assert_eq!(
        verify(&padded_user, "1.0", "person-key", " ada ", "global").await,
        Err(Error::Identity)
    );

    // Space in key returned by POST /api/join must be rejected as Unavailable.
    let bad_join_key = Service::default()
        .says("POST /api/join", 200, json!({"key": "bad key"}))
        .says(
            "GET /api/health/auth",
            200,
            json!({"status": "ok", "userId": "ada"}),
        )
        .says("POST /api/actions/open_user", 200, user("ada", global()))
        .spawn()
        .await;
    let login = Login {
        http: Client::builder().no_proxy().build().unwrap(),
        base: bad_join_key,
        token: "signed".into(),
    };
    assert_eq!(login.join(None).await.err(), Some(Error::Unavailable));
}

#[tokio::test]
async fn sign_out_only_accepts_confirmed_revocation() {
    for (code, ok, expected) in [
        (200, true, Ok(())),
        (200, false, Err(Error::Unavailable)),
        (401, false, Ok(())),
        (403, false, Err(Error::Denied)),
        (500, false, Err(Error::Unavailable)),
        (307, false, Err(Error::Unavailable)),
    ] {
        let base = Service::default()
            .says(
                "GET /studio/api/health",
                200,
                json!({"status": "ok", "version": "1.0.0"}),
            )
            .on("POST /studio/api/auth/sign-out", move |head, _| {
                assert_eq!(header(head, "x-api-key"), "my-device");
                reply(code, &json!({"ok": ok}))
            })
            .spawn()
            .await;
        assert_eq!(
            sign_out(&format!("{base}/studio"), "1.0.0", "my-device").await,
            expected,
            "code={code} ok={ok}"
        );
    }

    // Non-canonical addresses and invalid keys must fail before contacting the server.
    let hit = Arc::new(AtomicBool::new(false));
    let hit_health = hit.clone();
    let base = Service::default()
        .on("GET /api/health", move |_, _| {
            hit_health.store(true, Ordering::SeqCst);
            reply(200, &json!({"status": "ok", "version": "2.0.0"}))
        })
        .spawn()
        .await;
    assert_eq!(
        sign_out(&format!("{base}/"), "1.0.0", "my-device").await,
        Err(Error::Address)
    );
    assert_eq!(
        sign_out(&base, "1.0.0", "bad key").await,
        Err(Error::Identity)
    );
    assert!(!hit.load(Ordering::SeqCst));
    assert_eq!(
        sign_out(&base, "1.0.0", "my-device").await,
        Err(Error::Outdated {
            app: "1.0.0".into(),
            server: "2.0.0".into()
        })
    );
}

async fn words(base: &str) -> String {
    let result = Login::start(base, |_| panic!("browser must not open")).await;
    result.err().expect("join must fail").to_string()
}

#[tokio::test]
async fn a_server_that_cannot_be_joined_is_told_in_the_old_words() {
    assert_eq!(
        words("ftp://example.org").await,
        "That is not a server address."
    );

    let gone = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", gone.local_addr().unwrap());
    drop(gone);
    assert_eq!(words(&base).await, format!("{base} did not answer."));

    let nothing = ok_health("1.0").spawn().await;
    assert_eq!(
        words(&nothing).await,
        "This server has no sign-in, so nobody can join it."
    );

    for status in [401, 502] {
        let base = ok_health("1.0")
            .on("GET /api/join", move |_, _| Response::new(status))
            .spawn()
            .await;
        assert_eq!(
            words(&base).await,
            "The server's sign-in service did not answer."
        );
    }

    let path = Service::default()
        .on("GET /team///api/join", |_, _| Response::new(502))
        .spawn()
        .await;
    assert_eq!(
        words(&format!("{path}/team//")).await,
        "The server's sign-in service did not answer."
    );

    let newer = ok_health("2.3.0")
        .says("GET /api/join", 200, json!({}))
        .spawn()
        .await;
    assert_eq!(
        verify(&newer, "1.0.0", "key", "ada", "global")
            .await
            .unwrap_err()
            .to_string(),
        "Please update HyperIdle to work with this server. (desktop: 1.0.0, server: 2.3.0)"
    );
}

/// Signs in against a service whose sign-in page answers with `callback`.
async fn signed_in(base: &str, answer: &'static str) -> Result<Login, Error> {
    sign_in(base, move |url| {
        let callback = callback(&url);
        let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1;
        let url = format!("{callback}?state={state}{answer}");
        tokio::spawn(async move {
            let http = Client::builder().no_proxy().build().unwrap();
            let _ = http.get(url).send().await;
        });
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_refused_sign_in_is_told_in_the_old_words() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fields = json!({
        "clientId": "desktop",
        "authorizationEndpoint": format!("{base}/authorize"),
        "tokenEndpoint": format!("{base}/token"),
    });
    let token = Arc::new(Mutex::new(json!({"id_token": "signed"})));
    let joined = Arc::new(Mutex::new((StatusCode::OK, json!({}))));
    let (token_reply, join_reply) = (token.clone(), joined.clone());
    ok_health("1.0")
        .says("GET /api/join", 200, fields)
        .on("POST /api/join", move |_, _| {
            let (status, body) = join_reply.lock().unwrap().clone();
            reply(status.as_u16(), &body)
        })
        .on("POST /token", move |_, _| {
            reply(200, &token_reply.lock().unwrap())
        })
        .serve(listener);

    for (callback, sentence) in [
        (
            "&error=access_denied&error_description=%20Ask%20your%20admin.%20",
            "Ask your admin.",
        ),
        (
            "&error=access_denied&error_description=User+is+not+allowed",
            "User is not allowed",
        ),
        (
            "&error=access_denied&error_description=",
            "Sign-in denied: access_denied",
        ),
        (
            "&error_description=User+is+not+allowed",
            "The sign-in did not finish.",
        ),
        ("&error=access_denied", "Sign-in denied: access_denied"),
        ("", "The sign-in did not finish."),
    ] {
        let said = signed_in(&base, callback).await.err().unwrap().to_string();
        assert_eq!(said, sentence, "{callback}");
    }

    *token.lock().unwrap() = json!({"error": "invalid_client"});
    let said = signed_in(&base, "&code=ok")
        .await
        .err()
        .unwrap()
        .to_string();
    assert_eq!(said, "The sign-in service gave no ID token.");
    *token.lock().unwrap() = json!({"id_token": "signed"});

    let login = signed_in(&base, "&code=ok").await.unwrap();
    for (status, body, sentence) in [
        (
            StatusCode::UNAUTHORIZED,
            json!({"error": "Sign in again: the sign-in did not prove your email."}),
            "Sign in again: the sign-in did not prove your email.",
        ),
        (
            StatusCode::BAD_REQUEST,
            json!({"error": "Name your company."}),
            "Name your company.",
        ),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({}),
            "That did not work.",
        ),
        (StatusCode::OK, json!({}), "That did not work."),
    ] {
        *joined.lock().unwrap() = (status, body);
        let said = login.join(None).await.err().unwrap().to_string();
        assert_eq!(said, sentence, "{status}");
    }

    let blocker = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let taken = blocker.local_addr().unwrap().port();
    let busy = Login::start_at(&base, taken, |_| panic!("browser must not open")).await;
    assert_eq!(
        busy.err().expect("join must fail").to_string(),
        "Another program is using the port HyperIdle needs to sign you in. Close it and try again."
    );
    drop(blocker);
}

#[tokio::test]
async fn callback_rejects_dns_rebinding_host_and_head_method() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let fields = json!({
        "clientId": "desktop",
        "authorizationEndpoint": format!("{base}/authorize"),
        "tokenEndpoint": format!("{base}/token"),
    });
    ok_health("1.0")
        .says("GET /api/join", 200, fields)
        .says("POST /token", 200, json!({"id_token": "signed"}))
        .serve(listener);

    let task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
    let slot = task.clone();
    let login = sign_in(&base, move |url| {
        let cb = callback(&url);
        let addr = listens_on(&cb).to_owned();
        let state = url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        *slot.lock().unwrap() = Some(tokio::spawn(async move {
            let send = async |raw: String| {
                let mut s = TcpStream::connect(&addr).await.unwrap();
                s.write_all(raw.as_bytes()).await.unwrap();
                let mut out = String::new();
                s.read_to_string(&mut out).await.unwrap();
                out
            };
            // DNS rebinding Host must be refused without consuming the callback.
            let evil = send(format!(
                "GET /callback?state={state}&code=evil HTTP/1.1\r\nHost: evil.test\r\nConnection: close\r\n\r\n"
            ))
            .await;
            assert!(evil.starts_with("HTTP/1.1 403"), "{evil}");

            // HEAD must be refused with 405 without consuming the callback.
            let head = send(format!(
                "HEAD /callback?state={state}&code=head HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
            ))
            .await;
            assert!(head.starts_with("HTTP/1.1 405"), "{head}");

            // Real GET with matching loopback Host still succeeds afterwards.
            let ok = send(format!(
                "GET /callback?state={state}&code=good HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
            ))
            .await;
            assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        }));
        Ok(())
    })
    .await;
    task.lock().unwrap().take().unwrap().await.unwrap();
    assert!(login.is_ok(), "got {:?}", login.err());
}

#[tokio::test]
async fn oversized_remote_json_response_is_refused() {
    let huge = format!(
        "{{\"status\":\"ok\",\"pad\":\"{}\"}}",
        "a".repeat(5 * 1024 * 1024)
    );
    let base = Service::default()
        .on("GET /api/health", move |_, _| {
            Response::new(200).body("application/json", huge.clone())
        })
        .says("POST /api/auth/sign-out", 200, json!({"ok": true}))
        .spawn()
        .await;
    assert_eq!(
        sign_out(&base, "1.0", "person-key").await,
        Err(Error::Unavailable)
    );
}
