//! The hash functions of `node:crypto`: a sum that goes on, over the block functions of the engine.
//! Plain Rust, no JS value.
//!
//! ```text
//!  md5              here (RFC 1321; no processor has instructions for it)
//!  sha1             ep9_platform::digest::sha1_blocks ┐ the instructions of the processor,
//!  sha224, sha256   ep9_bytecode::sha256::run_blocks  ├ or portable Rust
//!  sha384, sha512   ep9_platform::digest::sha512_blocks ┘
//! ```
//!
//! MD5 and SHA-1 are broken for security. They are here for the names of cache files, as programs
//! use them.

use ep9_bytecode::sha256;
use ep9_platform::digest::{sha1_blocks, sha512_blocks};

/// A hash function; its number is in the state of a `Hash`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Alg {
    Md5,
    Sha1,
    Sha256,
    Sha224,
    Sha512,
    Sha384,
}

/// The words of a state.
#[derive(Clone, Copy)]
enum Words {
    /// Of 32 bits; md5 has 4 and sha1 has 5.
    Short([u32; 8]),
    Long([u64; 8]),
}

/// The bytes of a saved state: the words, the count of bytes, the bytes that fill no block yet.
pub(super) const STATE: usize = 64 + 8 + 128;

/// The longest digest.
pub(super) const MAX_DIGEST: usize = 64;

impl Alg {
    /// The hash function with the number `id`.
    pub(super) fn of_id(id: i32) -> Option<Alg> {
        Some(match id {
            0 => Alg::Md5,
            1 => Alg::Sha1,
            2 => Alg::Sha256,
            3 => Alg::Sha224,
            4 => Alg::Sha512,
            5 => Alg::Sha384,
            _ => return None,
        })
    }

