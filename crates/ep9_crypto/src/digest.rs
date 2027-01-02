//! The hash functions of `node:crypto`: a sum that goes on, over the block functions of the engine.
//!
//! ```text
//!  md5                   ffi/md.rs (aws-lc; no processor has instructions for it)
//!  md4, ripemd160, sm3   old_hashes.rs
//!  sha1                  ep9_platform::digest::sha1_blocks   ┐ the instructions of the processor,
//!  sha224, sha256        ep9_bytecode::sha256::run_blocks    ├ or portable Rust
//!  sha384, sha512, ..    ep9_platform::digest::sha512_blocks ┘ (on aarch64 ffi/md.rs)
//!  sha3, shake           keccak.rs
//!  blake2b512, blake2s256  blake2.rs (RFC 7693)
//! ```
//!
//! MD4, MD5 and SHA-1 are broken for security. They are here for the names of cache files and for old protocols, as
//! programs use them.

use ep9_bytecode::sha256;
use ep9_platform::digest::sha1_blocks;

use crate::blake2;
use crate::ffi::md::md5_blocks;
use crate::keccak::Sponge;
use crate::wiped::wipe;

/// A hash function; its number is in the state of a `Hash`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Alg {
    Md5,
    Sha1,
    Sha256,
    Sha224,
    Sha512,
    Sha384,
    Sha512_224,
    Sha512_256,
    Sha3_224,
    Sha3_256,
    Sha3_384,
    Sha3_512,
    Shake128,
    Shake256,
    Ripemd160,
    Md4,
    Md5Sha1,
    Blake2b512,
    Blake2s256,
    Sm3,
    /// SHA-256 cut to 192 bits.
    Sha256_192,
    /// The sponge with its first form of the last block, before SHA-3 had its own (Ethereum has it).
    Keccak224,
    Keccak256,
    Keccak384,
    Keccak512,
}

/// All of them: the place of each one is its number.
const ALL: [Alg; 25] = [
    Alg::Md5,
    Alg::Sha1,
    Alg::Sha256,
    Alg::Sha224,
    Alg::Sha512,
    Alg::Sha384,
    Alg::Sha512_224,
    Alg::Sha512_256,
    Alg::Sha3_224,
    Alg::Sha3_256,
    Alg::Sha3_384,
    Alg::Sha3_512,
    Alg::Shake128,
    Alg::Shake256,
    Alg::Ripemd160,
    Alg::Md4,
    Alg::Md5Sha1,
    Alg::Blake2b512,
    Alg::Blake2s256,
    Alg::Sm3,
    Alg::Sha256_192,
    Alg::Keccak224,
    Alg::Keccak256,
    Alg::Keccak384,
    Alg::Keccak512,
];

/// The words of a state.
#[derive(Clone, Copy)]
enum Words {
    /// Of 32 bits; md5 has 4 and sha1 has 5.
    Short([u32; 8]),
    Long([u64; 8]),
}

impl Words {
    fn wipe(&mut self) {
        match self {
            Words::Short(w) => crate::wiped::wipe_u32(w),
            Words::Long(w) => crate::wiped::wipe_u64(w),
        }
    }
}

/// The bytes that fill no block yet. (A sponge has no such bytes: its last 17 words of 64 bits are here.)
const TAIL: usize = 136;

/// The bytes of a saved state: the words, the count of bytes, the tail.
pub const STATE: usize = 64 + 8 + TAIL;

/// The longest digest.
pub const MAX_DIGEST: usize = 64;

impl Alg {
    /// The hash function with the number `id`.
    pub fn of_id(id: i32) -> Option<Alg> {
        ALL.get(usize::try_from(id).ok()?).copied()
    }

