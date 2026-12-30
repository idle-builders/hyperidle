//! The rules for a login token of the sign-in provider: what it must say and which keys count.
use crate::signature::{PublicKey, verify};
use hyperidle_domain::base64::decode_url;
use serde_json::Value;
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

/// HS* and EdDSA tokens are refused.
const ALGORITHMS: [&str; 8] = [
    "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384",
];
/// Anyone may send one, and it is read before it is known to be genuine.
const MAX_TOKEN: usize = 64 * 1024;
/// That of the longest RSA key we take.
const MAX_SIGNATURE: usize = 512;

pub(crate) struct Token<'a> {
    alg: &'static str,
    typ: Option<String>,
    kid: Option<String>,
    /// The header and the claims as they are signed.
    message: &'a str,
    claims: &'a str,
    signature: Vec<u8>,
}

/// Whether any member at the top of this valid JSON object appears twice. `Value` keeps
/// the last of them without a word.
fn repeats(json: &[u8]) -> bool {
    let (mut depth, mut at, mut seen) = (0, 0, HashSet::new());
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
                    && !seen.insert(name)
                {
                    return true;
                }
            }
            _ => {}
        }
        at += 1;
    }
    false
}

/// A base64url part holding a JSON object with no repeated top-level members.
fn object(part: &str) -> Option<Value> {
    let json = decode_url(part)?;
    let value: Value = serde_json::from_slice(&json).ok()?;
    (value.is_object() && !repeats(&json)).then_some(value)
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
    let numbers = |a: &str, b: &str| decode_url(a).zip(decode_url(b));
    Some(match text("kty")? {
        "RSA" => numbers(text("n")?, text("e")?).map(|(n, e)| PublicKey::Rsa { n, e }),
        "EC" => {
            let curve = match text("crv")? {
                "P-256" => "P-256",
                "P-384" => "P-384",
                "P-521" => "P-521",
                _ => return None,
            };
            numbers(text("x")?, text("y")?).map(|(x, y)| PublicKey::Ec { curve, x, y })
        }
        "oct" => {
            text("k")?;
            None
        }
        "OKP" => {
            if text("crv") != Some("Ed25519") {
                return None;
            }
            text("x")?;
            None
        }
        _ => return None,
    })
}

