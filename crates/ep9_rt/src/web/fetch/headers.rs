//! The class `Headers` with its iterator, and the checks of a header name and a header value, after
//! undici 7.30.1 (node v24.22.1): lib/web/fetch/headers.js, `isValidHTTPToken` (lib/core/util.js),
//! `headerValueNormalize`, `isValidHeaderValue` (lib/web/fetch/util.js); MIT.
//!
//! ```text
//!  a Headers            [list, sorted, flags]
//!     list    [name, value, name, value, ..]: names in lower case, in the order of the calls
//!     sorted  null, or the sort-and-combine view: made at the first iteration, dropped at a change
//!     flags   FLAG_SHARED: another object has the same list, so a change makes a copy first
//!             FLAG_HAS_EMPTY: a value can be empty
//!             FLAG_VIEW: there is a sorted view
//!  a Headers Iterator   [the Headers, 4 * the pair + kind]: each `next` reads the view again, so a
//!                       change of the list shows at the next step
//!
//!  a name  ─► name_class   Wide(i)  a unit above 0xFF at i: the ByteString error
//!                          Bad      empty, or a unit that is not a token char
//!                          Lower    a new string in lower case
//!                          Normal   the string itself
//!  a value ─► value_class  Wide(i), Bad (NUL, LF or CR inside), Trim (HTTP whitespace at an end), Normal
//! ```
//!
//! Only this crate makes a list, and only by definition of own elements: it has no hole, and a setter of
//! the program on `Array.prototype` does not run. No code of the program runs between the read of a list
//! and the write to it.

use std::borrow::Cow;

use ep9_vm::{
    Args, Cx, HostTable, JsArray, JsKey, JsResult, JsStr, JsString, Local, Throw, WellKnownSymbol,
};

use super::class::{FILE, Item, Lib, Obj, proto_of_new};
use super::list::{self, FEW, ListBuilder, Search};
use super::webidl::{
    ArgPlace, Message, check_arguments, illegal_invocation, unchecked_byte_string, wide_error,
};
use super::{init, put_slot, slot};

/// The fields of a Headers.
pub(super) const LIST: usize = 0;
const SORTED: usize = 1;
pub(super) const FLAGS: usize = 2;

/// The list is the one of another object too.
pub(super) const FLAG_SHARED: u32 = 1;
/// The list may have an empty value.
pub(super) const FLAG_HAS_EMPTY: u32 = 2;
/// The field `SORTED` is not null: a change of a Headers with no view does not write to it. (Only in a
/// Headers: 4 and 8 are bits of a body.)
const FLAG_VIEW: u32 = 16;

/// The fields of a Headers Iterator: the Headers is the first one.
const STATE: usize = 1;
/// One pair further in `STATE`; the bits below are the kind.
const STEP: u32 = 4;

const KEYS: u32 = 0;
const VALUES: u32 = 1;
const ENTRIES: u32 = 2;

pub(super) fn table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Headers", 0, new_headers);
    t.method("append", 2, append).enumerable();
    t.method("delete", 1, delete).enumerable();
    t.method("get", 1, get).enumerable();
    t.method("has", 1, has).enumerable();
    t.method("set", 2, set).enumerable();
    t.method("getSetCookie", 0, get_set_cookie).enumerable();
    t.method("keys", 0, keys).enumerable();
    t.method("values", 0, values).enumerable();
    t.method("entries", 0, entries).enumerable();
    t.method("forEach", 1, for_each).enumerable();
    t.same(WellKnownSymbol::ITERATOR, "entries");
    t.text(WellKnownSymbol::TO_STRING_TAG, "Headers");
}

