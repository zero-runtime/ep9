//! The element loops of the TypedArray builtins on the memory of the view (lane builtin-map).
//!
//! ```text
//! the builtin (typed_array/*.rs)                      this file
//! while k < end {
//!     let n = cx.typed_fill(o, k, end, value);        the next elements in one loop: at most CHUNK,
//!     if n == 0 { the spec steps of index k; n = 1 }  0 if a condition below does not hold
//!     k += n; cx.typed_poll(n)?;                      the interrupt budget units of n elements
//! }
//! ```
//!
//! | Condition | Why |
//! |---|---|
//! | the human fast paths are on | FASTDIFF compares both ways |
//! | the view is in bounds and its buffer is not detached, tested at each call | JS can run between two calls (a conversion, a callback, an interrupt) |
//! | the buffer is no SharedArrayBuffer | other threads write there: each element needs its own racy access |
//! | the range is inside the length of now | an index past it is no element |
//! | the machine is little-endian, the elements are aligned | the memory is read as numbers |
//!
//! No function here runs JS, and a conversion that can run it is the caller's (`fill` gets a value that is
//! a Number or a BigInt). Two views can share bytes, so no reference to elements lives longer than one
//! loop over one view; a copy from one view to another goes through a buffer on the stack.

use ep9_heap::Slot;
use ep9_value::JsResult;

use super::ready::{self, At, Builtin};
use super::{Cx, JsArray, JsObject, Local};
use crate::array_buffer as ab;
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::frame::UNDEFINED;
use crate::key::Probe;
use crate::object::{self, obj};
use crate::runtime::{Root, Runtime};
#[cfg(any(target_arch = "x86_64", test))]
use crate::string::search::{Kernel, Path};
use crate::typed_array as ta;
use crate::{
    accessor, atoms::Atom, bigint, call, conv, elements, kinds, props, shape, shape_cache, symbol,
};

/// The most elements of one call: between two of them the caller polls.
const CHUNK: usize = 1 << 16;

/// The numbers that go through the stack at once.
const BLOCK: usize = 128;

/// The numbers that a small block holds.
const FEW: usize = 8;

/// The elements of a view in memory: `len` elements of the type `t` (a Table 71 row) from `at` on.
#[derive(Clone, Copy)]
struct Span {
    at: *mut u8,
    len: usize,
    t: u8,
}

/// The elements of the view `o`, if the conditions of the module docs hold. Not a GC point; the span is
/// valid as long as no JS runs and nothing allocates.
#[inline]
fn span(rt: &Runtime, o: u64) -> Option<Span> {
    if !cfg!(target_endian = "little") || !call::human_fast_paths(rt) || !kinds::is_view(o) {
        return None;
    }
    if ab::is_shared(ta::buffer_of(o)) {
        return None;
    }
    let len = usize::try_from(ta::length(rt, o)?).ok()?;
    let (at, t) = (ta::data_of(o), ta::element_type(o));
    // (each size is a power of 2; a division here cost as much as the rest of a short copy)
    let aligned = at.addr() & (ab::elem_size(t) - 1) == 0;
    (len > 0 && !at.is_null() && aligned).then_some(Span { at, len, t })
}

impl Span {
    /// The elements `from..to`, or `None` if they are not all here.
    #[inline(always)]
    fn part(self, from: u64, to: u64) -> Option<Span> {
        if from >= to || to > self.len as u64 {
            return None;
        }
        Some(Span {
            at: self.at.wrapping_add(from as usize * ab::elem_size(self.t)),
            len: (to - from) as usize,
            t: self.t,
        })
    }

    /// The first [`CHUNK`] elements.
    #[inline(always)]
    fn chunk(self) -> Span {
        Span {
            len: self.len.min(CHUNK),
            ..self
        }
    }

    /// The elements as a slice of `T`, whose size is that of the element type and which has no invalid
    /// bytes.
    ///
    /// # Safety
    /// No other reference to these bytes lives as long as `'a`, and nothing detaches the buffer.
    #[inline(always)]
    unsafe fn all<'a, T: Element>(self) -> &'a mut [T] {
        debug_assert_eq!(size_of::<T>(), ab::elem_size(self.t));
        // SAFETY: `span` checked the range (inside the live store of a buffer that no other thread sees)
        // and the alignment; the caller has the only reference.
        unsafe { core::slice::from_raw_parts_mut(self.at.cast::<T>(), self.len) }
    }
}

/// The Rust type of the elements of a type, with the conversions of a load and of a store.
trait Element: Copy + PartialEq {
    /// RawBytesToNumeric (§25.1.3.15): a Number.
    fn load(self) -> f64;
    /// NumericToRawBytes (§25.1.3.17) of a Number.
    fn store(x: f64) -> Self;
    /// NumericToRawBytes (§25.1.3.17) of an int32 Number without going through f64.
    fn from_i32(x: i32) -> Self;
}

/// ToInt32 with the fast case first: a truncation modulo 2^32.
#[inline(always)]
fn low_bits(x: f64) -> u32 {
    // Below 2^53 the truncated value fits an i64. (NaN is no `<`.)
    if x.abs() < 9_007_199_254_740_992.0 {
        x as i64 as u32
    } else {
        ep9_value::to_uint32(x)
    }
}

macro_rules! integers {
    ($($t:ty),*) => {$(
        impl Element for $t {
            #[inline(always)]
            fn load(self) -> f64 {
                f64::from(self)
            }
            #[inline(always)]
            fn store(x: f64) -> $t {
                low_bits(x) as $t
            }
            #[inline(always)]
            fn from_i32(x: i32) -> $t {
                x as $t
            }
        }
    )*};
}

integers!(i8, u8, i16, u16, i32, u32);

/// An element of a Uint8ClampedArray.
#[derive(Clone, Copy, PartialEq)]
#[repr(transparent)]
struct Clamped(u8);

impl Element for Clamped {
    #[inline(always)]
    fn load(self) -> f64 {
        f64::from(self.0)
    }
    #[inline(always)]
    fn store(x: f64) -> Clamped {
        Clamped(ab::number_to_raw(2, x) as u8)
    }
    #[inline(always)]
    fn from_i32(x: i32) -> Clamped {
        Clamped(x.clamp(0, 255) as u8)
    }
}

/// The bits of a Float16Array element.
#[derive(Clone, Copy, PartialEq)]
#[repr(transparent)]
struct Half(u16);

impl Element for Half {
    #[inline(always)]
    fn load(self) -> f64 {
        ep9_math::f16::from_bits(self.0)
    }
    #[inline(always)]
    fn store(x: f64) -> Half {
        Half(ep9_math::f16::to_bits(x))
    }
    #[inline(always)]
    fn from_i32(x: i32) -> Half {
        Half(ep9_math::f16::to_bits(f64::from(x)))
    }
}

impl Element for f32 {
    #[inline(always)]
    fn load(self) -> f64 {
        f64::from(self)
    }
    #[inline(always)]
    fn store(x: f64) -> f32 {
        // One NaN for each type.
        if x.is_nan() { f32::NAN } else { x as f32 }
    }
    #[inline(always)]
    fn from_i32(x: i32) -> f32 {
        // Every i32 is exact in f64, so `x as f32` performs the exact same single rounding as
        // `f64::from(x) as f32`.
        x as f32
    }
}

impl Element for f64 {
    #[inline(always)]
    fn load(self) -> f64 {
        self
    }
    #[inline(always)]
    fn store(x: f64) -> f64 {
        if x.is_nan() { f64::NAN } else { x }
    }
    #[inline(always)]
    fn from_i32(x: i32) -> f64 {
        f64::from(x)
    }
}

/// `$body` with `$T` as the [`Element`] type of the element type `$t`; `$big` for the BigInt types.
macro_rules! with_type {
    ($t:expr, $T:ident => $body:expr, $big:expr) => {
        match $t {
            0 => {
                type $T = i8;
                $body
            }
            1 => {
                type $T = u8;
                $body
            }
            2 => {
                type $T = Clamped;
                $body
            }
            3 => {
                type $T = i16;
                $body
            }
            4 => {
                type $T = u16;
                $body
            }
            5 => {
                type $T = i32;
                $body
            }
            6 => {
                type $T = u32;
                $body
            }
            9 => {
                type $T = Half;
                $body
            }
            10 => {
                type $T = f32;
                $body
            }
            11 => {
                type $T = f64;
                $body
            }
            _ => $big,
        }
    };
}

/// The index of the first of `s` that `hit` takes: blocks with no early exit, which the compiler makes
/// into vector loops, then the place in the block.
#[inline(always)]
fn first<T: Copy>(s: &[T], hit: impl Fn(T) -> bool) -> Option<usize> {
    const N: usize = 64;
    let (blocks, rest) = s.as_chunks::<N>();
    let mut at = 0;
    for block in blocks {
        if block.iter().fold(false, |any, &x| any | hit(x)) {
            return block.iter().position(|&x| hit(x)).map(|i| at + i);
        }
        at += N;
    }
    rest.iter().position(|&x| hit(x)).map(|i| at + i)
}

/// [`first`] from the end.
#[inline(always)]
fn last<T: Copy>(s: &[T], hit: impl Fn(T) -> bool) -> Option<usize> {
    const N: usize = 64;
    let mut end = s.len();
    while end >= N {
        let block = &s[end - N..end];
        if block.iter().fold(false, |any, &x| any | hit(x)) {
            return block.iter().rposition(|&x| hit(x)).map(|i| end - N + i);
        }
        end -= N;
    }
    s[..end].iter().rposition(|&x| hit(x))
}

/// The index of the first (`up`) or last element equal to `x`, with a body for AVX2 where the CPU has it.
fn find<T: Copy + PartialEq>(s: &[T], x: T, up: bool) -> Option<usize> {
    #[inline(always)]
    fn body<T: Copy + PartialEq>(s: &[T], x: T, up: bool) -> Option<usize> {
        if up {
            first(s, |y| y == x)
        } else {
            last(s, |y| y == x)
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx2")]
        fn wide<T: Copy + PartialEq>(s: &[T], x: T, up: bool) -> Option<usize> {
            body(s, x, up)
        }
        if crate::string::search::Kernel::detect().path() == crate::string::search::Path::Avx2 {
            // SAFETY: the detection says that this CPU has AVX2.
            return unsafe { wide(s, x, up) };
        }
    }
    body(s, x, up)
}

/// The element of the type `T` that equals the Number `x` (by IsStrictlyEqual), if there is one.
#[inline(always)]
fn exact<T: Element>(x: f64) -> Option<T> {
    let e = T::store(x);
    (e.load() == x).then_some(e)
}

/// What [`Cx::typed_find`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypedFind {
    /// The index of the element.
    Found(u64),
    /// No element of the range is equal.
    Absent,
    /// The caller runs its own steps.
    Steps,
}

/// Stores the elements of the dense Array `a` from the index `from` on to `d`, `B` at once, as long as they are Numbers:
/// the count of the elements that are done. Not a GC point.
fn store_numbers<const B: usize>(rt: &Runtime, d: Span, a: u64, from: u64) -> usize {
    let mut block = [0.0; B];
    let mut done = 0;
    while done < d.len {
        let want = B.min(d.len - done);
        let n = super::dense::numbers(rt, a, from + done as u64, &mut block[..want]);
        if let Some(d) = d.part(done as u64, (done + n) as u64) {
            store(d, &block[..n]);
        }
        done += n;
        if n < want {
            break;
        }
    }
    done
}

/// The dense element slots of the Array `a` from `from` (up to `max_len` elements) and whether
/// its backing cell is `ELEMENTS_DOUBLE`. `None` for non-Arrays, dictionary elements, or `from`
/// at or past the populated dense range. Not a GC point.
#[inline(always)]
fn dense_words<'a>(a: u64, from: u64, max_len: usize) -> Option<(&'a [Slot], bool)> {
    if !kinds::is_array(a) {
        return None;
    }
    let kind = elements::kind_of(a);
    match elements::storage(kind) {
        Some(elements::Storage::Values | elements::Storage::Doubles) => {}
        _ => return None,
    }
    let e = object::rd(object::cell(a), obj::ELEMENTS);
    if e == UNDEFINED {
        return None;
    }
    let cell = object::cell(e);
    // SAFETY: `cell` is the live elements cell of `a` (ELEMENTS or ELEMENTS_DOUBLE).
    let doubles = unsafe { cell.header() }.kind() == kinds::ELEMENTS_DOUBLE.get();
    let cap = object::rd_i32(cell, object::elems::CAPACITY) as u32;
    let end = object::array_len(a).min(cap);
    let start = u32::try_from(from).ok()?;
    if start >= end {
        return None;
    }
    let n = ((end - start) as usize).min(max_len);
    const _: () = assert!(object::elems::DATA == object::delems::DATA);
    // SAFETY: `[start, start + n)` lies inside the live elements cell (`cap >= end`).
    let words = unsafe { cell.slots(object::elems::DATA + 8 * start as usize, n) };
    Some((words, doubles))
}

/// Direct `ELEMENTS` (`Slot`) -> `T` loop: validates 8 int32 words at a time via a single
/// bitwise AND with `NUMBER_TAG`, falling back per-word for doubles and bailing on holes or
/// non-numbers.
#[inline(always)]
fn store_dense_values<T: Element>(dst: &mut [T], words: &[Slot]) -> usize {
    const TAG: u64 = ep9_value::encoding::NUMBER_TAG;
    let n = dst.len().min(words.len());
    let mut i = 0;
    while i < n {
        if i + 8 <= n {
            let w0 = words[i].bits();
            let w1 = words[i + 1].bits();
            let w2 = words[i + 2].bits();
            let w3 = words[i + 3].bits();
            let w4 = words[i + 4].bits();
            let w5 = words[i + 5].bits();
            let w6 = words[i + 6].bits();
            let w7 = words[i + 7].bits();
            if (w0 & w1 & w2 & w3 & w4 & w5 & w6 & w7 & TAG) == TAG {
                dst[i] = T::from_i32(w0 as i32);
                dst[i + 1] = T::from_i32(w1 as i32);
                dst[i + 2] = T::from_i32(w2 as i32);
                dst[i + 3] = T::from_i32(w3 as i32);
                dst[i + 4] = T::from_i32(w4 as i32);
                dst[i + 5] = T::from_i32(w5 as i32);
                dst[i + 6] = T::from_i32(w6 as i32);
                dst[i + 7] = T::from_i32(w7 as i32);
                i += 8;
                continue;
            }
        }
        let stop = (i + 8).min(n);
        while i < stop {
            let w = words[i].bits();
            if (w & TAG) == TAG {
                dst[i] = T::from_i32(w as i32);
            } else if let Some(x) = conv::as_number(w) {
                dst[i] = T::store(x);
            } else {
                return i;
            }
            i += 1;
        }
    }
    n
}

/// Direct `ELEMENTS_DOUBLE` -> `T` loop, bailing on `delems::HOLE`.
#[inline(always)]
fn store_dense_doubles<T: Element>(dst: &mut [T], words: &[Slot]) -> usize {
    let n = dst.len().min(words.len());
    for i in 0..n {
        let w = words[i].bits();
        if w == object::delems::HOLE {
            return i;
        }
        dst[i] = T::store(f64::from_bits(w));
    }
    n
}

