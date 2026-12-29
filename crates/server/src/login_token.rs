//! The rules for a login token of the sign-in provider: what it must say and which keys count.
use crate::signature::{PublicKey, verify};
use hyperidle_domain::base64::decode_url;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

/// HS* and EdDSA tokens are refused.
const ALGORITHMS: [&str; 8] = [
    "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384",
];

pub(crate) struct Token<'a> {
    alg: &'static str,
    kid: Option<String>,
    /// The header and the claims as they are signed.
    message: &'a str,
    claims: &'a str,
    signature: &'a str,
}

/// Whether a member at the top of this valid JSON object has one of `names` twice. `Value` keeps
/// the last of them without a word.
fn repeats(json: &[u8], names: &[&str]) -> bool {
    let (mut depth, mut at, mut seen) = (0, 0, Vec::new());
    while at < json.len() {
        match json[at] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b'"' => {
                let start = at;
                at += 1;
                while json[at] != b'"' {
                    at += if json[at] == b'\\' { 2 } else { 1 };
                }
                let is_name = json[at + 1..].trim_ascii_start().first() == Some(&b':');
                if depth == 1
                    && is_name
                    && let Ok(name) = serde_json::from_slice::<String>(&json[start..=at])
                    && names.contains(&name.as_str())
                {
                    if seen.contains(&name) {
                        return true;
                    }
                    seen.push(name);
                }
            }
            _ => {}
        }
        at += 1;
    }
    false
}

/// A base64url part holding a JSON object in which none of `once` is repeated.
fn object(part: &str, once: &[&str]) -> Option<Value> {
    let json = decode_url(part)?;
    let value: Value = serde_json::from_slice(&json).ok()?;
    (value.is_object() && !repeats(&json, once)).then_some(value)
}

fn is_text(value: &Value) -> bool {
    value.is_null() || value.is_string()
}

fn is_list(value: &Value) -> bool {
    value.is_null()
        || value
            .as_array()
            .is_some_and(|all| all.iter().all(Value::is_string))
}

/// `None` when this is no JSON Web Key at all; `Some(None)` when it is one that cannot check
/// any of our algorithms.
fn jwk(key: &Value) -> Option<Option<PublicKey>> {
    key.as_object()?;
    let texts = ["use", "alg", "kid", "x5u", "x5t", "x5t#S256"];
    if !texts.iter().all(|name| is_text(&key[name]))
        || !is_list(&key["key_ops"])
        || !is_list(&key["x5c"])
    {
        return None;
    }
    let text = |name: &str| key[name].as_str();
    let curve =
        || matches!(text("crv"), Some("P-256" | "P-384" | "P-521" | "Ed25519")).then_some(());
    let numbers = |a: &str, b: &str| decode_url(a).zip(decode_url(b));
    Some(match text("kty")? {
        "RSA" => numbers(text("n")?, text("e")?).map(|(n, e)| PublicKey::Rsa { n, e }),
        "EC" => {
            curve()?;
            numbers(text("x")?, text("y")?).map(|(x, y)| PublicKey::Ec { x, y })
        }
        "oct" => {
            text("k")?;
            None
        }
        "OKP" => {
            curve()?;
            text("x")?;
            None
        }
        _ => return None,
    })
}

impl<'a> Token<'a> {
    /// The token in its three parts, when its header is one we read.
    pub(crate) fn read(token: &'a str) -> Option<Self> {
        let (message, signature) = token.rsplit_once('.')?;
        let (header, claims) = message.rsplit_once('.')?;
        let header = object(
            header,
            &[
                "typ", "alg", "cty", "jku", "jwk", "kid", "x5u", "x5c", "x5t", "x5t#S256", "crit",
                "enc", "zip", "url", "nonce",
            ],
        )?;
        let fits = header
            .as_object()?
            .iter()
            .all(|(name, value)| match name.as_str() {
                "alg" => true,
                "typ" | "cty" | "jku" | "kid" | "x5u" | "x5t" | "x5t#S256" | "enc" | "zip"
                | "url" | "nonce" => is_text(value),
                "x5c" | "crit" => is_list(value),
                "jwk" => value.is_null() || jwk(value).is_some(),
                _ => value.is_string(),
            });
        let alg = header["alg"].as_str()?;
        Some(Self {
            alg: ALGORITHMS.into_iter().find(|known| *known == alg && fits)?,
            kid: header["kid"].as_str().map(str::to_owned),
            message,
            claims,
            signature,
        })
    }

    /// Whether this entry of the provider's key set may sign the token, and did.
    pub(crate) fn signed_by(&self, key: &Value) -> bool {
        let Some(Some(public)) = jwk(key) else {
            return false;
        };
        let named = self
            .kid
            .as_deref()
            .is_none_or(|kid| key["kid"].as_str() == Some(kid));
        let for_signing = key["use"].as_str().is_none_or(|usage| usage == "sig");
        let for_verifying = key["key_ops"]
            .as_array()
            .is_none_or(|all| all.iter().any(|op| op == "verify"));
        let for_this_alg = key["alg"].as_str().is_none_or(|alg| alg == self.alg);
        named
            && for_signing
            && for_verifying
            && for_this_alg
            && decode_url(self.signature).is_some_and(|signature| {
                verify(self.alg, &public, self.message.as_bytes(), &signature)
            })
    }

