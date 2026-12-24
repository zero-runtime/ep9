//! The hash of the tables of one compile: a rotate and a multiply for each word of the key.
//!
//! It has no random seed, and the order of a table is never read (rule L3 of the crate), so the same request
//! gives the same bytes. Every table has a bound on its entries. So a function that is made to give many
//! equal hashes costs a time with a bound too.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// A table.
pub type Table<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;

/// A set.
pub type Set<K> = HashSet<K, BuildHasherDefault<Quick>>;

/// The hash.
#[derive(Clone, Copy, Debug, Default)]
pub struct Quick(u64);

impl Quick {
    fn word(&mut self, x: u64) {
        self.0 = (self.0.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for Quick {
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.word(u64::from_le_bytes(word));
        }
    }

    fn write_u8(&mut self, x: u8) {
        self.word(u64::from(x));
    }

    fn write_u32(&mut self, x: u32) {
        self.word(u64::from(x));
    }

    fn write_u64(&mut self, x: u64) {
        self.word(x);
    }

    fn write_usize(&mut self, x: usize) {
        self.word(x as u64);
    }

    fn write_isize(&mut self, x: isize) {
        self.word(x as u64);
    }

    /// The high bits of the product are the good ones, and a table takes the low ones.
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}
