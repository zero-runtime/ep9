//! The string checks and `Headers` fast paths of `lib/fetch.js` (R40 W2-1): 7 host functions over
//! plain-Rust scans of the code units of a string and direct index scans of the flat header list.
//! They follow undici 7.30.1 (node v24.22.1): `isValidHTTPToken` (lib/core/util.js),
//! `headerValueNormalize` (lib/web/fetch/headers.js), `isValidHeaderValue`
//! (lib/web/fetch/util.js), and the per-unit step of `webidl.converters.ByteString` (the first
//! unit above 0xFF).
//!
//! ```text
//!  n.headerName(s)      Wide(i) ─► i     a unit above 0xFF at i (the ByteString error)
//!                       Bad     ─► -1    empty, or a unit that is not a token char
//!                       Lower   ─► a new string: the name in lower case (ASCII)
//!                       Normal  ─► s itself (0 allocations)
//!  n.headerValue(s)     Wide(i) ─► i
//!                       Bad     ─► -1    NUL, LF or CR inside the trimmed value
//!                       Trim    ─► a new string: s without HTTP whitespace (tab, LF, CR, space)
//!                                  at its 2 ends
//!                       Normal  ─► s itself
//!  n.wideAt(s)          the index of the first unit above 0xFF, or -1 (0 allocations; a Latin-1
//!                       string has none, so it is not scanned)
//!  n.isToken(s)         true when s is a token (a method name)
//!  n.wellFormed(s)      s itself when it has no lone surrogate (0 allocations), else a new string
//!                       with U+FFFD for each (webidl's USVString; here because it is the same
//!                       kind of scan)
//!  n.headersMethods(parts)  returns { append, delete, get, has, set, forEach, keys, values,
//!                       entries, next } as non-constructor builtin closures (`Args::len()` is free:
//!                       no `CreateUnmappedArguments`). Each reads `#s` of its receiver itself
//!                       (`Cx::private_get`). The first 6 handle the common string path by scans of
//!                       the elements of the list (`Cx::dense_items`; 0 JS string allocation for
//!                       mixed-case lookup/overwrite/delete up to 64 chars) with copy-on-write
//!                       detach on mutation, and delegate non-string, missing-arg, multi-value `get`,
//!                       or invalid inputs, and a list with a hole, to the functions of `parts` with
//!                       the exact `argc`. `next` is the method of the Headers Iterator.
//!  n.copyList(list)     a copy of an even-length header list (immune to `Array.prototype` index
//!                       setters)
//! ```
//!
//! Each function flattens its string (a GC point), then reads a view of its units
//! (`Cx::json_units`); the view ends before a new string is made (the gc-lint rule). A Latin-1
//! or ASCII UTF-16 name of at most 64 chars gets its lower case in a buffer on the Rust stack.
//!
//! No JS runs on a fast path after its brand check, so what it read stays true until it writes:
//! mutators define their elements with `Cx::create_data_property_index_or_throw`, so a setter that
//! user code put on `Array.prototype` is not called. A list can have a hole when user code changed
//! `Array.prototype` before the lib made the list. JS reads a hole through the prototype chain,
//! which can run a getter: `Cx::dense_items` stops there, and the lib takes the steps.

use std::borrow::Cow;

use ep9_vm::{Args, Cx, HostFn, JsArray, JsKey, JsResult, JsStr, JsString, Local};

use super::list::{ListBuilder, sorted_list};
use super::{put_slot, slot, slots};

/// The class of a header name.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NameClass {
    /// A token with no upper-case letter: the name as it is.
    Normal,
    /// A token with an upper-case letter: its lower-case form is the name.
    Lower,
    /// Empty, or a unit that is not a token char.
    Bad,
    /// The index of the first unit above 0xFF.
    Wide(usize),
}

/// The class of a header value.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ValueClass {
    /// No HTTP whitespace at either end, and no NUL, LF or CR: the value as it is.
    Normal,
    /// The value is the units `start..end` (HTTP whitespace at an end), with no NUL, LF or CR.
    Trim(usize, usize),
    /// NUL, LF or CR inside the trimmed value.
    Bad,
    /// The index of the first unit above 0xFF.
    Wide(usize),
}

/// Whether `c` is a token char (RFC 9110 section 5.6.2): `!#$%&'*+-.^_`|~`, digits, letters.
const fn is_token_byte(c: u8) -> bool {
    matches!(
        c,
        0x21 | 0x23..=0x27 | 0x2A | 0x2B | 0x2D | 0x2E | 0x30..=0x39 | 0x41..=0x5A | 0x5E..=0x7A
            | 0x7C
            | 0x7E
    )
}

/// For each byte: 0 when it is not a token char, else the byte in lower case (ASCII).
static TOKEN_LOWER: [u8; 256] = {
    let mut table = [0; 256];
    let mut rest: &mut [u8] = &mut table;
    let mut c = 0u8;
    while let Some((slot, tail)) = rest.split_first_mut() {
        if is_token_byte(c) {
            *slot = c.to_ascii_lowercase();
        }
        rest = tail;
        c = c.wrapping_add(1);
    }
    table
};

/// Whether `c` is HTTP whitespace (tab, LF, CR, space).
fn is_http_space(c: u32) -> bool {
    matches!(c, 0x09 | 0x0A | 0x0D | 0x20)
}

/// The value of the code unit `u`.
fn code<T: Into<u32>>(u: T) -> u32 {
    u.into()
}

/// The index of the first unit of `units` above 0xFF.
fn wide_at(units: &[u16]) -> Option<usize> {
    units.iter().position(|&u| u > 0xFF)
}

/// The class of the header name `units`.
pub(super) fn name_class<T: Copy + Into<u32>>(units: &[T]) -> NameClass {
    let mut bad = units.is_empty();
    let mut upper = false;
    for (i, &u) in units.iter().enumerate() {
        let c = code(u);
        let Some(&lower) = TOKEN_LOWER.get(c as usize) else {
            return NameClass::Wide(i);
        };
        bad |= lower == 0;
        upper |= u32::from(lower) != c;
    }
    if bad {
        NameClass::Bad
    } else if upper {
        NameClass::Lower
    } else {
        NameClass::Normal
    }
}

