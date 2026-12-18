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
//!  n.headersMethods(env)  returns { append, delete, get, has, set, forEach } as non-constructor
//!                       builtin closures (`Args::len()` is free: no `CreateUnmappedArguments`).
//!                       Each checks the `#s` brand via `env[0]`, handles the common string path
//!                       by direct even-index `Cx::get_index` scans (0 VM-stack copy, 0 JS string
//!                       allocation for mixed-case lookup/overwrite/delete up to 64 chars) with
//!                       copy-on-write detach on mutation, and delegates non-string, missing-arg,
//!                       multi-value `get`, or invalid inputs to `env[1..7]` with the exact `argc`.
//!  n.copyList(list)     dense index copy of an even-length header list using
//!                       `Cx::create_data_property_index_or_throw` (immune to `Array.prototype`
//!                       index setters)
//! ```
//!
//! Each function flattens its string (a GC point), then reads a view of its units
//! (`Cx::json_units`); the view ends before a new string is made (the gc-lint rule). A Latin-1
//! or ASCII UTF-16 name of at most 64 chars gets its lower case in a buffer on the Rust stack.
//!
//! No JS runs on the fast path for a list with no hole: mutators define their elements with
//! `Cx::create_data_property_index_or_throw`, so a setter that user code put on `Array.prototype`
//! is not called. A list can have a hole when user code changed `Array.prototype` before the lib
//! made the list; `Cx::get_index` reads a hole through the prototype chain as JS does.

use std::borrow::Cow;

