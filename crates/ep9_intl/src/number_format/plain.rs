//! Fast one-pass formatting for common `Intl.NumberFormat` configurations:
//! standard decimal, currency (symbol / narrowSymbol / code), percent, and compact decimal.
//!
//! ```text
//!  latn digits, signDisplay "auto", halfExpand, increment 1, minIntegerDigits 1,
//!  !stripIfInteger, one-byte group/decimal separators, "-" minus sign, finite Number
//!     -> PlainPlan::format (stack-allocated rounding & grouping, zero Rust heap allocs on hit)
//!        exact integers < 10^15 skip cx.to_string via direct u64-to-ASCII
//!  anything else -> returns Ok(None) so the caller falls back to partition_numeric / decimal::join
//! ```

use std::cell::RefCell;
use std::rc::Rc;

use ep9_vm::{Cx, FlatStr, JsResult, JsStr, Local};
use fixed_decimal::Decimal;
use icu_plurals::{
    PluralCategory, PluralOperands, PluralRules, PluralRulesPreferences, RawPluralOperands,
};

use super::currency;
use super::decimal::{self, Grouping, SignDisplay};
use super::{CURRENCY_SIGNS, NOTATIONS, Resolved, STYLES};
use crate::digits::{DigitOptions, RoundingMode, RoundingType};
use crate::tag::icu_locale;

/// The symbols of a locale with one-byte separators, `-` before a negative number and nothing after it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Symbols {
    /// The group separator (U+0000 to U+00FF).
    pub group: u8,
    /// The decimal separator (U+0000 to U+00FF).
    pub decimal: u8,
    /// The digits of the last group, of each other group, and the locale's least digits before a separator.
    pub sizes: [u8; 3],
}

/// The most fraction digits handled by this fast path.
const MOST: usize = 20;
/// Maximum combined byte length of prefix + suffix affixes for stack formatting.
const MAX_AFFIX_BYTES: usize = 64;
/// Stack output buffer capacity (fits prefix + sign + grouped digits + decimal + fraction + suffix
/// even when group/decimal separators expand to 2-byte UTF-8).
const ROOM: usize = 256;
/// Number of compact magnitudes cached (`0..=15`, covering `1` through `999_999_999_999_999`).
const COMPACT_MAGS: usize = 16;
/// Number of plural-selection slots per compact magnitude:
/// 0..6 = `PluralCategory` variants, 6 = exact zero (`=0`), 7 = exact one (`=1`).
const COMPACT_SLOTS: usize = 8;

/// Pre-encoded affix pair (prefix and suffix around the formatted number).
#[derive(Clone, Debug)]
struct Affix {
    /// Latin-1 bytes when `latin1 == true`, otherwise valid UTF-8 bytes.
    prefix: Vec<u8>,
    suffix: Vec<u8>,
    latin1: bool,
}

impl Affix {
    fn from_strs(prefix: &str, suffix: &str) -> Option<Self> {
        if prefix.len() + suffix.len() > MAX_AFFIX_BYTES {
            return None;
        }
        let latin1 = prefix.chars().all(|c| u32::from(c) <= 0xFF)
            && suffix.chars().all(|c| u32::from(c) <= 0xFF);
        if latin1 {
            Some(Self {
                prefix: prefix.chars().map(|c| c as u8).collect(),
                suffix: suffix.chars().map(|c| c as u8).collect(),
                latin1: true,
            })
        } else {
            Some(Self {
                prefix: prefix.as_bytes().to_vec(),
                suffix: suffix.as_bytes().to_vec(),
                latin1: false,
            })
        }
    }

    #[inline]
    fn as_ref(&self) -> AffixRef<'_> {
        AffixRef {
            prefix: &self.prefix,
            suffix: &self.suffix,
            latin1: self.latin1,
        }
    }
}

/// Borrowed view of an [`Affix`].
#[derive(Clone, Copy)]
struct AffixRef<'a> {
    prefix: &'a [u8],
    suffix: &'a [u8],
    latin1: bool,
}

impl AffixRef<'static> {
    const EMPTY: Self = Self {
        prefix: b"",
        suffix: b"",
        latin1: true,
    };
}

/// Cached compact affix lookup result for a `(total_mag, plural_slot)` pair.
#[derive(Clone, Debug)]
enum CompactAffix {
    Known(Affix),
    Fallback,
}

/// Cached compact affix table indexed by `[total_mag][plural_slot]`.
type AffixTable = [[Option<CompactAffix>; COMPACT_SLOTS]; COMPACT_MAGS];

/// Pre-computed state for compact decimal fast formatting.
struct CompactPlan {
    digits: DigitOptions,
    icu: Rc<decimal::Icu>,
    rules: PluralRules,
    exponents: [u8; COMPACT_MAGS],
    affixes: RefCell<AffixTable>,
}

/// Style/notation-specific formatting plan inside [`PlainPlan`].
enum PlainKind {
    Decimal {
        min_frac: u8,
        max_frac: u8,
    },
    Currency {
        min_frac: u8,
        max_frac: u8,
        pos: Affix,
        neg: Affix,
    },
    Percent {
        min_frac: u8,
        max_frac: u8,
        pos: Affix,
        neg: Affix,
    },
    Compact(Box<CompactPlan>),
}

/// Pre-built one-pass formatting plan stored inside `CachedNf`.
pub(super) struct PlainPlan {
    symbols: Symbols,
    grouping: Grouping,
    kind: PlainKind,
}