pub(super) fn iterator_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("next", 0, next).enumerable();
    t.text(WellKnownSymbol::TO_STRING_TAG, "Headers Iterator");
}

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
pub(super) fn wide_at(units: &[u16]) -> Option<usize> {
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
    let (start, end) = no_space_around(units);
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

/// The normal form of a header name or value.
pub(super) enum Normal<'s> {
    Text(Local<'s, JsString>),
    /// Not a name, or not a value.
    Bad,
    /// The index of the first unit above 0xFF.
    Wide(usize),
}

/// What a check gives: the input string, a new string of this text, or none.
enum Out<'t> {
    Same,
    New(Cow<'t, str>),
    Bad,
    Wide(usize),
}

/// The form `out` of the input `s`.
fn give<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, out: Out<'_>) -> JsResult<Normal<'s>> {
    Ok(match out {
        Out::Same => Normal::Text(s),
        Out::New(text) => Normal::Text(cx.new_string(&text)?),
        Out::Bad => Normal::Bad,
        Out::Wide(i) => Normal::Wide(i),
    })
}

/// The form of the name `units` of the class `class`.
fn name_out<T: Copy + Into<u32>>(units: &[T], class: NameClass) -> Out<'static> {
    match class {
        NameClass::Normal => Out::Same,
        NameClass::Lower => Out::New(text_of(units, true).into()),
        NameClass::Bad => Out::Bad,
        NameClass::Wide(i) => Out::Wide(i),
    }
}

/// The start and the end of `units` with no HTTP whitespace at its ends (both are the length when there
/// is nothing else).
fn no_space_around<T: Copy + Into<u32>>(units: &[T]) -> (usize, usize) {
    let other = |&u: &T| !is_http_space(code(u));
    let start = units.iter().position(other).unwrap_or(units.len());
    let end = units.iter().rposition(other).map_or(start, |i| i + 1);
    (start, end)
}

fn value_out<T: Copy + Into<u32>>(units: &[T]) -> Out<'static> {
    match value_class(units) {
        ValueClass::Normal => Out::Same,
        ValueClass::Trim(start, end) => {
            Out::New(text_of(units.get(start..end).unwrap_or_default(), false).into())
        }
        ValueClass::Bad => Out::Bad,
        ValueClass::Wide(i) => Out::Wide(i),
    }
}

/// Takes the units of the interrupt budget for a look at `len` code units (H23): a program can make a name or
/// a value as long as it likes, and give it many times.
#[inline(always)]
pub(super) fn poll_units(cx: &mut Cx<'_>, len: usize) -> JsResult<()> {
    /// The code units for one unit, as for a search in a string.
    const STEP: usize = 256;
    if len < STEP {
        return Ok(());
    }
    cx.poll_interrupts((len / STEP) as u32)
}

/// The normal form of the header name `s`.
pub(super) fn normal_name<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Normal<'s>> {
    poll_units(cx, cx.string_len(s))?;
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
    poll_units(cx, cx.string_len(s))?;
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let out = match cx.json_units(flat) {
        JsStr::Latin1(b) => value_out(b),
        JsStr::Utf16(u) => value_out(u),
    };
    give(cx, s, out)
}

/// Whether `s` is a token (undici's `isValidHTTPToken`, for a method name).
pub(super) fn is_token<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<bool> {
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let class = match cx.json_units(flat) {
        JsStr::Latin1(b) => name_class(b),
        JsStr::Utf16(u) => name_class(u),
    };
    Ok(matches!(class, NameClass::Normal | NameClass::Lower))
}

/// The places of a [`LowerNames`] table.
const PLACES: usize = 64;

/// The lower-case form of the header names that are constants of the program: a table of
/// [`Cx::memo_put`]. A program has few of them and gives each to many requests. A string that is not
/// interned (it was made at run time, or came from the network) is not put here.
#[derive(Clone, Copy)]
pub(super) struct LowerNames<'s>(Local<'s, JsArray>);