use ep9_vm::{Args, Cx, HostFn, JsArray, JsResult, JsStr, JsString, Local};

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
    if inner.iter().any(|&u| matches!(code(u), 0x00 | 0x0A | 0x0D)) {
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
fn string_arg<'s>(cx: &mut Cx<'s>, args: &Args<'s>, what: &str) -> JsResult<Local<'s, JsString>> {
    match args.get(0).as_string() {
        Some(s) => Ok(s),
        None => Err(cx.throw_type_error(&format!("ep9_rt: n.{what} needs a string"))),
    }
}

/// The normal form of a header name or value, or the number that the lib gets in its place.
enum Normal<'s> {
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
fn normal_name<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Normal<'s>> {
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
fn normal_value<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Normal<'s>> {
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let out = match cx.json_units(flat) {
        JsStr::Latin1(b) => value_out(b),
        JsStr::Utf16(u) => value_out(u),
    };
    give(cx, s, out)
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

/// Slots of the `env` array passed to [`host_headers_methods`] and kept in each method's closure
/// data.
const ENV_GET_STATE: u64 = 0;
const ENV_SLOW_APPEND: u64 = 1;
const ENV_SLOW_DELETE: u64 = 2;
const ENV_SLOW_GET: u64 = 3;
const ENV_SLOW_HAS: u64 = 4;
const ENV_SLOW_SET: u64 = 5;
const ENV_SLOW_FOR_EACH: u64 = 6;
const ENV_BAD_THIS: u64 = 7;
const ENV_LEN: u64 = 8;

/// Slots of a `Headers` private `#s` array: `[list, sorted, flags]`.
/// When adopted by a `Response` or `Request`, both hold this exact 3-slot cell (no back-pointer
/// from `Headers` to `Response`/`Request`, so holding `res.headers` never retains the body).
const STATE_LIST: u64 = 0;
const STATE_SORTED: u64 = 1;
const STATE_FLAGS: u64 = 2;

/// Bit flags and wrapping mutation generation counter in `s[STATE_FLAGS]`.
/// Bit 0: `list` is copy-on-write shared with another holder; detach before mutating.
const FLAG_SHARED: u32 = 1;
/// Bit 1: `list` may contain an empty value `""` (so `HeadersInit` copy must check/combine).
const FLAG_HAS_EMPTY: u32 = 2;
/// Bits 2..29: wrapping mutation generation counter (incremented on every mutation so any
/// re-entrant hole-getter mutation, even with net-zero length change, is detected).
const FLAG_GEN_STEP: u32 = 4;
const FLAG_MASK: u32 = 0x3FFF_FFFF;

fn bump_gen(flags: u32) -> u32 {
    flags.wrapping_add(FLAG_GEN_STEP) & FLAG_MASK
}

/// An even JS array length (`0..=u32::MAX`), else `None`.
fn list_len_even(v: Local<'_>) -> Option<u64> {
    let n = v.as_number()?;
    let len = n as u64;
    // Integers test the parity: a float `%` by a power of 2 becomes a fused multiply-add or a
    // call of `fmod` (H36; fp-check).
    ((0.0..=f64::from(u32::MAX)).contains(&n) && len as f64 == n && len.is_multiple_of(2))
        .then_some(len)
}

/// A normalized header name ready for matching against `list` without forcing a JS string
/// allocation when an uppercase name fits on the Rust stack.
enum NameTarget<'s, 'b> {
    /// Already a lower-case JS string (input was normal, or longer than 64 chars).
    Str(Local<'s, JsString>),
    /// Lower-case ASCII token bytes in a Rust stack buffer.
    Bytes(&'b [u8]),
}

impl<'s> NameTarget<'s, '_> {
    fn len(&self, cx: &Cx<'s>) -> usize {
        match self {
            NameTarget::Str(s) => cx.string_len(*s),
            NameTarget::Bytes(b) => b.len(),
        }
    }

    fn into_js_string(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsString>> {
        match self {
            NameTarget::Str(s) => Ok(s),
            NameTarget::Bytes(b) => cx.new_string(std::str::from_utf8(b).unwrap_or_default()),
        }
    }
}

/// Validates and normalizes `s` into a [`NameTarget`]; `None` when `s` is invalid or wide (so the
/// JS slow path runs to produce undici's exact error).
fn normal_name_target<'s, 'b>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    buf: &'b mut [u8; 64],
) -> JsResult<Option<NameTarget<'s, 'b>>> {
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
        NameTarget::Str(s) => Ok(cx.is_strictly_equal(other, *s)),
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

/// Where a name is in a flat list when scanning for uniqueness (`get`, `set`).
enum Find {
    /// The index of the only pair of the name.
    At(u64),
    /// The name appears at least twice; the index of its first pair.
    Multiple(u64),
    /// No pair has the name.
    Absent,
    /// An even index is not a string (delegate to JS).
    No,
}

/// Where the first occurrence of a name is in a flat list (`has`, `delete`).
enum FindFirst {
    /// The index of the first pair of the name.
    At(u64),
    /// No pair has the name.
    Absent,
    /// An even index is not a string (delegate to JS).
    No,
}

/// Scans only even indices `0, 2, ...` directly via `Cx::get_index` (no VM-stack copy). Stops
/// early as soon as a second hit or a non-string name is seen.
fn find_in_array<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    len: u64,
    target: &NameTarget<'s, '_>,
) -> JsResult<Find> {
    let mut hit = Find::Absent;
    let mut i = 0;
    while i < len {
        cx.poll_interrupt()?;
        let Some(other) = cx.get_index(list, i)?.as_string() else {
            return Ok(Find::No);
        };
        if matches_target(cx, other, target)? {
            match hit {
                Find::Absent => hit = Find::At(i),
                Find::At(first) => return Ok(Find::Multiple(first)),
                Find::Multiple(_) | Find::No => {}
            }
        }
        i += 2;
    }
    Ok(hit)
}

/// Scans only even indices `0, 2, ...` directly via `Cx::get_index`, stopping at the very first
/// match (or non-string name).
fn find_first_in_array<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    len: u64,
    target: &NameTarget<'s, '_>,
) -> JsResult<FindFirst> {
    let mut i = 0;
    while i < len {
        cx.poll_interrupt()?;
        let Some(other) = cx.get_index(list, i)?.as_string() else {
            return Ok(FindFirst::No);
        };
        if matches_target(cx, other, target)? {
            return Ok(FindFirst::At(i));
        }
        i += 2;
    }
    Ok(FindFirst::Absent)
}

/// Copies `0..len` of `list` into a fresh `Array` via `create_array_from_list` for the first 64
/// elements (one exact-size allocation, avoiding repeated backing-array growth) and
/// `create_data_property_index_or_throw` for any overflow (immune to `Array.prototype` index
/// setters, zero Rust heap allocations).
fn copy_array<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    len: u64,
) -> JsResult<Local<'s, JsArray>> {
    const STACK_CAP: usize = 64;
    let first = (len as usize).min(STACK_CAP);
    let mut few = [Local::undefined(); STACK_CAP];
    for (i, slot) in few.iter_mut().take(first).enumerate() {
        cx.poll_interrupt()?;
        *slot = cx.get_index(list, i as u64)?;
    }
    let slice = few.get(..first).unwrap_or_default();
    let out = cx.create_array_from_list(slice)?;
    for i in (first as u64)..len {
        cx.poll_interrupt()?;
        let v = cx.get_index(list, i)?;
        cx.create_data_property_index_or_throw(out, i, v)?;
    }
    Ok(out)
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
    let Some(len) = list_len_even(cx.get(list, "length")?) else {
        return Err(cx.throw_type_error("ep9_rt: n.copyList needs an even array"));
    };
    copy_array(cx, list, len).map(Into::into)
}

