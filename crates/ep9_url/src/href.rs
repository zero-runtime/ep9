// ep9 code, not ported from ada-url (lever UP-29: ada keeps the href in a std::string).

//! The href buffer of a [`Url`](crate::url::Url) (lever UP-29, DL URL-SPEED-HREF): up to
//! [`INLINE`] bytes in the `Url` itself, else on the heap.
//!
//! ```text
//!  Href::Inline { len, bytes }   an href of 0-126 bytes: no heap block
//!  Href::Heap(Vec<u8>)           after a write past 126 bytes (one move of the bytes, room
//!                                for max(need, 252)), a with_room past 126, or a with_bound
//!                                or a size hint past 252
//! ```
//!
//! ada keeps the href in a `std::string`, whose inline buffer holds 15 bytes (libstdc++). Here
//! an href of up to 126 bytes needs no heap block: the parse of most URLs makes none. The
//! bytes and the offsets do not depend on where the bytes live; equality compares the bytes
//! (not the unused bytes of the array, and not where they live). The array is zeroed when an
//! `Href` is made (no `unsafe`). [`Href::from_slice`] makes its array from 16-byte words of the
//! input, the bytes past the length zero (lever UP-32, DL URL-SPEED-SLOT).
//!
//! The methods are the `Vec<u8>` methods the crate uses on the href, with the same results on
//! the bytes. [`Sink`] lets the percent-encoding writers append to an `Href` or to a
//! `Vec<u8>` (the temporaries of the setters and of the path helpers).

use core::ops::{Deref, DerefMut};

/// The most bytes an inline href holds. With the length byte and the tag the enum is 128 bytes.
pub(crate) const INLINE: usize = 126;

/// The least room of the heap block a spill makes: twice the inline size, so an href that
/// spills by a few bytes does not grow again at once.
pub(crate) const SPILL_MIN: usize = 2 * INLINE;

/// The largest size [`Href::with_room`] makes with `Vec::with_capacity`: far below
/// `isize::MAX` on every target (wasm32 too), so that call cannot panic on its size.
const WITH_CAPACITY_MAX: usize = 4096;

/// The bytes of an href: inline up to [`INLINE`] bytes, else a `Vec<u8>`.
#[derive(Clone)]
pub(crate) enum Href {
    /// The first `len` bytes of `bytes` (`len <= INLINE`).
    Inline {
        /// The number of bytes in use.
        len: u8,
        /// The bytes; those past `len` are not part of the href.
        bytes: [u8; INLINE],
    },
    /// The bytes on the heap.
    Heap(Vec<u8>),
}

/// A byte sink of the percent-encoding writers: an [`Href`] or a `Vec<u8>`.
pub(crate) trait Sink {
    /// Appends one byte.
    fn push(&mut self, byte: u8);
    /// Appends the bytes of `bytes`.
    fn extend_from_slice(&mut self, bytes: &[u8]);
    /// Room for `more` bytes past the length: a hint that changes no byte.
    fn reserve(&mut self, more: usize);
}

impl Sink for Vec<u8> {
    #[inline]
    fn push(&mut self, byte: u8) {
        Vec::push(self, byte);
    }

    #[inline]
    fn extend_from_slice(&mut self, bytes: &[u8]) {
        Vec::extend_from_slice(self, bytes);
    }

    #[inline]
    fn reserve(&mut self, more: usize) {
        Vec::reserve(self, more);
    }
}

impl Sink for Href {
    #[inline]
    fn push(&mut self, byte: u8) {
        Href::push(self, byte);
    }

    #[inline]
    fn extend_from_slice(&mut self, bytes: &[u8]) {
        Href::extend_from_slice(self, bytes);
    }

    #[inline]
    fn reserve(&mut self, more: usize) {
        self.reserve_hint(self.len().saturating_add(more));
    }
}

impl Default for Href {
    fn default() -> Href {
        Href::new()
    }
}

