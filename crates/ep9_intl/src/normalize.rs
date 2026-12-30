//! Unicode normalization for `String.prototype.normalize` (ECMA-262 §22.1.3.15; block 6 member
//! 6.48 in `ep9_builtins` string.rs). The ICU4X call lives here, not in `ep9_builtins`: only
//! `ep9_intl` depends on `icu_normalizer` (dep-guards checks 24 and 25; INTL-W4-NORMALIZE).
//!
//! The four forms come from the ICU4X 2.4 normalizers with compiled data (Unicode 18).
//!
//! ```text
//! scan_units(s)
//!   Ascii                       ──> Cow::Borrowed(s) (normal in all 4 forms)
//!   Latin1 + NFC                ──> Cow::Borrowed(s)
//!   Latin1 + NFD / NFKC / NFKD  ──> 256-entry ICU4X table (no reordering/composition crosses a byte)
//!   NoSurrogate                 ──> split_normalized_utf16: (head, tail)
//!                                     tail empty ──> Cow::Borrowed(s)
//!                                     else       ──> head + normalize_utf16_to (or bounded iter near max)
//!   HasSurrogate                ──> split at each lone surrogate; each well-formed run normalizes as above
//! ```
//!
//! The result buffer never grows past `max` code units (W4 Codex r1 F2): one more unit gives
//! `Err(TooLong)` before the buffer grows. One char can be 18 code units (U+FDFA in NFKC), so
//! a full ICU4X result buffer first (`normalize_utf16`) and then a copy gave two buffers of
//! 1 GB or more outside the managed heap for a 60 MB input, and only then the RangeError.
//!
//! ICU4X maps a lone surrogate to U+FFFD before it normalizes; ECMA-262 normalizes the code
//! points of S (StringToCodePoints, §6.1.4), so a lone surrogate is a code point of its own and
//! stays in the result (V8 and SpiderMonkey keep it too). The split is exact: a surrogate code
//! point (General_Category Cs) has canonical combining class 0, no decomposition and no
//! composition, so the canonical reorder stops at it and it blocks each composition across
//! it (UAX #15 §1.3, D115). The normalization of S is then the normalization of each run with
//! the lone surrogates between them.

use std::borrow::Cow;
use std::cell::RefCell;
use std::sync::OnceLock;

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

/// The normalizers of the four forms (compiled data; `const`, so no data load at run time).
const NFC: ComposingNormalizerBorrowed<'static> = ComposingNormalizerBorrowed::new_nfc();
const NFKC: ComposingNormalizerBorrowed<'static> = ComposingNormalizerBorrowed::new_nfkc();
const NFD: DecomposingNormalizerBorrowed<'static> = DecomposingNormalizerBorrowed::new_nfd();
const NFKD: DecomposingNormalizerBorrowed<'static> = DecomposingNormalizerBorrowed::new_nfkd();

/// A normalization form of String.prototype.normalize step 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// "NFC": canonical decomposition, then canonical composition.
    Nfc,
    /// "NFD": canonical decomposition.
    Nfd,
    /// "NFKC": compatibility decomposition, then canonical composition.
    Nfkc,
    /// "NFKD": compatibility decomposition.
    Nfkd,
}

impl Form {
    /// The form named by the code units `f` (step 5: one of "NFC", "NFD", "NFKC" or "NFKD",
    /// with the same case), or `None` for another string (the caller throws a RangeError).
    pub fn from_units(f: &[u16]) -> Option<Self> {
        const N: u16 = b'N' as u16;
        const F: u16 = b'F' as u16;
        const C: u16 = b'C' as u16;
        const D: u16 = b'D' as u16;
        const K: u16 = b'K' as u16;
        match f {
            [N, F, C] => Some(Form::Nfc),
            [N, F, D] => Some(Form::Nfd),
            [N, F, K, C] => Some(Form::Nfkc),
            [N, F, K, D] => Some(Form::Nfkd),
            _ => None,
        }
    }

    /// Maximum UTF-16 output code units per UTF-16 input code unit (verified across all
    /// `0..=0x10FFFF` in `tests::max_expansion_holds_for_all_scalars`). Using the decomposing
    /// bound for the composing form too (`Nfc = Nfd = 4`, `Nfkc = Nfkd = 18`) guarantees the
    /// bound for arbitrary multi-character strings because composition never increases UTF-16
    /// length past decomposition.
    const fn max_expansion(self) -> usize {
        match self {
            Form::Nfc | Form::Nfd => 4,
            Form::Nfkc | Form::Nfkd => 18,
        }
    }

    /// Initial output capacity estimate for a `tail` of length `tail_len`.
    const fn estimate_len(self, tail_len: usize) -> usize {
        match self {
            Form::Nfc | Form::Nfkc => tail_len,
            Form::Nfd | Form::Nfkd => tail_len.saturating_add(tail_len / 2),
        }
    }

    /// The ICU4X split of one well-formed run (no lone surrogate in it): the longest head
    /// that is normal already, and the tail. The result of the run is the head and then the
    /// normalization of the tail.
    fn split(self, run: &[u16]) -> (&[u16], &[u16]) {
        match self {
            Form::Nfc => NFC.split_normalized_utf16(run),
            Form::Nfd => NFD.split_normalized_utf16(run),
            Form::Nfkc => NFKC.split_normalized_utf16(run),
            Form::Nfkd => NFKD.split_normalized_utf16(run),
        }
    }