impl<'s> LowerNames<'s> {
    /// A new table.
    pub(super) fn make(cx: &mut Cx<'s>) -> Local<'s> {
        cx.new_record(&[Local::undefined(); 2 * PLACES]).into()
    }

    /// The table that [`LowerNames::make`] made.
    pub(super) fn of(table: Local<'s>) -> Option<LowerNames<'s>> {
        table.as_array().map(LowerNames)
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

    /// [`LowerNames::lower`] of a name with no place in the table.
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

    /// [`normal_name`] with the table `names`: interned if it can be.
    pub(super) fn normal(
        names: Option<LowerNames<'s>>,
        cx: &mut Cx<'s>,
        s: Local<'s, JsString>,
    ) -> JsResult<Normal<'s>> {
        let known = names.and_then(|names| names.lower(cx, s));
        match known.and_then(|name| name.value().as_string()) {
            Some(name) => Ok(Normal::Text(name)),
            None => normal_name(cx, s),
        }
    }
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
    /// The normal name `name`.
    pub(super) fn of(cx: &Cx<'s>, name: Local<'s, JsString>) -> NameTarget<'s, 'static> {
        match cx.as_key(name.into()) {
            Some(key) => NameTarget::Key(name, key),
            None => NameTarget::Str(name),
        }
    }

    /// The normal name `key`.
    pub(super) fn of_key(key: Local<'s, JsKey>) -> NameTarget<'s, 'static> {
        match key.value().as_string() {
            Some(name) => NameTarget::Key(name, key),
            None => NameTarget::Bytes(b""),
        }
    }

    pub(super) fn len(&self, cx: &Cx<'s>) -> usize {
        match self {
            NameTarget::Key(s, _) | NameTarget::Str(s) => cx.string_len(*s),
            NameTarget::Bytes(b) => b.len(),
        }
    }
}

/// The name `s` of a call of `header` as a [`NameTarget`], or its error.
fn name_target<'s, 'b>(
    cx: &mut Cx<'s>,
    names: Option<LowerNames<'s>>,
    s: Local<'s, JsString>,
    header: &str,
    buf: &'b mut [u8; 64],
) -> JsResult<NameTarget<'s, 'b>> {
    if let Some(key) = names.and_then(|names| names.lower(cx, s))
        && let Some(name) = key.value().as_string()
    {
        return Ok(NameTarget::Key(name, key));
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
    match prep {
        Prepared::Same => Ok(NameTarget::Str(s)),
        Prepared::Stack(len) => Ok(NameTarget::Bytes(buf.get(..len).unwrap_or_default())),
        Prepared::Heap(text) => Ok(NameTarget::Str(cx.new_string(&text)?)),
        Prepared::Invalid => match checked_name(cx, names, s, header) {
            Ok(name) => Ok(NameTarget::Str(name)),
            Err(t) => Err(t),
        },
    }
}

/// Whether `other` equals the normalized header name `target`.
pub(super) fn matches_target<'s>(
    cx: &mut Cx<'s>,
    other: Local<'s, JsString>,
    target: &NameTarget<'s, '_>,
) -> JsResult<bool> {
    if let NameTarget::Key(s, _) = target
        && s.is_same_bits(&other)
    {
        return Ok(true);
    }
    let units = target.len(cx);
    if cx.string_len(other) != units {
        return Ok(false);
    }
    poll_units(cx, units)?;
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

/// The name `s` with no error for one that is not a name: `None`. A unit above 0xFF is an error.
fn name_or_bad<'s>(
    cx: &mut Cx<'s>,
    names: Option<LowerNames<'s>>,
    s: Local<'s, JsString>,
) -> JsResult<Option<Local<'s, JsString>>> {
    match LowerNames::normal(names, cx, s)? {
        Normal::Text(name) => Ok(Some(name)),
        Normal::Bad => Ok(None),
        Normal::Wide(i) => Err(wide_error(cx, s, i)),
    }
}

fn value_or_bad<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
) -> JsResult<Option<Local<'s, JsString>>> {
    match normal_value(cx, s)? {
        Normal::Text(value) => Ok(Some(value)),
        Normal::Bad => Ok(None),
        Normal::Wide(i) => Err(wide_error(cx, s, i)),
    }
}

#[cold]
fn bad_name<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, header: &str) -> Throw {
    let mut m = Message::new(header);
    m.text("\"");
    if let Err(t) = m.string(cx, s) {
        return t;
    }
    m.text("\" is an invalid header name.");
    m.throw(cx)
}