impl PlainPlan {
    /// Builds a fast-path plan for `r` (with `data_locale` stripped of `-u-` extensions),
    /// or `None` if this configuration must use `partition_numeric`.
    pub(super) fn build(r: &Resolved, data_locale: &str) -> Option<Self> {
        let d = &r.digits;
        if r.numbering_system != "latn"
            || r.sign_display != SignDisplay::Auto
            || d.rounding_mode != RoundingMode::HalfExpand
            || d.rounding_increment != 1
            || d.minimum_integer_digits != 1
            || d.strip_if_integer
            || d.minimum_fraction_digits > d.maximum_fraction_digits
            || d.minimum_significant_digits < 1
            || d.minimum_significant_digits > d.maximum_significant_digits
            || d.maximum_significant_digits > 21
        {
            return None;
        }
        let format = r.format(data_locale);
        let icu = decimal::icu_for(&format)?;
        let symbols = icu.one_pass?;
        let style = STYLES[r.style as usize];
        let notation = NOTATIONS[r.notation as usize];

        let kind = match (style, notation) {
            ("decimal", "standard") => {
                if d.rounding_type != RoundingType::FractionDigits
                    || usize::from(d.maximum_fraction_digits) > MOST
                {
                    return None;
                }
                PlainKind::Decimal {
                    min_frac: d.minimum_fraction_digits,
                    max_frac: d.maximum_fraction_digits,
                }
            }
            ("currency", "standard") => {
                if d.rounding_type != RoundingType::FractionDigits
                    || usize::from(d.maximum_fraction_digits) > MOST
                {
                    return None;
                }
                let data = currency::currency_data(&format, r)?;
                if data.has_names() {
                    return None;
                }
                let accounting =
                    CURRENCY_SIGNS.get(r.currency_sign as usize) == Some(&"accounting");
                let signed = if accounting {
                    &data.accounting
                } else {
                    &data.standard
                };
                let (pos_prefix, pos_suffix) = split_pattern(&signed.positive, Some(&data.text))?;
                let (neg_prefix, neg_suffix) = match &signed.negative {
                    Some(neg_pat) => split_pattern(neg_pat, Some(&data.text))?,
                    None => (format!("-{pos_prefix}"), pos_suffix.clone()),
                };
                let pos = Affix::from_strs(&pos_prefix, &pos_suffix)?;
                let neg = Affix::from_strs(&neg_prefix, &neg_suffix)?;
                PlainKind::Currency {
                    min_frac: d.minimum_fraction_digits,
                    max_frac: d.maximum_fraction_digits,
                    pos,
                    neg,
                }
            }
            ("percent", "standard") => {
                if d.rounding_type != RoundingType::FractionDigits
                    || usize::from(d.maximum_fraction_digits) > MOST
                {
                    return None;
                }
                let data = currency::percent_data(&format)?;
                let (pos_prefix, pos_suffix) = split_pattern(&data.unsigned, None)?;
                let (neg_prefix, neg_suffix) = split_pattern(&data.signed, Some("-"))?;
                let pos = Affix::from_strs(&pos_prefix, &pos_suffix)?;
                let neg = Affix::from_strs(&neg_prefix, &neg_suffix)?;
                PlainKind::Percent {
                    min_frac: d.minimum_fraction_digits,
                    max_frac: d.maximum_fraction_digits,
                    pos,
                    neg,
                }
            }
            ("decimal", "compact") => {
                if !matches!(
                    d.rounding_type,
                    RoundingType::MorePrecision
                        | RoundingType::FractionDigits
                        | RoundingType::SignificantDigits
                ) || usize::from(d.maximum_fraction_digits) > MOST
                {
                    return None;
                }
                let compact_fmt = icu.compact.as_ref()?;
                let rules = PluralRules::try_new_cardinal(PluralRulesPreferences::from(
                    &icu_locale(data_locale),
                ))
                .ok()?;
                let mut exponents = [0u8; COMPACT_MAGS];
                for (m, slot) in exponents.iter_mut().enumerate() {
                    let e = compact_fmt.compact_exponent_for_magnitude(m as i16);
                    if usize::from(e) > m {
                        return None;
                    }
                    *slot = e;
                }
                PlainKind::Compact(Box::new(CompactPlan {
                    digits: *d,
                    icu,
                    rules,
                    exponents,
                    affixes: RefCell::new(
                        [const { [const { None }; COMPACT_SLOTS] }; COMPACT_MAGS],
                    ),
                }))
            }
            _ => return None,
        };

        Some(Self {
            symbols,
            grouping: r.grouping,
            kind,
        })
    }