impl Href {
    /// An empty inline href.
    #[inline]
    pub(crate) const fn new() -> Href {
        Href::Inline {
            len: 0,
            bytes: [0; INLINE],
        }
    }

    /// An href holding a copy of `bytes`: inline when they fit, else one heap block of their
    /// size (`Vec::to_vec`). The inline form is made from 16-byte words of `bytes` stored at
    /// fixed places (lever UP-32, DL URL-SPEED-SLOT): no zeroed array is filled by a copy of
    /// the length and then copied out (the loads of that copy wait for stores of other widths),
    /// so the bytes go straight to where the caller puts the `Href`. The array past the length
    /// is zero, as [`Href::new`] makes it. Out of line, so a caller that puts the `Href` in its
    /// result gives the place to it (the parse of an input hit, lever UP-31): inline at that
    /// place, LLVM built the array in a temporary and moved it through 2 more.
    #[inline(never)]
    pub(crate) fn from_slice(bytes: &[u8]) -> Href {
        let n = bytes.len();
        if n > INLINE {
            return Href::Heap(bytes.to_vec());
        }
        let words: [u128; 8] = if n >= 16 {
            core::array::from_fn(|k| word_at(bytes, 16 * k))
        } else {
            core::array::from_fn(|k| if k == 0 { short_word(bytes) } else { 0 })
        };
        let mut array = [0u8; INLINE];
        for (k, word) in words.iter().enumerate() {
            let at = 16 * k;
            let take = (INLINE - at).min(16);
            if let (Some(dst), Some(src)) =
                (array.get_mut(at..at + take), word.to_le_bytes().get(..take))
            {
                dst.copy_from_slice(src);
            }
        }
        Href::Inline {
            len: n as u8,
            bytes: array,
        }
    }

    /// An empty href with room for `size` bytes: inline up to [`INLINE`] bytes; else a heap
    /// block of exactly `size` (`Vec::with_capacity` up to [`WITH_CAPACITY_MAX`], else
    /// `try_reserve_exact`: `None` when the target cannot give it, as a `Vec` holds at most
    /// `isize::MAX` bytes, 2 GiB on wasm32).
    pub(crate) fn with_room(size: usize) -> Option<Href> {
        if size <= INLINE {
            return Some(Href::new());
        }
        if size <= WITH_CAPACITY_MAX {
            return Some(Href::Heap(Vec::with_capacity(size)));
        }
        let mut v = Vec::new();
        v.try_reserve_exact(size).ok()?;
        Some(Href::Heap(v))
    }

    /// An empty href for a result of at most `bound` bytes whose size is not known yet (the
    /// fast not-simple hits, `fast::not_simple_href`). Up to [`SPILL_MIN`] (252) it is
    /// inline: a result of up to 126 bytes makes no heap block, and a longer one spills once
    /// into max(need, 252) bytes, which hold the bound, so it never grows. Past 252,
    /// [`Href::with_room`] of the bound: one block of exactly `bound`, or `None` when the
    /// target cannot give it.
    #[inline]
    pub(crate) fn with_bound(bound: usize) -> Option<Href> {
        if bound <= SPILL_MIN {
            return Some(Href::new());
        }
        Href::with_room(bound)
    }

    /// The bytes.
    #[inline]
    pub(crate) fn as_slice(&self) -> &[u8] {
        match self {
            Href::Inline { len, bytes } => bytes.get(..usize::from(*len)).unwrap_or_default(),
            Href::Heap(v) => v,
        }
    }

    /// The bytes, to change in place.
    #[inline]
    pub(crate) fn as_mut_slice(&mut self) -> &mut [u8] {
        match self {
            Href::Inline { len, bytes } => bytes.get_mut(..usize::from(*len)).unwrap_or_default(),
            Href::Heap(v) => v,
        }
    }

    /// The number of bytes.
    #[inline]
    pub(crate) fn len(&self) -> usize {
        match self {
            Href::Inline { len, .. } => usize::from(*len),
            Href::Heap(v) => v.len(),
        }
    }

