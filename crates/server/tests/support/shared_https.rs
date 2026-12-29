use super::*;
use hyperidle_storage::cluster::{Cluster, Mode};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Stdio},
    time::Duration,
};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{Connector, connect_async_tls_with_config};

struct Service(Child);
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn proxy(root: &Path, backend: u16) -> (Service, u16, Vec<u8>) {
    let pair =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
    fs::write(root.join("server.pem"), pair.cert.pem()).unwrap();
    fs::write(root.join("key.pem"), pair.signing_key.serialize_pem()).unwrap();
    let mut cfg = format!(
        r#"ServerRoot "{}"
DefaultRuntimeDir .
Timeout 2
ServerName localhost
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
    // Apache requires a literal Listen port. Retry bind conflicts until it writes its PID.
    let log = root.join("startup.log");
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let public = 20000 + (getrandom::u32().unwrap() % 20000) as u16;
            let mut apache = Service(
                Command::new("/usr/sbin/httpd")
                    .env_clear()
                    .arg("-X")
                    .arg("-f")
                    .arg(&file)
                    .arg("-C")
                    .arg(format!("Listen 127.0.0.1:{public}"))
                    .stderr(fs::File::create(&log).unwrap())
                    .spawn()
                    .unwrap(),
            );
            loop {
                if apache.0.try_wait().unwrap().is_some() {
                    let error = fs::read_to_string(&log).unwrap();
                    assert!(error.contains("AH00072"), "Apache failed: {error}");
                    break;
                }
                if root.join("httpd.pid").exists() {
                    return (apache, public, pair.cert.der().to_vec());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    })
    .await
    .expect("Apache startup")
}

#[test]
#[ignore = "requires macOS Apache and HI_POSTGRES_BIN"]
fn shared_https_restart() {
    let tmp = tempfile::tempdir().unwrap();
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
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        // Keep Apache and its upstream address alive across the server restart.
        let upstream = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
        let (mut proxy, public, der) =
            proxy(tmp.path(), upstream.local_addr().unwrap().port()).await;
        let idp = Idp::start().await;
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .add_root_certificate(reqwest::Certificate::from_der(&der).unwrap())
            .build()
            .unwrap();
        let api = format!("https://127.0.0.1:{public}/api");
        let mut key = None;
        let mut team = Value::Null;
        let mut previous = Value::Null;
        for _ in 0..2 {
            let mut server = Service(
                command()
                    .env("PORT", "0")
                    .stdout(Stdio::piped())
                    .env("HYPERIDLE_API_KEY", "demo-only")
                    .env("HYPERIDLE_SIGN_IN_ISSUER", &idp.issuer)
                    .env("HYPERIDLE_SIGN_IN_CLIENT_ID", "desktop")
                    .args(["--shared-schema", "studio", "--loopback"])
                    .spawn()
                    .unwrap(),
            );
            let stdout = server.0.stdout.take().unwrap();
            let addr: SocketAddr = tokio::time::timeout(
                Duration::from_secs(10),
                tokio::task::spawn_blocking(move || {
                    BufReader::new(stdout)
                        .lines()
                        .next()
                        .expect("server address")
                        .unwrap()
                        .parse()
                        .unwrap()
                }),
            )
            .await
            .expect("server startup")
            .unwrap();
            let listener = upstream.clone();
            let forward = tokio::spawn(async move {
                loop {
                    let (mut incoming, _) = listener.accept().await.unwrap();
                    tokio::spawn(async move {
                        let mut backend = TcpStream::connect(addr).await.unwrap();
                        let _ = tokio::io::copy_bidirectional(&mut incoming, &mut backend).await;
                    });
                }
            });
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    assert!(
                        proxy.0.try_wait().unwrap().is_none(),
                        "Apache failed to start"
                    );
                    assert!(server.0.try_wait().unwrap().is_none());
                    if let Ok(r) = client.get(format!("{api}/health")).send().await
                        && r.status().is_success()
                    {
                        let health = r.json::<Value>().await.unwrap();
                        assert_eq!(health["status"], "ok");
                        assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await
            .expect("HTTPS health check");
            client
                .get(format!("{api}/join"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            if key.is_none() {
                let joined = client
                    .post(format!("{api}/join"))
                    .bearer_auth(idp.sign(json!({})))
                    .json(&json!({"company":"Studio"}))
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json::<Value>()
                    .await
                    .unwrap();
                key = Some(joined["key"].as_str().unwrap().to_owned());
                let me = client
                    .post(format!("{api}/actions/open_user"))
                    .header("X-API-Key", key.as_ref().unwrap())
                    .json(&json!({}))
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json::<Value>()
                    .await
                    .unwrap();
                team = me["data"]["user"]["teams"][0]["id"].clone();
                assert!(team.is_string());
            }
            client
                .get(format!("{api}/health/auth"))
                .header("X-API-Key", key.as_ref().unwrap())
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            if !previous.is_null() {
                let opened = client
                    .post(format!("{api}/actions/open_task"))
                    .header("X-API-Key", key.as_ref().unwrap())
                    .json(&json!({"id":previous}))
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json::<Value>()
                    .await
                    .unwrap();
                assert_eq!(opened["data"]["task"]["id"], previous);
                assert_eq!(opened["data"]["task"]["title"], "Check shared delivery");
            }
            let ticket = client
                .post(format!("{api}/auth/ws-token"))
                .header("X-API-Key", key.as_ref().unwrap())
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            let tls = native_tls::TlsConnector::builder()
                .add_root_certificate(native_tls::Certificate::from_der(&der).unwrap())
                .build()
                .unwrap();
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
            let saved = client
                .post(format!("{api}/actions/edit_task"))
                .header("X-API-Key", key.as_ref().unwrap())
                .json(&json!({"teamId":team,"title":"Check shared delivery"}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            assert_eq!(saved["ok"], true);
            previous = saved["data"]["task"]["id"].clone();
            assert!(previous.is_string());
            let event = sockets::next_ws(&mut ws).await;
            assert_eq!(event["type"], "update");
            assert_eq!(event["topic"], "tasks");
            forward.abort();
            let _ = forward.await;
        }
    });
    pg.stop().unwrap();
}