    /// Formats a JS `Number` `x` using this pre-built plan. Returns `Ok(None)` if `x`
    /// requires the full `partition_numeric` path (e.g. non-finite, exponent notation, out of range).
    pub(super) fn format<'s>(&self, cx: &mut Cx<'s>, x: f64) -> JsResult<Option<Local<'s>>> {
        format_with_x(cx, x, |digits, negative, out| {
            self.format_digits_into(digits, negative, out)
        })
    }

    /// Pure-Rust core: formats unsigned ASCII decimal `digits` (with `negative` sign flag)
    /// into `out`, returning `(byte_len, is_latin1)` on success.
    fn format_digits_into(
        &self,
        digits: &[u8],
        negative: bool,
        out: &mut [u8; ROOM],
    ) -> Option<(usize, bool)> {
        let (int, frac) = split_digits(digits)?;
        match &self.kind {
            PlainKind::Decimal { min_frac, max_frac } => {
                let rounded = round_fixed_buf(int, frac, *min_frac, *max_frac)?;
                emit_formatted(
                    AffixRef::EMPTY,
                    negative,
                    rounded.formatted(),
                    self.grouping,
                    self.symbols,
                    out,
                )
            }
            PlainKind::Currency {
                min_frac,
                max_frac,
                pos,
                neg,
            } => {
                let rounded = round_fixed_buf(int, frac, *min_frac, *max_frac)?;
                let affix = if negative { neg.as_ref() } else { pos.as_ref() };
                emit_formatted(
                    affix,
                    false,
                    rounded.formatted(),
                    self.grouping,
                    self.symbols,
                    out,
                )
            }
            PlainKind::Percent {
                min_frac,
                max_frac,
                pos,
                neg,
            } => {
                let mut int_buf = [0u8; 23];
                let (int100, frac100) = mul_100(int, frac, &mut int_buf);
                let rounded = round_fixed_buf(int100, frac100, *min_frac, *max_frac)?;
                let affix = if negative { neg.as_ref() } else { pos.as_ref() };
                emit_formatted(
                    affix,
                    false,
                    rounded.formatted(),
                    self.grouping,
                    self.symbols,
                    out,
                )
            }
            PlainKind::Compact(compact) => self.format_compact(compact, int, frac, negative, out),
        }
    }

    /// Formats compact decimal `(int, frac)` directly into `out`.
    fn format_compact(
        &self,
        compact: &CompactPlan,
        int: &[u8],
        frac: &[u8],
        negative: bool,
        out: &mut [u8; ROOM],
    ) -> Option<(usize, bool)> {
        // Handle zero explicitly (`exp = 0`).
        if int.len() == 1 && int[0] == b'0' {
            if frac.iter().all(|&b| b == b'0') {
                let rounded = round_compact_scaled(b"0", b"", 0, &compact.digits)?;
                return emit_formatted(
                    AffixRef::EMPTY,
                    negative,
                    rounded.formatted(),
                    self.grouping,
                    self.symbols,
                    out,
                );
            }
            // `0 < |x| < 1` (`mag < 0`): fall back to `decimal.rs`.
            return None;
        }

        let mag = int.len() as i32 - 1;
        if !(0..COMPACT_MAGS as i32).contains(&mag) {
            return None;
        }
        let mut exp = compact.exponents[mag as usize];
        let mut rounded = round_compact_scaled(int, frac, exp, &compact.digits)?;
        if !rounded.is_zero() && rounded.nonzero_magnitude_start() != mag - i32::from(exp) {
            let new_mag = mag + 1;
            if new_mag >= COMPACT_MAGS as i32 {
                return None;
            }
            exp = compact.exponents[new_mag as usize];
            rounded = round_compact_scaled(int, frac, exp, &compact.digits)?;
        }

        if exp == 0 {
            return emit_formatted(
                AffixRef::EMPTY,
                negative,
                rounded.formatted(),
                self.grouping,
                self.symbols,
                out,
            );
        }

        if rounded.is_zero() {
            return None;
        }
        let total_mag = rounded.nonzero_magnitude_start() + i32::from(exp);
        if !(0..COMPACT_MAGS as i32).contains(&total_mag) {
            return None;
        }
        let total_mag_idx = total_mag as usize;

        let raw = plural_operands(
            rounded.int_slice(),
            rounded.frac_slice(),
            rounded.trailing_zeros,
        )?;
        // Separate slots for `=0` (6) and `=1` (7) match `icu_plurals::PluralElements::get`.
        let slot = if raw.i == 0 && raw.v == 0 && raw.w == 0 && raw.f == 0 && raw.t == 0 {
            6
        } else if raw.i == 1 && raw.v == 0 && raw.w == 0 && raw.f == 0 && raw.t == 0 {
            7
        } else {
            match compact.rules.category_for(PluralOperands::from(raw)) {
                PluralCategory::Zero => 0,
                PluralCategory::One => 1,
                PluralCategory::Two => 2,
                PluralCategory::Few => 3,
                PluralCategory::Many => 4,
                PluralCategory::Other => 5,
            }
        };

        // Fast path: affix already cached (zero allocations, borrow stays local to emit_formatted).
        {
            let table = compact.affixes.borrow();
            if let Some(entry) = &table[total_mag_idx][slot] {
                return match entry {
                    CompactAffix::Known(affix) => emit_formatted(
                        affix.as_ref(),
                        negative,
                        rounded.formatted(),
                        self.grouping,
                        self.symbols,
                        out,
                    ),
                    CompactAffix::Fallback => None,
                };
            }
        }

        // Cold path (at most once per `(total_mag, slot)`): populate from ICU4X outside RefCell borrow.
        let dec = rounded.to_decimal()?;
        let computed = match decimal::compact_affixes(&compact.icu, &dec, exp) {
            Some((pref, suff))
                if !pref.bytes().any(|b| b.is_ascii_digit())
                    && !suff.bytes().any(|b| b.is_ascii_digit()) =>
            {
                Affix::from_strs(&pref, &suff).map_or(CompactAffix::Fallback, CompactAffix::Known)
            }
            _ => CompactAffix::Fallback,
        };
        let mut table = compact.affixes.borrow_mut();
        let entry = table[total_mag_idx][slot].insert(computed);
        match entry {
            CompactAffix::Known(affix) => emit_formatted(
                affix.as_ref(),
                negative,
                rounded.formatted(),
                self.grouping,
                self.symbols,
                out,
            ),
            CompactAffix::Fallback => None,
        }
    }
}

fn symbols_of(r: &Resolved) -> Option<Symbols> {
    // (a locale with an extension takes the parts)
    if r.locale.is_empty() || r.locale.contains("-u-") {
        return None;
    }
    decimal::one_pass_symbols(&r.format(&r.locale))
}

/// FormatNumeric ( `r`, `x` ) (§16.5.5) for standard decimal `Number.prototype.toLocaleString`;
/// `None` for any other format. GC point.
pub(super) fn text<'s>(cx: &mut Cx<'s>, r: &Resolved, x: f64) -> JsResult<Option<Local<'s>>> {
    let d = &r.digits;
    if STYLES[r.style as usize] != "decimal"
        || NOTATIONS[r.notation as usize] != "standard"
        || r.numbering_system != "latn"
        || r.sign_display != SignDisplay::Auto
        || d.rounding_type != RoundingType::FractionDigits
        || d.rounding_mode != RoundingMode::HalfExpand
        || d.rounding_increment != 1
        || d.strip_if_integer
        || d.minimum_integer_digits != 1
        || usize::from(d.maximum_fraction_digits) > MOST
        || !x.is_finite()
    {
        return Ok(None);
    }
    let Some(s) = symbols_of(r) else {
        return Ok(None);
    };
    let (min_frac, max_frac) = (d.minimum_fraction_digits, d.maximum_fraction_digits);
    let grouping = r.grouping;
    format_with_x(cx, x, |digits, negative, out| {
        let (int, frac) = split_digits(digits)?;
        let rounded = round_fixed_buf(int, frac, min_frac, max_frac)?;
        emit_formatted(
            AffixRef::EMPTY,
            negative,
            rounded.formatted(),
            grouping,
            s,
            out,
        )
    })
}

// ---- digit extraction & JS string creation ----------------------------------------------------

