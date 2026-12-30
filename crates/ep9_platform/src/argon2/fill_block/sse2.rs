//! x86 / x86-64 SSE2 (and runtime-dispatched SSSE3) `fill_block` / `fill_segment`.
//!
//! The 1 KiB block is 64 `__m128i` vectors (`state[j]` holds words `2j` and `2j+1`).
//! [`fill_segment`] dispatches per segment between the pure-SSE2 path and the SSSE3
//! path (`pshufb` rotations and `palignr` diagonalize) using a cached CPU feature probe.

#[cfg(target_arch = "x86")]
use core::arch::x86::*;
#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::*;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU8, Ordering};

use super::super::block::{Block, Instance, Position};
use super::super::params::{ADDRESSES_IN_BLOCK, OWORDS_IN_BLOCK};

const ADDRESSES_IN_BLOCK_U32: u32 = ADDRESSES_IN_BLOCK as u32;

const SSSE3_UNKNOWN: u8 = 0xFF;
static SSSE3_CACHE: AtomicU8 = AtomicU8::new(SSSE3_UNKNOWN);

#[inline]
fn probe_ssse3() -> bool {
    std::arch::is_x86_feature_detected!("ssse3")
}

#[cold]
#[inline(never)]
fn probe_and_cache_ssse3() -> bool {
    let found = probe_ssse3();
    SSSE3_CACHE.store(u8::from(found), Ordering::Relaxed);
    found
}

#[inline]
fn have_ssse3() -> bool {
    match SSSE3_CACHE.load(Ordering::Relaxed) {
        0 => false,
        1 => true,
        _ => probe_and_cache_ssse3(),
    }
}

const R24: [u8; 16] = [3, 4, 5, 6, 7, 0, 1, 2, 11, 12, 13, 14, 15, 8, 9, 10];
const R16: [u8; 16] = [2, 3, 4, 5, 6, 7, 0, 1, 10, 11, 12, 13, 14, 15, 8, 9];

#[inline(always)]
unsafe fn f_blamka(x: __m128i, y: __m128i) -> __m128i {
    // SAFETY: SSE2 is enabled by every caller.
    unsafe {
        let z = _mm_mul_epu32(x, y);
        _mm_add_epi64(_mm_add_epi64(x, y), _mm_add_epi64(z, z))
    }
}

#[inline(always)]
unsafe fn rot32<const SSSE3: bool>(x: __m128i) -> __m128i {
    // SAFETY: all intrinsics here are SSE2.
    unsafe {
        if SSSE3 {
            _mm_shuffle_epi32::<0b10_11_00_01>(x)
        } else {
            _mm_xor_si128(_mm_srli_epi64::<32>(x), _mm_slli_epi64::<32>(x))
        }
    }
}

#[inline(always)]
unsafe fn rot24<const SSSE3: bool>(x: __m128i) -> __m128i {
    // SAFETY: `SSSE3 == true` is only instantiated inside `fill_segment_ssse3`.
    unsafe {
        if SSSE3 {
            _mm_shuffle_epi8(x, _mm_loadu_si128(R24.as_ptr().cast()))
        } else {
            _mm_xor_si128(_mm_srli_epi64::<24>(x), _mm_slli_epi64::<40>(x))
        }
    }
}

#[inline(always)]
unsafe fn rot16<const SSSE3: bool>(x: __m128i) -> __m128i {
    // SAFETY: `SSSE3 == true` is only instantiated inside `fill_segment_ssse3`.
    unsafe {
        if SSSE3 {
            _mm_shuffle_epi8(x, _mm_loadu_si128(R16.as_ptr().cast()))
        } else {
            _mm_xor_si128(_mm_srli_epi64::<16>(x), _mm_slli_epi64::<48>(x))
        }
    }
}