    /// Appends the normalization of `tail` (well-formed UTF-16, the tail of [`Form::split`])
    /// to `out`; `Err(TooLong)` at the first char past the limit.
    fn write(self, tail: &[u16], out: &mut Bounded) -> Result<(), TooLong> {
        // Fast path: when even the worst-case expansion stays within half of `out.max` (with
        // `out.max >= 8`), write straight into `out.v` via ICU4X's bulk UTF-16 sink. Keeping
        // `len + worst <= out.max / 2` guarantees both `out.v.len()` and `Vec`'s geometric
        // growth capacity stay `<= out.max` (never triggering over-allocation near `max`).
        if out.max >= 8
            && let Some(worst) = tail.len().checked_mul(self.max_expansion())
            && let Some(end_worst) = out.v.len().checked_add(worst)
            && end_worst <= out.max / 2
        {
            let est = self.estimate_len(tail.len());
            if out.v.capacity() - out.v.len() < est {
                out.v.reserve(est);
            }
            let _ = match self {
                Form::Nfc => NFC.normalize_utf16_to(tail, &mut out.v),
                Form::Nfd => NFD.normalize_utf16_to(tail, &mut out.v),
                Form::Nfkc => NFKC.normalize_utf16_to(tail, &mut out.v),
                Form::Nfkd => NFKD.normalize_utf16_to(tail, &mut out.v),
            };
            debug_assert!(out.v.len() <= out.max);
            debug_assert!(out.v.capacity() <= out.max);
            return Ok(());
        }
        // Bounded fallback (near `max`, e.g. `tests/normalize_alloc.rs`): one char at a time so
        // the buffer never grows past `out.max`.
        // The run has no lone surrogate, so no decode error (U+FFFD is never used).
        let chars = char::decode_utf16(tail.iter().copied()).map(|c| c.unwrap_or('\u{FFFD}'));
        match self {
            Form::Nfc => NFC.normalize_iter(chars).try_for_each(|c| out.push_char(c)),
            Form::Nfd => NFD.normalize_iter(chars).try_for_each(|c| out.push_char(c)),
            Form::Nfkc => NFKC
                .normalize_iter(chars)
                .try_for_each(|c| out.push_char(c)),
            Form::Nfkd => NFKD
                .normalize_iter(chars)
                .try_for_each(|c| out.push_char(c)),
        }
    }
}

/// The normalized string would be longer than the `max` of [`normalize`] (the caller throws
/// the RangeError of a too long string).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLong;

/// A result buffer that never holds, or reserves, more than `max` code units.
struct Bounded {
    v: Vec<u16>,
    max: usize,
}

impl Bounded {
    fn push_slice(&mut self, more: &[u16]) -> Result<(), TooLong> {
        if more.len() > self.max - self.v.len() {
            return Err(TooLong);
        }
        let need = self.v.len() + more.len();
        if need > self.v.capacity() {
            // Double as a Vec does, but never reserve past `max`.
            let want = need.max(self.v.capacity().saturating_mul(2)).min(self.max);
            self.v.reserve_exact(want - self.v.len());
        }
        self.v.extend_from_slice(more);
        Ok(())
    }

    fn push_char(&mut self, c: char) -> Result<(), TooLong> {
        let mut b = [0u16; 2];
        self.push_slice(c.encode_utf16(&mut b))
    }
}

/// Appends the normalization of the run `s[start..end]` (`out` is `None` while every run so
/// far is normal already: the result up to `start` is then `s[..start]` itself).
fn push_run(
    s: &[u16],
    form: Form,
    max: usize,
    out: &mut Option<Bounded>,
    start: usize,
    end: usize,
) -> Result<(), TooLong> {
    let (head, tail) = form.split(&s[start..end]);
    let o = match out {
        Some(o) => {
            o.push_slice(head)?;
            o
        }
        None if tail.is_empty() => return Ok(()),
        None => {
            let mut o = Bounded {
                v: Vec::with_capacity(s.len().min(max)),
                max,
            };
            o.push_slice(&s[..start + head.len()])?;
            out.insert(o)
        }
    };
    form.write(tail, o)
}

/// Result of scanning a UTF-16 slice for surrogates and small-range fast paths.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scan {
    /// Every unit is `< 0x80` (already normal in all four forms).
    Ascii,
    /// Every unit is `< 0x100` (Latin-1, at least one non-ASCII unit; no surrogates).
    Latin1,
    /// No unit is in `0xD800..=0xDFFF`, at least one unit is `>= 0x100`.
    NoSurrogate,
    /// At least one unit is in `0xD800..=0xDFFF`.
    HasSurrogate,
}

/// Scans `s` in 16-unit chunks (auto-vectorizable, branch-free per unit) to pick a fast path.
fn scan_units(s: &[u16]) -> Scan {
    const CHUNK: usize = 16;
    let mut all = 0u16;
    let (chunks, remainder) = s.as_chunks::<CHUNK>();
    for chunk in chunks {
        let mut chunk_or = 0u16;
        let mut surr = 0u16;
        for &u in chunk {
            chunk_or |= u;
            surr |= u16::from((u & 0xF800) == 0xD800);
        }
        if surr != 0 {
            return Scan::HasSurrogate;
        }
        all |= chunk_or;
    }
    for &u in remainder {
        if (u & 0xF800) == 0xD800 {
            return Scan::HasSurrogate;
        }
        all |= u;
    }
    if all < 0x80 {
        Scan::Ascii
    } else if all < 0x100 {
        Scan::Latin1
    } else {
        Scan::NoSurrogate
    }
}