/// Converts an exact unsigned integer `n` into ASCII decimal digits in `buf` (zero JS allocs).
#[inline]
fn u64_to_ascii(mut n: u64, buf: &mut [u8; 20]) -> &[u8] {
    if n == 0 {
        buf[19] = b'0';
        return &buf[19..];
    }
    let mut i = 20;
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    &buf[i..]
}

/// Extracts unsigned decimal ASCII digits of a finite `x: f64` (fast integer path for exact
/// integers `< 10^15`, otherwise `cx.to_string`), runs `f`, and allocates the resulting JS string.
#[inline]
fn format_with_x<'s>(
    cx: &mut Cx<'s>,
    x: f64,
    f: impl FnOnce(&[u8], bool, &mut [u8; ROOM]) -> Option<(usize, bool)>,
) -> JsResult<Option<Local<'s>>> {
    if !x.is_finite() {
        return Ok(None);
    }
    let negative = x.is_sign_negative();
    let abs = x.abs();
    let int_val = abs as u64;
    let mut out = [0u8; ROOM];
    let res = if (int_val as f64) == abs && int_val < 1_000_000_000_000_000 {
        let mut ibuf = [0u8; 20];
        let digits = u64_to_ascii(int_val, &mut ibuf);
        f(digits, negative, &mut out)
    } else {
        let digits = cx.to_string(Local::number(x))?;
        let digits: Local<'s, FlatStr> = cx.flatten(digits)?;
        let JsStr::Latin1(digits) = cx.json_units(digits) else {
            return Ok(None);
        };
        let digits = digits.strip_prefix(b"-").unwrap_or(digits);
        f(digits, negative, &mut out)
    };
    let Some((n, latin1)) = res else {
        return Ok(None);
    };
    if latin1 {
        Ok(Some(cx.new_string_latin1(&out[..n])?.value()))
    } else {
        let Ok(s) = core::str::from_utf8(&out[..n]) else {
            return Ok(None);
        };
        Ok(Some(cx.new_string(s)?.value()))
    }
}

/// Splits `pattern` around `currency::NUMBER` (requiring it to appear exactly once), replacing
/// every `currency::OTHER` with `other` (or returning `None` if `OTHER` appears when `other` is `None`).
fn split_pattern(pattern: &str, other: Option<&str>) -> Option<(String, String)> {
    let mut prefix = String::new();
    let mut suffix = String::new();
    let mut seen_number = false;
    for c in pattern.chars() {
        if c == currency::NUMBER {
            if seen_number {
                return None;
            }
            seen_number = true;
        } else if c == currency::OTHER {
            let text = other?;
            if seen_number {
                suffix.push_str(text);
            } else {
                prefix.push_str(text);
            }
        } else if seen_number {
            suffix.push(c);
        } else {
            prefix.push(c);
        }
    }
    seen_number.then_some((prefix, suffix))
}

/// Splits unsigned decimal ASCII `digits` into `(int, frac)`. Returns `None` for exponent
/// notation, leading zeros on multi-digit integers, or integer parts exceeding 21 digits.
#[inline]
fn split_digits(digits: &[u8]) -> Option<(&[u8], &[u8])> {
    let (int, frac) = match digits.iter().position(|&b| b == b'.') {
        Some(p) => (&digits[..p], &digits[p + 1..]),
        None => (digits, &digits[..0]),
    };
    if int.is_empty()
        || int.len() > 21
        || (int.len() > 1 && int[0] == b'0')
        || !int.iter().chain(frac).all(u8::is_ascii_digit)
    {
        return None;
    }
    Some((int, frac))
}

/// Exact decimal multiplication by 100 (decimal point shift right by 2 places).
/// Precondition: `!int.is_empty()` and `int.len() <= 21`.
#[inline]
fn mul_100<'a>(int: &[u8], frac: &'a [u8], int_buf: &'a mut [u8; 23]) -> (&'a [u8], &'a [u8]) {
    let mut len = int.len();
    int_buf[..len].copy_from_slice(int);
    let frac100 = match frac.len() {
        0 => {
            int_buf[len] = b'0';
            int_buf[len + 1] = b'0';
            len += 2;
            &frac[..0]
        }
        1 => {
            int_buf[len] = frac[0];
            int_buf[len + 1] = b'0';
            len += 2;
            &frac[..0]
        }
        _ => {
            int_buf[len] = frac[0];
            int_buf[len + 1] = frac[1];
            len += 2;
            &frac[2..]
        }
    };
    let mut start = 0;
    while start + 1 < len && int_buf[start] == b'0' {
        start += 1;
    }
    (&int_buf[start..len], frac100)
}

// ---- stack rounding (HalfExpand, increment 1, min_int 1) --------------------------------------

/// Stack-allocated rounded unsigned decimal digits.
struct Rounded {
    buf: [u8; 64],
    /// Start index of integer digits in `buf` (no leading zeros unless single `"0"`).
    int_start: usize,
    /// End index of integer digits (= start index of fraction digits).
    int_end: usize,
    /// End index of non-trailing-zero fraction digits in `buf`.
    frac_end: usize,
    /// Number of trailing `'0'` fraction digits to append after `buf[int_end..frac_end]`.
    trailing_zeros: usize,
    /// `[[RoundingMagnitude]]` of `ToRawFixed` / `ToRawPrecision`.
    rounding_mag: i32,
}

/// Borrowed view of rounded digits for [`emit_formatted`].
struct FormattedDigits<'a> {
    int: &'a [u8],
    frac: &'a [u8],
    trailing_zeros: usize,
}

impl Rounded {
    #[inline]
    fn int_slice(&self) -> &[u8] {
        &self.buf[self.int_start..self.int_end]
    }

    #[inline]
    fn frac_slice(&self) -> &[u8] {
        &self.buf[self.int_end..self.frac_end]
    }

