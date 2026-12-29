//! Case mapping (§22.1.3.26-28, §22.1.3.30): toLowerCase, toUpperCase and their toLocale
//! forms. The toLocale forms are the ECMA-402 ones (§20.1.2-3): TransformCase in
//! `ep9_intl::casemap` picks the locale; for tr, az, lt and el it maps with
//! icu_casemap, else ("und") with the Default Case Conversion below, as toLowerCase and
//! toUpperCase do.
//!
//! The mapping is the Unicode Default Case Conversion of Rust std: `str::to_lowercase` and
//! `str::to_uppercase` use the full mappings (UnicodeData plus the unconditional
//! SpecialCasing rows, so 'ß' upper-cases to "SS"), and `str::to_lowercase` applies the one
//! language-independent conditional rule, Final_Sigma (Unicode §3.13, Table 3-17), with the
//! Cased and Case_Ignorable properties. std's tables are at `char::UNICODE_VERSION`, Unicode 18
//! in rustc 1.100.1. The H26 version is 17 (docs/adr/H26-toolchain-and-unicode.md; node 24 too),
//! so [`new_in_18`] keeps the mapping of 17. No new dependency.
//!
//! ```text
//! Latin-1 (lower) ──> branchless byte map (unchanged returns S; no widening)
//! Latin-1 (upper) ──> direct table lookup into UTF-16 buffer (no temp Vec<u16>)
//! UTF-16          ──> 16-unit ASCII chunks, else table (< 0x590) / no-case blocks / map_one;
//!                     U+03A3 in lower case checks Final_Sigma inline on the UTF-16 slice;
//!                     lone surrogates and `new_in_18` code points copy as-is and break context
//! ```
//!
//! Stopping the Final_Sigma context scan at a lone surrogate or `new_in_18` lower code point
//! keeps Final_Sigma exact: a surrogate code point is neither Cased nor Case_Ignorable
//! (General_Category Cs), so the context of a Σ never reaches past one. A one-byte string of
//! ASCII only maps in the VM (`Cx::string_ascii_case`): no copy into Rust, and the string itself
//! when no letter changes.

use ep9_intl::casemap::{self, TargetCase};
use ep9_vm::{Args, Cx, JsResult, JsStr, JsString, Local};

use super::{new_str, this_string, units};

/// Which way to map.
#[derive(Clone, Copy)]
enum Case {
    Lower,
    Upper,
}

/// The code points that Unicode 18 maps in another way than 17: for the lower case also those
/// whose Cased or Case_Ignorable property is other. 17 maps each one to itself. In the lower list
/// each one is unassigned in 17: neither Cased nor Case_Ignorable, so it ends a context as a lone
/// surrogate does. (A range also holds code points that are unassigned in both.)
fn new_in_18(c: char, case: Case) -> bool {
    // The blocks of 256 that hold one (most text has none of them).
    let block = u32::from(c) >> 8;
    if c < '\u{277}'
        || !matches!(
            block,
            0x02 | 0x05 | 0x0B | 0x1A | 0x20 | 0xA7 | 0xAB | 0x107..=0x1DF
        )
    {
        return false;
    }
    match case {
        Case::Lower => matches!(c,
            '\u{558}' | '\u{58B}'..='\u{58C}' | '\u{5C8}'..='\u{5C9}' | '\u{B53}'..='\u{B54}'
            | '\u{1ADE}'..='\u{1ADF}' | '\u{1AEC}'..='\u{1AF0}' | '\u{208F}'
            | '\u{209D}'..='\u{209F}' | '\u{A7DD}'..='\u{A7E2}' | '\u{AB6C}'..='\u{AB6D}'
            | '\u{107BB}'..='\u{107BF}' | '\u{10EC9}'..='\u{10ECF}' | '\u{10EF0}'..='\u{10EF9}'
            | '\u{11DF0}' | '\u{1D127}'..='\u{1D128}' | '\u{1D25B}'..='\u{1D25C}' | '\u{1D6A6}'
            | '\u{1DF1F}'..='\u{1DF24}' | '\u{1DF2B}'..='\u{1DFFF}'),
        Case::Upper => matches!(c,
            '\u{277}' | '\u{27C}' | '\u{AB4B}'..='\u{AB4C}' | '\u{1DF41}'..='\u{1DF95}'),
    }
}

/// `s` in lower case, as `String.prototype.toLowerCase` gives it: node's `path.win32` compares
/// with that, so ep9_rt does too.
pub fn to_lowercase(s: &str) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    String::from_utf16_lossy(&map_case(&units, Case::Lower))
}

/// The case mapping of the code units `s`.
fn map_case(s: &[u16], case: Case) -> Vec<u16> {
    let mut out = Vec::new();
    map_case_to(s, case, &mut out);
    out
}

/// [`map_case`] into the empty `out`.
fn map_case_to(s: &[u16], case: Case, out: &mut Vec<u16>) {
    if !map_alone(s, case, out) {
        out.clear();
        map_runs(s, case, out);
    }
}

