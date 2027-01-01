// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/util.js (styleText), lib/internal/util/inspect.js
// (stripVTControlCharacters, MIT by Sindre Sorhus as node notes), and lib/internal/streams/utils.js
// (isNodeStream, isReadableStream, isWritableStream), v24.22.1. MIT (THIRD-PARTY-LICENSE, "Node.js").

//! Terminal text functions of `node:util`: `stripVTControlCharacters` and `styleText`.
//!
//! No regular expressions are used: both ANSI escape stripping and hex color parsing are
//! hand-written O(N) scanners that operate directly on Latin1/UTF-16 code units and preserve lone
//! surrogates.

use ep9_vm::{Args, Cx, JsArray, JsObject, JsResult, JsStr, JsString, Local, ToPrimitiveHint};

use super::colors::should_colorize;
use super::inspect_glue::{COLOR_ALIASES, COLOR_CODES, COLOR_NAMES};
use super::{
    ascii_slice, set_slot, slot, util_record_of, validate_boolean, validate_object,
    validate_one_of, validate_string,
};
use crate::node::buffer::check::old_kind;
use crate::node::errors;

old_kind! {
    strip_vt_fn => strip_vt_control_characters;
    style_text_fn => style_text;
}

// ---- stripVTControlCharacters -------------------------------------------------------------------

/// `util.stripVTControlCharacters(str)` (`lib/internal/util/inspect.js`).
fn strip_vt_control_characters<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    validate_string(cx, v, "str")?;
    let Some(s) = v.as_string() else {
        return Ok(v);
    };
    let flat = cx.flatten(s)?;
    match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            if !bytes.iter().any(|&b| b == 0x1b || b == 0x9b) {
                return Ok(s.into());
            }
            let out = strip_latin1(bytes);
            Ok(cx.new_string_latin1(&out)?.into())
        }
        JsStr::Utf16(units) => {
            if !units.iter().any(|&u| u == 0x1b || u == 0x9b) {
                return Ok(s.into());
            }
            let out = strip_utf16(units);
            Ok(cx.new_string_utf16(&out)?.into())
        }
    }
}

/// Exact match for `[\dA-PR-TZcf-nq-uy=><~]`.
#[inline]
fn is_csi_final(u: u16) -> bool {
    matches!(
        u,
        0x30..=0x39
            | 0x41..=0x50
            | 0x52..=0x54
            | 0x5A
            | 0x63
            | 0x66..=0x6E
            | 0x71..=0x75
            | 0x79
            | 0x3D
            | 0x3E
            | 0x3C
            | 0x7E
    )
}

/// Exact match for `[\[\]()#;?]`.
#[inline]
fn is_csi_prefix(u: u16) -> bool {
    matches!(u, 0x5B | 0x5D | 0x28 | 0x29 | 0x23 | 0x3B | 0x3F)
}

/// Length of an ANSI escape match starting at `at` in `units`, or `None` if no match.
/// `no_osc_term` caches once we know no OSC terminator exists anywhere in the remainder, keeping
/// pathological inputs like `"\x1b]".repeat(100_000)` strictly O(N).
fn match_ansi<T: Copy + Into<u16>>(
    units: &[T],
    at: usize,
    no_osc_term: &mut bool,
) -> Option<usize> {
    let first: u16 = (*units.get(at)?).into();
    if first != 0x1b && first != 0x9b {
        return None;
    }
    let len = units.len();
    // Alternative 1: `(?:\u001B\][\s\S]*?(?:\u0007|\u001B\u005C|\u009C))`
    if !*no_osc_term && first == 0x1b && units.get(at + 1).is_some_and(|&u| u.into() == b']' as u16)
    {
        let mut j = at + 2;
        while j < len {
            let u: u16 = match units.get(j) {
                Some(&x) => x.into(),
                None => break,
            };
            if u == 0x07 || u == 0x9c {
                return Some(j + 1 - at);
            }
            if u == 0x1b && units.get(j + 1).is_some_and(|&x| x.into() == 0x5c) {
                return Some(j + 2 - at);
            }
            j += 1;
        }
        *no_osc_term = true;
    }

    // Alternative 2: `[\u001B\u009B][\[\]()#;?]*(?:\d{1,4}(?:[;:]\d{0,4})*)?[\dA-PR-TZcf-nq-uy=><~]`
    let mut p = at + 1;
    while units.get(p).is_some_and(|&u| is_csi_prefix(u.into())) {
        p += 1;
    }
    let start_digits = p;
    if units
        .get(p)
        .is_some_and(|&u| matches!(u.into(), 0x30..=0x39))
    {
        // Consume greedy `\d{1,4}`.
        let mut d = 0usize;
        while d < 4
            && units
                .get(p)
                .is_some_and(|&u| matches!(u.into(), 0x30..=0x39))
        {
            p += 1;
            d += 1;
        }
        // Consume greedy `(?:[;:]\d{0,4})*`.
        while units
            .get(p)
            .is_some_and(|&u| u.into() == b';' as u16 || u.into() == b':' as u16)
        {
            p += 1;
            let mut gd = 0usize;
            while gd < 4
                && units
                    .get(p)
                    .is_some_and(|&u| matches!(u.into(), 0x30..=0x39))
            {
                p += 1;
                gd += 1;
            }
        }
        // If next char is final, greedy match succeeds immediately.
        if units.get(p).is_some_and(|&u| is_csi_final(u.into())) {
            return Some(p + 1 - at);
        }
        // Otherwise backtrack over trailing `;` / `:` to the last digit (guaranteed >= start_digits),
        // which serves as the final `\d`.
        while p > start_digits
            && units
                .get(p - 1)
                .is_some_and(|&u| u.into() == b';' as u16 || u.into() == b':' as u16)
        {
            p -= 1;
        }
        return Some(p - at);
    }
    if units.get(p).is_some_and(|&u| is_csi_final(u.into())) {
        return Some(p + 1 - at);
    }
    None
}

