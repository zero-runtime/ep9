//! A map with a fixed hash function: the same program gives the same tables on every run, and the keys
//! are numbers of this crate and texts of the program, so no key is chosen to collide with others for
//! more than the time of one build.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

pub(crate) type Map<K, V> = HashMap<K, V, BuildHasherDefault<Mix>>;

/// Multiplies and folds each word.
#[derive(Clone, Copy, Default)]
pub(crate) struct Mix(u64);

impl Mix {
    fn add(&mut self, w: u64) {
        let x = u128::from(self.0 ^ w) * u128::from(0x9e37_79b9_7f4a_7c15_u64);
        self.0 = (x as u64) ^ ((x >> 64) as u64);
    }
}

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut w = [0u8; 8];
            w[..c.len()].copy_from_slice(c);
            // The length of the last piece is a part of it, so no two texts have one row of words.
            self.add(u64::from_le_bytes(w) ^ (c.len() as u64) << 61);
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.add(u64::from(v));
    }

    fn write_u32(&mut self, v: u32) {
        self.add(u64::from(v));
    }

    fn write_u64(&mut self, v: u64) {
        self.add(v);
    }

    fn write_usize(&mut self, v: usize) {
        self.add(v as u64);
    }
}