/// The code units up to [`TABLE_END`] have a table: ASCII, Latin, Greek, Cyrillic and Armenian letters.
const TABLE_END: usize = 0x590;

/// In a [`table`]: [`map_alone`] must look at the unit (more than one unit, or its context counts).
const LOOK: u16 = u16::MAX;

/// The mapping of the units below [`TABLE_END`], made at the first use.
fn table(case: Case) -> &'static [u16; TABLE_END] {
    static TABLES: [std::sync::OnceLock<Box<[u16; TABLE_END]>>; 2] =
        [const { std::sync::OnceLock::new() }; 2];
    TABLES[usize::from(matches!(case, Case::Upper))].get_or_init(|| {
        Box::new(core::array::from_fn(|u| {
            let u = u as u16;
            if matches!(case, Case::Lower) && u == 0x3A3 {
                return LOOK;
            }
            map_one(u, case).unwrap_or(LOOK)
        }))
    })
}

/// How a code point behaves in the Final_Sigma context rule (Unicode §3.13, Table 3-17).
/// Every code point falls into one of these three disjoint classes: `Case_Ignorable` takes
/// precedence over `Cased` (e.g. U+0345, U+02B0, U+1D2C are skipped when scanning before and
/// after `Σ`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SigmaClass {
    /// Neither Cased nor Case_Ignorable (also lone surrogates and [`new_in_18`] lower chars):
    /// stops a Final_Sigma scan with `false` before `Σ` or `true` after `Σ`.
    Other,
    /// `Case_Ignorable` (including code points that are also `Cased`): skipped when scanning.
    Ignorable,
    /// `Cased` and not `Case_Ignorable`: stops a Final_Sigma scan with `true` before `Σ` or
    /// `false` after `Σ`.
    Cased,
}

/// The Final_Sigma class of one scalar value, probed through std's `str::to_lowercase` so it
/// matches the Unicode tables of [`map_one`] and [`map_char`], with [`new_in_18`] held to 17.
fn sigma_class_slow(c: char) -> SigmaClass {
    if new_in_18(c, Case::Lower) {
        return SigmaClass::Other;
    }
    // UTF-8 of U+0391 ('Α') and U+03A3 ('Σ').
    const ALPHA: [u8; 2] = [0xCE, 0x91];
    const SIGMA: [u8; 2] = [0xCE, 0xA3];
    let mut buf = [0u8; 8];
    let n = c.encode_utf8(&mut buf).len();
    buf[n..n + 2].copy_from_slice(&SIGMA);
    if core::str::from_utf8(&buf[..n + 2])
        .expect("valid UTF-8")
        .to_lowercase()
        .ends_with('\u{3C2}')
    {
        return SigmaClass::Cased;
    }
    buf[..2].copy_from_slice(&ALPHA);
    let n = c.encode_utf8(&mut buf[2..]).len();
    buf[2 + n..4 + n].copy_from_slice(&SIGMA);
    if core::str::from_utf8(&buf[..4 + n])
        .expect("valid UTF-8")
        .to_lowercase()
        .ends_with('\u{3C2}')
    {
        SigmaClass::Ignorable
    } else {
        SigmaClass::Other
    }
}

/// The Final_Sigma class of each code unit below [`TABLE_END`], built at first use.
fn sigma_table() -> &'static [SigmaClass; TABLE_END] {
    static TABLE: std::sync::OnceLock<Box<[SigmaClass; TABLE_END]>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        Box::new(core::array::from_fn(|u| {
            let c = char::from_u32(u as u32).expect("TABLE_END is below surrogates");
            sigma_class_slow(c)
        }))
    })
}

/// Maximum uncached `sigma_class_slow` probes per [`map_alone`] call before falling back to
/// [`map_runs`] (prevents pathological strings of distinct `>= TABLE_END` `Case_Ignorable` chars
/// adjacent to `Σ` from causing per-character allocations).
const MAX_SLOW_SIGMA_PROBES: usize = 16;

/// Classifies a scalar value `>= TABLE_END` using a 4-entry stack cache (`slow_cache`) and a
/// bounded miss budget (`slow_budget`). Returns `None` once the budget is exhausted so callers
/// fall back to whole-run [`map_runs`].
#[inline]
fn classify_sigma_slow(
    c: char,
    slow_cache: &mut [(u32, SigmaClass); 4],
    slow_budget: &mut usize,
) -> Option<SigmaClass> {
    let cp = u32::from(c);
    for &(k, cls) in slow_cache.iter() {
        if k == cp {
            return Some(cls);
        }
    }
    if *slow_budget == 0 {
        return None;
    }
    *slow_budget -= 1;
    let cls = sigma_class_slow(c);
    slow_cache[*slow_budget & 3] = (cp, cls);
    Some(cls)
}

