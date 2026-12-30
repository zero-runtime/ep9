//! Portable scalar `fill_block` / `fill_segment` — the reference behaviour every
//! SIMD backend must reproduce bit for bit.

use super::super::block::{Block, Instance, Position};
use super::super::params::{ADDRESSES_IN_BLOCK, QWORDS_IN_BLOCK};

/// `ADDRESSES_IN_BLOCK` as a `u32`, for the `i % 128` in `fill_segment`.
const ADDRESSES_IN_BLOCK_U32: u32 = ADDRESSES_IN_BLOCK as u32;

/// `fBlaMka(x, y) = x + y + 2 * lo32(x) * lo32(y)` modulo 2^64.
#[inline(always)]
#[must_use]
pub(super) const fn f_blamka(x: u64, y: u64) -> u64 {
    const M: u64 = 0xFFFF_FFFF;
    let xy = (x & M).wrapping_mul(y & M);
    x.wrapping_add(y).wrapping_add(xy.wrapping_mul(2))
}

/// The BLAMKA `G` quarter-round on four values, returning `(a, b, c, d)`.
#[inline(always)]
#[must_use]
pub(super) const fn g_values(
    mut a: u64,
    mut b: u64,
    mut c: u64,
    mut d: u64,
) -> (u64, u64, u64, u64) {
    a = f_blamka(a, b);
    d = (d ^ a).rotate_right(32);
    c = f_blamka(c, d);
    b = (b ^ c).rotate_right(24);
    a = f_blamka(a, b);
    d = (d ^ a).rotate_right(16);
    c = f_blamka(c, d);
    b = (b ^ c).rotate_right(63);
    (a, b, c, d)
}

/// In-place `G` quarter-round.
#[cfg(test)]
#[inline(always)]
#[cfg(test)]
pub(super) fn g(a: &mut u64, b: &mut u64, c: &mut u64, d: &mut u64) {
    let (na, nb, nc, nd) = g_values(*a, *b, *c, *d);
    *a = na;
    *b = nb;
    *c = nc;
    *d = nd;
}

#[inline(always)]
fn g_at(v: &mut [u64; 16], ia: usize, ib: usize, ic: usize, id: usize) {
    let (a, b, c, d) = g_values(v[ia], v[ib], v[ic], v[id]);
    v[ia] = a;
    v[ib] = b;
    v[ic] = c;
    v[id] = d;
}

/// `BLAKE2_ROUND_NOMSG` over 16 words: four column `G`s then four diagonal `G`s.
#[inline(always)]
pub(super) fn blake2_round_nomsg(v: &mut [u64; 16]) {
    g_at(v, 0, 4, 8, 12);
    g_at(v, 1, 5, 9, 13);
    g_at(v, 2, 6, 10, 14);
    g_at(v, 3, 7, 11, 15);
    g_at(v, 0, 5, 10, 15);
    g_at(v, 1, 6, 11, 12);
    g_at(v, 2, 7, 8, 13);
    g_at(v, 3, 4, 9, 14);
}

/// Compress `prev_block` and `ref_block` into `next_block`, optionally XORing the
/// previous contents of `next_block`.
#[inline]
pub(super) fn fill_block(
    prev_block: &Block,
    ref_block: &Block,
    next_block: &mut Block,
    with_xor: bool,
) {
    let mut block_r = *ref_block;
    for i in 0..QWORDS_IN_BLOCK {
        block_r.0[i] ^= prev_block.0[i];
    }

    let mut block_tmp = block_r;
    if with_xor {
        for i in 0..QWORDS_IN_BLOCK {
            block_tmp.0[i] ^= next_block.0[i];
        }
    }

    let (columns, rest) = block_r.0.as_chunks_mut::<16>();
    debug_assert!(rest.is_empty());
    for column in columns {
        blake2_round_nomsg(column);
    }

    let mut v = [0u64; 16];
    for i in 0..8 {
        let base = 2 * i;
        for j in 0..8 {
            v[2 * j] = block_r.0[base + 16 * j];
            v[2 * j + 1] = block_r.0[base + 16 * j + 1];
        }
        blake2_round_nomsg(&mut v);
        for j in 0..8 {
            block_r.0[base + 16 * j] = v[2 * j];
            block_r.0[base + 16 * j + 1] = v[2 * j + 1];
        }
    }

    for i in 0..QWORDS_IN_BLOCK {
        next_block.0[i] = block_tmp.0[i] ^ block_r.0[i];
    }
}

/// Generate the next 128 pseudo-random addresses for Argon2i / Argon2id.
pub(super) fn next_addresses(address_block: &mut Block, input_block: &mut Block) {
    input_block.0[6] = input_block.0[6].wrapping_add(1);
    fill_block(&Block::ZERO, input_block, address_block, false);
    let seed = *address_block;
    fill_block(&Block::ZERO, &seed, address_block, false);
}

