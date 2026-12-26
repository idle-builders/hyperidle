use rune_http::{Client, ClientConfig, IoStream, ProxyConfig, Request, TlsConnector};
use std::{
    cell::Cell,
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

/// One form keeps one key, so pressing its button again after a lost reply is the same write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteKey(String);
impl Default for WriteKey {
    fn default() -> Self {
        Self(crate::draft::new_key().expect("system randomness"))
    }
}
impl WriteKey {
    /// Runs the one write this form makes.
    pub fn write<T>(&self, run: impl FnOnce() -> T) -> T {
        KEY.set(Some(self.0.clone()));
        let result = run();
        KEY.take();
        result
    }
}

thread_local! {
    static KEY: Cell<Option<String>> = const { Cell::new(None) };
    static UNSAVED: Cell<bool> = const { Cell::new(false) };
}

/// Starts a job that changes something. Until a write is confirmed, it is unsaved.
pub fn begin_write() {
    UNSAVED.set(true);
}

/// The change turned out to be there already, or was confirmed another way.
pub fn settled() {
    UNSAVED.set(false);
}

/// Whether the last write on this thread was not confirmed. Asking clears it.
pub fn take_unsaved() -> bool {
    UNSAVED.take()
}

pub struct Reply {
    status: u16,
    reason: String,
    body: Vec<u8>,
}
impl Reply {
    pub fn status(&self) -> u16 {
        self.status
    }
    pub fn reason(&self) -> &str {
        &self.reason
    }
    pub fn read_to_end_limited(self, max: usize) -> std::result::Result<Vec<u8>, ()> {
        (self.body.len() <= max).then_some(self.body).ok_or(())
    }
}

fn exchange(client: &Client, request: &Request) -> Option<Reply> {
    let response = client.send(request).ok()?;
    let status = response.status();
    let reason = response.reason().to_owned();
    let body = response.read_to_end_limited(8 * 1024 * 1024).ok()?;
    Some(Reply {
        status,
        reason,
        body,
    })
}

/// Sends a request. A write whose reply is lost is sent again under the same key. The server
/// answers a repeat with the first reply, so the change happens at most once.
pub fn send(client: &Client, request: &Request) -> std::result::Result<Reply, ()> {
    let writes = request
        .url
        .rsplit_once("/api/actions/")
        .is_some_and(|(_, name)| {
            // A message carries its own key, and its screen checks before sending it again.
            ["edit_", "adjust_", "stop_"]
                .iter()
                .any(|verb| name.starts_with(verb))
        });
    if !writes {
        return exchange(client, request).ok_or(());
    }
    let key = KEY.take().unwrap_or_else(|| WriteKey::default().0);
    let request = request.clone().header("X-HyperIdle-Write", key);
    let mut reply = exchange(client, &request);
    for pause in [200, 1000] {
        if reply.as_ref().is_some_and(|r| r.status != 503) {
            break;
        }
        std::thread::sleep(Duration::from_millis(pause));
        reply = exchange(client, &request);
    }
    UNSAVED.set(!reply.as_ref().is_some_and(|r| r.status == 200));
    reply.ok_or(())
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

#[cfg(test)]
pub(crate) fn header<'a>(request: &'a str, name: &str) -> Option<&'a str> {
    request.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// Reads whole requests and answers each in turn. `None` drops the connection unanswered.
#[cfg(test)]
pub(crate) fn serve(
    replies: Vec<Option<(u16, &'static str)>>,
) -> (u16, std::thread::JoinHandle<Vec<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let mut seen = vec![];
        for reply in replies {
            let (mut socket, _) = listener.accept().unwrap();
            let (mut head, mut byte) = (vec![], [0]);
            while !head.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            let mut head = String::from_utf8(head).unwrap();
            let size = header(&head, "content-length").map_or(0, |n| n.parse().unwrap());
            let mut body = vec![0; size];
            socket.read_exact(&mut body).unwrap();
            head.push_str(std::str::from_utf8(&body).unwrap());
            seen.push(head);
            if let Some((status, body)) = reply {
                let _ = write!(
                    socket,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        }
        seen
    });
    (port, server)
}

#[test]
fn a_write_without_a_reply_is_sent_again_with_its_key() {
    let client = client();
    let post = |port: u16, name: &str| {
        send(
            &client,
            &Request::post(format!("http://127.0.0.1:{port}/api/actions/{name}"))
                .body(b"{}".to_vec()),
        )
    };
    let key = |request: &String| header(request, "X-HyperIdle-Write").map(str::to_owned);

    let (port, server) = serve(vec![None, Some((503, "")), Some((200, "saved"))]);
    let reply = post(port, "edit_task").unwrap();
    assert_eq!(reply.read_to_end_limited(9).unwrap(), b"saved");
    assert!(!take_unsaved());
    let seen: Vec<_> = server.join().unwrap().iter().map(key).collect();
    assert!(seen[0].is_some());
    assert!(seen.iter().all(|k| *k == seen[0]));

    // Pressing a form's button again repeats its write. Another form makes its own.
    let form = WriteKey::default();
    let (port, server) = serve(vec![None, None, None, Some((200, "")), Some((200, ""))]);
    assert!(form.write(|| post(port, "adjust_thread")).is_err());
    assert!(take_unsaved());
    assert!(form.write(|| post(port, "adjust_thread")).is_ok());
    assert!(post(port, "adjust_thread").is_ok());
    let seen: Vec<_> = server.join().unwrap().iter().map(key).collect();
    assert!(
        seen[..4]
            .iter()
            .all(|k| k.as_deref() == Some(form.0.as_str()))
    );
    assert_ne!(seen[4], seen[0]);

    // Reads and messages are sent once.
    for name in ["open_task", "send_message"] {
        let (port, server) = serve(vec![None]);
        assert!(post(port, name).is_err());
        assert_eq!(key(&server.join().unwrap()[0]), None);
    }
}