/// The class of the header value `units`.
pub(super) fn value_class<T: Copy + Into<u32>>(units: &[T]) -> ValueClass {
    if let Some(i) = units.iter().position(|&u| code(u) > 0xFF) {
        return ValueClass::Wide(i);
    }
    let start = units
        .iter()
        .position(|&u| !is_http_space(code(u)))
        .unwrap_or(units.len());
    let end = units
        .iter()
        .rposition(|&u| !is_http_space(code(u)))
        .map_or(start, |i| i + 1);
    let inner = units.get(start..end).unwrap_or_default();
    // No early exit: the loop is done in vectors.
    let bad = |bad: bool, &u: &T| bad | matches!(code(u), 0x00 | 0x0A | 0x0D);
    if inner.iter().fold(false, bad) {
        return ValueClass::Bad;
    }
    if start == 0 && end == units.len() {
        ValueClass::Normal
    } else {
        ValueClass::Trim(start, end)
    }
}

/// The units `units` (all at most 0xFF) as Rust text, each unit as the char of its value;
/// lower case for ASCII letters when `lower`.
fn text_of<T: Copy + Into<u32>>(units: &[T], lower: bool) -> String {
    units
        .iter()
        .map(|&u| {
            let c = char::from_u32(code(u)).unwrap_or(char::REPLACEMENT_CHARACTER);
            if lower { c.to_ascii_lowercase() } else { c }
        })
        .collect::<String>()
}

/// What a host function gives: the input string, a new string from this text, or a number.
enum Out<'t> {
    Same,
    New(Cow<'t, str>),
    Number(f64),
}

/// The string argument 0, or a `TypeError` (lib/fetch.js passes strings only).
pub(super) fn string_arg<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    what: &str,
) -> JsResult<Local<'s, JsString>> {
    match args.get(0).as_string() {
        Some(s) => Ok(s),
        None => Err(cx.throw_type_error(&format!("ep9_rt: n.{what} needs a string"))),
    }
}

/// The normal form of a header name or value, or the number that the lib gets in its place.
pub(super) enum Normal<'s> {
    Text(Local<'s, JsString>),
    Number(f64),
}

impl<'s> Normal<'s> {
    /// The value of `n.headerName` and `n.headerValue`.
    fn value(self) -> Local<'s> {
        match self {
            Normal::Text(s) => s.into(),
            Normal::Number(n) => Local::number(n),
        }
    }
}

/// The form `out` of the input `s`.
fn give<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, out: Out<'_>) -> JsResult<Normal<'s>> {
    Ok(match out {
        Out::Same => Normal::Text(s),
        Out::New(text) => Normal::Text(cx.new_string(&text)?),
        Out::Number(n) => Normal::Number(n),
    })
}

/// The form of the name `units` of the class `class`.
fn name_out<T: Copy + Into<u32>>(units: &[T], class: NameClass) -> Out<'static> {
    match class {
        NameClass::Normal => Out::Same,
        NameClass::Lower => Out::New(text_of(units, true).into()),
        NameClass::Bad => Out::Number(-1.0),
        NameClass::Wide(i) => Out::Number(i as f64),
    }
}

fn value_out<T: Copy + Into<u32>>(units: &[T]) -> Out<'static> {
    match value_class(units) {
        ValueClass::Normal => Out::Same,
        ValueClass::Trim(start, end) => {
            Out::New(text_of(units.get(start..end).unwrap_or_default(), false).into())
        }
        ValueClass::Bad => Out::Number(-1.0),
        ValueClass::Wide(i) => Out::Number(i as f64),
    }
}

/// The normal form of the header name `s`.
pub(super) fn normal_name<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Normal<'s>> {
    let flat = cx.flatten(s)?;
    let mut few = [0u8; 64];
    // The view ends here: no allocation while it lives (a name over 64 chars makes a String).
    let out = match cx.json_units(flat) {
        JsStr::Latin1(b) => match (name_class(b), few.get_mut(..b.len())) {
            (NameClass::Lower, Some(buf)) => {
                buf.copy_from_slice(b);
                buf.make_ascii_lowercase();
                // Token chars are ASCII.
                Out::New(std::str::from_utf8(buf).unwrap_or_default().into())
            }
            (class, _) => name_out(b, class),
        },
        JsStr::Utf16(u) => name_out(u, name_class(u)),
    };
    give(cx, s, out)
}

/// The normal form of the header value `s`.
pub(super) fn normal_value<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Normal<'s>> {
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let out = match cx.json_units(flat) {
        JsStr::Latin1(b) => value_out(b),
        JsStr::Utf16(u) => value_out(u),
    };
    give(cx, s, out)
}

/// The places of a [`Names`] table.
const PLACES: usize = 64;

/// The lower-case form of the header names that are constants of the program: a table of
/// [`Cx::memo_put`]. A program has few of them and gives each to many requests. A string that is not
/// interned (it was made at run time, or came from the network) is not put here.
#[derive(Clone, Copy)]
pub(super) struct Names<'s>(Local<'s, JsArray>);