/// Whether the `U+03A3` (`Σ`) at `s[pos]` is in Final_Sigma context (Unicode §3.13, Table 3-17):
/// preceded by a [`SigmaClass::Cased`] code point (skipping [`SigmaClass::Ignorable`]) and not
/// followed by one. Lone surrogates and [`new_in_18`] lower code points are [`SigmaClass::Other`].
/// Returns `None` if `slow_budget` runs out on uncached `>= TABLE_END` characters.
fn is_final_sigma(
    s: &[u16],
    pos: usize,
    slow_cache: &mut [(u32, SigmaClass); 4],
    slow_budget: &mut usize,
) -> Option<bool> {
    let table = sigma_table();
    let mut before_cased = false;
    let mut i = pos;
    while i > 0 {
        i -= 1;
        let u = s[i];
        let class = if let Some(&class) = table.get(usize::from(u)) {
            class
        } else if (0xDC00..=0xDFFF).contains(&u) {
            if i > 0 && (0xD800..=0xDBFF).contains(&s[i - 1]) {
                i -= 1;
                let high = (u32::from(s[i]) - 0xD800) << 10;
                let c = char::from_u32(0x10000 + high + (u32::from(u) - 0xDC00))
                    .expect("a pair of surrogates");
                classify_sigma_slow(c, slow_cache, slow_budget)?
            } else {
                SigmaClass::Other
            }
        } else if (0xD800..=0xDBFF).contains(&u) {
            SigmaClass::Other
        } else {
            let c = char::from_u32(u32::from(u)).expect("non-surrogate BMP");
            classify_sigma_slow(c, slow_cache, slow_budget)?
        };
        match class {
            SigmaClass::Ignorable => continue,
            SigmaClass::Cased => {
                before_cased = true;
                break;
            }
            SigmaClass::Other => return Some(false),
        }
    }
    if !before_cased {
        return Some(false);
    }
    let mut j = pos + 1;
    while j < s.len() {
        let u = s[j];
        j += 1;
        let class = if let Some(&class) = table.get(usize::from(u)) {
            class
        } else if (0xD800..=0xDBFF).contains(&u) {
            if let Some(&low @ 0xDC00..=0xDFFF) = s.get(j) {
                j += 1;
                let high = (u32::from(u) - 0xD800) << 10;
                let c = char::from_u32(0x10000 + high + (u32::from(low) - 0xDC00))
                    .expect("a pair of surrogates");
                classify_sigma_slow(c, slow_cache, slow_budget)?
            } else {
                SigmaClass::Other
            }
        } else if (0xDC00..=0xDFFF).contains(&u) {
            SigmaClass::Other
        } else {
            let c = char::from_u32(u32::from(u)).expect("non-surrogate BMP");
            classify_sigma_slow(c, slow_cache, slow_budget)?
        };
        match class {
            SigmaClass::Ignorable => continue,
            SigmaClass::Cased => return Some(false),
            SigmaClass::Other => return Some(true),
        }
    }
    Some(true)
}

/// The mapping of the code point `u` if it is one code unit.
fn map_one(u: u16, case: Case) -> Option<u16> {
    let c = char::from_u32(u32::from(u))?;
    if new_in_18(c, case) {
        return Some(u);
    }
    let one = |to: &mut dyn Iterator<Item = char>| {
        let first = to.next().and_then(|c| u16::try_from(u32::from(c)).ok());
        first.filter(|_| to.next().is_none())
    };
    match case {
        Case::Lower => one(&mut c.to_lowercase()),
        Case::Upper => one(&mut c.to_uppercase()),
    }
}

/// The mapping of one code point, to one or more.
fn map_char(c: char, case: Case, out: &mut Vec<u16>) {
    let mut put = |c: char| out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
    if new_in_18(c, case) {
        return put(c);
    }
    match case {
        Case::Lower => c.to_lowercase().for_each(put),
        Case::Upper => c.to_uppercase().for_each(put),
    }
}

/// The blocks of the scripts with no case: Hebrew, Arabic, the scripts of India, Thai to Myanmar; Kana, CJK, Yi; the
/// Hangul syllables (`tests::blocks_with_no_case`).
#[inline(always)]
fn has_no_case(u: u16) -> bool {
    matches!(u, 0x590..=0x109F | 0x2E80..=0xA63F | 0xAC00..=0xD7FF)
}