    /// The function with the name `name` in small letters: OpenSSL's names and its other names for them.
    pub fn of_name(name: &[u8]) -> Option<Alg> {
        if let Some(alg) = Alg::of_short(name) {
            return Some(alg);
        }
        Some(match name {
            b"sha-1" | b"rsa-sha1-2" | b"ssl3-sha1" => Alg::Sha1,
            b"sha-224" | b"sha2-224" => Alg::Sha224,
            b"sha-256" | b"sha2-256" => Alg::Sha256,
            b"sha-256/192" | b"sha2-256/192" => Alg::Sha256_192,
            b"sha-384" | b"sha2-384" => Alg::Sha384,
            b"sha-512" | b"sha2-512" => Alg::Sha512,
            b"sha512/224" | b"sha-512/224" | b"sha2-512/224" => Alg::Sha512_224,
            b"sha512/256" | b"sha-512/256" | b"sha2-512/256" => Alg::Sha512_256,
            b"shake-128" => Alg::Shake128,
            b"shake-256" => Alg::Shake256,
            b"ssl3-md5" => Alg::Md5,
            b"ripemd" | b"rmd160" | b"ripemd-160" | b"ripemd160withrsa" => Alg::Ripemd160,
            b"blake2b-512" => Alg::Blake2b512,
            b"blake2s-256" => Alg::Blake2s256,
            _ => {
                if let Some(name) = name.strip_prefix(b"id-rsassa-pkcs1-v1_5-with-") {
                    return Alg::of_short(name).filter(|alg| alg.is_sha3());
                }
                let short = name
                    .strip_prefix(b"rsa-")
                    .or_else(|| name.strip_suffix(b"withrsaencryption"))?;
                return match short {
                    b"sha512/224" => Some(Alg::Sha512_224),
                    b"sha512/256" => Some(Alg::Sha512_256),
                    _ => Alg::of_short(short).filter(|alg| alg.has_rsa_name()),
                };
            }
        })
    }

    /// The function with one of the short names.
    pub fn of_short(name: &[u8]) -> Option<Alg> {
        Some(match name {
            b"md5" => Alg::Md5,
            b"sha1" | b"dss1" => Alg::Sha1,
            b"sha256" => Alg::Sha256,
            b"sha224" => Alg::Sha224,
            b"sha512" => Alg::Sha512,
            b"sha384" => Alg::Sha384,
            b"sha512-224" => Alg::Sha512_224,
            b"sha512-256" => Alg::Sha512_256,
            b"sha3-224" => Alg::Sha3_224,
            b"sha3-256" => Alg::Sha3_256,
            b"sha3-384" => Alg::Sha3_384,
            b"sha3-512" => Alg::Sha3_512,
            b"shake128" => Alg::Shake128,
            b"shake256" => Alg::Shake256,
            b"ripemd160" => Alg::Ripemd160,
            b"md4" => Alg::Md4,
            b"md5-sha1" => Alg::Md5Sha1,
            b"blake2b512" => Alg::Blake2b512,
            b"blake2s256" => Alg::Blake2s256,
            b"sm3" => Alg::Sm3,
            b"sha256-192" => Alg::Sha256_192,
            b"keccak-224" => Alg::Keccak224,
            b"keccak-256" => Alg::Keccak256,
            b"keccak-384" => Alg::Keccak384,
            b"keccak-512" => Alg::Keccak512,
            _ => return None,
        })
    }