    /// Whether the href is empty.
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes the href holds with no new block: [`INLINE`] inline, the `Vec` capacity on
    /// the heap (the capacity tests).
    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        match self {
            Href::Inline { .. } => INLINE,
            Href::Heap(v) => v.capacity(),
        }
    }

    /// Whether the bytes are on the heap.
    #[cfg(test)]
    pub(crate) fn is_heap(&self) -> bool {
        matches!(self, Href::Heap(_))
    }

    /// The heap form for a write that makes the href `need` bytes long: the bytes move once
    /// into a block of `max(need, 252)` bytes. On the heap already: the `Vec`.
    #[cold]
    #[inline(never)]
    fn spill(&mut self, need: usize) -> &mut Vec<u8> {
        if let Href::Inline { len, bytes } = self {
            let mut v = Vec::with_capacity(need.max(SPILL_MIN));
            v.extend_from_slice(bytes.get(..usize::from(*len)).unwrap_or_default());
            *self = Href::Heap(v);
        }
        match self {
            Href::Heap(v) => v,
            // Not reached: the inline form became the heap form above. An empty Vec keeps the
            // type checker content with no panic.
            Href::Inline { .. } => {
                *self = Href::Heap(Vec::new());
                self.spill(need)
            }
        }
    }

    /// Appends `byte`: `Vec::push`.
    #[inline]
    pub(crate) fn push(&mut self, byte: u8) {
        if let Href::Inline { len, bytes } = self
            && let Some(slot) = bytes.get_mut(usize::from(*len))
        {
            *slot = byte;
            *len += 1;
            return;
        }
        let need = self.len().saturating_add(1);
        self.spill(need).push(byte);
    }

    /// Appends `more`: `Vec::extend_from_slice`.
    #[inline]
    pub(crate) fn extend_from_slice(&mut self, more: &[u8]) {
        if let Href::Inline { len, bytes } = self {
            let at = usize::from(*len);
            let end = at + more.len();
            if let Some(dst) = bytes.get_mut(at..end) {
                dst.copy_from_slice(more);
                *len = end as u8;
                return;
            }
        }
        let need = self.len().saturating_add(more.len());
        self.spill(need).extend_from_slice(more);
    }

    /// Keeps the first `n` bytes (no change when there are `n` or fewer): `Vec::truncate`.
    #[inline]
    pub(crate) fn truncate(&mut self, n: usize) {
        match self {
            Href::Inline { len, .. } => {
                if n < usize::from(*len) {
                    *len = n as u8;
                }
            }
            Href::Heap(v) => v.truncate(n),
        }
    }

    /// Makes the href `n` bytes long, new bytes `value`: `Vec::resize`.
    pub(crate) fn resize(&mut self, n: usize, value: u8) {
        if let Href::Inline { len, bytes } = self
            && n <= INLINE
        {
            if let Some(fill) = bytes.get_mut(usize::from(*len)..n) {
                fill.fill(value);
            }
            *len = n as u8;
            return;
        }
        self.spill(n).resize(n, value);
    }

    /// Removes the bytes `start..end` (`start <= end <= len`; else no change): `Vec::drain`
    /// of the range, dropped.
    pub(crate) fn erase(&mut self, start: usize, end: usize) {
        let len = self.len();
        if start > end || end > len {
            return;
        }
        match self {
            Href::Inline { len: l, bytes } => {
                bytes.copy_within(end..len, start);
                *l = (len - (end - start)) as u8;
            }
            Href::Heap(v) => {
                v.drain(start..end);
            }
        }
    }

    /// Room for an href of `capacity` bytes, a hint that changes no byte (the parser's size,
    /// `url.rs` `reserve_hint`). Inline, a hint up to 252 changes nothing (a later spill makes
    /// 252), and a larger one moves the bytes now into a block of that size when the target can
    /// give it. On the heap, `try_reserve` as a `Vec` (a size the target cannot give is
    /// skipped).
    pub(crate) fn reserve_hint(&mut self, capacity: usize) {
        let Some(more) = capacity.checked_sub(self.len()) else {
            return;
        };
        match self {
            Href::Inline { len, bytes } => {
                if capacity <= SPILL_MIN {
                    return;
                }
                let mut v = Vec::new();
                if v.try_reserve_exact(capacity).is_ok() {
                    v.extend_from_slice(bytes.get(..usize::from(*len)).unwrap_or_default());
                    *self = Href::Heap(v);
                }
            }
            Href::Heap(v) => {
                let _ = v.try_reserve(more);
            }
        }
    }
}

