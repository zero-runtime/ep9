//! The common number format in one pass over the digits: `(1234.5).toLocaleString()`.
//!
//! ```text
//!  style decimal, notation standard, digits 0-9, fraction digits, half away from zero, sign auto,
//!  one-byte separators, a finite Number whose text has no exponent
//!     -> the digits of Number::toString, rounded in place, with the separators between them
//!  anything else -> the parts (`decimal::partition`), which give the same text for these formats too
//!     (`tests/number_format.rs`, `same_text_as_the_parts`)
//! ```

use ep9_vm::{Cx, FlatStr, JsResult, JsStr, Local};

use super::decimal::{self, Grouping, SignDisplay};
use super::{NOTATIONS, Resolved, STYLES};
use crate::digits::{RoundingMode, RoundingType};

/// The symbols of a locale with one-byte separators, `-` before a negative number and nothing after it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Symbols {
    /// The group separator (U+0000 to U+00FF).
    pub group: u8,
    /// The decimal separator.
    pub decimal: u8,
    /// The digits of the last group, of each other group, and the locale's least digits before a separator.
    pub sizes: [u8; 3],
}

/// The most fraction digits of this path.
const MOST: usize = 20;
/// The room for a text: a sign, 21 integer digits with a separator behind each, a separator, the fraction.
const ROOM: usize = 1 + 2 * 21 + 1 + MOST;

fn symbols_of(r: &Resolved) -> Option<Symbols> {
    // (a locale with an extension takes the parts)
    if r.locale.is_empty() || r.locale.contains("-u-") {
        return None;
    }
    decimal::one_pass_symbols(&r.format(&r.locale))
}

/// FormatNumeric ( `r`, `x` ) (§16.5.5) for the formats of the module docs; `None` for another one. GC point.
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
    let digits = cx.to_string(Local::number(x))?;
    let digits: Local<'s, FlatStr> = cx.flatten(digits)?;
    let mut out = [0; ROOM];
    let n = {
        let JsStr::Latin1(digits) = cx.json_units(digits) else {
            return Ok(None);
        };
        let digits = digits.strip_prefix(b"-").unwrap_or(digits);
        let fraction = (d.minimum_fraction_digits, d.maximum_fraction_digits);
        // (the sign of -0 shows)
        let Some(n) = put(
            digits,
            x.is_sign_negative(),
            fraction,
            r.grouping,
            s,
            &mut out,
        ) else {
            return Ok(None);
        };
        n
    };
    Ok(Some(cx.new_string_latin1(&out[..n])?.value()))
}

/// Writes the number with the decimal text `digits` (no sign) and gives the length. `None`: an exponent.
fn put(
    digits: &[u8],
    negative: bool,
    (least, most): (u8, u8),
    grouping: Grouping,
    s: Symbols,
    out: &mut [u8; ROOM],
) -> Option<usize> {
    let (least, most) = (usize::from(least), usize::from(most));
    let point = digits.iter().position(|&b| b == b'.');
    let (int, fraction) = match point {
        Some(p) => (&digits[..p], &digits[p + 1..]),
        None => (digits, &digits[..0]),
    };
    if int.len() > 21 || !int.iter().chain(fraction).all(u8::is_ascii_digit) {
        return None;
    }
    // The digits that stay, with a 0 before them for a carry.
    let mut kept = [b'0'; 1 + 21 + MOST];
    let shown = fraction.len().min(most);
    let mut end = 1 + int.len() + shown;
    kept[1..=int.len()].copy_from_slice(int);
    kept[1 + int.len()..end].copy_from_slice(&fraction[..shown]);
    if fraction.get(most).is_some_and(|&b| b >= b'5') {
        let mut at = end - 1;
        while kept[at] == b'9' {
            kept[at] = b'0';
            at -= 1;
        }
        kept[at] += 1;
    }
    // The zeros at the end of the fraction go away, down to `least` digits.
    while end > 1 + int.len() + least && kept[end - 1] == b'0' {
        end -= 1;
    }
    let from = usize::from(kept[0] == b'0');
    let whole = 1 + int.len() - from;
    let mut n = 0;
    let mut push = |b: u8| {
        out[n] = b;
        n += 1;
    };
    if negative {
        push(b'-');
    }
    let upper = whole as i64 - 1;
    let [primary, secondary, min] = s.sizes;
    for (i, &b) in kept[from..=int.len()].iter().enumerate() {
        push(b);
        if decimal::group_after(upper, upper - i as i64, grouping, primary, secondary, min) {
            push(s.group);
        }
    }
    let have = end - 1 - int.len();
    if have.max(least) > 0 {
        push(s.decimal);
        kept[1 + int.len()..end].iter().for_each(|&b| push(b));
        (have..least).for_each(|_| push(b'0'));
    }
    Some(n)
}