    /// The short name.
    pub fn name(self) -> &'static str {
        match self {
            Alg::Md5 => "md5",
            Alg::Sha1 => "sha1",
            Alg::Sha256 => "sha256",
            Alg::Sha224 => "sha224",
            Alg::Sha512 => "sha512",
            Alg::Sha384 => "sha384",
            Alg::Sha512_224 => "sha512-224",
            Alg::Sha512_256 => "sha512-256",
            Alg::Sha3_224 => "sha3-224",
            Alg::Sha3_256 => "sha3-256",
            Alg::Sha3_384 => "sha3-384",
            Alg::Sha3_512 => "sha3-512",
            Alg::Shake128 => "shake128",
            Alg::Shake256 => "shake256",
            Alg::Ripemd160 => "ripemd160",
            Alg::Md4 => "md4",
            Alg::Md5Sha1 => "md5-sha1",
            Alg::Blake2b512 => "blake2b512",
            Alg::Blake2s256 => "blake2s256",
            Alg::Sm3 => "sm3",
            Alg::Sha256_192 => "sha256-192",
            Alg::Keccak224 => "keccak-224",
            Alg::Keccak256 => "keccak-256",
            Alg::Keccak384 => "keccak-384",
            Alg::Keccak512 => "keccak-512",
        }
    }

    fn is_sha3(self) -> bool {
        matches!(
            self,
            Alg::Sha3_224 | Alg::Sha3_256 | Alg::Sha3_384 | Alg::Sha3_512
        )
    }

    /// The digest can have any length.
    pub fn is_xof(self) -> bool {
        matches!(self, Alg::Shake128 | Alg::Shake256)
    }

    fn is_keccak(self) -> bool {
        matches!(
            self,
            Alg::Keccak224 | Alg::Keccak256 | Alg::Keccak384 | Alg::Keccak512
        )
    }

    fn is_sponge(self) -> bool {
        self.is_sha3() || self.is_xof() || self.is_keccak()
    }

    /// The function has names like `RSA-SHA256` and `sha256WithRSAEncryption`.
    fn has_rsa_name(self) -> bool {
        !self.is_xof()
            && !self.is_keccak()
            && !matches!(
                self,
                Alg::Md4 | Alg::Md5Sha1 | Alg::Blake2b512 | Alg::Blake2s256 | Alg::Sha256_192
            )
    }

    /// The first state (RFC 1321, 3.3; FIPS 180-4, 5.3).
    fn start(self) -> Words {
        match self {
            Alg::Md5 | Alg::Sha1 | Alg::Md4 | Alg::Ripemd160 => Words::Short([
                0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0, 0, 0, 0,
            ]),
            Alg::Sha256 | Alg::Sha256_192 => Words::Short([
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ]),
            Alg::Sha224 => Words::Short([
                0xc1059ed8, 0x367cd507, 0x3070dd17, 0xf70e5939, 0xffc00b31, 0x68581511, 0x64f98fa7,
                0xbefa4fa4,
            ]),
            Alg::Sha512 => Words::Long([
                0x6a09e667f3bcc908,
                0xbb67ae8584caa73b,
                0x3c6ef372fe94f82b,
                0xa54ff53a5f1d36f1,
                0x510e527fade682d1,
                0x9b05688c2b3e6c1f,
                0x1f83d9abfb41bd6b,
                0x5be0cd19137e2179,
            ]),
            Alg::Sha384 => Words::Long([
                0xcbbb9d5dc1059ed8,
                0x629a292a367cd507,
                0x9159015a3070dd17,
                0x152fecd8f70e5939,
                0x67332667ffc00b31,
                0x8eb44a8768581511,
                0xdb0c2e0d64f98fa7,
                0x47b5481dbefa4fa4,
            ]),
            Alg::Sha512_224 => Words::Long([
                0x8c3d37c819544da2,
                0x73e1996689dcd4d6,
                0x1dfab7ae32ff9c82,
                0x679dd514582f9fcf,
                0x0f6d2b697bd44da8,
                0x77e36f7304c48942,
                0x3f9d85a86a1d36c8,
                0x1112e6ad91d692a1,
            ]),
            Alg::Sha512_256 => Words::Long([
                0x22312194fc2bf72c,
                0x9f555fa3c84c64c2,
                0x2393b86b6f53b151,
                0x963877195940eabd,
                0x96283ee2a88effe3,
                0xbe5e1e2553863992,
                0x2b0199fc2c85b8aa,
                0x0eb72ddc81c52ca2,
            ]),
            Alg::Sm3 => Words::Short(crate::old_hashes::SM3_START),
            Alg::Blake2b512 => Words::Long(blake2::B_START),
            Alg::Blake2s256 => Words::Short(blake2::S_START),
            // (the 4 words of md5 and the 5 of sha1, 2 in each place)
            Alg::Md5Sha1 => Words::Long([
                0xefcdab89_67452301,
                0x10325476_98badcfe,
                0xefcdab89_67452301,
                0x10325476_98badcfe,
                0xc3d2e1f0,
                0,
                0,
                0,
            ]),
            _ => Words::Long([0; 8]),
        }
    }

    /// The bytes of a digest.
    pub fn size(self) -> usize {
        match self {
            Alg::Md5 | Alg::Md4 | Alg::Shake128 => 16,
            Alg::Sha1 | Alg::Ripemd160 => 20,
            Alg::Sha256_192 => 24,
            Alg::Sha224 | Alg::Sha512_224 | Alg::Sha3_224 | Alg::Keccak224 => 28,
            Alg::Sha256 | Alg::Sha512_256 | Alg::Sha3_256 | Alg::Keccak256 => 32,
            Alg::Shake256 | Alg::Blake2s256 | Alg::Sm3 => 32,
            Alg::Md5Sha1 => 36,
            Alg::Sha384 | Alg::Sha3_384 | Alg::Keccak384 => 48,
            Alg::Sha512 | Alg::Sha3_512 | Alg::Blake2b512 | Alg::Keccak512 => 64,
        }
    }

    /// The bytes of a block.
    pub fn block(self) -> usize {
        match self {
            Alg::Sha384 | Alg::Sha512 | Alg::Sha512_224 | Alg::Sha512_256 | Alg::Blake2b512 => 128,
            Alg::Sha3_224 | Alg::Keccak224 => 144,
            Alg::Sha3_256 | Alg::Shake256 | Alg::Keccak256 => 136,
            Alg::Sha3_384 | Alg::Keccak384 => 104,
            Alg::Sha3_512 | Alg::Keccak512 => 72,
            Alg::Shake128 => 168,
            _ => 64,
        }
    }
}

