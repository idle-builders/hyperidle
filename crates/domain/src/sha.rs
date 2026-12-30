//! SHA-256 and SHA-512 by the system's library: CommonCrypto on macOS, libcrypto on Linux.

#[cfg_attr(target_os = "macos", path = "sha/common_crypto.rs")]
#[cfg_attr(not(target_os = "macos"), path = "sha/openssl.rs")]
mod system;
pub use system::{Sha256, Sha512, sha1};

macro_rules! digest {
    ($($name:ident $size:literal),*) => {$(
        impl $name {
            /// Hashes the whole input at once.
            pub fn digest(bytes: impl AsRef<[u8]>) -> [u8; $size] {
                let mut hash = Self::new();
                hash.update(bytes.as_ref());
                hash.finish()
            }
        }
    )*};
}
digest!(Sha256 32, Sha512 64);

/// Lowercase hexadecimal, as digests are stored and published.
pub fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // FIPS 180-2 appendix B and C, and the empty message.
    #[test]
    fn published_messages_give_published_digests() {
        let two_blocks = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        for (text, short, long) in [
            (
                "",
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e",
            ),
            (
                "abc",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
            ),
            (
                two_blocks,
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
                "204a8fc6dda82f0a0ced7beb8e08a41657c16ef468b228a8279be331a703c33596fd15c13b1b07f9aa1d3bea57789ca031ad85c7a71dd70354ec631238ca3445",
            ),
        ] {
            assert_eq!(hex(Sha256::digest(text)), short);
            assert_eq!(hex(Sha512::digest(text)), long);
        }
        // Only for protocols that name it (WebSocket).
        assert_eq!(
            hex(sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
    }

    #[test]
    fn input_in_pieces_gives_the_digest_of_the_whole() {
        let input: Vec<u8> = (0..1000u32).map(|i| i as u8).collect();
        let (mut short, mut long) = (Sha256::new(), Sha512::new());
        for part in input.chunks(37) {
            short.update(part);
            long.update(part);
        }
        assert_eq!(short.finish(), Sha256::digest(&input));
        assert_eq!(long.finish(), Sha512::digest(&input));
    }
}