    #[inline]
    fn formatted(&self) -> FormattedDigits<'_> {
        FormattedDigits {
            int: self.int_slice(),
            frac: self.frac_slice(),
            trailing_zeros: self.trailing_zeros,
        }
    }

    /// Whether the rounded value is zero (fraction has trailing zeros trimmed).
    #[inline]
    fn is_zero(&self) -> bool {
        let int = self.int_slice();
        int.len() == 1 && int[0] == b'0' && self.frac_slice().is_empty()
    }

    /// Magnitude of the highest nonzero digit (`0` if zero).
    #[inline]
    fn nonzero_magnitude_start(&self) -> i32 {
        let int = self.int_slice();
        if int.len() > 1 || int[0] != b'0' {
            int.len() as i32 - 1
        } else if let Some(k) = self.frac_slice().iter().position(|&b| b != b'0') {
            -(k as i32) - 1
        } else {
            0
        }
    }

    /// Converts to a `fixed_decimal::Decimal` preserving trailing zeros (only used on cold
    /// compact affix cache misses).
    fn to_decimal(&self) -> Option<Decimal> {
        let int = self.int_slice();
        let frac = self.frac_slice();
        let total_frac = frac.len() + self.trailing_zeros;
        let needed = int.len() + usize::from(total_frac > 0) + total_frac;
        let mut tmp = [0u8; 64];
        if needed > tmp.len() {
            return None;
        }
        let mut n = 0;
        tmp[n..n + int.len()].copy_from_slice(int);
        n += int.len();
        if total_frac > 0 {
            tmp[n] = b'.';
            n += 1;
            tmp[n..n + frac.len()].copy_from_slice(frac);
            n += frac.len();
            tmp[n..n + self.trailing_zeros].fill(b'0');
            n += self.trailing_zeros;
        }
        let s = core::str::from_utf8(&tmp[..n]).ok()?;
        Decimal::try_from_str(s).ok()
    }
}

/// `ToRawFixed` (§16.5.8) with `HalfExpand`, `increment = 1`, `min_int = 1` on stack.
#[inline]
fn round_fixed_buf(s_int: &[u8], s_frac: &[u8], min_frac: u8, max_frac: u8) -> Option<Rounded> {
    let min = usize::from(min_frac);
    let max = usize::from(max_frac);
    let shown = s_frac.len().min(max);
    let int_end = 1 + s_int.len();
    let mut end = int_end + shown;
    if end > 64 {
        return None;
    }
    let mut buf = [b'0'; 64];
    buf[1..int_end].copy_from_slice(s_int);
    buf[int_end..end].copy_from_slice(&s_frac[..shown]);
    if s_frac.get(max).is_some_and(|&b| b >= b'5') {
        let mut at = end - 1;
        while buf[at] == b'9' {
            buf[at] = b'0';
            at -= 1;
        }
        buf[at] += 1;
    }
    while end > int_end && buf[end - 1] == b'0' {
        end -= 1;
    }
    let mut int_start = usize::from(buf[0] == b'0');
    while int_start + 1 < int_end && buf[int_start] == b'0' {
        int_start += 1;
    }
    let have = end - int_end;
    Some(Rounded {
        buf,
        int_start,
        int_end,
        frac_end: end,
        trailing_zeros: min.saturating_sub(have),
        rounding_mag: -i32::from(max_frac),
    })
}

/// `ToRawPrecision` (§16.5.7) with `HalfExpand`, `min_int = 1` on stack.
fn round_precision_buf(s_int: &[u8], s_frac: &[u8], min_sig: u8, max_sig: u8) -> Option<Rounded> {
    // Determine initial magnitude e of the highest nonzero digit.
    let e = if s_int.len() > 1 || s_int[0] != b'0' {
        s_int.len() as i32 - 1
    } else if let Some(k) = s_frac.iter().position(|&b| b != b'0') {
        -(k as i32) - 1
    } else {
        // Exact zero: e = 0, rm = 1 - max_sig, padded to min_sig - 1 fraction zeros.
        return Some(Rounded {
            buf: [b'0'; 64],
            int_start: 0,
            int_end: 1,
            frac_end: 1,
            trailing_zeros: usize::from(min_sig) - 1,
            rounding_mag: 1 - i32::from(max_sig),
        });
    };

    let p = e - i32::from(max_sig) + 1;
    let int_end = 1 + s_int.len();
    if p > 0 {
        // Round inside the integer part: keep `max_sig` leading digits, zero out the rest.
        if int_end > 64 {
            return None;
        }
        let keep = usize::from(max_sig);
        if keep >= s_int.len() {
            return None;
        }
        let mut buf = [b'0'; 64];
        buf[1..1 + keep].copy_from_slice(&s_int[..keep]);
        // `buf[1 + keep..int_end]` are already `b'0'`.
        if s_int[keep] >= b'5' {
            let mut at = keep;
            while buf[at] == b'9' {
                buf[at] = b'0';
                at -= 1;
            }
            buf[at] += 1;
        }
        let (int_start, e_after) = if buf[0] != b'0' { (0, e + 1) } else { (1, e) };
        return Some(Rounded {
            buf,
            int_start,
            int_end,
            frac_end: int_end,
            trailing_zeros: 0,
            rounding_mag: e_after - i32::from(max_sig) + 1,
        });
    }

    // Round at `f = -p >= 0` fraction digits.
    let f = (-p) as usize;
    let shown = s_frac.len().min(f);
    let mut end = int_end + shown;
    if end > 64 {
        return None;
    }
    let mut buf = [b'0'; 64];
    buf[1..int_end].copy_from_slice(s_int);
    buf[int_end..end].copy_from_slice(&s_frac[..shown]);
    if s_frac.get(f).is_some_and(|&b| b >= b'5') {
        let mut at = end - 1;
        while buf[at] == b'9' {
            buf[at] = b'0';
            at -= 1;
        }
        buf[at] += 1;
    }
    let mut int_start = usize::from(buf[0] == b'0');
    while int_start + 1 < int_end && buf[int_start] == b'0' {
        int_start += 1;
    }
    let e_after = if buf[int_start] != b'0' {
        (int_end - int_start) as i32 - 1
    } else if let Some(k) = buf[int_end..end].iter().position(|&b| b != b'0') {
        -(k as i32) - 1
    } else {
        0
    };
    while end > int_end && buf[end - 1] == b'0' {
        end -= 1;
    }
    let have = end - int_end;
    let min_end = e_after - i32::from(min_sig) + 1;
    let min_frac_needed = if min_end < 0 { (-min_end) as usize } else { 0 };
    Some(Rounded {
        buf,
        int_start,
        int_end,
        frac_end: end,
        trailing_zeros: min_frac_needed.saturating_sub(have),
        rounding_mag: e_after - i32::from(max_sig) + 1,
    })
}