/// A sum that goes on. The functions have the same frame: blocks, a 0x80, zeros and the count of
/// bits at the end.
#[derive(Clone)]
pub struct Sum {
    alg: Alg,
    words: Words,
    /// The bytes so far.
    count: u64,
    /// The first `count % block` of these wait for their block.
    tail: [u8; TAIL],
}

impl Sum {
    pub fn new(alg: Alg) -> Sum {
        Sum {
            alg,
            words: alg.start(),
            count: 0,
            tail: [0; TAIL],
        }
    }

    /// The compression function over the whole blocks of `data`; the rest of `data`.
    fn blocks<'a>(&mut self, data: &'a [u8]) -> &'a [u8] {
        run_blocks(self.alg, &mut self.words, data)
    }

    /// Its function.
    pub fn alg(&self) -> Alg {
        self.alg
    }

    /// (One copy: the engine is built so that each caller gets one.)
    #[inline(never)]
    pub fn update(&mut self, mut data: &[u8]) {
        if self.alg.is_sponge() {
            let mut sponge = self.sponge();
            sponge.absorb(data);
            return self.keep_sponge(&sponge);
        }
        if matches!(self.alg, Alg::Blake2b512 | Alg::Blake2s256) {
            return self.blake2(data, false);
        }
        let block = self.alg.block();
        let have = (self.count % block as u64) as usize;
        self.count = self.count.wrapping_add(data.len() as u64);
        if have != 0 {
            let room = self.tail.get_mut(have..block).unwrap_or_default();
            let n = room.len().min(data.len());
            let (now, rest) = data.split_at_checked(n).unwrap_or((data, &[]));
            for (to, from) in room.iter_mut().zip(now) {
                *to = *from;
            }
            if have + n < block {
                return;
            }
            let full = self.tail;
            self.blocks(full.get(..block).unwrap_or_default());
            data = rest;
        }
        let rest = self.blocks(data);
        for (to, from) in self.tail.iter_mut().zip(rest) {
            *to = *from;
        }
    }

    /// The sponge of SHA-3 and SHAKE: its first 8 words are the words of the state, the others are in the tail.
    fn sponge(&self) -> Sponge {
        let mut s = Sponge::new(self.alg.block(), 24);
        let words = match self.words {
            Words::Long(w) => w,
            Words::Short(_) => [0; 8],
        };
        let tail = self.tail.as_chunks::<8>().0.iter();
        let all = words
            .into_iter()
            .chain(tail.map(|b| u64::from_le_bytes(*b)));
        for (to, from) in s.lanes.iter_mut().zip(all) {
            *to = from;
        }
        s.at = self.count as usize;
        s
    }

    fn keep_sponge(&mut self, s: &Sponge) {
        let mut from = s.lanes.iter();
        if let Words::Long(w) = &mut self.words {
            for (to, from) in w.iter_mut().zip(&mut from) {
                *to = *from;
            }
        }
        for (to, from) in self.tail.as_chunks_mut::<8>().0.iter_mut().zip(from) {
            *to = from.to_le_bytes();
        }
        self.count = s.at as u64;
    }

    /// BLAKE2: the last block has a mark, so a full tail waits until there is one more byte.
    fn blake2(&mut self, mut data: &[u8], is_last: bool) {
        let block = self.alg.block();
        let mut have = match self.count {
            0 => 0,
            n => (n - 1) as usize % block + 1,
        };
        loop {
            let n = (block - have).min(data.len());
            let (now, rest) = data.split_at_checked(n).unwrap_or((data, &[]));
            if let Some(to) = self.tail.get_mut(have..have + n) {
                to.copy_from_slice(now);
            }
            self.count = self.count.wrapping_add(n as u64);
            have += n;
            data = rest;
            if data.is_empty() && !is_last {
                return;
            }
            if let Some(rest) = self.tail.get_mut(have..) {
                rest.fill(0);
            }
            match &mut self.words {
                Words::Long(w) => blake2::b_block(w, &self.tail, self.count, is_last),
                Words::Short(w) => blake2::s_block(w, &self.tail, self.count, is_last),
            }
            have = 0;
            if is_last {
                return;
            }
        }
    }

    /// The digest of a function with a length to choose, in `out`; of the others the first bytes.
    pub fn finish_into(self, out: &mut [u8]) {
        if self.alg.is_xof() {
            let mut s = self.sponge();
            s.close(0x1f);
            return s.squeeze(out);
        }
        let (bytes, _) = self.finish();
        for (to, from) in out.iter_mut().zip(bytes) {
            *to = from;
        }
    }

    /// The digest: the first [`Alg::size`] bytes, and that count.
    pub fn finish(mut self) -> ([u8; MAX_DIGEST], usize) {
        self.close()
    }

    /// The digest as a [`crate::wiped::Wiped`] buffer, wiping both the internal state and stack digest.
    pub fn finish_wiped(mut self) -> crate::wiped::Wiped {
        let (mut bytes, size) = self.close();
        self.wipe();
        let out = crate::wiped::Wiped::from(bytes.get(..size).unwrap_or_default());
        wipe(&mut bytes);
        out
    }

    /// Zeros in place of the state, which can come from a secret.
    pub fn wipe(&mut self) {
        self.words.wipe();
        wipe(&mut self.tail);
    }

    /// [`Sum::finish`]. The state has no use after it.
    pub(crate) fn close(&mut self) -> ([u8; MAX_DIGEST], usize) {
        if self.alg.is_sponge() {
            let mut out = [0u8; MAX_DIGEST];
            let mut s = self.sponge();
            s.close(match self.alg {
                alg if alg.is_xof() => 0x1f,
                alg if alg.is_keccak() => 1,
                _ => 6,
            });
            s.squeeze(out.get_mut(..self.alg.size()).unwrap_or_default());
            return (out, self.alg.size());
        }
        if matches!(self.alg, Alg::Blake2b512 | Alg::Blake2s256) {
            self.blake2(&[], true);
            return (self.bytes(), self.alg.size());
        }
        let bits = self.count.wrapping_mul(8);
        let block = self.alg.block();
        // The count of bits has 8 bytes, and 16 with blocks of 128 (the first 8 are 0 here).
        let count = block / 8;
        let have = (self.count % block as u64) as usize;
        // 0x80, then zeros up to the count at the end of a block.
        let used = if have + 1 + count <= block {
            block - have
        } else {
            2 * block - have
        };
        let mut end = [0u8; 256];
        if let Some(first) = end.first_mut() {
            *first = 0x80;
        }
        if let Some(last) = end.get_mut(used - 8..used) {
            last.copy_from_slice(&match self.alg {
                Alg::Md5 | Alg::Md4 | Alg::Ripemd160 => bits.to_le_bytes(),
                _ => bits.to_be_bytes(),
            });
        }
        if self.alg == Alg::Md5Sha1 {
            return self.finish_both(bits, used, &mut end);
        }
        self.update(end.get(..used).unwrap_or_default());
        (self.bytes(), self.alg.size())
    }

    /// md5-sha1: the 2 functions have the count of bits in another order.
    fn finish_both(
        &mut self,
        bits: u64,
        used: usize,
        end: &mut [u8; 256],
    ) -> ([u8; MAX_DIGEST], usize) {
        let mut out = [0u8; MAX_DIGEST];
        let mut other = self.clone();
        other.update(end.get(..used).unwrap_or_default());
        if let Some(last) = end.get_mut(used - 8..used) {
            last.copy_from_slice(&bits.to_le_bytes());
        }
        self.update(end.get(..used).unwrap_or_default());
        if let (Words::Long(md5), Words::Long(sha1)) = (self.words, other.words) {
            let md5 = halves(&md5).into_iter().take(4).map(u32::to_le_bytes);
            let sha1 = halves(&sha1).into_iter().skip(4).map(u32::to_be_bytes);
            for (to, from) in out.as_chunks_mut::<4>().0.iter_mut().zip(md5.chain(sha1)) {
                *to = from;
            }
        }
        (out, self.alg.size())
    }

    /// The words as bytes.
    fn bytes(&self) -> [u8; MAX_DIGEST] {
        let mut out = [0u8; MAX_DIGEST];
        match self.words {
            Words::Long(w) if self.alg == Alg::Blake2b512 => {
                for (to, w) in out.as_chunks_mut::<8>().0.iter_mut().zip(w) {
                    *to = w.to_le_bytes();
                }
            }
            Words::Long(w) => {
                for (to, w) in out.as_chunks_mut::<8>().0.iter_mut().zip(w) {
                    *to = w.to_be_bytes();
                }
            }
            Words::Short(w) => {
                for (to, w) in out.as_chunks_mut::<4>().0.iter_mut().zip(w) {
                    *to = match self.alg {
                        Alg::Md5 | Alg::Md4 | Alg::Ripemd160 | Alg::Blake2s256 => w.to_le_bytes(),
                        _ => w.to_be_bytes(),
                    };
                }
            }
        }
        out
    }

    #[inline(never)]
    pub fn save(&self) -> [u8; STATE] {
        let mut out = [0u8; STATE];
        let words = match self.words {
            Words::Long(w) => w,
            Words::Short(w) => w.map(u64::from),
        };
        let (numbers, tail) = out.split_at_mut(STATE - TAIL);
        let numbers = numbers.as_chunks_mut::<8>().0;
        for (to, w) in numbers
            .iter_mut()
            .zip(words.into_iter().chain([self.count]))
        {
            *to = w.to_le_bytes();
        }
        tail.copy_from_slice(&self.tail);
        out
    }

    /// The sum of [`Sum::save`]; `None` for a wrong length.
    pub fn load(alg: Alg, bytes: &[u8]) -> Option<Sum> {
        let bytes: &[u8; STATE] = bytes.try_into().ok()?;
        let (numbers, tail) = bytes.split_at_checked(STATE - TAIL)?;
        let mut from = numbers
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| u64::from_le_bytes(*b));
        let mut sum = Sum::new(alg);
        match &mut sum.words {
            Words::Long(w) => w.iter_mut().for_each(|w| *w = from.next().unwrap_or(0)),
            Words::Short(w) => {
                w.iter_mut()
                    .for_each(|w| *w = from.next().unwrap_or(0) as u32);
            }
        }
        sum.count = from.next()?;
        sum.tail = tail.try_into().ok()?;
        Some(sum)
    }
}