/// One Latin-1 code point's normalization in NFD, NFKC, or NFKD (1 to 3 UTF-16 code units).
/// Every Latin-1 code point's normalization starts with a non-Hangul starter (ccc = 0), so
/// canonical reordering and composition never cross a character boundary in a Latin-1 slice.
#[derive(Clone, Copy)]
struct Latin1Entry {
    units: [u16; 3],
    len: u8,
    changed: bool,
}

/// Per-form 256-entry Latin-1 normalization table, populated once from ICU4X ([`NFD`], [`NFKC`],
/// [`NFKD`]).
fn latin1_table(form: Form) -> &'static [Latin1Entry; 256] {
    static TABLES: [OnceLock<Box<[Latin1Entry; 256]>>; 3] = [const { OnceLock::new() }; 3];
    let idx = match form {
        Form::Nfd => 0,
        Form::Nfkc => 1,
        Form::Nfkd => 2,
        Form::Nfc => unreachable!("Latin-1 is already in NFC"),
    };
    TABLES[idx].get_or_init(|| {
        Box::new(core::array::from_fn(|b| {
            let u = b as u16;
            let one = [u];
            let norm = match form {
                Form::Nfd => NFD.normalize_utf16(&one),
                Form::Nfkc => NFKC.normalize_utf16(&one),
                Form::Nfkd => NFKD.normalize_utf16(&one),
                Form::Nfc => unreachable!("Latin-1 is already in NFC"),
            };
            let slice = norm.as_ref();
            debug_assert!((1..=3).contains(&slice.len()));
            let mut units = [0u16; 3];
            units[..slice.len()].copy_from_slice(slice);
            Latin1Entry {
                units,
                len: slice.len() as u8,
                changed: slice != [u],
            }
        }))
    })
}

/// Normalizes a Latin-1 UTF-16 slice (every unit `< 0x100`) for `Nfd`, `Nfkc`, or `Nfkd`.
/// Returns `Cow::Borrowed(s)` when unchanged, or `Err(TooLong)` before allocating if the exact
/// result length exceeds `max`.
fn normalize_latin1(s: &[u16], form: Form, max: usize) -> Result<Cow<'_, [u16]>, TooLong> {
    let table = latin1_table(form);
    let mut out_len = 0usize;
    let mut changed = false;
    for &u in s {
        let e = table[usize::from(u) & 0xFF];
        out_len += usize::from(e.len);
        changed |= e.changed;
    }
    if !changed {
        return Ok(Cow::Borrowed(s));
    }
    if out_len > max {
        return Err(TooLong);
    }
    let mut out = Vec::with_capacity(out_len);
    const CHUNK: usize = 16;
    // 16 units * max 3 units + 2 spare slots for branchless 3-unit writes.
    let mut buf = [0u16; CHUNK * 3 + 2];
    for chunk in s.chunks(CHUNK) {
        let mut n = 0;
        for &u in chunk {
            let e = table[usize::from(u) & 0xFF];
            buf[n] = e.units[0];
            buf[n + 1] = e.units[1];
            buf[n + 2] = e.units[2];
            n += usize::from(e.len);
        }
        out.extend_from_slice(&buf[..n]);
    }
    debug_assert_eq!(out.len(), out_len);
    Ok(Cow::Owned(out))
}

/// Normalizes a UTF-16 slice that contains at least one surrogate unit, splitting runs at each
/// lone surrogate so unpaired surrogates pass through unchanged.
fn normalize_with_surrogates(s: &[u16], form: Form, max: usize) -> Result<Cow<'_, [u16]>, TooLong> {
    let mut out: Option<Bounded> = None;
    let mut start = 0;
    let mut i = 0;
    while i < s.len() {
        let u = s[i];
        if (0xD800..=0xDBFF).contains(&u) && matches!(s.get(i + 1), Some(0xDC00..=0xDFFF)) {
            // A surrogate pair: one code point of the run.
            i += 2;
            continue;
        }
        if (0xD800..=0xDFFF).contains(&u) {
            // A lone surrogate: end the run before it and copy it.
            push_run(s, form, max, &mut out, start, i)?;
            if let Some(o) = out.as_mut() {
                o.push_slice(&[u])?;
            }
            start = i + 1;
        }
        i += 1;
    }
    push_run(s, form, max, &mut out, start, s.len())?;
    Ok(match out {
        None => Cow::Borrowed(s),
        Some(o) => Cow::Owned(o.v),
    })
}

/// A BMP code unit that has `CCC == 0`, is not a Hangul Jamo, and never appears as the second
/// character of any Unicode canonical composition pair. Therefore no canonical reordering or
/// composition can ever cross before such a unit.
///
/// Ranges:
/// - `0x0000..0x0300`: Basic Latin, Latin-1 Supplement, Latin Extended-A/B, IPA, Spacing Modifiers.
/// - `0x0370..0x0483`: Greek/Coptic non-combining chars and Cyrillic letters (stopping before
///   U+0483 COMBINING CYRILLIC TITLO).
#[inline(always)]
fn is_safe_starter_unit(u: u16) -> bool {
    u < 0x0300 || (0x0370..0x0483).contains(&u)
}

