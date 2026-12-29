//! Keep the configured base path across actions, reports and live subscriptions.
use std::{net::SocketAddr, sync::Arc, time::Duration};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

#[derive(Clone)]
pub struct Server(Arc<str>);
impl Server {
    pub fn parse(input: &str) -> Option<Self> {
        if input.is_empty() || input != input.trim() || input.chars().any(char::is_control) {
            return None;
        }
        let url = reqwest::Url::parse(input).ok()?;
        if url.query().is_some()
            || url.fragment().is_some()
            || url.port() == Some(0)
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        Some(Self(url.as_str().trim_end_matches('/').into()))
    }
    pub(crate) fn allowed(&self) -> bool {
        !self.0.is_empty()
    }
    pub(crate) fn api(&self, path: &str) -> String {
        format!("{}/api/{path}", self.0)
    }
    pub(crate) fn ws(&self, path: &str) -> String {
        let api = self.api(path);
        if let Some(rest) = api.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = api.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            api
        }
    }
}
/// What people are told when this runner is too old or too new for the server, if it is. A server
/// that does not answer, or names no version, is not held to one.
pub async fn outdated(addr: &Server, runner: &str) -> Option<String> {
    let health = async {
        let url = addr.api("health");
        // As long as the old app waited for a server that says nothing.
        let request = client()?.get(url).timeout(Duration::from_secs(300));
        let reply = request.send().await?;
        if !reply.status().is_success() {
            return Ok(None);
        }
        reply.bytes().await.map(Some)
    };
    let body = match health.await {
        Ok(Some(body)) => body,
        Ok(None) => return None,
        Err(e) => {
            hyperidle_domain::log::warn(
                "runner",
                "version pre-check skipped: health unreachable",
                serde_json::json!({"error": e.to_string()}),
            );
            return None;
        }
    };
    let health: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let server = health["version"].as_str()?.trim();
    (!hyperidle_domain::version_fits(runner, server)).then(|| {
        format!(
            "Please update HyperIdle to work with this server. (runner: {runner}, server: {server})"
        )
    })
}
impl From<SocketAddr> for Server {
    fn from(addr: SocketAddr) -> Self {
        Self(if addr.ip().is_loopback() && addr.port() != 0 {
            format!("http://{addr}").into()
        } else {
            "".into()
        })
    }
}
pub(crate) fn client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .tls_backend_native()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

