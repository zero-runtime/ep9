//! AArch64 NEON `fill_block` / `fill_segment` (fused 2-way interleaved 128-bit path).

use core::arch::aarch64::*;
use core::mem::MaybeUninit;

use super::super::block::{Block, Instance, Position};
use super::super::params::{ADDRESSES_IN_BLOCK, OWORDS_IN_BLOCK};

const ADDRESSES_IN_BLOCK_U32: u32 = ADDRESSES_IN_BLOCK as u32;

/// Use `SHL + SRI` for `ror32` when `FEAT_SHA3` is compiled in (fuses with `EOR` into `XAR`);
/// otherwise use `REV64.4s`.
const ROR32_XAR: bool = cfg!(target_feature = "sha3");

#[inline(always)]
unsafe fn zero() -> uint64x2_t {
    // SAFETY: NEON immediate splat touches no memory.
    unsafe { vdupq_n_u64(0) }
}

/// Two independent `fBlaMka`s sharing their operand narrowing via `UZP1` + `UMULL`/`UMULL2`.
#[inline(always)]
unsafe fn f_blamka2(
    x0: uint64x2_t,
    y0: uint64x2_t,
    x1: uint64x2_t,
    y1: uint64x2_t,
) -> (uint64x2_t, uint64x2_t) {
    // SAFETY: NEON intrinsics, no memory accessed.
    unsafe {
        let ux = vuzp1q_u32(vreinterpretq_u32_u64(x0), vreinterpretq_u32_u64(x1));
        let uy = vuzp1q_u32(vreinterpretq_u32_u64(y0), vreinterpretq_u32_u64(y1));
        let z0 = vmull_u32(vget_low_u32(ux), vget_low_u32(uy));
        let z1 = vmull_high_u32(ux, uy);
        (
            vaddq_u64(vaddq_u64(x0, y0), vaddq_u64(z0, z0)),
            vaddq_u64(vaddq_u64(x1, y1), vaddq_u64(z1, z1)),
        )
    }
}

#[inline(always)]
unsafe fn ror32(x: uint64x2_t) -> uint64x2_t {
    if ROR32_XAR {
        // SAFETY: NEON shift/insert.
        unsafe { vsriq_n_u64::<32>(vshlq_n_u64::<32>(x), x) }
    } else {
        // SAFETY: NEON `REV64.4s` swaps 32-bit halves in each 64-bit lane.
        unsafe { vreinterpretq_u64_u32(vrev64q_u32(vreinterpretq_u32_u64(x))) }
    }
}

#[inline(always)]
unsafe fn ror24(x: uint64x2_t) -> uint64x2_t {
    // SAFETY: NEON shift/insert.
    unsafe { vsriq_n_u64::<24>(vshlq_n_u64::<40>(x), x) }
}

#[inline(always)]
unsafe fn ror16(x: uint64x2_t) -> uint64x2_t {
    // SAFETY: NEON shift/insert.
    unsafe { vsriq_n_u64::<16>(vshlq_n_u64::<48>(x), x) }
}

#[inline(always)]
unsafe fn ror63(x: uint64x2_t) -> uint64x2_t {
    // SAFETY: NEON shift/add/xor.
    unsafe { veorq_u64(vshrq_n_u64::<63>(x), vaddq_u64(x, x)) }
}

#[inline(always)]
unsafe fn alignr8(hi: uint64x2_t, lo: uint64x2_t) -> uint64x2_t {
    // SAFETY: NEON `EXT.16b` with constant 8-byte offset.
    unsafe { vextq_u64::<1>(lo, hi) }
}

macro_rules! g1 {
    ($a0:ident, $b0:ident, $c0:ident, $d0:ident,
     $a1:ident, $b1:ident, $c1:ident, $d1:ident) => {{
        ($a0, $a1) = f_blamka2($a0, $b0, $a1, $b1);
        $d0 = ror32(veorq_u64($d0, $a0));
        $d1 = ror32(veorq_u64($d1, $a1));
        ($c0, $c1) = f_blamka2($c0, $d0, $c1, $d1);
        $b0 = ror24(veorq_u64($b0, $c0));
        $b1 = ror24(veorq_u64($b1, $c1));
    }};
}