/// (the text has the value with no HTTP whitespace at its ends)
#[cold]
fn bad_value<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, header: &str) -> Throw {
    let flat = match cx.flatten(s) {
        Ok(flat) => flat,
        Err(t) => return t,
    };
    // The view ends here: no allocation while it lives.
    let (start, end) = match cx.json_units(flat) {
        JsStr::Latin1(b) => no_space_around(b),
        JsStr::Utf16(u) => no_space_around(u),
    };
    let mut m = Message::new(header);
    m.text("\"");
    if let Err(t) = cx
        .substring(s, start, end)
        .and_then(|value| m.string(cx, value))
    {
        return t;
    }
    m.text("\" is an invalid header value.");
    m.throw(cx)
}

/// The normal form of the name `s`, or the error of a call of `header`.
pub(super) fn checked_name<'s>(
    cx: &mut Cx<'s>,
    names: Option<LowerNames<'s>>,
    s: Local<'s, JsString>,
    header: &str,
) -> JsResult<Local<'s, JsString>> {
    match name_or_bad(cx, names, s)? {
        Some(name) => Ok(name),
        None => Err(bad_name(cx, s, header)),
    }
}

/// The normal form of the value `s`, or the error of a call of `header`.
pub(super) fn checked_value<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    header: &str,
) -> JsResult<Local<'s, JsString>> {
    match value_or_bad(cx, s)? {
        Some(value) => Ok(value),
        None => Err(bad_value(cx, s, header)),
    }
}

/// The name and the value of `append` and `set`: undici converts both before it tests one.
fn checked_pair<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    args: &Args<'s>,
    header: &str,
) -> JsResult<[Local<'s, JsString>; 2]> {
    check_arguments(cx, args.len(), 2, header)?;
    let name_in = unchecked_byte_string(cx, args.get(0), ArgPlace::new(header, "name"))?;
    let name = name_or_bad(cx, lib.names(cx), name_in)?;
    let value_in = unchecked_byte_string(cx, args.get(1), ArgPlace::new(header, "value"))?;
    let value = value_or_bad(cx, value_in)?;
    let Some(name) = name else {
        return Err(bad_name(cx, name_in, header));
    };
    match value {
        Some(value) => Ok([name, value]),
        None => Err(bad_value(cx, value_in, header)),
    }
}

/// The name argument of `delete`, `get` and `has`.
fn name_argument<'s, 'b>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    args: &Args<'s>,
    header: &str,
    buf: &'b mut [u8; 64],
) -> JsResult<NameTarget<'s, 'b>> {
    check_arguments(cx, args.len(), 1, header)?;
    let name = unchecked_byte_string(cx, args.get(0), ArgPlace::new(header, "name"))?;
    name_target(cx, lib.names(cx), name, header, buf)
}

/// The lib, the Headers and its list of a call of a method. No code of the program runs in a method after
/// the conversion of its arguments, but that code can change the list: a method that converts an object
/// reads it again ([`list_now`]).
#[inline(always)]
fn receiver<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Lib<'s>, Obj<'s>, Local<'s, JsArray>)> {
    let lib = Lib::of(cx, args)?;
    match Obj::with_first(cx, lib, Item::Headers, this) {
        Some((h, first)) => Ok((lib, h, list_in(cx, first)?)),
        None => Err(illegal_invocation(cx)),
    }
}

/// The value `v` of the field `LIST`.
#[inline(always)]
pub(super) fn list_in<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsArray>> {
    match v.as_array() {
        Some(list) => Ok(list),
        None => Err(cx.throw_type_error("ep9_rt: broken fetch classes")),
    }
}

/// The list of `h` after the conversion of the arguments `args`: `list`, which it had before, unless one
/// is an object, whose conversion can have run code.
#[inline(always)]
fn list_now<'s>(
    cx: &mut Cx<'s>,
    h: &Obj<'s>,
    list: Local<'s, JsArray>,
    args: [Local<'s>; 2],
) -> JsResult<Local<'s, JsArray>> {
    if args.iter().all(|v| !v.is_object()) {
        return Ok(list);
    }
    h.list(cx, LIST)
}

