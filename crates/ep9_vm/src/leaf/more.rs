//! Leaf forms of the String, Number, Boolean, Math, Object, Array and Date functions that programs call most
//! (lane builtin-map; the rules are those of `leaf.rs`).
//!
//! ```text
//! String    trim, trimStart, trimEnd, isWellFormed, toString, valueOf       no argument
//!           at, concat, repeat                                              1
//!           startsWith, endsWith, includes, indexOf, lastIndexOf, slice, substring, substr, padStart, padEnd
//!                                                                           any count ([`ANY`])
//! Number    valueOf 0; isInteger, isSafeInteger, isFinite, isNaN 1; parseFloat 1; toString, parseInt any
//! Math      the functions of one number, pow, atan2 and hypot of two
//! Object    is, hasOwn, assign 2; getPrototypeOf, keys, values, entries, getOwnPropertyNames and
//!           getOwnPropertySymbols 1
//! Array     at, indexOf, includes 1
//! Date      getTime, valueOf, and the fields ([`DateField`])
//! DataView  get<Type> any; set<Type> any count, as a list ([`LIST`])
//! getters   RegExp flags; length, byteLength, byteOffset and buffer of a TypedArray and a DataView;
//!           byteLength and detached of an ArrayBuffer; description of a Symbol
//! ```
//!
//! The embedder writes more forms itself, on the ABI: [`Short`] and [`ShortList`].
//!
//! A form takes the usual types and gives back all others: a receiver of another type, an argument that
//! would be converted, a text that is so long that its loop needs a poll.

use core::marker::PhantomData;

use super::{
    DECLINE, Leaf, boolean, char_string, flat_form, int32_bits, int32_of, is_int32, number,
    plain_array, publish, string_of,
};
use crate::abi;
use crate::array_buffer as ab;
use crate::atoms::Atom;
use crate::conv::as_number;
use crate::frame::{FALSE, NULL, TRUE, UNDEFINED};
use crate::interp::Cx;
use crate::kinds::{self, is_object, is_string};
use crate::string::{self, Dir, JsStr, steps};
use crate::{numconv, object, property, symbol, typed_array};

// ---- more argument counts, and forms on the ABI ------------------------------------------------

/// The key of a form for each argument count of a short call (0, 1 or 2): a missing argument is undefined
/// for its function, and the function reads no argument past the second. The call takes it as a GC form.
pub(crate) const ANY: u8 = 0x40;
const _: () = assert!(ANY > super::key(2) && ANY & super::GC_BIT == 0 && ANY < super::NEW - 1);

/// A form that the embedder writes with the functions of [`abi::Cx`], under the rules of `leaf.rs`: the
/// result of the builtin, or `None` before anything changes that JS can see. It runs no JS, throws nothing
/// and polls nowhere (`Cx::has_units` tells if a function with interrupt units takes them with no poll).
pub trait Short {
    /// The result for the receiver and the first two arguments (undefined if missing).
    fn answer<'s>(
        cx: &mut abi::Cx<'s>,
        this: abi::Local<'s>,
        a: abi::Local<'s>,
        b: abi::Local<'s>,
    ) -> Option<abi::Local<'s>>;
}

fn short<F: Short>(cx: &mut Cx, this: u64, a: u64, b: u64) -> u64 {
    let local = abi::Local::from_bits;
    F::answer(&mut abi::Cx::new(cx), local(this), local(a), local(b)).map_or(DECLINE, |v| v.bits())
}

/// The key of a form that takes its arguments as a list, for any count of them: the second parameter of its
/// function is the address of the first one, and the third their count ([`with_list`]).
pub(crate) const LIST: u8 = 0x41;
const _: () = assert!(LIST == ANY + 1 && LIST < super::NEW - 1);

/// The most arguments of a [`ShortList`] form.
pub(crate) const MOST_LISTED: usize = 8;

/// A form as [`Short`] that also receives the function's closure data (`Cx::closure_data`).
pub(crate) trait ShortData {
    /// The result for the closure data, the receiver, and the first two arguments (undefined past
    /// the form's argument count).
    fn answer<'s>(
        cx: &mut abi::Cx<'s>,
        data: abi::Local<'s>,
        this: abi::Local<'s>,
        a: abi::Local<'s>,
        b: abi::Local<'s>,
    ) -> Option<abi::Local<'s>>;
}

fn short_data_0<F: ShortData>(cx: &mut Cx, this: u64, data: u64, _: u64) -> u64 {
    let local = abi::Local::from_bits;
    F::answer(
        &mut abi::Cx::new(cx),
        local(data),
        local(this),
        local(UNDEFINED),
        local(UNDEFINED),
    )
    .map_or(DECLINE, |v| v.bits())
}

fn short_data_1<F: ShortData>(cx: &mut Cx, this: u64, a: u64, data: u64) -> u64 {
    let local = abi::Local::from_bits;
    F::answer(
        &mut abi::Cx::new(cx),
        local(data),
        local(this),
        local(a),
        local(UNDEFINED),
    )
    .map_or(DECLINE, |v| v.bits())
}

fn short_data_2<F: ShortData>(cx: &mut Cx, this: u64, pair: u64, data: u64) -> u64 {
    // SAFETY: every caller of a `DATA2` form passes the exposed pointer to a stack `[u64; 2]` holding
    // `[arg0, arg1]`, which stays live for the duration of the call (no JS runs).
    let [a, b] = unsafe { *core::ptr::with_exposed_provenance::<[u64; 2]>(pair as usize) };
    let local = abi::Local::from_bits;
    F::answer(
        &mut abi::Cx::new(cx),
        local(data),
        local(this),
        local(a),
        local(b),
    )
    .map_or(DECLINE, |v| v.bits())
}