/// ASCII letter (`0x41..=0x7A`, 64 slots) + combining diacritical mark (`0x0300..=0x033F`,
/// 64 slots) composition table derived directly from ICU4X [`NFC`] and [`NFKC`]:
/// - `0`: bail to ICU4X (differs between NFC/NFKC or decomposes/expands)
/// - `u16::MAX`: unchanged `[base, mark]`
/// - otherwise: the single composed BMP code unit
fn ascii_mark_table() -> &'static [u16; 64 * 64] {
    static TABLE: OnceLock<Box<[u16; 64 * 64]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        Box::new(core::array::from_fn(|idx| {
            let base = 0x41 + (idx >> 6) as u16;
            let mark = 0x0300 + (idx & 63) as u16;
            let pair = [base, mark];
            let nfc = NFC.normalize_utf16(&pair);
            let nfkc = NFKC.normalize_utf16(&pair);
            if nfc.as_ref() != nfkc.as_ref() {
                return 0;
            }
            match *nfc.as_ref() {
                [c] if c != 0 && c != u16::MAX => c,
                [a, b] if a == base && b == mark => u16::MAX,
                _ => 0,
            }
        }))
    })
}

/// Single-pass fast path for `Form::Nfc` when `s` consists of `< 0x0300` units and
/// `(0x41..=0x7A, 0x0300..=0x033F)` pairs (no stacked marks or higher planes). Returns `None`
/// to fall back to ICU4X on any other character or when `s.len() > max`.
fn normalize_nfc_fast(s: &[u16], max: usize) -> Option<Cow<'_, [u16]>> {
    if s.len() > max {
        return None;
    }
    let table = ascii_mark_table();
    let mut out: Option<Vec<u16>> = None;
    let mut i = 0;
    while i < s.len() {
        let u = s[i];
        if u >= 0x0300 {
            return None;
        }
        if let Some(&m) = s.get(i + 1)
            && m >= 0x0300
        {
            if !(0x41..=0x7A).contains(&u) || !(0x0300..=0x033F).contains(&m) {
                return None;
            }
            let entry = table[((u - 0x41) as usize) << 6 | ((m - 0x0300) as usize)];
            if entry == 0 {
                return None;
            }
            if entry == u16::MAX {
                if let Some(v) = out.as_mut() {
                    v.push(u);
                    v.push(m);
                }
            } else {
                let v = out.get_or_insert_with(|| {
                    let mut v = Vec::with_capacity(s.len());
                    v.extend_from_slice(&s[..i]);
                    v
                });
                v.push(entry);
            }
            i += 2;
            continue;
        }
        if let Some(v) = out.as_mut() {
            v.push(u);
        }
        i += 1;
    }
    Some(match out {
        None => Cow::Borrowed(s),
        Some(v) => Cow::Owned(v),
    })
}

/// Direct-mapped cache entry for single BMP code points (`u >= 0x80`) in [`Form::Nfkc`].
/// `len == 0` means uncached (`key == 0`) or unsafe to handle standalone (`key == u`, bail to ICU4X).
#[derive(Clone, Copy)]
struct NfkcSlot {
    key: u16,
    len: u8,
    changed: bool,
    units: [u16; 4],
}

impl NfkcSlot {
    const EMPTY: Self = Self {
        key: 0,
        len: 0,
        changed: false,
        units: [0; 4],
    };
}

const NFKC_CACHE_SIZE: usize = 256;

/// Maximum direct-mapped cache misses per [`normalize_nfkc_fast`] call before falling back to
/// the whole-run ICU4X path (prevents adversarial hash-collision sequences like alternating
/// `U+0101`/`U+0202` from doing per-unit ICU4X allocations).
const MAX_NFKC_CACHE_MISSES: usize = 32;

thread_local! {
    static NFKC_BMP_CACHE: RefCell<Box<[NfkcSlot; NFKC_CACHE_SIZE]>> =
        RefCell::new(Box::new([NfkcSlot::EMPTY; NFKC_CACHE_SIZE]));
}

/// Looks up or computes the standalone NFKC entry for a BMP code unit `u >= 0x80`.
/// A unit is accepted iff its NFKD starts with a safe starter ([`is_safe_starter_unit`]) and
/// its NFKC is 1..=4 safe starters (so no reordering or composition can cross either boundary).
/// Returns `None` once `*misses` reaches [`MAX_NFKC_CACHE_MISSES`] so callers bail to ICU4X.
#[inline]
fn lookup_nfkc_slot(
    cache: &mut [NfkcSlot; NFKC_CACHE_SIZE],
    u: u16,
    misses: &mut usize,
) -> Option<NfkcSlot> {
    let idx = usize::from((u ^ (u >> 8)) & 0xFF);
    let slot = cache[idx];
    if slot.key == u {
        return Some(slot);
    }
    if *misses >= MAX_NFKC_CACHE_MISSES {
        return None;
    }
    *misses += 1;
    let computed = if (0xD800..=0xDFFF).contains(&u) {
        NfkcSlot {
            key: u,
            len: 0,
            changed: false,
            units: [0; 4],
        }
    } else {
        let one = [u];
        let nfkd = NFKD.normalize_utf16(&one);
        let nfkc = NFKC.normalize_utf16(&one);
        let slice = nfkc.as_ref();
        if nfkd.first().copied().is_some_and(is_safe_starter_unit)
            && (1..=4).contains(&slice.len())
            && slice.iter().copied().all(is_safe_starter_unit)
        {
            let mut units = [0u16; 4];
            units[..slice.len()].copy_from_slice(slice);
            NfkcSlot {
                key: u,
                len: slice.len() as u8,
                changed: slice != [u],
                units,
            }
        } else {
            NfkcSlot {
                key: u,
                len: 0,
                changed: false,
                units: [0; 4],
            }
        }
    };
    cache[idx] = computed;
    Some(computed)
}

