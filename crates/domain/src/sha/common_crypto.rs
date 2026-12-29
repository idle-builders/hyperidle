// <CommonCrypto/CommonDigest.h>: each context is 26 words (count[2], hash[8], wbuf[16]) of
// CC_LONG (u32) for SHA-256 and CC_LONG64 (u64) for SHA-512; lengths are CC_LONG.
macro_rules! sha {
    ($name:ident, $word:ty, $size:literal, $init:ident, $update:ident, $finish:ident) => {
        unsafe extern "C" {
            fn $init(context: *mut [$word; 26]) -> i32;
            fn $update(context: *mut [$word; 26], data: *const u8, len: u32) -> i32;
            fn $finish(digest: *mut u8, context: *mut [$word; 26]) -> i32;
        }

        /// Hashes input that arrives in pieces.
        pub struct $name([$word; 26]);

        impl $name {
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self {
                let mut context = [0; 26];
                // SAFETY: the context has the size and alignment the header declares.
                unsafe { $init(&mut context) };
                Self(context)
            }

            pub fn update(&mut self, bytes: &[u8]) {
                for part in bytes.chunks(u32::MAX as usize) {
                    // SAFETY: `part` is readable for its length, which fits CC_LONG.
                    unsafe { $update(&mut self.0, part.as_ptr(), part.len() as u32) };
                }
            }

            pub fn finish(mut self) -> [u8; $size] {
                let mut digest = [0; $size];
                // SAFETY: the digest has the length of this hash.
                unsafe { $finish(digest.as_mut_ptr(), &mut self.0) };
                digest
            }
        }
    };
}

sha!(
    Sha256,
    u32,
    32,
    CC_SHA256_Init,
    CC_SHA256_Update,
    CC_SHA256_Final
);
sha!(
    Sha512,
    u64,
    64,
    CC_SHA512_Init,
    CC_SHA512_Update,
    CC_SHA512_Final
);