fn strip_latin1(bytes: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut no_osc = false;
    let mut i = 0usize;
    let mut last = 0usize;
    while i < bytes.len() {
        let b = match bytes.get(i) {
            Some(&x) => x,
            None => break,
        };
        if (b == 0x1b || b == 0x9b)
            && let Some(m) = match_ansi(bytes, i, &mut no_osc)
        {
            if let Some(chunk) = bytes.get(last..i) {
                out.extend_from_slice(chunk);
            }
            i += m;
            last = i;
            continue;
        }
        i += 1;
    }
    if let Some(tail) = bytes.get(last..) {
        out.extend_from_slice(tail);
    }
    out
}

pub(in crate::node) fn strip_utf16(units: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::with_capacity(units.len());
    let mut no_osc = false;
    let mut i = 0usize;
    let mut last = 0usize;
    while i < units.len() {
        let u = match units.get(i) {
            Some(&x) => x,
            None => break,
        };
        if (u == 0x1b || u == 0x9b)
            && let Some(m) = match_ansi(units, i, &mut no_osc)
        {
            if let Some(chunk) = units.get(last..i) {
                out.extend_from_slice(chunk);
            }
            i += m;
            last = i;
            continue;
        }
        i += 1;
    }
    if let Some(tail) = units.get(last..) {
        out.extend_from_slice(tail);
    }
    out
}

// ---- styleText ----------------------------------------------------------------------------------

/// Compile-time 128-slot open-addressed index over `COLOR_NAMES` and `COLOR_ALIASES`
/// (zero static pointer relocations, single source of truth, O(1) lookup on hot `styleText`).
/// Each slot holds `(packed_start, len, code_idx)` where bit 15 of `packed_start` selects
/// `COLOR_ALIASES` vs `COLOR_NAMES` and `len == 0` marks an empty slot.
#[expect(
    clippy::indexing_slicing,
    reason = "compile-time const table builder over static COLOR_NAMES and COLOR_ALIASES"
)]
const fn build_color_index() -> [(u16, u8, u8); 128] {
    const fn hash_at(bytes: &[u8], start: usize, len: usize) -> usize {
        let mut h = len as u32;
        let mut i = 0;
        while i < len {
            h = h.wrapping_mul(31).wrapping_add(bytes[start + i] as u32);
            i += 1;
        }
        (h as usize) & 127
    }
    const fn eq_at(a: &[u8], a_start: usize, b: &[u8], b_start: usize, len: usize) -> bool {
        let mut i = 0;
        while i < len {
            if a[a_start + i] != b[b_start + i] {
                return false;
            }
            i += 1;
        }
        true
    }
    const fn insert(
        table: &mut [(u16, u8, u8); 128],
        src: &[u8],
        start: usize,
        len: usize,
        is_alias: bool,
        code_idx: u8,
    ) {
        let mut slot = hash_at(src, start, len);
        let packed = (start as u16) | if is_alias { 0x8000 } else { 0 };
        while table[slot].1 != 0 {
            slot = (slot + 1) & 127;
        }
        table[slot] = (packed, len as u8, code_idx);
    }
    const fn base_index(src: &[u8], start: usize, len: usize) -> u8 {
        let names = COLOR_NAMES.as_bytes();
        let mut pos = 0;
        let mut idx = 0u8;
        while pos <= names.len() {
            let mut end = pos;
            while end < names.len() && names[end] != 0 {
                end += 1;
            }
            if end - pos == len && eq_at(names, pos, src, start, len) {
                return idx;
            }
            idx += 1;
            pos = end + 1;
        }
        0xff
    }

    let mut table = [(0u16, 0u8, 0u8); 128];
    let names = COLOR_NAMES.as_bytes();
    let mut pos = 0;
    let mut idx = 0u8;
    while pos <= names.len() {
        let mut end = pos;
        while end < names.len() && names[end] != 0 {
            end += 1;
        }
        if end > pos {
            insert(&mut table, names, pos, end - pos, false, idx);
        }
        idx += 1;
        pos = end + 1;
    }
    let aliases = COLOR_ALIASES.as_bytes();
    let mut apos = 0;
    while apos <= aliases.len() {
        let mut eq = apos;
        while eq < aliases.len() && aliases[eq] != b'=' && aliases[eq] != 0 {
            eq += 1;
        }
        let mut end = eq;
        while end < aliases.len() && aliases[end] != 0 {
            end += 1;
        }
        if eq < aliases.len() && aliases[eq] == b'=' {
            let al_start = eq + 1;
            let code_idx = base_index(aliases, apos, eq - apos);
            if end > al_start && code_idx != 0xff {
                insert(
                    &mut table,
                    aliases,
                    al_start,
                    end - al_start,
                    true,
                    code_idx,
                );
            }
        }
        apos = end + 1;
    }
    table
}