const _: () = {
    assert!(super::GETTER_GC != super::GETTER);
    assert!(super::GETTER_GC & !super::GC_BIT == super::GETTER);
    assert!(super::DATA1 != ANY && super::DATA1 != LIST && super::DATA1 != super::GETTER_GC);
    assert!(super::DATA2 != ANY && super::DATA2 != LIST && super::DATA2 != super::GETTER_GC);
    assert!(super::DATA1 != super::key(1) | super::GC_BIT);
    assert!(super::DATA2 != super::key(2) | super::GC_BIT);
};

/// A form as [`Short`] that reads all arguments, up to 8 of them.
pub trait ShortList {
    /// The result for the receiver and the arguments of the call.
    fn answer<'s>(
        cx: &mut abi::Cx<'s>,
        this: abi::Local<'s>,
        args: &[abi::Local<'s>],
    ) -> Option<abi::Local<'s>>;
}

fn short_list<F: ShortList>(cx: &mut Cx, this: u64, first: u64, count: u64) -> u64 {
    // SAFETY: `with_list` is the one caller of a `LIST` form: `count` Values from `first` on, which nobody
    // writes while a form runs, because it runs no JS.
    let args = unsafe { listed(first, count) };
    // (a `Local` lives in a Rust local, not in the VM stack: H20 R2)
    let mut own = [abi::Local::undefined(); MOST_LISTED];
    let Some(own) = own.get_mut(..args.len()) else {
        return DECLINE;
    };
    for (to, &v) in own.iter_mut().zip(args) {
        *to = abi::Local::from_bits(v);
    }
    let this = abi::Local::from_bits(this);
    F::answer(&mut abi::Cx::new(cx), this, own).map_or(DECLINE, |v| v.bits())
}

/// The answer of the [`LIST`] form `form` for `count` arguments from `first` on; `None` if it declines.
///
/// # Safety
/// `count` valid Values are at `first`, in ascending order, and stay as they are up to the next JS.
#[inline(always)]
pub(crate) unsafe fn with_list(
    cx: &mut Cx,
    form: super::LeafFn,
    this: u64,
    first: *const u64,
    count: u32,
) -> Option<u64> {
    let v = form(cx, this, first.expose_provenance() as u64, u64::from(count));
    (v != DECLINE).then_some(v)
}

/// The arguments of a [`LIST`] form of this file.
///
/// # Safety
/// As [`with_list`], which is the caller of the form.
#[inline(always)]
unsafe fn listed<'a>(first: u64, count: u64) -> &'a [u64] {
    // SAFETY: caller contract.
    unsafe {
        core::slice::from_raw_parts(
            core::ptr::with_exposed_provenance(first as usize),
            count as usize,
        )
    }
}

impl Leaf {
    /// A form with the key [`LIST`].
    const fn list(f: super::LeafFn) -> Leaf {
        Leaf {
            f: Some(f),
            key: LIST,
        }
    }

    /// The form `F` for any count of arguments (the key `LIST`).
    pub const fn short_list<F: ShortList>(_: PhantomData<F>) -> Leaf {
        Leaf::list(short_list::<F>)
    }

    /// A form for 0, 1 or 2 arguments ([`ANY`]).
    const fn any(f: super::LeafFn) -> Leaf {
        Leaf {
            f: Some(f),
            key: ANY,
        }
    }

    /// The form `F` for `argc` arguments, at most 2.
    pub const fn short<F: Short>(argc: u32, _: PhantomData<F>) -> Leaf {
        assert!(argc <= 2);
        Leaf::gc(argc, short::<F>)
    }

    /// The form `F` for each argument count of a short call (the key `ANY`).
    pub const fn short_any<F: Short>(_: PhantomData<F>) -> Leaf {
        Leaf::any(short::<F>)
    }

    /// The form `F` of a getter. It allocates nothing and reads nothing of a realm; its first argument is
    /// the closure data of the getter (`Cx::closure_data`).
    pub const fn short_getter<F: Short>(_: PhantomData<F>) -> Leaf {
        Leaf::getter(short::<F>)
    }

    /// The form `F` of a getter that may allocate in the current realm, with the caller's frame
    /// published. Its first argument is the closure data of the getter (`Cx::closure_data`).
    pub(crate) const fn short_getter_gc<F: Short>(_: PhantomData<F>) -> Leaf {
        Leaf::getter_gc(short::<F>)
    }

    /// The form `F` for `argc` arguments (at most 2) that also receives the function's closure data.
    pub(crate) const fn short_data<F: ShortData>(argc: u32, _: PhantomData<F>) -> Leaf {
        match argc {
            0 => Leaf::gc(0, short_data_0::<F>),
            1 => Leaf {
                f: Some(short_data_1::<F>),
                key: super::DATA1,
            },
            2 => Leaf {
                f: Some(short_data_2::<F>),
                key: super::DATA2,
            },
            _ => panic!("short_data takes at most 2 arguments"),
        }
    }
}

// ---- String (§22.1.3) ------------------------------------------------------------------------

/// The flat form of the string `s`. A GC point only for a rope, which then keeps the flat form.
#[inline(always)]
fn flat(cx: &mut Cx, s: u64) -> u64 {
    if string::is_flat(s) {
        s
    } else {
        flat_form(cx, s)
    }
}

/// trim, trimStart and trimEnd: `s` itself when there is nothing to cut.
#[inline(always)]
fn trimmed<const START: bool, const END: bool>(cx: &mut Cx, s: u64) -> u64 {
    if !is_string(s) {
        return DECLINE;
    }
    let text = flat(cx, s);
    let (from, to) = steps::trim_range(string::view(cx, text), START, END);
    if to - from == string::str_len(s) {
        return s;
    }
    part(cx, text, from, to)
}

/// The units `from..to` of `s`.
fn part(cx: &Cx, s: u64, from: usize, to: usize) -> u64 {
    if from >= to {
        return cx.rt().atom(Atom::Empty);
    }
    publish(cx);
    string::substring(cx.rt(), s, from, to)
}