impl<'s> Names<'s> {
    /// A new table.
    pub(super) fn make(cx: &mut Cx<'s>) -> Local<'s> {
        cx.new_record(&[Local::undefined(); 2 * PLACES]).into()
    }

    /// The table that [`Names::make`] made.
    pub(super) fn of(table: Local<'s>) -> Option<Names<'s>> {
        table.as_array().map(Names)
    }

    /// The name `s` in lower case, interned; `None` when `s` is not interned, is no name, or is
    /// longer than 64 chars.
    fn lower(&self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> Option<Local<'s, JsKey>> {
        let key = cx.as_key(s.into())?;
        match cx.memo_get(self.0, key) {
            Some(name) => cx.as_key(name),
            None => self.first(cx, s, key),
        }
    }

    /// [`Names::lower`] of a name with no place in the table.
    #[inline(never)]
    fn first(
        &self,
        cx: &mut Cx<'s>,
        s: Local<'s, JsString>,
        key: Local<'s, JsKey>,
    ) -> Option<Local<'s, JsKey>> {
        let mut few = [0u8; 64];
        // An interned string is flat, or gets its units here.
        let flat = cx.flatten(s).ok()?;
        // The view ends here: no allocation while it lives.
        let lower = match cx.json_units(flat) {
            JsStr::Latin1(b) => match name_class(b) {
                NameClass::Normal => None,
                NameClass::Lower => {
                    let buf = few.get_mut(..b.len())?;
                    buf.copy_from_slice(b);
                    buf.make_ascii_lowercase();
                    // Token chars are ASCII.
                    Some(std::str::from_utf8(buf).unwrap_or_default())
                }
                NameClass::Bad | NameClass::Wide(_) => return None,
            },
            JsStr::Utf16(_) => return None,
        };
        let name = match lower {
            Some(lower) => cx.key(lower),
            None => key,
        };
        cx.memo_put(self.0, key, name.value());
        Some(name)
    }

    /// [`normal_name`], interned if it can be.
    pub(super) fn normal(&self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Normal<'s>> {
        match self.lower(cx, s).and_then(|name| name.value().as_string()) {
            Some(name) => Ok(Normal::Text(name)),
            None => normal_name(cx, s),
        }
    }
}

/// `n.headerName(s)`.
pub(super) fn host_header_name<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "headerName")?;
    Ok(normal_name(cx, s)?.value())
}

/// `n.headerValue(s)`.
pub(super) fn host_header_value<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "headerValue")?;
    Ok(normal_value(cx, s)?.value())
}

/// `n.wideAt(s)`: the index of the first unit above 0xFF (webidl's ByteString step), or -1.
pub(super) fn host_wide_at<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "wideAt")?;
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let at = match cx.json_units(flat) {
        JsStr::Latin1(_) => None,
        JsStr::Utf16(u) => wide_at(u),
    };
    Ok(Local::number(at.map_or(-1.0, |i| i as f64)))
}

/// `n.isToken(s)`: whether `s` is a token (undici's `isValidHTTPToken`, for a method name).
pub(super) fn host_is_token<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "isToken")?;
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let class = match cx.json_units(flat) {
        JsStr::Latin1(b) => name_class(b),
        JsStr::Utf16(u) => name_class(u),
    };
    Ok(Local::boolean(matches!(
        class,
        NameClass::Normal | NameClass::Lower
    )))
}

/// The Array in the closure data of each method: 2 private names, an instance of the Headers
/// Iterator, 8 functions, the table of [`Names`]. `parts`, which the lib gives, has an instance of Headers in place of the
/// names.
const ENV_HEADERS: u64 = 0;
const ENV_ITERATOR: u64 = 1;
const ENV_ITERATOR_LIKE: u64 = 2;
const ENV_SLOW_APPEND: u64 = 3;
const ENV_SLOW_DELETE: u64 = 4;
const ENV_SLOW_GET: u64 = 5;
const ENV_SLOW_HAS: u64 = 6;
const ENV_SLOW_SET: u64 = 7;
const ENV_SLOW_FOR_EACH: u64 = 8;
const ENV_BAD_THIS: u64 = 9;
const ENV_SORT: u64 = 10;
/// The table of [`Names`].
const ENV_NAMES: u64 = 11;
const ENV_LEN: usize = 12;

/// Slots of a `Headers` private `#s` array: `[list, sorted, flags]`.
/// When adopted by a `Response` or `Request`, both hold this exact 3-slot cell (no back-pointer
/// from `Headers` to `Response`/`Request`, so holding `res.headers` never retains the body).
const STATE_LIST: u64 = 0;
const STATE_SORTED: u64 = 1;
const STATE_FLAGS: u64 = 2;

/// Bit flags and wrapping mutation generation counter in `s[STATE_FLAGS]`.
/// Bit 0: `list` is copy-on-write shared with another holder; detach before mutating.
pub(super) const FLAG_SHARED: u32 = 1;
/// Bit 1: `list` may contain an empty value `""` (so `HeadersInit` copy must check/combine).
pub(super) const FLAG_HAS_EMPTY: u32 = 2;
/// The flags of a list (the other bits are the change counter of its holder).
pub(super) const FLAG_BITS: u32 = 3;
/// Bits 2..29: wrapping mutation generation counter (incremented on every mutation so any
/// re-entrant hole-getter mutation, even with net-zero length change, is detected).
const FLAG_GEN_STEP: u32 = 4;
const FLAG_MASK: u32 = 0x3FFF_FFFF;

fn bump_gen(flags: u32) -> u32 {
    flags.wrapping_add(FLAG_GEN_STEP) & FLAG_MASK
}

/// The length of `list` when it is even, else `None`.
pub(super) fn list_len_even<'s>(cx: &Cx<'s>, list: Local<'s, JsArray>) -> Option<u64> {
    cx.array_length(list).filter(|len| len.is_multiple_of(2))
}

