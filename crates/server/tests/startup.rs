//! A real server process, started with what a person setting one up would give it.
#[allow(dead_code)]
mod support;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};
use support::{action, raw_path};

struct Server {
    child: Child,
    addr: SocketAddr,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    /// Where to reach it: a server listening everywhere is reached on loopback.
    fn local(&self) -> SocketAddr {
        // Listening on every interface, the port can also be held for 127.0.0.1 alone, by another
        // test, and that one gets what is sent there. Nothing here holds one for ::1.
        if self.addr.is_ipv6() && self.addr.ip().is_unspecified() {
            return SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, self.addr.port()));
        }
        SocketAddr::from(([127, 0, 0, 1], self.addr.port()))
    }
}

fn command(database: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hyperidle-server"));
    cmd.env_clear()
        .env("PORT", "0")
        .env("DATABASE_URL", database)
        .env("HYPERIDLE_API_KEY", "key");
    cmd
}

fn start(cmd: &mut Command) -> Server {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let Ok(addr) = line.trim().parse::<SocketAddr>() else {
        let out = child.wait_with_output().unwrap();
        panic!("no address: {}", String::from_utf8_lossy(&out.stderr));
    };
    Server { child, addr }
}

fn refused(cmd: &mut Command) -> String {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("it started instead of refusing");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut stderr = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert!(!status.success(), "it started");
    stderr
}

async fn get(addr: SocketAddr, path: &str) -> (u16, Value) {
    raw_path(addr, "GET", path, &[], "").await
}

#[test]
fn settings_that_must_be_given() {
    let mut cmd = command("");
    cmd.env_remove("HYPERIDLE_API_KEY");
    assert!(
        refused(&mut cmd).contains("HYPERIDLE_API_KEY is required. Set it in your environment.")
    );
    assert!(refused(&mut command("")).contains("Missing DATABASE_URL"));
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn starts_like_the_old_server() {
    support::migrated(exercise);
}

async fn exercise(url: &str, schema: &str) {
    let database = format!("{url} dbname={schema}");

    // Started by itself it listens on every interface; half a sign-in setup is none.
    for (issuer, client) in [(Some("https://id.example.com"), None), (Some(""), Some(""))] {
        let mut cmd = command(&database);
        if let Some(issuer) = issuer {
            cmd.env("HYPERIDLE_SIGN_IN_ISSUER", issuer);
        }
        if let Some(client) = client {
            cmd.env("HYPERIDLE_SIGN_IN_CLIENT_ID", client);
        }
        let server = start(&mut cmd);
        assert!(server.addr.ip().is_unspecified(), "{}", server.addr);
        // Nobody can join: the route is not there, so it asks for a key like any other.
        assert_eq!(get(server.local(), "/api/join").await.0, 401);
        let (_, health) = get(server.local(), "/api/health").await;
        assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));
        let (status, root) = get(server.local(), "/health").await;
        assert_eq!((status, &root["status"]), (200, &json!("ok")));
        if server.addr.is_ipv6() {
            assert!(TcpStream::connect(("127.0.0.1", server.addr.port())).is_ok());
        }
    }
    // Asked to stay on this computer, it does.
    let server = start(command(&database).arg("--loopback"));
    assert_eq!(server.addr.ip().to_string(), "127.0.0.1");
    drop(server);

    // Upgrade tickets live as long and as many as configured (including whitespace-padded numbers).
    for (name, value) in [
        ("HYPERIDLE_WS_TOKEN_TTL_MS", " 1 "),
        ("HYPERIDLE_WS_TOKEN_MAX", " 1 "),
    ] {
        let server = start(command(&database).env(name, value));
        let ticket = async || {
            let headers = [("X-API-Key", "key")];
            let (status, body) =
                raw_path(server.local(), "POST", "/api/auth/ws-token", &headers, "").await;
            let token = body["token"].as_str();
            let token = token.unwrap_or_else(|| panic!("no ticket, {name}: {status} {body}"));
            format!("/api/ws?token={token}")
        };
        let first = ticket().await;
        let second = ticket().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(get(server.local(), &first).await.0, 401, "{name}");
        // A live ticket gets as far as needing the upgrade itself.
        let want = if name.ends_with("MAX") { 400 } else { 401 };
        assert_eq!(get(server.local(), &second).await.0, want, "{name}");
    }

    // Without plugin folders named, the checkout's plugins ship with the server
    // and installs are kept where it was started.
    let cwd = hyperidle_domain::temp::TempDir::new().unwrap();
    let mut server = start(command(&database).current_dir(cwd.path()));
    let addr = server.local();
    let (status, _) = action(addr, "start", None, json!({})).await;
    assert_eq!(status, 401);
    let headers = [("X-API-Key", "key")];
    let body = json!({"name":"Ada","company":"Acme"}).to_string();
    let (status, started) = raw_path(addr, "POST", "/api/start", &headers, &body).await;
    assert_eq!(status, 200, "{started}");
    let (_, me) = action(addr, "open_user", Some("key"), json!({})).await;
    let team = me["data"]["user"]["teams"][0]["id"].clone();
    let source = json!({"source":{"kind":"bundled","name":"document-management",
        "scope":{"kind":"team","teamId":team}}});
    let (status, installed) = action(addr, "edit_plugin", Some("key"), source).await;
    assert_eq!(status, 200, "{installed}");
    let kept = cwd.path().join("installed-plugins");
    assert!(kept.read_dir().unwrap().next().is_some(), "{kept:?}");

    // SIGTERM drains an in-flight request, closes open sockets, and ends cleanly.
    let (_, ticket) = raw_path(addr, "POST", "/api/auth/ws-token", &headers, "").await;
    let (mut socket, _) = tokio_tungstenite::connect_async(format!(
        "ws://{addr}/api/ws?token={}",
        ticket["token"].as_str().unwrap()
    ))
    .await
    .unwrap();
    use futures_util::StreamExt;
    assert!(socket.next().await.unwrap().is_ok());

    let (mut locker, locker_conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(locker_conn);
    let lock_tx = locker.transaction().await.unwrap();
    lock_tx
        .batch_execute("LOCK TABLE users IN EXCLUSIVE MODE")
        .await
        .unwrap();
    let inflight = tokio::spawn(async move {
        action(
            addr,
            "edit_user",
            Some("key"),
            json!({"kind":"human","name":"Ben","teams":["Acme"]}),
        )
        .await
    });
    // Told to stop only once the request is inside, held up by the lock.
    tokio::time::timeout(Duration::from_secs(10), async {
        let waiting =
            "SELECT count(*) FROM pg_locks WHERE NOT granted AND relation='users'::regclass";
        while lock_tx
            .query_one(waiting, &[])
            .await
            .unwrap()
            .get::<_, i64>(0)
            == 0
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the request never reached the lock");
    signal(&server.child, "-TERM");
    tokio::time::sleep(Duration::from_millis(100)).await;
    lock_tx.commit().await.unwrap();
    let (status, reply) = inflight.await.unwrap();
    assert_eq!(
        status, 200,
        "in-flight request failed during SIGTERM: {reply}"
    );
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(frame)) = socket.next().await {
            if frame.is_close() {
                break;
            }
        }
    });
    closed.await.expect("socket left open");
    assert!(server.child.wait().unwrap().success());
}

