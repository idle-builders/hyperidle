use std::{ffi::c_void, ptr};

// <openssl/evp.h>. Every function that returns an int returns 1 when it worked.
#[link(name = "crypto")]
unsafe extern "C" {
    fn EVP_MD_CTX_new() -> *mut c_void;
    fn EVP_MD_CTX_free(context: *mut c_void);
    fn EVP_sha256() -> *const c_void;
    fn EVP_sha512() -> *const c_void;
    fn EVP_DigestInit_ex(context: *mut c_void, kind: *const c_void, engine: *mut c_void) -> i32;
    fn EVP_DigestUpdate(context: *mut c_void, data: *const u8, len: usize) -> i32;
    fn EVP_DigestFinal_ex(context: *mut c_void, digest: *mut u8, len: *mut u32) -> i32;
    // <openssl/sha.h>: `unsigned char *SHA1(const unsigned char *d, size_t n, unsigned char *md)`.
    fn SHA1(data: *const u8, len: usize, digest: *mut u8) -> *mut u8;
}

macro_rules! sha {
    ($name:ident, $kind:ident, $size:literal) => {
        /// Hashes input that arrives in pieces.
        pub struct $name(*mut c_void);

        // SAFETY: a digest context belongs to no thread, and only its owner touches it.
        unsafe impl Send for $name {}

        impl $name {
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self {
                // SAFETY: the context is checked before use and freed by `drop`. A digest
                // that failed must never look like one that worked.
                unsafe {
                    let context = Self(EVP_MD_CTX_new());
                    assert!(!context.0.is_null());
                    assert_eq!(EVP_DigestInit_ex(context.0, $kind(), ptr::null_mut()), 1);
                    context
                }
            }

            pub fn update(&mut self, bytes: &[u8]) {
                // SAFETY: the context is live and `bytes` is readable for its length.
                let done = unsafe { EVP_DigestUpdate(self.0, bytes.as_ptr(), bytes.len()) };
                assert_eq!(done, 1);
            }

            pub fn finish(self) -> [u8; $size] {
                let mut digest = [0; $size];
                // SAFETY: the digest has the length of this hash.
                let done =
                    unsafe { EVP_DigestFinal_ex(self.0, digest.as_mut_ptr(), ptr::null_mut()) };
                assert_eq!(done, 1);
                digest
            }
        }

        impl Drop for $name {
            fn drop(&mut self) {
                // SAFETY: made by EVP_MD_CTX_new and freed once.
                unsafe { EVP_MD_CTX_free(self.0) };
            }
        }
    };
}

sha!(Sha256, EVP_sha256, 32);
sha!(Sha512, EVP_sha512, 64);

/// Only for protocols that name it (WebSocket).
pub fn sha1(bytes: &[u8]) -> [u8; 20] {
    let mut digest = [0; 20];
    // SAFETY: `bytes` is readable for its length and the digest has SHA-1's 20 bytes.
    let done = unsafe { SHA1(bytes.as_ptr(), bytes.len(), digest.as_mut_ptr()) };
    assert!(!done.is_null());
    digest
}