fn trim(cx: &mut Cx, s: u64, _: u64, _: u64) -> u64 {
    trimmed::<true, true>(cx, s)
}

fn trim_start(cx: &mut Cx, s: u64, _: u64, _: u64) -> u64 {
    trimmed::<true, false>(cx, s)
}

fn trim_end(cx: &mut Cx, s: u64, _: u64, _: u64) -> u64 {
    trimmed::<false, true>(cx, s)
}

fn is_well_formed(cx: &mut Cx, s: u64, _: u64, _: u64) -> u64 {
    if !is_string(s) {
        return DECLINE;
    }
    let text = flat(cx, s);
    boolean(steps::is_well_formed(string::view(cx, text)))
}

/// toString and valueOf of a String value.
fn string_value(_: &mut Cx, s: u64, _: u64, _: u64) -> u64 {
    if is_string(s) { s } else { DECLINE }
}

/// The index `i` in 0..=`n`, or `missing` for undefined.
#[inline(always)]
fn place(i: u64, n: usize, missing: usize) -> Option<usize> {
    if is_int32(i) {
        return Some(usize::try_from(int32_of(i)).unwrap_or(0).min(n));
    }
    (i == UNDEFINED).then_some(missing)
}

fn starts_with(cx: &mut Cx, s: u64, part: u64, from: u64) -> u64 {
    if !is_string(s) || !is_string(part) {
        return DECLINE;
    }
    let Some(from) = place(from, string::str_len(s), 0) else {
        return DECLINE;
    };
    // GC points for ropes: the two are in registers of the caller's frame.
    let (s, part) = (flat(cx, s), flat(cx, part));
    boolean(from + string::str_len(part) <= string::str_len(s) && steps::has_at(s, from, part))
}

fn ends_with(cx: &mut Cx, s: u64, part: u64, end: u64) -> u64 {
    if !is_string(s) || !is_string(part) {
        return DECLINE;
    }
    let n = string::str_len(s);
    let Some(end) = place(end, n, n) else {
        return DECLINE;
    };
    let (s, part) = (flat(cx, s), flat(cx, part));
    let at = end.checked_sub(string::str_len(part));
    boolean(at.is_some_and(|at| steps::has_at(s, at, part)))
}

/// The first (last) index of `part` in `s` from the index `pos` on, `Some(None)` for none; `None`: the
/// builtin's (its search polls).
#[inline(always)]
fn index(cx: &mut Cx, s: u64, part: u64, pos: u64, dir: Dir) -> Option<Option<usize>> {
    if !is_string(s) || !is_string(part) {
        return None;
    }
    let (n, m) = (string::str_len(s), string::str_len(part));
    if !steps::is_short_search(n, m) || cx.budget <= steps::MOST_UNITS {
        return None;
    }
    let forward = matches!(dir, Dir::Forward);
    let from = place(pos, n, if forward { 0 } else { n })?;
    let Some(last) = n.checked_sub(m) else {
        return Some(None);
    };
    if m == 0 {
        return Some(Some(from));
    }
    if forward && from > last {
        return Some(None);
    }
    let from = from.min(last);
    let (s, part) = (flat(cx, s), flat(cx, part));
    Some(steps::find(dir, s, part, from, &mut cx.budget))
}

fn index_value(i: Option<Option<usize>>) -> u64 {
    match i {
        // A string index fits an int32.
        Some(i) => int32_bits(i.map_or(-1, |i| i as i32)),
        None => DECLINE,
    }
}

fn index_of(cx: &mut Cx, s: u64, part: u64, from: u64) -> u64 {
    index_value(index(cx, s, part, from, Dir::Forward))
}

fn last_index_of(cx: &mut Cx, s: u64, part: u64, from: u64) -> u64 {
    index_value(index(cx, s, part, from, Dir::Backward))
}

fn includes(cx: &mut Cx, s: u64, part: u64, from: u64) -> u64 {
    index(cx, s, part, from, Dir::Forward).map_or(DECLINE, |i| boolean(i.is_some()))
}

/// `s.at(i)`.
fn at(cx: &mut Cx, s: u64, i: u64, _: u64) -> u64 {
    if !is_int32(i) || !is_string(s) {
        return DECLINE;
    }
    let (n, i) = (string::str_len(s) as i64, i64::from(int32_of(i)));
    let k = if i < 0 { n + i } else { i };
    if k < 0 || k >= n {
        return UNDEFINED;
    }
    let s = flat(cx, s);
    match string::view(cx, s) {
        JsStr::Latin1(text) => char_string(cx, u16::from(text[k as usize])),
        JsStr::Utf16(text) => char_string(cx, text[k as usize]),
    }
}

/// `s.concat(t)` is `s + t`.
fn concat(cx: &mut Cx, s: u64, t: u64, _: u64) -> u64 {
    if !is_string(s) || !is_string(t) {
        return DECLINE;
    }
    publish(cx);
    // Too long: the RangeError of the builtin.
    string::concat(cx.rt(), s, t).unwrap_or(DECLINE)
}

fn repeat(cx: &mut Cx, s: u64, n: u64, _: u64) -> u64 {
    if !is_string(s) || !is_int32(n) || int32_of(n) < 0 {
        return DECLINE;
    }
    let (len, n) = (string::str_len(s), int32_of(n) as usize);
    if len == 0 || n == 0 {
        return cx.rt().atom(Atom::Empty);
    }
    if n > string::MAX_STRING_LENGTH / len {
        return DECLINE;
    }
    publish(cx);
    steps::repeat(cx.rt(), s, n)
}

