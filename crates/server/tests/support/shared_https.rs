use super::*;
use hyperidle_http::Config;
use hyperidle_storage::cluster::{Cluster, Mode};
use std::{fs, net::TcpListener, path::Path, process::Child, time::Duration};
use tokio_tungstenite::{Connector, connect_async_tls_with_config};

struct Service(Child);
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Pick distinct ports below the automatic range (macOS from 49152, Linux from 32768).
fn ports() -> (u16, u16) {
    let mut seed = [0; 4];
    hyperidle_domain::random::fill(&mut seed).unwrap();
    let start = (u32::from_ne_bytes(seed) % 12000) as u16;
    let mut free = (0..12000)
        .map(|offset| 20000 + (start + offset) % 12000)
        .filter(|port| TcpListener::bind(("127.0.0.1", *port)).is_ok());
    (free.next().unwrap(), free.next().unwrap())
}

fn proxy(root: &Path, public: u16, backend: u16) -> Service {
    let certificate = include_str!("../certificates/loopback.pem");
    fs::write(root.join("server.pem"), certificate).unwrap();
    fs::write(
        root.join("key.pem"),
        include_str!("../certificates/key.pem"),
    )
    .unwrap();
    let mut cfg = format!(
        r#"ServerRoot "{}"
DefaultRuntimeDir .
Timeout 2
ServerName localhost
Listen 127.0.0.1:{public}
PidFile httpd.pid
ErrorLog /dev/stderr
Define HYPERIDLE_PORT {backend}
"#,
        root.display()
    );
    for name in [
        "mpm_worker",
        "unixd",
        "authz_core",
        "ssl",
        "proxy",
        "proxy_http",
        "proxy_wstunnel",
    ] {
        cfg.push_str(&format!(
            "LoadModule {name}_module /usr/libexec/apache2/mod_{name}.so\n"
        ));
    }
    cfg.push_str("SSLEngine on\nSSLCertificateFile server.pem\nSSLCertificateKeyFile key.pem\n");
    cfg.push_str(include_str!("../../../../tools/shared/apache.conf"));
    let file = root.join("httpd.conf");
    fs::write(&file, cfg).unwrap();
    let child = Command::new("/usr/sbin/httpd")
        .env_clear()
        .arg("-X")
        .arg("-f")
        .arg(file)
        .spawn()
        .unwrap();
    Service(child)
}