/// A normalized header name ready for matching against `list` without forcing a JS string
/// allocation when an uppercase name fits on the Rust stack.
pub(super) enum NameTarget<'s, 'b> {
    /// An interned lower-case name, as a string and as a key.
    Key(Local<'s, JsString>, Local<'s, JsKey>),
    /// Already a lower-case JS string (input was normal, or longer than 64 chars).
    Str(Local<'s, JsString>),
    /// Lower-case ASCII token bytes in a Rust stack buffer.
    Bytes(&'b [u8]),
}

impl<'s> NameTarget<'s, '_> {
    fn len(&self, cx: &Cx<'s>) -> usize {
        match self {
            NameTarget::Key(s, _) | NameTarget::Str(s) => cx.string_len(*s),
            NameTarget::Bytes(b) => b.len(),
        }
    }

    fn into_js_string(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsString>> {
        match self {
            NameTarget::Key(s, _) | NameTarget::Str(s) => Ok(s),
            NameTarget::Bytes(b) => cx.new_string(std::str::from_utf8(b).unwrap_or_default()),
        }
    }
}

/// Validates and normalizes `s` into a [`NameTarget`]; `None` when `s` is invalid or wide (so the
/// JS slow path runs to produce undici's exact error).
fn normal_name_target<'s, 'b>(
    cx: &mut Cx<'s>,
    names: &Names<'s>,
    s: Local<'s, JsString>,
    buf: &'b mut [u8; 64],
) -> JsResult<Option<NameTarget<'s, 'b>>> {
    if let Some(key) = names.lower(cx, s)
        && let Some(name) = key.value().as_string()
    {
        return Ok(Some(NameTarget::Key(name, key)));
    }
    enum Prepared {
        Same,
        Stack(usize),
        Heap(String),
        Invalid,
    }
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let prep = match cx.json_units(flat) {
        JsStr::Latin1(b) => match name_class(b) {
            NameClass::Normal => Prepared::Same,
            NameClass::Lower => match buf.get_mut(..b.len()) {
                Some(dst) => {
                    dst.copy_from_slice(b);
                    dst.make_ascii_lowercase();
                    Prepared::Stack(b.len())
                }
                None => Prepared::Heap(text_of(b, true)),
            },
            NameClass::Bad | NameClass::Wide(_) => Prepared::Invalid,
        },
        JsStr::Utf16(u) => match name_class(u) {
            NameClass::Normal => Prepared::Same,
            NameClass::Lower => match buf.get_mut(..u.len()) {
                Some(dst) => {
                    for (slot, &unit) in dst.iter_mut().zip(u.iter()) {
                        // Token chars are ASCII (<= 0x7E).
                        *slot = (unit as u8).to_ascii_lowercase();
                    }
                    Prepared::Stack(u.len())
                }
                None => Prepared::Heap(text_of(u, true)),
            },
            NameClass::Bad | NameClass::Wide(_) => Prepared::Invalid,
        },
    };
    Ok(match prep {
        Prepared::Same => Some(NameTarget::Str(s)),
        Prepared::Stack(len) => buf.get(..len).map(NameTarget::Bytes),
        Prepared::Heap(text) => Some(NameTarget::Str(cx.new_string(&text)?)),
        Prepared::Invalid => None,
    })
}

/// Whether `other` equals the normalized header name `target`.
fn matches_target<'s>(
    cx: &mut Cx<'s>,
    other: Local<'s, JsString>,
    target: &NameTarget<'s, '_>,
) -> JsResult<bool> {
    if cx.string_len(other) != target.len(cx) {
        return Ok(false);
    }
    match target {
        NameTarget::Key(s, _) | NameTarget::Str(s) => Ok(cx.is_strictly_equal(other, *s)),
        NameTarget::Bytes(bytes) => {
            let flat = cx.flatten(other)?;
            Ok(match cx.json_units(flat) {
                JsStr::Latin1(b) => b == *bytes,
                JsStr::Utf16(u) => {
                    u.len() == bytes.len()
                        && u.iter().zip(bytes.iter()).all(|(&a, &b)| a == u16::from(b))
                }
            })
        }
    }
}

/// How many items of a list a scan or a copy has on the Rust stack at once (few: a list is short,
/// and each slot is written before the read).
const CHUNK: usize = 8;

/// The places of a name in a flat list: the index of its first pair, and whether it has more.
pub(super) struct Found {
    pub(super) first: Option<u64>,
    more: bool,
}

/// Looks for `target` among the names (the even indices) of `list`, up to the second pair of that
/// name, or to the first with `one`. `None` when an item is a hole or a name is no string: the lib
/// takes the steps then. No JS runs.
pub(super) fn find_name<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    len: u64,
    target: &NameTarget<'s, '_>,
    one: bool,
) -> JsResult<Option<Found>> {
    if let NameTarget::Key(_, key) = target
        && let Some(first) = cx.find_key(list, 0, *key)
    {
        let next = match first {
            Some(at) if !one => cx.find_key(list, at + 2, *key),
            _ => Some(None),
        };
        if let Some(next) = next {
            let more = next.is_some();
            return Ok(Some(Found { first, more }));
        }
    }
    let mut found = Found {
        first: None,
        more: false,
    };
    let mut items = [Local::undefined(); CHUNK];
    let mut from = 0;
    while from < len {
        cx.poll_interrupt()?;
        let Some(items) = chunk_of(cx, list, from, len, &mut items) else {
            return Ok(None);
        };
        for (i, [name, _]) in items.as_chunks::<2>().0.iter().enumerate() {
            let Some(name) = name.as_string() else {
                return Ok(None);
            };
            if matches_target(cx, name, target)? {
                if found.first.is_some() {
                    found.more = true;
                    return Ok(Some(found));
                }
                found.first = Some(from + 2 * i as u64);
                if one {
                    return Ok(Some(found));
                }
            }
        }
        from += items.len() as u64;
    }
    Ok(Some(found))
}

/// The next items of `list` from index `from` on (at most [`CHUNK`], and all before `len`), or
/// `None` when one of them is a hole.
fn chunk_of<'a, 's>(
    cx: &Cx<'s>,
    list: Local<'s, JsArray>,
    from: u64,
    len: u64,
    items: &'a mut [Local<'s>; CHUNK],
) -> Option<&'a [Local<'s>]> {
    let count = usize::try_from(len - from).map_or(CHUNK, |rest| rest.min(CHUNK));
    let items = items.get_mut(..count)?;
    (cx.dense_items(list, from, items) == count).then_some(&*items)
}

/// A new array with the items `0..len` of `list`, then `more` (immune to index setters of
/// `Array.prototype`). A hole of `list` is read through the prototype chain, as JS does.
fn copy_array<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    len: u64,
    more: &[Local<'s>],
) -> JsResult<Local<'s, JsArray>> {
    if let Some(copy) = copy_dense(cx, list, len, more)? {
        return Ok(copy);
    }
    let mut out = ListBuilder::new();
    for i in 0..len {
        cx.poll_interrupt()?;
        let item = cx.get_index(list, i)?;
        out.extend(cx, &[item])?;
    }
    out.extend(cx, more)?;
    out.finish(cx)
}