    /// The claims, when they are in order now. A logout token needs no `exp` and no `sub`.
    pub(crate) fn claims(&self, issuer: &str, audience: &str, logout: bool) -> Option<Value> {
        let claims = object(self.claims, &["exp", "nbf", "sub", "iss", "aud"])?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        // Times are whole seconds written as plain integers.
        let time = |name| match claims.get(name) {
            None => Some(None),
            Some(value) => value.as_u64().map(Some),
        };
        let (expires, starts): (Option<u64>, Option<u64>) = (time("exp")?, time("nbf")?);
        let for_us = match &claims["aud"] {
            Value::String(one) => one == audience,
            Value::Array(all) => {
                all.iter().all(Value::is_string) && all.iter().any(|one| one == audience)
            }
            _ => false,
        };
        let in_order = !(claims["sub"].is_object() || claims["sub"].is_array())
            && expires.is_none_or(|at| at > now)
            && starts.is_none_or(|at| at <= now)
            && (logout || expires.is_some() && claims["sub"].is_string())
            && claims["iss"].as_str() == Some(issuer)
            && for_us;
        in_order.then_some(claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperidle_domain::base64::encode_url;

    fn token(header: &str, claims: &str) -> String {
        format!("{}.{}.", encode_url(header), encode_url(claims))
    }

    #[test]
    fn a_header_is_read_only_when_every_field_has_its_kind() {
        for header in [
            r#"{"alg":"RS256"}"#,
            r#"{"alg":"ES384","kid":null,"typ":"JWT","crit":["b64"],"custom":"text"}"#,
        ] {
            assert!(Token::read(&token(header, "{}")).is_some(), "{header}");
        }
        for header in [
            r#"{"alg":"HS256"}"#,
            r#"{"alg":"EdDSA"}"#,
            r#"{"alg":"none"}"#,
            r#"{"kid":"one"}"#,
            r#"{"alg":"RS256","kid":1}"#,
            r#"{"alg":"RS256","custom":1}"#,
            r#"{"alg":"RS256","custom":null}"#,
            r#"{"alg":"RS256","jwk":{}}"#,
            r#"{"alg":"RS256","kid":"one","kid":"two"}"#,
            r#"["RS256"]"#,
        ] {
            assert!(Token::read(&token(header, "{}")).is_none(), "{header}");
        }
    }

    #[test]
    fn claims_must_be_for_us_and_in_time() {
        let base = r#""iss":"https://idp","aud":"app","sub":"1","exp":99999999999"#;
        let claims = |text: &str, logout| {
            let token = token(r#"{"alg":"RS256"}"#, text);
            let read = Token::read(&token).unwrap();
            read.claims("https://idp", "app", logout).is_some()
        };
        assert!(claims(&format!("{{{base}}}"), false));
        assert!(claims(r#"{"iss":"https://idp","aud":["x","app"]}"#, true));
        assert!(!claims(
            r#"{"iss":"https://idp","aud":"app","sub":{}}"#,
            true
        ));
        assert!(!claims(r#"{"iss":"https://idp","aud":["x","app"]}"#, false));
        for more in [
            r#""nbf":99999999999"#,
            r#""nbf":null"#,
            r#""nbf":1.0"#,
            r#""exp":99999999999"#,
        ] {
            assert!(!claims(&format!("{{{base},{more}}}"), false), "{more}");
        }
        for (from, to) in [
            (r#""aud":"app""#, r#""aud":["app",1]"#),
            (r#""aud":"app""#, r#""aud":[]"#),
            (r#""iss":"https://idp""#, r#""iss":["https://idp"]"#),
            (r#""sub":"1""#, r#""sub":1"#),
            ("99999999999", "99999999999.5"),
            ("99999999999", r#""99999999999""#),
            ("99999999999", "1"),
        ] {
            assert!(
                !claims(&format!("{{{}}}", base.replace(from, to)), false),
                "{to}"
            );
        }
    }

    #[test]
    fn a_key_signs_only_what_its_own_fields_allow() {
        let examples: Vec<Value> =
            serde_json::from_str(include_str!("signature/rfc7515.json")).unwrap();
        // RFC 7515 A.2: an RS256 token with no kid.
        let token = Token::read(examples[0]["token"].as_str().unwrap()).unwrap();
        for (name, value, signs) in [
            ("use", r#""sig""#, true),
            ("use", r#""enc""#, false),
            ("key_ops", r#"["sign","verify"]"#, true),
            ("key_ops", r#"["sign"]"#, false),
            ("alg", r#""RS256""#, true),
            ("alg", r#""PS256""#, false),
            ("alg", r#""new""#, false),
            ("kid", r#""any""#, true),
            ("kid", "1", false),
            ("x5c", "[1]", false),
        ] {
            let mut key = examples[0]["key"].clone();
            key[name] = serde_json::from_str(value).unwrap();
            assert_eq!(token.signed_by(&key), signs, "{name} {value}");
        }
    }
}