/// `new Headers(init)`.
fn new_headers<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = proto_of_new(cx, &args, new_target, "Headers")?;
    let lib = Lib::of(cx, &args)?;
    let init = args.get(0);
    let (list, flags) = if init.is_undefined() {
        (lib.item(cx, Item::EmptyList), FLAG_SHARED)
    } else {
        let place = ArgPlace::new("Headers constructor", "init");
        let init = init::convert(cx, lib, init, place, None)?.check(cx, lib)?;
        (init.list.into(), init.flags)
    };
    Ok(make(cx, lib, proto, list, flags)?.into())
}

/// A new Headers with the list `list` and the flags `flags`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    proto: Option<Local<'s, ep9_vm::JsObject>>,
    list: Local<'s>,
    flags: u32,
) -> JsResult<Local<'s, ep9_vm::JsObject>> {
    let fields = [list, Local::null(), Local::int32(flags as i32)];
    lib.make(cx, Item::Headers, proto, fields)
}

/// The end of a change of `h`: `list` is a new list of its own, or `None` when its own list changed in
/// place; `empty`: a new value is empty.
fn changed<'s>(
    cx: &mut Cx<'s>,
    h: &Obj<'s>,
    flags: u32,
    list: Option<Local<'s, JsArray>>,
    empty: bool,
) {
    let mut now = flags;
    if let Some(list) = list {
        h.set(cx, LIST, list);
        now &= !FLAG_SHARED;
    }
    if empty {
        now |= FLAG_HAS_EMPTY;
    }
    if flags & FLAG_VIEW != 0 {
        h.set(cx, SORTED, Local::null());
        now &= !FLAG_VIEW;
    }
    if now != flags {
        h.set_int(cx, FLAGS, now);
    }
}

/// Adds the pair (`name`, `value`) at the end.
fn append_pair<'s>(
    cx: &mut Cx<'s>,
    h: &Obj<'s>,
    list: Local<'s, JsArray>,
    name: Local<'s, JsString>,
    value: Local<'s, JsString>,
) -> JsResult<()> {
    let flags = h.int(cx, FLAGS);
    let pair = [name.into(), value.into()];
    let copy = if flags & FLAG_SHARED != 0 {
        Some(list::copy(cx, list, &pair)?)
    } else {
        list::push(cx, list, pair)?;
        None
    };
    let empty = cx.string_len(value) == 0;
    changed(cx, h, flags, copy, empty);
    Ok(())
}

/// Takes the pairs of the name `target` in the list `list` of `h` away, in a new list; with `value`, the
/// first of them, at `first`, stays and gets that value.
fn remove<'s>(
    cx: &mut Cx<'s>,
    h: &Obj<'s>,
    list: Local<'s, JsArray>,
    target: &NameTarget<'s, '_>,
    first: u64,
    value: Option<Local<'s, JsString>>,
) -> JsResult<()> {
    let len = list::len(cx, list);
    if let Some(short) = remove_few(cx, list, target, first, value)? {
        end_remove(cx, h, short, value);
        return Ok(());
    }
    let mut out = ListBuilder::new();
    let mut i = 0;
    while i < len {
        cx.poll_interrupt()?;
        let pair = list::pair(cx, list, i)?;
        let same = match pair[0].as_string() {
            Some(name) => matches_target(cx, name, target)?,
            None => false,
        };
        if !same {
            out.extend(cx, &pair)?;
        } else if let Some(value) = value
            && i == first
        {
            out.extend(cx, &[pair[0], value.into()])?;
        }
        i += 2;
    }
    let list = out.finish(cx)?;
    end_remove(cx, h, list, value);
    Ok(())
}

fn end_remove<'s>(
    cx: &mut Cx<'s>,
    h: &Obj<'s>,
    list: Local<'s, JsArray>,
    value: Option<Local<'s, JsString>>,
) {
    let empty = value.is_some_and(|value| cx.string_len(value) == 0);
    let flags = h.int(cx, FLAGS);
    changed(cx, h, flags, Some(list), empty);
}

