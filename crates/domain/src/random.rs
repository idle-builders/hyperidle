//! Random bytes from the system's own generator.
use std::io;

/// Fills all of `bytes`. A failure is told, never made up for with weaker randomness.
pub fn fill(bytes: &mut [u8]) -> io::Result<()> {
    // One call gives at most 256 bytes.
    for part in bytes.chunks_mut(256) {
        // SAFETY: `part` is writable for the length passed.
        if unsafe { libc::getentropy(part.as_mut_ptr().cast(), part.len()) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_of_a_long_buffer_is_filled_anew() {
        let (mut first, mut second) = ([0; 1000], [0; 1000]);
        fill(&mut first).unwrap();
        fill(&mut second).unwrap();
        for (a, b) in first.chunks(100).zip(second.chunks(100)) {
            assert!(a != b && a != [0; 100]);
        }
        fill(&mut []).unwrap();
    }
}