/// Stores the Numbers of the dense Array `a` from `from` directly into `d` with no intermediate
/// `[f64; B]` buffer. Returns the count of elements stored. Not a GC point.
fn store_dense(d: Span, a: u64, from: u64) -> usize {
    let Some((words, doubles)) = dense_words(a, from, d.len) else {
        return 0;
    };
    with_type!(
        d.t,
        T => {
            // SAFETY: `d` is a live non-shared TypedArray span; `words` belongs to a separate
            // JS Array elements cell, so the two memory ranges cannot alias.
            let dst = unsafe { d.all::<T>() };
            if doubles {
                store_dense_doubles(dst, words)
            } else {
                store_dense_values(dst, words)
            }
        },
        0
    )
}

/// True when NEON SIMD kernels should run on aarch64: unconditionally true in production
/// builds (`target_feature = "neon"` is architectural on aarch64), and respects `with_path` in
/// unit tests so tests can compare SIMD against scalar.
#[cfg(all(
    target_arch = "aarch64",
    target_feature = "neon",
    target_endian = "little"
))]
#[inline(always)]
fn use_neon() -> bool {
    #[cfg(test)]
    {
        Kernel::detect().path() == Path::Neon
    }
    #[cfg(not(test))]
    {
        true
    }
}

/// Copies `n` bytes from `src` to `dst` (overlapping allowed). Uses cache-line-aligned wide
/// SIMD loops for medium non-overlapping spans (AVX-512 256B/iter or AVX2 128B/iter on x86-64;
/// NEON 128B/iter on aarch64), falling back to `crate::block::copy` otherwise.
///
/// # Safety
/// As `core::ptr::copy`.
#[inline]
unsafe fn copy_bytes_fast(src: *const u8, dst: *mut u8, n: usize) {
    #[cfg(target_arch = "x86_64")]
    if (128..1 << 20).contains(&n)
        && src.addr().abs_diff(dst.addr()) >= n
        && Kernel::detect().path() == Path::Avx2
    {
        if ep9_platform::simd::has(ep9_platform::simd::AVX512_POPCNT) {
            // SAFETY: CPU has AVX-512F (`AVX512_POPCNT`), ranges are valid and disjoint, `n >= 128`.
            return unsafe { simd_x86::copy_avx512(src, dst, n) };
        }
        // SAFETY: CPU has AVX2 (`Kernel::detect`), ranges are valid and disjoint, `n >= 128`.
        return unsafe { simd_x86::copy_avx2(src, dst, n) };
    }
    #[cfg(all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ))]
    if (128..1 << 20).contains(&n) && src.addr().abs_diff(dst.addr()) >= n && use_neon() {
        // SAFETY: NEON is enabled for this build, ranges are valid and disjoint, `n >= 128`.
        return unsafe { simd_arm::copy_neon(src, dst, n) };
    }
    // SAFETY: caller contract.
    unsafe { crate::block::copy(src, dst, n) };
}

/// Fills `s` with the low `elem_size(s.t)` bytes of `raw` repeated across all `s.len` elements.
/// Uses cache-line-aligned wide SIMD loops for medium spans to avoid slow `rep stosb` / PLT
/// `memset` overhead and cache-line store splits.
///
/// # Safety
/// `s` is a valid exclusive span inside a live non-shared buffer store, aligned to `elem_size(s.t)`.
#[inline]
unsafe fn fill_span_fast(s: Span, raw: u64) {
    let elem_sz = ab::elem_size(s.t);
    let bytes = s.len * elem_sz;
    #[cfg(target_arch = "x86_64")]
    if (128..1 << 20).contains(&bytes) && Kernel::detect().path() == Path::Avx2 {
        if ep9_platform::simd::has(ep9_platform::simd::AVX512_POPCNT) {
            // SAFETY: CPU has AVX-512F, `s` has `bytes >= 128` aligned to `elem_sz`.
            return unsafe { simd_x86::fill_avx512(s.at, bytes, elem_sz, raw) };
        }
        // SAFETY: CPU has AVX2 (`Kernel::detect`), `s` has `bytes >= 128` aligned to `elem_sz`.
        return unsafe { simd_x86::fill_avx2(s.at, bytes, elem_sz, raw) };
    }
    #[cfg(all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ))]
    if (64..1 << 20).contains(&bytes) && use_neon() {
        // SAFETY: NEON is enabled, `s` has `bytes >= 64` aligned to `elem_sz`.
        return unsafe { simd_arm::fill_neon(s.at, bytes, elem_sz, raw) };
    }
    // SAFETY: caller contract; no other reference to these bytes exists.
    unsafe {
        match elem_sz {
            1 => bytes_of::<u8>(s).fill(raw as u8),
            2 => bytes_of::<u16>(s).fill(raw as u16),
            4 => bytes_of::<u32>(s).fill(raw as u32),
            _ => bytes_of::<u64>(s).fill(raw),
        }
    }
}

/// Resolves the byte pointers and byte count for a same-type `typed_move` between `target` and
/// `source`, reading `span` only once when `target == source` (`copyWithin`). Not a GC point.
#[inline(always)]
fn move_ranges(
    rt: &Runtime,
    target: u64,
    to: u64,
    source: u64,
    from: u64,
    n: u64,
) -> Option<(*const u8, *mut u8, usize)> {
    if n == 0 || !cfg!(target_endian = "little") || !call::human_fast_paths(rt) {
        return None;
    }
    if target == source {
        let s = span(rt, target)?;
        let len = s.len as u64;
        if to.checked_add(n).is_none_or(|e| e > len) || from.checked_add(n).is_none_or(|e| e > len)
        {
            return None;
        }
        let esz = ab::elem_size(s.t);
        let src = s.at.wrapping_add(from as usize * esz).cast_const();
        let dst = s.at.wrapping_add(to as usize * esz);
        return Some((src, dst, n as usize * esz));
    }
    if !kinds::is_view(target) || !kinds::is_view(source) {
        return None;
    }
    let tk = kinds::cell_kind(target);
    if tk != kinds::cell_kind(source) {
        return None;
    }
    if ab::is_shared(ta::buffer_of(target)) || ab::is_shared(ta::buffer_of(source)) {
        return None;
    }
    let d_len = ta::length(rt, target)?;
    let s_len = ta::length(rt, source)?;
    if to.checked_add(n).is_none_or(|e| e > d_len) || from.checked_add(n).is_none_or(|e| e > s_len)
    {
        return None;
    }
    let (d_at, s_at) = (ta::data_of(target), ta::data_of(source));
    if d_at.is_null() || s_at.is_null() {
        return None;
    }
    let esz = ab::elem_size(tk - kinds::INT8_VIEW.get());
    let src = s_at.wrapping_add(from as usize * esz).cast_const();
    let dst = d_at.wrapping_add(to as usize * esz);
    Some((src, dst, n as usize * esz))
}

/// The bytes that [`Cx::typed_move_short`] moves for one interrupt unit: a few times 1 ns, as an instruction of the
/// interpreter.
const MOVE_UNIT: u64 = 64;

impl<'s> Cx<'s> {
    /// The interrupt budget units of `n` elements that a function of this file did: one per element, as a loop
    /// over them takes.
    #[inline]
    pub fn typed_poll(&mut self, mut n: u64) -> JsResult<()> {
        while n > u64::from(u32::MAX) {
            self.poll_interrupts(u32::MAX)?;
            n -= u64::from(u32::MAX);
        }
        self.poll_interrupts(n as u32)
    }

    /// TypedArrayGetElement ( `o`, `k` ) (§10.4.5.15) of the TypedArray `o`: Get(`o`, `k`) with no
    /// property key, since a TypedArray answers each integer index itself. GC point (a BigInt).
    #[inline]
    pub fn typed_element(&self, o: impl Into<Local<'s>>, k: u64) -> Local<'s> {
        let o = o.into().bits();
        assert!(kinds::is_view(o), "a TypedArray");
        Self::local(match ta::plain_get(self.rt(), o, k) {
            Some(v) => v,
            None => ta::get_element(self.rt(), o, k as f64),
        })
    }

    /// TypedArraySetElement ( `o`, `k`, `v` ) (§10.4.5.16) of the TypedArray `o`: Set(`o`, `k`, `v`, true),
    /// which never answers false. GC point; runs JS (the conversion of `v`).
    #[inline]
    pub fn typed_put(
        &mut self,
        o: impl Into<Local<'s>>,
        k: u64,
        v: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let o = o.into().bits();
        assert!(kinds::is_view(o), "a TypedArray");
        let v = v.into().bits();
        if ta::plain_set(o, k, v) {
            return Ok(());
        }
        ta::set_element(self.cx, o, k as f64, v)
    }

    /// The numbers of the elements from `from` on: fills the front of `out` and gives the count, 0 if the
    /// module's conditions do not hold, for a BigInt type, and at the end. Not a GC point.
    pub fn typed_numbers(&self, o: impl Into<Local<'s>>, from: u64, out: &mut [f64]) -> usize {
        let Some(s) = span(self.rt(), o.into().bits()) else {
            return 0;
        };
        let to = (s.len as u64).min(from.saturating_add(out.len() as u64));
        s.part(from, to).map_or(0, |s| load(s, out))
    }

    /// Sets the elements `from..to` of `o` to `value`, a Number or a BigInt as the element type wants it.
    /// The count of the elements that are done. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let n = iso
    ///     .with_cx(|cx| {
    ///         let v = Local::number(1.0);
    ///         // No TypedArray: nothing is done.
    ///         Ok(cx.typed_fill(v, 0, 8, v))
    ///     })
    ///     .unwrap();
    /// assert_eq!(n, 0);
    /// ```
    #[inline]
    pub fn typed_fill(
        &mut self,
        o: impl Into<Local<'s>>,
        from: u64,
        to: u64,
        value: impl Into<Local<'s>>,
    ) -> u64 {
        let v = value.into().bits();
        let Some(s) = span(self.rt(), o.into().bits()).and_then(|s| s.part(from, to)) else {
            return 0;
        };
        let Some(raw) = ab::value_to_raw(s.t, v) else {
            return 0;
        };
        let s = s.chunk();
        // SAFETY: `s` is an exclusive live non-shared span; no other reference exists.
        unsafe { fill_span_fast(s, raw) };
        s.len as u64
    }

    /// Copies the elements `from..from + n` of `source` to `target` from its index `to` on, as if through a
    /// temporary copy: the bytes of two views of one element type. False: nothing is done, and the caller
    /// takes its steps. Not a GC point.
    #[inline]
    pub fn typed_move(
        &self,
        target: impl Into<Local<'s>>,
        to: u64,
        source: impl Into<Local<'s>>,
        from: u64,
        n: u64,
    ) -> bool {
        let (target, source) = (target.into().bits(), source.into().bits());
        let Some((src, dst, bytes)) = move_ranges(self.rt(), target, to, source, from, n) else {
            return false;
        };
        // SAFETY: both ranges are inside live non-shared stores (`move_ranges`); `copy_bytes_fast`
        // handles overlap safely, and no Rust reference to the bytes exists.
        unsafe { copy_bytes_fast(src, dst, bytes) };
        true
    }

    /// [`Cx::typed_move`] for a form with no frame, with its interrupt units: one, and one more for each
    /// `MOVE_UNIT` bytes, since a move of bytes is not a loop over the elements. False, with nothing done, also if a
    /// poll is due. Not a GC point.
    #[inline]
    pub fn typed_move_short(
        &mut self,
        target: impl Into<Local<'s>>,
        to: u64,
        source: impl Into<Local<'s>>,
        from: u64,
        n: u64,
    ) -> bool {
        let (target, source) = (target.into().bits(), source.into().bits());
        let Some((src, dst, bytes)) = move_ranges(self.rt(), target, to, source, from, n) else {
            return false;
        };
        let units = 1 + (bytes as u64) / MOVE_UNIT;
        if !self.has_units(units) {
            return false;
        }
        // SAFETY: as `typed_move`.
        unsafe { copy_bytes_fast(src, dst, bytes) };
        self.cx.budget -= units as i64;
        true
    }

    /// The first (`up`) or the last element of `from..to` that is equal to `v`: by SameValueZero with
    /// `nan` (`includes`), else by IsStrictlyEqual. The whole range at once. Not a GC point.
    pub fn typed_find(
        &self,
        o: impl Into<Local<'s>>,
        v: impl Into<Local<'s>>,
        from: u64,
        to: u64,
        up: bool,
        nan: bool,
    ) -> TypedFind {
        let v = v.into().bits();
        let Some(s) = span(self.rt(), o.into().bits()).and_then(|s| s.part(from, to)) else {
            return TypedFind::Steps;
        };
        // An element is there at each index of the range, so a value of another type equals none.
        let found = with_type!(
            s.t,
            T => {
                let Some(x) = conv::as_number(v) else {
                    return TypedFind::Absent;
                };
                // SAFETY: the one reference to these bytes; it ends here.
                let all = unsafe { s.all::<T>() };
                if x.is_nan() {
                    if !nan {
                        return TypedFind::Absent;
                    }
                    first(all, |e| e.load().is_nan())
                } else if s.t == 9 {
                    // (two halves are equal to 0)
                    if up { first(all, |e| e.load() == x) } else { last(all, |e| e.load() == x) }
                } else if let Some(x) = exact::<T>(x) {
                    find_in(all, x, up)
                } else {
                    None
                }
            },
            {
                if !kinds::is_bigint(v) {
                    return TypedFind::Absent;
                }
                let raw = ab::bigint_to_raw(v);
                let value = if s.t == 7 { i128::from(raw as i64) } else { i128::from(raw) };
                if bigint::to_i128(v) != Some(value) {
                    return TypedFind::Absent;
                }
                // SAFETY: as above; a BigInt element has 8 bytes.
                find(unsafe { bytes_of::<u64>(s) }, raw, up)
            }
        );
        found.map_or(TypedFind::Absent, |i| TypedFind::Found(from + i as u64))
    }

    /// Reverses the elements of `o` if its length is `len`: false if nothing was done. Not a GC point.
    #[inline]
    pub fn typed_reverse(&mut self, o: impl Into<Local<'s>>, len: u64) -> bool {
        let Some(s) = span(self.rt(), o.into().bits()).filter(|s| s.len as u64 == len) else {
            return false;
        };
        // SAFETY: as `typed_fill`.
        unsafe {
            match ab::elem_size(s.t) {
                1 => reverse_u8(bytes_of::<u8>(s)),
                2 => reverse_u16(bytes_of::<u16>(s)),
                4 => reverse_u32(bytes_of::<u32>(s)),
                _ => reverse_u64(bytes_of::<u64>(s)),
            }
        }
        true
    }

    /// Sorts the elements of `o` as %TypedArray%.prototype.sort with no comparator does (§23.2.4.7: by
    /// value, -0 before +0, NaN last) if its length is `len`: false if nothing was done. Not a GC point.
    #[inline]
    pub fn typed_sort(&mut self, o: impl Into<Local<'s>>, len: u64) -> bool {
        let Some(s) = span(self.rt(), o.into().bits()).filter(|s| s.len as u64 == len) else {
            return false;
        };
        // SAFETY: as `typed_fill`, for each arm.
        unsafe {
            match s.t {
                0 => sort_bytes(bytes_of::<u8>(s), 0x80),
                1 | 2 => sort_bytes(bytes_of::<u8>(s), 0),
                3 => sort_u16::<true>(bytes_of::<u16>(s)),
                4 => sort_u16::<false>(bytes_of::<u16>(s)),
                5 => sort_u32::<true>(bytes_of::<u32>(s)),
                6 => sort_u32::<false>(bytes_of::<u32>(s)),
                7 => bytes_of::<i64>(s).sort_unstable(),
                8 => bytes_of::<u64>(s).sort_unstable(),
                9 => {
                    let nan = Half::store(f64::NAN).0;
                    sort_keys_with(
                        bytes_of::<u16>(s),
                        |x| {
                            let x = if x & 0x7FFF > 0x7C00 { nan } else { x };
                            x ^ if x >> 15 == 1 { 0xFFFF } else { 0x8000 }
                        },
                        |k| k ^ if k >> 15 == 1 { 0x8000 } else { 0xFFFF },
                        sort_u16::<false>,
                    );
                }
                10 => sort_keys_with(
                    bytes_of::<u32>(s),
                    |x| {
                        let x = if f32::from_bits(x).is_nan() {
                            f32::NAN.to_bits()
                        } else {
                            x
                        };
                        x ^ if x >> 31 == 1 { u32::MAX } else { 1 << 31 }
                    },
                    |k| k ^ if k >> 31 == 1 { 1 << 31 } else { u32::MAX },
                    sort_u32::<false>,
                ),
                _ => sort_keys(
                    bytes_of::<u64>(s),
                    |x| {
                        let x = if f64::from_bits(x).is_nan() {
                            f64::NAN.to_bits()
                        } else {
                            x
                        };
                        x ^ if x >> 63 == 1 { u64::MAX } else { 1 << 63 }
                    },
                    |k| k ^ if k >> 63 == 1 { 1 << 63 } else { u64::MAX },
                ),
            }
        }
        true
    }

    /// Copies the elements `src[from..to]` to `dst[at..]` with the conversion of the element types (both
    /// are Number types, or both are BigInt types). The count of the elements that are done; 0 for two
    /// views of one buffer. Not a GC point.
    pub fn typed_copy(
        &mut self,
        dst: impl Into<Local<'s>>,
        at: u64,
        src: impl Into<Local<'s>>,
        from: u64,
        to: u64,
    ) -> u64 {
        let (dst, src) = (dst.into().bits(), src.into().bits());
        let rt = self.rt();
        let (Some(d), Some(s)) = (span(rt, dst), span(rt, src)) else {
            return 0;
        };
        if ta::buffer_of(dst) == ta::buffer_of(src) {
            return 0;
        }
        let Some(s) = s.part(from, to).map(Span::chunk) else {
            return 0;
        };
        let Some(d) = d.part(at, at.saturating_add(s.len as u64)) else {
            return 0;
        };
        if s.t == d.t {
            // SAFETY: two buffers, so two stores; `part` checked both ranges.
            unsafe { copy_bytes_fast(s.at, d.at, s.len * ab::elem_size(s.t)) };
            return s.len as u64;
        }
        if ab::is_bigint_elem(s.t) || ab::is_bigint_elem(d.t) {
            if !(ab::is_bigint_elem(s.t) && ab::is_bigint_elem(d.t)) {
                return 0;
            }
            // SAFETY: as above; both have 8 bytes, and the conversion keeps them.
            unsafe { copy_bytes_fast(s.at, d.at, s.len * 8) };
            return s.len as u64;
        }
        let mut block = [0.0; BLOCK];
        let mut done = 0;
        while done < s.len {
            let part = |s: Span| s.part(done as u64, (done + BLOCK).min(s.len) as u64);
            let (Some(s), Some(d)) = (part(s), part(d)) else {
                break;
            };
            let n = load(s, &mut block);
            store(d, &block[..n]);
            done += n;
        }
        done as u64
    }

    /// Stores the elements `a[from..to]` of the dense Array `a` to `o[at..]` as long as they are Numbers:
    /// the count of the elements that are done (0 for a BigInt type). Not a GC point.
    #[inline]
    pub fn typed_store_numbers(
        &mut self,
        o: impl Into<Local<'s>>,
        at: u64,
        a: impl Into<Local<'s>>,
        from: u64,
        to: u64,
    ) -> u64 {
        let (o, a) = (o.into().bits(), a.into().bits());
        let rt = self.rt();
        let to = to.min(from.saturating_add(CHUNK as u64));
        let Some(d) =
            span(rt, o).and_then(|d| d.part(at, at.saturating_add(to.saturating_sub(from))))
        else {
            return 0;
        };
        if ab::is_bigint_elem(d.t) {
            return 0;
        }
        // Float16 converts through f64 regardless; all other Number element types store directly
        // from the dense Array backing cells without an intermediate `[f64; B]` bounce.
        let done = if d.t == 9 {
            if d.len <= FEW {
                store_numbers::<FEW>(rt, d, a, from)
            } else {
                store_numbers::<BLOCK>(rt, d, a, from)
            }
        } else {
            store_dense(d, a, from)
        };
        done as u64
    }

    /// Stores the Numbers `from` to `o[at..]`. False, with nothing done, if they do not all fit or for a BigInt
    /// type. Not a GC point.
    pub fn typed_store(&mut self, o: impl Into<Local<'s>>, at: u64, from: &[f64]) -> bool {
        let to = at.saturating_add(from.len() as u64);
        let part = span(self.rt(), o.into().bits())
            .filter(|s| !ab::is_bigint_elem(s.t))
            .and_then(|s| s.part(at, to))
            .filter(|s| s.len == from.len());
        part.map(|s| store(s, from)).is_some()
    }

    /// The texts of the `len` elements of `o` with `sep` between two of them (§23.2.3.18 steps 6-9). `None`:
    /// the caller runs its steps (a BigInt type, another length by now, a separator that is no short one-byte
    /// text, a long result). GC point; no JS.
    pub fn typed_join(
        &mut self,
        o: impl Into<Local<'s>>,
        len: u64,
        sep: &[u16],
    ) -> Option<Local<'s, super::JsString>> {
        const LONGEST: usize = 16;
        let o = o.into();
        let s = span(self.rt(), o.bits()).filter(|s| s.len as u64 == len)?;
        let mut between = [0u8; LONGEST];
        if ab::is_bigint_elem(s.t) || s.len > CHUNK || sep.len() > LONGEST {
            return None;
        }
        for (b, &u) in between.iter_mut().zip(sep) {
            *b = u8::try_from(u).ok()?;
        }
        // At most 65,536 times (25 + 16) bytes: below the limit of a string.
        let between = &between[..sep.len()];
        let mut text = Vec::with_capacity(s.len * (4 + sep.len()));
        let mut block = [0.0; BLOCK];
        let mut done = 0;
        while done < s.len {
            let n = self.typed_numbers(o, done as u64, &mut block);
            if n == 0 {
                return None;
            }
            for &x in &block[..n] {
                let mut buf = [0u8; crate::numconv::NUMBER_TEXT_CAP];
                text.extend_from_slice(crate::numconv::number_to_ascii(x, &mut buf).as_bytes());
                text.extend_from_slice(between);
            }
            done += n;
        }
        text.truncate(text.len() - between.len());
        Some(Self::local(crate::string::new_string_latin1(
            self.rt(),
            &text,
        )))
    }