/// Shifts `(int, frac)` right by `exp` decimal places (`x * 10^-exp`) into `buf` and rounds
/// according to `d.rounding_type`.
fn round_compact_scaled(int: &[u8], frac: &[u8], exp: u8, d: &DigitOptions) -> Option<Rounded> {
    let mut shift_buf = [0u8; 64];
    let (s_int, s_frac): (&[u8], &[u8]) = if exp == 0 {
        (int, frac)
    } else {
        let e = usize::from(exp);
        if e < int.len() {
            let total = int.len() + frac.len();
            if total > shift_buf.len() {
                return None;
            }
            let split = int.len() - e;
            shift_buf[..int.len()].copy_from_slice(int);
            shift_buf[int.len()..total].copy_from_slice(frac);
            (&shift_buf[..split], &shift_buf[split..total])
        } else {
            let lead_zeros = e - int.len();
            let total = 1 + lead_zeros + int.len() + frac.len();
            if total > shift_buf.len() {
                return None;
            }
            shift_buf[0] = b'0';
            shift_buf[1..1 + lead_zeros].fill(b'0');
            shift_buf[1 + lead_zeros..1 + lead_zeros + int.len()].copy_from_slice(int);
            shift_buf[1 + lead_zeros + int.len()..total].copy_from_slice(frac);
            (&shift_buf[..1], &shift_buf[1..total])
        }
    };
    match d.rounding_type {
        RoundingType::FractionDigits => round_fixed_buf(
            s_int,
            s_frac,
            d.minimum_fraction_digits,
            d.maximum_fraction_digits,
        ),
        RoundingType::SignificantDigits => round_precision_buf(
            s_int,
            s_frac,
            d.minimum_significant_digits,
            d.maximum_significant_digits,
        ),
        RoundingType::MorePrecision => {
            let s = round_precision_buf(
                s_int,
                s_frac,
                d.minimum_significant_digits,
                d.maximum_significant_digits,
            )?;
            let f = round_fixed_buf(
                s_int,
                s_frac,
                d.minimum_fraction_digits,
                d.maximum_fraction_digits,
            )?;
            Some(if s.rounding_mag <= f.rounding_mag {
                s
            } else {
                f
            })
        }
        RoundingType::LessPrecision => None,
    }
}

/// Computes `RawPluralOperands` for `(&significand.absolute).into()` (`c = 0`), matching
/// `icu_plurals::PluralOperands::from_significand_and_exponent(dec, 0)`.
#[inline]
fn plural_operands(int: &[u8], frac: &[u8], trailing_zeros: usize) -> Option<RawPluralOperands> {
    if int.len() > 18 {
        return None;
    }
    let mut i: u64 = 0;
    for &b in int {
        i = i * 10 + u64::from(b - b'0');
    }
    let v = (frac.len() + trailing_zeros).min(18);
    let mut f: u64 = 0;
    let mut t: u64 = 0;
    let mut w: usize = 0;
    for pos in 0..v {
        let d = if pos < frac.len() {
            frac[pos] - b'0'
        } else {
            0
        };
        f = f * 10 + u64::from(d);
        if d != 0 {
            t = f;
            w = pos + 1;
        }
    }
    Some(RawPluralOperands {
        i,
        v,
        w,
        f,
        t,
        c: 0,
    })
}

// ---- output emission --------------------------------------------------------------------------

#[inline]
fn push_latin1_as_utf8(out: &mut [u8; ROOM], n: &mut usize, b: u8) {
    if b < 0x80 {
        out[*n] = b;
        *n += 1;
    } else {
        out[*n] = 0xC0 | (b >> 6);
        out[*n + 1] = 0x80 | (b & 0x3F);
        *n += 2;
    }
}

/// Emits `[minus (if emit_minus)][prefix][grouped int][decimal + frac + zeros][suffix]`
/// into `out` as Latin-1 (`affix.latin1`) or UTF-8 (`!affix.latin1`).
#[inline]
fn emit_formatted(
    affix: AffixRef<'_>,
    emit_minus: bool,
    digits: FormattedDigits<'_>,
    grouping: Grouping,
    s: Symbols,
    out: &mut [u8; ROOM],
) -> Option<(usize, bool)> {
    let max_bytes = usize::from(emit_minus)
        + affix.prefix.len()
        + affix.suffix.len()
        + digits.int.len() * 3
        + 2
        + digits.frac.len()
        + digits.trailing_zeros;
    if max_bytes > ROOM {
        return None;
    }
    let mut n = 0;
    if emit_minus {
        out[n] = b'-';
        n += 1;
    }
    if !affix.prefix.is_empty() {
        out[n..n + affix.prefix.len()].copy_from_slice(affix.prefix);
        n += affix.prefix.len();
    }
    let upper = digits.int.len() as i64 - 1;
    let [primary, secondary, min] = s.sizes;
    if affix.latin1 {
        for (i, &b) in digits.int.iter().enumerate() {
            out[n] = b;
            n += 1;
            if decimal::group_after(upper, upper - i as i64, grouping, primary, secondary, min) {
                out[n] = s.group;
                n += 1;
            }
        }
        if !digits.frac.is_empty() || digits.trailing_zeros > 0 {
            out[n] = s.decimal;
            n += 1;
            if !digits.frac.is_empty() {
                out[n..n + digits.frac.len()].copy_from_slice(digits.frac);
                n += digits.frac.len();
            }
            if digits.trailing_zeros > 0 {
                out[n..n + digits.trailing_zeros].fill(b'0');
                n += digits.trailing_zeros;
            }
        }
    } else {
        for (i, &b) in digits.int.iter().enumerate() {
            out[n] = b;
            n += 1;
            if decimal::group_after(upper, upper - i as i64, grouping, primary, secondary, min) {
                push_latin1_as_utf8(out, &mut n, s.group);
            }
        }
        if !digits.frac.is_empty() || digits.trailing_zeros > 0 {
            push_latin1_as_utf8(out, &mut n, s.decimal);
            if !digits.frac.is_empty() {
                out[n..n + digits.frac.len()].copy_from_slice(digits.frac);
                n += digits.frac.len();
            }
            if digits.trailing_zeros > 0 {
                out[n..n + digits.trailing_zeros].fill(b'0');
                n += digits.trailing_zeros;
            }
        }
    }
    if !affix.suffix.is_empty() {
        out[n..n + affix.suffix.len()].copy_from_slice(affix.suffix);
        n += affix.suffix.len();
    }
    Some((n, affix.latin1))
}