/// The compression function of SHA-512 over each block. On x86-64 our own code is 14% faster than that of aws-lc, which
/// has no form for AVX2; on aarch64 both use the instructions of the processor, and aws-lc orders them better.
#[inline]
fn sha512_blocks(words: &mut [u64; 8], blocks: &[[u8; 128]]) {
    #[cfg(target_arch = "aarch64")]
    crate::ffi::md::sha512_blocks(words, blocks);
    #[cfg(not(target_arch = "aarch64"))]
    ep9_platform::digest::sha512_blocks()(words, blocks);
}

/// The compression function over the whole blocks of `data`; the rest of `data`.
fn run_blocks<'a>(alg: Alg, words: &mut Words, data: &'a [u8]) -> &'a [u8] {
    match words {
        Words::Long(w) if alg == Alg::Md5Sha1 => {
            let (blocks, rest) = data.as_chunks::<64>();
            let mut all = halves(w);
            if let Some((md5, sha1)) = all.split_first_chunk_mut::<4>() {
                md5_blocks(md5, blocks);
                if let Some(w) = sha1.first_chunk_mut::<5>() {
                    sha1_blocks()(w, blocks);
                }
            }
            for (to, [low, high]) in w.iter_mut().zip(all.as_chunks::<2>().0) {
                *to = u64::from(*high) << 32 | u64::from(*low);
            }
            rest
        }
        Words::Long(w) => {
            let (blocks, rest) = data.as_chunks::<128>();
            sha512_blocks(w, blocks);
            rest
        }
        Words::Short(w) => {
            let (blocks, rest) = data.as_chunks::<64>();
            match alg {
                Alg::Md5 => {
                    if let Some(w) = w.first_chunk_mut::<4>() {
                        md5_blocks(w, blocks);
                    }
                }
                Alg::Md4 => crate::old_hashes::md4_blocks(w, blocks),
                Alg::Ripemd160 => crate::old_hashes::ripemd160_blocks(w, blocks),
                Alg::Sm3 => crate::old_hashes::sm3_blocks(w, blocks),
                Alg::Sha1 => {
                    if let Some(w) = w.first_chunk_mut::<5>() {
                        sha1_blocks()(w, blocks);
                    }
                }
                _ => sha256::run_blocks(w, blocks),
            }
            rest
        }
    }
}