    /// True if TypedArraySpeciesCreate(`o`, ...) (§23.2.4.1) makes a TypedArray of the type and the realm
    /// of `o` with no JS run and nothing else that can be seen. `ctor` and `proto` are the constructor of
    /// that type and its prototype, `species` is the builtin `get %TypedArray% [ @@species ]`:
    ///
    /// - `o` has no own property, and its `[[Prototype]]` is `proto` of the current realm;
    /// - `proto` has the own data property `constructor` = `ctor`;
    /// - `ctor` has no own `@@species`, its `[[Prototype]]` is %TypedArray%, and there `@@species` is the
    ///   builtin, which returns its this value.
    ///
    /// Read at each call (as `Cx::array_species_is_intrinsic`). False with the human fast paths off. Not a
    /// GC point; runs no JS.
    #[inline]
    pub fn typed_species_is_intrinsic(
        &self,
        o: impl Into<Local<'s>>,
        ctor: IntrinsicId,
        proto: IntrinsicId,
        species: BuiltinId,
    ) -> bool {
        let (rt, o) = (self.rt(), o.into().bits());
        if !call::human_fast_paths(rt) || !kinds::is_view(o) {
            return false;
        }
        let t = usize::from(ta::element_type(o));
        let realm = rt.root(Root::Realm);
        let ids = pack_species_ids(ctor, proto, species);
        // SAFETY: `SpeciesSlots` is isolate-thread-only (`Rc`), cleared only inside the GC weak
        // source, and written only in `typed_species_is_intrinsic_slow` below (never re-entrantly).
        let hit = unsafe {
            let c = &(*rt.buffers.species.slots.get())[t];
            c.realm == realm
                && c.ids == ids
                && cell_shape_id(o) == c.view_sid
                && cell_shape_id(c.proto) == c.proto_sid
                && read_place(c.proto, c.proto_ctor_place) == c.ctor
                && cell_shape_id(c.ctor) == c.ctor_sid
                && cell_shape_id(c.base) == c.base_sid
                && read_place(c.base, c.base_species_place) == c.species_pair
        };
        if hit {
            return true;
        }
        typed_species_is_intrinsic_slow(rt, o, t, realm, ids, ctor, proto, species)
    }

    /// `%TypedArray%.prototype.slice` of a non-shared view whose species is intrinsic, in one step: allocates the
    /// result view and copies the `count` elements from `from` on, taking its interrupt units (`1 + bytes / MOVE_UNIT`).
    /// `None` (nothing done) if a guard fails or a poll is due. GC point.
    pub fn typed_slice_plain(
        &mut self,
        o: impl Into<Local<'s>>,
        from: u64,
        count: u64,
        ctor: IntrinsicId,
        proto: IntrinsicId,
        species: BuiltinId,
    ) -> Option<Local<'s, JsObject>> {
        let o_local = o.into();
        let (rt, o) = (self.rt(), o_local.bits());
        if !call::human_fast_paths(rt) || !kinds::is_view(o) || ab::is_shared(ta::buffer_of(o)) {
            return None;
        }
        let len = ta::length(rt, o)?;
        if from.checked_add(count)? > len {
            return None;
        }
        let t = ta::element_type(o);
        let size = ab::elem_size(t) as u64;
        let bytes = count.checked_mul(size)?;
        let units = 1 + bytes / MOVE_UNIT;
        if !self.has_units(units) || !self.typed_species_is_intrinsic(o_local, ctor, proto, species)
        {
            return None;
        }
        let buf_proto = builtins::intrinsic(rt, IntrinsicId::ArrayBufferPrototype);
        let view_proto = builtins::intrinsic(rt, proto);
        if !kinds::is_object(buf_proto) || !kinds::is_object(view_proto) {
            return None;
        }
        // GC point: `o` lives in a Rust local (CSS); no JS runs, so `o` stays in bounds.
        let made = ab::allocate_typed_array(rt, buf_proto, view_proto, t, count).ok()?;
        if bytes > 0 {
            let (src, dst) = (ta::data_of(o), ta::data_of(made));
            debug_assert!(!src.is_null() && !dst.is_null());
            // SAFETY: both ranges are inside live, non-shared ArrayBuffers (`ta::length` and
            // `allocate_typed_array`).
            unsafe {
                copy_bytes_fast(
                    src.wrapping_add((from * size) as usize),
                    dst,
                    bytes as usize,
                );
            }
        }
        self.cx.budget -= units as i64;
        Some(Self::local(made))
    }

    /// `%TypedArray%.prototype.with ( index, value )` of a non-shared Number view for an int32 `index` in bounds and a
    /// Number `value`, in one step: allocates the result view (`TypedArrayCreateSameType`), copies all elements, writes
    /// the replacement, and takes its interrupt units (`1 + bytes / MOVE_UNIT`). `None` (nothing done) if a guard fails
    /// or a poll is due. GC point.
    pub fn typed_with_plain(
        &mut self,
        o: impl Into<Local<'s>>,
        index: i32,
        value: Local<'s>,
        proto: IntrinsicId,
        most: u64,
    ) -> Option<Local<'s, JsObject>> {
        let (rt, o) = (self.rt(), o.into().bits());
        if !call::human_fast_paths(rt) || !kinds::is_view(o) || ab::is_shared(ta::buffer_of(o)) {
            return None;
        }
        let t = ta::element_type(o);
        if ab::is_bigint_elem(t) || !value.is_number() {
            return None;
        }
        let len = ta::length(rt, o)?;
        if len > most {
            return None;
        }
        let at = if index >= 0 {
            index as u64
        } else {
            len.checked_sub(u64::from(index.unsigned_abs()))?
        };
        if at >= len {
            return None;
        }
        let bytes = len.checked_mul(ab::elem_size(t) as u64)?;
        let units = 1 + bytes / MOVE_UNIT;
        if !self.has_units(units) {
            return None;
        }
        let buf_proto = builtins::intrinsic(rt, IntrinsicId::ArrayBufferPrototype);
        let view_proto = builtins::intrinsic(rt, proto);
        if !kinds::is_object(buf_proto) || !kinds::is_object(view_proto) {
            return None;
        }
        // GC point: `o` and `value` live in Rust locals (CSS); no JS runs, so `o` stays in bounds.
        let made = ab::allocate_typed_array(rt, buf_proto, view_proto, t, len).ok()?;
        if bytes > 0 {
            let (src, dst) = (ta::data_of(o), ta::data_of(made));
            debug_assert!(!src.is_null() && !dst.is_null());
            // SAFETY: both ranges are inside live, non-shared ArrayBuffers (`ta::length` and
            // `allocate_typed_array`).
            unsafe { copy_bytes_fast(src, dst, bytes as usize) };
        }
        let ok = ta::plain_set(made, at, value.bits());
        debug_assert!(ok);
        self.cx.budget -= units as i64;
        Some(Self::local(made))
    }

    /// The elements of `o` as a new Array of Numbers (Array.from, spread and IteratorToList of a
    /// TypedArray whose iteration runs no JS). `None`: the caller runs its steps. GC point.
    pub fn typed_to_array(&mut self, o: impl Into<Local<'s>>) -> Option<Local<'s, JsArray>> {
        let o = o.into();
        let s = span(self.rt(), o.bits())?;
        if ab::is_bigint_elem(s.t) || s.len > CHUNK {
            return None;
        }
        // GC points: the Array lives in this frame. No JS runs, so the length of `o` stays.
        let a = self.new_array_of_length(s.len as u32);
        let mut block = [0.0; BLOCK];
        let mut done = 0;
        while done < s.len {
            let n = self.typed_numbers(o, done as u64, &mut block);
            for (i, &x) in block[..n].iter().enumerate() {
                let v = Local::<super::JsValue>::number(x);
                if v.bits() == UNDEFINED
                    || !object::array_set(self.rt(), a.bits(), (done + i) as u32, v.bits())
                {
                    return None;
                }
            }
            if n == 0 {
                return None;
            }
            done += n;
        }
        Some(a)
    }
}