#[test]
#[ignore = "requires macOS Apache and HI_POSTGRES_BIN"]
fn shared_https_restart() {
    let tmp = hyperidle_domain::temp::TempDir::new().unwrap();
    let bin = std::env::var_os("HI_POSTGRES_BIN").unwrap();
    let pg = Cluster::start(Path::new(&bin), tmp.path(), Mode::Local).unwrap();
    pg.workspace()
        .unwrap()
        .batch_execute("CREATE SCHEMA studio")
        .unwrap();
    let db = format!(
        "host={} user=hyperidle dbname=workspace",
        pg.socket_dir().display()
    );
    let (backend, public) = ports();
    let command = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_hyperidle-server"));
        c.env_clear().env("DATABASE_URL", &db);
        c
    };
    let migrations = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle");
    for first in [true, false] {
        let out = command()
            .args(["--migrate-shared", "studio"])
            .arg(&migrations)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let n = String::from_utf8(out.stdout)
            .unwrap()
            .trim()
            .parse::<usize>()
            .unwrap();
        assert_eq!(n > 0, first);
    }
    let ca = include_bytes!("../certificates/ca.pem");
    let mut proxy = proxy(tmp.path(), public, backend);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let idp = Idp::start().await;
        let trusted = |ca: &[u8]| {
            native_tls::TlsConnector::builder()
                .add_root_certificate(native_tls::Certificate::from_pem(ca).unwrap())
                .build()
                .unwrap()
        };
        let client = Client::new(Config {
            timeout: Some(Duration::from_secs(4)),
            tls: Some(trusted(ca)),
            ..Config::default()
        });
        let api = format!("https://127.0.0.1:{public}/api");
        let mut key = None;
        let mut team = Value::Null;
        let mut previous = Value::Null;
        for _ in 0..2 {
            let mut server = Service(
                command()
                    .env("PORT", backend.to_string())
                    .env("HYPERIDLE_API_KEY", "demo-only")
                    .env("HYPERIDLE_SIGN_IN_ISSUER", &idp.issuer)
                    .env("HYPERIDLE_SIGN_IN_CLIENT_ID", "desktop")
                    .args(["--shared-schema", "studio", "--loopback"])
                    .spawn()
                    .unwrap(),
            );
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    assert!(
                        proxy.0.try_wait().unwrap().is_none(),
                        "Apache failed to start"
                    );
                    assert!(server.0.try_wait().unwrap().is_none());
                    if let Ok(r) = client
                        .send(&ClientRequest::get(format!("{api}/health")))
                        .await
                        && r.status() == 200
                    {
                        let health: Value =
                            serde_json::from_slice(&r.bytes(4096).await.unwrap()).unwrap();
                        assert_eq!(health["status"], "ok");
                        assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .expect("HTTPS health check");
            let ask = async |request: ClientRequest| {
                let response = client.send(&request).await.unwrap();
                assert!((200..300).contains(&response.status()), "{}", request.url);
                let body = response.bytes(1 << 20).await.unwrap();
                serde_json::from_slice::<Value>(&body).unwrap()
            };
            ask(ClientRequest::get(format!("{api}/join"))).await;
            if key.is_none() {
                let joined = ask(ClientRequest::post(format!("{api}/join"))
                    .header("authorization", format!("Bearer {}", idp.sign(json!({}))))
                    .json(json!({"company":"Studio"})))
                .await;
                key = Some(joined["key"].as_str().unwrap().to_owned());
                let me = ask(ClientRequest::post(format!("{api}/actions/open_user"))
                    .header("X-API-Key", key.as_ref().unwrap())
                    .json(json!({})))
                .await;
                team = me["data"]["user"]["teams"][0]["id"].clone();
                assert!(team.is_string());
            }
            let held = key.clone().unwrap();
            ask(ClientRequest::get(format!("{api}/health/auth")).header("X-API-Key", &held)).await;
            if !previous.is_null() {
                let opened = ask(ClientRequest::post(format!("{api}/actions/open_task"))
                    .header("X-API-Key", &held)
                    .json(json!({"id":previous})))
                .await;
                assert_eq!(opened["data"]["task"]["id"], previous);
                assert_eq!(opened["data"]["task"]["title"], "Check shared delivery");
            }
            let ticket =
                ask(ClientRequest::post(format!("{api}/auth/ws-token")).header("X-API-Key", &held))
                    .await;
            let tls = trusted(ca);
            let url = format!(
                "wss://127.0.0.1:{public}/api/ws?token={}",
                ticket["token"].as_str().unwrap()
            );
            let (mut ws, _) = tokio::time::timeout(
                Duration::from_secs(5),
                connect_async_tls_with_config(url, None, false, Some(Connector::NativeTls(tls))),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(sockets::next_ws(&mut ws).await["type"], "connected");
            ws.send(Message::Text(
                json!({"type":"subscribe","topic":"tasks"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            assert_eq!(sockets::next_ws(&mut ws).await["type"], "subscribed");
            if !previous.is_null() {
                // A quiet call must outlive the general HTTP timeout.
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let saved = ask(ClientRequest::post(format!("{api}/actions/edit_task"))
                .header("X-API-Key", &held)
                .json(json!({"teamId":team,"title":"Check shared delivery"})))
            .await;
            assert_eq!(saved["ok"], true);
            previous = saved["data"]["task"]["id"].clone();
            assert!(previous.is_string());
            let event = sockets::next_ws(&mut ws).await;
            assert_eq!(event["type"], "update");
            assert_eq!(event["topic"], "tasks");
        }
    });
    pg.stop().unwrap();
}
