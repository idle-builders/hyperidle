use super::Scheme;
use std::{ffi::c_void, ptr};

type Ref = *const c_void;

// <CoreFoundation/CFData.h> and CFDictionary.h; CFIndex is a long.
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDataCreate(allocator: Ref, bytes: *const u8, len: isize) -> Ref;
    fn CFDictionaryCreate(
        allocator: Ref,
        keys: *const Ref,
        values: *const Ref,
        count: isize,
        key_callbacks: Ref,
        value_callbacks: Ref,
    ) -> Ref;
    fn CFRelease(value: Ref);
}

// <Security/SecKey.h> and SecItem.h. The RFC 4754 algorithms take r||s and need macOS 14.
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecAttrKeyType: Ref;
    static kSecAttrKeyClass: Ref;
    static kSecAttrKeyClassPublic: Ref;
    static kSecAttrKeyTypeRSA: Ref;
    static kSecAttrKeyTypeECSECPrimeRandom: Ref;
    static kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA256: Ref;
    static kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA384: Ref;
    static kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA512: Ref;
    static kSecKeyAlgorithmRSASignatureMessagePSSSHA256: Ref;
    static kSecKeyAlgorithmRSASignatureMessagePSSSHA384: Ref;
    static kSecKeyAlgorithmRSASignatureMessagePSSSHA512: Ref;
    static kSecKeyAlgorithmECDSASignatureMessageRFC4754SHA256: Ref;
    static kSecKeyAlgorithmECDSASignatureMessageRFC4754SHA384: Ref;
    fn SecKeyCreateWithData(data: Ref, attributes: Ref, error: *mut Ref) -> Ref;
    fn SecKeyVerifySignature(
        key: Ref,
        algorithm: Ref,
        signed: Ref,
        signature: Ref,
        error: *mut Ref,
    ) -> u8;
}

/// A Core Foundation object this code made.
struct Owned(Ref);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: it came from a Create function and is released once.
            unsafe { CFRelease(self.0) };
        }
    }
}

fn data(bytes: &[u8]) -> Owned {
    // SAFETY: CFData copies `len` readable bytes.
    Owned(unsafe { CFDataCreate(ptr::null(), bytes.as_ptr(), bytes.len() as isize) })
}

/// `key` is PKCS#1 DER for RSA and an X9.63 point for ECDSA; `bits` names the hash.
pub(super) fn verify(
    scheme: Scheme,
    bits: usize,
    key: &[u8],
    message: &[u8],
    signature: &[u8],
) -> bool {
    // SAFETY: these are constant strings the frameworks export.
    let (kind, algorithm) = unsafe {
        let algorithm = match (scheme, bits) {
            (Scheme::Pkcs1, 256) => kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA256,
            (Scheme::Pkcs1, 384) => kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA384,
            (Scheme::Pkcs1, _) => kSecKeyAlgorithmRSASignatureMessagePKCS1v15SHA512,
            (Scheme::Pss, 256) => kSecKeyAlgorithmRSASignatureMessagePSSSHA256,
            (Scheme::Pss, 384) => kSecKeyAlgorithmRSASignatureMessagePSSSHA384,
            (Scheme::Pss, _) => kSecKeyAlgorithmRSASignatureMessagePSSSHA512,
            (Scheme::Ecdsa, 256) => kSecKeyAlgorithmECDSASignatureMessageRFC4754SHA256,
            (Scheme::Ecdsa, _) => kSecKeyAlgorithmECDSASignatureMessageRFC4754SHA384,
        };
        let kind = match scheme {
            Scheme::Ecdsa => kSecAttrKeyTypeECSECPrimeRandom,
            Scheme::Pkcs1 | Scheme::Pss => kSecAttrKeyTypeRSA,
        };
        (kind, algorithm)
    };
    // SAFETY: both arrays hold two live CF objects, and the callbacks are those for CF types.
    let attributes = Owned(unsafe {
        CFDictionaryCreate(
            ptr::null(),
            [kSecAttrKeyType, kSecAttrKeyClass].as_ptr(),
            [kind, kSecAttrKeyClassPublic].as_ptr(),
            2,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    });
    // SAFETY: the data and attributes are live; no error is asked for.
    let key = Owned(unsafe { SecKeyCreateWithData(data(key).0, attributes.0, ptr::null_mut()) });
    if key.0.is_null() {
        return false;
    }
    let (message, signature) = (data(message), data(signature));
    // SAFETY: the key and both data objects are live; no error is asked for.
    unsafe { SecKeyVerifySignature(key.0, algorithm, message.0, signature.0, ptr::null_mut()) != 0 }
}