/// [`map_case`] directly on a UTF-16 slice, handling Final_Sigma inline via [`is_final_sigma`].
/// Returns `false` if [`is_final_sigma`] exhausts [`MAX_SLOW_SIGMA_PROBES`] uncached characters
/// so the caller falls back to whole-run [`map_runs`].
fn map_alone(s: &[u16], case: Case, out: &mut Vec<u16>) -> bool {
    /// The units that are mapped at once.
    const BLOCK: usize = 16;
    out.reserve(s.len());
    let mut at = 0;
    let table = table(case);
    let mut slow_cache = [(u32::MAX, SigmaClass::Other); 4];
    let mut slow_budget = MAX_SLOW_SIGMA_PROBES;
    let first = match case {
        Case::Lower => u16::from(b'A'),
        Case::Upper => u16::from(b'a'),
    };
    while at < s.len() {
        let mut block = [0; BLOCK];
        if let Some(units) = s[at..].first_chunk::<BLOCK>()
            && units.iter().fold(0, |all, &u| all | u) < 0x80
        {
            for (to, &u) in block.iter_mut().zip(units) {
                *to = u ^ (u16::from(u.wrapping_sub(first) < 26) << 5);
            }
            out.extend_from_slice(&block);
            at += BLOCK;
            continue;
        }
        // The units one by one; then the next 16 units can be ASCII again.
        let end = s.len().min(at + BLOCK);
        while at < end {
            let mut n = 0;
            for (to, &u) in block.iter_mut().zip(&s[at..end]) {
                *to = match table.get(usize::from(u)) {
                    Some(&to) => to,
                    None if has_no_case(u) => u,
                    None => map_one(u, case).unwrap_or(LOOK),
                };
                if *to == LOOK {
                    break;
                }
                n += 1;
            }
            out.extend_from_slice(&block[..n]);
            at += n;
            if at == end {
                break;
            }
            // A unit that is not mapped to one unit (or U+03A3 in lower case).
            let u = s[at];
            if matches!(case, Case::Lower) && u == 0x03A3 {
                let Some(is_final) = is_final_sigma(s, at, &mut slow_cache, &mut slow_budget)
                else {
                    return false;
                };
                out.push(if is_final { 0x03C2 } else { 0x03C3 });
                at += 1;
                continue;
            }
            at += 1;
            let c = match (char::from_u32(u32::from(u)), s.get(at)) {
                (Some(c), _) => c,
                (None, Some(&low @ 0xDC00..=0xDFFF)) if u < 0xDC00 => {
                    at += 1;
                    let high = (u32::from(u) - 0xD800) << 10;
                    char::from_u32(0x10000 + high + (u32::from(low) - 0xDC00))
                        .expect("a pair of surrogates")
                }
                // A lone surrogate has no case mapping.
                (None, _) => {
                    out.push(u);
                    continue;
                }
            };
            map_char(c, case, out);
        }
    }
    true
}

/// Maps one Latin-1 byte to lower case (every Latin-1 code point maps to one Latin-1 byte:
/// `A-Z`, `0xC0..=0xD6`, and `0xD8..=0xDE` set bit 5).
#[inline(always)]
fn lower_latin1_byte(b: u8) -> u8 {
    let upper = b.wrapping_sub(b'A') < 26 || (b.wrapping_sub(0xC0) < 31 && b != 0xD7);
    b | (u8::from(upper) << 5)
}

/// Maps a Latin-1 slice to lower case into `dst` (same length). Returns `true` if any byte changed.
fn lower_latin1_slice(src: &[u8], dst: &mut [u8]) -> bool {
    let mut diff = 0u8;
    for (to, &c) in dst.iter_mut().zip(src) {
        let m = lower_latin1_byte(c);
        diff |= c ^ m;
        *to = m;
    }
    diff != 0
}

/// [`map_case`] of a Latin-1 slice directly into `out` (every byte is `< TABLE_END`,
/// never a surrogate and never `U+03A3`).
fn map_latin1_to(s: &[u8], case: Case, out: &mut Vec<u16>) {
    const BLOCK: usize = 16;
    out.reserve(s.len());
    let table = table(case);
    let mut at = 0;
    while at < s.len() {
        let end = s.len().min(at + BLOCK);
        let mut block = [0u16; BLOCK];
        let mut n = 0;
        for (to, &b) in block.iter_mut().zip(&s[at..end]) {
            let mapped = table[usize::from(b)];
            if mapped == LOOK {
                break;
            }
            *to = mapped;
            n += 1;
        }
        out.extend_from_slice(&block[..n]);
        at += n;
        if at < end {
            map_char(char::from(s[at]), case, out);
            at += 1;
        }
    }
}

/// Whole-run fallback: [`map_case`] by valid UTF-16 runs via std `str::to_lowercase` /
/// `to_uppercase`. Used when [`map_alone`] hits [`MAX_SLOW_SIGMA_PROBES`] and as test oracle.
fn map_runs(s: &[u16], case: Case, out: &mut Vec<u16>) {
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut Vec<u16>| {
        if run.is_empty() {
            return;
        }
        let mapped = match case {
            Case::Lower => run.to_lowercase(),
            Case::Upper => run.to_uppercase(),
        };
        out.extend(mapped.encode_utf16());
        run.clear();
    };
    for c in char::decode_utf16(s.iter().copied()) {
        // What is copied as it is, and ends the run.
        let mut units = [0; 2];
        let kept = match c {
            Ok(c) if !new_in_18(c, case) => {
                run.push(c);
                continue;
            }
            Ok(c) => &*c.encode_utf16(&mut units),
            Err(e) => {
                units[0] = e.unpaired_surrogate();
                &units[..1]
            }
        };
        flush(&mut run, out);
        out.extend_from_slice(kept);
    }
    flush(&mut run, out);
}

/// The most units of the buffer that [`mapped`] keeps for the next call.
const KEPT: usize = 4096;

