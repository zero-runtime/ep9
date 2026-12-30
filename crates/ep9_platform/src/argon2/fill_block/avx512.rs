//! x86-64 AVX-512F `fill_block` / `fill_segment`.
//!
//! The 1 KiB block is 16 `__m512i` vectors (`state[j]` holds words `8j .. 8j+7`).
//! Each register packs two 4-column BLAKE2b matrices: column rounds wrap
//! `blake2_round` in `swap_halves`, and row rounds wrap it in `swap_quarters` /
//! `unswap_quarters`. The four rounds are explicitly unrolled so LLVM keeps the
//! 16-vector state in the 32 `zmm` registers, and the data-independent loop
//! prefetches reference blocks two iterations ahead.

use core::arch::x86_64::*;
use core::mem::MaybeUninit;

use super::super::block::{Block, Instance, Position};
use super::super::params::{ADDRESSES_IN_BLOCK, BITS512_WORDS_IN_BLOCK};

const ADDRESSES_IN_BLOCK_U32: u32 = ADDRESSES_IN_BLOCK as u32;
const QUARTER_IDX: [i64; 8] = [0, 1, 4, 5, 2, 3, 6, 7];

#[inline(always)]
unsafe fn muladd(x: __m512i, y: __m512i) -> __m512i {
    // SAFETY: AVX-512F is enabled by every caller.
    unsafe {
        let z = _mm512_mul_epu32(x, y);
        _mm512_add_epi64(_mm512_add_epi64(x, y), _mm512_add_epi64(z, z))
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn g1(
    a0: &mut __m512i,
    b0: &mut __m512i,
    c0: &mut __m512i,
    d0: &mut __m512i,
    a1: &mut __m512i,
    b1: &mut __m512i,
    c1: &mut __m512i,
    d1: &mut __m512i,
) {
    // SAFETY: AVX-512F is enabled by every caller.
    unsafe {
        *a0 = muladd(*a0, *b0);
        *a1 = muladd(*a1, *b1);

        *d0 = _mm512_xor_si512(*d0, *a0);
        *d1 = _mm512_xor_si512(*d1, *a1);

        *d0 = _mm512_ror_epi64::<32>(*d0);
        *d1 = _mm512_ror_epi64::<32>(*d1);

        *c0 = muladd(*c0, *d0);
        *c1 = muladd(*c1, *d1);

        *b0 = _mm512_xor_si512(*b0, *c0);
        *b1 = _mm512_xor_si512(*b1, *c1);

        *b0 = _mm512_ror_epi64::<24>(*b0);
        *b1 = _mm512_ror_epi64::<24>(*b1);
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn g2(
    a0: &mut __m512i,
    b0: &mut __m512i,
    c0: &mut __m512i,
    d0: &mut __m512i,
    a1: &mut __m512i,
    b1: &mut __m512i,
    c1: &mut __m512i,
    d1: &mut __m512i,
) {
    // SAFETY: as `g1`.
    unsafe {
        *a0 = muladd(*a0, *b0);
        *a1 = muladd(*a1, *b1);

        *d0 = _mm512_xor_si512(*d0, *a0);
        *d1 = _mm512_xor_si512(*d1, *a1);

        *d0 = _mm512_ror_epi64::<16>(*d0);
        *d1 = _mm512_ror_epi64::<16>(*d1);

        *c0 = muladd(*c0, *d0);
        *c1 = muladd(*c1, *d1);

        *b0 = _mm512_xor_si512(*b0, *c0);
        *b1 = _mm512_xor_si512(*b1, *c1);

        *b0 = _mm512_ror_epi64::<63>(*b0);
        *b1 = _mm512_ror_epi64::<63>(*b1);
    }
}

#[inline(always)]
unsafe fn diagonalize(
    b0: &mut __m512i,
    b1: &mut __m512i,
    c0: &mut __m512i,
    c1: &mut __m512i,
    d0: &mut __m512i,
    d1: &mut __m512i,
) {
    // SAFETY: `_mm512_permutex_epi64` is AVX-512F.
    unsafe {
        *b0 = _mm512_permutex_epi64::<0b00_11_10_01>(*b0);
        *b1 = _mm512_permutex_epi64::<0b00_11_10_01>(*b1);

        *c0 = _mm512_permutex_epi64::<0b01_00_11_10>(*c0);
        *c1 = _mm512_permutex_epi64::<0b01_00_11_10>(*c1);

        *d0 = _mm512_permutex_epi64::<0b10_01_00_11>(*d0);
        *d1 = _mm512_permutex_epi64::<0b10_01_00_11>(*d1);
    }
}

#[inline(always)]
unsafe fn undiagonalize(
    b0: &mut __m512i,
    b1: &mut __m512i,
    c0: &mut __m512i,
    c1: &mut __m512i,
    d0: &mut __m512i,
    d1: &mut __m512i,
) {
    // SAFETY: `_mm512_permutex_epi64` is AVX-512F.
    unsafe {
        *b0 = _mm512_permutex_epi64::<0b10_01_00_11>(*b0);
        *b1 = _mm512_permutex_epi64::<0b10_01_00_11>(*b1);

        *c0 = _mm512_permutex_epi64::<0b01_00_11_10>(*c0);
        *c1 = _mm512_permutex_epi64::<0b01_00_11_10>(*c1);

        *d0 = _mm512_permutex_epi64::<0b00_11_10_01>(*d0);
        *d1 = _mm512_permutex_epi64::<0b00_11_10_01>(*d1);
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn blake2_round(
    a0: __m512i,
    b0: __m512i,
    c0: __m512i,
    d0: __m512i,
    a1: __m512i,
    b1: __m512i,
    c1: __m512i,
    d1: __m512i,
) -> [__m512i; 8] {
    let (mut a0, mut b0, mut c0, mut d0) = (a0, b0, c0, d0);
    let (mut a1, mut b1, mut c1, mut d1) = (a1, b1, c1, d1);

    // SAFETY: AVX-512F is enabled by every caller.
    unsafe {
        g1(
            &mut a0, &mut b0, &mut c0, &mut d0, &mut a1, &mut b1, &mut c1, &mut d1,
        );
        g2(
            &mut a0, &mut b0, &mut c0, &mut d0, &mut a1, &mut b1, &mut c1, &mut d1,
        );

        diagonalize(&mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1);

        g1(
            &mut a0, &mut b0, &mut c0, &mut d0, &mut a1, &mut b1, &mut c1, &mut d1,
        );
        g2(
            &mut a0, &mut b0, &mut c0, &mut d0, &mut a1, &mut b1, &mut c1, &mut d1,
        );

        undiagonalize(&mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1);
    }

    [a0, b0, c0, d0, a1, b1, c1, d1]
}

#[inline(always)]
unsafe fn swap_halves(a0: &mut __m512i, a1: &mut __m512i) {
    // SAFETY: `_mm512_shuffle_i64x2` is AVX-512F.
    unsafe {
        let t0 = _mm512_shuffle_i64x2::<0b01_00_01_00>(*a0, *a1);
        let t1 = _mm512_shuffle_i64x2::<0b11_10_11_10>(*a0, *a1);
        *a0 = t0;
        *a1 = t1;
    }
}

#[inline(always)]
unsafe fn swap_quarters(a0: &mut __m512i, a1: &mut __m512i) {
    // SAFETY: `_mm512_permutexvar_epi64` and `_mm512_loadu_si512` are AVX-512F.
    unsafe {
        swap_halves(a0, a1);
        let idx = _mm512_loadu_si512(QUARTER_IDX.as_ptr().cast());
        *a0 = _mm512_permutexvar_epi64(idx, *a0);
        *a1 = _mm512_permutexvar_epi64(idx, *a1);
    }
}

#[inline(always)]
unsafe fn unswap_quarters(a0: &mut __m512i, a1: &mut __m512i) {
    // SAFETY: as `swap_quarters`.
    unsafe {
        let idx = _mm512_loadu_si512(QUARTER_IDX.as_ptr().cast());
        *a0 = _mm512_permutexvar_epi64(idx, *a0);
        *a1 = _mm512_permutexvar_epi64(idx, *a1);
        swap_halves(a0, a1);
    }
}

/// Column pass round: parameters are `(a0, c0, b0, d0, a1, c1, b1, d1)` in caller
/// slot order, matching the reference AVX-512 `BLAKE2_ROUND_1` binding.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn blake2_round_1(
    a0: __m512i,
    c0: __m512i,
    b0: __m512i,
    d0: __m512i,
    a1: __m512i,
    c1: __m512i,
    b1: __m512i,
    d1: __m512i,
) -> [__m512i; 8] {
    let (mut a0, mut c0, mut b0, mut d0) = (a0, c0, b0, d0);
    let (mut a1, mut c1, mut b1, mut d1) = (a1, c1, b1, d1);

    // SAFETY: AVX-512F is enabled by every caller.
    unsafe {
        swap_halves(&mut a0, &mut b0);
        swap_halves(&mut c0, &mut d0);
        swap_halves(&mut a1, &mut b1);
        swap_halves(&mut c1, &mut d1);

        let r = blake2_round(a0, b0, c0, d0, a1, b1, c1, d1);
        a0 = r[0];
        b0 = r[1];
        c0 = r[2];
        d0 = r[3];
        a1 = r[4];
        b1 = r[5];
        c1 = r[6];
        d1 = r[7];

        swap_halves(&mut a0, &mut b0);
        swap_halves(&mut c0, &mut d0);
        swap_halves(&mut a1, &mut b1);
        swap_halves(&mut c1, &mut d1);
    }

    [a0, c0, b0, d0, a1, c1, b1, d1]
}

/// Row pass round.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn blake2_round_2(
    a0: __m512i,
    a1: __m512i,
    b0: __m512i,
    b1: __m512i,
    c0: __m512i,
    c1: __m512i,
    d0: __m512i,
    d1: __m512i,
) -> [__m512i; 8] {
    let (mut a0, mut a1, mut b0, mut b1) = (a0, a1, b0, b1);
    let (mut c0, mut c1, mut d0, mut d1) = (c0, c1, d0, d1);

    // SAFETY: AVX-512F is enabled by every caller.
    unsafe {
        swap_quarters(&mut a0, &mut a1);
        swap_quarters(&mut b0, &mut b1);
        swap_quarters(&mut c0, &mut c1);
        swap_quarters(&mut d0, &mut d1);

        let r = blake2_round(a0, b0, c0, d0, a1, b1, c1, d1);
        a0 = r[0];
        b0 = r[1];
        c0 = r[2];
        d0 = r[3];
        a1 = r[4];
        b1 = r[5];
        c1 = r[6];
        d1 = r[7];

        unswap_quarters(&mut a0, &mut a1);
        unswap_quarters(&mut b0, &mut b1);
        unswap_quarters(&mut c0, &mut c1);
        unswap_quarters(&mut d0, &mut d1);
    }

    [a0, a1, b0, b1, c0, c1, d0, d1]
}

#[inline(always)]
unsafe fn fill_block(
    state: &mut [__m512i; BITS512_WORDS_IN_BLOCK],
    ref_block: *const Block,
    next_block: *mut Block,
    with_xor: bool,
) {
    let refp = ref_block.cast::<__m512i>();
    let nextp = next_block.cast::<__m512i>();

    let mut block_xy: [MaybeUninit<__m512i>; BITS512_WORDS_IN_BLOCK] =
        [const { MaybeUninit::uninit() }; BITS512_WORDS_IN_BLOCK];

    // SAFETY: `refp` and `nextp` are valid for one `Block` (16 `__m512i`).
    unsafe {
        if with_xor {
            for i in 0..BITS512_WORDS_IN_BLOCK {
                state[i] = _mm512_xor_si512(state[i], _mm512_loadu_si512(refp.add(i)));
                block_xy[i] = MaybeUninit::new(_mm512_xor_si512(
                    state[i],
                    _mm512_loadu_si512(nextp.add(i).cast_const()),
                ));
            }
        } else {
            for i in 0..BITS512_WORDS_IN_BLOCK {
                state[i] = _mm512_xor_si512(state[i], _mm512_loadu_si512(refp.add(i)));
                block_xy[i] = MaybeUninit::new(state[i]);
            }
        }
    }

    macro_rules! round_1 {
        ($base:expr) => {{
            // SAFETY: every index is `< 16`; AVX-512F enabled by caller.
            let r = unsafe {
                blake2_round_1(
                    state[$base],
                    state[$base + 1],
                    state[$base + 2],
                    state[$base + 3],
                    state[$base + 4],
                    state[$base + 5],
                    state[$base + 6],
                    state[$base + 7],
                )
            };
            state[$base] = r[0];
            state[$base + 1] = r[1];
            state[$base + 2] = r[2];
            state[$base + 3] = r[3];
            state[$base + 4] = r[4];
            state[$base + 5] = r[5];
            state[$base + 6] = r[6];
            state[$base + 7] = r[7];
        }};
    }

    macro_rules! round_2 {
        ($i:expr) => {{
            // SAFETY: `14 + $i <= 15`; AVX-512F enabled by caller.
            let r = unsafe {
                blake2_round_2(
                    state[$i],
                    state[2 + $i],
                    state[4 + $i],
                    state[6 + $i],
                    state[8 + $i],
                    state[10 + $i],
                    state[12 + $i],
                    state[14 + $i],
                )
            };
            state[$i] = r[0];
            state[2 + $i] = r[1];
            state[4 + $i] = r[2];
            state[6 + $i] = r[3];
            state[8 + $i] = r[4];
            state[10 + $i] = r[5];
            state[12 + $i] = r[6];
            state[14 + $i] = r[7];
        }};
    }

    round_1!(0);
    round_1!(8);
    round_2!(0);
    round_2!(1);

    // SAFETY: all 16 slots of `block_xy` were initialized above; `nextp` is valid for 16 `__m512i`.
    unsafe {
        for i in 0..BITS512_WORDS_IN_BLOCK {
            state[i] = _mm512_xor_si512(state[i], block_xy[i].assume_init());
            _mm512_storeu_si512(nextp.add(i), state[i]);
        }
    }
}

const PREFETCH_DISTANCE: u32 = 2;

#[inline(always)]
unsafe fn prefetch_block<const HINT: i32>(block: *const Block) {
    let base = block.cast::<i8>();
    // SAFETY: `_mm_prefetch` is an architectural hint that cannot fault.
    unsafe {
        let mut k = 0;
        while k < core::mem::size_of::<Block>() {
            _mm_prefetch::<HINT>(base.add(k));
            k += 64;
        }
    }
}

#[inline(always)]
fn ref_offset_for(instance: &Instance, position: &Position, index: u32, pseudo_rand: u64) -> u32 {
    let mut ref_lane = ((pseudo_rand >> 32) % u64::from(instance.lanes)) as u32;
    if position.pass == 0 && position.slice == 0 {
        ref_lane = position.lane;
    }

    let mut at = *position;
    at.index = index;
    let ref_index = super::super::core::index_alpha(
        instance,
        &at,
        (pseudo_rand & 0xFFFF_FFFF) as u32,
        ref_lane == position.lane,
    );

    let ref_offset_u64 =
        u64::from(instance.lane_length) * u64::from(ref_lane) + u64::from(ref_index);
    debug_assert!(ref_offset_u64 < instance.memory_len() as u64);
    ref_offset_u64 as u32
}

#[inline(always)]
unsafe fn next_addresses(address_block: *mut Block, input_block: *mut Block) {
    // SAFETY: `_mm512_setzero_si512` is AVX-512F.
    let zero = unsafe { _mm512_setzero_si512() };
    let mut zero_state = [zero; BITS512_WORDS_IN_BLOCK];
    let mut zero2_state = [zero; BITS512_WORDS_IN_BLOCK];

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
unsafe fn fill_segment_impl(instance: &Instance, position: Position) {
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
            // SAFETY: distinct local `Block`s; caller established AVX-512F.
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
            .cast::<__m512i>()
            .cast_const();
        let mut state = [_mm512_setzero_si512(); BITS512_WORDS_IN_BLOCK];
        for (i, slot) in state.iter_mut().enumerate() {
            *slot = _mm512_loadu_si512(p.add(i));
        }
        state
    };

    let mut i = starting_index;
    while i < instance.segment_length {
        if curr_offset % instance.lane_length == 1 {
            prev_offset = curr_offset.wrapping_sub(1);
        }

        let slot = (i % ADDRESSES_IN_BLOCK_U32) as usize;
        let pseudo_rand: u64 = if data_independent_addressing {
            if slot == 0 {
                // SAFETY: distinct local `Block`s; caller established AVX-512F.
                unsafe {
                    next_addresses(&raw mut address_block, &raw mut input_block);
                }
            }
            address_block.0[slot]
        } else {
            // SAFETY: `prev_offset` is finalised in this lane.
            unsafe { (*instance.block_ptr(prev_offset)).0[0] }
        };

        let ref_offset = ref_offset_for(instance, &position, i, pseudo_rand);

        if data_independent_addressing {
            let ahead = i.wrapping_add(PREFETCH_DISTANCE);
            let slot_ahead = (ahead % ADDRESSES_IN_BLOCK_U32) as usize;
            if ahead < instance.segment_length && slot_ahead > slot {
                let off = ref_offset_for(instance, &position, ahead, address_block.0[slot_ahead]);
                // SAFETY: `off` is in bounds and `prefetch_block` is a hint.
                unsafe { prefetch_block::<_MM_HINT_T0>(instance.block_ptr(off).cast_const()) };
            }
        }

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

/// AVX-512F `fill_segment()`.
///
/// # Safety
///
/// The CPU must support AVX-512F, and all requirements of [`super::FillSegmentFn`] apply.
#[target_feature(enable = "avx512f")]
pub(super) unsafe fn fill_segment(instance: &Instance, position: Position) {
    // SAFETY: AVX-512F is this function's precondition; caller upholds `FillSegmentFn`.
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

    #[target_feature(enable = "avx512f")]
    unsafe fn run_avx512(prev: &Block, reference: &Block, next: &mut Block, with_xor: bool) {
        // SAFETY: AVX-512F enabled above; all three blocks are live.
        unsafe {
            let mut state = [_mm512_setzero_si512(); BITS512_WORDS_IN_BLOCK];
            let p = prev.as_ptr().cast::<__m512i>();
            for (i, slot) in state.iter_mut().enumerate() {
                *slot = _mm512_loadu_si512(p.add(i));
            }
            fill_block(&mut state, reference, next, with_xor);
        }
    }

    #[test]
    fn quarter_permutation_is_involution() {
        for (k, &target) in QUARTER_IDX.iter().enumerate() {
            assert_eq!(QUARTER_IDX[target as usize] as usize, k);
        }
    }

    #[test]
    fn avx512_matches_scalar_when_available() {
        if !std::arch::is_x86_feature_detected!("avx512f") {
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
                // SAFETY: AVX-512F checked above.
                unsafe { run_avx512(&prev, &reference, &mut got, with_xor) };
                assert_eq!(got, want, "avx512 round {round} with_xor={with_xor}");
            }
        }
    }
}
