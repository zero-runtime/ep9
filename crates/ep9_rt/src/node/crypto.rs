//! `node:crypto` (M4 exit 3: what prettier and tsc call): `createHash` and `Hash` with sha256, sha1
//! and md5. `lib/crypto.js` is a port of node's class (MIT).
//!
//! ```text
//!  hash.update(data) ─► lib/crypto.js keeps a copy of the bytes
//!     above 1 MiB of kept bytes, or at 1,024 pieces
//!                    ─► n.fold(id, state, chunks): the state after them (104 bytes)
//!  hash.digest()     ─► n.digest(id, state, chunks) ─► the digest, a Buffer
//! ```
//!
//! With no folded state, sha256 runs on the body of `ep9_bytecode::sha256`, which uses the
//! instructions of the processor (the sums of small texts: the usual case). After a fold it runs
//! on the scalar body, because that type cannot give or take a state.
//!
//! MD5 and SHA-1 are broken for security. They are here for the names of cache files, as programs
//! use them.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_bytecode::sha256::{self, Sha256};
use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::{buffer, event_target, host_load, k_of, object_of, run_lib};
use crate::web::buffer_source;

/// The bytes of a saved state: 8 words, the count of bytes, the bytes that fill no block yet.
const STATE: usize = 32 + 8 + 64;

/// Makes the exports of `node:crypto`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 4] = [
        ("errors", 0, event_target::host_errors),
        ("load", 1, host_load),
        ("fold", 3, host_fold),
        ("digest", 3, host_digest),
    ];
    let n = object_of(cx, &table, k.into())?;
    let f = run_lib(cx, "node:crypto", include_str!("lib/crypto.js"))?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// A hash function; `lib/crypto.js` gives its number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Alg {
    Md5,
    Sha1,
    Sha256,
}

impl Alg {
    fn of<'s>(cx: &mut Cx<'s>, id: Local<'s>) -> JsResult<Alg> {
        match id.as_int32() {
            Some(0) => Ok(Alg::Md5),
            Some(1) => Ok(Alg::Sha1),
            Some(2) => Ok(Alg::Sha256),
            _ => Err(cx.throw_type_error("ep9_rt: no hash function with this number")),
        }
    }

    /// The first state, and how many of its words the digest has.
    fn start(self) -> ([u32; 8], usize) {
        match self {
            Alg::Md5 => (
                [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0, 0, 0, 0],
                4,
            ),
            Alg::Sha1 => (
                [
                    0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0, 0, 0, 0,
                ],
                5,
            ),
            Alg::Sha256 => (
                [
                    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
                    0x1f83d9ab, 0x5be0cd19,
                ],
                8,
            ),
        }
    }

    fn blocks(self, state: &mut [u32; 8], blocks: &[[u8; 64]]) {
        match self {
            Alg::Md5 => blocks.iter().for_each(|b| md5_block(state, b)),
            Alg::Sha1 => blocks.iter().for_each(|b| sha1_block(state, b)),
            Alg::Sha256 => sha256::scalar_blocks(state, blocks),
        }
    }
}

/// A sum that goes on: the 3 functions have the same frame (blocks of 64 bytes, a 0x80, zeros and
/// the count of bits at the end).
#[derive(Clone)]
struct Sum {
    alg: Alg,
    state: [u32; 8],
    /// The bytes so far.
    count: u64,
    /// The first `count % 64` of these wait for their block.
    tail: [u8; 64],
}