/// Single-pass fast path for `Form::Nfkc` when every token in `s` is ASCII, an
/// `(0x41..=0x7A, 0x0300..=0x033F)` pair, or a standalone safe BMP character cached in
/// `NFKC_BMP_CACHE`. Returns `None` to fall back to ICU4X on any other character, on repeated
/// cache misses (`> MAX_NFKC_CACHE_MISSES`), or near `max`.
fn normalize_nfkc_fast(s: &[u16], max: usize) -> Option<Cow<'_, [u16]>> {
    // Every accepted token emits at most 4 UTF-16 code units per input unit, so `s.len() * 4 <= max`
    // guarantees the result never exceeds `max` without per-unit limit checks.
    if s.len().saturating_mul(4) > max {
        return None;
    }
    let mark_table = ascii_mark_table();
    NFKC_BMP_CACHE.with_borrow_mut(|cache| {
        let mut out: Option<Vec<u16>> = None;
        let mut misses = 0usize;
        let mut i = 0;
        while i < s.len() {
            let u = s[i];
            if u < 0x80 {
                if let Some(&m) = s.get(i + 1)
                    && (0x0300..=0x033F).contains(&m)
                    && (0x41..=0x7A).contains(&u)
                {
                    let entry = mark_table[((u - 0x41) as usize) << 6 | ((m - 0x0300) as usize)];
                    if entry == 0 {
                        return None;
                    }
                    if entry == u16::MAX {
                        if let Some(v) = out.as_mut() {
                            v.push(u);
                            v.push(m);
                        }
                    } else {
                        let v = out.get_or_insert_with(|| {
                            let mut v = Vec::with_capacity(s.len());
                            v.extend_from_slice(&s[..i]);
                            v
                        });
                        v.push(entry);
                    }
                    i += 2;
                    continue;
                }
                if let Some(v) = out.as_mut() {
                    v.push(u);
                }
                i += 1;
                continue;
            }
            let slot = lookup_nfkc_slot(cache, u, &mut misses)?;
            if slot.len == 0 {
                return None;
            }
            if slot.changed {
                let v = out.get_or_insert_with(|| {
                    let mut v = Vec::with_capacity(s.len());
                    v.extend_from_slice(&s[..i]);
                    v
                });
                v.extend_from_slice(&slot.units[..usize::from(slot.len)]);
            } else if let Some(v) = out.as_mut() {
                v.push(u);
            }
            i += 1;
        }
        Some(match out {
            None => Cow::Borrowed(s),
            Some(v) => Cow::Owned(v),
        })
    })
}