/// The two arguments of slice, substring and substr (§7.1.5 ToIntegerOrInfinity of a Number; undefined: 0, and
/// the length), and the length of the string `s`.
#[inline(always)]
fn range(s: u64, a: u64, b: u64) -> Option<(i64, i64, i64)> {
    if !is_string(s) {
        return None;
    }
    let n = string::str_len(s) as i64;
    let int = |v: u64, missing: i64| {
        if is_int32(v) {
            Some(i64::from(int32_of(v)))
        } else if v == UNDEFINED {
            Some(missing)
        } else {
            // (NaN gives 0, and what is too large the last i64: past each length)
            as_number(v).map(|x| x as i64)
        }
    };
    Some((int(a, 0)?, int(b, n)?, n))
}

/// A negative index counts from the end `n`; the result is in 0..=n.
#[inline(always)]
fn relative(i: i64, n: i64) -> i64 {
    if i < 0 { (n + i).max(0) } else { i.min(n) }
}

fn slice(cx: &mut Cx, s: u64, a: u64, b: u64) -> u64 {
    let Some((a, b, n)) = range(s, a, b) else {
        return DECLINE;
    };
    part(cx, s, relative(a, n) as usize, relative(b, n) as usize)
}

fn substring(cx: &mut Cx, s: u64, a: u64, b: u64) -> u64 {
    let Some((a, b, n)) = range(s, a, b) else {
        return DECLINE;
    };
    let (a, b) = (a.clamp(0, n), b.clamp(0, n));
    part(cx, s, a.min(b) as usize, a.max(b) as usize)
}

fn substr(cx: &mut Cx, s: u64, a: u64, b: u64) -> u64 {
    let Some((a, b, n)) = range(s, a, b) else {
        return DECLINE;
    };
    let from = relative(a, n);
    part(cx, s, from as usize, (from + b.clamp(0, n)).min(n) as usize)
}

/// padStart and padEnd with a text (or undefined) to fill with.
#[inline(always)]
fn pad(cx: &mut Cx, s: u64, to: u64, fill: u64, at_start: bool) -> u64 {
    if !is_string(s) || !is_int32(to) || !(is_string(fill) || fill == UNDEFINED) {
        return DECLINE;
    }
    let to = i64::from(int32_of(to));
    if to <= string::str_len(s) as i64 || (is_string(fill) && string::str_len(fill) == 0) {
        return s;
    }
    if to > string::MAX_STRING_LENGTH as i64 {
        return DECLINE;
    }
    publish(cx);
    let fill = is_string(fill).then(|| string::flatten(cx, fill));
    steps::pad(cx.rt(), s, to as usize, fill, at_start)
}

fn pad_start(cx: &mut Cx, s: u64, to: u64, fill: u64) -> u64 {
    pad(cx, s, to, fill, true)
}

fn pad_end(cx: &mut Cx, s: u64, to: u64, fill: u64) -> u64 {
    pad(cx, s, to, fill, false)
}

// ---- Number, Boolean (§21.1, §20.3), parseInt, parseFloat (§19.2) --------------------------------

/// toString ( \[ radix \] ) of a Number value: base 10, or an int32 in another base.
fn number_to_string(cx: &mut Cx, x: u64, radix: u64, _: u64) -> u64 {
    if as_number(x).is_none() {
        return DECLINE;
    }
    if radix == UNDEFINED || radix == int32_bits(10) {
        return string_of(cx, UNDEFINED, x, UNDEFINED);
    }
    if !is_int32(x) || !is_int32(radix) || !(2..=36).contains(&int32_of(radix)) {
        return DECLINE;
    }
    let (n, radix) = (int32_of(x), int32_of(radix) as u32);
    // The most units: 32 digits in base 2, and the sign.
    let mut text = [0u8; 33];
    let mut at = text.len();
    let mut rest = n.unsigned_abs();
    let mut put = |digit: u32| {
        at -= 1;
        text[at] = b"0123456789abcdefghijklmnopqrstuvwxyz"[digit as usize];
    };
    if radix.is_power_of_two() {
        let bits = radix.trailing_zeros();
        loop {
            put(rest & (radix - 1));
            rest >>= bits;
            if rest == 0 {
                break;
            }
        }
    } else {
        loop {
            put(rest % radix);
            rest /= radix;
            if rest == 0 {
                break;
            }
        }
    }
    if n < 0 {
        at -= 1;
        text[at] = b'-';
    }
    if at + 1 == text.len() {
        return char_string(cx, u16::from(text[at]));
    }
    publish(cx);
    string::new_string_latin1(cx.rt(), &text[at..])
}

fn number_value(_: &mut Cx, x: u64, _: u64, _: u64) -> u64 {
    if as_number(x).is_some() { x } else { DECLINE }
}

fn boolean_to_string(cx: &mut Cx, b: u64, _: u64, _: u64) -> u64 {
    match b {
        TRUE => cx.rt().atom(Atom::True),
        FALSE => cx.rt().atom(Atom::False),
        _ => DECLINE,
    }
}

fn boolean_value(_: &mut Cx, b: u64, _: u64, _: u64) -> u64 {
    if b == TRUE || b == FALSE { b } else { DECLINE }
}

/// 2^53: a double from there on is an integer, and below it fits an i64.
const TWO_53: f64 = 9_007_199_254_740_992.0;

/// The Number statics do not convert: false for another type.
fn is_integer(_: &mut Cx, _: u64, x: u64, _: u64) -> u64 {
    boolean(
        is_int32(x)
            || as_number(x)
                .is_some_and(|x| x.is_finite() && (x.abs() >= TWO_53 || (x as i64) as f64 == x)),
    )
}

fn is_safe_integer(_: &mut Cx, _: u64, x: u64, _: u64) -> u64 {
    boolean(is_int32(x) || as_number(x).is_some_and(|x| x.abs() < TWO_53 && (x as i64) as f64 == x))
}

fn number_is_finite(_: &mut Cx, _: u64, x: u64, _: u64) -> u64 {
    boolean(as_number(x).is_some_and(f64::is_finite))
}