const COLOR_INDEX: [(u16, u8, u8); 128] = build_color_index();

/// Static O(1) lookup for the 56 built-in named styles (44 colors + 12 aliases), reusing
/// `inspect_glue::{COLOR_NAMES, COLOR_CODES, COLOR_ALIASES}` with zero relocations.
fn default_color_codes(name: &[u8]) -> Option<(u8, u8)> {
    let mut h = name.len() as u32;
    for &b in name {
        h = h.wrapping_mul(31).wrapping_add(u32::from(b));
    }
    let mut slot = (h as usize) & 127;
    loop {
        let &(packed, len, code_idx) = COLOR_INDEX.get(slot)?;
        if len == 0 {
            return None;
        }
        let src = if packed & 0x8000 != 0 {
            COLOR_ALIASES.as_bytes()
        } else {
            COLOR_NAMES.as_bytes()
        };
        let start = usize::from(packed & 0x7fff);
        if src.get(start..start + usize::from(len)) == Some(name) {
            return COLOR_CODES.get(usize::from(code_idx)).copied();
        }
        slot = (slot + 1) & 127;
    }
}

/// Formats `"\x1b[<n>m"` into a fixed 6-byte array without `core::fmt` overhead.
#[inline]
fn fmt_sgr_bytes(n: u8) -> ([u8; 6], usize) {
    if n >= 100 {
        (
            [
                0x1b,
                b'[',
                b'0' + (n / 100),
                b'0' + ((n / 10) % 10),
                b'0' + (n % 10),
                b'm',
            ],
            6,
        )
    } else if n >= 10 {
        ([0x1b, b'[', b'0' + (n / 10), b'0' + (n % 10), b'm', 0], 5)
    } else {
        ([0x1b, b'[', b'0' + n, b'm', 0, 0], 4)
    }
}

#[inline]
fn push_u8_dec(n: u8, buf: &mut [u8; 20], pos: &mut usize) {
    let mut push = |b: u8| {
        if let Some(slot) = buf.get_mut(*pos) {
            *slot = b;
            *pos += 1;
        }
    };
    if n >= 100 {
        push(b'0' + (n / 100));
        push(b'0' + ((n / 10) % 10));
        push(b'0' + (n % 10));
    } else if n >= 10 {
        push(b'0' + (n / 10));
        push(b'0' + (n % 10));
    } else {
        push(b'0' + n);
    }
}

/// Parses `#RGB` or `#RRGGBB` (no regex).
fn parse_hex_color(bytes: &[u8]) -> Option<(u8, u8, u8)> {
    if bytes.first() != Some(&b'#') {
        return None;
    }
    let hex_digit = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    match bytes.len() {
        4 => {
            let r = hex_digit(*bytes.get(1)?)?;
            let g = hex_digit(*bytes.get(2)?)?;
            let b = hex_digit(*bytes.get(3)?)?;
            Some((r * 17, g * 17, b * 17))
        }
        7 => {
            let r = hex_digit(*bytes.get(1)?)? * 16 + hex_digit(*bytes.get(2)?)?;
            let g = hex_digit(*bytes.get(3)?)? * 16 + hex_digit(*bytes.get(4)?)?;
            let b = hex_digit(*bytes.get(5)?)? * 16 + hex_digit(*bytes.get(6)?)?;
            Some((r, g, b))
        }
        _ => None,
    }
}

/// Formats `"\x1b[38;2;<r>;<g>;<b>m"` into a 20-byte stack buffer without `core::fmt`.
fn fmt_rgb_open(r: u8, g: u8, b: u8, buf: &mut [u8; 20]) -> &[u8] {
    if let Some(head) = buf.get_mut(..7) {
        head.copy_from_slice(b"\x1b[38;2;");
    }
    let mut pos = 7usize;
    push_u8_dec(r, buf, &mut pos);
    if let Some(s) = buf.get_mut(pos) {
        *s = b';';
        pos += 1;
    }
    push_u8_dec(g, buf, &mut pos);
    if let Some(s) = buf.get_mut(pos) {
        *s = b';';
        pos += 1;
    }
    push_u8_dec(b, buf, &mut pos);
    if let Some(s) = buf.get_mut(pos) {
        *s = b'm';
        pos += 1;
    }
    buf.get(..pos).unwrap_or_default()
}