/// The start of an HMAC: the state after the block of the key, for the inner and the outer sum.
#[derive(Clone)]
pub(crate) struct Chain {
    alg: Alg,
    inner: Words,
    outer: Words,
    /// A block with the last result in front, and the end of a message of one block and a digest.
    block: [u8; 128],
}

impl Drop for Chain {
    fn drop(&mut self) {
        self.inner.wipe();
        self.outer.wipe();
        wipe(&mut self.block);
    }
}

impl Chain {
    /// For the sums `inner` and `outer`, which have one block each. `None` for a sponge and for BLAKE2.
    pub(crate) fn new(inner: &Sum, outer: &Sum) -> Option<Chain> {
        let alg = inner.alg;
        if alg.is_sponge() || matches!(alg, Alg::Blake2b512 | Alg::Blake2s256 | Alg::Md5Sha1) {
            return None;
        }
        let mut block = [0u8; 128];
        *block.get_mut(alg.size())? = 0x80;
        let bits = 8 * (alg.block() + alg.size()) as u64;
        block
            .get_mut(alg.block() - 8..alg.block())?
            .copy_from_slice(&match alg {
                Alg::Md5 | Alg::Md4 | Alg::Ripemd160 => bits.to_le_bytes(),
                _ => bits.to_be_bytes(),
            });
        Some(Chain {
            alg,
            inner: inner.words,
            outer: outer.words,
            block,
        })
    }