macro_rules! g2 {
    ($a0:ident, $b0:ident, $c0:ident, $d0:ident,
     $a1:ident, $b1:ident, $c1:ident, $d1:ident) => {{
        ($a0, $a1) = f_blamka2($a0, $b0, $a1, $b1);
        $d0 = ror16(veorq_u64($d0, $a0));
        $d1 = ror16(veorq_u64($d1, $a1));
        ($c0, $c1) = f_blamka2($c0, $d0, $c1, $d1);
        $b0 = ror63(veorq_u64($b0, $c0));
        $b1 = ror63(veorq_u64($b1, $c1));
    }};
}

macro_rules! diagonalize {
    ($a0:ident, $b0:ident, $c0:ident, $d0:ident,
     $a1:ident, $b1:ident, $c1:ident, $d1:ident) => {{
        let t0 = alignr8($b1, $b0);
        let t1 = alignr8($b0, $b1);
        $b0 = t0;
        $b1 = t1;
        core::mem::swap(&mut $c0, &mut $c1);
        let t0 = alignr8($d1, $d0);
        let t1 = alignr8($d0, $d1);
        $d0 = t1;
        $d1 = t0;
    }};
}

macro_rules! undiagonalize {
    ($a0:ident, $b0:ident, $c0:ident, $d0:ident,
     $a1:ident, $b1:ident, $c1:ident, $d1:ident) => {{
        let t0 = alignr8($b0, $b1);
        let t1 = alignr8($b1, $b0);
        $b0 = t0;
        $b1 = t1;
        core::mem::swap(&mut $c0, &mut $c1);
        let t0 = alignr8($d0, $d1);
        let t1 = alignr8($d1, $d0);
        $d0 = t1;
        $d1 = t0;
    }};
}

macro_rules! round8x2 {
    ($a0:ident, $a1:ident, $b0:ident, $b1:ident, $c0:ident, $c1:ident, $d0:ident, $d1:ident,
     $e0:ident, $e1:ident, $f0:ident, $f1:ident, $g0:ident, $g1v:ident, $h0:ident, $h1:ident) => {{
        g1!($a0, $b0, $c0, $d0, $a1, $b1, $c1, $d1);
        g1!($e0, $f0, $g0, $h0, $e1, $f1, $g1v, $h1);
        g2!($a0, $b0, $c0, $d0, $a1, $b1, $c1, $d1);
        g2!($e0, $f0, $g0, $h0, $e1, $f1, $g1v, $h1);

        diagonalize!($a0, $b0, $c0, $d0, $a1, $b1, $c1, $d1);
        diagonalize!($e0, $f0, $g0, $h0, $e1, $f1, $g1v, $h1);

        g1!($a0, $b0, $c0, $d0, $a1, $b1, $c1, $d1);
        g1!($e0, $f0, $g0, $h0, $e1, $f1, $g1v, $h1);
        g2!($a0, $b0, $c0, $d0, $a1, $b1, $c1, $d1);
        g2!($e0, $f0, $g0, $h0, $e1, $f1, $g1v, $h1);

        undiagonalize!($a0, $b0, $c0, $d0, $a1, $b1, $c1, $d1);
        undiagonalize!($e0, $f0, $g0, $h0, $e1, $f1, $g1v, $h1);
    }};
}