/// Extracts the `env` array from the active host method's closure data.
fn env_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    cx.closure_data(args.callee())
        .as_array()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: broken Headers method env"))
}

/// Brand-checks `this` via `env[ENV_GET_STATE]` (called with `this` as receiver, 0 args) and
/// returns its `#s` state array; throws node's `ERR_INVALID_THIS` ("Illegal invocation") on any
/// other receiver.
fn headers_state<'s>(
    cx: &mut Cx<'s>,
    env: Local<'s, JsArray>,
    this: Local<'s>,
) -> JsResult<Local<'s, JsArray>> {
    let get_state = cx.get_index(env, ENV_GET_STATE)?;
    let state = cx.call(get_state, this, &[])?;
    if let Some(s) = state.as_array() {
        return Ok(s);
    }
    let bad_this = cx.get_index(env, ENV_BAD_THIS)?;
    let _ = cx.call(bad_this, Local::undefined(), &[])?;
    Err(cx.throw_type_error("Illegal invocation"))
}

/// Reads the header list array and its validated even length from `s`.
fn read_list<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsArray>,
) -> JsResult<Option<(Local<'s, JsArray>, u64)>> {
    let Some(list) = cx.get_index(s, STATE_LIST)?.as_array() else {
        return Ok(None);
    };
    let Some(len) = list_len_even(cx.get(list, "length")?) else {
        return Ok(None);
    };
    Ok(Some((list, len)))
}

fn state_flags<'s>(cx: &mut Cx<'s>, s: Local<'s, JsArray>) -> JsResult<u32> {
    Ok(cx
        .get_index(s, STATE_FLAGS)?
        .as_number()
        .map_or(0, |n| n as u32))
}

/// Whether `s` has undergone no mutation (same generation bits, same `list` identity, same
/// `list.length`) since `flags0` was read (guards against a hole getter mutating `s` during a
/// scan or copy, including net-zero length changes).
fn state_unchanged<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsArray>,
    list: Local<'s, JsArray>,
    len: u64,
    flags0: u32,
) -> JsResult<bool> {
    let cur_flags = state_flags(cx, s)?;
    Ok(((cur_flags ^ flags0) & !FLAG_SHARED) == 0
        && cx.get_index(s, STATE_LIST)?.is_same_bits(&list)
        && cx.get(list, "length")?.as_number() == Some(len as f64))
}

/// Copy-on-write detach: if `s` shares its header list with another holder (`FLAG_SHARED`),
/// copies `list` into a fresh array and updates `s` before the caller mutates it. Returns `None`
/// if a hole getter mutated `s` during `copy_array` (the caller must not clobber `s` and falls
/// back to the JS slow path).
fn detach_if_shared<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsArray>,
    list: Local<'s, JsArray>,
    len: u64,
    flags0: u32,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let flags = state_flags(cx, s)?;
    if (flags & FLAG_SHARED) == 0 {
        return Ok(Some(list));
    }
    let copy = copy_array(cx, list, len)?;
    if !state_unchanged(cx, s, list, len, flags0)? {
        return Ok(None);
    }
    let cur_flags = state_flags(cx, s)?;
    let next_flags = bump_gen(cur_flags & !FLAG_SHARED);
    cx.create_data_property_index_or_throw(s, STATE_LIST, copy)?;
    cx.create_data_property_index_or_throw(s, STATE_FLAGS, Local::number(f64::from(next_flags)))?;
    Ok(Some(copy))
}