    /// The HMAC of `value`, which has the size of a digest, `times` times one of the other. Each result goes into
    /// `all` by XOR.
    pub(crate) fn run(&mut self, value: &[u8], times: u32, all: &mut [u8]) {
        let (size, end) = (self.alg.size(), self.alg.block());
        if let Some(to) = self.block.get_mut(..size) {
            to.copy_from_slice(value.get(..size).unwrap_or_default());
        }
        let is_little = matches!(self.alg, Alg::Md5 | Alg::Md4 | Alg::Ripemd160);
        for _ in 0..times {
            for start in [self.inner, self.outer] {
                let mut words = start;
                run_blocks(
                    self.alg,
                    &mut words,
                    self.block.get(..end).unwrap_or_default(),
                );
                let to = self.block.get_mut(..size).unwrap_or_default();
                match words {
                    Words::Long(w) => {
                        let mut parts = to.chunks_mut(8);
                        for (to, w) in (&mut parts).zip(w) {
                            let w = w.to_be_bytes();
                            to.copy_from_slice(w.get(..to.len()).unwrap_or_default());
                        }
                    }
                    Words::Short(w) => {
                        for (to, w) in to.as_chunks_mut::<4>().0.iter_mut().zip(w) {
                            *to = if is_little {
                                w.to_le_bytes()
                            } else {
                                w.to_be_bytes()
                            };
                        }
                    }
                }
            }
            for (to, from) in all.iter_mut().zip(&self.block) {
                *to ^= from;
            }
        }
    }
}

