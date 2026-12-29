//! Signature checks by the system's library: Security.framework on macOS, libcrypto on Linux.
//! This code only packs keys and signatures; the library does the math.

#[cfg_attr(target_os = "macos", path = "signature/security.rs")]
#[cfg_attr(not(target_os = "macos"), path = "signature/openssl.rs")]
mod system;

/// The numbers of a public key, big endian.
pub(crate) enum PublicKey {
    Rsa { n: Vec<u8>, e: Vec<u8> },
    Ec { x: Vec<u8>, y: Vec<u8> },
}

#[derive(Clone, Copy)]
enum Scheme {
    Pkcs1,
    Pss,
    Ecdsa,
}

fn der(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    if body.len() < 128 {
        out.push(body.len() as u8);
    } else {
        let length = body.len().to_be_bytes();
        let zeros = length.iter().take_while(|b| **b == 0).count();
        out.push(0x80 | (length.len() - zeros) as u8);
        out.extend(&length[zeros..]);
    }
    out.extend(body);
    out
}

fn trimmed(number: &[u8]) -> &[u8] {
    &number[number.iter().take_while(|b| **b == 0).count()..]
}

/// A DER INTEGER of an unsigned number.
fn integer(number: &[u8]) -> Vec<u8> {
    let number = trimmed(number);
    let sign: &[u8] = if number.first().is_some_and(|b| *b < 0x80) {
        &[]
    } else {
        &[0]
    };
    der(0x02, &[sign, number].concat())
}

/// An RSA key as PKCS#1 writes it, when its numbers are ones we accept: a modulus of at most
/// 4096 bits, both numbers odd, an exponent from 3 to 2^33-1 below the modulus. The signature
/// must be as long as the modulus and below it; Security.framework does not ask for the latter.
/// Nor does it check PSS with a modulus of 8k+1 bits, so neither system does.
fn pkcs1(scheme: Scheme, n: &[u8], e: &[u8], signature: &[u8]) -> Option<Vec<u8>> {
    let (n, e) = (trimmed(n), trimmed(e));
    let odd = |number: &[u8]| number.last().is_some_and(|b| b & 1 == 1);
    let exponent = e.iter().try_fold(0u64, |all, &b| {
        all.checked_mul(256).map(|all| all + u64::from(b))
    })?;
    if n.len() > 512
        || signature.len() != n.len()
        || signature >= n
        || matches!(scheme, Scheme::Pss) && n[0] == 1
        || !odd(n)
        || !odd(e)
        || !(3..1 << 33).contains(&exponent)
        || (n.len(), n) <= (e.len(), e)
    {
        return None;
    }
    Some(der(0x30, &[integer(n), integer(e)].concat()))
}

/// Whether `signature` is that of `message` under the JOSE algorithm `alg` and this key.
pub(crate) fn verify(alg: &str, key: &PublicKey, message: &[u8], signature: &[u8]) -> bool {
    let (scheme, bits) = match alg {
        "RS256" => (Scheme::Pkcs1, 256),
        "RS384" => (Scheme::Pkcs1, 384),
        "RS512" => (Scheme::Pkcs1, 512),
        "PS256" => (Scheme::Pss, 256),
        "PS384" => (Scheme::Pss, 384),
        "PS512" => (Scheme::Pss, 512),
        "ES256" => (Scheme::Ecdsa, 256),
        "ES384" => (Scheme::Ecdsa, 384),
        _ => return false,
    };
    let key = match (scheme, key) {
        (Scheme::Pkcs1 | Scheme::Pss, PublicKey::Rsa { n, e }) => pkcs1(scheme, n, e, signature),
        // X9.63: 04 || x || y, held to the curve the algorithm names.
        (Scheme::Ecdsa, PublicKey::Ec { x, y }) => Some([&[4], &x[..], y].concat())
            .filter(|point| point.len() == bits / 4 + 1 && signature.len() == bits / 4),
        _ => None,
    };
    key.is_some_and(|key| system::verify(scheme, bits, &key, message, signature))
}

#[cfg(test)]
mod tests;