#[cfg(test)]
mod tests {
    use fixed_decimal::Sign;

    use super::*;
    use crate::digits::unpolled;
    use crate::number_format::{
        COMPACT_DISPLAYS, CURRENCY_DISPLAYS, decimal_defaults, partition_numeric,
    };
    use crate::options::index_of;
    use crate::tag;

    /// Formats `x` via `PlainPlan` into a Rust `String` without needing a JS `Cx`.
    fn plan_format_f64(plan: &PlainPlan, x: f64) -> Option<String> {
        if !x.is_finite() {
            return None;
        }
        let negative = x.is_sign_negative();
        let abs = x.abs();
        let int_val = abs as u64;
        let mut out = [0u8; ROOM];
        let (n, latin1) = if (int_val as f64) == abs && int_val < 1_000_000_000_000_000 {
            let mut ibuf = [0u8; 20];
            let digits = u64_to_ascii(int_val, &mut ibuf);
            plan.format_digits_into(digits, negative, &mut out)?
        } else {
            let text = abs.to_string();
            plan.format_digits_into(text.as_bytes(), negative, &mut out)?
        };
        if latin1 {
            Some(out[..n].iter().map(|&b| char::from(b)).collect())
        } else {
            core::str::from_utf8(&out[..n]).ok().map(str::to_string)
        }
    }

    /// Reference output via `partition_numeric` + `decimal::join`.
    fn reference_format_f64(r: &Resolved, x: f64) -> String {
        let mv = if x.is_nan() {
            decimal::IntlMv::NaN
        } else if x.is_infinite() {
            if x > 0.0 {
                decimal::IntlMv::PosInf
            } else {
                decimal::IntlMv::NegInf
            }
        } else if x == 0.0 {
            let mut d = Decimal::from(0);
            if x.is_sign_negative() {
                d.sign = Sign::Negative;
            }
            decimal::IntlMv::Finite(d)
        } else {
            let text = x.to_string();
            decimal::IntlMv::Finite(decimal::decimal_from_literal(&text).expect("finite literal"))
        };
        unpolled(|w| {
            let parts = partition_numeric(r, &mv, w.text_sink())?;
            decimal::join(&parts, w)
        })
    }

    const EDGE_NUMBERS: &[f64] = &[
        0.0,
        -0.0,
        0.004,
        0.005,
        0.1,
        0.14,
        0.145,
        0.999,
        0.9999,
        1.0,
        1.5,
        -1.5,
        999.0,
        999.4,
        999.5,
        999.9,
        1000.0,
        1200.0,
        1234.56,
        2000.0,
        5000.0,
        9999.0,
        9999.9,
        21000.0,
        999_499.0,
        999_500.0,
        999_999.0,
        1_000_000.0,
        1_050_000.0,
        1_234_567.89,
        999_999_999.0,
        -1_234_567.89,
        1e12,
        1e15,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];

    const LOCALES: &[&str] = &[
        "en-US", "de-DE", "fr-FR", "ja-JP", "ar-EG", "hi-IN", "es-ES", "pl-PL", "ru-RU", "nl-NL",
        "tr-TR", "de-CH", "en-IN", "it-IT", "pt-PT",
    ];

    fn assert_matches_reference(r: &Resolved, expect_plan: bool, require_hit_all: bool) {
        let data_locale = tag::remove_unicode_extension(&r.locale);
        let plan = PlainPlan::build(r, &data_locale);
        if expect_plan {
            assert!(
                plan.is_some(),
                "expected PlainPlan for locale={} style={} notation={}",
                r.locale,
                STYLES[r.style as usize],
                NOTATIONS[r.notation as usize]
            );
        }
        let Some(plan) = plan else {
            return;
        };
        let is_compact = NOTATIONS[r.notation as usize] == "compact";
        for &x in EDGE_NUMBERS {
            let got = plan_format_f64(&plan, x);
            if !x.is_finite() {
                assert_eq!(got, None, "non-finite {x} should fall back");
                continue;
            }
            if require_hit_all && (!is_compact || x == 0.0 || x.abs() >= 1.0) {
                assert!(
                    got.is_some(),
                    "expected PlainPlan hit for locale={} style={} notation={} x={x:?}",
                    r.locale,
                    STYLES[r.style as usize],
                    NOTATIONS[r.notation as usize],
                );
            }
            if let Some(fast) = got {
                let want = reference_format_f64(r, x);
                assert_eq!(
                    fast, want,
                    "mismatch for locale={} style={} notation={} cur={:?} x={x:?}",
                    r.locale, STYLES[r.style as usize], NOTATIONS[r.notation as usize], r.currency,
                );
            }
        }
    }

    #[test]
    fn plain_plan_decimal_matches_reference() {
        for &locale in LOCALES {
            let nu = decimal::default_numbering_system(locale);
            for grouping in [
                Grouping::Auto,
                Grouping::Always,
                Grouping::Min2,
                Grouping::Never,
            ] {
                for (min_f, max_f) in [(0, 3), (0, 0), (2, 2), (2, 5), (0, 20)] {
                    let mut r = decimal_defaults(locale, &nu);
                    r.grouping = grouping;
                    r.digits.minimum_fraction_digits = min_f;
                    r.digits.maximum_fraction_digits = max_f;
                    let expect = matches!(locale, "en-US" | "de-DE" | "ja-JP" | "es-ES");
                    assert_matches_reference(&r, expect, true);
                }
            }
        }
    }