#[inline(always)]
unsafe fn rot63<const SSSE3: bool>(x: __m128i) -> __m128i {
    // SAFETY: all SSE2.
    unsafe {
        if SSSE3 {
            _mm_xor_si128(_mm_srli_epi64::<63>(x), _mm_add_epi64(x, x))
        } else {
            _mm_xor_si128(_mm_srli_epi64::<63>(x), _mm_slli_epi64::<1>(x))
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn g1<const SSSE3: bool>(
    a0: &mut __m128i,
    b0: &mut __m128i,
    c0: &mut __m128i,
    d0: &mut __m128i,
    a1: &mut __m128i,
    b1: &mut __m128i,
    c1: &mut __m128i,
    d1: &mut __m128i,
) {
    // SAFETY: SSE2 (and SSSE3 when `SSSE3 == true`) guaranteed by caller.
    unsafe {
        *a0 = f_blamka(*a0, *b0);
        *a1 = f_blamka(*a1, *b1);

        *d0 = _mm_xor_si128(*d0, *a0);
        *d1 = _mm_xor_si128(*d1, *a1);

        *d0 = rot32::<SSSE3>(*d0);
        *d1 = rot32::<SSSE3>(*d1);

        *c0 = f_blamka(*c0, *d0);
        *c1 = f_blamka(*c1, *d1);

        *b0 = _mm_xor_si128(*b0, *c0);
        *b1 = _mm_xor_si128(*b1, *c1);

        *b0 = rot24::<SSSE3>(*b0);
        *b1 = rot24::<SSSE3>(*b1);
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn g2<const SSSE3: bool>(
    a0: &mut __m128i,
    b0: &mut __m128i,
    c0: &mut __m128i,
    d0: &mut __m128i,
    a1: &mut __m128i,
    b1: &mut __m128i,
    c1: &mut __m128i,
    d1: &mut __m128i,
) {
    // SAFETY: SSE2 (and SSSE3 when `SSSE3 == true`) guaranteed by caller.
    unsafe {
        *a0 = f_blamka(*a0, *b0);
        *a1 = f_blamka(*a1, *b1);

        *d0 = _mm_xor_si128(*d0, *a0);
        *d1 = _mm_xor_si128(*d1, *a1);

        *d0 = rot16::<SSSE3>(*d0);
        *d1 = rot16::<SSSE3>(*d1);

        *c0 = f_blamka(*c0, *d0);
        *c1 = f_blamka(*c1, *d1);

        *b0 = _mm_xor_si128(*b0, *c0);
        *b1 = _mm_xor_si128(*b1, *c1);

        *b0 = rot63::<SSSE3>(*b0);
        *b1 = rot63::<SSSE3>(*b1);
    }
}

#[inline(always)]
unsafe fn diagonalize<const SSSE3: bool>(
    b0: &mut __m128i,
    b1: &mut __m128i,
    c0: &mut __m128i,
    c1: &mut __m128i,
    d0: &mut __m128i,
    d1: &mut __m128i,
) {
    // SAFETY: `SSSE3 == true` is only instantiated inside `fill_segment_ssse3`.
    unsafe {
        if SSSE3 {
            let t0 = _mm_alignr_epi8::<8>(*b1, *b0);
            let t1 = _mm_alignr_epi8::<8>(*b0, *b1);
            *b0 = t0;
            *b1 = t1;

            core::mem::swap(c0, c1);

            let t0 = _mm_alignr_epi8::<8>(*d1, *d0);
            let t1 = _mm_alignr_epi8::<8>(*d0, *d1);
            *d0 = t1;
            *d1 = t0;
        } else {
            let t0 = *d0;
            let t1 = *b0;

            core::mem::swap(c0, c1);

            *d0 = _mm_unpackhi_epi64(*d1, _mm_unpacklo_epi64(t0, t0));
            *d1 = _mm_unpackhi_epi64(t0, _mm_unpacklo_epi64(*d1, *d1));
            *b0 = _mm_unpackhi_epi64(*b0, _mm_unpacklo_epi64(*b1, *b1));
            *b1 = _mm_unpackhi_epi64(*b1, _mm_unpacklo_epi64(t1, t1));
        }
    }
}

#[inline(always)]
unsafe fn undiagonalize<const SSSE3: bool>(
    b0: &mut __m128i,
    b1: &mut __m128i,
    c0: &mut __m128i,
    c1: &mut __m128i,
    d0: &mut __m128i,
    d1: &mut __m128i,
) {
    // SAFETY: as `diagonalize`.
    unsafe {
        if SSSE3 {
            let t0 = _mm_alignr_epi8::<8>(*b0, *b1);
            let t1 = _mm_alignr_epi8::<8>(*b1, *b0);
            *b0 = t0;
            *b1 = t1;

            core::mem::swap(c0, c1);

            let t0 = _mm_alignr_epi8::<8>(*d0, *d1);
            let t1 = _mm_alignr_epi8::<8>(*d1, *d0);
            *d0 = t1;
            *d1 = t0;
        } else {
            core::mem::swap(c0, c1);

            let t0 = *b0;
            let t1 = *d0;

            *b0 = _mm_unpackhi_epi64(*b1, _mm_unpacklo_epi64(*b0, *b0));
            *b1 = _mm_unpackhi_epi64(t0, _mm_unpacklo_epi64(*b1, *b1));
            *d0 = _mm_unpackhi_epi64(*d0, _mm_unpacklo_epi64(*d1, *d1));
            *d1 = _mm_unpackhi_epi64(*d1, _mm_unpacklo_epi64(t1, t1));
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn blake2_round<const SSSE3: bool>(
    a0: __m128i,
    a1: __m128i,
    b0: __m128i,
    b1: __m128i,
    c0: __m128i,
    c1: __m128i,
    d0: __m128i,
    d1: __m128i,
) -> [__m128i; 8] {
    let (mut a0, mut a1, mut b0, mut b1) = (a0, a1, b0, b1);
    let (mut c0, mut c1, mut d0, mut d1) = (c0, c1, d0, d1);

    // SAFETY: caller upholds SSE2 (and SSSE3 when `SSSE3 == true`).
    unsafe {
        g1::<SSSE3>(
            &mut a0, &mut b0, &mut c0, &mut d0, &mut a1, &mut b1, &mut c1, &mut d1,
        );
        g2::<SSSE3>(
            &mut a0, &mut b0, &mut c0, &mut d0, &mut a1, &mut b1, &mut c1, &mut d1,
        );

        diagonalize::<SSSE3>(&mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1);

        g1::<SSSE3>(
            &mut a0, &mut b0, &mut c0, &mut d0, &mut a1, &mut b1, &mut c1, &mut d1,
        );
        g2::<SSSE3>(
            &mut a0, &mut b0, &mut c0, &mut d0, &mut a1, &mut b1, &mut c1, &mut d1,
        );

        undiagonalize::<SSSE3>(&mut b0, &mut b1, &mut c0, &mut c1, &mut d0, &mut d1);
    }

    [a0, a1, b0, b1, c0, c1, d0, d1]
}

#[inline(always)]
unsafe fn fill_block<const SSSE3: bool>(
    state: &mut [__m128i; OWORDS_IN_BLOCK],
    ref_block: *const Block,
    next_block: *mut Block,
    with_xor: bool,
) {
    let refp = ref_block.cast::<__m128i>();
    let nextp = next_block.cast::<__m128i>();

    let mut block_xy: [MaybeUninit<__m128i>; OWORDS_IN_BLOCK] =
        [const { MaybeUninit::uninit() }; OWORDS_IN_BLOCK];

    // SAFETY: both pointers are valid for one `Block` (64 `__m128i`), and
    // `loadu`/`storeu` have no alignment requirement.
    unsafe {
        if with_xor {
            for i in 0..OWORDS_IN_BLOCK {
                state[i] = _mm_xor_si128(state[i], _mm_loadu_si128(refp.add(i)));
                block_xy[i] = MaybeUninit::new(_mm_xor_si128(
                    state[i],
                    _mm_loadu_si128(nextp.add(i).cast_const()),
                ));
            }
        } else {
            for i in 0..OWORDS_IN_BLOCK {
                state[i] = _mm_xor_si128(state[i], _mm_loadu_si128(refp.add(i)));
                block_xy[i] = MaybeUninit::new(state[i]);
            }
        }
    }

    for i in 0..8 {
        let base = 8 * i;
        // SAFETY: `base + 7 <= 63`; caller upholds SSE2/SSSE3 contract.
        let r = unsafe {
            blake2_round::<SSSE3>(
                state[base],
                state[base + 1],
                state[base + 2],
                state[base + 3],
                state[base + 4],
                state[base + 5],
                state[base + 6],
                state[base + 7],
            )
        };
        for (k, value) in r.into_iter().enumerate() {
            state[base + k] = value;
        }
    }

    for i in 0..8 {
        // SAFETY: `56 + i <= 63`; caller upholds SSE2/SSSE3 contract.
        let r = unsafe {
            blake2_round::<SSSE3>(
                state[i],
                state[8 + i],
                state[16 + i],
                state[24 + i],
                state[32 + i],
                state[40 + i],
                state[48 + i],
                state[56 + i],
            )
        };
        for (k, value) in r.into_iter().enumerate() {
            state[8 * k + i] = value;
        }
    }

    // SAFETY: all 64 slots of `block_xy` were initialized above; `nextp` is valid for 64 `__m128i`.
    unsafe {
        for i in 0..OWORDS_IN_BLOCK {
            state[i] = _mm_xor_si128(state[i], block_xy[i].assume_init());
            _mm_storeu_si128(nextp.add(i), state[i]);
        }
    }
}

#[inline(always)]
unsafe fn next_addresses<const SSSE3: bool>(address_block: *mut Block, input_block: *mut Block) {
    // SAFETY: `_mm_setzero_si128` is SSE2.
    let zero = unsafe { _mm_setzero_si128() };
    let mut zero_state = [zero; OWORDS_IN_BLOCK];
    let mut zero2_state = [zero; OWORDS_IN_BLOCK];

    // SAFETY: both pointers are valid for one `Block` and distinct; the second
    // `fill_block` call intentionally aliases `ref == next` with `with_xor == false`.
    unsafe {
        (*input_block).0[6] = (*input_block).0[6].wrapping_add(1);
        fill_block::<SSSE3>(
            &mut zero_state,
            input_block.cast_const(),
            address_block,
            false,
        );
        fill_block::<SSSE3>(
            &mut zero2_state,
            address_block.cast_const(),
            address_block,
            false,
        );
    }
}

#[inline(always)]
unsafe fn fill_segment_impl<const SSSE3: bool>(instance: &Instance, mut position: Position) {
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
            // SAFETY: distinct local `Block`s; caller established SSE2/SSSE3.
            unsafe {
                next_addresses::<SSSE3>(&raw mut address_block, &raw mut input_block);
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
            .cast::<__m128i>()
            .cast_const();
        let mut state = [_mm_setzero_si128(); OWORDS_IN_BLOCK];
        for (i, slot) in state.iter_mut().enumerate() {
            *slot = _mm_loadu_si128(p.add(i));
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
                // SAFETY: distinct local `Block`s; caller established SSE2/SSSE3.
                unsafe {
                    next_addresses::<SSSE3>(&raw mut address_block, &raw mut input_block);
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
            fill_block::<SSSE3>(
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

/// SSE2 `fill_segment()`, dispatching to SSSE3 when supported by the CPU.
///
/// # Safety
///
/// The CPU must support SSE2, and all requirements of [`super::FillSegmentFn`] apply.
#[target_feature(enable = "sse2")]
pub(super) unsafe fn fill_segment(instance: &Instance, position: Position) {
    if have_ssse3() {
        // SAFETY: `have_ssse3()` confirmed SSSE3; caller upholds `FillSegmentFn`.
        unsafe { fill_segment_ssse3(instance, position) }
    } else {
        // SAFETY: SSE2 is this function's precondition; caller upholds `FillSegmentFn`.
        unsafe { fill_segment_sse2_only(instance, position) }
    }
}

/// `fill_segment()` using only SSE2 instructions (no SSSE3).
///
/// # Safety
///
/// As [`fill_segment`], requiring only SSE2.
#[target_feature(enable = "sse2")]
unsafe fn fill_segment_sse2_only(instance: &Instance, position: Position) {
    // SAFETY: caller upholds `FillSegmentFn`; `SSSE3 == false` emits pure SSE2.
    unsafe { fill_segment_impl::<false>(instance, position) }
}

/// `fill_segment()` using SSSE3 rotations and `palignr`.
///
/// # Safety
///
/// As [`fill_segment`], and the CPU must support SSSE3.
#[target_feature(enable = "sse2,ssse3")]
unsafe fn fill_segment_ssse3(instance: &Instance, position: Position) {
    // SAFETY: caller guarantees SSSE3 and upholds `FillSegmentFn`.
    unsafe { fill_segment_impl::<true>(instance, position) }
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

    #[target_feature(enable = "sse2")]
    unsafe fn run_sse2_only(prev: &Block, reference: &Block, next: &mut Block, with_xor: bool) {
        // SAFETY: SSE2 enabled above; all three blocks are live.
        unsafe {
            let mut state = [_mm_setzero_si128(); OWORDS_IN_BLOCK];
            let p = prev.as_ptr().cast::<__m128i>();
            for (i, slot) in state.iter_mut().enumerate() {
                *slot = _mm_loadu_si128(p.add(i));
            }
            fill_block::<false>(&mut state, reference, next, with_xor);
        }
    }

    #[target_feature(enable = "sse2,ssse3")]
    unsafe fn run_ssse3(prev: &Block, reference: &Block, next: &mut Block, with_xor: bool) {
        // SAFETY: SSE2 and SSSE3 enabled above; all three blocks are live.
        unsafe {
            let mut state = [_mm_setzero_si128(); OWORDS_IN_BLOCK];
            let p = prev.as_ptr().cast::<__m128i>();
            for (i, slot) in state.iter_mut().enumerate() {
                *slot = _mm_loadu_si128(p.add(i));
            }
            fill_block::<true>(&mut state, reference, next, with_xor);
        }
    }

    #[test]
    fn sse2_and_ssse3_match_scalar() {
        if !std::arch::is_x86_feature_detected!("sse2") {
            return;
        }
        let has_ssse3 = probe_ssse3();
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
                // SAFETY: SSE2 checked above.
                unsafe { run_sse2_only(&prev, &reference, &mut got, with_xor) };
                assert_eq!(got, want, "sse2-only round {round} with_xor={with_xor}");

                if has_ssse3 {
                    let mut got_ssse3 = next;
                    // SAFETY: SSSE3 checked above.
                    unsafe { run_ssse3(&prev, &reference, &mut got_ssse3, with_xor) };
                    assert_eq!(got_ssse3, want, "ssse3 round {round} with_xor={with_xor}");
                }
            }
        }
    }
}