/// Clears the cached sorted view, bumps the mutation generation counter, and records
/// `FLAG_HAS_EMPTY` if `empty_val` is true.
fn finish_mutation<'s>(cx: &mut Cx<'s>, s: Local<'s, JsArray>, empty_val: bool) -> JsResult<()> {
    cx.create_data_property_index_or_throw(s, STATE_SORTED, Local::null())?;
    let flags = state_flags(cx, s)?;
    let next = bump_gen(if empty_val {
        flags | FLAG_HAS_EMPTY
    } else {
        flags
    });
    cx.create_data_property_index_or_throw(s, STATE_FLAGS, Local::number(f64::from(next)))?;
    Ok(())
}

/// Range and snapshot generation for [`stage_and_compact`].
struct CompactSpan {
    write_from: u64,
    read_from: u64,
    len: u64,
    flags0: u32,
}

/// Stages every kept `(name, value)` pair from `span.read_from..span.len` (dropping matches of
/// `target`) into a stack buffer before mutating `list`, then atomically validates
/// `state_unchanged`, detaches if CoW-shared, writes `replace` (if `Some((idx, val))`) plus the
/// staged pairs, truncates `list.length`, and calls [`finish_mutation`].
///
/// Returns `Ok(false)` without modifying `list` if `span.len - span.read_from > 64` or if a hole
/// getter mutated `s` during any read (the caller then delegates to the JS slow path).
fn stage_and_compact<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsArray>,
    list: Local<'s, JsArray>,
    span: CompactSpan,
    target: &NameTarget<'s, '_>,
    replace: Option<(u64, Local<'s, JsString>)>,
) -> JsResult<bool> {
    const STACK_CAP: usize = 64;
    if span.len.saturating_sub(span.read_from) > STACK_CAP as u64 {
        return Ok(false);
    }
    let mut kept = [Local::undefined(); STACK_CAP];
    let mut count = 0usize;
    let mut r = span.read_from;
    while r < span.len {
        cx.poll_interrupt()?;
        let k = cx.get_index(list, r)?;
        let drop_it = match k.as_string() {
            Some(ks) => matches_target(cx, ks, target)?,
            None => false,
        };
        if !drop_it {
            let v = cx.get_index(list, r + 1)?;
            let Some(k_slot) = kept.get_mut(count) else {
                return Ok(false);
            };
            *k_slot = k;
            let Some(v_slot) = kept.get_mut(count + 1) else {
                return Ok(false);
            };
            *v_slot = v;
            count += 2;
        }
        r += 2;
    }
    if !state_unchanged(cx, s, list, span.len, span.flags0)? {
        return Ok(false);
    }
    let Some(list) = detach_if_shared(cx, s, list, span.len, span.flags0)? else {
        return Ok(false);
    };
    // No `cx.get_index` runs after this point: all writes are own data properties + length shrink.
    let mut empty_val = false;
    if let Some((at, value)) = replace {
        cx.create_data_property_index_or_throw(list, at, value)?;
        empty_val = cx.string_len(value) == 0;
    }
    for (offset, &el) in kept.iter().take(count).enumerate() {
        cx.create_data_property_index_or_throw(list, span.write_from + offset as u64, el)?;
    }
    let new_len = span.write_from + count as u64;
    let _ = cx.set(list, "length", Local::number(new_len as f64), true)?;
    finish_mutation(cx, s, empty_val)?;
    Ok(true)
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
        && let Normal::Text(name) = normal_name(cx, name_in)?
        && let Normal::Text(value) = normal_value(cx, val_in)?
        && let Some((list, len)) = read_list(cx, s)?
    {
        let flags0 = state_flags(cx, s)?;
        if let Some(list) = detach_if_shared(cx, s, list, len, flags0)? {
            cx.create_data_property_index_or_throw(list, len, name)?;
            cx.create_data_property_index_or_throw(list, len + 1, value)?;
            finish_mutation(cx, s, cx.string_len(value) == 0)?;
            return Ok(Local::undefined());
        }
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
        if let Some(target) = normal_name_target(cx, name_in, &mut buf)?
            && let Some((list, len)) = read_list(cx, s)?
        {
            let flags0 = state_flags(cx, s)?;
            let found = find_first_in_array(cx, list, len, &target)?;
            if state_unchanged(cx, s, list, len, flags0)? {
                match found {
                    FindFirst::Absent => return Ok(Local::undefined()),
                    FindFirst::At(first) => {
                        let span = CompactSpan {
                            write_from: first,
                            read_from: first + 2,
                            len,
                            flags0,
                        };
                        if stage_and_compact(cx, s, list, span, &target, None)? {
                            return Ok(Local::undefined());
                        }
                    }
                    FindFirst::No => {}
                }
            }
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
        if let Some(target) = normal_name_target(cx, name_in, &mut buf)?
            && let Some((list, len)) = read_list(cx, s)?
        {
            match find_in_array(cx, list, len, &target)? {
                Find::Absent => return Ok(Local::null()),
                Find::At(i) => return cx.get_index(list, i + 1),
                Find::Multiple(_) | Find::No => {}
            }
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
        if let Some(target) = normal_name_target(cx, name_in, &mut buf)?
            && let Some((list, len)) = read_list(cx, s)?
        {
            match find_first_in_array(cx, list, len, &target)? {
                FindFirst::Absent => return Ok(Local::boolean(false)),
                FindFirst::At(_) => return Ok(Local::boolean(true)),
                FindFirst::No => {}
            }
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
        if let Some(target) = normal_name_target(cx, name_in, &mut buf)?
            && let Normal::Text(value) = normal_value(cx, val_in)?
            && let Some((list, len)) = read_list(cx, s)?
        {
            let flags0 = state_flags(cx, s)?;
            let found = find_in_array(cx, list, len, &target)?;
            if state_unchanged(cx, s, list, len, flags0)? {
                match found {
                    Find::At(i) => {
                        if let Some(list) = detach_if_shared(cx, s, list, len, flags0)? {
                            cx.create_data_property_index_or_throw(list, i + 1, value)?;
                            finish_mutation(cx, s, cx.string_len(value) == 0)?;
                            return Ok(Local::undefined());
                        }
                    }
                    Find::Absent => {
                        let name = target.into_js_string(cx)?;
                        if let Some(list) = detach_if_shared(cx, s, list, len, flags0)? {
                            cx.create_data_property_index_or_throw(list, len, name)?;
                            cx.create_data_property_index_or_throw(list, len + 1, value)?;
                            finish_mutation(cx, s, cx.string_len(value) == 0)?;
                            return Ok(Local::undefined());
                        }
                    }
                    Find::Multiple(first) => {
                        let span = CompactSpan {
                            write_from: first + 2,
                            read_from: first + 2,
                            len,
                            flags0,
                        };
                        if stage_and_compact(cx, s, list, span, &target, Some((first + 1, value)))?
                        {
                            return Ok(Local::undefined());
                        }
                    }
                    Find::No => {}
                }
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

/// `n.headersMethods(env)`: builds `{ append, delete, get, has, set, forEach }` as
/// non-constructor builtin closures sharing `env` in their closure data.
pub(super) fn host_headers_methods<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(env) = args.get(0).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: n.headersMethods needs an array"));
    };
    if cx.get(env, "length")?.as_number() != Some(ENV_LEN as f64) {
        return Err(cx.throw_type_error("ep9_rt: n.headersMethods needs 8 functions"));
    }
    for i in 0..ENV_LEN {
        let f = cx.get_index(env, i)?;
        if !cx.is_callable(f) {
            return Err(cx.throw_type_error("ep9_rt: n.headersMethods needs 8 functions"));
        }
    }
    let out = cx.new_object();
    let specs: [(&str, u32, HostFn); 6] = [
        ("append", 2, host_headers_append),
        ("delete", 1, host_headers_delete),
        ("get", 1, host_headers_get),
        ("has", 1, host_headers_has),
        ("set", 2, host_headers_set),
        ("forEach", 1, host_headers_for_each),
    ];
    for (name, len, f) in specs {
        let method = cx.new_builtin_closure(f, name, len, env);
        cx.create_data_property_or_throw(out, name, method)?;
    }
    Ok(out.into())
}

/// The index of the first lone surrogate of `units`.
fn lone_surrogate(units: &[u16]) -> Option<usize> {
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
        Some(units) => Ok(cx.new_string_utf16(&units)?.into()),
        None => Ok(s.into()),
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
