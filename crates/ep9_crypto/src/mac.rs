//! HMAC (RFC 2104) over the hash functions of `digest.rs`.

use crate::digest::{Alg, Chain, MAX_DIGEST, Sum};
use crate::wiped::{Wiped, wipe};

/// An HMAC that goes on. Its states are as good as the key: they are wiped.
#[derive(Clone)]
pub struct Hmac {
    inner: Sum,
    outer: Sum,
}

impl Drop for Hmac {
    fn drop(&mut self) {
        self.inner.wipe();
        self.outer.wipe();
    }
}

/// The longest block of a hash function.
const MAX_BLOCK: usize = 168;

impl Hmac {
    /// `None` for a function whose digest has no fixed length.
    pub fn new(alg: Alg, key: &[u8]) -> Option<Hmac> {
        if alg.is_xof() {
            return None;
        }
        let mut block = [0u8; MAX_BLOCK];
        if key.len() > alg.block() {
            let mut sum = Sum::new(alg);
            sum.update(key);
            let (mut bytes, size) = sum.close();
            sum.wipe();
            let copied = block
                .get_mut(..size)
                .zip(bytes.get(..size))
                .map(|(to, from)| to.copy_from_slice(from));
            wipe(&mut bytes);
            copied?;
        } else {
            block.get_mut(..key.len())?.copy_from_slice(key);
        }
        let mut start = |with: u8| {
            block.iter_mut().for_each(|b| *b ^= with);
            let mut sum = Sum::new(alg);
            sum.update(block.get(..alg.block()).unwrap_or_default());
            sum
        };
        let inner = start(0x36);
        let outer = start(0x36 ^ 0x5c);
        wipe(&mut block);
        Some(Hmac { inner, outer })
    }

    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    /// The result: the first bytes, and their count.
    pub fn finish(mut self) -> ([u8; MAX_DIGEST], usize) {
        let (mut bytes, size) = self.inner.close();
        self.outer.update(bytes.get(..size).unwrap_or_default());
        wipe(&mut bytes);
        self.outer.close()
    }

    /// For PBKDF2.
    pub(crate) fn chain(&self) -> Option<Chain> {
        Chain::new(&self.inner, &self.outer)
    }
}

/// The HMAC of the parts `data`.
pub fn hmac(alg: Alg, key: &[u8], data: &[&[u8]]) -> Option<Wiped> {
    let mut mac = Hmac::new(alg, key)?;
    for part in data {
        mac.update(part);
    }
    let (mut bytes, size) = mac.finish();
    let out = Wiped::from(bytes.get(..size)?);
    wipe(&mut bytes);
    Some(out)
}
