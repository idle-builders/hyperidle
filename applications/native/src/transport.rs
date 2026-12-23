use rune_http::{Client, ClientConfig, IoStream, ProxyConfig, TlsConnector};
use std::{
    io::{self, Read, Write},
    sync::Arc,
    time::Duration,
};

pub fn client() -> Client {
    let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
    match native_tls::TlsConnector::new() {
        Ok(tls) => client.with_tls(Arc::new(SystemTls(tls))),
        Err(_) => client,
    }
}
struct SystemTls(native_tls::TlsConnector);
struct Stream(native_tls::TlsStream<Box<dyn IoStream>>);
impl TlsConnector for SystemTls {
    fn connect(
        &self,
        host: &str,
        stream: Box<dyn IoStream>,
    ) -> rune_http::Result<Box<dyn IoStream>> {
        let stream = self
            .0
            .connect(host, stream)
            .map_err(|_| rune_http::Error::Tls("Workspace TLS handshake failed".into()))?;
        Ok(Box::new(Stream(stream)))
    }
}
impl Read for Stream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0.read(b)
    }
}
impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl IoStream for Stream {
    fn set_read_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        self.0.get_mut().set_read_timeout(t)
    }
    fn set_write_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        self.0.get_mut().set_write_timeout(t)
    }
}

#[cfg(test)]
pub(crate) fn tls_server() -> (Vec<u8>, Arc<rustls::ServerConfig>) {
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let der = cert.cert.der().to_vec();
    let tls = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
        )
        .unwrap(),
    );
    (der, tls)
}

#[cfg(test)]
pub(crate) fn client_with_root(der: &[u8]) -> Client {
    let tls = native_tls::TlsConnector::builder()
        .add_root_certificate(native_tls::Certificate::from_der(der).unwrap())
        .build()
        .unwrap();
    Client::with_config(ClientConfig::new().proxy(ProxyConfig::None))
        .with_tls(Arc::new(SystemTls(tls)))
}

#[test]
fn trusted_tls_keeps_workspace_prefix_and_rejects_untrusted_peer() {
    use crate::local::{Connection, Endpoint};
    use std::net::TcpListener;
    let (der, tls) = tls_server();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = Connection {
        workspace: "workspace".into(),
        boot: "boot".into(),
        key: "person-key".into(),
        endpoint: Endpoint::Joined {
            base: format!("https://{}/company", listener.local_addr().unwrap()),
            person: "ada".into(),
        },
    };
    let task = std::thread::spawn(move || {
        let accept = || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            rustls::StreamOwned::new(rustls::ServerConnection::new(tls.clone()).unwrap(), tcp)
        };
        assert!(accept().read(&mut [0]).is_err());
        let mut stream = accept();
        let mut data = Vec::new();
        while !data.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            stream.read_exact(&mut b).unwrap();
            data.push(b[0]);
        }
        let sent = String::from_utf8(data).unwrap();
        assert!(sent.starts_with("GET /company/api/health/auth "));
        assert!(sent.to_ascii_lowercase().contains("x-api-key: person-key"));
        let body = r#"{"status":"ok","userId":"ada"}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        stream.flush().unwrap();
    });
    assert!(crate::api::request(&client(), &link, None).is_err());
    let trusted = client_with_root(&der);
    assert_eq!(crate::api::request(&trusted, &link, None).unwrap(), "ada");
    task.join().unwrap();
}

#[cfg(test)]
pub fn read_post(mut stream: impl Read) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0];
        stream.read_exact(&mut b).unwrap();
        head.push(b[0]);
    }
    let sent = String::from_utf8(head).unwrap();
    let size: usize = sent
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .unwrap()
        .1
        .trim()
        .parse()
        .unwrap();
    stream.read_exact(&mut vec![0; size]).unwrap();
    sent
}
