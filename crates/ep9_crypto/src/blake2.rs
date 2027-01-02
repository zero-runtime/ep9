//! The compression functions of BLAKE2b and BLAKE2s (RFC 7693), with no key.

const SIGMA: [[usize; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

const B_IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

const S_IV: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// The first state of BLAKE2b with 64 bytes of output: the constants, and the parameters in the first word.
pub(crate) const B_START: [u64; 8] = {
    let mut iv = B_IV;
    iv[0] ^= 0x0101_0040;
    iv
};

/// The first state of BLAKE2s with 32 bytes of output.
pub(crate) const S_START: [u32; 8] = {
    let mut iv = S_IV;
    iv[0] ^= 0x0101_0020;
    iv
};

macro_rules! compress {
    ($name:ident, $word:ty, $iv:ident, $rounds:literal, $bytes:literal, $turns:expr, $half:literal) => {
        /// One block: the first bytes of `tail`. `count`: the bytes so far, with those of this block.
        pub(crate) fn $name(h: &mut [$word; 8], tail: &[u8], count: u64, is_last: bool) {
            const TURNS: [u32; 4] = $turns;
            let mut m = [0 as $word; 16];
            for (to, from) in m.iter_mut().zip(tail.as_chunks::<$bytes>().0) {
                *to = <$word>::from_le_bytes(*from);
            }
            let word = |i: usize| m.get(i).copied().unwrap_or(0);
            let [v0, v1, v2, v3, v4, v5, v6, v7] = *h;
            let [v8, v9, v10, v11, v12, v13, v14, v15] = $iv;
            let (mut a, mut b) = ([v0, v1, v2, v3], [v4, v5, v6, v7]);
            let mut c = [v8, v9, v10, v11];
            let last = if is_last { <$word>::MAX } else { 0 };
            let mut d = [
                v12 ^ count as $word,
                v13 ^ (u128::from(count) >> $half) as $word,
                v14 ^ last,
                v15,
            ];
            let mix = |a: &mut [$word; 4],
                       b: &mut [$word; 4],
                       c: &mut [$word; 4],
                       d: &mut [$word; 4],
                       s: &[usize]| {
                let parts = a.iter_mut().zip(b).zip(c.iter_mut().zip(d));
                for (((a, b), (c, d)), pair) in parts.zip(s.as_chunks::<2>().0) {
                    *a = a.wrapping_add(*b).wrapping_add(word(pair[0]));
                    *d = (*d ^ *a).rotate_right(TURNS[0]);
                    *c = c.wrapping_add(*d);
                    *b = (*b ^ *c).rotate_right(TURNS[1]);
                    *a = a.wrapping_add(*b).wrapping_add(word(pair[1]));
                    *d = (*d ^ *a).rotate_right(TURNS[2]);
                    *c = c.wrapping_add(*d);
                    *b = (*b ^ *c).rotate_right(TURNS[3]);
                }
            };
            for s in SIGMA.iter().cycle().take($rounds) {
                let (columns, diagonals) = s.split_at(8);
                mix(&mut a, &mut b, &mut c, &mut d, columns);
                b.rotate_left(1);
                c.rotate_left(2);
                d.rotate_left(3);
                mix(&mut a, &mut b, &mut c, &mut d, diagonals);
                b.rotate_right(1);
                c.rotate_right(2);
                d.rotate_right(3);
            }
            let low = a.into_iter().chain(b);
            for (h, (low, high)) in h.iter_mut().zip(low.zip(c.into_iter().chain(d))) {
                *h ^= low ^ high;
            }
        }
    };
}

compress!(b_block, u64, B_IV, 12, 8, [32, 24, 16, 63], 64);
compress!(s_block, u32, S_IV, 10, 4, [16, 12, 8, 7], 32);
