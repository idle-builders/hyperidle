use super::{Scheme, der, integer};
use std::{ffi::c_void, ptr};

// <openssl/x509.h>, evp.h and rsa.h. RSA_PKCS1_PSS_PADDING is 6 and RSA_PSS_SALTLEN_DIGEST -1.
#[link(name = "crypto")]
unsafe extern "C" {
    fn d2i_PUBKEY(
        key: *mut *mut c_void,
        data: *mut *const u8,
        len: std::ffi::c_long,
    ) -> *mut c_void;
    fn EVP_PKEY_free(key: *mut c_void);
    fn EVP_MD_CTX_new() -> *mut c_void;
    fn EVP_MD_CTX_free(context: *mut c_void);
    fn EVP_sha256() -> *const c_void;
    fn EVP_sha384() -> *const c_void;
    fn EVP_sha512() -> *const c_void;
    fn EVP_DigestVerifyInit(
        context: *mut c_void,
        key_context: *mut *mut c_void,
        digest: *const c_void,
        engine: *mut c_void,
        key: *mut c_void,
    ) -> i32;
    fn EVP_PKEY_CTX_set_rsa_padding(context: *mut c_void, mode: i32) -> i32;
    fn EVP_PKEY_CTX_set_rsa_pss_saltlen(context: *mut c_void, len: i32) -> i32;
    fn EVP_DigestVerify(
        context: *mut c_void,
        signature: *const u8,
        signature_len: usize,
        message: *const u8,
        message_len: usize,
    ) -> i32;
    fn ERR_clear_error();
}

// The object identifiers of RFC 8017 and RFC 5480, as DER.
const RSA_ENCRYPTION: &[u8] = &[6, 9, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1, 5, 0];
const EC_P256: &[u8] = &[
    6, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1, 6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7,
];
const EC_P384: &[u8] = &[
    6, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1, 6, 5, 0x2b, 0x81, 4, 0, 0x22,
];

/// `key` is PKCS#1 DER for RSA and an X9.63 point for ECDSA; `bits` names the hash.
pub(super) fn verify(
    scheme: Scheme,
    bits: usize,
    key: &[u8],
    message: &[u8],
    signature: &[u8],
) -> bool {
    let kind = match (scheme, bits) {
        (Scheme::Ecdsa, 256) => EC_P256,
        (Scheme::Ecdsa, _) => EC_P384,
        (Scheme::Pkcs1 | Scheme::Pss, _) => RSA_ENCRYPTION,
    };
    // A SubjectPublicKeyInfo: the kind, then the key as a BIT STRING.
    let info = der(
        0x30,
        &[der(0x30, kind), der(0x03, &[&[0], key].concat())].concat(),
    );
    // libcrypto reads an ECDSA signature as DER, not as r||s.
    let signature = match scheme {
        Scheme::Ecdsa => {
            let (r, s) = signature.split_at(signature.len() / 2);
            der(0x30, &[integer(r), integer(s)].concat())
        }
        Scheme::Pkcs1 | Scheme::Pss => signature.to_vec(),
    };
    // SAFETY: every object is checked before use and freed once; all buffers are readable for
    // the lengths passed with them.
    unsafe {
        let public = d2i_PUBKEY(ptr::null_mut(), &mut info.as_ptr(), info.len() as _);
        let context = EVP_MD_CTX_new();
        let mut key_context = ptr::null_mut();
        let digest = match bits {
            256 => EVP_sha256(),
            384 => EVP_sha384(),
            _ => EVP_sha512(),
        };
        let good = !public.is_null()
            && !context.is_null()
            && EVP_DigestVerifyInit(context, &mut key_context, digest, ptr::null_mut(), public)
                == 1
            && (!matches!(scheme, Scheme::Pss)
                || EVP_PKEY_CTX_set_rsa_padding(key_context, 6) == 1
                    && EVP_PKEY_CTX_set_rsa_pss_saltlen(key_context, -1) == 1)
            && EVP_DigestVerify(
                context,
                signature.as_ptr(),
                signature.len(),
                message.as_ptr(),
                message.len(),
            ) == 1;
        EVP_MD_CTX_free(context);
        EVP_PKEY_free(public);
        // A refusal leaves its reasons behind, where the next TLS call would find them.
        ERR_clear_error();
        good
    }
}