macro_rules! col_group2 {
    ($s:expr, $xy:expr, $refp:expr, $nextp:expr, $with_xor:expr,
     $i0:expr, $i1:expr, $i2:expr, $i3:expr, $i4:expr, $i5:expr, $i6:expr, $i7:expr,
     $i8:expr, $i9:expr, $i10:expr, $i11:expr, $i12:expr, $i13:expr, $i14:expr, $i15:expr) => {{
        let mut a0 = veorq_u64($s[$i0], vld1q_u64($refp.add(2 * $i0)));
        let mut a1 = veorq_u64($s[$i1], vld1q_u64($refp.add(2 * $i1)));
        let mut b0 = veorq_u64($s[$i2], vld1q_u64($refp.add(2 * $i2)));
        let mut b1 = veorq_u64($s[$i3], vld1q_u64($refp.add(2 * $i3)));
        let mut c0 = veorq_u64($s[$i4], vld1q_u64($refp.add(2 * $i4)));
        let mut c1 = veorq_u64($s[$i5], vld1q_u64($refp.add(2 * $i5)));
        let mut d0 = veorq_u64($s[$i6], vld1q_u64($refp.add(2 * $i6)));
        let mut d1 = veorq_u64($s[$i7], vld1q_u64($refp.add(2 * $i7)));
        let mut e0 = veorq_u64($s[$i8], vld1q_u64($refp.add(2 * $i8)));
        let mut e1 = veorq_u64($s[$i9], vld1q_u64($refp.add(2 * $i9)));
        let mut f0 = veorq_u64($s[$i10], vld1q_u64($refp.add(2 * $i10)));
        let mut f1 = veorq_u64($s[$i11], vld1q_u64($refp.add(2 * $i11)));
        let mut g0 = veorq_u64($s[$i12], vld1q_u64($refp.add(2 * $i12)));
        let mut g1v = veorq_u64($s[$i13], vld1q_u64($refp.add(2 * $i13)));
        let mut h0 = veorq_u64($s[$i14], vld1q_u64($refp.add(2 * $i14)));
        let mut h1 = veorq_u64($s[$i15], vld1q_u64($refp.add(2 * $i15)));

        if $with_xor {
            $xy[$i0] = MaybeUninit::new(veorq_u64(a0, vld1q_u64($nextp.add(2 * $i0))));
            $xy[$i1] = MaybeUninit::new(veorq_u64(a1, vld1q_u64($nextp.add(2 * $i1))));
            $xy[$i2] = MaybeUninit::new(veorq_u64(b0, vld1q_u64($nextp.add(2 * $i2))));
            $xy[$i3] = MaybeUninit::new(veorq_u64(b1, vld1q_u64($nextp.add(2 * $i3))));
            $xy[$i4] = MaybeUninit::new(veorq_u64(c0, vld1q_u64($nextp.add(2 * $i4))));
            $xy[$i5] = MaybeUninit::new(veorq_u64(c1, vld1q_u64($nextp.add(2 * $i5))));
            $xy[$i6] = MaybeUninit::new(veorq_u64(d0, vld1q_u64($nextp.add(2 * $i6))));
            $xy[$i7] = MaybeUninit::new(veorq_u64(d1, vld1q_u64($nextp.add(2 * $i7))));
            $xy[$i8] = MaybeUninit::new(veorq_u64(e0, vld1q_u64($nextp.add(2 * $i8))));
            $xy[$i9] = MaybeUninit::new(veorq_u64(e1, vld1q_u64($nextp.add(2 * $i9))));
            $xy[$i10] = MaybeUninit::new(veorq_u64(f0, vld1q_u64($nextp.add(2 * $i10))));
            $xy[$i11] = MaybeUninit::new(veorq_u64(f1, vld1q_u64($nextp.add(2 * $i11))));
            $xy[$i12] = MaybeUninit::new(veorq_u64(g0, vld1q_u64($nextp.add(2 * $i12))));
            $xy[$i13] = MaybeUninit::new(veorq_u64(g1v, vld1q_u64($nextp.add(2 * $i13))));
            $xy[$i14] = MaybeUninit::new(veorq_u64(h0, vld1q_u64($nextp.add(2 * $i14))));
            $xy[$i15] = MaybeUninit::new(veorq_u64(h1, vld1q_u64($nextp.add(2 * $i15))));
        } else {
            $xy[$i0] = MaybeUninit::new(a0);
            $xy[$i1] = MaybeUninit::new(a1);
            $xy[$i2] = MaybeUninit::new(b0);
            $xy[$i3] = MaybeUninit::new(b1);
            $xy[$i4] = MaybeUninit::new(c0);
            $xy[$i5] = MaybeUninit::new(c1);
            $xy[$i6] = MaybeUninit::new(d0);
            $xy[$i7] = MaybeUninit::new(d1);
            $xy[$i8] = MaybeUninit::new(e0);
            $xy[$i9] = MaybeUninit::new(e1);
            $xy[$i10] = MaybeUninit::new(f0);
            $xy[$i11] = MaybeUninit::new(f1);
            $xy[$i12] = MaybeUninit::new(g0);
            $xy[$i13] = MaybeUninit::new(g1v);
            $xy[$i14] = MaybeUninit::new(h0);
            $xy[$i15] = MaybeUninit::new(h1);
        }

        round8x2!(
            a0, a1, b0, b1, c0, c1, d0, d1, e0, e1, f0, f1, g0, g1v, h0, h1
        );

        $s[$i0] = a0;
        $s[$i1] = a1;
        $s[$i2] = b0;
        $s[$i3] = b1;
        $s[$i4] = c0;
        $s[$i5] = c1;
        $s[$i6] = d0;
        $s[$i7] = d1;
        $s[$i8] = e0;
        $s[$i9] = e1;
        $s[$i10] = f0;
        $s[$i11] = f1;
        $s[$i12] = g0;
        $s[$i13] = g1v;
        $s[$i14] = h0;
        $s[$i15] = h1;
    }};
}

