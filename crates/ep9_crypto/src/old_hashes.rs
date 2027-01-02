//! MD4 (RFC 1320), RIPEMD-160 and SM3 (GB/T 32905): the block functions. The first 2 are old; NTLM and some formats of
//! keys still use them.

fn words(block: &[u8; 64]) -> [u32; 16] {
    let mut w = [0u32; 16];
    for (to, from) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *to = u32::from_le_bytes(*from);
    }
    w
}

/// MD4 over each block. The state is in the first 4 words.
pub(crate) fn md4_blocks(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    const ORDER: [[usize; 16]; 3] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15],
        [0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15],
    ];
    const TURNS: [[u32; 4]; 3] = [[3, 7, 11, 19], [3, 5, 9, 13], [3, 9, 11, 15]];
    const ADD: [u32; 3] = [0, 0x5a827999, 0x6ed9eba1];
    for block in blocks {
        let w = words(block);
        let [mut a, mut b, mut c, mut d, ..] = *state;
        for (round, ((order, turns), add)) in ORDER.iter().zip(TURNS).zip(ADD).enumerate() {
            for (i, turn) in order.iter().zip(turns.into_iter().cycle()) {
                let f = match round {
                    0 => (b & c) | (!b & d),
                    1 => (b & c) | (b & d) | (c & d),
                    _ => b ^ c ^ d,
                };
                let w = w.get(*i).copied().unwrap_or(0);
                let t = a.wrapping_add(f).wrapping_add(w).wrapping_add(add);
                (a, d, c, b) = (d, c, b, t.rotate_left(turn));
            }
        }
        for (to, from) in state.iter_mut().zip([a, b, c, d]) {
            *to = to.wrapping_add(from);
        }
    }
}

const LEFT: [u8; 80] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 7, 4, 13, 1, 10, 6, 15, 3, 12, 0, 9, 5,
    2, 14, 11, 8, 3, 10, 14, 4, 9, 15, 8, 1, 2, 7, 0, 6, 13, 11, 5, 12, 1, 9, 11, 10, 0, 8, 12, 4,
    13, 3, 7, 15, 14, 5, 6, 2, 4, 0, 5, 9, 7, 12, 2, 10, 14, 1, 3, 8, 11, 6, 15, 13,
];
const RIGHT: [u8; 80] = [
    5, 14, 7, 0, 9, 2, 11, 4, 13, 6, 15, 8, 1, 10, 3, 12, 6, 11, 3, 7, 0, 13, 5, 10, 14, 15, 8, 12,
    4, 9, 1, 2, 15, 5, 1, 3, 7, 14, 6, 9, 11, 8, 12, 2, 10, 0, 4, 13, 8, 6, 4, 1, 3, 11, 15, 0, 5,
    12, 2, 13, 9, 7, 10, 14, 12, 15, 10, 4, 1, 5, 8, 7, 6, 2, 13, 14, 0, 3, 9, 11,
];
const LEFT_TURNS: [u8; 80] = [
    11, 14, 15, 12, 5, 8, 7, 9, 11, 13, 14, 15, 6, 7, 9, 8, 7, 6, 8, 13, 11, 9, 7, 15, 7, 12, 15,
    9, 11, 7, 13, 12, 11, 13, 6, 7, 14, 9, 13, 15, 14, 8, 13, 6, 5, 12, 7, 5, 11, 12, 14, 15, 14,
    15, 9, 8, 9, 14, 5, 6, 8, 6, 5, 12, 9, 15, 5, 11, 6, 8, 13, 12, 5, 12, 13, 14, 11, 8, 5, 6,
];
const RIGHT_TURNS: [u8; 80] = [
    8, 9, 9, 11, 13, 15, 15, 5, 7, 7, 8, 11, 14, 14, 12, 6, 9, 13, 15, 7, 12, 8, 9, 11, 7, 7, 12,
    7, 6, 15, 13, 11, 9, 7, 15, 11, 8, 6, 6, 14, 12, 13, 5, 14, 13, 13, 7, 5, 15, 5, 8, 11, 14, 14,
    6, 14, 6, 9, 12, 9, 12, 5, 15, 8, 8, 5, 12, 9, 12, 5, 14, 6, 8, 13, 6, 5, 15, 13, 11, 11,
];