fn number_is_nan(_: &mut Cx, _: u64, x: u64, _: u64) -> u64 {
    boolean(as_number(x).is_some_and(f64::is_nan))
}

/// The global functions convert their argument: only a Number here.
fn is_finite(_: &mut Cx, _: u64, x: u64, _: u64) -> u64 {
    as_number(x).map_or(DECLINE, |x| boolean(x.is_finite()))
}

fn is_nan(_: &mut Cx, _: u64, x: u64, _: u64) -> u64 {
    as_number(x).map_or(DECLINE, |x| boolean(x.is_nan()))
}

/// parseInt ( text, radix ), and of a number with the radix 10 or none.
fn parse_int(cx: &mut Cx, _: u64, s: u64, radix: u64) -> u64 {
    let radix = match radix {
        UNDEFINED => 0,
        _ if is_int32(radix) && matches!(int32_of(radix), 0 | 2..=36) => int32_of(radix) as u32,
        _ => return DECLINE,
    };
    let is_ten = matches!(radix, 0 | 10);
    if is_int32(s) && is_ten {
        return s;
    }
    if let Some(x) = as_number(s).filter(|_| is_ten) {
        // The integer part of the text of `x` is that of `x` (the builtin has the proof, and takes the rest).
        let there = (1.0..9_007_199_254_740_992.0).contains(&x.abs());
        return if there {
            number((x as i64) as f64)
        } else {
            DECLINE
        };
    }
    if !is_string(s) || !string::is_flat(s) {
        return DECLINE;
    }
    match string::view(cx, s) {
        JsStr::Latin1(text) => numconv::int_prefix(text, radix).map_or(DECLINE, number),
        JsStr::Utf16(_) => DECLINE,
    }
}

fn parse_float(cx: &mut Cx, _: u64, s: u64, _: u64) -> u64 {
    if is_int32(s) {
        return s;
    }
    if !is_string(s) || !string::is_flat(s) {
        return DECLINE;
    }
    match string::view(cx, s) {
        JsStr::Latin1(text) => numconv::parse_float(text).map_or(DECLINE, number),
        JsStr::Utf16(_) => DECLINE,
    }
}

// ---- Math (§21.3.2) ------------------------------------------------------------------------------

/// The forms of the functions of one Number, by the function of the builtin.
macro_rules! math {
    ($($name:ident => $f:path;)*) => {$(
        fn $name(_: &mut Cx, _: u64, x: u64, _: u64) -> u64 {
            as_number(x).map_or(DECLINE, |x| number($f(x)))
        }
    )*};
}

math! {
    sin => ep9_math::sin;
    cos => ep9_math::cos;
    tan => ep9_math::tan;
    asin => ep9_math::asin;
    acos => ep9_math::acos;
    atan => ep9_math::atan;
    sinh => ep9_math::sinh;
    cosh => ep9_math::cosh;
    tanh => ep9_math::tanh;
    asinh => ep9_math::asinh;
    acosh => ep9_math::acosh;
    atanh => ep9_math::atanh;
    exp => ep9_math::exp;
    expm1 => ep9_math::expm1;
    log => ep9_math::log;
    log1p => ep9_math::log1p;
    log2 => ep9_math::log2;
    log10 => ep9_math::log10;
    cbrt => ep9_math::cbrt;
    fround => ep9_math::fround;
}

fn clz32(_: &mut Cx, _: u64, x: u64, _: u64) -> u64 {
    as_number(x).map_or(DECLINE, |x| {
        int32_bits(ep9_value::to_uint32(x).leading_zeros() as i32)
    })
}

/// The forms of the functions of two Numbers.
#[inline(always)]
fn both(x: u64, y: u64, f: impl Fn(f64, f64) -> f64) -> u64 {
    match (as_number(x), as_number(y)) {
        (Some(x), Some(y)) => number(f(x, y)),
        _ => DECLINE,
    }
}

fn pow(_: &mut Cx, _: u64, x: u64, y: u64) -> u64 {
    both(x, y, ep9_math::pow_js)
}

fn atan2(_: &mut Cx, _: u64, y: u64, x: u64) -> u64 {
    both(y, x, ep9_math::atan2)
}

pub(super) fn hypot(_: &mut Cx, _: u64, x: u64, y: u64) -> u64 {
    both(x, y, ep9_math::hypot2_js)
}

// ---- Object (§20.1.2), Array (§23.1.3) -----------------------------------------------------------

fn object_is(_: &mut Cx, _: u64, x: u64, y: u64) -> u64 {
    boolean(property::same_value(x, y))
}

/// Object.hasOwn ( o, key ): the form of hasOwnProperty, whose receiver is `o`.
fn has_own(cx: &mut Cx, _: u64, o: u64, k: u64) -> u64 {
    super::has_own_property(cx, o, k, UNDEFINED)
}

/// Object.getPrototypeOf ( o ) of an object that is no proxy and has no hook of its own.
fn get_prototype_of(_: &mut Cx, _: u64, o: u64, _: u64) -> u64 {
    if !is_object(o) || crate::exotic::is_routed(kinds::cell_kind(o)) {
        return DECLINE;
    }
    object::proto_of(o)
}

/// `a.at(i)` of a plain Array; the builtin reads a hole.
fn array_at(_: &mut Cx, a: u64, i: u64, _: u64) -> u64 {
    if !is_int32(i) || !plain_array(a) {
        return DECLINE;
    }
    let (n, i) = (
        i64::from(object::array_len_dense(a)),
        i64::from(int32_of(i)),
    );
    let k = if i < 0 { n + i } else { i };
    if k < 0 || k >= n {
        return UNDEFINED;
    }
    object::array_get(a, k as u32).unwrap_or(DECLINE)
}

fn array_index_of(cx: &mut Cx, a: u64, v: u64, _: u64) -> u64 {
    match abi::dense::find_in_short(cx, a, v, false) {
        Some(i) => int32_bits(i.map_or(-1, |i| i as i32)),
        None => DECLINE,
    }
}

