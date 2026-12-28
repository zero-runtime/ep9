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

use ep9_value::JsResult;

use super::ready::{self, At, Builtin};
use super::{Cx, JsArray, JsObject, Local};
use crate::array_buffer as ab;
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::frame::UNDEFINED;
use crate::runtime::Runtime;
use crate::typed_array as ta;
use crate::{accessor, atoms::Atom, bigint, call, conv, kinds, object, shape, symbol};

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
        // SAFETY: the one reference to these bytes, up to the end of the arm; the size of the type is
        // that of the element.
        unsafe {
            match ab::elem_size(s.t) {
                1 => bytes_of::<u8>(s).fill(raw as u8),
                2 => bytes_of::<u16>(s).fill(raw as u16),
                4 => bytes_of::<u32>(s).fill(raw as u32),
                _ => bytes_of::<u64>(s).fill(raw),
            }
        }
        s.len as u64
    }

    /// Copies the elements `from..from + n` of `source` to `target` from its index `to` on, as if through a
    /// temporary copy: the bytes of two views of one element type. False: nothing is done, and the caller
    /// takes its steps. Not a GC point.
    pub fn typed_move(
        &self,
        target: impl Into<Local<'s>>,
        to: u64,
        source: impl Into<Local<'s>>,
        from: u64,
        n: u64,
    ) -> bool {
        let part = |o: u64, at: u64| {
            let end = at.checked_add(n)?;
            span(self.rt(), o).and_then(|s| s.part(at, end))
        };
        let (target, source) = (target.into().bits(), source.into().bits());
        let (Some(d), Some(s)) = (part(target, to), part(source, from)) else {
            return false;
        };
        if d.t != s.t {
            return false;
        }
        // SAFETY: both ranges are inside live stores that no other thread sees (`span`, `part`); `copy` takes
        // ranges that overlap, and no reference to the bytes exists.
        unsafe { crate::block::copy(s.at, d.at, n as usize * ab::elem_size(s.t)) };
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
        let source = source.into();
        let o = source.bits();
        if !kinds::is_view(o) {
            return false;
        }
        let bytes = n.saturating_mul(ab::elem_size(ta::element_type(o)) as u64);
        let units = 1 + bytes / MOVE_UNIT;
        let done = self.has_units(units) && self.typed_move(target, to, source, from, n);
        if done {
            self.cx.budget -= units as i64;
        }
        done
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
    pub fn typed_reverse(&mut self, o: impl Into<Local<'s>>, len: u64) -> bool {
        let Some(s) = span(self.rt(), o.into().bits()).filter(|s| s.len as u64 == len) else {
            return false;
        };
        // SAFETY: as `typed_fill`.
        unsafe {
            match ab::elem_size(s.t) {
                1 => bytes_of::<u8>(s).reverse(),
                2 => bytes_of::<u16>(s).reverse(),
                4 => bytes_of::<u32>(s).reverse(),
                _ => bytes_of::<u64>(s).reverse(),
            }
        }
        true
    }

    /// Sorts the elements of `o` as %TypedArray%.prototype.sort with no comparator does (§23.2.4.7: by
    /// value, -0 before +0, NaN last) if its length is `len`: false if nothing was done. Not a GC point.
    pub fn typed_sort(&mut self, o: impl Into<Local<'s>>, len: u64) -> bool {
        let Some(s) = span(self.rt(), o.into().bits()).filter(|s| s.len as u64 == len) else {
            return false;
        };
        // SAFETY: as `typed_fill`, for each arm.
        unsafe {
            match s.t {
                0 => sort_bytes(bytes_of::<u8>(s), 0x80),
                1 | 2 => sort_bytes(bytes_of::<u8>(s), 0),
                3 => s.all::<i16>().sort_unstable(),
                4 => s.all::<u16>().sort_unstable(),
                5 => s.all::<i32>().sort_unstable(),
                6 => s.all::<u32>().sort_unstable(),
                7 => bytes_of::<i64>(s).sort_unstable(),
                8 => bytes_of::<u64>(s).sort_unstable(),
                9 => {
                    let nan = Half::store(f64::NAN).0;
                    sort_keys(
                        bytes_of::<u16>(s),
                        |x| {
                            let x = if x & 0x7FFF > 0x7C00 { nan } else { x };
                            x ^ if x >> 15 == 1 { 0xFFFF } else { 0x8000 }
                        },
                        |k| k ^ if k >> 15 == 1 { 0x8000 } else { 0xFFFF },
                    );
                }
                10 => sort_keys(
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
            unsafe { crate::block::copy(s.at, d.at, s.len * ab::elem_size(s.t)) };
            return s.len as u64;
        }
        if ab::is_bigint_elem(s.t) || ab::is_bigint_elem(d.t) {
            if !(ab::is_bigint_elem(s.t) && ab::is_bigint_elem(d.t)) {
                return 0;
            }
            // SAFETY: as above; both have 8 bytes, and the conversion keeps them.
            unsafe { crate::block::copy(s.at, d.at, s.len * 8) };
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
        // (a block is filled with 0 first, which a few elements would pay for)
        let done = if d.len <= FEW {
            store_numbers::<FEW>(rt, d, a, from)
        } else {
            store_numbers::<BLOCK>(rt, d, a, from)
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
        let (ctor, proto) = (
            builtins::intrinsic(rt, ctor),
            builtins::intrinsic(rt, proto),
        );
        let base = builtins::intrinsic(rt, IntrinsicId::TypedArray);
        let s = shape::shape_of(o);
        if shape::is_dictionary(s) || shape::count(s) != 0 || shape::proto(s) != proto {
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
        matches!(
            ready.own(rt, At::TypedSpecies, base, key),
            Some((pair, true))
                if ready.builtin(rt, Builtin::TypedSpecies, species) == Some(accessor::getter(pair))
        )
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
        let made = ta::new_of_length(rt, buf_proto, view_proto, t, count).ok()?;
        if bytes > 0 {
            let (src, dst) = (ta::data_of(o), ta::data_of(made));
            debug_assert!(!src.is_null() && !dst.is_null());
            // SAFETY: both ranges are inside live, non-shared ArrayBuffers (`ta::length` and `new_of_length`).
            unsafe {
                crate::block::copy(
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
        let made = ta::new_of_length(rt, buf_proto, view_proto, t, len).ok()?;
        if bytes > 0 {
            let (src, dst) = (ta::data_of(o), ta::data_of(made));
            debug_assert!(!src.is_null() && !dst.is_null());
            // SAFETY: both ranges are inside live, non-shared ArrayBuffers (`ta::length` and `new_of_length`).
            unsafe { crate::block::copy(src, dst, bytes as usize) };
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
        s[at..at + n].fill(b as u8 ^ flip);
        at += n;
    }
}

/// Sorts floats by an integer key in place of each one.
#[inline(always)]
fn sort_keys<T: Copy + Ord>(s: &mut [T], key: impl Fn(T) -> T, back: impl Fn(T) -> T) {
    for x in &mut *s {
        *x = key(*x);
    }
    s.sort_unstable();
    for x in s {
        *x = back(*x);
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
}