/// Applies `open + replaceCloseCode(text, close, open, keep_close) + close` for ASCII `open`/`close`:
/// - short Latin-1 with no interior close sequence uses a 256-byte stack buffer (zero heap allocs);
/// - strings with interior closes, UTF-16, or > 256 bytes delegate to `replace_close_js` + `concat_all`
///   (VM SIMD `string_index_of`, bounded interrupt polling, zero-copy slices).
fn wrap_ascii_style<'s>(
    cx: &mut Cx<'s>,
    text: Local<'s, JsString>,
    open: &[u8],
    close: &[u8],
    keep_close: bool,
) -> JsResult<Local<'s, JsString>> {
    let total = open.len() + cx.string_len(text) + close.len();
    if total <= 256 {
        let flat = cx.flatten(text)?;
        if let JsStr::Latin1(bytes) = cx.json_units(flat) {
            let has_close = !close.is_empty()
                && bytes.len() > close.len()
                && close.first().is_some_and(|b| bytes.contains(b));
            if !has_close {
                let mut stack = [0u8; 256];
                if let Some(s) = stack.get_mut(..open.len()) {
                    s.copy_from_slice(open);
                }
                if let Some(s) = stack.get_mut(open.len()..open.len() + bytes.len()) {
                    s.copy_from_slice(bytes);
                }
                if let Some(s) = stack.get_mut(open.len() + bytes.len()..total) {
                    s.copy_from_slice(close);
                }
                return cx.new_string_latin1(stack.get(..total).unwrap_or_default());
            }
        }
    }
    let open_js = cx.new_string_latin1(open)?;
    let close_js = cx.new_string_latin1(close)?;
    let processed = replace_close_js(cx, text, close_js, open_js, keep_close)?;
    cx.concat_all(&[open_js, processed, close_js])
}

/// Replaces interior occurrences of `close_seq` in `text` on JS strings (used when `inspect.colors`
/// holds custom non-ASCII values, stacked formats, or interior close sequences).
fn replace_close_js<'s>(
    cx: &mut Cx<'s>,
    text: Local<'s, JsString>,
    close_seq: Local<'s, JsString>,
    open_seq: Local<'s, JsString>,
    keep_close: bool,
) -> JsResult<Local<'s, JsString>> {
    let close_len = cx.string_len(close_seq);
    let text_len = cx.string_len(text);
    if close_len == 0 || text_len <= close_len {
        return Ok(text);
    }
    let Some(mut idx) = cx.string_index_of(text, close_seq, 0)? else {
        return Ok(text);
    };
    if idx + close_len >= text_len {
        return Ok(text);
    }
    let repl = if keep_close {
        cx.string_concat(close_seq, open_seq)?
    } else {
        open_seq
    };
    let mut result: Option<Local<'s, JsString>> = None;
    let mut last = 0usize;
    let mut steps = 0usize;
    loop {
        steps += 1;
        if steps & 0xff == 0 {
            cx.poll_interrupt_now()?;
        }
        let after = idx + close_len;
        if after < text_len {
            let head = cx.substring(text, last, idx)?;
            result = Some(match result {
                None => cx.string_concat(head, repl)?,
                Some(prev) => cx.concat_all(&[prev, head, repl])?,
            });
            last = after;
        } else {
            break;
        }
        match cx.string_index_of(text, close_seq, last)? {
            Some(next) => idx = next,
            None => break,
        }
    }
    let tail = cx.substring(text, last, text_len)?;
    match result {
        None => Ok(text),
        Some(r) => cx.string_concat(r, tail),
    }
}

/// Checks once (on the first fast-path `styleText` call) whether `inspect.colors` still matches
/// node's initial 56 entries. Publishes the cache object BEFORE reading `inspect.colors` or
/// enumerating its keys so any reentrant getter or Proxy `ownKeys` trap calling `styleText` does
/// not restart initialization; replaces it with `true` once the zero-getter default check passes.
#[cold]
#[inline(never)]
fn init_style_cache<'s>(cx: &mut Cx<'s>, util_rec: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    let cache = cx.new_object_with_proto(Local::null());
    set_slot(cx, util_rec, slot::STYLE_CACHE, cache.into())?;

    let inspect = cx
        .dense_element(util_rec, slot::INSPECT)
        .unwrap_or(Local::undefined());
    let colors = cx.get_v(inspect, "colors")?;
    let Some(colors_obj) = colors.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: inspect.colors is not an object"));
    };
    let names = cx.own_property_keys(colors_obj)?;
    let n = cx.array_length(names).unwrap_or(0);

    // Check if `colors_obj` has the exact 56 unmodified default entries (no Proxy, no extras).
    let untouched = !cx.is_proxy(colors_obj) && is_default_colors(cx, colors_obj, names, n)?;
    if untouched {
        let marker = Local::boolean(true);
        set_slot(cx, util_rec, slot::STYLE_CACHE, marker)?;
        return Ok(marker);
    }

    // Customized `inspect.colors`: populate the already-published null-proto cache object.
    for i in 0..n {
        let k = cx.get_index(names, i)?;
        if !k.is_string() {
            continue;
        }
        let key = cx.to_property_key(k)?;
        let codes = cx.get(colors_obj, key)?;
        if cx.to_boolean(codes) {
            let entry = make_js_style_entry(cx, codes)?;
            cx.create_data_property_or_throw(cache, key, entry)?;
        }
    }
    Ok(cache.into())
}