fn array_includes(cx: &mut Cx, a: u64, v: u64, _: u64) -> u64 {
    abi::dense::find_in_short(cx, a, v, true).map_or(DECLINE, |i| boolean(i.is_some()))
}

// ---- Date (§21.4.4) ------------------------------------------------------------------------------

/// A field of a Date (`getHours`, `getUTCMonth`): the embedder's function of a finite time value, for the
/// local time or for UTC. [`Leaf::date`] makes the form of its getter.
pub trait DateField {
    /// True: the time is `LocalTime(t)`.
    const LOCAL: bool;
    /// The field of the time value `t` (finite).
    fn of(t: f64) -> f64;
}

/// `[[DateValue]]` of the Date `d` (`Cx::slot` 0, as the constructor of the embedder sets it).
#[inline(always)]
fn time_value(d: u64) -> Option<f64> {
    if object::slot_class(d) != Some(abi::ObjectClass::Date.id()) {
        return None;
    }
    as_number(object::slot_get(d, 0))
}

fn date_value(_: &mut Cx, d: u64, _: u64, _: u64) -> u64 {
    time_value(d).map_or(DECLINE, number)
}

fn date_field<F: DateField>(_: &mut Cx, d: u64, _: u64, _: u64) -> u64 {
    let Some(t) = time_value(d) else {
        return DECLINE;
    };
    if t.is_nan() {
        return number(t);
    }
    let t = if F::LOCAL {
        // The table of the thread, or the platform: nothing of the heap.
        t + crate::tz_offsets::offset_ms(t, true)
    } else {
        t
    };
    number(F::of(t))
}

impl Leaf {
    /// The form of a getter of a Date field.
    pub const fn date<F: DateField>(_: PhantomData<F>) -> Leaf {
        Leaf::pure(0, date_field::<F>)
    }
}

// ---- getters -------------------------------------------------------------------------------------

/// A flag of a RegExp: bit `BIT` of `[[OriginalFlags]]`.
fn regexp_flag<const BIT: u8>(_: &mut Cx, r: u64, _: u64, _: u64) -> u64 {
    if object::slot_class(r) != Some(abi::ObjectClass::RegExp.id()) {
        return DECLINE;
    }
    let record = int32_of(object::slot_get(r, crate::regexp::slot::RECORD));
    boolean(record as u8 & (1 << BIT) != 0)
}

/// `length` of a TypedArray, also of a view that follows its buffer.
fn typed_length(cx: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    typed_array::length_of(cx.rt(), o).unwrap_or(DECLINE)
}

fn typed_byte_length(cx: &mut Cx, o: u64, _: u64, _: u64) -> u64 {
    let Some(n) = typed_array::length_of(cx.rt(), o) else {
        return DECLINE;
    };
    let size = crate::array_buffer::elem_size(typed_array::element_type(o));
    if is_int32(n)
        && let Some(bytes) = int32_of(n).checked_mul(size as i32)
    {
        return int32_bits(bytes);
    }
    as_number(n).map_or(DECLINE, |n| number(n * size as f64))
}

fn symbol_description(_: &mut Cx, s: u64, _: u64, _: u64) -> u64 {
    if kinds::is_symbol(s) {
        symbol::description(s)
    } else {
        DECLINE
    }
}

/// Object.keys, values, entries, getOwnPropertyNames and getOwnPropertySymbols of a plain object or Array with
/// a short list.
#[inline(always)]
fn own_list(cx: &mut Cx, o: u64, kind: abi::own::Part) -> u64 {
    if !is_object(o) {
        return DECLINE;
    }
    abi::own::short_list(cx, o, kind).unwrap_or(DECLINE)
}

fn object_keys(cx: &mut Cx, _: u64, o: u64, _: u64) -> u64 {
    own_list(cx, o, abi::own::Part::Keys)
}

fn object_values(cx: &mut Cx, _: u64, o: u64, _: u64) -> u64 {
    own_list(cx, o, abi::own::Part::Values)
}

fn object_entries(cx: &mut Cx, _: u64, o: u64, _: u64) -> u64 {
    own_list(cx, o, abi::own::Part::Entries)
}

fn object_names(cx: &mut Cx, _: u64, o: u64, _: u64) -> u64 {
    own_list(cx, o, abi::own::Part::Names)
}

fn object_symbols(cx: &mut Cx, _: u64, o: u64, _: u64) -> u64 {
    own_list(cx, o, abi::own::Part::Symbols)
}

/// `next` of a String Iterator.
pub(super) fn string_iterator_next(cx: &mut Cx, it: u64, _: u64, _: u64) -> u64 {
    crate::natives::string_iterator_step(cx, it).unwrap_or(DECLINE)
}

/// Object.prototype.toString ( ) of the common kinds (`abi/tag.rs`).
pub(super) fn object_to_string(cx: &mut Cx, v: u64, _: u64, _: u64) -> u64 {
    abi::tag::of(cx.rt(), v).unwrap_or(DECLINE)
}

/// Object.assign(`to`, `from`) for two shapes that came before (`abi/own.rs`), and for a source with no keys.
fn object_assign(cx: &mut Cx, _: u64, to: u64, from: u64) -> u64 {
    let done = if is_object(from) {
        is_object(to) && abi::own::assign_short(cx, to, from)
    } else {
        (from == UNDEFINED || from == NULL) && is_object(to)
    };
    if done { to } else { DECLINE }
}

// ---- DataView, ArrayBuffer and TypedArray (§25.1, §25.3, §23.2) -------------------------------------------

/// The int32 `v` as a byte index.
#[inline(always)]
fn byte_index(v: u64) -> Option<u64> {
    if is_int32(v) {
        u64::try_from(int32_of(v)).ok()
    } else {
        None
    }
}