/// The 16 bytes of `bytes` from `at` as a little-endian `u128`, 0 past the end (`bytes` holds 16
/// bytes or more): the load is of the 16 bytes at `min(at, len - 16)`, shifted down past the
/// bytes before `at`; a word at or past the end is 0 (`checked_shr` by 128 bits or more).
#[inline(always)]
fn word_at(bytes: &[u8], at: usize) -> u128 {
    let from = at.min(bytes.len().saturating_sub(16));
    let word = bytes
        .get(from..from + 16)
        .and_then(|w| <[u8; 16]>::try_from(w).ok())
        .map_or(0, u128::from_le_bytes);
    word.checked_shr(8 * (at - from) as u32).unwrap_or(0)
}

/// The bytes of `bytes` (fewer than 16) as a little-endian `u128`, 0 above them.
#[inline(always)]
fn short_word(bytes: &[u8]) -> u128 {
    bytes
        .iter()
        .take(16)
        .enumerate()
        .fold(0, |w, (i, &b)| w | u128::from(b) << (8 * i))
}

impl Deref for Href {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl DerefMut for Href {
    #[inline]
    fn deref_mut(&mut self) -> &mut [u8] {
        self.as_mut_slice()
    }
}

/// The bytes, as a `Vec<u8>` shows them.
impl core::fmt::Debug for Href {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.as_slice().fmt(f)
    }
}

/// The bytes only: an inline href and a heap href with the same bytes are equal, and the
/// array bytes past `len` do not count (a derived `PartialEq` would compare them).
impl PartialEq for Href {
    fn eq(&self, other: &Href) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for Href {}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "test code: a failed check panics"
)]
mod tests {
    use super::*;

    /// A deterministic generator (xorshift64).
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    #[test]
    fn the_enum_is_128_bytes() {
        assert_eq!(core::mem::size_of::<Href>(), 128);
    }

    /// The `from_slice` of fcac3a08 (before lever UP-32): a zeroed array, the bytes copied in.
    fn zeroed_copy(bytes: &[u8]) -> Href {
        let mut href = Href::new();
        if let Href::Inline { len, bytes: array } = &mut href
            && let Some(dst) = array.get_mut(..bytes.len())
        {
            dst.copy_from_slice(bytes);
            *len = bytes.len() as u8;
            return href;
        }
        Href::Heap(bytes.to_vec())
    }