impl<'a> Token<'a> {
    /// The token in its three parts, when its header is one we read.
    pub(crate) fn read(token: &'a str) -> Option<Self> {
        if token.len() > MAX_TOKEN {
            return None;
        }
        let (message, signature) = token.rsplit_once('.')?;
        let signature = decode_url(signature).filter(|sig| sig.len() <= MAX_SIGNATURE)?;
        let (header, claims) = message.rsplit_once('.')?;
        let header = object(header)?;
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
            typ: header["typ"].as_str().map(str::to_owned),
            kid: header["kid"].as_str().map(str::to_owned),
            message,
            claims,
            signature,
        })
    }

    pub(crate) fn matches(&self, key: &Value) -> bool {
        let kind = match self.alg {
            "ES256" => key["kty"] == "EC" && key["crv"] == "P-256",
            "ES384" => key["kty"] == "EC" && key["crv"] == "P-384",
            _ => key["kty"] == "RSA",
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
        kind && named && for_signing && for_verifying && for_this_alg
    }

    pub(crate) fn signed_by(&self, key: &Value) -> bool {
        self.matches(key)
            && jwk(key).flatten().is_some_and(|public| {
                verify(self.alg, &public, self.message.as_bytes(), &self.signature)
            })
    }

    /// The claims, when they are in order now. A logout token needs no `exp` and no `sub`.
    pub(crate) fn claims(&self, issuer: &str, audience: &str, logout: bool) -> Option<Value> {
        // The same provider also signs tokens for other uses, such as access tokens.
        let kind = self.typ.as_deref().unwrap_or("jwt").to_ascii_lowercase();
        match kind.strip_prefix("application/").unwrap_or(&kind) {
            "jwt" => {}
            "logout+jwt" if logout => {}
            _ => return None,
        }
        let claims = object(self.claims)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as f64;
        let time = |name| match claims.get(name) {
            None => Some(None),
            Some(value) => value.as_f64().map(Some),
        };
        let (expires, starts) = (time("exp")?, time("nbf")?);
        // The app it was issued to. A provider may name all apps of a project as the audience, so
        // one of those could hand on its own people's tokens.
        let issued_to = claims.get("azp");
        if issued_to.is_some_and(|app| app != audience) {
            return None;
        }
        let for_us = match &claims["aud"] {
            Value::String(one) => one == audience,
            Value::Array(all) => {
                all.iter().all(Value::is_string)
                    && all.iter().any(|one| one == audience)
                    && (logout || all.len() == 1 || issued_to.is_some())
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
        assert!(claims(&format!("{{{base}.5,\"nbf\":1.5}}"), false));
        assert!(claims(r#"{"iss":"https://idp","aud":["x","app"]}"#, true));
        assert!(!claims(
            r#"{"iss":"https://idp","aud":"app","sub":{}}"#,
            true
        ));
        assert!(!claims(r#"{"iss":"https://idp","aud":["x","app"]}"#, false));
        for more in [
            r#""nbf":99999999999"#,
            r#""nbf":null"#,
            r#""exp":99999999999"#,
        ] {
            assert!(!claims(&format!("{{{base},{more}}}"), false), "{more}");
        }
        for (from, to) in [
            (r#""aud":"app""#, r#""aud":["app",1]"#),
            (r#""aud":"app""#, r#""aud":[]"#),
            (r#""iss":"https://idp""#, r#""iss":["https://idp"]"#),
            (r#""sub":"1""#, r#""sub":1"#),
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

    #[test]
    fn rejects_mismatched_ec_curve_cross_app_typ_dups_bad_times_and_oversized_tokens() {
        let examples: Vec<Value> =
            serde_json::from_str(include_str!("signature/rfc7515.json")).unwrap();
        // RFC 7515 A.3 (ES256 / P-256): changing crv to P-384 or Ed25519 must fail verification.
        let es_tok = Token::read(examples[1]["token"].as_str().unwrap()).unwrap();
        for bad_crv in ["P-384", "P-521", "Ed25519"] {
            let mut wrong = examples[1]["key"].clone();
            wrong["crv"] = bad_crv.into();
            assert!(
                !es_tok.signed_by(&wrong),
                "accepted crv={bad_crv} for ES256"
            );
        }

        let base = r#""iss":"https://idp","aud":"app","sub":"1","exp":99999999999"#;
        let check = |hdr: &str, cl: &str, logout: bool| {
            let tok = token(hdr, cl);
            Token::read(&tok).and_then(|t| t.claims("https://idp", "app", logout))
        };

        // Non-ID typ headers (access token, logout token, security event) must be refused on login.
        for bad_typ in [
            "at+jwt",
            "application/at+jwt",
            "logout+jwt",
            "application/logout+jwt",
            "secevent+jwt",
        ] {
            let hdr = format!(r#"{{"alg":"RS256","typ":"{bad_typ}"}}"#);
            assert!(
                check(&hdr, &format!("{{{base}}}"), false).is_none(),
                "typ={bad_typ}"
            );
        }
        // Logout tokens still accept logout+jwt, application/logout+jwt, JWT, or omitted typ, but not at+jwt.
        for ok_typ in [
            "logout+jwt",
            "application/logout+jwt",
            "JWT",
            "application/jwt",
        ] {
            let hdr = format!(r#"{{"alg":"RS256","typ":"{ok_typ}"}}"#);
            assert!(
                check(&hdr, r#"{"iss":"https://idp","aud":"app"}"#, true).is_some(),
                "logout typ={ok_typ}"
            );
        }
        assert!(
            check(
                r#"{"alg":"RS256","typ":"at+jwt"}"#,
                r#"{"iss":"https://idp","aud":"app"}"#,
                true
            )
            .is_none()
        );

        // Cross-app azp mismatch and multi-aud ID token without azp must be refused.
        assert!(
            check(
                r#"{"alg":"RS256"}"#,
                &format!(r#"{{{base},"azp":"other"}}"#),
                false
            )
            .is_none()
        );
        assert!(
            check(
                r#"{"alg":"RS256"}"#,
                r#"{"iss":"https://idp","aud":["other","app"],"sub":"1","exp":99999999999}"#,
                false
            )
            .is_none()
        );
        assert!(check(r#"{"alg":"RS256"}"#, r#"{"iss":"https://idp","aud":["other","app"],"azp":"other","sub":"1","exp":99999999999}"#, false).is_none());
        assert!(check(r#"{"alg":"RS256"}"#, r#"{"iss":"https://idp","aud":["other","app"],"azp":"app","sub":"1","exp":99999999999}"#, false).is_some());

        // Repeated top-level claims (iat, sid, jti, azp) and header fields must be refused.
        assert!(
            check(
                r#"{"alg":"RS256","x":"1","x":"2"}"#,
                &format!("{{{base}}}"),
                false
            )
            .is_none()
        );
        for dup in [
            r#""iat":1,"iat":2"#,
            r#""sid":"a","sid":"b""#,
            r#""jti":"1","jti":"2""#,
            r#""azp":"other","azp":"app""#,
        ] {
            assert!(
                check(r#"{"alg":"RS256"}"#, &format!("{{{base},{dup}}}"), false).is_none(),
                "{dup}"
            );
        }

        // Oversized token (>64 KiB) or oversized signature (>512 B) must be refused in Token::read.
        let huge_sig = format!(
            "{}.{}.{}",
            encode_url(r#"{"alg":"RS256"}"#),
            encode_url("{}"),
            encode_url(vec![1u8; 600])
        );
        assert!(
            Token::read(&huge_sig).is_none(),
            "600-byte signature accepted by Token::read"
        );
        let huge_tok = format!(
            "{}.{}.{}",
            encode_url(r#"{"alg":"RS256"}"#),
            encode_url(vec![b'a'; 70_000]),
            encode_url([1u8; 32])
        );
        assert!(
            Token::read(&huge_tok).is_none(),
            "70 KiB token accepted by Token::read"
        );
    }
}