    #[test]
    fn plain_plan_currency_matches_reference() {
        let currencies = ["USD", "EUR", "JPY", "BHD", "CHF", "PTE"];
        for &locale in LOCALES {
            let nu = decimal::default_numbering_system(locale);
            for &code in &currencies {
                let cdigits = currency::currency_digits(code);
                for &display in &["symbol", "narrowSymbol", "code"] {
                    for &sign in &["standard", "accounting"] {
                        let mut r = decimal_defaults(locale, &nu);
                        r.style = index_of(&STYLES, &"currency");
                        r.currency = Some(code.to_string());
                        r.currency_display = index_of(&CURRENCY_DISPLAYS, &display);
                        r.currency_sign = index_of(&CURRENCY_SIGNS, &sign);
                        r.digits.minimum_fraction_digits = cdigits;
                        r.digits.maximum_fraction_digits = cdigits;
                        let expect = matches!(locale, "en-US" | "de-DE" | "nl-NL" | "ja-JP");
                        assert_matches_reference(&r, expect, true);
                    }
                }
            }
        }
    }

    #[test]
    fn plain_plan_percent_matches_reference() {
        for &locale in LOCALES {
            let nu = decimal::default_numbering_system(locale);
            for (min_f, max_f) in [(0, 0), (0, 2), (2, 2), (1, 4)] {
                let mut r = decimal_defaults(locale, &nu);
                r.style = index_of(&STYLES, &"percent");
                r.digits.minimum_fraction_digits = min_f;
                r.digits.maximum_fraction_digits = max_f;
                let expect = matches!(locale, "en-US" | "de-DE" | "tr-TR" | "es-ES");
                assert_matches_reference(&r, expect, true);
            }
        }
    }

    #[test]
    fn plain_plan_compact_matches_reference() {
        for &locale in LOCALES {
            let nu = decimal::default_numbering_system(locale);
            for &display in &["short", "long"] {
                // Default compact (MorePrecision: 0..0 frac, 1..2 sig, min2 grouping).
                let mut r = decimal_defaults(locale, &nu);
                r.notation = index_of(&NOTATIONS, &"compact");
                r.compact_display = index_of(&COMPACT_DISPLAYS, &display);
                r.grouping = Grouping::Min2;
                r.digits.minimum_fraction_digits = 0;
                r.digits.maximum_fraction_digits = 0;
                r.digits.minimum_significant_digits = 1;
                r.digits.maximum_significant_digits = 2;
                r.digits.rounding_type = RoundingType::MorePrecision;
                let expect = matches!(locale, "en-US" | "de-DE" | "ja-JP" | "ru-RU" | "pl-PL");
                let require_hit = matches!(locale, "en-US" | "de-DE" | "ja-JP");
                assert_matches_reference(&r, expect, require_hit);

                // FractionDigits compact (e.g. minimumFractionDigits: 1, maximumFractionDigits: 2).
                let mut rf = r.clone();
                rf.digits.minimum_fraction_digits = 1;
                rf.digits.maximum_fraction_digits = 2;
                rf.digits.rounding_type = RoundingType::FractionDigits;
                assert_matches_reference(&rf, expect, require_hit);

                // SignificantDigits compact (e.g. minimumSignificantDigits: 2, maximumSignificantDigits: 3).
                let mut rs = r.clone();
                rs.digits.minimum_significant_digits = 2;
                rs.digits.maximum_significant_digits = 3;
                rs.digits.rounding_type = RoundingType::SignificantDigits;
                assert_matches_reference(&rs, expect, require_hit);
            }
        }
    }

    #[test]
    fn plain_plan_hits_target_benchmarks() {
        // Verify our 4 benchmark configurations build a PlainPlan and hit the fast path
        // (returning Some) with exact match to reference.
        let mut usd = decimal_defaults("en-US", "latn");
        usd.style = index_of(&STYLES, &"currency");
        usd.currency = Some("USD".to_string());
        usd.digits.minimum_fraction_digits = 2;
        usd.digits.maximum_fraction_digits = 2;
        let usd_plan = PlainPlan::build(&usd, "en-US").expect("en-US USD plan");
        assert_eq!(
            plan_format_f64(&usd_plan, 1234.56).as_deref(),
            Some("$1,234.56")
        );
        assert_eq!(
            plan_format_f64(&usd_plan, -1234.56).as_deref(),
            Some("-$1,234.56")
        );

        let mut pct_de = decimal_defaults("de-DE", "latn");
        pct_de.style = index_of(&STYLES, &"percent");
        pct_de.digits.minimum_fraction_digits = 0;
        pct_de.digits.maximum_fraction_digits = 0;
        let pct_plan = PlainPlan::build(&pct_de, "de-DE").expect("de-DE percent plan");
        assert_eq!(
            plan_format_f64(&pct_plan, 0.75).as_deref(),
            Some("75\u{a0}%")
        );
        assert_eq!(
            plan_format_f64(&pct_plan, -0.5).as_deref(),
            Some("-50\u{a0}%")
        );

        let mut cmp = decimal_defaults("en-US", "latn");
        cmp.notation = index_of(&NOTATIONS, &"compact");
        cmp.grouping = Grouping::Min2;
        cmp.digits.minimum_fraction_digits = 0;
        cmp.digits.maximum_fraction_digits = 0;
        cmp.digits.minimum_significant_digits = 1;
        cmp.digits.maximum_significant_digits = 2;
        cmp.digits.rounding_type = RoundingType::MorePrecision;
        let cmp_plan = PlainPlan::build(&cmp, "en-US").expect("en-US compact plan");
        assert_eq!(
            plan_format_f64(&cmp_plan, 1_234_567.89).as_deref(),
            Some("1.2M")
        );
        assert_eq!(plan_format_f64(&cmp_plan, 999_999.0).as_deref(), Some("1M"));
        assert_eq!(plan_format_f64(&cmp_plan, 999.9).as_deref(), Some("1K"));
        assert_eq!(plan_format_f64(&cmp_plan, -0.0).as_deref(), Some("-0"));
    }
}