impl Sum {
    fn new(alg: Alg) -> Sum {
        Sum {
            alg,
            state: alg.start().0,
            count: 0,
            tail: [0; 64],
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        let have = (self.count % 64) as usize;
        self.count = self.count.wrapping_add(data.len() as u64);
        if have != 0 {
            let room = self.tail.get_mut(have..).unwrap_or_default();
            let n = room.len().min(data.len());
            let (now, rest) = data.split_at_checked(n).unwrap_or((data, &[]));
            for (to, from) in room.iter_mut().zip(now) {
                *to = *from;
            }
            if have + n < 64 {
                return;
            }
            let block = self.tail;
            self.alg.blocks(&mut self.state, &[block]);
            data = rest;
        }
        let (blocks, rest) = data.as_chunks::<64>();
        self.alg.blocks(&mut self.state, blocks);
        for (to, from) in self.tail.iter_mut().zip(rest) {
            *to = *from;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        let bits = self.count.wrapping_mul(8);
        let have = (self.count % 64) as usize;
        // 0x80, then zeros up to 8 bytes before the end of a block.
        let zeros = if have < 56 { 55 - have } else { 119 - have };
        let mut end: Vec<u8> = Vec::with_capacity(72);
        end.push(0x80);
        end.resize(1 + zeros, 0);
        end.extend_from_slice(&match self.alg {
            Alg::Md5 => bits.to_le_bytes(),
            _ => bits.to_be_bytes(),
        });
        self.update(&end);
        let words = self.alg.start().1;
        let bytes = self.state.iter().take(words).flat_map(|w| match self.alg {
            Alg::Md5 => w.to_le_bytes(),
            _ => w.to_be_bytes(),
        });
        bytes.collect::<Vec<u8>>()
    }

    fn save(&self) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::with_capacity(STATE);
        for w in self.state {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&self.tail);
        out
    }

    /// The sum of [`Sum::save`]; `None` for a wrong length.
    fn load(alg: Alg, bytes: &[u8]) -> Option<Sum> {
        let (state, rest) = bytes.split_at_checked(32)?;
        let (count, tail) = rest.split_at_checked(8)?;
        let mut sum = Sum::new(alg);
        let (words, _) = state.as_chunks::<4>();
        for (to, from) in sum.state.iter_mut().zip(words) {
            *to = u32::from_le_bytes(*from);
        }
        sum.count = u64::from_le_bytes(count.try_into().ok()?);
        sum.tail = tail.try_into().ok()?;
        Some(sum)
    }
}

/// The 16 words of a block.
fn words(block: &[u8; 64], of: fn([u8; 4]) -> u32) -> [u32; 16] {
    let mut w = [0u32; 16];
    let (bytes, _) = block.as_chunks::<4>();
    for (to, from) in w.iter_mut().zip(bytes) {
        *to = of(*from);
    }
    w
}

/// `floor(2^32 * abs(sin(i + 1)))` (RFC 1321, 3.4).
const MD5_ADD: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

/// The turns of the 4 rounds.
const MD5_TURN: [[u32; 4]; 4] = [
    [7, 12, 17, 22],
    [5, 9, 14, 20],
    [4, 11, 16, 23],
    [6, 10, 15, 21],
];

/// One block of MD5 (RFC 1321, 3.4).
fn md5_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let w = words(block, u32::from_le_bytes);
    let word = |i: usize| w.get(i & 15).copied().unwrap_or(0);
    let [mut a, mut b, mut c, mut d, ..] = *state;
    let turns = MD5_TURN
        .iter()
        .flat_map(|t| std::iter::repeat_n(t, 4).flatten());
    for (i, (add, turn)) in MD5_ADD.iter().zip(turns).enumerate() {
        let (f, m) = match i / 16 {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), 5 * i + 1),
            2 => (b ^ c ^ d, 3 * i + 5),
            _ => (c ^ (b | !d), 7 * i),
        };
        let sum = a
            .wrapping_add(f)
            .wrapping_add(*add)
            .wrapping_add(word(m))
            .rotate_left(*turn);
        (a, d, c, b) = (d, c, b, b.wrapping_add(sum));
    }
    for (to, from) in state.iter_mut().zip([a, b, c, d]) {
        *to = to.wrapping_add(from);
    }
}

/// One block of SHA-1 (FIPS 180-4, 6.1.2), with the 16-word form of the schedule.
fn sha1_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = words(block, u32::from_be_bytes);
    let [mut a, mut b, mut c, mut d, mut e, ..] = *state;
    for i in 0..80usize {
        let at = |j: usize| w.get((i + j) & 15).copied().unwrap_or(0);
        let word = match i {
            0..16 => at(0),
            _ => (at(13) ^ at(8) ^ at(2) ^ at(0)).rotate_left(1),
        };
        if let Some(slot) = w.get_mut(i & 15) {
            *slot = word;
        }
        let (f, add) = match i / 20 {
            0 => ((b & c) | (!b & d), 0x5a827999),
            1 => (b ^ c ^ d, 0x6ed9eba1),
            2 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
            _ => (b ^ c ^ d, 0xca62c1d6u32),
        };
        let sum = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(add)
            .wrapping_add(word);
        (e, d, c, b, a) = (d, c, b.rotate_left(30), a, sum);
    }
    for (to, from) in state.iter_mut().zip([a, b, c, d, e]) {
        *to = to.wrapping_add(from);
    }
}