/// The elements of `s` as integers or bits of `T`.
///
/// # Safety
/// As [`Span::all`]; `T` is an integer type of the size of an element.
#[inline(always)]
unsafe fn bytes_of<'a, T: Copy>(s: Span) -> &'a mut [T] {
    debug_assert_eq!(size_of::<T>(), ab::elem_size(s.t));
    // SAFETY: caller contract, and the checks of `span`.
    unsafe { core::slice::from_raw_parts_mut(s.at.cast::<T>(), s.len) }
}

/// [`find`] for the types whose equal values have equal bits, and for f32 and f64 (0 equals -0).
#[inline(always)]
fn find_in<T: Element>(s: &[T], x: T, up: bool) -> Option<usize> {
    find(s, x, up)
}

/// The numbers of `s` into the front of `out`: the count, that of the shorter one.
fn load(s: Span, out: &mut [f64]) -> usize {
    let n = s.len.min(out.len());
    with_type!(
        s.t,
        T => {
            // SAFETY: the one reference to these bytes (`out` is the caller's own buffer).
            for (o, e) in out.iter_mut().zip(unsafe { s.all::<T>() }) {
                *o = e.load();
            }
            n
        },
        0
    )
}

/// The numbers `from` into the front of `s` (at least as long; no BigInt type).
fn store(s: Span, from: &[f64]) {
    with_type!(
        s.t,
        T => {
            // SAFETY: as `load`.
            for (e, &x) in unsafe { s.all::<T>() }.iter_mut().zip(from) {
                *e = T::store(x);
            }
        },
        {}
    );
}

/// Sorts bytes by their value with `flip` applied (0x80: signed bytes).
fn sort_bytes(s: &mut [u8], flip: u8) {
    if s.len() < 64 {
        s.sort_unstable_by_key(|&b| b ^ flip);
        return;
    }
    let mut counts = [0usize; 256];
    for &b in &*s {
        counts[usize::from(b ^ flip)] += 1;
    }
    let mut at = 0;
    for (b, &n) in counts.iter().enumerate() {
        if n == 1 {
            s[at] = b as u8 ^ flip;
            at += 1;
        } else if n > 0 {
            s[at..at + n].fill(b as u8 ^ flip);
            at += n;
        }
    }
}

/// Sorts floats by an integer key in place of each one using `sort`.
#[inline(always)]
fn sort_keys_with<T: Copy>(
    s: &mut [T],
    key: impl Fn(T) -> T,
    back: impl Fn(T) -> T,
    sort: impl FnOnce(&mut [T]),
) {
    for x in &mut *s {
        *x = key(*x);
    }
    sort(s);
    for x in s {
        *x = back(*x);
    }
}

/// Sorts floats by an integer key in place of each one.
#[inline(always)]
fn sort_keys<T: Copy + Ord>(s: &mut [T], key: impl Fn(T) -> T, back: impl Fn(T) -> T) {
    sort_keys_with(s, key, back, |s| s.sort_unstable());
}

/// Packs `(ctor, proto, species)` into a single `u64` key for [`ab::SpeciesCache`].
#[inline(always)]
fn pack_species_ids(ctor: IntrinsicId, proto: IntrinsicId, species: BuiltinId) -> u64 {
    u64::from(ctor as u16) | (u64::from(proto as u16) << 16) | (u64::from(species.bits()) << 32)
}

/// Raw 32-bit `ShapeId` from word0 of live cell `o` (avoids cage-base masking of `shape::shape_of`).
#[inline(always)]
fn cell_shape_id(o: u64) -> u32 {
    // SAFETY: `o` is a live cell (validated view or GC-cleared cached intrinsic object).
    unsafe { object::cell(o).header() }.shape_id().get()
}

/// Reads an own non-dictionary field at `place = ((off as u32) << 1) | in_slots`.
#[inline(always)]
fn read_place(o: u64, place: u32) -> u64 {
    let c = object::cell(o);
    let holder = if place & 1 == 0 {
        c
    } else {
        object::cell(object::rd(c, obj::SLOTS))
    };
    object::rd(holder, (place >> 1) as usize)
}

/// Slow path of [`Cx::typed_species_is_intrinsic`]: validates every step and populates the
/// GC-flushed per-element-type [`ab::SpeciesCache`] when all three holder shapes are non-dictionary.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn typed_species_is_intrinsic_slow(
    rt: &Runtime,
    o: u64,
    t: usize,
    realm: u64,
    ids: u64,
    ctor_id: IntrinsicId,
    proto_id: IntrinsicId,
    species_id: BuiltinId,
) -> bool {
    let (ctor, proto) = (
        builtins::intrinsic(rt, ctor_id),
        builtins::intrinsic(rt, proto_id),
    );
    let base = builtins::intrinsic(rt, IntrinsicId::TypedArray);
    let view_shape = shape::shape_of(o);
    if shape::is_dictionary(view_shape)
        || shape::count(view_shape) != 0
        || shape::proto(view_shape) != proto
    {
        return false;
    }
    if !kinds::is_object(ctor) || !kinds::is_object(base) || object::proto_of(ctor) != base {
        return false;
    }
    let ready = ready::of(rt);
    let constructor = rt.atom(Atom::Constructor);
    if ready.own(rt, At::TypedConstructor, proto, constructor) != Some((ctor, false)) {
        return false;
    }
    let key = symbol::well_known(rt, symbol::WellKnownSymbol::Species);
    if ready.own(rt, At::TypedCtorSpecies, ctor, key).is_some() {
        return false;
    }
    let Some((pair, true)) = ready.own(rt, At::TypedSpecies, base, key) else {
        return false;
    };
    if ready.builtin(rt, Builtin::TypedSpecies, species_id) != Some(accessor::getter(pair)) {
        return false;
    }
    // Populate the GC-flushed per-type cache when all three shapes are fast (non-dictionary).
    let (proto_shape, ctor_shape, base_shape) = (
        shape::shape_of(proto),
        shape::shape_of(ctor),
        shape::shape_of(base),
    );
    if !shape::is_dictionary(proto_shape)
        && !shape::is_dictionary(ctor_shape)
        && !shape::is_dictionary(base_shape)
        && let Some(f_ctor) = shape_cache::lookup(rt, proto_shape, constructor, Probe::Bits)
        && let Some(f_sp) = shape_cache::lookup(rt, base_shape, key, Probe::Bits)
    {
        let (p_slots, p_off) = props::field_place(proto_shape, f_ctor.index);
        let (b_slots, b_off) = props::field_place(base_shape, f_sp.index);
        // SAFETY: isolate-thread-only; no GC point follows and no reference into `slots` is live.
        unsafe {
            (*rt.buffers.species.slots.get())[t] = ab::SpeciesCache {
                realm,
                ids,
                view_sid: cell_shape_id(o),
                proto_sid: cell_shape_id(proto),
                ctor_sid: cell_shape_id(ctor),
                base_sid: cell_shape_id(base),
                proto_ctor_place: ((p_off as u32) << 1) | u32::from(p_slots),
                base_species_place: ((b_off as u32) << 1) | u32::from(b_slots),
                proto,
                ctor,
                base,
                species_pair: pair,
            };
        }
        rt.buffers.species.any.set(true);
    }
    true
}

// ---- SIMD reverse (NEON / scalar-rev on aarch64, AVX2 on x86-64) ----------------------------

#[inline]
fn reverse_u8(s: &mut [u8]) {
    #[cfg(all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ))]
    if s.len() >= 32 && use_neon() {
        // SAFETY: NEON is enabled for this build.
        return unsafe { simd_arm::reverse_u8_neon(s) };
    }
    #[cfg(target_arch = "x86_64")]
    if s.len() >= 64 && Kernel::detect().path() == Path::Avx2 {
        // SAFETY: CPU has AVX2 (`Kernel::detect`).
        return unsafe { simd_x86::reverse_u8_avx2(s) };
    }
    s.reverse();
}

#[inline]
fn reverse_u16(s: &mut [u16]) {
    #[cfg(all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ))]
    if s.len() >= 16 && use_neon() {
        // SAFETY: NEON is enabled for this build.
        return unsafe { simd_arm::reverse_u16_neon(s) };
    }
    #[cfg(target_arch = "x86_64")]
    if s.len() >= 32 && Kernel::detect().path() == Path::Avx2 {
        // SAFETY: CPU has AVX2 (`Kernel::detect`).
        return unsafe { simd_x86::reverse_u16_avx2(s) };
    }
    s.reverse();
}

#[inline]
fn reverse_u32(s: &mut [u32]) {
    #[cfg(all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ))]
    if s.len() >= 8 && use_neon() {
        // SAFETY: NEON is enabled for this build.
        return unsafe { simd_arm::reverse_u32_neon(s) };
    }
    #[cfg(target_arch = "x86_64")]
    if s.len() >= 16 && Kernel::detect().path() == Path::Avx2 {
        // SAFETY: CPU has AVX2 (`Kernel::detect`).
        return unsafe { simd_x86::reverse_u32_avx2(s) };
    }
    s.reverse();
}

#[inline]
fn reverse_u64(s: &mut [u64]) {
    #[cfg(all(
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ))]
    if s.len() >= 4 && use_neon() {
        // SAFETY: NEON is enabled for this build.
        return unsafe { simd_arm::reverse_u64_neon(s) };
    }
    #[cfg(target_arch = "x86_64")]
    if s.len() >= 8 && Kernel::detect().path() == Path::Avx2 {
        // SAFETY: CPU has AVX2 (`Kernel::detect`).
        return unsafe { simd_x86::reverse_u64_avx2(s) };
    }
    s.reverse();
}

// ---- Range-adaptive counting + LSD radix sort for 16-bit and 32-bit integers ----------------

/// Stack scratch capacity (elements) for LSD radix sort without heap allocation.
const RADIX_STACK: usize = 512;

/// Maximum element count that may allocate a temporary heap scratch buffer in LSD radix sort
/// (at most 512 KiB for `u16` or 1 MiB for `u32`). Larger spans use the allocation-free in-place
/// `sort_unstable` fallback so sorting a multi-hundred-MiB TypedArray never doubles its memory.
const MAX_RADIX_HEAP: usize = 1 << 18;

/// Sorts `s` in ascending order (`i16` order when `SIGNED`, `u16` order otherwise).
/// One scan finds `min`, `max`, and sortedness:
/// - already sorted or constant: returns immediately;
/// - `max - min <= 255` (`n >= 32`): 1-pass counting sort with zero scratch buffer;
/// - `n >= 256`: 2-pass 8-bit LSD radix sort;
/// - otherwise: `sort_unstable`.
fn sort_u16<const SIGNED: bool>(s: &mut [u16]) {
    let n = s.len();
    if n < 32 {
        sort_u16_fallback::<SIGNED>(s);
        return;
    }
    let (mut min, mut max) = (s[0], s[0]);
    let mut sorted = true;
    let mut prev = s[0];
    if SIGNED {
        for &x in &*s {
            let xi = x as i16;
            sorted &= (prev as i16) <= xi;
            prev = x;
            if xi < (min as i16) {
                min = x;
            }
            if xi > (max as i16) {
                max = x;
            }
        }
    } else {
        for &x in &*s {
            sorted &= prev <= x;
            prev = x;
            if x < min {
                min = x;
            }
            if x > max {
                max = x;
            }
        }
    }
    if sorted || min == max {
        return;
    }
    let range = max.wrapping_sub(min);
    if range <= 255 {
        if n <= usize::from(u16::MAX) {
            counting_sort_u16::<u16>(s, min, usize::from(range));
        } else {
            counting_sort_u16::<usize>(s, min, usize::from(range));
        }
        return;
    }
    if !(256..=MAX_RADIX_HEAP).contains(&n) {
        sort_u16_fallback::<SIGNED>(s);
        return;
    }
    if n <= usize::from(u16::MAX) {
        radix_sort_u16::<SIGNED, u16>(s);
    } else {
        radix_sort_u16::<SIGNED, usize>(s);
    }
}

#[inline]
fn sort_u16_fallback<const SIGNED: bool>(s: &mut [u16]) {
    if SIGNED {
        s.sort_unstable_by_key(|&x| x as i16);
    } else {
        s.sort_unstable();
    }
}

/// 1-pass counting sort for `u16`/`i16` values with `max - min <= 255` (exact unsigned delta
/// via wrapping subtraction from `min`).
fn counting_sort_u16<C: RadixCount>(s: &mut [u16], min: u16, range: usize) {
    let mut counts = [C::ZERO; 256];
    for &x in &*s {
        counts[usize::from(x.wrapping_sub(min) & 0xFF)].inc();
    }
    let mut at = 0;
    for (d, &cnt) in counts[..=range].iter().enumerate() {
        let k = cnt.as_usize();
        if k == 1 {
            s[at] = min.wrapping_add(d as u16);
            at += 1;
        } else if k > 0 {
            s[at..at + k].fill(min.wrapping_add(d as u16));
            at += k;
        }
    }
}

/// Sorts `s` in ascending order (`i32` order when `SIGNED`, `u32` order otherwise).
/// One scan finds `min`, `max`, and sortedness:
/// - already sorted or constant: returns immediately;
/// - `max - min <= 255` (`n >= 32`): 1-pass counting sort with zero scratch buffer;
/// - `max - min <= 65535` (`n >= 128`): 2-pass 8-bit LSD radix sort on `x.wrapping_sub(min)`;
/// - `n >= 2048`: 4-pass 8-bit LSD radix sort;
/// - otherwise (`range > 65535 && n < 2048`): `sort_unstable`.
fn sort_u32<const SIGNED: bool>(s: &mut [u32]) {
    let n = s.len();
    if n < 32 {
        sort_u32_fallback::<SIGNED>(s);
        return;
    }
    let (mut min, mut max) = (s[0], s[0]);
    let mut sorted = true;
    let mut prev = s[0];
    if SIGNED {
        for &x in &*s {
            let xi = x as i32;
            sorted &= (prev as i32) <= xi;
            prev = x;
            if xi < (min as i32) {
                min = x;
            }
            if xi > (max as i32) {
                max = x;
            }
        }
    } else {
        for &x in &*s {
            sorted &= prev <= x;
            prev = x;
            if x < min {
                min = x;
            }
            if x > max {
                max = x;
            }
        }
    }
    if sorted || min == max {
        return;
    }
    let range = max.wrapping_sub(min);
    if range <= 255 {
        if n <= usize::from(u16::MAX) {
            counting_sort_u32::<u16>(s, min, range as usize);
        } else {
            counting_sort_u32::<usize>(s, min, range as usize);
        }
        return;
    }
    if range <= 0xFFFF && (128..=MAX_RADIX_HEAP).contains(&n) {
        if n <= usize::from(u16::MAX) {
            radix2_sort_u32::<SIGNED, u16>(s, min);
        } else {
            radix2_sort_u32::<SIGNED, usize>(s, min);
        }
        return;
    }
    if !(2048..=MAX_RADIX_HEAP).contains(&n) {
        sort_u32_fallback::<SIGNED>(s);
        return;
    }
    if n <= usize::from(u16::MAX) {
        radix4_sort_u32::<SIGNED, u16>(s);
    } else {
        radix4_sort_u32::<SIGNED, usize>(s);
    }
}