fn is_default_colors<'s>(
    cx: &mut Cx<'s>,
    colors_obj: Local<'s, JsObject>,
    names: Local<'s, JsArray>,
    n: u64,
) -> JsResult<bool> {
    if n != 56 {
        return Ok(false);
    }
    // Check the 44 base entries.
    for (idx, (want_name, (want_open, want_close))) in
        COLOR_NAMES.split('\0').zip(COLOR_CODES).enumerate()
    {
        let k = cx.get_index(names, idx as u64)?;
        let Some(ks) = k.as_string() else {
            return Ok(false);
        };
        if cx.to_rust_string(ks)? != want_name {
            return Ok(false);
        }
        let key = cx.to_property_key(k)?;
        let Some(desc) = cx.get_own_property(colors_obj, key)? else {
            return Ok(false);
        };
        let Some(arr) = desc.value.and_then(|v| v.as_array()) else {
            return Ok(false);
        };
        if cx.is_proxy(arr) || cx.dense_length(arr) != Some(2) {
            return Ok(false);
        }
        let c0 = cx.dense_element(arr, 0).and_then(|v| v.as_number());
        let c1 = cx.dense_element(arr, 1).and_then(|v| v.as_number());
        if c0 != Some(f64::from(want_open)) || c1 != Some(f64::from(want_close)) {
            return Ok(false);
        }
    }
    // Check the 12 alias entries without invoking any JS getters: each must still be our
    // unmodified `color_alias_get` accessor bound to the exact expected target key.
    for (offset, entry) in COLOR_ALIASES.split('\0').enumerate() {
        let Some((target, alias)) = entry.split_once('=') else {
            return Ok(false);
        };
        let k = cx.get_index(names, (44 + offset) as u64)?;
        let Some(ks) = k.as_string() else {
            return Ok(false);
        };
        if cx.to_rust_string(ks)? != alias {
            return Ok(false);
        }
        let key = cx.to_property_key(k)?;
        let Some(desc) = cx.get_own_property(colors_obj, key)? else {
            return Ok(false);
        };
        if desc.value.is_some() {
            return Ok(false);
        }
        let Some(getter) = desc.get else {
            return Ok(false);
        };
        if !cx.runs_host(getter, super::inspect_glue::color_alias_get) {
            return Ok(false);
        }
        let Some(getter_fn) = getter.downcast::<ep9_vm::JsFunction>() else {
            return Ok(false);
        };
        let Some(target_s) = cx.closure_data(getter_fn).as_string() else {
            return Ok(false);
        };
        if cx.to_rust_string(target_s)? != target {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `[openSeq, closeSeq, keepClose]` record from a JS `codes` pair.
/// Matches JS `'\u001b[' + codes[0] + 'm'` then `'\u001b[' + codes[1] + 'm'` order and
/// `ToPrimitive(Hint::Default)` addition coercion semantics.
fn make_js_style_entry<'s>(cx: &mut Cx<'s>, codes: Local<'s>) -> JsResult<Local<'s, JsArray>> {
    let esc = cx.new_string("\u{001b}[")?;
    let m = cx.new_string("m")?;
    let open_num = cx.get_v(codes, "0")?;
    let open_prim = cx.to_primitive(open_num, ToPrimitiveHint::Default)?;
    let open_s = cx.to_string(open_prim)?;
    let open_seq = cx.concat_all(&[esc, open_s, m])?;
    let close_num = cx.get_v(codes, "1")?;
    let close_prim = cx.to_primitive(close_num, ToPrimitiveHint::Default)?;
    let close_s = cx.to_string(close_prim)?;
    let close_seq = cx.concat_all(&[esc, close_s, m])?;
    let keep = open_num.as_number() == Some(2.0) || open_num.as_number() == Some(1.0);
    Ok(cx.new_record(&[open_seq.into(), close_seq.into(), Local::boolean(keep)]))
}

/// `util.styleText(format, text, options)` (`lib/util.js`).
fn style_text<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let util_rec = util_record_of(cx, &args)?;
    let format = args.get(0);
    let text = args.get(1);
    let options = args.get(2);

    // `const validateStream = options?.validateStream ?? true;`
    let validate_stream = if options.is_undefined_or_null() {
        Local::boolean(true)
    } else {
        let key = cx
            .dense_element(util_rec, slot::KEY_VALIDATE_STREAM)
            .and_then(|v| cx.as_key(v))
            .unwrap_or_else(|| cx.key("validateStream"));
        let v = cx.get_v(options, key)?;
        if v.is_undefined_or_null() {
            Local::boolean(true)
        } else {
            v
        }
    };

    // Fast path: single format string with `!validateStream` and string `text`.
    if !cx.to_boolean(validate_stream)
        && let Some(fmt_s) = format.as_string()
        && let Some(text_s) = text.as_string()
    {
        let cache = match cx.dense_element(util_rec, slot::STYLE_CACHE) {
            Some(c) if !c.is_undefined() => c,
            _ => init_style_cache(cx, util_rec)?,
        };
        let flat_fmt = cx.flatten(fmt_s)?;
        let mut ascii_buf = [0u8; 32];
        let units = cx.json_units(flat_fmt);
        let (is_none, is_hash, def_codes, hex_rgb) = match ascii_slice(units, &mut ascii_buf) {
            Some(fmt_bytes) => {
                if fmt_bytes == b"none" {
                    (true, false, None, None)
                } else if fmt_bytes.first() == Some(&b'#') {
                    (false, true, None, parse_hex_color(fmt_bytes))
                } else {
                    (false, false, default_color_codes(fmt_bytes), None)
                }
            }
            None => (
                false,
                matches!(units, JsStr::Utf16(u) if u.first() == Some(&(b'#' as u16))),
                None,
                None,
            ),
        };
        if is_none {
            return Ok(text_s.into());
        }
        if cache.as_bool() == Some(true) {
            if is_hash {
                if let Some((r, g, b)) = hex_rgb {
                    let mut obuf = [0u8; 20];
                    let open = fmt_rgb_open(r, g, b, &mut obuf);
                    return Ok(wrap_ascii_style(cx, text_s, open, b"\x1b[39m", false)?.into());
                }
            } else if let Some((open_n, close_n)) = def_codes {
                let (obuf, olen) = fmt_sgr_bytes(open_n);
                let (cbuf, clen) = fmt_sgr_bytes(close_n);
                let open = obuf.get(..olen).unwrap_or_default();
                let close = cbuf.get(..clen).unwrap_or_default();
                let keep = open_n == 1 || open_n == 2;
                return Ok(wrap_ascii_style(cx, text_s, open, close, keep)?.into());
            }
        } else {
            // Customized `inspect.colors`: check cached entries (including custom `#...` keys)
            // BEFORE hex parsing, matching node's `styleFormatCache[format]` lookup order.
            if let Some(cache_obj) = cache.as_object() {
                let key = cx.to_property_key(fmt_s)?;
                let entry = cx.get(cache_obj, key)?;
                if let Some(arr) = entry.as_array()
                    && let (Some(open_s), Some(close_s)) = (
                        cx.dense_element(arr, 0).and_then(|v| v.as_string()),
                        cx.dense_element(arr, 1).and_then(|v| v.as_string()),
                    )
                {
                    let keep = cx.dense_element(arr, 2).and_then(|v| v.as_bool()) == Some(true);
                    let processed = replace_close_js(cx, text_s, close_s, open_s, keep)?;
                    return Ok(cx.concat_all(&[open_s, processed, close_s])?.into());
                }
            }
            if let Some((r, g, b)) = hex_rgb {
                let mut obuf = [0u8; 20];
                let open = fmt_rgb_open(r, g, b, &mut obuf);
                return Ok(wrap_ascii_style(cx, text_s, open, b"\x1b[39m", false)?.into());
            }
        }
    }

    style_text_slow(cx, util_rec, format, text, options, validate_stream)
}

#[inline(never)]
fn style_text_slow<'s>(
    cx: &mut Cx<'s>,
    util_rec: Local<'s, JsArray>,
    format: Local<'s>,
    text: Local<'s>,
    options: Local<'s>,
    validate_stream: Local<'s>,
) -> JsResult<Local<'s>> {
    validate_string(cx, text, "text")?;
    if !options.is_undefined() {
        validate_object(cx, options, "options")?;
    }
    validate_boolean(cx, validate_stream, "options.validateStream")?;

    let mut skip_colorize = false;
    if validate_stream.as_bool() == Some(true) {
        let process = cx
            .dense_element(util_rec, slot::PROCESS)
            .unwrap_or(Local::undefined());
        let given = if options.is_undefined() {
            Local::undefined()
        } else {
            cx.get_v(options, "stream")?
        };
        let stream = if given.is_undefined_or_null() {
            cx.get_v(process, "stdout")?
        } else {
            given
        };
        if !given.is_undefined_or_null()
            && !is_readable_stream(cx, stream)?
            && !is_writable_stream(cx, stream)?
            && !is_node_stream(cx, stream)?
        {
            return Err(errors::invalid_arg_type(
                cx,
                &"stream".into(),
                &[
                    "ReadableStream".into(),
                    "WritableStream".into(),
                    "Stream".into(),
                ],
                stream,
            ));
        }
        skip_colorize = !should_colorize(cx, process, stream)?;
    }

    let Some(text_s) = text.as_string() else {
        return Ok(text);
    };
    // Classify `format` before reading `inspect.colors` so a revoked Proxy rejects first,
    // matching node's `ArrayIsArray(format) ? format : [format]` before reading `inspect.colors`.
    let formats = if format.is_object() && cx.is_array_or_throw(format)? {
        format
    } else {
        let arr = cx.new_array();
        cx.create_data_property_index_or_throw(arr, 0, format)?;
        arr.into()
    };

    let inspect = cx
        .dense_element(util_rec, slot::INSPECT)
        .unwrap_or(Local::undefined());
    let colors = cx.get_v(inspect, "colors")?;

    let mut open_codes = cx.new_string("")?;
    let mut close_codes = cx.new_string("")?;
    let mut processed = text_s;

    let mut it = cx.get_iterator(formats)?;
    while let Some(key) = cx.iterator_step_value(&mut it)? {
        if let Err(t) = apply_style_key(
            cx,
            inspect,
            colors,
            key,
            skip_colorize,
            &mut open_codes,
            &mut close_codes,
            &mut processed,
        ) {
            return cx.iterator_close(&it, Err(t));
        }
    }

    if skip_colorize {
        return Ok(text_s.into());
    }
    Ok(cx.concat_all(&[open_codes, processed, close_codes])?.into())
}

