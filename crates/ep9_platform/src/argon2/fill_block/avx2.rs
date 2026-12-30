//! x86-64 AVX2 `fill_block` / `fill_segment`.
//!
//! The 1 KiB block is 32 `__m256i` vectors (`state[j]` holds words `4j .. 4j+3`).
//! Column rounds (`blake2_round_1`) keep each 4-column BLAKE2b matrix within one
//! register and rotate lanes with `vpermq`; row rounds (`blake2_round_2`) split
//! each matrix across register pairs and use `vpblendd` + `vpermq`.

use core::arch::x86_64::*;
use core::mem::MaybeUninit;

use super::super::block::{Block, Instance, Position};
use super::super::params::{ADDRESSES_IN_BLOCK, HWORDS_IN_BLOCK};

const ADDRESSES_IN_BLOCK_U32: u32 = ADDRESSES_IN_BLOCK as u32;

const R24: [u8; 32] = [
    3, 4, 5, 6, 7, 0, 1, 2, 11, 12, 13, 14, 15, 8, 9, 10, //
    3, 4, 5, 6, 7, 0, 1, 2, 11, 12, 13, 14, 15, 8, 9, 10,
];

const R16: [u8; 32] = [
    2, 3, 4, 5, 6, 7, 0, 1, 10, 11, 12, 13, 14, 15, 8, 9, //
    2, 3, 4, 5, 6, 7, 0, 1, 10, 11, 12, 13, 14, 15, 8, 9,
];

#[inline(always)]
unsafe fn rotr32(x: __m256i) -> __m256i {
    // SAFETY: AVX2 is enabled by every caller.
    unsafe { _mm256_shuffle_epi32::<0b10_11_00_01>(x) }
}

#[inline(always)]
unsafe fn rotr24(x: __m256i) -> __m256i {
    // SAFETY: AVX2 is enabled by every caller; `R24` provides 32 readable bytes.
    unsafe { _mm256_shuffle_epi8(x, _mm256_loadu_si256(R24.as_ptr().cast())) }
}

#[inline(always)]
unsafe fn rotr16(x: __m256i) -> __m256i {
    // SAFETY: as `rotr24`.
    unsafe { _mm256_shuffle_epi8(x, _mm256_loadu_si256(R16.as_ptr().cast())) }
}

#[inline(always)]
unsafe fn rotr63(x: __m256i) -> __m256i {
    // SAFETY: all three intrinsics are AVX2.
    unsafe { _mm256_xor_si256(_mm256_srli_epi64::<63>(x), _mm256_add_epi64(x, x)) }
}