#[inline]
fn sort_u32_fallback<const SIGNED: bool>(s: &mut [u32]) {
    if SIGNED {
        s.sort_unstable_by_key(|&x| x as i32);
    } else {
        s.sort_unstable();
    }
}

/// 1-pass counting sort for `u32`/`i32` values with `max - min <= 255` (exact unsigned delta
/// via wrapping subtraction from `min`, covering all `i32::MIN..=i32::MAX` offsets).
fn counting_sort_u32<C: RadixCount>(s: &mut [u32], min: u32, range: usize) {
    let mut counts = [C::ZERO; 256];
    for &x in &*s {
        counts[(x.wrapping_sub(min) & 0xFF) as usize].inc();
    }
    let mut at = 0;
    for (d, &cnt) in counts[..=range].iter().enumerate() {
        let k = cnt.as_usize();
        if k == 1 {
            s[at] = min.wrapping_add(d as u32);
            at += 1;
        } else if k > 0 {
            s[at..at + k].fill(min.wrapping_add(d as u32));
            at += k;
        }
    }
}

trait RadixCount: Copy {
    const ZERO: Self;
    fn inc(&mut self);
    fn as_usize(self) -> usize;
    fn wrapping_add(self, other: Self) -> Self;
}

impl RadixCount for u16 {
    const ZERO: Self = 0;
    #[inline(always)]
    fn inc(&mut self) {
        *self = self.wrapping_add(1);
    }
    #[inline(always)]
    fn as_usize(self) -> usize {
        usize::from(self)
    }
    #[inline(always)]
    fn wrapping_add(self, other: Self) -> Self {
        u16::wrapping_add(self, other)
    }
}

impl RadixCount for usize {
    const ZERO: Self = 0;
    #[inline(always)]
    fn inc(&mut self) {
        *self = self.wrapping_add(1);
    }
    #[inline(always)]
    fn as_usize(self) -> usize {
        self
    }
    #[inline(always)]
    fn wrapping_add(self, other: Self) -> Self {
        usize::wrapping_add(self, other)
    }
}

#[inline(always)]
fn prefix_sum<C: RadixCount>(counts: &mut [C; 256]) {
    let mut sum = C::ZERO;
    for c in counts.iter_mut() {
        let v = *c;
        *c = sum;
        sum = sum.wrapping_add(v);
    }
}

fn radix_sort_u16<const SIGNED: bool, C: RadixCount>(s: &mut [u16]) {
    let n = s.len();
    let flip = if SIGNED { 0x80u8 } else { 0 };
    let mut c0 = [C::ZERO; 256];
    let mut c1 = [C::ZERO; 256];
    for &x in &*s {
        c0[(x & 0xFF) as usize].inc();
        c1[((x >> 8) as u8 ^ flip) as usize].inc();
    }
    let mut stack = [0u16; RADIX_STACK];
    let mut heap = Vec::new();
    let tmp: &mut [u16] = if n <= RADIX_STACK {
        &mut stack[..n]
    } else {
        if heap.try_reserve_exact(n).is_err() {
            sort_u16_fallback::<SIGNED>(s);
            return;
        }
        heap.resize(n, 0);
        &mut heap[..]
    };
    prefix_sum(&mut c0);
    for &x in &*s {
        let b = (x & 0xFF) as usize;
        let pos = c0[b].as_usize();
        c0[b].inc();
        tmp[pos] = x;
    }
    prefix_sum(&mut c1);
    for &x in &*tmp {
        let b = ((x >> 8) as u8 ^ flip) as usize;
        let pos = c1[b].as_usize();
        c1[b].inc();
        s[pos] = x;
    }
}

/// 2-pass 8-bit LSD radix sort for `u32`/`i32` values whose unsigned span `max - min <= 65535`.
fn radix2_sort_u32<const SIGNED: bool, C: RadixCount>(s: &mut [u32], min: u32) {
    let n = s.len();
    let mut c0 = [C::ZERO; 256];
    let mut c1 = [C::ZERO; 256];
    for &x in &*s {
        let d = x.wrapping_sub(min);
        c0[(d & 0xFF) as usize].inc();
        c1[((d >> 8) & 0xFF) as usize].inc();
    }
    let mut stack = [0u32; RADIX_STACK];
    let mut heap = Vec::new();
    let tmp: &mut [u32] = if n <= RADIX_STACK {
        &mut stack[..n]
    } else {
        if heap.try_reserve_exact(n).is_err() {
            sort_u32_fallback::<SIGNED>(s);
            return;
        }
        heap.resize(n, 0);
        &mut heap[..]
    };
    prefix_sum(&mut c0);
    for &x in &*s {
        let d = x.wrapping_sub(min);
        let b = (d & 0xFF) as usize;
        let pos = c0[b].as_usize();
        c0[b].inc();
        tmp[pos] = x;
    }
    prefix_sum(&mut c1);
    for &x in &*tmp {
        let d = x.wrapping_sub(min);
        let b = ((d >> 8) & 0xFF) as usize;
        let pos = c1[b].as_usize();
        c1[b].inc();
        s[pos] = x;
    }
}

fn radix4_sort_u32<const SIGNED: bool, C: RadixCount>(s: &mut [u32]) {
    let n = s.len();
    let flip = if SIGNED { 0x80u8 } else { 0 };
    let mut c0 = [C::ZERO; 256];
    let mut c1 = [C::ZERO; 256];
    let mut c2 = [C::ZERO; 256];
    let mut c3 = [C::ZERO; 256];
    for &x in &*s {
        c0[(x & 0xFF) as usize].inc();
        c1[((x >> 8) & 0xFF) as usize].inc();
        c2[((x >> 16) & 0xFF) as usize].inc();
        c3[((x >> 24) as u8 ^ flip) as usize].inc();
    }
    let first = s[0];
    let p0 = c0[(first & 0xFF) as usize].as_usize() != n;
    let p1 = c1[((first >> 8) & 0xFF) as usize].as_usize() != n;
    let p2 = c2[((first >> 16) & 0xFF) as usize].as_usize() != n;
    let p3 = c3[((first >> 24) as u8 ^ flip) as usize].as_usize() != n;
    let mut heap = Vec::new();
    if heap.try_reserve_exact(n).is_err() {
        sort_u32_fallback::<SIGNED>(s);
        return;
    }
    heap.resize(n, 0);
    let tmp = &mut heap[..];
    let mut in_tmp = false;
    if p0 {
        prefix_sum(&mut c0);
        for &x in &*s {
            let b = (x & 0xFF) as usize;
            let pos = c0[b].as_usize();
            c0[b].inc();
            tmp[pos] = x;
        }
        in_tmp = true;
    }
    if p1 {
        prefix_sum(&mut c1);
        let (src, dst): (&[u32], &mut [u32]) = if in_tmp { (tmp, s) } else { (s, tmp) };
        for &x in src {
            let b = ((x >> 8) & 0xFF) as usize;
            let pos = c1[b].as_usize();
            c1[b].inc();
            dst[pos] = x;
        }
        in_tmp = !in_tmp;
    }
    if p2 {
        prefix_sum(&mut c2);
        let (src, dst): (&[u32], &mut [u32]) = if in_tmp { (tmp, s) } else { (s, tmp) };
        for &x in src {
            let b = ((x >> 16) & 0xFF) as usize;
            let pos = c2[b].as_usize();
            c2[b].inc();
            dst[pos] = x;
        }
        in_tmp = !in_tmp;
    }
    if p3 {
        prefix_sum(&mut c3);
        let (src, dst): (&[u32], &mut [u32]) = if in_tmp { (tmp, s) } else { (s, tmp) };
        for &x in src {
            let b = ((x >> 24) as u8 ^ flip) as usize;
            let pos = c3[b].as_usize();
            c3[b].inc();
            dst[pos] = x;
        }
        in_tmp = !in_tmp;
    }
    if in_tmp {
        s.copy_from_slice(tmp);
    }
}

#[cfg(target_arch = "x86_64")]
mod simd_x86 {
    use core::arch::x86_64::{
        __m256i, __m512i, _mm256_loadu_si256, _mm256_permute4x64_epi64, _mm256_set1_epi8,
        _mm256_set1_epi16, _mm256_set1_epi32, _mm256_set1_epi64x, _mm256_setr_epi8,
        _mm256_shuffle_epi8, _mm256_shuffle_epi32, _mm256_store_si256, _mm256_storeu_si256,
        _mm512_alignr_epi64, _mm512_load_si512, _mm512_loadu_si512, _mm512_set1_epi8,
        _mm512_set1_epi16, _mm512_set1_epi32, _mm512_set1_epi64, _mm512_store_si512,
        _mm512_storeu_si512,
    };

    /// AVX-512 split-free copy loop for qword-aligned relative offset `K * 8` bytes (`K in 1..=7`):
    /// aligns BOTH loads and stores to 64-byte cache lines via `VALIGNQ`.
    ///
    /// # Safety
    /// CPU has AVX-512F; `at >= 64`; `dst.add(at)` is 64B-aligned; `(src.add(at).addr() & 63) == 8 * K`;
    /// `[src, src + n)` and `[dst, dst + n)` are valid and disjoint; `at + 320 - 8 * K <= n`.
    #[target_feature(enable = "avx512f")]
    #[inline]
    unsafe fn copy_avx512_alignq<const K: i32>(
        src: *const u8,
        dst: *mut u8,
        mut at: usize,
        n: usize,
    ) -> usize {
        let shift = (K as usize) * 8;
        let stop = n - (320 - shift);
        // SAFETY: `at >= 64 > shift` so `src.add(at - shift) >= src` and is 64B-aligned;
        // `at <= stop` implies `at - shift + 320 <= n`, so all 5 loads stay inside `[src, src + n)`.
        unsafe {
            let mut prev = _mm512_load_si512(src.add(at - shift).cast::<__m512i>());
            while at <= stop {
                let f = src.add(at - shift).cast::<__m512i>();
                let t = dst.add(at).cast::<__m512i>();
                let c0 = _mm512_load_si512(f.add(1));
                let c1 = _mm512_load_si512(f.add(2));
                let c2 = _mm512_load_si512(f.add(3));
                let c3 = _mm512_load_si512(f.add(4));
                _mm512_store_si512(t, _mm512_alignr_epi64::<K>(c0, prev));
                _mm512_store_si512(t.add(1), _mm512_alignr_epi64::<K>(c1, c0));
                _mm512_store_si512(t.add(2), _mm512_alignr_epi64::<K>(c2, c1));
                _mm512_store_si512(t.add(3), _mm512_alignr_epi64::<K>(c3, c2));
                prev = c3;
                at += 256;
            }
        }
        at
    }

    /// AVX-512 cache-line-aligned non-overlapping byte copy (256 bytes/iter). Uses split-free
    /// aligned loads + `VALIGNQ` when `src` and `dst` differ by a non-zero qword offset mod 64.
    ///
    /// # Safety
    /// CPU has AVX-512F; `n >= 128`; `[src, src + n)` and `[dst, dst + n)` are valid and disjoint.
    #[target_feature(enable = "avx512f")]
    pub(super) unsafe fn copy_avx512(src: *const u8, dst: *mut u8, n: usize) {
        // Leading unaligned 64B copy, then advance `at` to a 64-byte-aligned `dst` address.
        // SAFETY: `n >= 128 >= 64` and ranges are disjoint.
        unsafe {
            let v = _mm512_loadu_si512(src.cast::<__m512i>());
            _mm512_storeu_si512(dst.cast::<__m512i>(), v);
        }
        let mut at = 64 - (dst.addr() & 63);
        let rel = src.addr().wrapping_add(at) & 63;
        if rel != 0 && (rel & 7) == 0 && n >= 384 {
            if at < 64 {
                // Ensure `at >= 64` so `src.add(at - rel) >= src` is strictly in bounds.
                // SAFETY: `n >= 384`, so `at + 64 <= 127 < n`; `dst.add(at)` is 64B-aligned.
                unsafe {
                    let v = _mm512_loadu_si512(src.add(at).cast::<__m512i>());
                    _mm512_store_si512(dst.add(at).cast::<__m512i>(), v);
                }
                at += 64;
            }
            if at + (320 - rel) <= n {
                // SAFETY: `at >= 64`, `dst.add(at)` is 64B-aligned, `rel == 8 * K`, and bounds checked.
                at = unsafe {
                    match rel >> 3 {
                        1 => copy_avx512_alignq::<1>(src, dst, at, n),
                        2 => copy_avx512_alignq::<2>(src, dst, at, n),
                        3 => copy_avx512_alignq::<3>(src, dst, at, n),
                        4 => copy_avx512_alignq::<4>(src, dst, at, n),
                        5 => copy_avx512_alignq::<5>(src, dst, at, n),
                        6 => copy_avx512_alignq::<6>(src, dst, at, n),
                        _ => copy_avx512_alignq::<7>(src, dst, at, n),
                    }
                };
            }
        } else {
            while at + 256 <= n {
                // SAFETY: `[at, at + 256)` is inside both disjoint ranges; `dst.add(at)` is 64B-aligned.
                unsafe {
                    let f = src.add(at).cast::<__m512i>();
                    let t = dst.add(at).cast::<__m512i>();
                    let v0 = _mm512_loadu_si512(f);
                    let v1 = _mm512_loadu_si512(f.add(1));
                    let v2 = _mm512_loadu_si512(f.add(2));
                    let v3 = _mm512_loadu_si512(f.add(3));
                    _mm512_store_si512(t, v0);
                    _mm512_store_si512(t.add(1), v1);
                    _mm512_store_si512(t.add(2), v2);
                    _mm512_store_si512(t.add(3), v3);
                }
                at += 256;
            }
        }
        while at + 64 <= n {
            // SAFETY: `[at, at + 64)` is inside both disjoint ranges; `dst.add(at)` is 64B-aligned.
            unsafe {
                let v = _mm512_loadu_si512(src.add(at).cast::<__m512i>());
                _mm512_store_si512(dst.add(at).cast::<__m512i>(), v);
            }
            at += 64;
        }
        if at < n {
            // SAFETY: `n >= 128 >= 64` and ranges are disjoint; copies the final 64 bytes.
            unsafe {
                let v = _mm512_loadu_si512(src.add(n - 64).cast::<__m512i>());
                _mm512_storeu_si512(dst.add(n - 64).cast::<__m512i>(), v);
            }
        }
    }

