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
            PublicKey::Ec {
                curve: if alg == "ES256" { "P-256" } else { "P-384" },
                x: a,
                y: b,
            }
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

#[test]
fn rejects_weak_rsa_and_spliced_ec_coordinates() {
    let examples: Vec<Value> = serde_json::from_str(include_str!("rfc7515.json")).unwrap();
    // RFC 7515 A.3: valid ES256 key/token, but splice x (31B) and y (33B) while keeping x+y == 64B.
    let es_key = &examples[1]["key"];
    let x = hyperidle_domain::base64::decode_url(es_key["x"].as_str().unwrap()).unwrap();
    let y = hyperidle_domain::base64::decode_url(es_key["y"].as_str().unwrap()).unwrap();
    let joined = [&x[..], &y[..]].concat();
    let mut spliced = es_key.clone();
    spliced["x"] = hyperidle_domain::base64::encode_url(&joined[..31]).into();
    spliced["y"] = hyperidle_domain::base64::encode_url(&joined[31..]).into();
    let es_tok = Token::read(examples[1]["token"].as_str().unwrap()).unwrap();
    assert!(es_tok.signed_by(es_key));
    assert!(
        !es_tok.signed_by(&spliced),
        "spliced 31/33 EC coordinates accepted"
    );

    // 512-bit RSA modulus (64 bytes, valid PKCS#1 v1.5 SHA-256 signature) must be refused (< 2048 bits).
    let weak_n = bytes(&Value::String(
        "d39a10306331cb9e87e7f5f873733e490d8bf5364e44b197254d2b45345a4663\
         f9169696b38513c862288a7813732be5a0762511f86563b8792363e548a5b949"
            .into(),
    ));
    let weak_e = vec![0x01, 0x00, 0x01];
    // Even before reaching system verification, pkcs1() must reject < 2048-bit moduli.
    assert!(pkcs1(Scheme::Pkcs1, &weak_n, &weak_e, &vec![0u8; 64]).is_none());
}
