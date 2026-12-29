use super::*;

#[test]
fn an_address_is_read_as_browsers_read_it() {
    for (input, expected) in [
        ("HTTPS://Example.COM:443/A/", Some("https://example.com/A/")),
        (" http:\\\\host:0080\\a\\..\\b\t", Some("http://host/b")),
        ("https:host", Some("https://host/")),
        ("http://a/x/%2E/y/.%2e/z", Some("http://a/x/z")),
        (
            "http://a/é b?q='é'#<é>",
            Some("http://a/%C3%A9%20b?q=%27%C3%A9%27#%3C%C3%A9%3E"),
        ),
        ("http://0x7f.1", Some("http://127.0.0.1/")),
        ("http://192.168.0.257", None),
        (
            "http://[0:0::FFFF:1.2.3.4]:8080",
            Some("http://[::ffff:102:304]:8080/"),
        ),
        ("http://%41.test", Some("http://a.test/")),
        ("http://é.test", None),
        ("http://a b", None),
        ("http://a:65536", None),
        ("http://", None),
        ("http://@", None),
        ("ftp://a", None),
        ("localhost:3001", None),
    ] {
        let got = Address::parse(input).map(|a| a.to_string());
        assert_eq!(got.as_deref(), expected, "{input:?}");
    }
    let named = Address::parse_with("https://é.test/", |_| Some("XN--9CA.test".into()));
    assert_eq!(named.unwrap().host, "xn--9ca.test");
    assert!(Address::parse("http://me@host").unwrap().credentials);
    assert!(!Address::parse("http://:@host").unwrap().credentials);
}

#[test]
fn forms_are_written_and_read() {
    let written = form_encode([("a b", "1+1=2&é"), ("*-._", "")]);
    assert_eq!(written, "a+b=1%2B1%3D2%26%C3%A9&*-._=");
    let read = form_decode(&format!("{written}&&lone&%zz=%"));
    let pairs: Vec<_> = read.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
    assert_eq!(
        pairs,
        [("a b", "1+1=2&é"), ("*-._", ""), ("lone", ""), ("%zz", "%")]
    );
}