/// `get<Type>` of one byte: a second argument changes nothing.
fn view_get_byte<const T: u8>(cx: &mut Cx, view: u64, index: u64, _: u64) -> u64 {
    let read = |i| ab::leaf_view_get::<T>(cx.rt(), view, i, true);
    byte_index(index).and_then(read).unwrap_or(DECLINE)
}

/// `get<Type>` with a boolean or nothing as its second argument. A GC point for a BigInt.
fn view_get<const T: u8>(cx: &mut Cx, view: u64, index: u64, little: u64) -> u64 {
    if little != TRUE && little != FALSE && little != UNDEFINED {
        return DECLINE;
    }
    if ab::is_bigint_elem(T) {
        publish(cx);
    }
    let read = |i| ab::leaf_view_get::<T>(cx.rt(), view, i, little == TRUE);
    byte_index(index).and_then(read).unwrap_or(DECLINE)
}

/// `set<Type>` with a value of the type, and a boolean or nothing as the third argument.
fn view_set<const T: u8>(cx: &mut Cx, view: u64, first: u64, count: u64) -> u64 {
    // SAFETY: a form with the key `LIST` (`forms!`).
    let (index, value, little) = match *unsafe { listed(first, count) } {
        [index, value] | [index, value, UNDEFINED | FALSE, ..] => (index, value, false),
        [index, value, TRUE, ..] => (index, value, true),
        _ => return DECLINE,
    };
    match byte_index(index) {
        Some(i) if ab::leaf_view_set::<T>(cx.rt(), view, i, value, little) => UNDEFINED,
        _ => DECLINE,
    }
}

/// `get DataView.prototype.byteLength`, `byteOffset` and `buffer`.
fn view_byte_length(cx: &mut Cx, view: u64, _: u64, _: u64) -> u64 {
    match ab::is_data_view(cx.rt(), view).then(|| ab::data_view_byte_length(cx.rt(), view)) {
        Some(Some(n)) => number(n as f64),
        _ => DECLINE,
    }
}

fn view_byte_offset(cx: &mut Cx, view: u64, _: u64, _: u64) -> u64 {
    match ab::is_data_view(cx.rt(), view).then(|| ab::data_view_byte_length(cx.rt(), view)) {
        Some(Some(_)) => number(ab::data_view_byte_offset(view) as f64),
        _ => DECLINE,
    }
}

fn view_buffer(cx: &mut Cx, view: u64, _: u64, _: u64) -> u64 {
    if ab::is_data_view(cx.rt(), view) {
        ab::data_view_buffer(view)
    } else {
        DECLINE
    }
}

/// `get ArrayBuffer.prototype.byteLength` and `detached`.
fn buffer_byte_length(cx: &mut Cx, buffer: u64, _: u64, _: u64) -> u64 {
    ab::plain_buffer(cx.rt(), buffer).map_or(DECLINE, |(n, _)| n)
}

fn buffer_detached(cx: &mut Cx, buffer: u64, _: u64, _: u64) -> u64 {
    ab::plain_buffer(cx.rt(), buffer).map_or(DECLINE, |(_, detached)| boolean(detached))
}

/// `get %TypedArray%.prototype.buffer` and `byteOffset`.
fn typed_buffer(_: &mut Cx, view: u64, _: u64, _: u64) -> u64 {
    if kinds::is_view(view) {
        typed_array::buffer_of(view)
    } else {
        DECLINE
    }
}

fn typed_byte_offset(cx: &mut Cx, view: u64, _: u64, _: u64) -> u64 {
    if !kinds::is_view(view) {
        return DECLINE;
    }
    if typed_array::length(cx.rt(), view).is_some() {
        typed_array::byte_offset_value(view)
    } else {
        int32_bits(0)
    }
}

/// Whether the value `f` is the getter `length`, `byteLength`, `byteOffset` or `buffer` (`which` 0 to 3) of a
/// %TypedArray%.prototype. Each realm has its own function objects; all of them run the same body.
pub(crate) fn is_view_getter(f: u64, which: usize) -> bool {
    let bodies: [super::LeafFn; 4] = [
        typed_length,
        typed_byte_length,
        typed_byte_offset,
        typed_buffer,
    ];
    kinds::is_function(f)
        && crate::object::function_info(f)
            .leaf
            .zip(bodies.get(which))
            .is_some_and(|(leaf, body)| core::ptr::fn_addr_eq(leaf, *body))
}

/// The forms of this file, by name (`leaf::forms`).
pub mod forms {
    use super::super::Leaf;

    macro_rules! forms {
        ($($name:ident = $make:ident($($args:tt)*);)*) => {
            $(pub const $name: Leaf = Leaf::$make($($args)*);)*
        };
    }