fn signal(child: &Child, which: &str) {
    let status = Command::new("/bin/kill")
        .args([which, &child.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success());
}

/// A TLS front for the test database, as a PostgreSQL that only takes TLS.
fn tls_front(identity: native_tls::Identity, database: (String, u16)) -> u16 {
    let acceptor = Arc::new(native_tls::TlsAcceptor::new(identity).unwrap());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for incoming in listener.incoming().flatten() {
            let (acceptor, database) = (acceptor.clone(), database.clone());
            std::thread::spawn(move || {
                let mut client = incoming;
                // The eight bytes a PostgreSQL client opens TLS with.
                let mut hello = [0; 8];
                if client.read_exact(&mut hello).is_err() || hello != [0, 0, 0, 8, 4, 210, 22, 47] {
                    return;
                }
                if client.write_all(b"S").is_err() {
                    return;
                }
                let Ok(mut tls) = acceptor.accept(client) else {
                    return;
                };
                let Ok(mut server) = TcpStream::connect(&database) else {
                    return;
                };
                let _ = tls
                    .get_ref()
                    .set_read_timeout(Some(Duration::from_millis(5)));
                let _ = server.set_read_timeout(Some(Duration::from_millis(5)));
                let mut buf = [0u8; 8192];
                loop {
                    match tls.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if server.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                        Err(e)
                            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                        Err(_) => break,
                    }
                    match server.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if tls.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                        Err(e)
                            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                        Err(_) => break,
                    }
                }
            });
        }
    });
    port
}

fn authority() -> (rcgen::Issuer<'static, rcgen::KeyPair>, String) {
    let mut params = dated(rcgen::CertificateParams::default(), -1, 30);
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "HyperIdle test authority");
    let key = rcgen::KeyPair::generate().unwrap();
    let pem = params.self_signed(&key).unwrap().pem();
    (rcgen::Issuer::new(params, key), pem)
}