/// [`copy_array`] of a list with no hole, so no JS runs; `None` when there is one.
pub(super) fn copy_dense<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    len: u64,
    more: &[Local<'s>],
) -> JsResult<Option<Local<'s, JsArray>>> {
    let mut out = ListBuilder::new();
    let mut items = [Local::undefined(); CHUNK];
    let mut from = 0;
    while from < len {
        cx.poll_interrupt()?;
        let Some(items) = chunk_of(cx, list, from, len, &mut items) else {
            return Ok(None);
        };
        out.extend(cx, items)?;
        from += items.len() as u64;
    }
    out.extend(cx, more)?;
    out.finish(cx).map(Some)
}

/// `n.copyList(list)`: dense index copy of a flat header list.
pub(super) fn host_copy_list<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(list) = args.get(0).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: n.copyList needs an array"));
    };
    let Some(len) = list_len_even(cx, list) else {
        return Err(cx.throw_type_error("ep9_rt: n.copyList needs an even array"));
    };
    copy_array(cx, list, len, &[]).map(Into::into)
}

/// Extracts the `env` array from the active host method's closure data.
fn env_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    cx.closure_data(args.callee())
        .as_array()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: broken Headers method env"))
}

/// The private name in the item `i` of `env` (another value finds no state).
fn name_of<'s>(cx: &mut Cx<'s>, env: Local<'s, JsArray>, i: u64) -> JsResult<Local<'s, JsKey>> {
    let name = slot(cx, env, i)?;
    match name.as_symbol() {
        Some(name) => Ok(name.into()),
        None => Err(cx.throw_type_error("ep9_rt: broken Headers method env")),
    }
}

/// The table of `env`.
fn names_of<'s>(cx: &mut Cx<'s>, env: Local<'s, JsArray>) -> JsResult<Names<'s>> {
    match Names::of(slot(cx, env, ENV_NAMES)?) {
        Some(names) => Ok(names),
        None => Err(cx.throw_type_error("ep9_rt: broken Headers method env")),
    }
}

/// The `#s` array of the Headers `this`; throws node's `ERR_INVALID_THIS` ("Illegal invocation") for
/// any other receiver.
fn headers_state<'s>(
    cx: &mut Cx<'s>,
    env: Local<'s, JsArray>,
    this: Local<'s>,
) -> JsResult<Local<'s, JsArray>> {
    let name = name_of(cx, env, ENV_HEADERS)?;
    if let Some(s) = cx.private_get(this, name).and_then(|s| s.as_array()) {
        return Ok(s);
    }
    let bad_this = cx.get_index(env, ENV_BAD_THIS)?;
    let _ = cx.call(bad_this, Local::undefined(), &[])?;
    Err(cx.throw_type_error("Illegal invocation"))
}

/// What the 3 slots of a `Headers` state array `s` hold, read at once. It stays true until this
/// file writes to `s`: no fast path runs JS after the read.
struct HeadersState<'s> {
    s: Local<'s, JsArray>,
    list: Local<'s, JsArray>,
    /// The length of `list`, even.
    len: u64,
    /// Whether a sorted view is kept.
    sorted: bool,
    flags: u32,
}

/// The state in `s`, or `None` when a slot does not hold what it should (the lib takes the steps).
fn read_state<'s>(cx: &Cx<'s>, s: Local<'s, JsArray>) -> Option<HeadersState<'s>> {
    let mut slots = [Local::undefined(); 3];
    if cx.dense_items(s, STATE_LIST, &mut slots) != slots.len() {
        return None;
    }
    let [list, sorted, flags] = slots;
    let list = list.as_array()?;
    Some(HeadersState {
        s,
        list,
        len: list_len_even(cx, list)?,
        sorted: !sorted.is_null(),
        flags: flags.as_number()? as u32,
    })
}

impl<'s> HeadersState<'s> {
    fn is_shared(&self) -> bool {
        self.flags & FLAG_SHARED != 0
    }

    /// The end of a change: `list` is the list of this state now (its own one, or a new array),
    /// `empty` tells that a new value is empty. The sorted view goes, and the change counter goes
    /// on.
    fn commit(
        &self,
        cx: &mut Cx<'s>,
        list: Option<Local<'s, JsArray>>,
        empty: bool,
    ) -> JsResult<()> {
        let mut flags = self.flags;
        if let Some(list) = list {
            put_slot(cx, self.s, STATE_LIST, list)?;
            flags &= !FLAG_SHARED;
        }
        if empty {
            flags |= FLAG_HAS_EMPTY;
        }
        if self.sorted {
            put_slot(cx, self.s, STATE_SORTED, Local::null())?;
        }
        let flags = Local::number(f64::from(bump_gen(flags)));
        put_slot(cx, self.s, STATE_FLAGS, flags)
    }

    /// Adds the pair (`name`, `value`) at the end. False (nothing changed) when a shared list has
    /// a hole: the lib copies it then, and sees what a getter of the hole did.
    fn append(
        &self,
        cx: &mut Cx<'s>,
        name: Local<'s, JsString>,
        value: Local<'s, JsString>,
    ) -> JsResult<bool> {
        let list = if self.is_shared() {
            let copy = copy_dense(cx, self.list, self.len, &[name.into(), value.into()])?;
            if copy.is_none() {
                return Ok(false);
            }
            copy
        } else {
            cx.create_data_property_index_or_throw(self.list, self.len, name)?;
            cx.create_data_property_index_or_throw(self.list, self.len + 1, value)?;
            None
        };
        self.commit(cx, list, cx.string_len(value) == 0)?;
        Ok(true)
    }