    /// AVX-512 cache-line-aligned fill of `bytes` (`>= 128`, multiple of `elem_sz`) with `raw`.
    ///
    /// # Safety
    /// CPU has AVX-512F; `[dst, dst + bytes)` is exclusively writable and `dst` is aligned to `elem_sz`.
    #[target_feature(enable = "avx512f")]
    pub(super) unsafe fn fill_avx512(dst: *mut u8, bytes: usize, elem_sz: usize, raw: u64) {
        debug_assert!(dst.addr().is_multiple_of(elem_sz));
        let v: __m512i = match elem_sz {
            1 => _mm512_set1_epi8(raw as i8),
            2 => _mm512_set1_epi16(raw as i16),
            4 => _mm512_set1_epi32(raw as i32),
            _ => _mm512_set1_epi64(raw as i64),
        };
        // SAFETY: `bytes >= 128 >= 64`; `at = 64 - (dst & 63)` stays a multiple of `elem_sz`.
        unsafe { _mm512_storeu_si512(dst.cast::<__m512i>(), v) };
        let mut at = 64 - (dst.addr() & 63);
        while at + 256 <= bytes {
            // SAFETY: `[at, at + 256)` is inside `[dst, dst + bytes)` and 64B-aligned.
            unsafe {
                let t = dst.add(at).cast::<__m512i>();
                _mm512_store_si512(t, v);
                _mm512_store_si512(t.add(1), v);
                _mm512_store_si512(t.add(2), v);
                _mm512_store_si512(t.add(3), v);
            }
            at += 256;
        }
        while at + 64 <= bytes {
            // SAFETY: `[at, at + 64)` is inside `[dst, dst + bytes)` and 64B-aligned.
            unsafe { _mm512_store_si512(dst.add(at).cast::<__m512i>(), v) };
            at += 64;
        }
        if at < bytes {
            // SAFETY: `bytes >= 128 >= 64`; both `bytes` and `64` are multiples of `elem_sz`.
            unsafe { _mm512_storeu_si512(dst.add(bytes - 64).cast::<__m512i>(), v) };
        }
    }

    /// AVX2 32-byte-aligned non-overlapping byte copy (128 bytes/iter, zero store cache-line splits).
    ///
    /// # Safety
    /// CPU has AVX2; `n >= 128`; `[src, src + n)` and `[dst, dst + n)` are valid and disjoint.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn copy_avx2(src: *const u8, dst: *mut u8, n: usize) {
        // SAFETY: `n >= 128 >= 32` and ranges are disjoint.
        unsafe {
            let v = _mm256_loadu_si256(src.cast::<__m256i>());
            _mm256_storeu_si256(dst.cast::<__m256i>(), v);
        }
        let mut at = 32 - (dst.addr() & 31);
        while at + 128 <= n {
            // SAFETY: `[at, at + 128)` is inside both disjoint ranges; `dst.add(at)` is 32B-aligned.
            unsafe {
                let f = src.add(at).cast::<__m256i>();
                let t = dst.add(at).cast::<__m256i>();
                let v0 = _mm256_loadu_si256(f);
                let v1 = _mm256_loadu_si256(f.add(1));
                let v2 = _mm256_loadu_si256(f.add(2));
                let v3 = _mm256_loadu_si256(f.add(3));
                _mm256_store_si256(t, v0);
                _mm256_store_si256(t.add(1), v1);
                _mm256_store_si256(t.add(2), v2);
                _mm256_store_si256(t.add(3), v3);
            }
            at += 128;
        }
        while at + 32 <= n {
            // SAFETY: `[at, at + 32)` is inside both disjoint ranges; `dst.add(at)` is 32B-aligned.
            unsafe {
                let v = _mm256_loadu_si256(src.add(at).cast::<__m256i>());
                _mm256_store_si256(dst.add(at).cast::<__m256i>(), v);
            }
            at += 32;
        }
        if at < n {
            // SAFETY: `n >= 128 >= 32` and ranges are disjoint; copies the final 32 bytes.
            unsafe {
                let v = _mm256_loadu_si256(src.add(n - 32).cast::<__m256i>());
                _mm256_storeu_si256(dst.add(n - 32).cast::<__m256i>(), v);
            }
        }
    }

    /// AVX2 32-byte-aligned fill of `bytes` (`>= 128`, multiple of `elem_sz`) with `raw`.
    ///
    /// # Safety
    /// CPU has AVX2; `[dst, dst + bytes)` is exclusively writable and `dst` is aligned to `elem_sz`.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn fill_avx2(dst: *mut u8, bytes: usize, elem_sz: usize, raw: u64) {
        debug_assert!(dst.addr().is_multiple_of(elem_sz));
        let v = match elem_sz {
            1 => _mm256_set1_epi8(raw as i8),
            2 => _mm256_set1_epi16(raw as i16),
            4 => _mm256_set1_epi32(raw as i32),
            _ => _mm256_set1_epi64x(raw as i64),
        };
        // SAFETY: `bytes >= 128 >= 32`; `at = 32 - (dst & 31)` stays a multiple of `elem_sz`.
        unsafe { _mm256_storeu_si256(dst.cast::<__m256i>(), v) };
        let mut at = 32 - (dst.addr() & 31);
        while at + 128 <= bytes {
            // SAFETY: `[at, at + 128)` is inside `[dst, dst + bytes)` and 32B-aligned.
            unsafe {
                let t = dst.add(at).cast::<__m256i>();
                _mm256_store_si256(t, v);
                _mm256_store_si256(t.add(1), v);
                _mm256_store_si256(t.add(2), v);
                _mm256_store_si256(t.add(3), v);
            }
            at += 128;
        }
        while at + 32 <= bytes {
            // SAFETY: `[at, at + 32)` is inside `[dst, dst + bytes)` and 32B-aligned.
            unsafe { _mm256_store_si256(dst.add(at).cast::<__m256i>(), v) };
            at += 32;
        }
        if at < bytes {
            // SAFETY: `bytes >= 128 >= 32`; both `bytes` and `32` are multiples of `elem_sz`,
            // so `bytes - 32` is aligned to `elem_sz` and repeating `v` writes exact elements.
            unsafe { _mm256_storeu_si256(dst.add(bytes - 32).cast::<__m256i>(), v) };
        }
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn rev_bytes(v: __m256i, shuf: __m256i) -> __m256i {
        let r = _mm256_shuffle_epi8(v, shuf);
        _mm256_permute4x64_epi64::<0x4E>(r)
    }

    /// AVX2 in-place byte reverse (128 bytes/iter).
    ///
    /// # Safety
    /// CPU has AVX2.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn reverse_u8_avx2(s: &mut [u8]) {
        let shuf = _mm256_setr_epi8(
            15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8, 7,
            6, 5, 4, 3, 2, 1, 0,
        );
        let p = s.as_mut_ptr();
        let (mut lo, mut hi) = (0, s.len());
        while lo + 128 <= hi {
            // SAFETY: `[lo, lo+64)` and `[hi-64, hi)` are disjoint and inside `s`.
            unsafe {
                let a0 = _mm256_loadu_si256(p.add(lo).cast::<__m256i>());
                let a1 = _mm256_loadu_si256(p.add(lo + 32).cast::<__m256i>());
                let b0 = _mm256_loadu_si256(p.add(hi - 32).cast::<__m256i>());
                let b1 = _mm256_loadu_si256(p.add(hi - 64).cast::<__m256i>());
                _mm256_storeu_si256(p.add(lo).cast::<__m256i>(), rev_bytes(b0, shuf));
                _mm256_storeu_si256(p.add(lo + 32).cast::<__m256i>(), rev_bytes(b1, shuf));
                _mm256_storeu_si256(p.add(hi - 32).cast::<__m256i>(), rev_bytes(a0, shuf));
                _mm256_storeu_si256(p.add(hi - 64).cast::<__m256i>(), rev_bytes(a1, shuf));
            }
            lo += 64;
            hi -= 64;
        }
        if lo + 64 <= hi {
            // SAFETY: `[lo, lo+32)` and `[hi-32, hi)` are disjoint and inside `s`.
            unsafe {
                let a = _mm256_loadu_si256(p.add(lo).cast::<__m256i>());
                let b = _mm256_loadu_si256(p.add(hi - 32).cast::<__m256i>());
                _mm256_storeu_si256(p.add(lo).cast::<__m256i>(), rev_bytes(b, shuf));
                _mm256_storeu_si256(p.add(hi - 32).cast::<__m256i>(), rev_bytes(a, shuf));
            }
            lo += 32;
            hi -= 32;
        }
        s[lo..hi].reverse();
    }

    /// AVX2 in-place `u16` reverse (64 elements / 128 bytes per iter).
    ///
    /// # Safety
    /// CPU has AVX2.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn reverse_u16_avx2(s: &mut [u16]) {
        let shuf = _mm256_setr_epi8(
            14, 15, 12, 13, 10, 11, 8, 9, 6, 7, 4, 5, 2, 3, 0, 1, 14, 15, 12, 13, 10, 11, 8, 9, 6,
            7, 4, 5, 2, 3, 0, 1,
        );
        let p = s.as_mut_ptr();
        let (mut lo, mut hi) = (0, s.len());
        while lo + 64 <= hi {
            // SAFETY: `[lo, lo+32)` and `[hi-32, hi)` are disjoint and inside `s`.
            unsafe {
                let a0 = _mm256_loadu_si256(p.add(lo).cast::<__m256i>());
                let a1 = _mm256_loadu_si256(p.add(lo + 16).cast::<__m256i>());
                let b0 = _mm256_loadu_si256(p.add(hi - 16).cast::<__m256i>());
                let b1 = _mm256_loadu_si256(p.add(hi - 32).cast::<__m256i>());
                _mm256_storeu_si256(p.add(lo).cast::<__m256i>(), rev_bytes(b0, shuf));
                _mm256_storeu_si256(p.add(lo + 16).cast::<__m256i>(), rev_bytes(b1, shuf));
                _mm256_storeu_si256(p.add(hi - 16).cast::<__m256i>(), rev_bytes(a0, shuf));
                _mm256_storeu_si256(p.add(hi - 32).cast::<__m256i>(), rev_bytes(a1, shuf));
            }
            lo += 32;
            hi -= 32;
        }
        if lo + 32 <= hi {
            // SAFETY: `[lo, lo+16)` and `[hi-16, hi)` are disjoint and inside `s`.
            unsafe {
                let a = _mm256_loadu_si256(p.add(lo).cast::<__m256i>());
                let b = _mm256_loadu_si256(p.add(hi - 16).cast::<__m256i>());
                _mm256_storeu_si256(p.add(lo).cast::<__m256i>(), rev_bytes(b, shuf));
                _mm256_storeu_si256(p.add(hi - 16).cast::<__m256i>(), rev_bytes(a, shuf));
            }
            lo += 16;
            hi -= 16;
        }
        s[lo..hi].reverse();
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn rev_u32(v: __m256i) -> __m256i {
        let r = _mm256_shuffle_epi32::<0x1B>(v);
        _mm256_permute4x64_epi64::<0x4E>(r)
    }

    /// AVX2 in-place `u32` reverse (32 elements / 128 bytes per iter).
    ///
    /// # Safety
    /// CPU has AVX2.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn reverse_u32_avx2(s: &mut [u32]) {
        let p = s.as_mut_ptr();
        let (mut lo, mut hi) = (0, s.len());
        while lo + 32 <= hi {
            // SAFETY: `[lo, lo+16)` and `[hi-16, hi)` are disjoint and inside `s`.
            unsafe {
                let a0 = _mm256_loadu_si256(p.add(lo).cast::<__m256i>());
                let a1 = _mm256_loadu_si256(p.add(lo + 8).cast::<__m256i>());
                let b0 = _mm256_loadu_si256(p.add(hi - 8).cast::<__m256i>());
                let b1 = _mm256_loadu_si256(p.add(hi - 16).cast::<__m256i>());
                _mm256_storeu_si256(p.add(lo).cast::<__m256i>(), rev_u32(b0));
                _mm256_storeu_si256(p.add(lo + 8).cast::<__m256i>(), rev_u32(b1));
                _mm256_storeu_si256(p.add(hi - 8).cast::<__m256i>(), rev_u32(a0));
                _mm256_storeu_si256(p.add(hi - 16).cast::<__m256i>(), rev_u32(a1));
            }
            lo += 16;
            hi -= 16;
        }
        if lo + 16 <= hi {
            // SAFETY: `[lo, lo+8)` and `[hi-8, hi)` are disjoint and inside `s`.
            unsafe {
                let a = _mm256_loadu_si256(p.add(lo).cast::<__m256i>());
                let b = _mm256_loadu_si256(p.add(hi - 8).cast::<__m256i>());
                _mm256_storeu_si256(p.add(lo).cast::<__m256i>(), rev_u32(b));
                _mm256_storeu_si256(p.add(hi - 8).cast::<__m256i>(), rev_u32(a));
            }
            lo += 8;
            hi -= 8;
        }
        s[lo..hi].reverse();
    }

    /// AVX2 in-place `u64` reverse (16 elements / 128 bytes per iter).
    ///
    /// # Safety
    /// CPU has AVX2.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn reverse_u64_avx2(s: &mut [u64]) {
        let p = s.as_mut_ptr();
        let (mut lo, mut hi) = (0, s.len());
        while lo + 16 <= hi {
            // SAFETY: `[lo, lo+8)` and `[hi-8, hi)` are disjoint and inside `s`.
            unsafe {
                let a0 = _mm256_loadu_si256(p.add(lo).cast::<__m256i>());
                let a1 = _mm256_loadu_si256(p.add(lo + 4).cast::<__m256i>());
                let b0 = _mm256_loadu_si256(p.add(hi - 4).cast::<__m256i>());
                let b1 = _mm256_loadu_si256(p.add(hi - 8).cast::<__m256i>());
                _mm256_storeu_si256(
                    p.add(lo).cast::<__m256i>(),
                    _mm256_permute4x64_epi64::<0x1B>(b0),
                );
                _mm256_storeu_si256(
                    p.add(lo + 4).cast::<__m256i>(),
                    _mm256_permute4x64_epi64::<0x1B>(b1),
                );
                _mm256_storeu_si256(
                    p.add(hi - 4).cast::<__m256i>(),
                    _mm256_permute4x64_epi64::<0x1B>(a0),
                );
                _mm256_storeu_si256(
                    p.add(hi - 8).cast::<__m256i>(),
                    _mm256_permute4x64_epi64::<0x1B>(a1),
                );
            }
            lo += 8;
            hi -= 8;
        }
        if lo + 8 <= hi {
            // SAFETY: `[lo, lo+4)` and `[hi-4, hi)` are disjoint and inside `s`.
            unsafe {
                let a = _mm256_loadu_si256(p.add(lo).cast::<__m256i>());
                let b = _mm256_loadu_si256(p.add(hi - 4).cast::<__m256i>());
                _mm256_storeu_si256(
                    p.add(lo).cast::<__m256i>(),
                    _mm256_permute4x64_epi64::<0x1B>(b),
                );
                _mm256_storeu_si256(
                    p.add(hi - 4).cast::<__m256i>(),
                    _mm256_permute4x64_epi64::<0x1B>(a),
                );
            }
            lo += 4;
            hi -= 4;
        }
        s[lo..hi].reverse();
    }
}

#[cfg(all(
    target_arch = "aarch64",
    target_feature = "neon",
    target_endian = "little"
))]
mod simd_arm {
    use core::arch::aarch64::{
        uint8x16_t, vdupq_n_u8, vdupq_n_u16, vdupq_n_u32, vdupq_n_u64, vextq_u8, vextq_u16,
        vextq_u32, vextq_u64, vld1q_u8, vld1q_u16, vld1q_u32, vld1q_u64, vqtbl1q_u8,
        vreinterpretq_u8_u16, vreinterpretq_u8_u32, vreinterpretq_u8_u64, vrev64q_u8, vrev64q_u16,
        vrev64q_u32, vst1q_u8, vst1q_u16, vst1q_u32, vst1q_u64,
    };

