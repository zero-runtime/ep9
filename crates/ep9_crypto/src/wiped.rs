//! Bytes of a secret.

use std::fmt;
use std::ops::{Deref, DerefMut};

/// Bytes that are zero before their memory goes back.
#[derive(Clone, Default, Eq)]
pub struct Wiped(Box<[u8]>);

impl PartialEq for Wiped {
    fn eq(&self, other: &Wiped) -> bool {
        is_equal(self, other)
    }
}

impl Wiped {
    pub fn new(len: usize) -> Wiped {
        Wiped(vec![0; len].into_boxed_slice())
    }

    /// The first `len` bytes.
    #[must_use]
    pub fn cut(self, len: usize) -> Wiped {
        match self.len() == len {
            true => self,
            false => Wiped::from(self.get(..len).unwrap_or_default()),
        }
    }
}

impl From<&[u8]> for Wiped {
    fn from(bytes: &[u8]) -> Wiped {
        Wiped(bytes.into())
    }
}

impl From<Vec<u8>> for Wiped {
    /// (A Vec with room behind its bytes moves: then the old bytes, including spare capacity, are wiped.)
    fn from(mut bytes: Vec<u8>) -> Wiped {
        if bytes.len() == bytes.capacity() {
            return Wiped(bytes.into_boxed_slice());
        }
        let out = Wiped::from(bytes.as_slice());
        wipe_vec(&mut bytes);
        out
    }
}

impl Deref for Wiped {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl DerefMut for Wiped {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl AsRef<[u8]> for Wiped {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// (The bytes are in no message.)
impl fmt::Debug for Wiped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Wiped({} bytes)", self.len())
    }
}

/// Whether two texts are the same, in a time that says nothing of their bytes.
pub fn is_equal(a: &[u8], b: &[u8]) -> bool {
    crate::ffi::memcmp_eq(a, b)
}

/// Zeros that no compiler leaves out (`OPENSSL_cleanse`).
pub fn wipe(bytes: &mut [u8]) {
    crate::ffi::cleanse(bytes);
}

/// Wipes every byte of `bytes`, including spare capacity beyond `len`, and clears it.
pub fn wipe_vec(bytes: &mut Vec<u8>) {
    let cap = bytes.capacity();
    if cap == 0 {
        return;
    }
    bytes.resize(cap, 0);
    wipe(bytes);
    bytes.clear();
}

/// Zeros 32-bit words via `OPENSSL_cleanse`.
pub fn wipe_u32(words: &mut [u32]) {
    crate::ffi::cleanse_u32(words);
}

/// Zeros 64-bit words via `OPENSSL_cleanse`.
pub fn wipe_u64(words: &mut [u64]) {
    crate::ffi::cleanse_u64(words);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipe_and_wipe_vec_clear_contents_and_spare_capacity() {
        let mut empty = [];
        wipe(&mut empty);

        let mut buf = [0xaa_u8; 32];
        wipe(&mut buf);
        assert_eq!(buf, [0u8; 32]);

        let mut w32 = [0xdead_beef_u32; 8];
        wipe_u32(&mut w32);
        assert_eq!(w32, [0u32; 8]);

        let mut w64 = [0x0123_4567_89ab_cdef_u64; 4];
        wipe_u64(&mut w64);
        assert_eq!(w64, [0u64; 4]);

        let mut v = Vec::with_capacity(64);
        v.extend_from_slice(&[0x55_u8; 64]);
        v.truncate(8);
        wipe_vec(&mut v);
        assert!(v.is_empty());
        assert_eq!(v.capacity(), 64);
        // Re-expanding within the same allocation observes the zeroed spare capacity.
        let cap = v.capacity();
        v.resize(cap, 0);
        assert!(v.iter().all(|&b| b == 0));

        // From<Vec<u8>> with spare capacity keeps exact contents and wipes the old buffer.
        let mut src = Vec::with_capacity(32);
        src.extend_from_slice(b"secret-key-bytes");
        let w = Wiped::from(src);
        assert_eq!(&*w, b"secret-key-bytes");
        assert_eq!(format!("{w:?}"), "Wiped(16 bytes)");
    }

    #[test]
    fn is_equal_handles_empty_equal_unequal_and_lengths() {
        assert!(is_equal(b"", b""));
        assert!(!is_equal(b"", b"a"));
        assert!(!is_equal(b"a", b""));
        assert!(!is_equal(b"abc", b"abcd"));
        for len in 0..72 {
            let a = vec![0x5a_u8; len];
            assert!(is_equal(&a, &a));
            for bit in 0..8 * len {
                let mut b = a.clone();
                b[bit / 8] ^= 1 << (bit % 8);
                assert!(!is_equal(&a, &b), "len={len} bit={bit}");
            }
        }
    }
}