pub(crate) fn http(timeout: Duration) -> ureq::Agent {
    with_roots(timeout, RootCerts::PlatformVerifier)
}
fn with_roots(timeout: Duration, roots: RootCerts) -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(roots)
                .build(),
        )
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .timeout_global(Some(timeout))
        .build()
        .new_agent()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[test]
    fn tls_and_workspace_path() {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let tls = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.cert.der().clone()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der())
                    .into(),
            )
            .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server::parse(&format!(
            "https://localhost:{}/company/",
            listener.local_addr().unwrap().port()
        ))
        .unwrap();
        let task = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let accept = |tcp| {
                rustls::StreamOwned::new(rustls::ServerConnection::new(tls.clone()).unwrap(), tcp)
            };
            assert!(std::io::Read::read(&mut accept(tcp), &mut [0]).is_err());
            let (tcp, _) = listener.accept().unwrap();
            let mut incoming = BufReader::new(accept(tcp));
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert!(incoming.read_line(&mut head).unwrap() > 0)
            }
            assert!(head.starts_with("POST /company/api/actions/open_user HTTP/1.1"));
            assert!(head.to_ascii_lowercase().contains("x-api-key: test-person"));
            // The body too: closed with any of it unread, the connection is reset and the answer lost.
            let length = head.to_ascii_lowercase();
            let length = length.split("content-length: ").nth(1).unwrap();
            let length = length.lines().next().unwrap().parse().unwrap();
            std::io::Read::read_exact(&mut incoming, &mut vec![0; length]).unwrap();
            let response = r#"{"ok":true,"data":{"id":"ada"}}"#;
            write!(
                incoming.get_mut(),
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{response}",
                response.len()
            )
            .unwrap();
            incoming.get_mut().flush().unwrap();
        });
        let ask = |agent: &ureq::Agent| {
            crate::ownership::post(
                agent,
                &server,
                "test-person",
                "actions/open_user",
                json!({}),
            )
        };
        assert!(ask(&http(Duration::from_secs(3))).is_err());
        let roots = RootCerts::new_with_certs(&[ureq::tls::Certificate::from_pem(
            cert.cert.pem().as_bytes(),
        )
        .unwrap()]);
        assert_eq!(
            ask(&with_roots(Duration::from_secs(3), roots)).unwrap(),
            json!({"id":"ada"})
        );
        task.join().unwrap();
    }

    #[tokio::test]
    async fn only_another_major_version_is_outdated() {
        for (reply, told) in [
            (r#"200 OK|{"status":"ok","version":"2.0.0"}"#, true),
            (r#"200 OK|{"status":"ok","version":" 2.0.0 "}"#, true),
            (r#"200 OK|{"status":"ok","version":"1.9.3"}"#, false),
            (r#"200 OK|{"status":"ok","version":"1.0.0-rc.7"}"#, false),
            (r#"200 OK|{"status":"ok","version":"dev"}"#, false),
            (r#"200 OK|{"status":"ok","version":"1"}"#, false),
            (r#"200 OK|{"status":"ok","version":"."}"#, false),
            (r#"200 OK|{"status":"ok","version":""}"#, false),
            (r#"200 OK|{"status":"ok","version":null}"#, false),
            (r#"200 OK|{"status":"ok","version":2}"#, false),
            (r#"200 OK|{"status":"ok"}"#, false),
            ("200 OK|not json", false),
            (r#"302 Found|{"version":"2.0.0"}"#, false),
            (r#"307 Temporary Redirect|{"version":"2.0.0"}"#, false),
            (r#"404 Not Found|{"version":"2.0.0"}"#, false),
            (r#"503 Service Unavailable|{"version":"2.0.0"}"#, false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/team/", listener.local_addr().unwrap());
            let (status, body) = reply.split_once('|').unwrap();
            let answer = format!(
                "HTTP/1.1 {status}\r\nLocation: http://127.0.0.1:1/never\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let task = std::thread::spawn(move || {
                let mut incoming = BufReader::new(listener.accept().unwrap().0);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert!(incoming.read_line(&mut head).unwrap() > 0)
                }
                assert!(head.starts_with("GET /team/api/health HTTP/1.1"), "{head}");
                incoming.get_mut().write_all(answer.as_bytes()).unwrap();
            });
            let words = "Please update HyperIdle to work with this server. \
                (runner: 1.0.0, server: 2.0.0)";
            assert_eq!(
                outdated(&Server::parse(&url).unwrap(), "1.0.0").await,
                told.then(|| words.to_owned()),
                "{reply}"
            );
            task.join().unwrap();
        }
        // Nobody answers.
        let gone = Server::parse("http://127.0.0.1:1").unwrap();
        assert_eq!(outdated(&gone, "1.0.0").await, None);
    }

    #[test]
    fn parse_keeps_the_path_and_rejects_control_chars_and_unsafe_urls() {
        assert_eq!(
            Server::parse("https://workspace.example/team/")
                .unwrap()
                .api("actions/open_user"),
            "https://workspace.example/team/api/actions/open_user"
        );
        assert_eq!(
            Server::parse("http://127.0.0.1:3001/team/")
                .unwrap()
                .api("runner/claim"),
            "http://127.0.0.1:3001/team/api/runner/claim"
        );
        assert_eq!(
            Server::parse("http://127.0.0.2:3001/team")
                .unwrap()
                .api("actions/edit_session"),
            "http://127.0.0.2:3001/team/api/actions/edit_session"
        );
        assert_eq!(
            Server::parse("http://[::1]:3001/team/")
                .unwrap()
                .api("health/auth"),
            "http://[::1]:3001/team/api/health/auth"
        );
        assert_eq!(
            Server::parse("https://workspace.example/team/")
                .unwrap()
                .ws("ws"),
            "wss://workspace.example/team/api/ws"
        );
        assert_eq!(
            Server::parse("http://127.0.0.1:3001/team/")
                .unwrap()
                .ws("ws"),
            "ws://127.0.0.1:3001/team/api/ws"
        );
        assert_eq!(
            Server::parse("http://studio.local:3001").unwrap().ws("ws"),
            "ws://studio.local:3001/api/ws"
        );
        for bad in [
            "",
            " ",
            " https://workspace.example",
            "https://workspace.example ",
            "https://work\nspace.example",
            "https://work\tspace.example",
            "https://workspace.example/team\r",
            "http://127.0.0.1:0",
            "https://workspace.example:0",
            "https://me@workspace.example",
            "https://:key@workspace.example",
            "https://me:key@workspace.example",
            "https://workspace.example?query",
            "https://workspace.example?",
            "https://workspace.example#fragment",
            "https://workspace.example#",
            "ws://127.0.0.1:3001",
            "wss://workspace.example",
        ] {
            assert!(
                Server::parse(bad).is_none(),
                "expected rejection for {bad:?}"
            );
        }
    }

    #[test]
    fn ownership_post_rejects_unallowed_server_and_redirects() {
        let agent = http(Duration::from_secs(2));
        let remote: Server = SocketAddr::from(([192, 0, 2, 1], 3001)).into();
        assert!(matches!(
            crate::ownership::post(&agent, &remote, "secret", "runner/claim", json!({})),
            Err(crate::ownership::Error::Unavailable)
        ));

        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_addr = target.local_addr().unwrap();

        let redirector = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server::parse(&format!(
            "http://127.0.0.1:{}/company/",
            redirector.local_addr().unwrap().port()
        ))
        .unwrap();
        let handle = std::thread::spawn(move || {
            let (tcp, _) = redirector.accept().unwrap();
            let mut incoming = BufReader::new(tcp);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert!(incoming.read_line(&mut head).unwrap() > 0);
            }
            assert!(head.starts_with("POST /company/api/runner/claim HTTP/1.1"));
            write!(
                incoming.get_mut(),
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target_addr}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            incoming.get_mut().flush().unwrap();
        });
        assert!(matches!(
            crate::ownership::post(
                &agent,
                &server,
                "secret",
                "runner/claim",
                json!({"id":"bot"})
            ),
            Err(crate::ownership::Error::Unavailable)
        ));
        handle.join().unwrap();
        assert!(matches!(
            target.accept(),
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock
        ));
    }
}