macro_rules! row_group2 {
    ($s:expr, $xy:expr, $nextp:expr,
     $i0:expr, $i1:expr, $i2:expr, $i3:expr, $i4:expr, $i5:expr, $i6:expr, $i7:expr,
     $i8:expr, $i9:expr, $i10:expr, $i11:expr, $i12:expr, $i13:expr, $i14:expr, $i15:expr) => {{
        let mut a0 = $s[$i0];
        let mut a1 = $s[$i1];
        let mut b0 = $s[$i2];
        let mut b1 = $s[$i3];
        let mut c0 = $s[$i4];
        let mut c1 = $s[$i5];
        let mut d0 = $s[$i6];
        let mut d1 = $s[$i7];
        let mut e0 = $s[$i8];
        let mut e1 = $s[$i9];
        let mut f0 = $s[$i10];
        let mut f1 = $s[$i11];
        let mut g0 = $s[$i12];
        let mut g1v = $s[$i13];
        let mut h0 = $s[$i14];
        let mut h1 = $s[$i15];

        round8x2!(
            a0, a1, b0, b1, c0, c1, d0, d1, e0, e1, f0, f1, g0, g1v, h0, h1
        );

        a0 = veorq_u64(a0, $xy[$i0].assume_init());
        a1 = veorq_u64(a1, $xy[$i1].assume_init());
        b0 = veorq_u64(b0, $xy[$i2].assume_init());
        b1 = veorq_u64(b1, $xy[$i3].assume_init());
        c0 = veorq_u64(c0, $xy[$i4].assume_init());
        c1 = veorq_u64(c1, $xy[$i5].assume_init());
        d0 = veorq_u64(d0, $xy[$i6].assume_init());
        d1 = veorq_u64(d1, $xy[$i7].assume_init());
        e0 = veorq_u64(e0, $xy[$i8].assume_init());
        e1 = veorq_u64(e1, $xy[$i9].assume_init());
        f0 = veorq_u64(f0, $xy[$i10].assume_init());
        f1 = veorq_u64(f1, $xy[$i11].assume_init());
        g0 = veorq_u64(g0, $xy[$i12].assume_init());
        g1v = veorq_u64(g1v, $xy[$i13].assume_init());
        h0 = veorq_u64(h0, $xy[$i14].assume_init());
        h1 = veorq_u64(h1, $xy[$i15].assume_init());

        $s[$i0] = a0;
        $s[$i1] = a1;
        $s[$i2] = b0;
        $s[$i3] = b1;
        $s[$i4] = c0;
        $s[$i5] = c1;
        $s[$i6] = d0;
        $s[$i7] = d1;
        $s[$i8] = e0;
        $s[$i9] = e1;
        $s[$i10] = f0;
        $s[$i11] = f1;
        $s[$i12] = g0;
        $s[$i13] = g1v;
        $s[$i14] = h0;
        $s[$i15] = h1;

        vst1q_u64($nextp.add(2 * $i0), a0);
        vst1q_u64($nextp.add(2 * $i1), a1);
        vst1q_u64($nextp.add(2 * $i2), b0);
        vst1q_u64($nextp.add(2 * $i3), b1);
        vst1q_u64($nextp.add(2 * $i4), c0);
        vst1q_u64($nextp.add(2 * $i5), c1);
        vst1q_u64($nextp.add(2 * $i6), d0);
        vst1q_u64($nextp.add(2 * $i7), d1);
        vst1q_u64($nextp.add(2 * $i8), e0);
        vst1q_u64($nextp.add(2 * $i9), e1);
        vst1q_u64($nextp.add(2 * $i10), f0);
        vst1q_u64($nextp.add(2 * $i11), f1);
        vst1q_u64($nextp.add(2 * $i12), g0);
        vst1q_u64($nextp.add(2 * $i13), g1v);
        vst1q_u64($nextp.add(2 * $i14), h0);
        vst1q_u64($nextp.add(2 * $i15), h1);
    }};
}