    /// The first state (RFC 1321, 3.3; FIPS 180-4, 5.3).
    fn start(self) -> Words {
        match self {
            Alg::Md5 | Alg::Sha1 => Words::Short([
                0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0, 0, 0, 0,
            ]),
            Alg::Sha256 => Words::Short([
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
        }
    }

    /// The bytes of a digest.
    pub(super) fn size(self) -> usize {
        match self {
            Alg::Md5 => 16,
            Alg::Sha1 => 20,
            Alg::Sha224 => 28,
            Alg::Sha256 => 32,
            Alg::Sha384 => 48,
            Alg::Sha512 => 64,
        }
    }

    /// The bytes of a block.
    fn block(self) -> usize {
        match self {
            Alg::Sha384 | Alg::Sha512 => 128,
            _ => 64,
        }
    }
}

/// A sum that goes on. The functions have the same frame: blocks, a 0x80, zeros and the count of
/// bits at the end.
#[derive(Clone)]
pub(super) struct Sum {
    alg: Alg,
    words: Words,
    /// The bytes so far.
    count: u64,
    /// The first `count % block` of these wait for their block.
    tail: [u8; 128],
}

impl Sum {
    pub(super) fn new(alg: Alg) -> Sum {
        Sum {
            alg,
            words: alg.start(),
            count: 0,
            tail: [0; 128],
        }
    }

    /// The compression function over the whole blocks of `data`; the rest of `data`.
    fn blocks<'a>(&mut self, data: &'a [u8]) -> &'a [u8] {
        match &mut self.words {
            Words::Long(w) => {
                let (blocks, rest) = data.as_chunks::<128>();
                sha512_blocks()(w, blocks);
                rest
            }
            Words::Short(w) => {
                let (blocks, rest) = data.as_chunks::<64>();
                match self.alg {
                    Alg::Md5 => md5_blocks(w, blocks),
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

    /// (One copy: the engine is built so that each caller gets one.)
    #[inline(never)]
    pub(super) fn update(&mut self, mut data: &[u8]) {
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

    /// The digest: the first [`Alg::size`] bytes, and that count.
    pub(super) fn finish(mut self) -> ([u8; MAX_DIGEST], usize) {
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
                Alg::Md5 => bits.to_le_bytes(),
                _ => bits.to_be_bytes(),
            });
        }
        self.update(end.get(..used).unwrap_or_default());
        let mut out = [0u8; MAX_DIGEST];
        match self.words {
            Words::Long(w) => {
                for (to, w) in out.as_chunks_mut::<8>().0.iter_mut().zip(w) {
                    *to = w.to_be_bytes();
                }
            }
            Words::Short(w) => {
                for (to, w) in out.as_chunks_mut::<4>().0.iter_mut().zip(w) {
                    *to = match self.alg {
                        Alg::Md5 => w.to_le_bytes(),
                        _ => w.to_be_bytes(),
                    };
                }
            }
        }
        (out, self.alg.size())
    }

    #[inline(never)]
    pub(super) fn save(&self) -> [u8; STATE] {
        let mut out = [0u8; STATE];
        let words = match self.words {
            Words::Long(w) => w,
            Words::Short(w) => w.map(u64::from),
        };
        let (numbers, tail) = out.split_at_mut(STATE - 128);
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
    pub(super) fn load(alg: Alg, bytes: &[u8]) -> Option<Sum> {
        let bytes: &[u8; STATE] = bytes.try_into().ok()?;
        let (numbers, tail) = bytes.split_at_checked(STATE - 128)?;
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

/// MD5 over each block (RFC 1321, 3.4): the 64 steps in a line, so no word moves from one name to
/// the next. The constants are `floor(2^32 * abs(sin(i + 1)))`.
fn md5_blocks(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    macro_rules! step {
        ($f:expr, $a:ident, $b:ident, $word:ident, $add:literal, $turn:literal) => {
            $a = $a
                .wrapping_add($f)
                .wrapping_add($word)
                .wrapping_add($add)
                .rotate_left($turn)
                .wrapping_add($b);
        };
    }
    // The 4 functions of the rounds.
    macro_rules! f {
        ($a:ident $b:ident $c:ident $d:ident $w:ident $t:literal $s:literal) => {
            step!($d ^ ($b & ($c ^ $d)), $a, $b, $w, $t, $s)
        };
    }
    macro_rules! g {
        ($a:ident $b:ident $c:ident $d:ident $w:ident $t:literal $s:literal) => {
            step!(($d & $b).wrapping_add(!$d & $c), $a, $b, $w, $t, $s)
        };
    }
    macro_rules! h {
        ($a:ident $b:ident $c:ident $d:ident $w:ident $t:literal $s:literal) => {
            step!($b ^ $c ^ $d, $a, $b, $w, $t, $s)
        };
    }
    macro_rules! i {
        ($a:ident $b:ident $c:ident $d:ident $w:ident $t:literal $s:literal) => {
            step!($c ^ ($b | !$d), $a, $b, $w, $t, $s)
        };
    }
    for block in blocks {
        let mut w = [0u32; 16];
        for (to, from) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *to = u32::from_le_bytes(*from);
        }
        let [
            w0,
            w1,
            w2,
            w3,
            w4,
            w5,
            w6,
            w7,
            w8,
            w9,
            w10,
            w11,
            w12,
            w13,
            w14,
            w15,
        ] = w;
        let [mut a, mut b, mut c, mut d, ..] = *state;
        f!(a b c d w0 0xd76aa478 7);
        f!(d a b c w1 0xe8c7b756 12);
        f!(c d a b w2 0x242070db 17);
        f!(b c d a w3 0xc1bdceee 22);
        f!(a b c d w4 0xf57c0faf 7);
        f!(d a b c w5 0x4787c62a 12);
        f!(c d a b w6 0xa8304613 17);
        f!(b c d a w7 0xfd469501 22);
        f!(a b c d w8 0x698098d8 7);
        f!(d a b c w9 0x8b44f7af 12);
        f!(c d a b w10 0xffff5bb1 17);
        f!(b c d a w11 0x895cd7be 22);
        f!(a b c d w12 0x6b901122 7);
        f!(d a b c w13 0xfd987193 12);
        f!(c d a b w14 0xa679438e 17);
        f!(b c d a w15 0x49b40821 22);
        g!(a b c d w1 0xf61e2562 5);
        g!(d a b c w6 0xc040b340 9);
        g!(c d a b w11 0x265e5a51 14);
        g!(b c d a w0 0xe9b6c7aa 20);
        g!(a b c d w5 0xd62f105d 5);
        g!(d a b c w10 0x02441453 9);
        g!(c d a b w15 0xd8a1e681 14);
        g!(b c d a w4 0xe7d3fbc8 20);
        g!(a b c d w9 0x21e1cde6 5);
        g!(d a b c w14 0xc33707d6 9);
        g!(c d a b w3 0xf4d50d87 14);
        g!(b c d a w8 0x455a14ed 20);
        g!(a b c d w13 0xa9e3e905 5);
        g!(d a b c w2 0xfcefa3f8 9);
        g!(c d a b w7 0x676f02d9 14);
        g!(b c d a w12 0x8d2a4c8a 20);
        h!(a b c d w5 0xfffa3942 4);
        h!(d a b c w8 0x8771f681 11);
        h!(c d a b w11 0x6d9d6122 16);
        h!(b c d a w14 0xfde5380c 23);
        h!(a b c d w1 0xa4beea44 4);
        h!(d a b c w4 0x4bdecfa9 11);
        h!(c d a b w7 0xf6bb4b60 16);
        h!(b c d a w10 0xbebfbc70 23);
        h!(a b c d w13 0x289b7ec6 4);
        h!(d a b c w0 0xeaa127fa 11);
        h!(c d a b w3 0xd4ef3085 16);
        h!(b c d a w6 0x04881d05 23);
        h!(a b c d w9 0xd9d4d039 4);
        h!(d a b c w12 0xe6db99e5 11);
        h!(c d a b w15 0x1fa27cf8 16);
        h!(b c d a w2 0xc4ac5665 23);
        i!(a b c d w0 0xf4292244 6);
        i!(d a b c w7 0x432aff97 10);
        i!(c d a b w14 0xab9423a7 15);
        i!(b c d a w5 0xfc93a039 21);
        i!(a b c d w12 0x655b59c3 6);
        i!(d a b c w3 0x8f0ccc92 10);
        i!(c d a b w10 0xffeff47d 15);
        i!(b c d a w1 0x85845dd1 21);
        i!(a b c d w8 0x6fa87e4f 6);
        i!(d a b c w15 0xfe2ce6e0 10);
        i!(c d a b w6 0xa3014314 15);
        i!(b c d a w13 0x4e0811a1 21);
        i!(a b c d w4 0xf7537e82 6);
        i!(d a b c w11 0xbd3af235 10);
        i!(c d a b w2 0x2ad7d2bb 15);
        i!(b c d a w9 0xeb86d391 21);
        for (to, from) in state.iter_mut().zip([a, b, c, d]) {
            *to = to.wrapping_add(from);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    const ALL: [Alg; 6] = [
        Alg::Md5,
        Alg::Sha1,
        Alg::Sha256,
        Alg::Sha224,
        Alg::Sha512,
        Alg::Sha384,
    ];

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