    /// Gives the only pair of a name, at `at`, the value `value`. False (nothing changed) when a
    /// shared list has a hole.
    fn replace(&self, cx: &mut Cx<'s>, at: u64, value: Local<'s, JsString>) -> JsResult<bool> {
        let list = if self.is_shared() {
            let copy = copy_dense(cx, self.list, self.len, &[])?;
            if copy.is_none() {
                return Ok(false);
            }
            copy
        } else {
            None
        };
        let to = list.unwrap_or(self.list);
        put_slot(cx, to, at + 1, value)?;
        self.commit(cx, list, cx.string_len(value) == 0)?;
        Ok(true)
    }

    /// Takes the pairs of the name `target` away, in a new list; with `value`, the first of them, at
    /// `first`, stays and gets that value. False (nothing changed) when an item is a hole.
    fn remove(
        &self,
        cx: &mut Cx<'s>,
        target: &NameTarget<'s, '_>,
        first: u64,
        value: Option<Local<'s, JsString>>,
    ) -> JsResult<bool> {
        let mut out = ListBuilder::new();
        let mut items = [Local::undefined(); CHUNK];
        let mut from = 0;
        while from < self.len {
            cx.poll_interrupt()?;
            let Some(items) = chunk_of(cx, self.list, from, self.len, &mut items) else {
                return Ok(false);
            };
            for (i, pair) in items.as_chunks::<2>().0.iter().enumerate() {
                let Some(name) = pair[0].as_string() else {
                    return Ok(false);
                };
                if !matches_target(cx, name, target)? {
                    out.extend(cx, pair)?;
                } else if let Some(value) = value
                    && from + 2 * i as u64 == first
                {
                    out.extend(cx, &[name.into(), value.into()])?;
                }
            }
            from += items.len() as u64;
        }
        let list = out.finish(cx)?;
        let empty = value.is_some_and(|value| cx.string_len(value) == 0);
        self.commit(cx, Some(list), empty)?;
        Ok(true)
    }
}

/// `Headers.prototype.append(name, value)`.
fn host_headers_append<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = env_of(cx, &args)?;
    let s = headers_state(cx, env, this)?;
    if args.len() >= 2
        && let (Some(name_in), Some(val_in)) = (args.get(0).as_string(), args.get(1).as_string())
        && let Normal::Text(name) = names_of(cx, env)?.normal(cx, name_in)?
        && let Normal::Text(value) = normal_value(cx, val_in)?
        && let Some(state) = read_state(cx, s)
        && state.append(cx, name, value)?
    {
        return Ok(Local::undefined());
    }
    let slow = cx.get_index(env, ENV_SLOW_APPEND)?;
    cx.call(
        slow,
        Local::undefined(),
        &[
            s.into(),
            Local::number(args.len() as f64),
            args.get(0),
            args.get(1),
        ],
    )
}

/// `Headers.prototype.delete(name)`.
fn host_headers_delete<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = env_of(cx, &args)?;
    let s = headers_state(cx, env, this)?;
    if !args.is_empty()
        && let Some(name_in) = args.get(0).as_string()
    {
        let mut buf = [0u8; 64];
        let names = names_of(cx, env)?;
        if let Some(target) = normal_name_target(cx, &names, name_in, &mut buf)?
            && let Some(state) = read_state(cx, s)
            && let Some(found) = find_name(cx, state.list, state.len, &target, true)?
            && match found.first {
                None => true,
                Some(first) => state.remove(cx, &target, first, None)?,
            }
        {
            return Ok(Local::undefined());
        }
    }
    let slow = cx.get_index(env, ENV_SLOW_DELETE)?;
    cx.call(
        slow,
        Local::undefined(),
        &[s.into(), Local::number(args.len() as f64), args.get(0)],
    )
}

/// `Headers.prototype.get(name)`.
fn host_headers_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = env_of(cx, &args)?;
    let s = headers_state(cx, env, this)?;
    if !args.is_empty()
        && let Some(name_in) = args.get(0).as_string()
    {
        let mut buf = [0u8; 64];
        let names = names_of(cx, env)?;
        if let Some(target) = normal_name_target(cx, &names, name_in, &mut buf)?
            && let Some(state) = read_state(cx, s)
            && let Some(found) = find_name(cx, state.list, state.len, &target, false)?
            && !found.more
        {
            return match found.first {
                None => Ok(Local::null()),
                Some(at) => cx.get_index(state.list, at + 1),
            };
        }
    }
    let slow = cx.get_index(env, ENV_SLOW_GET)?;
    cx.call(
        slow,
        Local::undefined(),
        &[s.into(), Local::number(args.len() as f64), args.get(0)],
    )
}

/// `Headers.prototype.has(name)`.
fn host_headers_has<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = env_of(cx, &args)?;
    let s = headers_state(cx, env, this)?;
    if !args.is_empty()
        && let Some(name_in) = args.get(0).as_string()
    {
        let mut buf = [0u8; 64];
        let names = names_of(cx, env)?;
        if let Some(target) = normal_name_target(cx, &names, name_in, &mut buf)?
            && let Some(state) = read_state(cx, s)
            && let Some(found) = find_name(cx, state.list, state.len, &target, true)?
        {
            return Ok(Local::boolean(found.first.is_some()));
        }
    }
    let slow = cx.get_index(env, ENV_SLOW_HAS)?;
    cx.call(
        slow,
        Local::undefined(),
        &[s.into(), Local::number(args.len() as f64), args.get(0)],
    )
}

/// `Headers.prototype.set(name, value)`.
fn host_headers_set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = env_of(cx, &args)?;
    let s = headers_state(cx, env, this)?;
    if args.len() >= 2
        && let (Some(name_in), Some(val_in)) = (args.get(0).as_string(), args.get(1).as_string())
    {
        let mut buf = [0u8; 64];
        let names = names_of(cx, env)?;
        if let Some(target) = normal_name_target(cx, &names, name_in, &mut buf)?
            && let Normal::Text(value) = normal_value(cx, val_in)?
            && let Some(state) = read_state(cx, s)
            && let Some(found) = find_name(cx, state.list, state.len, &target, false)?
        {
            let done = match found.first {
                None => {
                    let name = target.into_js_string(cx)?;
                    state.append(cx, name, value)?
                }
                Some(at) if !found.more => state.replace(cx, at, value)?,
                Some(first) => state.remove(cx, &target, first, Some(value))?,
            };
            if done {
                return Ok(Local::undefined());
            }
        }
    }
    let slow = cx.get_index(env, ENV_SLOW_SET)?;
    cx.call(
        slow,
        Local::undefined(),
        &[
            s.into(),
            Local::number(args.len() as f64),
            args.get(0),
            args.get(1),
        ],
    )
}