#[inline(always)]
unsafe fn muladd(a: __m256i, b: __m256i) -> __m256i {
    // SAFETY: `_mm256_mul_epu32` and `_mm256_add_epi64` are AVX2.
    unsafe {
        let ml = _mm256_mul_epu32(a, b);
        let ml = _mm256_add_epi64(ml, ml);
        _mm256_add_epi64(a, _mm256_add_epi64(b, ml))
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn g1(
    a0: &mut __m256i,
    a1: &mut __m256i,
    b0: &mut __m256i,
    b1: &mut __m256i,
    c0: &mut __m256i,
    c1: &mut __m256i,
    d0: &mut __m256i,
    d1: &mut __m256i,
) {
    // SAFETY: AVX2 is enabled by every caller.
    unsafe {
        *a0 = muladd(*a0, *b0);
        *d0 = _mm256_xor_si256(*d0, *a0);
        *d0 = rotr32(*d0);

        *c0 = muladd(*c0, *d0);
        *b0 = _mm256_xor_si256(*b0, *c0);
        *b0 = rotr24(*b0);

        *a1 = muladd(*a1, *b1);
        *d1 = _mm256_xor_si256(*d1, *a1);
        *d1 = rotr32(*d1);

        *c1 = muladd(*c1, *d1);
        *b1 = _mm256_xor_si256(*b1, *c1);
        *b1 = rotr24(*b1);
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn g2(
    a0: &mut __m256i,
    a1: &mut __m256i,
    b0: &mut __m256i,
    b1: &mut __m256i,
    c0: &mut __m256i,
    c1: &mut __m256i,
    d0: &mut __m256i,
    d1: &mut __m256i,
) {
    // SAFETY: as `g1`.
    unsafe {
        *a0 = muladd(*a0, *b0);
        *d0 = _mm256_xor_si256(*d0, *a0);
        *d0 = rotr16(*d0);

        *c0 = muladd(*c0, *d0);
        *b0 = _mm256_xor_si256(*b0, *c0);
        *b0 = rotr63(*b0);

        *a1 = muladd(*a1, *b1);
        *d1 = _mm256_xor_si256(*d1, *a1);
        *d1 = rotr16(*d1);

        *c1 = muladd(*c1, *d1);
        *b1 = _mm256_xor_si256(*b1, *c1);
        *b1 = rotr63(*b1);
    }
}

#[inline(always)]
unsafe fn diagonalize_1(
    b0: &mut __m256i,
    b1: &mut __m256i,
    c0: &mut __m256i,
    c1: &mut __m256i,
    d0: &mut __m256i,
    d1: &mut __m256i,
) {
    // SAFETY: `_mm256_permute4x64_epi64` is AVX2.
    unsafe {
        *b0 = _mm256_permute4x64_epi64::<0b00_11_10_01>(*b0);
        *c0 = _mm256_permute4x64_epi64::<0b01_00_11_10>(*c0);
        *d0 = _mm256_permute4x64_epi64::<0b10_01_00_11>(*d0);

        *b1 = _mm256_permute4x64_epi64::<0b00_11_10_01>(*b1);
        *c1 = _mm256_permute4x64_epi64::<0b01_00_11_10>(*c1);
        *d1 = _mm256_permute4x64_epi64::<0b10_01_00_11>(*d1);
    }
}

#[inline(always)]
unsafe fn undiagonalize_1(
    b0: &mut __m256i,
    b1: &mut __m256i,
    c0: &mut __m256i,
    c1: &mut __m256i,
    d0: &mut __m256i,
    d1: &mut __m256i,
) {
    // SAFETY: `_mm256_permute4x64_epi64` is AVX2.
    unsafe {
        *b0 = _mm256_permute4x64_epi64::<0b10_01_00_11>(*b0);
        *c0 = _mm256_permute4x64_epi64::<0b01_00_11_10>(*c0);
        *d0 = _mm256_permute4x64_epi64::<0b00_11_10_01>(*d0);

        *b1 = _mm256_permute4x64_epi64::<0b10_01_00_11>(*b1);
        *c1 = _mm256_permute4x64_epi64::<0b01_00_11_10>(*c1);
        *d1 = _mm256_permute4x64_epi64::<0b00_11_10_01>(*d1);
    }
}

#[inline(always)]
unsafe fn diagonalize_2(
    b0: &mut __m256i,
    b1: &mut __m256i,
    c0: &mut __m256i,
    c1: &mut __m256i,
    d0: &mut __m256i,
    d1: &mut __m256i,
) {
    // SAFETY: `_mm256_blend_epi32` and `_mm256_permute4x64_epi64` are AVX2.
    unsafe {
        let tmp1 = _mm256_blend_epi32::<0xCC>(*b0, *b1);
        let tmp2 = _mm256_blend_epi32::<0x33>(*b0, *b1);
        *b1 = _mm256_permute4x64_epi64::<0b10_11_00_01>(tmp1);
        *b0 = _mm256_permute4x64_epi64::<0b10_11_00_01>(tmp2);

        core::mem::swap(c0, c1);

        let tmp1 = _mm256_blend_epi32::<0xCC>(*d0, *d1);
        let tmp2 = _mm256_blend_epi32::<0x33>(*d0, *d1);
        *d0 = _mm256_permute4x64_epi64::<0b10_11_00_01>(tmp1);
        *d1 = _mm256_permute4x64_epi64::<0b10_11_00_01>(tmp2);
    }
}

#[inline(always)]
unsafe fn undiagonalize_2(
    b0: &mut __m256i,
    b1: &mut __m256i,
    c0: &mut __m256i,
    c1: &mut __m256i,
    d0: &mut __m256i,
    d1: &mut __m256i,
) {
    // SAFETY: `_mm256_blend_epi32` and `_mm256_permute4x64_epi64` are AVX2.
    unsafe {
        let tmp1 = _mm256_blend_epi32::<0xCC>(*b0, *b1);
        let tmp2 = _mm256_blend_epi32::<0x33>(*b0, *b1);
        *b0 = _mm256_permute4x64_epi64::<0b10_11_00_01>(tmp1);
        *b1 = _mm256_permute4x64_epi64::<0b10_11_00_01>(tmp2);

        core::mem::swap(c0, c1);

        let tmp1 = _mm256_blend_epi32::<0x33>(*d0, *d1);
        let tmp2 = _mm256_blend_epi32::<0xCC>(*d0, *d1);
        *d0 = _mm256_permute4x64_epi64::<0b10_11_00_01>(tmp1);
        *d1 = _mm256_permute4x64_epi64::<0b10_11_00_01>(tmp2);
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn blake2_round_1(
    a0: __m256i,
    a1: __m256i,
    b0: __m256i,
    b1: __m256i,
    c0: __m256i,
    c1: __m256i,
    d0: __m256i,
    d1: __m256i,
) -> [__m256i; 8] {
    let (mut a0, mut a1, mut b0, mut b1) = (a0, a1, b0, b1);
    let (mut c0, mut c1, mut d0, mut d1) = (c0, c1, d0, d1);

    // SAFETY: AVX2 is enabled by every caller.
    unsafe {
        g1(
            &mut a0, &mut a1, &mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1,
        );
        g2(
            &mut a0, &mut a1, &mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1,
        );

        diagonalize_1(&mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1);

        g1(
            &mut a0, &mut a1, &mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1,
        );
        g2(
            &mut a0, &mut a1, &mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1,
        );

        undiagonalize_1(&mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1);
    }

    [a0, a1, b0, b1, c0, c1, d0, d1]
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn blake2_round_2(
    a0: __m256i,
    a1: __m256i,
    b0: __m256i,
    b1: __m256i,
    c0: __m256i,
    c1: __m256i,
    d0: __m256i,
    d1: __m256i,
) -> [__m256i; 8] {
    let (mut a0, mut a1, mut b0, mut b1) = (a0, a1, b0, b1);
    let (mut c0, mut c1, mut d0, mut d1) = (c0, c1, d0, d1);

    // SAFETY: AVX2 is enabled by every caller.
    unsafe {
        g1(
            &mut a0, &mut a1, &mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1,
        );
        g2(
            &mut a0, &mut a1, &mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1,
        );

        diagonalize_2(&mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1);

        g1(
            &mut a0, &mut a1, &mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1,
        );
        g2(
            &mut a0, &mut a1, &mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1,
        );

        undiagonalize_2(&mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1);
    }

    [a0, a1, b0, b1, c0, c1, d0, d1]
}

#[inline(always)]
unsafe fn fill_block(
    state: &mut [__m256i; HWORDS_IN_BLOCK],
    ref_block: *const Block,
    next_block: *mut Block,
    with_xor: bool,
) {
    let refp = ref_block.cast::<__m256i>();
    let nextp = next_block.cast::<__m256i>();

    let mut block_xy: [MaybeUninit<__m256i>; HWORDS_IN_BLOCK] =
        [const { MaybeUninit::uninit() }; HWORDS_IN_BLOCK];

    // SAFETY: `refp` and `nextp` are valid for one `Block` (32 `__m256i`);
    // `loadu` has no alignment requirement.
    unsafe {
        if with_xor {
            for i in 0..HWORDS_IN_BLOCK {
                state[i] = _mm256_xor_si256(state[i], _mm256_loadu_si256(refp.add(i)));
                block_xy[i] = MaybeUninit::new(_mm256_xor_si256(
                    state[i],
                    _mm256_loadu_si256(nextp.add(i).cast_const()),
                ));
            }
        } else {
            for i in 0..HWORDS_IN_BLOCK {
                state[i] = _mm256_xor_si256(state[i], _mm256_loadu_si256(refp.add(i)));
                block_xy[i] = MaybeUninit::new(state[i]);
            }
        }
    }

    for i in 0..4 {
        let base = 8 * i;
        // SAFETY: `base + 7 <= 31`; AVX2 enabled by caller.
        let r = unsafe {
            blake2_round_1(
                state[base],
                state[base + 4],
                state[base + 1],
                state[base + 5],
                state[base + 2],
                state[base + 6],
                state[base + 3],
                state[base + 7],
            )
        };
        state[base] = r[0];
        state[base + 4] = r[1];
        state[base + 1] = r[2];
        state[base + 5] = r[3];
        state[base + 2] = r[4];
        state[base + 6] = r[5];
        state[base + 3] = r[6];
        state[base + 7] = r[7];
    }

    for i in 0..4 {
        // SAFETY: `28 + i <= 31`; AVX2 enabled by caller.
        let r = unsafe {
            blake2_round_2(
                state[i],
                state[4 + i],
                state[8 + i],
                state[12 + i],
                state[16 + i],
                state[20 + i],
                state[24 + i],
                state[28 + i],
            )
        };
        for (k, value) in r.into_iter().enumerate() {
            state[4 * k + i] = value;
        }
    }

    // SAFETY: all 32 slots of `block_xy` were initialized above; `nextp` is valid for 32 `__m256i`.
    unsafe {
        for i in 0..HWORDS_IN_BLOCK {
            state[i] = _mm256_xor_si256(state[i], block_xy[i].assume_init());
            _mm256_storeu_si256(nextp.add(i), state[i]);
        }
    }
}

#[inline(always)]
unsafe fn next_addresses(address_block: *mut Block, input_block: *mut Block) {
    // SAFETY: `_mm256_setzero_si256` is AVX2.
    let zero = unsafe { _mm256_setzero_si256() };
    let mut zero_state = [zero; HWORDS_IN_BLOCK];
    let mut zero2_state = [zero; HWORDS_IN_BLOCK];

    // SAFETY: both pointers are valid for one `Block` and distinct; the second
    // `fill_block` intentionally aliases `ref == next` with `with_xor == false`.
    unsafe {
        (*input_block).0[6] = (*input_block).0[6].wrapping_add(1);
        fill_block(
            &mut zero_state,
            input_block.cast_const(),
            address_block,
            false,
        );
        fill_block(
            &mut zero2_state,
            address_block.cast_const(),
            address_block,
            false,
        );
    }
}

#[inline(always)]
unsafe fn fill_segment_impl(instance: &Instance, mut position: Position) {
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
            // SAFETY: distinct local `Block`s; caller established AVX2.
            unsafe {
                next_addresses(&raw mut address_block, &raw mut input_block);
            }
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

    // SAFETY: `prev_offset` is in bounds for a well-formed `Instance`.
    let mut state = unsafe {
        let p = instance
            .block_ptr(prev_offset)
            .cast::<__m256i>()
            .cast_const();
        let mut state = [_mm256_setzero_si256(); HWORDS_IN_BLOCK];
        for (i, slot) in state.iter_mut().enumerate() {
            *slot = _mm256_loadu_si256(p.add(i));
        }
        state
    };

    let mut i = starting_index;
    while i < instance.segment_length {
        if curr_offset % instance.lane_length == 1 {
            prev_offset = curr_offset.wrapping_sub(1);
        }

        let pseudo_rand: u64 = if data_independent_addressing {
            let slot = (i % ADDRESSES_IN_BLOCK_U32) as usize;
            if slot == 0 {
                // SAFETY: distinct local `Block`s; caller established AVX2.
                unsafe {
                    next_addresses(&raw mut address_block, &raw mut input_block);
                }
            }
            address_block.0[slot]
        } else {
            // SAFETY: `prev_offset` is finalised in this lane.
            unsafe { (*instance.block_ptr(prev_offset)).0[0] }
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

        // SAFETY: `ref_offset` and `curr_offset` are in bounds and non-overlapping
        // with any other lane's concurrent write.
        unsafe {
            fill_block(
                &mut state,
                instance.block_ptr(ref_offset).cast_const(),
                instance.block_ptr(curr_offset),
                with_xor,
            );
        }

        i += 1;
        curr_offset = curr_offset.wrapping_add(1);
        prev_offset = prev_offset.wrapping_add(1);
    }
}

/// AVX2 `fill_segment()`.
///
/// # Safety
///
/// The CPU must support AVX2, and all requirements of [`super::FillSegmentFn`] apply.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn fill_segment(instance: &Instance, position: Position) {
    // SAFETY: AVX2 is this function's precondition; caller upholds `FillSegmentFn`.
    unsafe { fill_segment_impl(instance, position) }
}

#[cfg(test)]
mod tests {
    use super::super::super::params::QWORDS_IN_BLOCK;
    use super::super::scalar;
    use super::*;

    fn sm(x: u64) -> u64 {
        let x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[target_feature(enable = "avx2")]
    unsafe fn run_avx2(prev: &Block, reference: &Block, next: &mut Block, with_xor: bool) {
        // SAFETY: AVX2 enabled above; all three blocks are live.
        unsafe {
            let mut state = [_mm256_setzero_si256(); HWORDS_IN_BLOCK];
            let p = prev.as_ptr().cast::<__m256i>();
            for (i, slot) in state.iter_mut().enumerate() {
                *slot = _mm256_loadu_si256(p.add(i));
            }
            fill_block(&mut state, reference, next, with_xor);
        }
    }

    #[test]
    fn avx2_matches_scalar() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        for round in 0..64u64 {
            let mut prev = Block::ZERO;
            let mut reference = Block::ZERO;
            let mut next = Block::ZERO;
            for i in 0..QWORDS_IN_BLOCK {
                prev.0[i] = sm(round * 400 + i as u64);
                reference.0[i] = sm(round * 400 + 128 + i as u64);
                next.0[i] = sm(round * 400 + 256 + i as u64);
            }
            for with_xor in [false, true] {
                let mut want = next;
                scalar::fill_block(&prev, &reference, &mut want, with_xor);

                let mut got = next;
                // SAFETY: AVX2 checked above.
                unsafe { run_avx2(&prev, &reference, &mut got, with_xor) };
                assert_eq!(got, want, "avx2 round {round} with_xor={with_xor}");
            }
        }
    }
}