/// The 2 halves of each word, the low one first.
fn halves(words: &[u64; 8]) -> [u32; 16] {
    let mut out = [0u32; 16];
    for (to, w) in out.as_chunks_mut::<2>().0.iter_mut().zip(words) {
        *to = [*w as u32, (*w >> 32) as u32];
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    fn end(sum: Sum) -> String {
        let (bytes, size) = sum.finish();
        sha256::to_hex(&bytes[..size])
    }

    fn hex(alg: Alg, data: &[u8]) -> String {
        let mut sum = Sum::new(alg);
        sum.update(data);
        end(sum)
    }

    /// The test values of RFC 1321 (A.5) and FIPS 180.
    #[test]
    fn known_sums() {
        let two = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        let long: &[u8] = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        for (alg, data, want) in [
            (Alg::Md5, &b""[..], "d41d8cd98f00b204e9800998ecf8427e"),
            (Alg::Md5, b"abc", "900150983cd24fb0d6963f7d28e17f72"),
            (
                Alg::Md5,
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
            (Alg::Sha1, b"", "da39a3ee5e6b4b0d3255bfef95601890afd80709"),
            (
                Alg::Sha1,
                b"abc",
                "a9993e364706816aba3e25717850c26c9cd0d89d",
            ),
            (Alg::Sha1, two, "84983e441c3bd26ebaae4aa1f95129e5e54670f1"),
            (
                Alg::Sha256,
                two,
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (
                Alg::Sha224,
                b"abc",
                "23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7",
            ),
            (
                Alg::Sha224,
                two,
                "75388b16512776cc5dba5da1fd890150b0c6455cb4f58b1952522525",
            ),
            (
                Alg::Sha384,
                b"abc",
                "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
            ),
            (
                Alg::Sha512,
                long,
                "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909",
            ),
        ] {
            assert_eq!(hex(alg, data), want, "{alg:?}");
        }
    }

    /// Each length around the block borders, cut at each place and saved there, gives the sum of
    /// the whole; sha256 gives the sum of `ep9_bytecode`.
    #[test]
    fn a_wiped_state_has_nothing_of_its_input() {
        for alg in [Alg::Sha256, Alg::Sha512, Alg::Sha3_256, Alg::Md5] {
            let mut sum = Sum::new(alg);
            sum.update(&[7; 200]);
            sum.wipe();
            let state = sum.save();
            assert!(state[..64].iter().chain(&state[72..]).all(|b| *b == 0));
        }
    }

    #[test]
    fn a_cut_or_a_saved_state_changes_nothing() {
        let data = (0..300u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect::<Vec<u8>>();
        for alg in ALL {
            for len in [
                0, 1, 55, 56, 57, 63, 64, 65, 111, 112, 113, 119, 120, 121, 127, 128, 129, 239,
                240, 256, 300,
            ] {
                let all = &data[..len];
                let want = hex(alg, all);
                if alg == Alg::Sha256 {
                    assert_eq!(want, sha256::to_hex(&sha256::sha256(all)));
                }
                for cut in 0..=len {
                    let (a, b) = all.split_at(cut);
                    let mut first = Sum::new(alg);
                    first.update(a);
                    let mut then = Sum::load(alg, &first.save()).unwrap();
                    then.update(b);
                    assert_eq!(end(then), want, "{alg:?} {len} {cut}");
                }
            }
        }
        assert!(Sum::load(Alg::Md5, &[0; STATE - 1]).is_none());
        assert!(Sum::load(Alg::Md5, &[0; STATE + 1]).is_none());
    }
}