/// Step 6 of String.prototype.normalize: the code units of `s` normalized into `form`.
/// `Cow::Borrowed(s)` when `s` is in that form already (then the caller needs no new string);
/// lone surrogates pass through as they are (see the module doc). `Err(TooLong)` when the
/// result is longer than `max` code units: the buffer stops there (it never holds more).
pub fn normalize(s: &[u16], form: Form, max: usize) -> Result<Cow<'_, [u16]>, TooLong> {
    match scan_units(s) {
        Scan::Ascii => return Ok(Cow::Borrowed(s)),
        Scan::Latin1 => {
            return match form {
                Form::Nfc => Ok(Cow::Borrowed(s)),
                Form::Nfd | Form::Nfkc | Form::Nfkd => normalize_latin1(s, form, max),
            };
        }
        Scan::NoSurrogate => match form {
            Form::Nfc => {
                if let Some(r) = normalize_nfc_fast(s, max) {
                    return Ok(r);
                }
            }
            Form::Nfkc => {
                if let Some(r) = normalize_nfkc_fast(s, max) {
                    return Ok(r);
                }
            }
            Form::Nfd | Form::Nfkd => {}
        },
        Scan::HasSurrogate => return normalize_with_surrogates(s, form, max),
    }
    let (head, tail) = form.split(s);
    if tail.is_empty() {
        return Ok(Cow::Borrowed(s));
    }
    let est = head.len().saturating_add(form.estimate_len(tail.len()));
    let mut out = Bounded {
        v: Vec::with_capacity(est.min(max)),
        max,
    };
    out.push_slice(head)?;
    form.write(tail, &mut out)?;
    Ok(Cow::Owned(out.v))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn the_form_names_are_exact() {
        assert_eq!(Form::from_units(&u("NFC")), Some(Form::Nfc));
        assert_eq!(Form::from_units(&u("NFD")), Some(Form::Nfd));
        assert_eq!(Form::from_units(&u("NFKC")), Some(Form::Nfkc));
        assert_eq!(Form::from_units(&u("NFKD")), Some(Form::Nfkd));
        for bad in ["nfc", "NFC ", "NF", "", "NFKCabc", "NFE", "\u{FF2E}FC"] {
            assert_eq!(Form::from_units(&u(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn a_normal_string_is_borrowed() {
        for (s, form) in [
            ("abc", Form::Nfc),
            ("\u{E1}", Form::Nfc),
            ("a\u{301}", Form::Nfd),
            ("", Form::Nfkd),
        ] {
            let units = u(s);
            assert!(
                matches!(normalize(&units, form, usize::MAX), Ok(Cow::Borrowed(_))),
                "{s:?} {form:?}"
            );
        }
        // Lone surrogates around normal runs: still borrowed.
        let units = [0xDC00, 0x61, 0xD800, 0x62, 0xD83D, 0xDE00, 0xD800];
        assert!(matches!(
            normalize(&units, Form::Nfc, usize::MAX),
            Ok(Cow::Borrowed(_))
        ));
    }

    #[test]
    fn the_four_forms_of_the_test262_string() {
        // test262 built-ins/String/prototype/normalize/return-normalized-string.js.
        let s = u("\u{1E9B}\u{323}");
        assert_eq!(
            normalize(&s, Form::Nfc, usize::MAX).unwrap().as_ref(),
            u("\u{1E9B}\u{323}")
        );
        assert_eq!(
            normalize(&s, Form::Nfd, usize::MAX).unwrap().as_ref(),
            u("\u{17F}\u{323}\u{307}")
        );
        assert_eq!(
            normalize(&s, Form::Nfkc, usize::MAX).unwrap().as_ref(),
            u("\u{1E69}")
        );
        assert_eq!(
            normalize(&s, Form::Nfkd, usize::MAX).unwrap().as_ref(),
            u("s\u{323}\u{307}")
        );
    }

    #[test]
    fn lone_surrogates_pass_through_and_split_the_runs() {
        // "a" U+0301 <lone high> "e" U+0301 <lone low> U+0301: the mark after a lone surrogate
        // does not compose with the "e" before it.
        let s = [0x61, 0x301, 0xD800, 0x65, 0x301, 0xDC00, 0x301];
        assert_eq!(
            normalize(&s, Form::Nfc, usize::MAX).unwrap().as_ref(),
            [0xE1, 0xD800, 0xE9, 0xDC00, 0x301]
        );
        let nfc = [0xE1, 0xD800, 0xE9, 0xDC00];
        assert_eq!(
            normalize(&nfc, Form::Nfd, usize::MAX).unwrap().as_ref(),
            [0x61, 0x301, 0xD800, 0x65, 0x301, 0xDC00]
        );
        // A pair stays one code point: U+1D15E MUSICAL SYMBOL HALF NOTE decomposes (NFC and
        // NFD both, a composition exclusion) to U+1D157 U+1D165.
        let pair = [0xD834, 0xDD5E];
        assert_eq!(
            normalize(&pair, Form::Nfc, usize::MAX).unwrap().as_ref(),
            [0xD834, 0xDD57, 0xD834, 0xDD65]
        );
        // A lone surrogate first and last, with a change in between.
        let s = [0xDFFF, 0x41, 0x30A, 0xDBFF];
        assert_eq!(
            normalize(&s, Form::Nfkc, usize::MAX).unwrap().as_ref(),
            [0xDFFF, 0xC5, 0xDBFF]
        );
    }

    /// W4 Codex r1 F2: the result stops at `max` code units. U+FDFA is 18 units in NFKC and
    /// NFKD; it is NFC and NFD already, so those stay borrowed whatever the max.
    #[test]
    fn the_result_stops_at_the_limit() {
        let s = u(&"\u{FDFA}".repeat(1000));
        for form in [Form::Nfkc, Form::Nfkd] {
            let full = normalize(&s, form, usize::MAX).unwrap();
            assert_eq!(full.len(), 18_000, "{form:?}");
            assert_eq!(normalize(&s, form, 18_000).unwrap(), full, "{form:?}");
            assert_eq!(normalize(&s, form, 17_999), Err(TooLong), "{form:?}");
            assert_eq!(normalize(&s, form, 0), Err(TooLong), "{form:?}");
        }
        for form in [Form::Nfc, Form::Nfd] {
            assert!(
                matches!(normalize(&s, form, 1000), Ok(Cow::Borrowed(_))),
                "{form:?}"
            );
        }
        // A head that is normal already counts too: "a" x 10 then U+FDFA.
        let s = u("aaaaaaaaaa\u{FDFA}");
        assert_eq!(normalize(&s, Form::Nfkc, 28).map(|r| r.len()), Ok(28));
        assert_eq!(normalize(&s, Form::Nfkc, 27), Err(TooLong));
        // A lone surrogate after the change counts too.
        let s = [0xFDFA, 0xD800];
        assert_eq!(normalize(&s, Form::Nfkc, 19).map(|r| r.len()), Ok(19));
        assert_eq!(normalize(&s, Form::Nfkc, 18), Err(TooLong));
    }

    /// The tail goes through `normalize_iter`: it gives the same units as ICU4X's
    /// `normalize_utf16` for each scalar value of planes 0-2 (every one with a decomposition
    /// or a nonzero combining class is there) alone, after "a", and before U+0301 U+0323.
    #[test]
    fn the_iterator_path_matches_normalize_utf16() {
        let mut units = Vec::new();
        for c in (0..=0x2FFFFu32).filter_map(char::from_u32) {
            for s in [
                format!("{c}"),
                format!("a{c}"),
                format!("{c}\u{301}\u{323}"),
            ] {
                units.clear();
                units.extend(s.encode_utf16());
                for form in [Form::Nfc, Form::Nfd, Form::Nfkc, Form::Nfkd] {
                    let want = match form {
                        Form::Nfc => NFC.normalize_utf16(&units),
                        Form::Nfd => NFD.normalize_utf16(&units),
                        Form::Nfkc => NFKC.normalize_utf16(&units),
                        Form::Nfkd => NFKD.normalize_utf16(&units),
                    };
                    let got = normalize(&units, form, usize::MAX).unwrap();
                    assert_eq!(got, want, "{:x} {form:?}", u32::from(c));
                }
            }
        }
    }

    /// `Form::max_expansion` bounds the UTF-16 output length per input UTF-16 code unit for
    /// every Unicode scalar value in all four forms.
    #[test]
    fn max_expansion_holds_for_all_scalars() {
        let mut buf = [0u16; 2];
        for c in '\0'..=char::MAX {
            let input = c.encode_utf16(&mut buf);
            for form in [Form::Nfc, Form::Nfd, Form::Nfkc, Form::Nfkd] {
                let out = match form {
                    Form::Nfc => NFC.normalize_utf16(input),
                    Form::Nfd => NFD.normalize_utf16(input),
                    Form::Nfkc => NFKC.normalize_utf16(input),
                    Form::Nfkd => NFKD.normalize_utf16(input),
                };
                assert!(
                    out.len() <= input.len() * form.max_expansion(),
                    "U+{:04X} {form:?}: {} > {} * {}",
                    u32::from(c),
                    out.len(),
                    input.len(),
                    form.max_expansion()
                );
            }
        }
    }

    /// The Latin-1 fast path matches ICU4X's `normalize_utf16` for every Latin-1 code point,
    /// multi-char Latin-1 strings, and `max` boundaries.
    #[test]
    fn latin1_fast_path_matches_icu4x() {
        for b in 0u16..=0xFF {
            let input = [b];
            for form in [Form::Nfc, Form::Nfd, Form::Nfkc, Form::Nfkd] {
                let want = match form {
                    Form::Nfc => NFC.normalize_utf16(&input),
                    Form::Nfd => NFD.normalize_utf16(&input),
                    Form::Nfkc => NFKC.normalize_utf16(&input),
                    Form::Nfkd => NFKD.normalize_utf16(&input),
                };
                let got = normalize(&input, form, usize::MAX).unwrap();
                assert_eq!(got.as_ref(), want.as_ref(), "U+{b:04X} {form:?}");
                assert_eq!(
                    matches!(got, Cow::Borrowed(_)),
                    want.as_ref() == input,
                    "U+{b:04X} {form:?}"
                );
            }
        }
        let repeated = "café naïve résumé über ångström ".repeat(4);
        let samples = [
            "",
            "ascii only 123",
            "abc£©ßøæ",
            repeated.as_str(),
            "¼½¾ µ \u{A0}ª²³¹º¨¯´¸",
        ];
        for s in samples {
            let input = u(s);
            for form in [Form::Nfc, Form::Nfd, Form::Nfkc, Form::Nfkd] {
                let want = match form {
                    Form::Nfc => NFC.normalize_utf16(&input),
                    Form::Nfd => NFD.normalize_utf16(&input),
                    Form::Nfkc => NFKC.normalize_utf16(&input),
                    Form::Nfkd => NFKD.normalize_utf16(&input),
                };
                let got = normalize(&input, form, usize::MAX).unwrap();
                assert_eq!(got.as_ref(), want.as_ref(), "{s:?} {form:?}");
                assert_eq!(
                    matches!(got, Cow::Borrowed(_)),
                    want.as_ref() == input.as_slice(),
                    "{s:?} {form:?}"
                );
            }
        }
        // `max` boundary checks on Latin-1 fast path.
        let cafe = u("café");
        assert_eq!(normalize(&cafe, Form::Nfd, 5).map(|r| r.len()), Ok(5));
        assert_eq!(normalize(&cafe, Form::Nfd, 4), Err(TooLong));
        // Unchanged Latin-1 stays borrowed even when `max < len`.
        let plain = u("abc£©ß");
        assert!(matches!(
            normalize(&plain, Form::Nfd, 2),
            Ok(Cow::Borrowed(_))
        ));
        // Length-1 changed Latin-1 (NBSP -> space in NFKC) respects `max`.
        let nbsp = [0x00A0];
        assert_eq!(normalize(&nbsp, Form::Nfkc, 0), Err(TooLong));
        assert_eq!(normalize(&nbsp, Form::Nfkc, 1).unwrap().as_ref(), [0x0020]);
    }

    /// Fast path (`normalize_utf16_to`) and bounded fallback (`normalize_iter`) agree on exact
    /// outputs and limits, including around the `max >= 8` and `end_worst <= max / 2` thresholds.
    #[test]
    fn fast_path_and_bounded_fallback_agree() {
        let composed = u("cafe\u{301} nai\u{308}ve re\u{301}sume\u{301} \u{FB01}\u{FF21}");
        let samples: &[&[u16]] = &[
            &composed,
            &[0x61, 0x301, 0xD800, 0x65, 0x301, 0xDC00, 0x1E9B, 0x323],
            &[0xD834, 0xDD5E, 0xD834, 0xDD60, 0xD800, 0x00E9],
        ];
        for &s in samples {
            for form in [Form::Nfc, Form::Nfd, Form::Nfkc, Form::Nfkd] {
                let full = normalize(s, form, usize::MAX).unwrap();
                let len = full.len();
                // Exact limit forces the bounded fallback when `end_worst > len / 2`.
                assert_eq!(normalize(s, form, len).unwrap(), full, "{form:?}");
                if matches!(full, Cow::Owned(_)) {
                    assert_eq!(normalize(s, form, len - 1), Err(TooLong), "{form:?}");
                }
                // Boundary around `max = 7` and `max = 8`.
                for limit in [0usize, 1, 7, 8, 16] {
                    let got = normalize(s, form, limit);
                    if matches!(full, Cow::Borrowed(_)) || len <= limit {
                        assert_eq!(got.unwrap(), full, "{form:?} limit={limit}");
                    } else {
                        assert_eq!(got, Err(TooLong), "{form:?} limit={limit}");
                    }
                }
            }
        }
    }

    /// Verifies the `is_safe_starter_unit` invariant and tests `normalize_nfc_fast` and
    /// `normalize_nfkc_fast` against ICU4X across all 65,536 BMP units, stacked combining marks,
    /// fullwidth+mark pairs, ligatures, and real benchmark strings.
    #[test]
    fn nfc_and_nfkc_fast_paths_match_icu4x() {
        use icu_normalizer::properties::{CanonicalCombiningClassMap, CanonicalComposition};

        let ccc = CanonicalCombiningClassMap::new();
        let comp = CanonicalComposition::new();
        // Every `< 0x0300` code unit is already in NFC, and every `is_safe_starter_unit` has
        // CCC == 0 and never composes as the second char with representative starters.
        for cp in 0u16..=0x0482 {
            if cp < 0x0300 {
                assert!(NFC.is_normalized_utf16(&[cp]), "{cp:#x} not NFC");
            }
            if is_safe_starter_unit(cp) {
                let c = char::from_u32(u32::from(cp)).unwrap();
                assert_eq!(ccc.get_u8(c), 0, "{cp:#x} has nonzero CCC");
                for starter in ['A', 'a', 'e', 'o', 'u', '\u{0391}', '\u{1100}', '\u{AC00}'] {
                    assert_eq!(comp.compose(starter, c), None, "{starter:?}+{cp:#x}");
                }
            }
        }
        // Every BMP non-surrogate unit surrounded by ASCII/safe units matches NFKC.
        for cp in 0u16..=0xFFFF {
            if (0xD800..=0xDFFF).contains(&cp) {
                continue;
            }
            let seq = [b'a' as u16, cp, b'b' as u16];
            if let Some(got) = normalize_nfkc_fast(&seq, usize::MAX) {
                let want = NFKC.normalize_utf16(&seq);
                assert_eq!(got.as_ref(), want.as_ref(), "NFKC BMP {cp:#x}");
            }
        }
        // Benchmark and edge-case strings (stacked marks, fullwidth + mark, ligatures, unchanged).
        let cases = [
            "cafe\u{301} na\u{308}ive re\u{301}sume\u{301} u\u{308}ber a\u{30a}ngstro\u{308}m ",
            "\u{FB01}le \u{2126}mega \u{FF21}\u{FF22}\u{FF23} cafe\u{301} \u{2460}\u{2461}\u{2462} ",
            "e\u{301}\u{323}",
            "a\u{327}b",
            "a\u{327}\u{301}",
            "\u{FF45}\u{301}",
            "\u{00E9}\u{301}",
            "\u{037A}a",
            "\u{212B}a",
            "already normal \u{0100}\u{02FF}",
        ];
        for s in cases {
            let units = u(s);
            assert_eq!(
                normalize(&units, Form::Nfc, usize::MAX).unwrap().as_ref(),
                NFC.normalize_utf16(&units).as_ref(),
                "NFC {s:?}"
            );
            assert_eq!(
                normalize(&units, Form::Nfkc, usize::MAX).unwrap().as_ref(),
                NFKC.normalize_utf16(&units).as_ref(),
                "NFKC {s:?}"
            );
        }
        // Confirm the two benchmark strings actually take the fast paths (not None).
        assert!(
            normalize_nfc_fast(
                &u("cafe\u{301} na\u{308}ive re\u{301}sume\u{301} u\u{308}ber a\u{30a}ngstro\u{308}m "),
                usize::MAX
            )
            .is_some()
        );
        assert!(
            normalize_nfkc_fast(
                &u("\u{FB01}le \u{2126}mega \u{FF21}\u{FF22}\u{FF23} cafe\u{301} \u{2460}\u{2461}\u{2462} "),
                usize::MAX
            )
            .is_some()
        );
    }

    /// Codex r3 F1: alternating direct-mapped cache collisions (`U+0101` and `U+0202` both hash
    /// to slot 0) bail out of `normalize_nfkc_fast` after `MAX_NFKC_CACHE_MISSES` misses so
    /// `normalize()` runs ICU4X's whole-run quick check and returns `Cow::Borrowed` without
    /// per-code-unit allocations.
    #[test]
    fn nfkc_collision_sequence_bails_to_icu4x_and_borrows() {
        let colliding: Vec<u16> = [0x0101u16, 0x0202u16]
            .into_iter()
            .cycle()
            .take(4096)
            .collect();
        assert!(normalize_nfkc_fast(&colliding, usize::MAX).is_none());
        let out = normalize(&colliding, Form::Nfkc, usize::MAX).expect("normalized");
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out.as_ref(), colliding.as_slice());
    }
}