/// `Headers.prototype.forEach(callbackfn, thisArg = globalThis)`.
fn host_headers_for_each<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = env_of(cx, &args)?;
    let s = headers_state(cx, env, this)?;
    let slow = cx.get_index(env, ENV_SLOW_FOR_EACH)?;
    cx.call(
        slow,
        Local::undefined(),
        &[
            this,
            s.into(),
            Local::number(args.len() as f64),
            args.get(0),
            args.get(1),
        ],
    )
}

/// The kinds of a Headers Iterator, the item 1 of its `#s`.
const KIND_KEYS: i32 = 0;
const KIND_VALUES: i32 = 1;
const KIND_ENTRIES: i32 = 2;

/// A new Headers Iterator (undici `createIterator`) over the Headers `this`: `#s` is
/// `[the state of the Headers, kind, index]`.
fn new_iterator<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    kind: i32,
) -> JsResult<Local<'s>> {
    let env = env_of(cx, args)?;
    let s = headers_state(cx, env, this)?;
    let like = slot(cx, env, ENV_ITERATOR_LIKE)?;
    let state = cx.new_record(&[s.into(), Local::int32(kind), Local::int32(0)]);
    let Some(like) = like.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: broken Headers method env"));
    };
    match cx.new_object_like(like, state) {
        Some(it) => Ok(it.into()),
        None => Err(cx.throw_type_error("ep9_rt: broken Headers method env")),
    }
}

/// `Headers.prototype.keys()`.
fn host_headers_keys<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    new_iterator(cx, this, &args, KIND_KEYS)
}

/// `Headers.prototype.values()`.
fn host_headers_values<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    new_iterator(cx, this, &args, KIND_VALUES)
}

/// `Headers.prototype.entries()`.
fn host_headers_entries<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    new_iterator(cx, this, &args, KIND_ENTRIES)
}

/// The sorted view of the Headers state `s`: the kept one, or a new one that is kept from now on.
/// `env[ENV_SORT]` is `sortAndCombine` of the lib, for the lists that [`sorted_list`] does not take.
fn sorted_view<'s>(
    cx: &mut Cx<'s>,
    env: Local<'s, JsArray>,
    s: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    let [list, sorted] = slots(cx, s, STATE_LIST)?;
    if !sorted.is_null() {
        return Ok(sorted);
    }
    if let Some(list) = list.as_array()
        && let Some(sorted) = sorted_list(cx, list)?
    {
        put_slot(cx, s, STATE_SORTED, sorted)?;
        return Ok(sorted.into());
    }
    let sort = cx.get_index(env, ENV_SORT)?;
    cx.call(sort, Local::undefined(), &[s.into()])
}

/// `next()` of a Headers Iterator. Each call reads the sorted view again, so a change of the list
/// shows at the next step.
fn host_iterator_next<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = env_of(cx, &args)?;
    let name = name_of(cx, env, ENV_ITERATOR)?;
    let Some(it) = cx.private_get(this, name).and_then(|it| it.as_array()) else {
        return Err(cx.throw_type_error(
            "'next' called on an object that does not implement interface Headers Iterator.",
        ));
    };
    let [target, kind, index] = slots(cx, it, 0)?;
    let Some(target) = target.as_array() else {
        return Err(cx.throw_type_error("ep9_rt: broken Headers Iterator state"));
    };
    let pairs = sorted_view(cx, env, target)?;
    let index = index.as_number().unwrap_or_default() as u64;
    if index >= cx.array_length(pairs).unwrap_or(0) {
        return Ok(cx.create_iterator_result(Local::undefined(), true).into());
    }
    let next = Local::number((index + 2) as f64);
    put_slot(cx, it, 2, next)?;
    let pair: [Local<'s>; 2] = slots(cx, pairs, index)?;
    let value = match kind.as_int32() {
        Some(KIND_KEYS) => pair[0],
        Some(KIND_VALUES) => pair[1],
        _ => cx.new_record(&pair).into(),
    };
    Ok(cx.create_iterator_result(value, false).into())
}

/// `n.headersMethods(parts)`: builds `{ append, delete, get, has, set, forEach, keys, values,
/// entries, next }` as non-constructor builtin closures. `parts` is an instance of Headers, one of the
/// Headers Iterator, then the 8 functions of the items `ENV_SLOW_APPEND` to `ENV_SORT`.
pub(super) fn host_headers_methods<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut env = [Local::undefined(); ENV_LEN];
    let mut len = 0;
    if let Some(parts) = args.get(0).as_array()
        && cx.array_length(parts) == Some(ENV_NAMES - 1)
    {
        let mut put = |v: Local<'s>| {
            if let Some(slot) = env.get_mut(len) {
                *slot = v;
                len += 1;
            }
        };
        let [headers, iterator]: [Local<'s>; 2] = slots(cx, parts, 0)?;
        if let (Some(headers), Some(iterator)) = (headers.as_object(), iterator.as_object())
            && let (Some(a), Some(b)) = (cx.private_name(headers), cx.private_name(iterator))
        {
            put(a.value());
            put(b.value());
            if let Some(proto) = cx.get_prototype_of(iterator)?.as_object() {
                put(cx.new_private_object(proto, b, Local::null()).into());
            }
        }
        for i in 2..ENV_NAMES - 1 {
            let f = cx.get_index(parts, i)?;
            if cx.is_callable(f) {
                put(f);
            }
        }
    }
    let Some([names]) = env.get_mut(len..) else {
        return Err(cx.throw_type_error("ep9_rt: n.headersMethods needs 2 objects and 8 functions"));
    };
    *names = Names::make(cx);
    let env = cx.new_record(&env);
    let out = cx.new_object();
    let specs: [(&str, u32, HostFn); 10] = [
        ("append", 2, host_headers_append),
        ("delete", 1, host_headers_delete),
        ("get", 1, host_headers_get),
        ("has", 1, host_headers_has),
        ("set", 2, host_headers_set),
        ("forEach", 1, host_headers_for_each),
        ("keys", 0, host_headers_keys),
        ("values", 0, host_headers_values),
        ("entries", 0, host_headers_entries),
        ("next", 0, host_iterator_next),
    ];
    for (name, len, f) in specs {
        let method = cx.new_builtin_closure(f, name, len, env);
        cx.create_data_property_or_throw(out, name, method)?;
    }
    Ok(out.into())
}

