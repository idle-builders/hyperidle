//! Keep the configured base path across actions, reports and live subscriptions.
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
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
        match url.scheme() {
            "https" => {}
            "http"
                if url.host_str().is_some_and(|host| {
                    host.strip_prefix('[')
                        .and_then(|s| s.strip_suffix(']'))
                        .unwrap_or(host)
                        .parse::<IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
                }) => {}
            _ => return None,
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
impl From<SocketAddr> for Server {
    fn from(addr: SocketAddr) -> Self {
        Self(if addr.ip().is_loopback() && addr.port() != 0 {
            format!("http://{addr}").into()
        } else {
            "".into()
        })
    }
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

    #[test]
    fn parse_enforces_loopback_and_rejects_control_chars_and_unsafe_urls() {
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
        for bad in [
            "",
            " ",
            " https://workspace.example",
            "https://workspace.example ",
            "https://work\nspace.example",
            "https://work\tspace.example",
            "https://workspace.example/team\r",
            "http://example.org:3001",
            "http://localhost:3001",
            "http://0.0.0.0:3001",
            "http://[::]:3001",
            "http://[::ffff:127.0.0.1]:3001",
            "http://[2001:db8::1]:8080",
            "http://192.0.2.1:3001",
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