thread_local! {
    static BUFFER: core::cell::Cell<Vec<u16>> = const { core::cell::Cell::new(Vec::new()) };
    static LATIN1_BUFFER: core::cell::Cell<Vec<u8>> = const { core::cell::Cell::new(Vec::new()) };
}

/// Result produced while borrowing a flat string's units in [`mapped`].
enum MappedOut {
    Unchanged,
    Latin1Short(usize),
    Latin1Long(Vec<u8>),
    Utf16(Vec<u16>),
}

/// The string of [`map_case`] of the string `s`.
fn mapped<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, case: Case) -> JsResult<Local<'s>> {
    let flat = cx.flatten(s)?;
    let mut short = [0u8; 256];
    let result = match (cx.json_units(flat), case) {
        (JsStr::Latin1(b), Case::Lower) => {
            if let Some(dst) = short.get_mut(..b.len()) {
                if lower_latin1_slice(b, dst) {
                    MappedOut::Latin1Short(b.len())
                } else {
                    MappedOut::Unchanged
                }
            } else {
                let mut bytes = LATIN1_BUFFER.take();
                bytes.clear();
                bytes.reserve(b.len());
                let mut changed = false;
                for chunk in b.chunks(short.len()) {
                    let dst = &mut short[..chunk.len()];
                    changed |= lower_latin1_slice(chunk, dst);
                    bytes.extend_from_slice(dst);
                }
                if changed {
                    MappedOut::Latin1Long(bytes)
                } else {
                    if bytes.capacity() <= KEPT {
                        LATIN1_BUFFER.set(bytes);
                    }
                    MappedOut::Unchanged
                }
            }
        }
        (JsStr::Latin1(b), Case::Upper) => {
            let mut out = BUFFER.take();
            out.clear();
            map_latin1_to(b, Case::Upper, &mut out);
            MappedOut::Utf16(out)
        }
        (JsStr::Utf16(u), _) => {
            let mut out = BUFFER.take();
            out.clear();
            map_case_to(u, case, &mut out);
            MappedOut::Utf16(out)
        }
    };
    match result {
        MappedOut::Unchanged => Ok(s.value()),
        MappedOut::Latin1Short(len) => Ok(cx.new_string_latin1(&short[..len])?.value()),
        MappedOut::Latin1Long(bytes) => {
            let made = cx.new_string_latin1(&bytes);
            if bytes.capacity() <= KEPT {
                LATIN1_BUFFER.set(bytes);
            }
            Ok(made?.value())
        }
        MappedOut::Utf16(out) => {
            let made = new_str(cx, &out);
            if out.capacity() <= KEPT {
                BUFFER.set(out);
            }
            made
        }
    }
}

/// Steps 1-2 and the mapping of the four methods.
fn convert<'s>(cx: &mut Cx<'s>, this: Local<'s>, case: Case, name: &str) -> JsResult<Local<'s>> {
    // 1. Let O be ? RequireObjectCoercible(this value).
    // 2. Let S be ? ToString(O).
    let s = this_string(cx, this, name)?;
    // (ASCII text: the same mapping with no copy into Rust)
    if let Some(mapped) = cx.string_ascii_case(s, matches!(case, Case::Upper)) {
        return Ok(mapped.value());
    }
    // 3. Let sText be StringToCodePoints(S).
    // 4. Let lowerText be toLowercase(sText) (toUppercase(sText)) according to the Unicode
    //    Default Case Conversion algorithm.
    // 5. Let L be CodePointsToString(lowerText).
    // 6. Return L.
    mapped(cx, s, case)
}

/// The ECMA-402 toLocaleLowerCase and toLocaleUpperCase (§20.1.2-3).
fn convert_locale<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    locales: Local<'s>,
    case: Case,
    name: &str,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? RequireObjectCoercible(this value).
    // 2. Let S be ? ToString(O).
    let s = this_string(cx, this, name)?;
    // (no locale is given and the default one has no rules of its own: the mapping of `convert`)
    if locales.is_undefined() && casemap::default_locale_is_plain(cx) {
        return convert(cx, s.value(), case, name);
    }
    let text = units(cx, s)?;
    // 3. Return ? TransformCase(S, locales, lower / upper).
    let target = match case {
        Case::Lower => TargetCase::Lower,
        Case::Upper => TargetCase::Upper,
    };
    match casemap::transform_case(cx, &text, locales, target)? {
        Some(mapped) => new_str(cx, &mapped),
        // The locale "und": the Default Case Conversion.
        None => mapped(cx, s, case),
    }
}

/// String.prototype.toLocaleLowerCase ( \[ locales \] ) (ECMA-402 §20.1.2).
pub(super) fn to_locale_lower_case<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    convert_locale(cx, this, args.get(0), Case::Lower, "toLocaleLowerCase")
}

/// String.prototype.toLocaleUpperCase ( \[ locales \] ) (ECMA-402 §20.1.3).
pub(super) fn to_locale_upper_case<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    convert_locale(cx, this, args.get(0), Case::Upper, "toLocaleUpperCase")
}