/// The index of the first lone surrogate of `units`.
pub(super) fn lone_surrogate(units: &[u16]) -> Option<usize> {
    let mut i = 0;
    while let Some(&u) = units.get(i) {
        match u {
            0xD800..=0xDBFF if matches!(units.get(i + 1), Some(0xDC00..=0xDFFF)) => i += 2,
            0xD800..=0xDFFF => return Some(i),
            _ => i += 1,
        }
    }
    None
}

/// `n.wellFormed(s)`: `String.prototype.toWellFormed`, with `s` itself when it is well-formed.
pub(super) fn host_well_formed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "wellFormed")?;
    Ok(well_formed(cx, s)?.into())
}

/// `s` itself when it has no lone surrogate, else a new string with U+FFFD for each.
pub(in crate::web) fn well_formed<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
) -> JsResult<Local<'s, JsString>> {
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let fixed = match cx.json_units(flat) {
        JsStr::Utf16(u) if lone_surrogate(u).is_some() => {
            let mut out: Vec<u16> = Vec::with_capacity(u.len());
            let mut buf = [0u16; 2];
            for c in char::decode_utf16(u.iter().copied()) {
                let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
                out.extend_from_slice(c.encode_utf16(&mut buf));
            }
            Some(out)
        }
        JsStr::Latin1(_) | JsStr::Utf16(_) => None,
    };
    match fixed {
        Some(units) => cx.new_string_utf16(&units),
        None => Ok(s),
    }
}

#[cfg(test)]
mod tests {
    use super::{NameClass, ValueClass, name_class, text_of, value_class};

    /// The token chars of RFC 9110 (undici's `tokenRegExp`).
    const TOKEN: &[u8] =
        b"!#$%&'*+-.^_`|~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

    #[test]
    fn every_byte_at_each_place_of_a_name() {
        for b in 0u8..=255 {
            let token = TOKEN.contains(&b);
            for at in 0..3 {
                let mut name: Vec<u8> = b"abc".to_vec();
                if let Some(slot) = name.get_mut(at) {
                    *slot = b;
                }
                let want = if !token {
                    NameClass::Bad
                } else if b.is_ascii_uppercase() {
                    NameClass::Lower
                } else {
                    NameClass::Normal
                };
                assert_eq!(name_class(&name), want, "byte {b:#04x} at {at}");
                let wide: Vec<u16> = name.iter().map(|&x| u16::from(x)).collect::<Vec<u16>>();
                assert_eq!(name_class(&wide), want, "unit {b:#04x} at {at}");
            }
        }
    }

    #[test]
    fn names_of_note() {
        assert_eq!(name_class::<u8>(b""), NameClass::Bad);
        assert_eq!(name_class::<u8>(b"content-type"), NameClass::Normal);
        assert_eq!(name_class::<u8>(b"Content-Type"), NameClass::Lower);
        assert_eq!(name_class::<u8>(b"a b"), NameClass::Bad);
        assert_eq!(name_class::<u8>(b"a\xe9"), NameClass::Bad);
        // The ByteString step comes first: a wide unit after a bad one gives its index.
        let units: Vec<u16> = vec![0x20, 0x61, 0x100, 0x62];
        assert_eq!(name_class(&units), NameClass::Wide(2));
        let units: Vec<u16> = vec![0x61, 0xFFFF];
        assert_eq!(name_class(&units), NameClass::Wide(1));
        assert_eq!(text_of::<u8>(b"X-Id", true), "x-id");
    }

    #[test]
    fn every_byte_at_each_place_of_a_value() {
        for b in 0u8..=255 {
            for at in 0..3 {
                let mut value: Vec<u8> = b"abc".to_vec();
                if let Some(slot) = value.get_mut(at) {
                    *slot = b;
                }
                let space = matches!(b, 0x09 | 0x0A | 0x0D | 0x20);
                let want = match (at, space, b) {
                    (0, true, _) => ValueClass::Trim(1, 3),
                    (2, true, _) => ValueClass::Trim(0, 2),
                    (1, _, 0x00 | 0x0A | 0x0D) => ValueClass::Bad,
                    (_, _, 0x00) => ValueClass::Bad,
                    _ => ValueClass::Normal,
                };
                assert_eq!(value_class(&value), want, "byte {b:#04x} at {at}");
            }
        }
    }

    #[test]
    fn values_of_note() {
        assert_eq!(value_class::<u8>(b""), ValueClass::Normal);
        assert_eq!(value_class::<u8>(b" \t\r\n"), ValueClass::Trim(4, 4));
        assert_eq!(value_class::<u8>(b"\t x \r\n"), ValueClass::Trim(2, 3));
        assert_eq!(value_class::<u8>(b"x\0y"), ValueClass::Bad);
        assert_eq!(value_class::<u8>(b" x\ny "), ValueClass::Bad);
        assert_eq!(value_class::<u8>(b"a b"), ValueClass::Normal);
        assert_eq!(value_class::<u8>(b"\xe9"), ValueClass::Normal);
        let units: Vec<u16> = vec![0x20, 0x0A, 0x100];
        assert_eq!(value_class(&units), ValueClass::Wide(2));
        assert_eq!(text_of::<u8>(b"\xe9", false), "\u{e9}");
    }
}