/// The new list of [`remove`] for a list of at most [`FEW`] items, on the Rust stack; `None`: the list is
/// longer.
fn remove_few<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    target: &NameTarget<'s, '_>,
    first: u64,
    value: Option<Local<'s, JsString>>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let mut items = [Local::undefined(); FEW];
    let len = cx.dense_items(list, 0, &mut items);
    if len as u64 != list::len(cx, list) {
        return Ok(None);
    }
    let first = (first / 2) as usize;
    let pairs = items.as_chunks_mut::<2>().0;
    // The pairs before `first` have other names.
    let mut kept = first;
    for i in first..len / 2 {
        let Some(&[name, old]) = pairs.get(i) else {
            break;
        };
        let same = match name.as_string() {
            Some(name) => matches_target(cx, name, target)?,
            None => false,
        };
        let new = match value {
            _ if !same => old,
            Some(value) if i == first => value.into(),
            _ => continue,
        };
        if let Some(slot) = pairs.get_mut(kept) {
            *slot = [name, new];
        }
        kept += 1;
    }
    Ok(Some(
        cx.new_record(items.get(..2 * kept).unwrap_or_default()),
    ))
}

/// `append(name, value)`.
fn append<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, h, list) = receiver(cx, this, &args)?;
    let [name, value] = checked_pair(cx, lib, &args, "Headers.append")?;
    let list = list_now(cx, &h, list, [args.get(0), args.get(1)])?;
    append_pair(cx, &h, list, name, value)?;
    Ok(Local::undefined())
}

/// `delete(name)`.
fn delete<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, h, list) = receiver(cx, this, &args)?;
    let mut buf = [0u8; 64];
    let target = name_argument(cx, lib, &args, "Headers.delete", &mut buf)?;
    let list = list_now(cx, &h, list, [args.get(0), Local::undefined()])?;
    if let Some(first) = list::find(cx, list, &target)? {
        remove(cx, &h, list, &target, first, None)?;
    }
    Ok(Local::undefined())
}

/// `get(name)`: the values of the name, joined, or null.
fn get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, h, list) = receiver(cx, this, &args)?;
    let mut buf = [0u8; 64];
    let target = name_argument(cx, lib, &args, "Headers.get", &mut buf)?;
    let list = list_now(cx, &h, list, [args.get(0), Local::undefined()])?;
    let mut search = Search::new(list, &target);
    let Some(at) = search.next(cx)? else {
        return Ok(Local::null());
    };
    let mut all = slot(cx, list, at + 1)?;
    while let Some(at) = search.next(cx)? {
        cx.poll_interrupt()?;
        let [name, value] = list::pair(cx, list, at)?;
        all = list::join(cx, name, all, value)?;
    }
    Ok(all)
}

/// `has(name)`.
fn has<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, h, list) = receiver(cx, this, &args)?;
    let mut buf = [0u8; 64];
    let target = name_argument(cx, lib, &args, "Headers.has", &mut buf)?;
    let list = list_now(cx, &h, list, [args.get(0), Local::undefined()])?;
    let found = list::find(cx, list, &target)?;
    Ok(Local::boolean(found.is_some()))
}

/// `set(name, value)`: the first pair of the name gets the value, the others go.
fn set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, h, list) = receiver(cx, this, &args)?;
    let [name, value] = checked_pair(cx, lib, &args, "Headers.set")?;
    let list = list_now(cx, &h, list, [args.get(0), args.get(1)])?;
    let target = NameTarget::of(cx, name);
    let mut search = Search::new(list, &target);
    let Some(first) = search.next(cx)? else {
        append_pair(cx, &h, list, name, value)?;
        return Ok(Local::undefined());
    };
    if search.next(cx)?.is_some() {
        remove(cx, &h, list, &target, first, Some(value))?;
        return Ok(Local::undefined());
    }
    let flags = h.int(cx, FLAGS);
    let copy = match flags & FLAG_SHARED {
        0 => None,
        _ => Some(list::copy(cx, list, &[])?),
    };
    put_slot(cx, copy.unwrap_or(list), first + 1, value)?;
    let empty = cx.string_len(value) == 0;
    changed(cx, &h, flags, copy, empty);
    Ok(Local::undefined())
}

