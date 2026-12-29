//! vectors.json adapts the named cases from https://github.com/C2SP/wycheproof/tree/main/testvectors_v1
//! (Apache-2.0). rfc7515.json contains the public keys and tokens from RFC 7515 A.2 and A.3.
use super::*;
use crate::login_token::Token;
use serde_json::Value;

fn bytes(hex: &Value) -> Vec<u8> {
    let hex = hex.as_str().unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

#[test]
fn every_kind_takes_its_vector_and_nothing_changed() {
    let vectors: Vec<Value> = serde_json::from_str(include_str!("vectors.json")).unwrap();
    assert_eq!(vectors.len(), 10);
    for vector in vectors {
        let alg = vector["alg"].as_str().unwrap();
        let (a, b) = (bytes(&vector["key"][0]), bytes(&vector["key"][1]));
        let key = if alg.starts_with('E') {
            PublicKey::Ec { x: a, y: b }
        } else {
            PublicKey::Rsa { n: a, e: b }
        };
        let (message, signature) = (bytes(&vector["msg"]), bytes(&vector["sig"]));
        if vector["refused"] == true {
            assert!(
                !verify(alg, &key, &message, &signature),
                "{}",
                vector["from"]
            );
            continue;
        }
        assert!(verify(alg, &key, &message, &signature), "{alg}");

        let mut changed = signature.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(!verify(alg, &key, &message, &changed), "{alg} changed");
        let cut = &signature[..signature.len() - 1];
        assert!(!verify(alg, &key, &message, cut), "{alg} cut");
        let longer = [&[0], &signature[..]].concat();
        assert!(!verify(alg, &key, &message, &longer), "{alg} longer");
        let other = [&message[..], b"."].concat();
        assert!(!verify(alg, &key, &other, &signature), "{alg} message");
        for wrong in [
            "RS256", "RS384", "PS256", "ES256", "ES384", "HS256", "EdDSA",
        ] {
            if wrong != alg {
                assert!(!verify(wrong, &key, &message, &signature), "{alg} {wrong}");
            }
        }
    }
}

#[test]
fn the_tokens_of_rfc_7515_are_signed_by_their_keys_only() {
    let examples: Vec<Value> = serde_json::from_str(include_str!("rfc7515.json")).unwrap();
    assert_eq!(examples.len(), 2);
    for (at, example) in examples.iter().enumerate() {
        let token = Token::read(example["token"].as_str().unwrap()).unwrap();
        assert!(token.signed_by(&example["key"]));
        assert!(!token.signed_by(&examples[1 - at]["key"]));
    }
}
