use crate::{api, local::connection, transport};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    os::unix::net::UnixListener,
};

struct Item(String);
impl Drop for Item {
    fn drop(&mut self) {
        let _ = security_framework::passwords::delete_generic_password(
            "com.hyperidle.workspace",
            &self.0,
        );
    }
}
#[test]
#[ignore = "temporary Mac Keychain entries"]
fn colliding_ids_use_distinct_credentials() {
    let tmp = hyperidle_domain::temp::TempDir::new_in("/tmp").unwrap();
    let client = transport::client();
    let mut items = Vec::new();
    let mut ids = Vec::new();
    for label in ["first", "second"] {
        let root = tmp.path().join(label);
        let api = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/{label}", api.local_addr().unwrap());
        let identity = hyperidle_profile::Identity {
            address: address.clone(),
            team: "global".into(),
            person: "ada".into(),
        };
        hyperidle_profile::save(&root, &identity, label).unwrap();
        let id = fs::read_to_string(root.join("workspace-id")).unwrap();
        items.push(Item(id.clone()));
        let _host = UnixListener::bind(root.join("host.sock")).unwrap();
        let ready = format!(
            r#"{{"workspaceId":"{id}","bootId":"{id}","address":"{address}","protocol":1}}"#
        );
        fs::write(root.join("connection.json"), &ready).unwrap();
        let link = connection(&root).unwrap();
        ids.push(link.workspace.clone());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = api.accept().unwrap();
            let mut req = Vec::new();
            while !req.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                req.push(byte[0]);
            }
            let req = String::from_utf8(req).unwrap();
            assert!(req.starts_with(&format!("GET /{label}/api/health/auth ")));
            assert!(
                req.to_ascii_lowercase()
                    .contains(&format!("x-api-key: {label}\r\n"))
            );
            let body = r#"{"status":"ok","userId":"ada"}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        assert_eq!(api::request(&client, &link, None).unwrap(), "ada");
        server.join().unwrap();
        fs::write(root.join("connection.json"), ready.replace(label, "other")).unwrap();
        assert!(connection(&root).is_err());
        assert!(!root.join("key").exists());
    }
    assert_ne!(ids[0], ids[1]);
}