    /// Lever UP-32: [`Href::from_slice`] (16-byte words) gives what the zeroed copy gave: the
    /// same form, the same length, the whole 126-byte array (zero past the length), or a heap
    /// block with the same bytes and a capacity of the length. Every length 0 to 130 from the
    /// starts 0 to 3 of a 300-byte source of 3 byte patterns (0xFF, `k + 1`, seeded); then
    /// 2,000 seeded slices of 0 to 300 bytes. Under Miri: starts 0 and 3, the seeded pattern,
    /// 100 seeded slices.
    #[test]
    fn from_slice_equals_the_zeroed_copy() {
        let mut rng = Rng(0x5EED_0038_0032_0001);
        let seeded: Vec<u8> = (0..600).map(|_| rng.below(256) as u8).collect();
        let ff = [0xFFu8; 300];
        let counting: Vec<u8> = (0..300).map(|k| (k as u8).wrapping_add(1)).collect();
        let patterns: Vec<&[u8]> = if cfg!(miri) {
            vec![&seeded[..300]]
        } else {
            vec![&ff[..], &counting[..], &seeded[..300]]
        };
        let starts: &[usize] = if cfg!(miri) { &[0, 3] } else { &[0, 1, 2, 3] };
        let check = |slice: &[u8], case: &str| {
            let (new, old) = (Href::from_slice(slice), zeroed_copy(slice));
            match (&new, &old) {
                (Href::Inline { len: a, bytes: x }, Href::Inline { len: b, bytes: y }) => {
                    assert_eq!(a, b, "{case}");
                    assert_eq!(x, y, "{case}");
                    assert!(
                        x.get(slice.len()..).unwrap().iter().all(|&b| b == 0),
                        "{case}"
                    );
                }
                (Href::Heap(x), Href::Heap(y)) => {
                    assert_eq!(x, y, "{case}");
                    assert_eq!(x.capacity(), slice.len(), "{case}");
                }
                _ => panic!("{case}: not the same form"),
            }
            assert_eq!(new.as_slice(), slice, "{case}");
        };
        let mut cases = 0;
        for (p, source) in patterns.iter().enumerate() {
            for &start in starts {
                for n in 0..=130 {
                    check(
                        &source[start..start + n],
                        &format!("pattern {p} start {start} n {n}"),
                    );
                    cases += 1;
                }
            }
        }
        for i in 0..if cfg!(miri) { 100 } else { 2_000 } {
            let start = rng.below(301);
            let n = rng.below(301);
            check(&seeded[start..start + n], &format!("seeded slice {i}"));
            cases += 1;
        }
        assert_eq!(cases, if cfg!(miri) { 362 } else { 3_572 });
    }