#[expect(clippy::too_many_arguments, reason = "styleText loop step state")]
fn apply_style_key<'s>(
    cx: &mut Cx<'s>,
    inspect: Local<'s>,
    colors: Local<'s>,
    key: Local<'s>,
    skip_colorize: bool,
    open_codes: &mut Local<'s, JsString>,
    close_codes: &mut Local<'s, JsString>,
    processed: &mut Local<'s, JsString>,
) -> JsResult<()> {
    if let Some(ks) = key.as_string() {
        let flat = cx.flatten(ks)?;
        let mut ascii_buf = [0u8; 32];
        let units = cx.json_units(flat);
        if let Some(bytes) = ascii_slice(units, &mut ascii_buf) {
            if bytes == b"none" {
                return Ok(());
            }
            if bytes.first() == Some(&b'#') {
                let Some((r, g, b)) = parse_hex_color(bytes) else {
                    return Err(errors::invalid_arg_value(
                        cx,
                        &"format".into(),
                        key,
                        &"must be a valid hex color (#RGB or #RRGGBB)".into(),
                    ));
                };
                if skip_colorize {
                    return Ok(());
                }
                let mut obuf = [0u8; 20];
                let open_s = cx.new_string_latin1(fmt_rgb_open(r, g, b, &mut obuf))?;
                let close_s = cx.new_string_latin1(b"\x1b[39m")?;
                *open_codes = cx.string_concat(*open_codes, open_s)?;
                *close_codes = cx.string_concat(close_s, *close_codes)?;
                *processed = replace_close_js(cx, *processed, close_s, open_s, false)?;
                return Ok(());
            }
        } else if let JsStr::Utf16(u) = units
            && u.first() == Some(&(b'#' as u16))
        {
            return Err(errors::invalid_arg_value(
                cx,
                &"format".into(),
                key,
                &"must be a valid hex color (#RGB or #RRGGBB)".into(),
            ));
        }
    }

    if colors.is_undefined_or_null() {
        return Err(cx.throw_type_error(if colors.is_null() {
            "Cannot read properties of null"
        } else {
            "Cannot read properties of undefined"
        }));
    }
    let prop_key = cx.to_property_key(key)?;
    let codes = cx.get_v(colors, prop_key)?;
    if !cx.to_boolean(codes) {
        let cur_colors = cx.get_v(inspect, "colors")?;
        let names = own_string_names(cx, cur_colors)?;
        validate_one_of(cx, key, "format", names)?;
    }
    let entry = make_js_style_entry(cx, codes)?;
    if let (Some(open_s), Some(close_s)) = (
        cx.dense_element(entry, 0).and_then(|v| v.as_string()),
        cx.dense_element(entry, 1).and_then(|v| v.as_string()),
    ) {
        let keep = cx.dense_element(entry, 2).and_then(|v| v.as_bool()) == Some(true);
        *open_codes = cx.string_concat(*open_codes, open_s)?;
        *close_codes = cx.string_concat(close_s, *close_codes)?;
        *processed = replace_close_js(cx, *processed, close_s, open_s, keep)?;
    }
    Ok(())
}