    /// NEON cache-line-aligned non-overlapping byte copy (128 bytes/iter).
    ///
    /// # Safety
    /// NEON is enabled; `n >= 128`; `[src, src + n)` and `[dst, dst + n)` are valid and disjoint.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn copy_neon(src: *const u8, dst: *mut u8, n: usize) {
        // Leading 64B copy, then align `dst` to 64B cache-line boundary.
        // SAFETY: `n >= 128 >= 64` and ranges are disjoint.
        unsafe {
            let v0 = vld1q_u8(src);
            let v1 = vld1q_u8(src.add(16));
            let v2 = vld1q_u8(src.add(32));
            let v3 = vld1q_u8(src.add(48));
            vst1q_u8(dst, v0);
            vst1q_u8(dst.add(16), v1);
            vst1q_u8(dst.add(32), v2);
            vst1q_u8(dst.add(48), v3);
        }
        let mut at = 64 - (dst.addr() & 63);
        while at + 128 <= n {
            // SAFETY: `[at, at + 128)` is inside both disjoint ranges.
            unsafe {
                let f = src.add(at);
                let t = dst.add(at);
                let v0 = vld1q_u8(f);
                let v1 = vld1q_u8(f.add(16));
                let v2 = vld1q_u8(f.add(32));
                let v3 = vld1q_u8(f.add(48));
                let v4 = vld1q_u8(f.add(64));
                let v5 = vld1q_u8(f.add(80));
                let v6 = vld1q_u8(f.add(96));
                let v7 = vld1q_u8(f.add(112));
                vst1q_u8(t, v0);
                vst1q_u8(t.add(16), v1);
                vst1q_u8(t.add(32), v2);
                vst1q_u8(t.add(48), v3);
                vst1q_u8(t.add(64), v4);
                vst1q_u8(t.add(80), v5);
                vst1q_u8(t.add(96), v6);
                vst1q_u8(t.add(112), v7);
            }
            at += 128;
        }
        while at + 16 <= n {
            // SAFETY: `[at, at + 16)` is inside both disjoint ranges.
            unsafe {
                let v = vld1q_u8(src.add(at));
                vst1q_u8(dst.add(at), v);
            }
            at += 16;
        }
        if at < n {
            // SAFETY: `n >= 128 >= 16` and ranges are disjoint; copies the final 16 bytes.
            unsafe {
                let v = vld1q_u8(src.add(n - 16));
                vst1q_u8(dst.add(n - 16), v);
            }
        }
    }

    /// NEON cache-line-aligned fill of `bytes` (`>= 64`, multiple of `elem_sz`) with `raw`.
    ///
    /// # Safety
    /// NEON is enabled; `[dst, dst + bytes)` is exclusively writable and `dst` is aligned to `elem_sz`.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn fill_neon(dst: *mut u8, bytes: usize, elem_sz: usize, raw: u64) {
        debug_assert!(dst.addr().is_multiple_of(elem_sz));
        let v = match elem_sz {
            1 => vdupq_n_u8(raw as u8),
            2 => vreinterpretq_u8_u16(vdupq_n_u16(raw as u16)),
            4 => vreinterpretq_u8_u32(vdupq_n_u32(raw as u32)),
            _ => vreinterpretq_u8_u64(vdupq_n_u64(raw)),
        };
        // Leading 64B store, then align `dst` to 64B (`at` stays a multiple of `elem_sz`).
        // SAFETY: `bytes >= 64`.
        unsafe {
            vst1q_u8(dst, v);
            vst1q_u8(dst.add(16), v);
            vst1q_u8(dst.add(32), v);
            vst1q_u8(dst.add(48), v);
        }
        let mut at = 64 - (dst.addr() & 63);
        while at + 128 <= bytes {
            // SAFETY: `[at, at + 128)` is inside `[dst, dst + bytes)`.
            unsafe {
                let t = dst.add(at);
                vst1q_u8(t, v);
                vst1q_u8(t.add(16), v);
                vst1q_u8(t.add(32), v);
                vst1q_u8(t.add(48), v);
                vst1q_u8(t.add(64), v);
                vst1q_u8(t.add(80), v);
                vst1q_u8(t.add(96), v);
                vst1q_u8(t.add(112), v);
            }
            at += 128;
        }
        if at + 64 <= bytes {
            // SAFETY: `[at, at + 64)` is inside `[dst, dst + bytes)`.
            unsafe {
                let t = dst.add(at);
                vst1q_u8(t, v);
                vst1q_u8(t.add(16), v);
                vst1q_u8(t.add(32), v);
                vst1q_u8(t.add(48), v);
            }
            at += 64;
        }
        if at < bytes {
            // SAFETY: `bytes >= 64`; both `bytes` and `64` are multiples of `elem_sz`.
            unsafe {
                let t = dst.add(bytes - 64);
                vst1q_u8(t, v);
                vst1q_u8(t.add(16), v);
                vst1q_u8(t.add(32), v);
                vst1q_u8(t.add(48), v);
            }
        }
    }

    #[target_feature(enable = "neon")]
    #[inline]
    unsafe fn rev_u8_ext(v: uint8x16_t) -> uint8x16_t {
        let r = vrev64q_u8(v);
        vextq_u8::<8>(r, r)
    }

    /// NEON + integer hybrid in-place `u8` reverse (128 bytes/iter, 64B-aligned front).
    /// Aligns the front cursor to a 64B cache line to eliminate cross-iteration partial-line
    /// store-load hazards, then reverses 4 vectors via NEON `vqtbl1q_u8` (V0 + V1 store-data)
    /// in parallel with 4 vectors via 8x `u64::swap_bytes` (integer `rev` + `ldp`/`stp`, zero
    /// V0/V1 usage) so Neoverse-N2 reaches full load/store bandwidth without V-pipe saturation.
    ///
    /// # Safety
    /// NEON is enabled.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn reverse_u8_neon(s: &mut [u8]) {
        const IDX: [u8; 16] = [15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0];
        // SAFETY: `IDX` has 16 bytes.
        let idx = unsafe { vld1q_u8(IDX.as_ptr()) };
        let p = s.as_mut_ptr();
        let (mut lo, mut hi) = (0, s.len());
        // Peel 16B pairs to 64B-align `p.add(lo)` when `p` is 16B-aligned (e.g. BYTES_DATA = cell + 16).
        if (p.addr() & 15) == 0 {
            while lo + 32 <= hi && (p.addr().wrapping_add(lo) & 63) != 0 {
                // SAFETY: `[lo, lo+16)` and `[hi-16, hi)` are disjoint and inside `s`.
                unsafe {
                    let a = vld1q_u8(p.add(lo));
                    let b = vld1q_u8(p.add(hi - 16));
                    vst1q_u8(p.add(lo), vqtbl1q_u8(b, idx));
                    vst1q_u8(p.add(hi - 16), vqtbl1q_u8(a, idx));
                }
                lo += 16;
                hi -= 16;
            }
        }
        while lo + 128 <= hi {
            // SAFETY: `[lo, lo+64)` and `[hi-64, hi)` are disjoint and inside `s`.
            unsafe {
                let fp = p.add(lo);
                let bp = p.add(hi - 64);
                let a0 = vld1q_u8(fp);
                let a1 = vld1q_u8(fp.add(16));
                let a2_lo = fp.add(32).cast::<u64>().read_unaligned();
                let a2_hi = fp.add(40).cast::<u64>().read_unaligned();
                let a3_lo = fp.add(48).cast::<u64>().read_unaligned();
                let a3_hi = fp.add(56).cast::<u64>().read_unaligned();
                let b3_hi = bp.cast::<u64>().read_unaligned();
                let b3_lo = bp.add(8).cast::<u64>().read_unaligned();
                let b2_hi = bp.add(16).cast::<u64>().read_unaligned();
                let b2_lo = bp.add(24).cast::<u64>().read_unaligned();
                let b1 = vld1q_u8(bp.add(32));
                let b0 = vld1q_u8(bp.add(48));
                vst1q_u8(fp, vqtbl1q_u8(b0, idx));
                vst1q_u8(fp.add(16), vqtbl1q_u8(b1, idx));
                fp.add(32).cast::<u64>().write_unaligned(b2_lo.swap_bytes());
                fp.add(40).cast::<u64>().write_unaligned(b2_hi.swap_bytes());
                fp.add(48).cast::<u64>().write_unaligned(b3_lo.swap_bytes());
                fp.add(56).cast::<u64>().write_unaligned(b3_hi.swap_bytes());
                bp.cast::<u64>().write_unaligned(a3_hi.swap_bytes());
                bp.add(8).cast::<u64>().write_unaligned(a3_lo.swap_bytes());
                bp.add(16).cast::<u64>().write_unaligned(a2_hi.swap_bytes());
                bp.add(24).cast::<u64>().write_unaligned(a2_lo.swap_bytes());
                vst1q_u8(bp.add(32), vqtbl1q_u8(a1, idx));
                vst1q_u8(bp.add(48), vqtbl1q_u8(a0, idx));
            }
            lo += 64;
            hi -= 64;
        }
        while lo + 64 <= hi {
            // SAFETY: `[lo, lo+32)` and `[hi-32, hi)` are disjoint and inside `s`.
            unsafe {
                let fp = p.add(lo);
                let bp = p.add(hi - 32);
                let a0 = vld1q_u8(fp);
                let a1 = vld1q_u8(fp.add(16));
                let b1 = vld1q_u8(bp);
                let b0 = vld1q_u8(bp.add(16));
                vst1q_u8(fp, vqtbl1q_u8(b0, idx));
                vst1q_u8(fp.add(16), rev_u8_ext(b1));
                vst1q_u8(bp, rev_u8_ext(a1));
                vst1q_u8(bp.add(16), vqtbl1q_u8(a0, idx));
            }
            lo += 32;
            hi -= 32;
        }
        if lo + 32 <= hi {
            // SAFETY: `[lo, lo+16)` and `[hi-16, hi)` are disjoint and inside `s`.
            unsafe {
                let a = vld1q_u8(p.add(lo));
                let b = vld1q_u8(p.add(hi - 16));
                vst1q_u8(p.add(lo), vqtbl1q_u8(b, idx));
                vst1q_u8(p.add(hi - 16), rev_u8_ext(a));
            }
            lo += 16;
            hi -= 16;
        }
        s[lo..hi].reverse();
    }

    /// NEON in-place `u16` reverse using 2/cycle `vrev64q_u16` + `vextq_u16` (64 bytes/iter).
    ///
    /// # Safety
    /// NEON is enabled.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn reverse_u16_neon(s: &mut [u16]) {
        let p = s.as_mut_ptr();
        let (mut lo, mut hi) = (0, s.len());
        while lo + 32 <= hi {
            // SAFETY: `[lo, lo+16)` and `[hi-16, hi)` are disjoint and inside `s`.
            unsafe {
                let a0 = vld1q_u16(p.add(lo));
                let a1 = vld1q_u16(p.add(lo + 8));
                let b1 = vld1q_u16(p.add(hi - 16));
                let b0 = vld1q_u16(p.add(hi - 8));
                let rb0 = vrev64q_u16(b0);
                let rb1 = vrev64q_u16(b1);
                let ra0 = vrev64q_u16(a0);
                let ra1 = vrev64q_u16(a1);
                vst1q_u16(p.add(lo), vextq_u16::<4>(rb0, rb0));
                vst1q_u16(p.add(lo + 8), vextq_u16::<4>(rb1, rb1));
                vst1q_u16(p.add(hi - 16), vextq_u16::<4>(ra1, ra1));
                vst1q_u16(p.add(hi - 8), vextq_u16::<4>(ra0, ra0));
            }
            lo += 16;
            hi -= 16;
        }
        if lo + 16 <= hi {
            // SAFETY: `[lo, lo+8)` and `[hi-8, hi)` are disjoint and inside `s`.
            unsafe {
                let a = vld1q_u16(p.add(lo));
                let b = vld1q_u16(p.add(hi - 8));
                let rb = vrev64q_u16(b);
                let ra = vrev64q_u16(a);
                vst1q_u16(p.add(lo), vextq_u16::<4>(rb, rb));
                vst1q_u16(p.add(hi - 8), vextq_u16::<4>(ra, ra));
            }
            lo += 8;
            hi -= 8;
        }
        s[lo..hi].reverse();
    }

    /// NEON in-place `u32` reverse using 2/cycle `vrev64q_u32` + `vextq_u32` (64 bytes/iter).
    ///
    /// # Safety
    /// NEON is enabled.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn reverse_u32_neon(s: &mut [u32]) {
        let p = s.as_mut_ptr();
        let (mut lo, mut hi) = (0, s.len());
        while lo + 16 <= hi {
            // SAFETY: `[lo, lo+8)` and `[hi-8, hi)` are disjoint and inside `s`.
            unsafe {
                let a0 = vld1q_u32(p.add(lo));
                let a1 = vld1q_u32(p.add(lo + 4));
                let b1 = vld1q_u32(p.add(hi - 8));
                let b0 = vld1q_u32(p.add(hi - 4));
                let rb0 = vrev64q_u32(b0);
                let rb1 = vrev64q_u32(b1);
                let ra0 = vrev64q_u32(a0);
                let ra1 = vrev64q_u32(a1);
                vst1q_u32(p.add(lo), vextq_u32::<2>(rb0, rb0));
                vst1q_u32(p.add(lo + 4), vextq_u32::<2>(rb1, rb1));
                vst1q_u32(p.add(hi - 8), vextq_u32::<2>(ra1, ra1));
                vst1q_u32(p.add(hi - 4), vextq_u32::<2>(ra0, ra0));
            }
            lo += 8;
            hi -= 8;
        }
        if lo + 8 <= hi {
            // SAFETY: `[lo, lo+4)` and `[hi-4, hi)` are disjoint and inside `s`.
            unsafe {
                let a = vld1q_u32(p.add(lo));
                let b = vld1q_u32(p.add(hi - 4));
                let rb = vrev64q_u32(b);
                let ra = vrev64q_u32(a);
                vst1q_u32(p.add(lo), vextq_u32::<2>(rb, rb));
                vst1q_u32(p.add(hi - 4), vextq_u32::<2>(ra, ra));
            }
            lo += 4;
            hi -= 4;
        }
        s[lo..hi].reverse();
    }

    /// NEON in-place `u64` reverse using `vextq_u64::<1>` (8 elems / 64B per iter).
    ///
    /// # Safety
    /// NEON is enabled.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn reverse_u64_neon(s: &mut [u64]) {
        let p = s.as_mut_ptr();
        let (mut lo, mut hi) = (0, s.len());
        while lo + 8 <= hi {
            // SAFETY: `[lo, lo+4)` and `[hi-4, hi)` are disjoint and inside `s`.
            unsafe {
                let a0 = vld1q_u64(p.add(lo));
                let a1 = vld1q_u64(p.add(lo + 2));
                let b1 = vld1q_u64(p.add(hi - 4));
                let b0 = vld1q_u64(p.add(hi - 2));
                vst1q_u64(p.add(lo), vextq_u64::<1>(b0, b0));
                vst1q_u64(p.add(lo + 2), vextq_u64::<1>(b1, b1));
                vst1q_u64(p.add(hi - 4), vextq_u64::<1>(a1, a1));
                vst1q_u64(p.add(hi - 2), vextq_u64::<1>(a0, a0));
            }
            lo += 4;
            hi -= 4;
        }
        if lo + 4 <= hi {
            // SAFETY: `[lo, lo+2)` and `[hi-2, hi)` are disjoint and inside `s`.
            unsafe {
                let a = vld1q_u64(p.add(lo));
                let b = vld1q_u64(p.add(hi - 2));
                vst1q_u64(p.add(lo), vextq_u64::<1>(b, b));
                vst1q_u64(p.add(hi - 2), vextq_u64::<1>(a, a));
            }
            lo += 2;
            hi -= 2;
        }
        s[lo..hi].reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_first_and_last() {
        for n in [0usize, 1, 5, 63, 64, 65, 130, 300] {
            for hit in 0..n {
                let mut s = vec![7u32; n];
                s[hit] = 9;
                assert_eq!(find(&s, 9, true), Some(hit), "{n} {hit}");
                assert_eq!(find(&s, 9, false), Some(hit), "{n} {hit}");
                s[0] = 9;
                assert_eq!(find(&s, 9, true), Some(0), "{n} {hit}");
                assert_eq!(find(&s, 9, false), Some(hit), "{n} {hit}");
            }
            assert_eq!(find(&vec![7u32; n], 9, true), None);
            assert_eq!(find(&vec![7u32; n], 9, false), None);
        }
        // 0 is equal to -0, NaN to nothing.
        assert_eq!(find(&[1.0, -0.0, 0.0], 0.0, true), Some(1));
        assert_eq!(find(&[f64::NAN], f64::NAN, true), None);
    }

    /// Each store is NumericToRawBytes of `array_buffer.rs`.
    #[test]
    fn stores_as_the_element_store() {
        let xs = [
            0.0,
            -0.0,
            0.5,
            1.5,
            2.5,
            -0.5,
            -1.0,
            127.5,
            128.0,
            254.5,
            255.0,
            255.5,
            256.0,
            65535.9,
            65536.0,
            -32769.0,
            2147483648.0,
            4294967295.5,
            4294967296.0,
            -2147483649.0,
            9007199254740991.0,
            9007199254740992.0,
            1e19,
            -1e19,
            1e300,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            5e-324,
            1e-8,
            65504.0,
            65520.0,
            3.4e38,
            3.5e38,
        ];
        for t in 0..12u8 {
            for x in xs {
                let raw = with_type!(t, T => {
                    let e = <T as Element>::store(x);
                    let mut b = [0u8; 8];
                    // SAFETY: an element of at most 8 bytes, read as bytes.
                    unsafe {
                        core::ptr::copy_nonoverlapping((&raw const e).cast::<u8>(), b.as_mut_ptr(), size_of::<T>());
                    }
                    u64::from_le_bytes(b)
                }, continue);
                let size = ab::elem_size(t);
                let mask = if size == 8 {
                    u64::MAX
                } else {
                    (1 << (8 * size)) - 1
                };
                assert_eq!(raw, ab::number_to_raw(t, x) & mask, "type {t}, {x:e}");
            }
        }
    }

    #[test]
    fn sorts_bytes_and_floats() {
        let mut state = 12345u32;
        let mut next = || {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            state >> 8
        };
        for n in [0usize, 1, 2, 10, 63, 64, 200, 1000] {
            let bytes: Vec<u8> = (0..n).map(|_| next() as u8).collect();
            let (mut a, mut b) = (bytes.clone(), bytes.clone());
            sort_bytes(&mut a, 0);
            b.sort();
            assert_eq!(a, b);
            sort_bytes(&mut a, 0x80);
            b.sort_by_key(|&x| x as i8);
            assert_eq!(a, b);
        }
    }

    /// `Element::from_i32` matches `ab::number_to_raw(t, f64::from(x))` for every Number element
    /// type across boundary i32 values.
    #[test]
    fn from_i32_matches_number_to_raw() {
        let xs = [
            i32::MIN,
            i32::MIN + 1,
            -65536,
            -32769,
            -32768,
            -129,
            -128,
            -1,
            0,
            1,
            127,
            128,
            255,
            256,
            32767,
            32768,
            65535,
            65536,
            16_777_215,
            16_777_216,
            16_777_217,
            i32::MAX - 1,
            i32::MAX,
        ];
        for t in 0..12u8 {
            for x in xs {
                let raw = with_type!(t, T => {
                    let e = <T as Element>::from_i32(x);
                    let mut b = [0u8; 8];
                    // SAFETY: `e` is a Copy element of size 1, 2, 4 or 8 bytes.
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            (&raw const e).cast::<u8>(),
                            b.as_mut_ptr(),
                            size_of::<T>(),
                        );
                    }
                    u64::from_le_bytes(b)
                }, continue);
                let size = ab::elem_size(t);
                let mask = if size == 8 {
                    u64::MAX
                } else {
                    (1 << (8 * size)) - 1
                };
                assert_eq!(
                    raw,
                    ab::number_to_raw(t, f64::from(x)) & mask,
                    "type {t}, i32 {x}"
                );
            }
        }
    }

    /// SIMD reverse across all 4 element widths, lengths, and unaligned sub-slices (both SIMD and
    /// forced scalar paths).
    #[test]
    fn simd_reverse_all_widths_and_lengths() {
        use crate::string::search::with_path;
        let lengths: Vec<usize> = (0..=260)
            .chain([383, 384, 385, 511, 512, 1024, 4096, 4097])
            .collect();
        for path in [Path::Scalar, Kernel::detect().path()] {
            let _ = with_path(path, || {
                for &n in &lengths {
                    let mut a: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
                    let mut want = a.clone();
                    want.reverse();
                    reverse_u8(&mut a);
                    assert_eq!(a, want, "u8 n={n} path={path:?}");

                    let mut a16: Vec<u16> = (0..n).map(|i| (i * 257 + 13) as u16).collect();
                    let mut want16 = a16.clone();
                    want16.reverse();
                    reverse_u16(&mut a16);
                    assert_eq!(a16, want16, "u16 n={n} path={path:?}");

                    let mut a32: Vec<u32> = (0..n)
                        .map(|i| (i as u32).wrapping_mul(2654435761))
                        .collect();
                    let mut want32 = a32.clone();
                    want32.reverse();
                    reverse_u32(&mut a32);
                    assert_eq!(a32, want32, "u32 n={n} path={path:?}");

                    let mut a64: Vec<u64> = (0..n)
                        .map(|i| (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                        .collect();
                    let mut want64 = a64.clone();
                    want64.reverse();
                    reverse_u64(&mut a64);
                    assert_eq!(a64, want64, "u64 n={n} path={path:?}");
                }
                // Unaligned slice offsets.
                let mut buf: Vec<u8> = (0..260).map(|i| i as u8).collect();
                for off in 1..16 {
                    let mut sub = buf[off..off + 193].to_vec();
                    let mut want = sub.clone();
                    want.reverse();
                    reverse_u8(&mut buf[off..off + 193]);
                    assert_eq!(&buf[off..off + 193], &want[..], "unaligned off={off}");
                    buf[off..off + 193].copy_from_slice(&sub);
                    sub.clear();
                }
            });
        }
    }

    /// SIMD copy and fill across all widths, lengths, and disjoint/overlapping ranges.
    #[test]
    fn simd_copy_and_fill_all_widths_and_lengths() {
        use crate::string::search::with_path;
        let sizes = [
            0usize, 1, 7, 15, 16, 31, 32, 63, 64, 65, 127, 128, 129, 132, 160, 255, 256, 257, 512,
            2048, 4096, 4100,
        ];
        for path in [Path::Scalar, Kernel::detect().path()] {
            let _ = with_path(path, || {
                for &n in &sizes {
                    let src: Vec<u8> = (0..n).map(|i| (i * 73 + 5) as u8).collect();
                    let mut dst = vec![0xAAu8; n + 16];
                    if n > 0 {
                        // SAFETY: disjoint slices, dst[3..3+n] is in bounds.
                        unsafe { copy_bytes_fast(src.as_ptr(), dst.as_mut_ptr().add(3), n) };
                    }
                    assert_eq!(&dst[..3], &[0xAA; 3]);
                    assert_eq!(&dst[3..3 + n], &src[..], "copy n={n} path={path:?}");
                    assert_eq!(&dst[3 + n..], &vec![0xAA; 13][..]);
                }
                // Exercise every qword/byte relative alignment pair (covering AVX-512 VALIGNQ K=1..7).
                let src_big: Vec<u8> = (0..5000).map(|i| (i * 131 + 17) as u8).collect();
                let mut dst_big = vec![0x55u8; 5000];
                for &so in &[0usize, 1, 8, 16, 24, 32, 40, 48, 56, 63] {
                    for &doff in &[0usize, 1, 8, 16, 24, 32, 40, 48, 56, 63] {
                        for &n in &[128usize, 256, 384, 512, 768, 4096] {
                            dst_big[doff..doff + n].fill(0x55);
                            // SAFETY: disjoint slices, offsets + n < 5000.
                            unsafe {
                                copy_bytes_fast(
                                    src_big.as_ptr().add(so),
                                    dst_big.as_mut_ptr().add(doff),
                                    n,
                                );
                            }
                            assert_eq!(
                                &dst_big[doff..doff + n],
                                &src_big[so..so + n],
                                "aligned copy so={so} doff={doff} n={n} path={path:?}"
                            );
                        }
                    }
                }
                // Fill across 1B, 2B, 4B, 8B element types (rows 1, 4, 6, 8).
                for &(t, raw) in &[
                    (1u8, 0x5Au64),
                    (4u8, 0x1234u64),
                    (6u8, 0xDEAD_BEEFu64),
                    (8u8, 0x0123_4567_89AB_CDEFu64),
                ] {
                    let esz = ab::elem_size(t);
                    for &elems in &[1usize, 7, 16, 31, 32, 33, 64, 65, 128, 129, 256, 1024, 4096] {
                        let words = (elems * esz).div_ceil(8);
                        let mut backing = vec![0u64; words];
                        let buf_ptr = backing.as_mut_ptr().cast::<u8>();
                        let s = Span {
                            at: buf_ptr,
                            len: elems,
                            t,
                        };
                        // SAFETY: `backing` is 8-byte aligned and holds >= `elems * esz` bytes.
                        unsafe { fill_span_fast(s, raw) };
                        // SAFETY: `backing` holds at least `elems * esz` initialized bytes.
                        let buf = unsafe { core::slice::from_raw_parts(buf_ptr, elems * esz) };
                        let pat = raw.to_le_bytes();
                        for i in 0..elems {
                            assert_eq!(
                                &buf[i * esz..(i + 1) * esz],
                                &pat[..esz],
                                "fill t={t} elems={elems} at {i} path={path:?}"
                            );
                        }
                    }
                }
            });
        }
    }

    /// LSD radix sort for `u16`/`i16` and `u32`/`i32` across sizes (including stack/heap and
    /// `u16::MAX` count boundaries) and value distributions.
    #[test]
    fn radix_sort_matches_std_sort() {
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let sizes: &[usize] = if cfg!(miri) {
            &[0, 1, 2, 64, 128, 256]
        } else {
            &[
                0, 1, 2, 31, 32, 33, 63, 64, 65, 127, 128, 129, 256, 511, 512, 513, 1024, 2500,
                65535, 65536,
            ]
        };
        for &n in sizes {
            // u32 / i32 full-range random
            let base32: Vec<u32> = (0..n).map(|_| next() as u32).collect();
            let (mut a, mut b) = (base32.clone(), base32.clone());
            sort_u32::<false>(&mut a);
            b.sort_unstable();
            assert_eq!(a, b, "u32 random n={n}");

            let (mut a, mut b) = (base32.clone(), base32.clone());
            sort_u32::<true>(&mut a);
            b.sort_unstable_by_key(|&x| x as i32);
            assert_eq!(a, b, "i32 random n={n}");

            // u16 / i16 full-range random
            let base16: Vec<u16> = (0..n).map(|_| next() as u16).collect();
            let (mut a, mut b) = (base16.clone(), base16.clone());
            sort_u16::<false>(&mut a);
            b.sort_unstable();
            assert_eq!(a, b, "u16 random n={n}");

            let (mut a, mut b) = (base16.clone(), base16.clone());
            sort_u16::<true>(&mut a);
            b.sort_unstable_by_key(|&x| x as i16);
            assert_eq!(a, b, "i16 random n={n}");
        }
        // Edge distributions at n = 256 and n = 600: constant, sorted, reverse, 1-byte/2-byte/3-byte
        // ranges, and signed extremes (i32::MIN, -1, 0, 1, i32::MAX).
        for n in [256usize, 600] {
            let dists: Vec<Vec<u32>> = vec![
                vec![42; n],
                (0..n as u32).collect(),
                (0..n as u32).rev().collect(),
                (0..n).map(|i| (i * 7 % 200) as u32).collect(),
                // Narrow signed range straddling 0 (`-128..=127`) and near `i32::MIN` / `i32::MAX`.
                (0..n)
                    .map(|i| (((i * 73 + 19) & 255) as i32 - 128) as u32)
                    .collect(),
                (0..n)
                    .map(|i| i32::MIN.wrapping_add(((i * 73) % 200) as i32) as u32)
                    .collect(),
                (0..n)
                    .map(|i| i32::MAX.wrapping_sub(((i * 73) % 200) as i32) as u32)
                    .collect(),
                // 16-bit signed range straddling 0 (`-20000..=20000`).
                (0..n)
                    .map(|i| (((i * 131) % 40001) as i32 - 20000) as u32)
                    .collect(),
                (0..n).map(|i| ((i * 131) & 0xFFFF) as u32).collect(),
                (0..n).map(|i| ((i * 9973) & 0xFF_FFFF) as u32).collect(),
                (0..n)
                    .map(|i| match i % 6 {
                        0 => i32::MIN as u32,
                        1 => (-1i32) as u32,
                        2 => 0,
                        3 => 1,
                        4 => i32::MAX as u32,
                        _ => ((i as i32) - (n as i32 / 2)) as u32,
                    })
                    .collect(),
            ];
            for (di, d) in dists.iter().enumerate() {
                let (mut a, mut b) = (d.clone(), d.clone());
                sort_u32::<false>(&mut a);
                b.sort_unstable();
                assert_eq!(a, b, "u32 dist={di} n={n}");
                let (mut a, mut b) = (d.clone(), d.clone());
                sort_u32::<true>(&mut a);
                b.sort_unstable_by_key(|&x| x as i32);
                assert_eq!(a, b, "i32 dist={di} n={n}");
            }
        }
        // Above `MAX_RADIX_HEAP`, both 16-bit and 32-bit radix paths fall back to allocation-free
        // in-place sorting.
        if !cfg!(miri) {
            let big_n = MAX_RADIX_HEAP + 7;
            let mut a32: Vec<u32> = (0..big_n).map(|_| next() as u32).collect();
            let mut b32 = a32.clone();
            sort_u32::<true>(&mut a32);
            b32.sort_unstable_by_key(|&x| x as i32);
            assert_eq!(a32, b32, "i32 above MAX_RADIX_HEAP");

            let mut a16: Vec<u16> = (0..big_n).map(|_| next() as u16).collect();
            let mut b16 = a16.clone();
            sort_u16::<false>(&mut a16);
            b16.sort_unstable();
            assert_eq!(a16, b16, "u16 above MAX_RADIX_HEAP");
        }
    }
}