    /// Each method equals the `Vec<u8>` method on a model: 20,000 seeded sequences (200 under
    /// Miri) of 1-12 steps of push, extend, truncate, resize, erase, reserve_hint and the
    /// [`Sink`] forms, with sizes that cross 126 and 252; after each step the bytes and the
    /// length are the model's, and the capacity holds them. Inline and heap hrefs with the same
    /// bytes are equal.
    #[test]
    fn every_step_equals_a_vec() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let sequences = if cfg!(miri) { 200 } else { 20_000 };
        for seq in 0..sequences {
            let start = rng.below(300);
            let init: Vec<u8> = (0..start).map(|k| k as u8).collect();
            let mut href = match rng.below(3) {
                0 => Href::from_slice(&init),
                1 => {
                    let mut h = Href::with_room(rng.below(400)).unwrap();
                    h.extend_from_slice(&init);
                    h
                }
                _ => {
                    let mut h = Href::new();
                    for &b in &init {
                        h.push(b);
                    }
                    h
                }
            };
            let mut model = init;
            for step in 0..1 + rng.below(12) {
                let op = rng.below(8);
                let n = rng.below(140);
                let byte = rng.below(256) as u8;
                match op {
                    0 => {
                        href.push(byte);
                        model.push(byte);
                    }
                    1 => {
                        let more = vec![byte; n];
                        href.extend_from_slice(&more);
                        model.extend_from_slice(&more);
                    }
                    2 => {
                        let to = rng.below(model.len() + 3);
                        href.truncate(to);
                        model.truncate(to);
                    }
                    3 => {
                        let to = rng.below(model.len() + 140);
                        href.resize(to, byte);
                        model.resize(to, byte);
                    }
                    4 => {
                        let a = rng.below(model.len() + 1);
                        let b = a + rng.below(model.len() - a + 1);
                        href.erase(a, b);
                        model.drain(a..b);
                    }
                    5 => href.reserve_hint(rng.below(600)),
                    6 => {
                        let more = vec![byte; n];
                        Sink::extend_from_slice(&mut href, &more);
                        Sink::push(&mut href, byte);
                        Sink::reserve(&mut href, n);
                        model.extend_from_slice(&more);
                        model.push(byte);
                    }
                    _ => {
                        let k = n % (model.len() + 1);
                        if let Some(b) = href.get_mut(k) {
                            *b = byte;
                        }
                        if let Some(b) = model.get_mut(k) {
                            *b = byte;
                        }
                    }
                }
                assert_eq!(
                    href.as_slice(),
                    model.as_slice(),
                    "seq {seq} step {step} op {op}"
                );
                assert_eq!(href.len(), model.len());
                assert_eq!(href.is_empty(), model.is_empty());
                assert!(href.capacity() >= href.len());
                if model.len() > INLINE {
                    assert!(href.is_heap(), "seq {seq} step {step}");
                }
                let other = Href::Heap(model.clone());
                assert!(href == other && other == href);
                assert!(href.clone() == href);
            }
        }
    }

    /// The spill and size rules: a write past 126 bytes moves the bytes once into a block of
    /// `max(need, 252)`; `with_room` is inline up to 126 bytes, else exact; `with_bound` is
    /// inline up to 252 bytes, else `with_room`; a hint up to 252 keeps an inline href inline,
    /// a larger one moves it now with that size; a huge hint or room changes nothing or gives
    /// `None`.
    #[test]
    fn spill_and_size_rules() {
        let mut h = Href::from_slice(&[b'a'; INLINE]);
        assert!(!h.is_heap());
        h.push(b'b');
        assert!(h.is_heap());
        assert_eq!(h.capacity(), SPILL_MIN);
        let mut h = Href::from_slice(b"ab");
        h.extend_from_slice(&[b'c'; 300]);
        assert_eq!(h.capacity(), 302);
        let mut h = Href::new();
        h.resize(INLINE + 1, 7);
        assert!(h.is_heap() && h.capacity() == SPILL_MIN && h.len() == INLINE + 1);

        assert!(!Href::with_room(INLINE).unwrap().is_heap());
        assert_eq!(Href::with_room(INLINE + 1).unwrap().capacity(), INLINE + 1);
        assert_eq!(Href::with_room(5000).unwrap().capacity(), 5000);
        assert!(Href::with_room(usize::MAX).is_none());

        // with_bound: inline up to a bound of 252 (a result past 126 bytes spills once into
        // 252, which holds the bound: no grow), else with_room of the bound.
        for bound in [0, 1, INLINE, INLINE + 1, SPILL_MIN] {
            let mut h = Href::with_bound(bound).unwrap();
            assert!(!h.is_heap(), "{bound}");
            for _ in 0..bound {
                h.push(b'a');
            }
            assert_eq!(h.is_heap(), bound > INLINE, "{bound}");
            let room = if bound > INLINE { SPILL_MIN } else { INLINE };
            assert_eq!(h.capacity(), room, "{bound}");
        }
        assert_eq!(
            Href::with_bound(SPILL_MIN + 1).unwrap().capacity(),
            SPILL_MIN + 1
        );
        assert_eq!(Href::with_bound(5000).unwrap().capacity(), 5000);
        assert!(Href::with_bound(usize::MAX).is_none());

        let mut h = Href::from_slice(b"http://h/");
        h.reserve_hint(SPILL_MIN);
        assert!(!h.is_heap());
        h.reserve_hint(SPILL_MIN + 1);
        assert!(h.is_heap() && h.capacity() == SPILL_MIN + 1 && h.as_slice() == b"http://h/");
        let mut h = Href::from_slice(b"x");
        h.reserve_hint(usize::MAX);
        assert!(!h.is_heap() && h.as_slice() == b"x");
        let mut h = Href::Heap(b"x".to_vec());
        h.reserve_hint(usize::MAX);
        assert_eq!(h.as_slice(), b"x");

        // Equality: the bytes only.
        let mut a = Href::from_slice(b"abcdef");
        a.truncate(3);
        assert!(a == Href::from_slice(b"abc"));
        assert!(a == Href::Heap(b"abc".to_vec()));
        assert!(a != Href::from_slice(b"abd"));
        assert!(Href::default() == Href::Heap(Vec::new()));
    }
}