/// The bytes that one read of a chunk takes.
const PIECE: u64 = 1 << 16;

/// Gives `f` the bytes of each view of the Array `chunks`, in order.
fn each_piece<'s>(cx: &mut Cx<'s>, chunks: Local<'s>, mut f: impl FnMut(&[u8])) -> JsResult<()> {
    let n = cx.get_v(chunks, "length")?.as_number().unwrap_or(0.0) as u64;
    let mut bytes: Vec<u8> = Vec::new();
    for i in 0..n {
        let chunk = match chunks.as_object() {
            Some(o) => cx.get_index(o, i)?,
            None => Local::undefined(),
        };
        let Some((buffer, start, len)) = buffer_source(cx, chunk)? else {
            continue;
        };
        let mut at = 0;
        while at < len {
            let count = (len - at).min(PIECE);
            bytes.clear();
            cx.read_buffer_bytes(buffer, start + at, count, &mut bytes)?;
            f(&bytes);
            at += count;
        }
    }
    Ok(())
}

/// The sum that goes on from the saved `state` (undefined: from the start).
fn sum_of<'s>(cx: &mut Cx<'s>, alg: Alg, state: Local<'s>) -> JsResult<Sum> {
    let Some((buffer, start, len)) = buffer_source(cx, state)? else {
        return Ok(Sum::new(alg));
    };
    let mut bytes: Vec<u8> = Vec::new();
    cx.read_buffer_bytes(buffer, start, len, &mut bytes)?;
    match Sum::load(alg, &bytes) {
        Some(sum) => Ok(sum),
        None => Err(cx.throw_type_error("ep9_rt: this is not the state of a hash")),
    }
}

/// `n.fold(id, state, chunks)`: the state after the chunks, a new Buffer.
fn host_fold<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let alg = Alg::of(cx, args.get(0))?;
    let mut sum = sum_of(cx, alg, args.get(1))?;
    each_piece(cx, args.get(2), |b| sum.update(b))?;
    buffer::new_buffer(cx, k, &sum.save())
}

/// `n.digest(id, state, chunks)`: the digest after the chunks, a new Buffer.
fn host_digest<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let alg = Alg::of(cx, args.get(0))?;
    let state = args.get(1);
    if alg == Alg::Sha256 && state.is_undefined() {
        let mut sum = Sha256::new();
        each_piece(cx, args.get(2), |b| sum.update(b))?;
        return buffer::new_buffer(cx, k, &sum.finish());
    }
    let mut sum = sum_of(cx, alg, state)?;
    each_piece(cx, args.get(2), |b| sum.update(b))?;
    buffer::new_buffer(cx, k, &sum.finish())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn hex(alg: Alg, data: &[u8]) -> String {
        let mut sum = Sum::new(alg);
        sum.update(data);
        sha256::to_hex(&sum.finish())
    }

    /// The test values of RFC 1321 (A.5) and FIPS 180.
    #[test]
    fn known_sums() {
        assert_eq!(hex(Alg::Md5, b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(Alg::Md5, b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            hex(
                Alg::Md5,
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"
            ),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
        let two = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(
            hex(Alg::Sha1, b""),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            hex(Alg::Sha1, b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(Alg::Sha1, two),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        assert_eq!(
            hex(Alg::Sha256, two),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    /// Each length around the block borders, cut at each place and saved there, gives the sum of
    /// the whole; sha256 gives the sum of `ep9_bytecode`.
    #[test]
    fn a_cut_or_a_saved_state_changes_nothing() {
        let data = (0..200u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect::<Vec<u8>>();
        for alg in [Alg::Md5, Alg::Sha1, Alg::Sha256] {
            for len in [
                0, 1, 55, 56, 57, 63, 64, 65, 119, 120, 121, 127, 128, 129, 200,
            ] {
                let all = data.get(..len).unwrap();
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
                    assert_eq!(sha256::to_hex(&then.finish()), want, "{alg:?} {len} {cut}");
                }
            }
        }
        assert!(Sum::load(Alg::Md5, &[0; STATE - 1]).is_none());
        assert!(Sum::load(Alg::Md5, &[0; STATE + 1]).is_none());
    }
}