/// macOS refuses server certificates that live too long.
fn dated(
    mut params: rcgen::CertificateParams,
    start_days: i64,
    end_days: i64,
) -> rcgen::CertificateParams {
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now + time::Duration::days(start_days);
    params.not_after = now + time::Duration::days(end_days);
    params
}

fn rsa_identity(
    issuer: &rcgen::Issuer<'static, rcgen::KeyPair>,
    san: &str,
    start_days: i64,
    end_days: i64,
) -> native_tls::Identity {
    let mut leaf = dated(
        rcgen::CertificateParams::new(vec![san.into()]).unwrap(),
        start_days,
        end_days,
    );
    leaf.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    // macOS only takes an RSA key from a file.
    let rsa = Command::new("openssl")
        .args([
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
        ])
        .output()
        .unwrap();
    let key = rcgen::KeyPair::from_pem(&String::from_utf8(rsa.stdout).unwrap()).unwrap();
    let certificate = leaf.signed_by(&key, issuer).unwrap().pem();
    native_tls::Identity::from_pkcs8(certificate.as_bytes(), key.serialize_pem().as_bytes())
        .unwrap()
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn postgres_over_tls() {
    support::migrated(tls);
}

async fn tls(url: &str, schema: &str) {
    let (issuer, ca) = authority();
    let identity = rsa_identity(&issuer, "localhost", -1, 30);
    let expired = rsa_identity(&issuer, "localhost", -30, -1);

    let mut direct = url.parse::<tokio_postgres::Config>().unwrap();
    direct.dbname(schema);
    let (admin, connection) = direct.connect(tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    admin.batch_execute("CREATE SCHEMA studio").await.unwrap();
    let tokio_postgres::config::Host::Tcp(host) = &direct.get_hosts()[0] else {
        panic!("the test database is reached over TCP");
    };
    let plain_port = direct.get_ports()[0];
    let tls_port = tls_front(identity, (host.clone(), plain_port));
    let expired_port = tls_front(expired, (host.clone(), plain_port));
    let user = direct.get_user().unwrap().to_owned();
    let schema = schema.to_owned();
    let secret_pw = "super_secret_tls_test_pw";
    let password = direct.get_password().map_or_else(
        || format!(":{secret_pw}"),
        |p| format!(":{}", String::from_utf8_lossy(p)),
    );
    let mk_url = move |host: &str, port: u16, query: &str| {
        format!("postgres://{user}{password}@{host}:{port}/{schema}{query}")
    };

    let dir = hyperidle_domain::temp::TempDir::new().unwrap();
    // A path as it is written in a URL.
    let file = |name: &str, pem: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, pem).unwrap();
        path.to_str().unwrap().replace(' ', "%20")
    };
    let ca = file("root ca.pem", &ca);
    let other = file("other.pem", &authority().1);

    // Blocking processes leave the front free to answer.
    let tried = tokio::task::spawn_blocking(move || {
        // The migration command goes over the same connection.
        let full = mk_url(
            "localhost",
            tls_port,
            &format!("?sslmode=verify-full&sslrootcert={ca}"),
        );
        let migrations = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle");
        let out = command(&full)
            .args(["--migrate-shared", "studio"])
            .arg(migrations)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );

        let shared = |database: String| {
            let mut cmd = command(&database);
            cmd.args(["--shared-schema", "studio", "--loopback"])
                .env("HYPERIDLE_SIGN_IN_ISSUER", "https://id.example.com")
                .env("HYPERIDLE_SIGN_IN_CLIENT_ID", "desktop");
            cmd
        };
        for (host, port, query) in [
            // No certificate is checked for these.
            ("127.0.0.1", tls_port, "?sslmode=require".to_owned()),
            ("127.0.0.1", tls_port, "?sslmode=prefer".to_owned()),
            ("127.0.0.1", tls_port, "?sslmode=allow".to_owned()),
            (
                "127.0.0.1",
                tls_port,
                format!("?sslmode=require&sslrootcert={other}"),
            ),
            // Expired cert is accepted by require (matches old { rejectUnauthorized: false }).
            ("localhost", expired_port, "?sslmode=require".to_owned()),
            // The authority is checked, the name is not.
            (
                "127.0.0.1",
                tls_port,
                format!("?sslmode=verify-ca&sslrootcert={ca}"),
            ),
            (
                "localhost",
                tls_port,
                format!("?sslmode=verify-full&sslrootcert={ca}"),
            ),
            // Server without TLS works when TLS is off.
            ("127.0.0.1", plain_port, String::new()),
            ("127.0.0.1", plain_port, "?sslmode=disable".to_owned()),
        ] {
            start(&mut shared(mk_url(host, port, &query)));
        }
        for (host, port, query) in [
            // No TLS is used unless asked for, and tls_port takes nothing else.
            ("127.0.0.1", tls_port, String::new()),
            ("127.0.0.1", tls_port, "?sslmode=disable".to_owned()),
            // The certificate is for `localhost`.
            (
                "127.0.0.1",
                tls_port,
                format!("?sslmode=verify-full&sslrootcert={ca}"),
            ),
            (
                "localhost",
                tls_port,
                format!("?sslmode=verify-ca&sslrootcert={other}"),
            ),
            (
                "localhost",
                tls_port,
                format!("?sslmode=verify-full&sslrootcert={other}"),
            ),
            // Expired cert is refused when verifying.
            (
                "localhost",
                expired_port,
                format!("?sslmode=verify-ca&sslrootcert={ca}"),
            ),
            (
                "localhost",
                expired_port,
                format!("?sslmode=verify-full&sslrootcert={ca}"),
            ),
            // Without the authority's file only the computer's own are trusted.
            ("localhost", tls_port, "?sslmode=verify-full".to_owned()),
            (
                "localhost",
                tls_port,
                "?sslmode=verify-ca&sslrootcert=/nonexistent".to_owned(),
            ),
            // Server without TLS refuses every TLS sslmode (matches old pg-ssl.ts).
            ("127.0.0.1", plain_port, "?sslmode=require".to_owned()),
            ("127.0.0.1", plain_port, "?sslmode=prefer".to_owned()),
            ("127.0.0.1", plain_port, "?sslmode=allow".to_owned()),
            (
                "127.0.0.1",
                plain_port,
                format!("?sslmode=verify-ca&sslrootcert={ca}"),
            ),
            (
                "127.0.0.1",
                plain_port,
                format!("?sslmode=verify-full&sslrootcert={ca}"),
            ),
        ] {
            let said = refused(&mut shared(mk_url(host, port, &query)));
            assert!(said.contains("Workspace unavailable"), "{query}: {said}");
            assert!(!said.contains(secret_pw), "password leaked in: {said}");
            assert!(!said.contains("postgres://"), "URL leaked in: {said}");
        }
    });
    tried.await.unwrap();
}