/// RIPEMD-160 over each block. The state is in the first 5 words.
pub(crate) fn ripemd160_blocks(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    const ADD: [[u32; 5]; 2] = [
        [0, 0x5a827999, 0x6ed9eba1, 0x8f1bbcdc, 0xa953fd4e],
        [0x50a28be6, 0x5c4dd124, 0x6d703ef3, 0x7a6d76e9, 0],
    ];
    let f = |round: usize, x: u32, y: u32, z: u32| match round {
        0 => x ^ y ^ z,
        1 => (x & y) | (!x & z),
        2 => (x | !y) ^ z,
        3 => (x & z) | (y & !z),
        _ => x ^ (y | !z),
    };
    for block in blocks {
        let w = words(block);
        let [h0, h1, h2, h3, h4, ..] = *state;
        let mut lines = [[h0, h1, h2, h3, h4]; 2];
        let tables = [(LEFT, LEFT_TURNS), (RIGHT, RIGHT_TURNS)];
        for (side, (line, (order, turns))) in lines.iter_mut().zip(tables).enumerate() {
            let [mut a, mut b, mut c, mut d, mut e] = *line;
            let add = ADD.get(side).copied().unwrap_or_default();
            for (step, (i, turn)) in order.into_iter().zip(turns).enumerate() {
                let round = step / 16;
                let of = if side == 0 { round } else { 4 - round };
                let t = a
                    .wrapping_add(f(of, b, c, d))
                    .wrapping_add(w.get(usize::from(i)).copied().unwrap_or(0))
                    .wrapping_add(add.get(round).copied().unwrap_or(0))
                    .rotate_left(u32::from(turn))
                    .wrapping_add(e);
                (a, e, d, c, b) = (e, d, c.rotate_left(10), b, t);
            }
            *line = [a, b, c, d, e];
        }
        let [l, r] = lines;
        let next = [
            h1.wrapping_add(l[2]).wrapping_add(r[3]),
            h2.wrapping_add(l[3]).wrapping_add(r[4]),
            h3.wrapping_add(l[4]).wrapping_add(r[0]),
            h4.wrapping_add(l[0]).wrapping_add(r[1]),
            h0.wrapping_add(l[1]).wrapping_add(r[2]),
        ];
        for (to, from) in state.iter_mut().zip(next) {
            *to = from;
        }
    }
}
/// The first state of SM3.
pub(crate) const SM3_START: [u32; 8] = [
    0x7380166f, 0x4914b2b9, 0x172442d7, 0xda8a0600, 0xa96f30bc, 0x163138aa, 0xe38dee4d, 0xb0fb0e4e,
];

/// SM3 over each block.
pub(crate) fn sm3_blocks(state: &mut [u32; 8], blocks: &[[u8; 64]]) {
    let p0 = |x: u32| x ^ x.rotate_left(9) ^ x.rotate_left(17);
    let p1 = |x: u32| x ^ x.rotate_left(15) ^ x.rotate_left(23);
    for block in blocks {
        // (the words of the last 16 rounds and of the 4 after this one)
        let mut w = [0u32; 68];
        for (to, from) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *to = u32::from_be_bytes(*from);
        }
        for i in 16..68 {
            let Some(&[w0, _, _, w3, _, _, _, w7, _, _, w10, _, _, w13, _, _]) =
                w.get(i - 16..).and_then(|w| w.first_chunk::<16>())
            else {
                break;
            };
            if let Some(to) = w.get_mut(i) {
                *to = p1(w0 ^ w7 ^ w13.rotate_left(15)) ^ w3.rotate_left(7) ^ w10;
            }
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for (i, (now, later)) in (0u32..64).zip(w.iter().zip(w.iter().skip(4))) {
            let t: u32 = if i < 16 { 0x79cc4519 } else { 0x7a879d8a };
            let ss1 = a
                .rotate_left(12)
                .wrapping_add(e)
                .wrapping_add(t.rotate_left(i % 32))
                .rotate_left(7);
            let ss2 = ss1 ^ a.rotate_left(12);
            let (ff, gg) = match i < 16 {
                true => (a ^ b ^ c, e ^ f ^ g),
                false => ((a & b) | (a & c) | (b & c), (e & f) | (!e & g)),
            };
            let tt1 = ff
                .wrapping_add(d)
                .wrapping_add(ss2)
                .wrapping_add(now ^ later);
            let tt2 = gg.wrapping_add(h).wrapping_add(ss1).wrapping_add(*now);
            (a, b, c, d) = (tt1, a, b.rotate_left(9), c);
            (e, f, g, h) = (p0(tt2), e, f.rotate_left(19), g);
        }
        for (to, from) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *to ^= from;
        }
    }
}
