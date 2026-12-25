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
use ep9_vm::{Args, Cx, JsResult, Local};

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
    map_alone(s, case).unwrap_or_else(|| map_runs(s, case))
}

/// The code units from here to [`TABLE_END`] have a table: Latin, Greek, Cyrillic and Armenian letters.
const TABLE_START: u16 = 0x80;
const TABLE_END: u16 = 0x590;

/// The mapping of the units `TABLE_START..TABLE_END`, made at the first use: 0 for one that [`map_alone`] must
/// look at (more than one unit, or its context counts).
fn table(case: Case) -> &'static [u16] {
    static TABLES: [std::sync::OnceLock<Vec<u16>>; 2] = [const { std::sync::OnceLock::new() }; 2];
    TABLES[usize::from(matches!(case, Case::Upper))].get_or_init(|| {
        (TABLE_START..TABLE_END)
            .map(|u| match (char::from_u32(u32::from(u)), map_one(u, case)) {
                (Some('\u{3A3}'), _) | (_, None) => 0,
                (_, Some(to)) => to,
            })
            .collect()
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

/// [`map_case`] of a text whose code points map each on its own: all of them but U+03A3 in lower case,
/// whose mapping needs its context (Final_Sigma). `None` for a text with one.
fn map_alone(s: &[u16], case: Case) -> Option<Vec<u16>> {
    let mut out = Vec::with_capacity(s.len());
    let mut at = 0;
    let table = table(case);
    while let Some(&u) = s.get(at) {
        at += 1;
        if let Some(&to) = table.get(usize::from(u.wrapping_sub(TABLE_START)))
            && to != 0
        {
            out.push(to);
            continue;
        }
        if u < 0x80 {
            out.push(u16::from(match case {
                Case::Lower => (u as u8).to_ascii_lowercase(),
                Case::Upper => (u as u8).to_ascii_uppercase(),
            }));
            continue;
        }
        // Kana, CJK, Yi and Hangul syllables have no case (`tests::blocks_with_no_case`).
        if matches!(u, 0x2E80..=0xA63F | 0xAC00..=0xD7FF) {
            out.push(u);
            continue;
        }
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
            return None;
        }
        let mut units = [0; 2];
        if new_in_18(c, case) {
            out.extend_from_slice(c.encode_utf16(&mut units));
            continue;
        }
        match case {
            Case::Lower => {
                for c in c.to_lowercase() {
                    out.extend_from_slice(c.encode_utf16(&mut units));
                }
            }
            Case::Upper => {
                for c in c.to_uppercase() {
                    out.extend_from_slice(c.encode_utf16(&mut units));
                }
            }
        }
    }
    Some(out)
}

/// [`map_case`] by whole runs of valid code points, so the std applies Final_Sigma.
fn map_runs(s: &[u16], case: Case) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len());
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
        flush(&mut run, &mut out);
        out.extend_from_slice(kept);
    }
    flush(&mut run, &mut out);
    out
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
    let s = units(cx, s)?;
    new_str(cx, &map_case(&s, case))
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
    let s = units(cx, s)?;
    // 3. Return ? TransformCase(S, locales, lower / upper).
    let target = match case {
        Case::Lower => TargetCase::Lower,
        Case::Upper => TargetCase::Upper,
    };
    match casemap::transform_case(cx, &s, locales, target)? {
        Some(mapped) => new_str(cx, &mapped),
        // The locale "und": the Default Case Conversion.
        None => new_str(cx, &map_case(&s, case)),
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
        for u in (0x2E80..=0xA63F_u32).chain(0xAC00..=0xD7FF) {
            let Some(c) = char::from_u32(u) else {
                continue;
            };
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
                match super::map_alone(&[u], case) {
                    Some(alone) => assert_eq!(alone, super::map_runs(&[u], case), "{u:#x}"),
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
                if let Some(alone) = super::map_alone(t, case) {
                    assert_eq!(alone, super::map_runs(t, case), "{t:x?}");
                }
            }
        }
        assert_eq!(super::map_alone(texts[5], Case::Lower), None);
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