    forms! {
        STRING_TRIM = pure(0, super::trim);
        STRING_TRIM_START = pure(0, super::trim_start);
        STRING_TRIM_END = pure(0, super::trim_end);
        STRING_IS_WELL_FORMED = pure(0, super::is_well_formed);
        STRING_VALUE = pure(0, super::string_value);
        STRING_STARTS_WITH = any(super::starts_with);
        STRING_ENDS_WITH = any(super::ends_with);
        STRING_INCLUDES = any(super::includes);
        STRING_INDEX_OF = any(super::index_of);
        STRING_LAST_INDEX_OF = any(super::last_index_of);
        STRING_AT = pure(1, super::at);
        STRING_CONCAT = pure(1, super::concat);
        STRING_REPEAT = pure(1, super::repeat);
        STRING_SLICE = any(super::slice);
        STRING_SUBSTRING = any(super::substring);
        STRING_SUBSTR = any(super::substr);
        STRING_PAD_START = any(super::pad_start);
        STRING_PAD_END = any(super::pad_end);
        NUMBER_TO_STRING = any(super::number_to_string);
        NUMBER_VALUE = pure(0, super::number_value);
        NUMBER_IS_INTEGER = pure(1, super::is_integer);
        NUMBER_IS_SAFE_INTEGER = pure(1, super::is_safe_integer);
        NUMBER_IS_FINITE = pure(1, super::number_is_finite);
        NUMBER_IS_NAN = pure(1, super::number_is_nan);
        IS_FINITE = pure(1, super::is_finite);
        IS_NAN = pure(1, super::is_nan);
        PARSE_INT = any(super::parse_int);
        PARSE_FLOAT = pure(1, super::parse_float);
        BOOLEAN_TO_STRING = pure(0, super::boolean_to_string);
        BOOLEAN_VALUE = pure(0, super::boolean_value);
        MATH_SIN = pure(1, super::sin);
        MATH_COS = pure(1, super::cos);
        MATH_TAN = pure(1, super::tan);
        MATH_ASIN = pure(1, super::asin);
        MATH_ACOS = pure(1, super::acos);
        MATH_ATAN = pure(1, super::atan);
        MATH_SINH = pure(1, super::sinh);
        MATH_COSH = pure(1, super::cosh);
        MATH_TANH = pure(1, super::tanh);
        MATH_ASINH = pure(1, super::asinh);
        MATH_ACOSH = pure(1, super::acosh);
        MATH_ATANH = pure(1, super::atanh);
        MATH_EXP = pure(1, super::exp);
        MATH_EXPM1 = pure(1, super::expm1);
        MATH_LOG = pure(1, super::log);
        MATH_LOG1P = pure(1, super::log1p);
        MATH_LOG2 = pure(1, super::log2);
        MATH_LOG10 = pure(1, super::log10);
        MATH_CBRT = pure(1, super::cbrt);
        MATH_FROUND = pure(1, super::fround);
        MATH_CLZ32 = pure(1, super::clz32);
        MATH_POW = pure(2, super::pow);
        MATH_ATAN2 = pure(2, super::atan2);
        MATH_HYPOT = pure(2, super::hypot);
        OBJECT_IS = pure(2, super::object_is);
        OBJECT_HAS_OWN = pure(2, super::has_own);
        OBJECT_GET_PROTOTYPE_OF = pure(1, super::get_prototype_of);
        OBJECT_KEYS = gc(1, super::object_keys);
        OBJECT_VALUES = gc(1, super::object_values);
        OBJECT_ENTRIES = gc(1, super::object_entries);
        OBJECT_NAMES = gc(1, super::object_names);
        OBJECT_SYMBOLS = gc(1, super::object_symbols);
        OBJECT_ASSIGN = gc(2, super::object_assign);
        ARRAY_AT = pure(1, super::array_at);
        ARRAY_INDEX_OF = pure(1, super::array_index_of);
        ARRAY_INCLUDES = pure(1, super::array_includes);
        DATE_VALUE = pure(0, super::date_value);
        REGEXP_HAS_INDICES = getter(super::regexp_flag::<0>);
        REGEXP_GLOBAL = getter(super::regexp_flag::<1>);
        REGEXP_IGNORE_CASE = getter(super::regexp_flag::<2>);
        REGEXP_MULTILINE = getter(super::regexp_flag::<3>);
        REGEXP_DOT_ALL = getter(super::regexp_flag::<4>);
        REGEXP_UNICODE = getter(super::regexp_flag::<5>);
        REGEXP_UNICODE_SETS = getter(super::regexp_flag::<6>);
        REGEXP_STICKY = getter(super::regexp_flag::<7>);
        TYPED_LENGTH = getter(super::typed_length);
        TYPED_BYTE_LENGTH = getter(super::typed_byte_length);
        SYMBOL_DESCRIPTION = getter(super::symbol_description);
        TYPED_BUFFER = getter(super::typed_buffer);
        TYPED_BYTE_OFFSET = getter(super::typed_byte_offset);
        BUFFER_BYTE_LENGTH = getter(super::buffer_byte_length);
        BUFFER_DETACHED = getter(super::buffer_detached);
        VIEW_BUFFER = getter(super::view_buffer);
        VIEW_BYTE_LENGTH = getter(super::view_byte_length);
        VIEW_BYTE_OFFSET = getter(super::view_byte_offset);
        VIEW_GET_INT8 = any(super::view_get_byte::<0>);
        VIEW_GET_UINT8 = any(super::view_get_byte::<1>);
        VIEW_GET_INT16 = any(super::view_get::<3>);
        VIEW_GET_UINT16 = any(super::view_get::<4>);
        VIEW_GET_INT32 = any(super::view_get::<5>);
        VIEW_GET_UINT32 = any(super::view_get::<6>);
        VIEW_GET_BIGINT64 = any(super::view_get::<7>);
        VIEW_GET_BIGUINT64 = any(super::view_get::<8>);
        VIEW_GET_FLOAT16 = any(super::view_get::<9>);
        VIEW_GET_FLOAT32 = any(super::view_get::<10>);
        VIEW_GET_FLOAT64 = any(super::view_get::<11>);
        VIEW_SET_INT8 = list(super::view_set::<0>);
        VIEW_SET_UINT8 = list(super::view_set::<1>);
        VIEW_SET_INT16 = list(super::view_set::<3>);
        VIEW_SET_UINT16 = list(super::view_set::<4>);
        VIEW_SET_INT32 = list(super::view_set::<5>);
        VIEW_SET_UINT32 = list(super::view_set::<6>);
        VIEW_SET_BIGINT64 = list(super::view_set::<7>);
        VIEW_SET_BIGUINT64 = list(super::view_set::<8>);
        VIEW_SET_FLOAT16 = list(super::view_set::<9>);
        VIEW_SET_FLOAT32 = list(super::view_set::<10>);
        VIEW_SET_FLOAT64 = list(super::view_set::<11>);
    }
}