/// `getSetCookie()`: a new Array of the values of set-cookie.
fn get_set_cookie<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, _, list) = receiver(cx, this, &args)?;
    let name = lib.key(cx, Item::KeySetCookie)?;
    let target = NameTarget::of_key(name);
    let mut out = ListBuilder::new();
    let mut search = Search::new(list, &target);
    while let Some(at) = search.next(cx)? {
        cx.poll_interrupt()?;
        let value = slot(cx, list, at + 1)?;
        out.extend(cx, &[value])?;
    }
    Ok(out.finish(cx)?.into())
}

/// The sorted view of `h`: the kept one, or a new one that is kept from now on.
#[inline(always)]
fn sorted_view<'s>(cx: &mut Cx<'s>, h: &Obj<'s>) -> JsResult<Local<'s, JsArray>> {
    match h.get(cx, SORTED).as_array() {
        Some(sorted) => Ok(sorted),
        None => new_view(cx, h),
    }
}

#[inline(never)]
fn new_view<'s>(cx: &mut Cx<'s>, h: &Obj<'s>) -> JsResult<Local<'s, JsArray>> {
    let list = h.list(cx, LIST)?;
    let sorted = list::sorted(cx, list)?;
    h.set(cx, SORTED, sorted);
    let flags = h.int(cx, FLAGS);
    h.set_int(cx, FLAGS, flags | FLAG_VIEW);
    Ok(sorted)
}

/// `forEach(callbackfn, thisArg = globalThis)`: as undici, an iterator that reads the view again at
/// each step.
fn for_each<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h, _) = receiver(cx, this, &args)?;
    check_arguments(cx, args.len(), 1, "Headers.forEach")?;
    let f = args.get(0);
    if !f.is_callable() {
        return Err(cx.throw_type_error(
            "Failed to execute 'forEach' on 'Headers': parameter 1 is not of type 'Function'.",
        ));
    }
    let mut this_arg = args.get(1);
    if this_arg.is_undefined() {
        let global = cx.global();
        this_arg = cx.get(global, "globalThis")?;
    }
    let call = cx.callback(f, this_arg);
    let mut i = 0;
    loop {
        let pairs = sorted_view(cx, &h)?;
        if i >= list::len(cx, pairs) {
            return Ok(Local::undefined());
        }
        let [name, value] = list::pair(cx, pairs, i)?;
        cx.poll_interrupt()?;
        cx.call_back(&call, [value, name, this])?;
        i += 2;
    }
}

/// A new Headers Iterator (undici `createIterator`).
fn new_iterator<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    kind: u32,
) -> JsResult<Local<'s>> {
    let (lib, h, _) = receiver(cx, this, args)?;
    let fields = [h.value(), Local::int32(kind as i32)];
    Ok(lib.make(cx, Item::Iterator, None, fields)?.into())
}

fn keys<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    new_iterator(cx, this, &args, KEYS)
}

fn values<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    new_iterator(cx, this, &args, VALUES)
}

fn entries<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    new_iterator(cx, this, &args, ENTRIES)
}

/// `next()` of a Headers Iterator.
fn next<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args)?;
    let found = Obj::with_first(cx, lib, Item::Iterator, this)
        .and_then(|(it, target)| Some((it, Obj::known(cx, lib, Item::Headers, target)?)));
    let Some((it, h)) = found else {
        return Err(cx.throw_type_error(
            "'next' called on an object that does not implement interface Headers Iterator.",
        ));
    };
    let pairs = sorted_view(cx, &h)?;
    let state = it.int(cx, STATE);
    let index = 2 * u64::from(state / STEP);
    if index >= list::len(cx, pairs) {
        return Ok(cx.create_iterator_result(Local::undefined(), true).into());
    }
    // (2^29 pairs do not fit in the heap)
    it.set_int(cx, STATE, state + STEP);
    let pair = list::pair(cx, pairs, index)?;
    let value = match state % STEP {
        KEYS => pair[0],
        VALUES => pair[1],
        _ => cx.new_record(&pair).into(),
    };
    Ok(cx.create_iterator_result(value, false).into())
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