/// Scalar `fill_segment()`.
///
/// # Safety
///
/// See [`super::FillSegmentFn`]: `instance`'s arena must be valid for
/// `instance.memory_len()` blocks, `position` must be in range, and no other
/// thread may be writing this segment.
pub(super) unsafe fn fill_segment(instance: &Instance, mut position: Position) {
    if instance.lane_length == 0 || instance.lanes == 0 {
        return;
    }

    let data_independent_addressing = instance.data_independent_addressing(&position);
    let with_xor = instance.with_xor(position.pass);

    let mut address_block = Block::ZERO;
    let mut input_block = if data_independent_addressing {
        instance.address_input_block(&position)
    } else {
        Block::ZERO
    };

    let mut starting_index: u32 = 0;
    if position.pass == 0 && position.slice == 0 {
        starting_index = 2;
        if data_independent_addressing {
            next_addresses(&mut address_block, &mut input_block);
        }
    }

    let mut curr_offset = position
        .lane
        .wrapping_mul(instance.lane_length)
        .wrapping_add(position.slice.wrapping_mul(instance.segment_length))
        .wrapping_add(starting_index);

    #[allow(clippy::manual_is_multiple_of)]
    let mut prev_offset = if curr_offset % instance.lane_length == 0 {
        curr_offset
            .wrapping_add(instance.lane_length)
            .wrapping_sub(1)
    } else {
        curr_offset.wrapping_sub(1)
    };

    let mut i = starting_index;
    while i < instance.segment_length {
        if curr_offset % instance.lane_length == 1 {
            prev_offset = curr_offset.wrapping_sub(1);
        }

        let pseudo_rand: u64 = if data_independent_addressing {
            let slot = (i % ADDRESSES_IN_BLOCK_U32) as usize;
            if slot == 0 {
                next_addresses(&mut address_block, &mut input_block);
            }
            address_block.0[slot]
        } else {
            // SAFETY: `prev_offset` is a finalised block in this lane.
            unsafe { instance.block(prev_offset).0[0] }
        };

        let mut ref_lane = ((pseudo_rand >> 32) % u64::from(instance.lanes)) as u32;
        if position.pass == 0 && position.slice == 0 {
            ref_lane = position.lane;
        }

        position.index = i;
        let ref_index = super::super::core::index_alpha(
            instance,
            &position,
            (pseudo_rand & 0xFFFF_FFFF) as u32,
            ref_lane == position.lane,
        );

        let ref_offset_u64 =
            u64::from(instance.lane_length) * u64::from(ref_lane) + u64::from(ref_index);
        debug_assert!(ref_offset_u64 < instance.memory_len() as u64);
        let ref_offset = ref_offset_u64 as u32;

        // SAFETY: `prev_offset`, `ref_offset`, and `curr_offset` are in bounds,
        // and neither read offset equals `curr_offset`.
        unsafe {
            let prev = instance.block(prev_offset);
            let reference = instance.block(ref_offset);
            let curr = instance.block_mut(curr_offset);
            fill_block(prev, reference, curr, with_xor);
        }

        i += 1;
        curr_offset = curr_offset.wrapping_add(1);
        prev_offset = prev_offset.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sm(x: u64) -> u64 {
        let x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn digest(b: &Block) -> u64 {
        let mut d = 0u64;
        for (i, &word) in b.0.iter().enumerate() {
            d = d.rotate_left(1)
                ^ word.wrapping_add((i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        }
        d
    }

    #[test]
    fn f_blamka_and_g_reference_vectors() {
        assert_eq!(f_blamka(0, 0), 0);
        assert_eq!(f_blamka(u64::MAX, u64::MAX), 0xFFFF_FFFC_0000_0000);
        assert_eq!(f_blamka(1 << 63, 1 << 63), 0);
        assert_eq!(
            g_values(1, 2, 3, 4),
            (
                0x0000_0100_0000_2D07,
                0x5A0E_0206_0E2A_0606,
                0x2D07_0003_0715_0003,
                0x2D07_0000_0103_0000,
            )
        );
        let (mut a, mut b, mut c, mut d) = (1, 2, 3, 4);
        g(&mut a, &mut b, &mut c, &mut d);
        assert_eq!((a, b, c, d), g_values(1, 2, 3, 4));
    }

    #[test]
    fn fill_block_and_next_addresses_reference_vectors() {
        let mut prev = Block::ZERO;
        let mut reference = Block::ZERO;
        let mut next = Block::ZERO;
        for i in 0..QWORDS_IN_BLOCK {
            prev.0[i] = sm(i as u64);
            reference.0[i] = sm(1000 + i as u64);
            next.0[i] = sm(2000 + i as u64);
        }

        let mut plain = next;
        fill_block(&prev, &reference, &mut plain, false);
        assert_eq!(digest(&plain), 0x0fd2dc7cfcc86df1);

        let mut xored = next;
        fill_block(&prev, &reference, &mut xored, true);
        assert_eq!(digest(&xored), 0xd75733f642888273);

        let mut address_block = Block::ZERO;
        let mut input_block = Block::ZERO;
        input_block.0[0] = 1;
        input_block.0[1] = 2;
        input_block.0[2] = 3;
        input_block.0[3] = 4096;
        input_block.0[4] = 3;
        input_block.0[5] = 2;
        next_addresses(&mut address_block, &mut input_block);
        assert_eq!(input_block.0[6], 1);
        assert_eq!(digest(&address_block), 0x52f8222d9130e04d);
    }
}