/// String.prototype.toLowerCase ( ) (§22.1.3.28).
pub(super) fn to_lower_case<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    convert(cx, this, Case::Lower, "toLowerCase")
}

/// String.prototype.toUpperCase ( ) (§22.1.3.30). As toLowerCase, with toUppercase.
pub(super) fn to_upper_case<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    convert(cx, this, Case::Upper, "toUpperCase")
}

#[cfg(test)]
mod tests {
    use super::{Case, map_case, to_lowercase};

    fn alone(s: &[u16], case: Case) -> Vec<u16> {
        let mut out = Vec::new();
        assert!(super::map_alone(s, case, &mut out));
        out
    }

    fn runs(s: &[u16], case: Case) -> Vec<u16> {
        let mut out = Vec::new();
        super::map_runs(s, case, &mut out);
        out
    }

    fn to_uppercase(s: &str) -> String {
        let units: Vec<u16> = s.encode_utf16().collect();
        String::from_utf16(&map_case(&units, Case::Upper)).unwrap()
    }

    /// H26: the mapping of every code point, and what each one does to the Final_Sigma rule, is
    /// the one of Unicode 17. The digest is from `str::to_lowercase` and `str::to_uppercase` of
    /// rustc 1.99.1 (Unicode 17); they gave the results of node 24.22.1 for every code point. If
    /// a new std fails here, compare its tables with those of 1.99.1 and correct `new_in_18`.
    #[test]
    fn every_code_point_maps_as_in_unicode_17() {
        let mut digest = 0xcbf2_9ce4_8422_2325_u64;
        let mut add = |s: &str| {
            for b in s.bytes().chain([0xFF]) {
                digest = (digest ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
            }
        };
        for c in '\0'..=char::MAX {
            add(&to_uppercase(c.encode_utf8(&mut [0; 4])));
            // Cased and Case_Ignorable: is the sigma after c final, alone and after a letter?
            for before in ["", "Α"] {
                add(&to_lowercase(&format!("{before}{c}Σ")));
            }
            // The same two properties after the sigma.
            add(&to_lowercase(&format!("ΑΣ{c}Α")));
        }
        assert_eq!(digest, 0x8081_a6ad_9e71_d473, "{digest:#x}");
    }

    /// The blocks that `map_alone` copies.
    #[test]
    fn blocks_with_no_case() {
        for u in (0..=u16::MAX).filter(|&u| super::has_no_case(u)) {
            let c = char::from_u32(u.into()).expect("no surrogate");
            assert!(
                c.to_lowercase().eq([c]) && c.to_uppercase().eq([c]),
                "{u:#x}"
            );
        }
    }

    /// The table says the same as the runs for each code unit alone.
    #[test]
    fn each_unit_alone() {
        for u in 0..=u16::MAX {
            for case in [Case::Lower, Case::Upper] {
                assert_eq!(alone(&[u], case), runs(&[u], case), "{u:#x}");
            }
        }
    }

    /// The two ways give the same text, also with lone surrogates and Final_Sigma.
    #[test]
    fn alone_and_in_runs() {
        let texts: [&[u16]; 6] = [
            &[0x41, 0xD800, 0xC4, 0xDC00, 0x42],
            &[0xD83D, 0xDE00, 0x130, 0xDF],
            &[0xD801, 0xDC00, 0xD801, 0xDC28],
            &[0xFB01, 0x149, 0x1F0, 0x4E2D, 0xAC00],
            &[0xD800],
            &[0x3B1, 0x3A3],
        ];
        for t in texts {
            for case in [Case::Lower, Case::Upper] {
                assert_eq!(alone(t, case), runs(t, case), "{t:x?}");
            }
        }
    }

    /// Final_Sigma edge cases: position, repeated sigmas, Cased+Case_Ignorable chars, combining
    /// marks/punctuation, lone surrogates, supplementary chars and `new_in_18` chars.
    #[test]
    fn final_sigma_edge_cases() {
        let strings = [
            "Σ",
            "ΣΑ",
            "ΑΣ",
            "ΟΣ",
            "AΣ",
            "ΑΣΑ",
            "ΟΣΟΣ",
            "ΣΣ",
            "ΣΣΣ",
            "ΑΣΣ",
            "ΑΣΣΑ",
            "ΣΑΣ",
            "Σ'Σ",
            "Α'ΣΣ'",
            // Both Cased and Case_Ignorable: Case_Ignorable takes precedence.
            "\u{345}Σ",
            "\u{2B0}Σ",
            "\u{1D2C}Σ",
            "Α\u{345}Σ",
            "Α\u{2B0}Σ",
            "Α\u{1D2C}Σ",
            "ΑΣ\u{345}Α",
            "ΑΣ\u{2B0}Α",
            "ΑΣ\u{1D2C}Α",
            "ΑΣ\u{345}",
            "ΑΣ\u{2B0}",
            "ΑΣ\u{1D2C}",
            "Α\u{345}Σ\u{345}",
            "Α\u{345}Σ\u{345}Α",
            // Combining mark and apostrophes (< TABLE_END and >= TABLE_END).
            "\u{301}Σ",
            "'Σ",
            "Α\u{301}Σ",
            "ΑΣ\u{301}",
            "ΑΣ\u{301}Α",
            "Α'Σ",
            "ΑΣ'Α",
            "ΑΣ'",
            "Α\u{2019}Σ",
            "ΑΣ\u{2019}Α",
            "ΑΣ\u{2019}",
            // Supplementary Cased (U+10400 Deseret Capital Letter Long I) and Case_Ignorable (U+1DA00).
            "\u{10400}Σ",
            "\u{10400}\u{301}Σ",
            "ΑΣ\u{10400}",
            "ΑΣ\u{301}\u{10400}",
            "Α\u{1DA00}Σ",
            "ΑΣ\u{1DA00}Α",
            "ΑΣ\u{1DA00}",
            "\u{1DA00}Σ",
            // new_in_18 lower code points (both < TABLE_END and >= TABLE_END) break context.
            "Α\u{A7DD}Σ",
            "ΑΣ\u{A7DD}Α",
            "Α\u{1ADE}Σ",
            "ΑΣ\u{1ADE}Α",
            "Α\u{558}Σ",
            "ΑΣ\u{558}Α",
            "Α\u{58B}Σ",
            "ΑΣ\u{58B}Α",
        ];
        for s in strings {
            let units: Vec<u16> = s.encode_utf16().collect();
            for case in [Case::Lower, Case::Upper] {
                assert_eq!(alone(&units, case), runs(&units, case), "{s:?}");
            }
        }
        // Surrogates (lone high, lone low, and lone adjacent to valid supplementary pairs).
        let surrogate_cases: &[&[u16]] = &[
            &[0xD800, 0x03A3],
            &[0xDC00, 0x03A3],
            &[0x0391, 0xD800, 0x03A3],
            &[0x0391, 0xDC00, 0x03A3],
            &[0x0391, 0x03A3, 0xD800, 0x0391],
            &[0x0391, 0x03A3, 0xDC00, 0x0391],
            &[0x0391, 0xD800, 0x0301, 0x03A3],
            &[0x0391, 0x03A3, 0x0301, 0xD800, 0x0391],
            // Lone high before valid supplementary Cased U+10400 before Σ -> final.
            &[0x0391, 0xD801, 0xD801, 0xDC00, 0x03A3],
            // Valid supplementary Cased U+10400 after Σ -> non-final.
            &[0x0391, 0x03A3, 0xD801, 0xDC00],
            // Lone low between Σ and U+10400 -> final.
            &[0x0391, 0x03A3, 0xDC00, 0xD801, 0xDC00],
            // Lone high before valid supplementary Case_Ignorable U+1DA00 (0xD836, 0xDE00) before Σ -> non-final.
            &[0x0391, 0xD800, 0xD836, 0xDE00, 0x03A3],
            // Valid supplementary Case_Ignorable U+1DA00 followed by lone low before Σ -> non-final.
            &[0x0391, 0xD836, 0xDE00, 0xDC00, 0x03A3],
        ];
        for t in surrogate_cases {
            for case in [Case::Lower, Case::Upper] {
                assert_eq!(alone(t, case), runs(t, case), "{t:x?}");
            }
        }
    }

    /// Direct Latin-1 paths (`lower_latin1_byte`, `lower_latin1_slice`, `map_latin1_to`) match `runs`.
    #[test]
    fn latin1_direct_matches_runs() {
        let all: Vec<u8> = (0..=u8::MAX).collect();
        let all_u16: Vec<u16> = all.iter().map(|&b| u16::from(b)).collect();
        for b in 0..=u8::MAX {
            let want_lower = runs(&[u16::from(b)], Case::Lower);
            assert_eq!(
                want_lower,
                [u16::from(super::lower_latin1_byte(b))],
                "{b:#x}"
            );
            for case in [Case::Lower, Case::Upper] {
                let mut out = Vec::new();
                super::map_latin1_to(&[b], case, &mut out);
                assert_eq!(out, runs(&[u16::from(b)], case), "{b:#x}");
            }
        }
        let mut lowered = vec![0u8; all.len()];
        assert!(super::lower_latin1_slice(&all, &mut lowered));
        assert_eq!(
            lowered.iter().map(|&b| u16::from(b)).collect::<Vec<_>>(),
            runs(&all_u16, Case::Lower)
        );
        // Already-lowercase Latin-1 reports unchanged.
        let mut again = vec![0u8; lowered.len()];
        assert!(!super::lower_latin1_slice(&lowered, &mut again));
        assert_eq!(again, lowered);
        // Whole 256-byte slice and a slice > 256 bytes (multi-block + 'ß'/'µ'/'ÿ') in Upper.
        let long: Vec<u8> = all.iter().copied().cycle().take(600).collect();
        let long_u16: Vec<u16> = long.iter().map(|&b| u16::from(b)).collect();
        for case in [Case::Lower, Case::Upper] {
            let mut out = Vec::new();
            super::map_latin1_to(&long, case, &mut out);
            assert_eq!(out, runs(&long_u16, case));
        }
    }

    /// Texts longer than a block, with every kind of unit at every place of a block.
    #[test]
    fn blocks_and_what_ends_them() {
        let odd: [&[u16]; 12] = [
            &[0x4E2D],
            // Hebrew; Georgian (upper case above it); Vietnamese
            &[0x5D0],
            &[0x10D0],
            &[0x1EBE, 0x1EBF],
            &[0xD7],
            &[0xDF],
            &[0x130],
            &[0xD800],
            &[0xD801, 0xDC00],
            &[0xFFFF],
            &[0x3A3],
            &[0, 0x7F],
        ];
        for first in odd {
            for second in odd {
                for at in 0..34 {
                    let mut t: Vec<u16> = (0..at).map(|i| 0x38 + i).collect();
                    t.extend_from_slice(first);
                    t.extend((0..40 - at).map(|i| 0x3F8 + i));
                    t.extend_from_slice(second);
                    t.extend((0..17).map(|i| 0x59 + i));
                    for case in [Case::Lower, Case::Upper] {
                        assert_eq!(super::map_case(&t, case), runs(&t, case), "{t:x?}");
                    }
                }
            }
        }
    }

    #[test]
    fn code_points_of_unicode_18_stay_as_they_are() {
        // A pair that is new in 18 (U+A7DD, U+0277), alone, in a text and at both ends.
        assert_eq!(to_lowercase("\u{A7DD}"), "\u{A7DD}");
        assert_eq!(to_uppercase("\u{277}"), "\u{277}");
        assert_eq!(
            to_lowercase("\u{A7DD}ÄB\u{A7DD}\u{A7DD}ÇD\u{A7DD}"),
            "\u{A7DD}äb\u{A7DD}\u{A7DD}çd\u{A7DD}"
        );
        assert_eq!(to_uppercase("ß\u{277}ß"), "SS\u{277}SS");
        // U+1DF95 maps to "SS" in 18.
        assert_eq!(to_uppercase("a\u{1DF95}"), "A\u{1DF95}");
        // A new letter or mark ends the context of a sigma.
        assert_eq!(to_lowercase("ΑΣ\u{A7DD}Α"), "ας\u{A7DD}α");
        assert_eq!(to_lowercase("Α\u{1ADE}Σ"), "α\u{1ADE}σ");
        // U+0277 is a letter of 17: it stays Cased.
        assert_eq!(to_lowercase("\u{277}Σ"), "\u{277}ς");
    }

    /// Codex r3 F2: long runs of repeating variation selectors after `Σ` hit the stack cache
    /// (single slow probe, zero per-selector allocations), while > MAX_SLOW_SIGMA_PROBES distinct
    /// uncached `Case_Ignorable` chars bail out of `map_alone` to whole-run `map_runs`.
    #[test]
    fn final_sigma_slow_probes_are_cached_and_bounded() {
        // Long run of U+FE0F after AΣ: only 1 slow probe for all 10,000 variation selectors.
        let mut units = vec![b'A' as u16, 0x03A3];
        units.extend(std::iter::repeat_n(0xFE0Fu16, 10_000));
        let mut cache = [(u32::MAX, super::SigmaClass::Other); 4];
        let mut budget = super::MAX_SLOW_SIGMA_PROBES;
        assert_eq!(
            super::is_final_sigma(&units, 1, &mut cache, &mut budget),
            Some(true)
        );
        assert_eq!(budget, super::MAX_SLOW_SIGMA_PROBES - 1);
        assert_eq!(map_case(&units, Case::Lower), runs(&units, Case::Lower));

        // Same run followed by a cased letter: non-final, still only 1 slow probe.
        units.push(b'b' as u16);
        let mut cache = [(u32::MAX, super::SigmaClass::Other); 4];
        let mut budget = super::MAX_SLOW_SIGMA_PROBES;
        assert_eq!(
            super::is_final_sigma(&units, 1, &mut cache, &mut budget),
            Some(false)
        );
        assert_eq!(budget, super::MAX_SLOW_SIGMA_PROBES - 1);
        assert_eq!(map_case(&units, Case::Lower), runs(&units, Case::Lower));

        // More than MAX_SLOW_SIGMA_PROBES distinct >= TABLE_END Case_Ignorable characters
        // (U+FE00..=U+FE0F + U+200C..=U+200D = 18 distinct) bail out to `map_runs`.
        let mut distinct = vec![b'A' as u16, 0x03A3];
        distinct.extend(0xFE00u16..=0xFE0F);
        distinct.extend([0x200Cu16, 0x200Du16, b'b' as u16]);
        let mut out = Vec::new();
        assert!(!super::map_alone(&distinct, Case::Lower, &mut out));
        assert_eq!(
            map_case(&distinct, Case::Lower),
            runs(&distinct, Case::Lower)
        );
    }
}