type State = [uint64x2_t; OWORDS_IN_BLOCK];

#[inline(always)]
unsafe fn zero_state() -> State {
    // SAFETY: NEON splat is always valid inside a NEON entry point.
    [unsafe { zero() }; OWORDS_IN_BLOCK]
}

#[inline(always)]
unsafe fn fill_block(
    state: &mut State,
    ref_block: *const u64,
    next_block: *mut u64,
    with_xor: bool,
) {
    // SAFETY: caller guarantees `ref_block` and `next_block` cover a whole 1 KiB block;
    // all 64 slots of `block_xy` are initialized in `col_group2!` before `row_group2!`.
    unsafe {
        let mut block_xy: [MaybeUninit<uint64x2_t>; OWORDS_IN_BLOCK] =
            [const { MaybeUninit::uninit() }; OWORDS_IN_BLOCK];
        let refp = ref_block;
        let nextp = next_block.cast_const();

        col_group2!(
            state, block_xy, refp, nextp, with_xor, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13,
            14, 15
        );
        col_group2!(
            state, block_xy, refp, nextp, with_xor, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27,
            28, 29, 30, 31
        );
        col_group2!(
            state, block_xy, refp, nextp, with_xor, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43,
            44, 45, 46, 47
        );
        col_group2!(
            state, block_xy, refp, nextp, with_xor, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59,
            60, 61, 62, 63
        );

        row_group2!(
            state, block_xy, next_block, 0, 8, 16, 24, 32, 40, 48, 56, 1, 9, 17, 25, 33, 41, 49, 57
        );
        row_group2!(
            state, block_xy, next_block, 2, 10, 18, 26, 34, 42, 50, 58, 3, 11, 19, 27, 35, 43, 51,
            59
        );
        row_group2!(
            state, block_xy, next_block, 4, 12, 20, 28, 36, 44, 52, 60, 5, 13, 21, 29, 37, 45, 53,
            61
        );
        row_group2!(
            state, block_xy, next_block, 6, 14, 22, 30, 38, 46, 54, 62, 7, 15, 23, 31, 39, 47, 55,
            63
        );
    }
}

#[inline(always)]
unsafe fn next_addresses(address_block: &mut Block, input_block: &mut Block) {
    // SAFETY: both pointers come from live `&mut Block`s (valid for 1 KiB).
    unsafe {
        let mut zero_block: State = zero_state();
        let mut zero2_block: State = zero_state();
        input_block.0[6] = input_block.0[6].wrapping_add(1);
        let address = address_block.as_mut_ptr();
        fill_block(&mut zero_block, input_block.as_ptr(), address, false);
        fill_block(&mut zero2_block, address.cast_const(), address, false);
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

    // SAFETY: offsets stay within `instance.memory_len()` per `FillSegmentFn` contract.
    unsafe {
        let mut state: State = zero_state();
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

        let prev_ptr = instance.block_ptr(prev_offset).cast::<u64>();
        for (i, slot) in state.iter_mut().enumerate() {
            *slot = vld1q_u64(prev_ptr.add(2 * i));
        }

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
                instance.block_ptr(prev_offset).cast::<u64>().read()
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

            let ref_ptr = instance.block_ptr(ref_offset).cast::<u64>().cast_const();
            let curr_ptr = instance.block_ptr(curr_offset).cast::<u64>();
            fill_block(&mut state, ref_ptr, curr_ptr, with_xor);

            i += 1;
            curr_offset = curr_offset.wrapping_add(1);
            prev_offset = prev_offset.wrapping_add(1);
        }
    }
}

/// NEON `fill_segment()`.
///
/// # Safety
///
/// The CPU must support NEON, and all requirements of [`super::FillSegmentFn`] apply.
#[target_feature(enable = "neon")]
pub(super) unsafe fn fill_segment(instance: &Instance, position: Position) {
    // SAFETY: forwarded from caller.
    unsafe { fill_segment_impl(instance, position) }
}
