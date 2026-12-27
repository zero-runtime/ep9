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
//! code units ──> runs of valid code points, split at each lone surrogate and `new_in_18`
//!   run ──> String ──> str::to_lowercase / to_uppercase ──> UTF-16
//!   lone surrogate ──> copied as it is (the spec maps code points; a lone surrogate has no
//!                      case mapping, §6.1.4)
//! ```
//!
//! Splitting at a lone surrogate keeps Final_Sigma exact: a surrogate code point is neither
//! Cased nor Case_Ignorable (General_Category Cs), so the context of a Σ never reaches past
//! one, and std sees the end of a run where the context stops. A one-byte string of ASCII only
//! maps in the VM (`Cx::string_ascii_case`): no copy into Rust, and the string itself when no
//! letter changes.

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
            if u == 0x3A3 {
                return LOOK;
            }
            map_one(u, case).unwrap_or(LOOK)
        }))
    })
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

/// [`map_case`] of a text whose code points map each on its own: all of them but U+03A3 in lower case,
/// whose mapping needs its context (Final_Sigma). False for a text with one.
fn map_alone(s: &[u16], case: Case, out: &mut Vec<u16>) -> bool {
    /// The units that are mapped at once.
    const BLOCK: usize = 16;
    out.reserve(s.len());
    let mut at = 0;
    let table = table(case);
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
            // A unit that is not mapped to one unit.
            let u = s[at];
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
            if matches!(case, Case::Lower) && c == '\u{3A3}' {
                return false;
            }
            map_char(c, case, out);
        }
    }
    true
}

/// [`map_case`] by whole runs of valid code points, so the std applies Final_Sigma.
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
}

/// The string of [`map_case`] of the string `s`.
fn mapped<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, case: Case) -> JsResult<Local<'s>> {
    let flat = cx.flatten(s)?;
    let mut out = BUFFER.take();
    out.clear();
    match cx.json_units(flat) {
        JsStr::Utf16(u) => map_case_to(u, case, &mut out),
        JsStr::Latin1(b) => {
            let units: Vec<u16> = b.iter().map(|&c| c.into()).collect();
            map_case_to(&units, case, &mut out);
        }
    }
    let made = new_str(cx, &out);
    if out.capacity() <= KEPT {
        BUFFER.set(out);
    }
    made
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

    fn alone(s: &[u16], case: Case) -> Option<Vec<u16>> {
        let mut out = Vec::new();
        super::map_alone(s, case, &mut out).then_some(out)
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
                match alone(&[u], case) {
                    Some(alone) => assert_eq!(alone, runs(&[u], case), "{u:#x}"),
                    None => assert_eq!(u, 0x3A3),
                }
            }
        }
    }

    /// The two ways give the same text, also with lone surrogates.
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
                if let Some(alone) = alone(t, case) {
                    assert_eq!(alone, runs(t, case), "{t:x?}");
                }
            }
        }
        assert_eq!(alone(texts[5], Case::Lower), None);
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
}