/// A hosted server's database is migrated in the schema its role works in, as the old runner did.
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn migrates_the_schema_the_role_works_in() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let name = format!("server_own_{}", std::process::id());
    let own = format!("{url} dbname={name}");
    let mut admin = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    admin
        .batch_execute(&format!("CREATE DATABASE {name}"))
        .unwrap();
    let mut db = postgres::Client::connect(&own, postgres::NoTls).unwrap();
    db.batch_execute(&format!(
        "CREATE SCHEMA studio; ALTER DATABASE {name} SET search_path = studio"
    ))
    .unwrap();
    let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle");
    let migrate = |folder: &Path| {
        command(&own)
            .arg("--migrate-shared")
            .arg(folder)
            .output()
            .unwrap()
    };

    // A failure says which migration and why, but not the row PostgreSQL adds to it.
    let broken = hyperidle_domain::temp::TempDir::new().unwrap();
    std::fs::create_dir(broken.path().join("meta")).unwrap();
    std::fs::write(
        broken.path().join("meta/_journal.json"),
        r#"{"dialect":"postgresql","entries":[{"when":1,"tag":"0000_easy_ted_forrester"}]}"#,
    )
    .unwrap();
    std::fs::write(
        broken.path().join("0000_easy_ted_forrester.sql"),
        "CREATE TABLE users(id text PRIMARY KEY);
         INSERT INTO users VALUES ('private'); INSERT INTO users VALUES ('private');",
    )
    .unwrap();
    let out = migrate(broken.path());
    assert!(!out.status.success());
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(
        said.contains("migration 0000_easy_ted_forrester failed: db error: 23505 duplicate key"),
        "{said}"
    );
    assert!(!said.contains("private"), "{said}");

    // Two pods starting at once: one migrates, the other finds nothing left to do.
    let both = std::thread::scope(|s| {
        [(); 2]
            .map(|()| s.spawn(|| migrate(&shipped)))
            .map(|run| run.join().unwrap())
    });
    for out in &both {
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{said}");
    }
    assert_eq!(both.iter().filter(|out| out.stdout == b"0\n").count(), 1);

    let server = start(command(&own).arg("--loopback"));
    let served = db
        .query_one(
            "SELECT count(*) FROM studio.users WHERE id='system:propagation'",
            &[],
        )
        .unwrap();
    assert_eq!(served.get::<_, i64>(0), 1);
    drop((server, db));
    admin
        .batch_execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .unwrap();
}