/// `Object.getOwnPropertyNames(obj)` as a dense `JsArray`.
fn own_string_names<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsArray>> {
    let obj = cx.to_object(v)?;
    let all = cx.own_property_keys(obj)?;
    let len = cx.array_length(all).unwrap_or(0);
    let out = cx.new_array();
    let mut j = 0u64;
    for i in 0..len {
        let k = cx.get_index(all, i)?;
        if k.is_string() {
            cx.create_data_property_index_or_throw(out, j, k)?;
            j += 1;
        }
    }
    Ok(out)
}

// ---- stream duck-type checks (lib/internal/streams/utils.js) ------------------------------------

fn is_node_stream<'s>(cx: &mut Cx<'s>, obj: Local<'s>) -> JsResult<bool> {
    if !cx.to_boolean(obj) {
        return Ok(false);
    }
    let rs = cx.get_v(obj, "_readableState")?;
    if cx.to_boolean(rs) {
        return Ok(true);
    }
    let ws = cx.get_v(obj, "_writableState")?;
    if cx.to_boolean(ws) {
        return Ok(true);
    }
    if cx.get_v(obj, "write")?.is_callable() && cx.get_v(obj, "on")?.is_callable() {
        return Ok(true);
    }
    Ok(cx.get_v(obj, "pipe")?.is_callable() && cx.get_v(obj, "on")?.is_callable())
}

fn is_readable_stream<'s>(cx: &mut Cx<'s>, obj: Local<'s>) -> JsResult<bool> {
    Ok(cx.to_boolean(obj)
        && !is_node_stream(cx, obj)?
        && cx.get_v(obj, "pipeThrough")?.is_callable()
        && cx.get_v(obj, "getReader")?.is_callable()
        && cx.get_v(obj, "cancel")?.is_callable())
}

fn is_writable_stream<'s>(cx: &mut Cx<'s>, obj: Local<'s>) -> JsResult<bool> {
    Ok(cx.to_boolean(obj)
        && !is_node_stream(cx, obj)?
        && cx.get_v(obj, "getWriter")?.is_callable()
        && cx.get_v(obj, "abort")?.is_callable())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_str(s: &str) -> String {
        let units: Vec<u16> = s.encode_utf16().collect::<Vec<u16>>();
        let out = strip_utf16(&units);
        String::from_utf16(&out).unwrap_or_default()
    }

    #[test]
    fn strip_vt_matches_ansi_regex() {
        for (input, want) in [
            ("plain", "plain"),
            ("\x1b[31mred\x1b[39m", "red"),
            ("\x1b[0;33;49;3;9;4mbar\x1b[0m", "bar"),
            ("\x1b[38:2:255:0:0mHello\x1b[0m", "Hello"),
            ("\x1b]8;;http://x\x07link\x1b]8;;\x07", "link"),
            ("\x1b]8;;http://x\x1b\\link\x1b]8;;\x1b\\", "link"),
            ("\x1b]8;;http://x\u{9c}link\x1b]8;;\u{9c}", "link"),
            (
                "\x1b]8;;https://example.com/no-terminator",
                "ttps://example.com/no-terminator",
            ),
            ("\u{9b}1mcsi", "csi"),
            // Backtracking edge cases
            ("\x1b[1", ""),
            ("\x1b[12", ""),
            ("\x1b[1;", ";"),
            ("\x1b[1;2;", ";"),
            ("\x1b[1;;2;!", ";!"),
            ("\x1b[123456", "6"),
            ("\x1b[1234;!", ";!"),
            ("\x1b[1;23456", ""),
            ("\x1b[1;2345!", "!"),
            // Pathological unterminated OSC: must stay linear.
            ("\x1b]\x1b]\x1b]", "\x1b]\x1b]\x1b]"),
        ] {
            assert_eq!(strip_str(input), want, "input={input:?}");
            if input.is_ascii() {
                assert_eq!(
                    strip_latin1(input.as_bytes()),
                    want.as_bytes(),
                    "latin1={input:?}"
                );
            }
        }
    }

    #[test]
    fn hex_parser_matches_node() {
        assert_eq!(parse_hex_color(b"#0f0"), Some((0, 255, 0)));
        assert_eq!(parse_hex_color(b"#ff8800"), Some((255, 136, 0)));
        assert_eq!(parse_hex_color(b"#AbC"), Some((0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_hex_color(b"#12"), None);
        assert_eq!(parse_hex_color(b"#1234"), None);
        assert_eq!(parse_hex_color(b"#12345g"), None);
        assert_eq!(parse_hex_color(b"ff8800"), None);
    }

    #[test]
    fn default_color_index_covers_all_56_entries() {
        let mut count = 0usize;
        for (name, &want) in COLOR_NAMES.split('\0').zip(COLOR_CODES.iter()) {
            assert_eq!(default_color_codes(name.as_bytes()), Some(want), "{name}");
            count += 1;
        }
        for entry in COLOR_ALIASES.split('\0') {
            let Some((tgt, alias)) = entry.split_once('=') else {
                continue;
            };
            let want = default_color_codes(tgt.as_bytes());
            assert!(want.is_some(), "missing target {tgt}");
            assert_eq!(default_color_codes(alias.as_bytes()), want, "{alias}");
            count += 1;
        }
        assert_eq!(count, 56);
        assert_eq!(default_color_codes(b""), None);
        assert_eq!(default_color_codes(b"none"), None);
        assert_eq!(default_color_codes(b"RED"), None);
    }
}
