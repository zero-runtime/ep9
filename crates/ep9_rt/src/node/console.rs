//! `console` (lane L5 design section 8, stage 3: Rust): `log`, `info`, `debug` to stdout;
//! `error`, `warn` to stderr; `dir` and `assert`. The text is node's `util.format`
//! (`format_with`, node's `formatWithOptionsInternal`; `util.format` and
//! `util.formatWithOptions` call it too) on `inspect.rs`. On a terminal, or with FORCE_COLOR, the
//! values have colors (`colored`). A write goes to the file at once if no program can see a
//! difference, else through `process.stdout` or `process.stderr` (`stdio.rs`).
//! `table`, `time`, `count`, `group` and `trace` are in `console_state.rs`, the class `Console` in
//! `console_class.rs`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, FlatStr, HostFn, JsKey, JsObject, JsResult, JsStr, JsString, JsonText, Local,
    PropertyDescriptor,
};

use super::inspect::{self, Options, bigint_text, has_builtin_to_string, number_text};
use super::{console_class, console_state, diagnostics_channel, shared};

/// Cached `K.mods["ep9:inspect"]` record and pre-interned `"defaults"`, `"colors"`, and
/// `"numericSeparator"` keys so hot `util.format` calls avoid `K.mods` lookups and key interning
/// while still seeing live mutations to `util.inspect.defaultOptions` (including lazy creation).
#[derive(Clone, Copy)]
pub(crate) struct FormatCache<'s> {
    inspect_rec: Option<Local<'s, JsObject>>,
    k_defaults: Option<Local<'s, JsKey>>,
    k_colors: Option<Local<'s, JsKey>>,
    k_num_sep: Option<Local<'s, JsKey>>,
}

impl<'s> FormatCache<'s> {
    pub(crate) const fn none() -> FormatCache<'s> {
        FormatCache {
            inspect_rec: None,
            k_defaults: None,
            k_colors: None,
            k_num_sep: None,
        }
    }

    pub(crate) const fn new(
        inspect_rec: Option<Local<'s, JsObject>>,
        k_defaults: Option<Local<'s, JsKey>>,
        k_colors: Option<Local<'s, JsKey>>,
        k_num_sep: Option<Local<'s, JsKey>>,
    ) -> FormatCache<'s> {
        FormatCache {
            inspect_rec,
            k_defaults,
            k_colors,
            k_num_sep,
        }
    }
}

/// Max string length accepted by VM `JsonText` (mirrors `ep9_vm::string::MAX_STRING_LENGTH`).
const MAX_JSON_LEN: usize = (1 << 29) - 24;
/// Max length of a single string field handled by the direct `%j` fast path before delegating to
/// `try_stringify_slow` for exact `RangeError` overflow semantics.
const FAST_JSON_STR_CAP: usize = 1_000_000;
/// Max own enumerable fields handled by the direct `%j` fast path.
const FAST_JSON_FIELDS: usize = 16;

/// The methods that [`log`] runs. Their channels have the names of the first five: `console.log` ..
const LOGS: usize = 6;
pub(super) const CHANNELS: [&str; LOGS - 1] = [
    "console.log",
    "console.info",
    "console.debug",
    "console.error",
    "console.warn",
];
/// The closure data of a method is its stream and, above this bit, its place in the table.
const AT: i32 = 2;

/// The streams: 1 for stdout, 2 for stderr.
pub(super) const STDOUT: i32 = 1;
pub(super) const STDERR: i32 = 2;

/// node's order of the members.
const ORDER: [&str; 19] = [
    "log",
    "info",
    "debug",
    "warn",
    "error",
    "dir",
    "time",
    "timeEnd",
    "timeLog",
    "trace",
    "assert",
    "clear",
    "count",
    "countReset",
    "group",
    "groupEnd",
    "table",
    "dirxml",
    "groupCollapsed",
];

pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    // (an empty object is between it and Object.prototype: the console standard)
    let proto = cx.new_object();
    let c = cx.new_object_with_proto(proto);
    let logs: [(&str, i32); LOGS] = [
        ("log", STDOUT),
        ("info", STDOUT),
        ("debug", STDOUT),
        ("error", STDERR),
        ("warn", STDERR),
        ("dirxml", STDOUT),
    ];
    let more: [(&str, u32, HostFn); 2] = [("dir", 0, dir), ("assert", 0, assert)];
    for name in ORDER {
        let f = if let Some((i, (_, fd))) = (0..).zip(logs).find(|(_, (n, _))| *n == name) {
            cx.new_builtin_closure(log, name, 0, Local::int32(fd | i << AT))
        } else {
            let mut rest = more.iter().chain(&console_state::METHODS);
            let Some((_, len, f)) = rest.find(|(n, ..)| *n == name) else {
                continue;
            };
            cx.new_builtin_closure(*f, name, *len, Local::undefined())
        };
        cx.create_data_property_or_throw(c, name, f)?;
    }
    console_class::add(cx, k, c)?;
    let tag = inspect::sym_well_known(cx, "toStringTag")?;
    let name = cx.new_string("console")?;
    cx.define_property_or_throw(
        c,
        tag,
        PropertyDescriptor::data(name.into(), false, false, true),
    )?;
    Ok(c)
}

/// Writes `text` and a newline to the stream `fd`; in a group, with its spaces before each line.
pub(super) fn write_line(cx: &mut Cx<'_>, fd: i32, mut text: String) -> JsResult<()> {
    let rt = shared(cx)?;
    let indent = rt.console.indent.get();
    if indent != 0 {
        let spaces = " ".repeat(indent);
        text = format!("{spaces}{}", text.replace('\n', &format!("\n{spaces}")));
    }
    text.push('\n');
    if rt.console.own.get() != 0 && console_class::write_own(cx, &rt, fd, &text)? {
        return Ok(());
    }
    // (to the file at once, or through the stream that the program has in `process`)
    super::stdio::print(cx, &rt, fd, &text)
}

/// node's `kGetInspectOptions`: `{ colors: true }` if the stream `fd` shows colors (a terminal, or
/// FORCE_COLOR). `None` too for the arguments from `from` on that are one string, which gets no color.
/// `quiet`: see [`super::stdio::colors`].
pub(super) fn colored<'s>(
    cx: &mut Cx<'s>,
    fd: i32,
    args: &Args<'s>,
    from: usize,
    quiet: bool,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let one = args.len() <= from + 1;
    if (one && (args.len() <= from || args.get(from).is_string()))
        || !super::stdio::colors(cx, fd, quiet)?
    {
        return Ok(None);
    }
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "colors", Local::boolean(true))?;
    Ok(Some(o))
}

fn log<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee()).as_int32().unwrap_or(STDOUT);
    let fd = data & ((1 << AT) - 1);
    if diagnostics_channel::any(&*shared(cx)?)
        && let Some(name) = CHANNELS.get((data >> AT) as usize)
    {
        diagnostics_channel::tell(cx, name, |cx| {
            let list = cx.new_array();
            for (i, v) in (0..).zip(args.rest(0).iter()) {
                cx.create_data_property_index_or_throw(list, i, v)?;
            }
            Ok(list.into())
        })?;
    }
    // (the text of values that are no objects runs no JS code)
    let quiet = (0..args.len()).all(|i| !args.get(i).is_object());
    let opts = colored(cx, fd, &args, 0, quiet)?;
    let text = format_with(cx, opts, &args, 0);
    if text.is_err() {
        shared(cx)?.stdio.forget();
    }
    write_line(cx, fd, text?)?;
    crate::inspect::console(cx, &args, 0);
    Ok(Local::undefined())
}

/// `console.dir(value, options)`: node's `inspect(object, { customInspect: false, ...options })`
/// (a string too is quoted).
fn dir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let opts = cx.new_object();
    cx.create_data_property_or_throw(opts, "customInspect", Local::boolean(false))?;
    if super::stdio::colors(cx, STDOUT, false)? {
        cx.create_data_property_or_throw(opts, "colors", Local::boolean(true))?;
    }
    let given = args.get(1);
    if !given.is_undefined_or_null() {
        let from = cx.to_object(given)?;
        inspect::copy_data_properties(cx, opts, from)?;
    }
    let o = Options::from_call(cx, 2, opts.into(), Local::undefined(), Local::undefined())?;
    let text = inspect::inspect_with(cx, args.get(0), &o)?;
    write_line(cx, STDOUT, text)?;
    crate::inspect::console(cx, &args, 0);
    Ok(Local::undefined())
}

/// `console.assert(value, ...data)`: nothing if `value` is truthy; else `Assertion failed`
/// (with the data) to stderr.
fn assert<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.to_boolean(args.get(0)) {
        return Ok(Local::undefined());
    }
    let opts = colored(cx, STDERR, &args, 1, false)?;
    let text = if args.len() < 2 {
        "Assertion failed".to_string()
    } else if args.get(1).is_string() {
        format!("Assertion failed: {}", format_with(cx, opts, &args, 1)?)
    } else {
        format!("Assertion failed {}", format_with(cx, opts, &args, 1)?)
    };
    write_line(cx, STDERR, text)?;
    crate::inspect::console(cx, &args, 1);
    Ok(Local::undefined())
}

/// node's `inspect(v, inspectOptions)`: with no options object, as `inspect(v, undefined)`.
fn inspect_opts_js<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s, JsString>> {
    let given: Local<'s> = opts.map_or(Local::undefined(), Into::into);
    let o = Options::from_call(cx, 2, given, Local::undefined(), Local::undefined())?;
    inspect::inspect_with_js(cx, v, &o)
}

/// node's `inspect(v, { ...inspectOptions, <set> })`: the spread copy gets the options `set`.
fn inspect_spread_js<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
    set: &[(&str, Local<'s>)],
) -> JsResult<Local<'s, JsString>> {
    let copy = cx.new_object();
    if let Some(from) = opts {
        inspect::copy_data_properties(cx, copy, from)?;
    }
    for (name, value) in set {
        cx.create_data_property_or_throw(copy, *name, *value)?;
    }
    let o = Options::from_call(cx, 2, copy.into(), Local::undefined(), Local::undefined())?;
    inspect::inspect_with_js(cx, v, &o)
}

/// The text of an argument that is not used by a directive: a string as is, else inspected.
pub(super) fn plain<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
) -> JsResult<String> {
    match v.as_string() {
        Some(s) => cx.to_rust_string(s),
        None => {
            let given: Local<'s> = opts.map_or(Local::undefined(), Into::into);
            let o = Options::from_call(cx, 2, given, Local::undefined(), Local::undefined())?;
            inspect::inspect_with(cx, v, &o)
        }
    }
}

/// Output buffer for [`format_into`]: [`JsonText`] builds a `JsString` directly for `util.format`
/// / `util.formatWithOptions` (preserving lone surrogates), while `String` builds Rust UTF-8
/// directly for `console.log` / `console.assert` without allocating the combined message on the
/// JS heap.
trait FormatSink {
    fn push_ascii(&mut self, bytes: &[u8]);
    fn push_flat_all<'s>(&mut self, cx: &Cx<'s>, flat: Local<'s, FlatStr>, len: usize);
    fn push_flat_slice<'s>(
        &mut self,
        cx: &Cx<'s>,
        flat: Local<'s, FlatStr>,
        start: usize,
        end: usize,
    );
    fn push_js_string<'s>(&mut self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<()>;
    fn push_number_no_color_with_sep<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        sep: bool,
    ) -> JsResult<()>;
    fn push_inspect_opts<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        opts: Option<Local<'s, JsObject>>,
    ) -> JsResult<()>;
    fn push_inspect_spread<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        opts: Option<Local<'s, JsObject>>,
        set: &[(&str, Local<'s>)],
    ) -> JsResult<()>;
    fn push_json<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        cache: FormatCache<'s>,
    ) -> JsResult<()>;
}

#[inline]
fn push_js_string<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, out: &mut JsonText) -> JsResult<()> {
    let flat = cx.flatten(s)?;
    cx.json_push_flat(flat, out);
    Ok(())
}

impl FormatSink for JsonText {
    #[inline(always)]
    fn push_ascii(&mut self, bytes: &[u8]) {
        JsonText::push_ascii(self, bytes);
    }

    #[inline(always)]
    fn push_flat_all<'s>(&mut self, cx: &Cx<'s>, flat: Local<'s, FlatStr>, _len: usize) {
        cx.json_push_flat(flat, self);
    }

    #[inline(always)]
    fn push_flat_slice<'s>(
        &mut self,
        cx: &Cx<'s>,
        flat: Local<'s, FlatStr>,
        start: usize,
        end: usize,
    ) {
        push_flat_slice_json(cx, flat, start, end, self);
    }

    #[inline(always)]
    fn push_js_string<'s>(&mut self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<()> {
        push_js_string(cx, s, self)
    }

    #[inline]
    fn push_number_no_color_with_sep<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        sep: bool,
    ) -> JsResult<()> {
        if !sep {
            if v.as_int32().is_some() {
                if cx.json_push_number(v, self) {
                    return Ok(());
                }
            } else if let Some(n) = v.as_number() {
                if n == 0.0 && n.is_sign_negative() {
                    self.push_ascii(b"-0");
                    return Ok(());
                }
                if cx.json_push_number(v, self) {
                    return Ok(());
                }
            }
            let s = cx.to_string(v)?;
            return push_js_string(cx, s, self);
        }
        let t = number_text(cx, v.as_number().unwrap_or(f64::NAN), true)?;
        self.push_ascii(t.as_bytes());
        Ok(())
    }

    fn push_inspect_opts<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        opts: Option<Local<'s, JsObject>>,
    ) -> JsResult<()> {
        let s = inspect_opts_js(cx, v, opts)?;
        push_js_string(cx, s, self)
    }

    fn push_inspect_spread<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        opts: Option<Local<'s, JsObject>>,
        set: &[(&str, Local<'s>)],
    ) -> JsResult<()> {
        let s = inspect_spread_js(cx, v, opts, set)?;
        push_js_string(cx, s, self)
    }

    fn push_json<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        cache: FormatCache<'s>,
    ) -> JsResult<()> {
        push_try_stringify(cx, v, cache, self)
    }
}

impl FormatSink for String {
    #[inline]
    fn push_ascii(&mut self, bytes: &[u8]) {
        if let Ok(s) = core::str::from_utf8(bytes) {
            self.push_str(s);
        } else {
            for &b in bytes {
                self.push(char::from(b));
            }
        }
    }

    fn push_flat_all<'s>(&mut self, cx: &Cx<'s>, flat: Local<'s, FlatStr>, len: usize) {
        self.push_flat_slice(cx, flat, 0, len);
    }

    fn push_flat_slice<'s>(
        &mut self,
        cx: &Cx<'s>,
        flat: Local<'s, FlatStr>,
        start: usize,
        end: usize,
    ) {
        if start >= end {
            return;
        }
        match cx.json_units(flat) {
            JsStr::Latin1(bytes) => {
                if let Some(s) = bytes.get(start..end) {
                    if s.is_ascii()
                        && let Ok(t) = core::str::from_utf8(s)
                    {
                        self.push_str(t);
                    } else {
                        self.reserve(s.len());
                        for &b in s {
                            self.push(char::from(b));
                        }
                    }
                }
            }
            JsStr::Utf16(units) => {
                if let Some(u) = units.get(start..end) {
                    self.reserve(u.len());
                    for r in char::decode_utf16(u.iter().copied()) {
                        self.push(r.unwrap_or('\u{FFFD}'));
                    }
                }
            }
        }
    }

    fn push_js_string<'s>(&mut self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<()> {
        let len = cx.string_len(s);
        let flat = cx.flatten(s)?;
        self.push_flat_slice(cx, flat, 0, len);
        Ok(())
    }

    fn push_number_no_color_with_sep<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        sep: bool,
    ) -> JsResult<()> {
        let t = number_text(cx, v.as_number().unwrap_or(f64::NAN), sep)?;
        self.push_str(&t);
        Ok(())
    }

    fn push_inspect_opts<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        opts: Option<Local<'s, JsObject>>,
    ) -> JsResult<()> {
        let given: Local<'s> = opts.map_or(Local::undefined(), Into::into);
        let o = Options::from_call(cx, 2, given, Local::undefined(), Local::undefined())?;
        let text = inspect::inspect_with(cx, v, &o)?;
        self.push_str(&text);
        Ok(())
    }

    fn push_inspect_spread<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        opts: Option<Local<'s, JsObject>>,
        set: &[(&str, Local<'s>)],
    ) -> JsResult<()> {
        let copy = cx.new_object();
        if let Some(from) = opts {
            inspect::copy_data_properties(cx, copy, from)?;
        }
        for (name, value) in set {
            cx.create_data_property_or_throw(copy, *name, *value)?;
        }
        let o = Options::from_call(cx, 2, copy.into(), Local::undefined(), Local::undefined())?;
        let text = inspect::inspect_with(cx, v, &o)?;
        self.push_str(&text);
        Ok(())
    }

    fn push_json<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        v: Local<'s>,
        _cache: FormatCache<'s>,
    ) -> JsResult<()> {
        push_try_stringify_slow(cx, v, self)
    }
}

/// Reads a single boolean option from `util.inspect.defaultOptions` (field 2 = `colors`,
/// field 11 = `numericSeparator` on the sealed object) without reading all 12 option slots on the
/// hot `util.format` path. Falls back to `Options::defaults` when no cached record is provided
/// (e.g. `console.log`).
#[inline]
fn default_bool<'s>(
    cx: &mut Cx<'s>,
    cache: FormatCache<'s>,
    field_idx: usize,
    key: Option<Local<'s, JsKey>>,
    name: &str,
) -> JsResult<bool> {
    if let Some(rec) = cache.inspect_rec {
        let defaults = match cache.k_defaults.and_then(|kd| cx.field_at(rec, kd, 1)) {
            Some(v) => v.as_object(),
            None => {
                let v = match cache.k_defaults {
                    Some(kd) => cx.get(rec, kd)?,
                    None => cx.get(rec, "defaults")?,
                };
                v.as_object()
            }
        };
        let Some(d) = defaults else {
            return Ok(false);
        };
        if let Some(k) = key
            && let Some(v) = cx.field_at(d, k, field_idx)
        {
            return Ok(cx.to_boolean(v));
        }
        let v = match key {
            Some(k) => cx.get(d, k)?,
            None => cx.get(d, name)?,
        };
        return Ok(cx.to_boolean(v));
    }
    if inspect::record_if_made(cx)?.is_none() {
        return Ok(false);
    }
    let v = Options::defaults(cx)?.named(name);
    Ok(cx.to_boolean(v))
}

/// node's `options?.numericSeparator ?? inspectDefaultOptions.numericSeparator` (truthy).
fn numeric_separator<'s>(
    cx: &mut Cx<'s>,
    opts: Option<Local<'s, JsObject>>,
    cache: FormatCache<'s>,
) -> JsResult<bool> {
    if let Some(o) = opts {
        let v = match cache.k_num_sep {
            Some(k) => cx.get(o, k)?,
            None => cx.get(o, "numericSeparator")?,
        };
        if !v.is_undefined_or_null() {
            return Ok(cx.to_boolean(v));
        }
    }
    default_bool(cx, cache, 11, cache.k_num_sep, "numericSeparator")
}

/// `formatNumberNoColor` / `formatBigIntNoColor` appended directly into `out`.
fn push_number_no_color<'s, S: FormatSink>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
    cache: FormatCache<'s>,
    out: &mut S,
) -> JsResult<()> {
    let sep = numeric_separator(cx, opts, cache)?;
    if cx.is_bigint(v) {
        let t = bigint_text(cx, v, sep)?;
        out.push_ascii(t.as_bytes());
        return Ok(());
    }
    out.push_number_no_color_with_sep(cx, v, sep)
}

/// Appends an unconsumed argument directly into `out`: a string as is, else fast-path primitives
/// when `opts.is_none()` and `defaultOptions.colors` is falsy, else `util.inspect`.
fn push_plain<'s, S: FormatSink>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
    cache: FormatCache<'s>,
    out: &mut S,
) -> JsResult<()> {
    if let Some(s) = v.as_string() {
        return out.push_js_string(cx, s);
    }
    if opts.is_none() && !v.is_object() && !default_bool(cx, cache, 2, cache.k_colors, "colors")? {
        if v.is_number() {
            let sep = default_bool(cx, cache, 11, cache.k_num_sep, "numericSeparator")?;
            return out.push_number_no_color_with_sep(cx, v, sep);
        }
        if let Some(b) = v.as_bool() {
            out.push_ascii(if b { b"true" } else { b"false" });
            return Ok(());
        }
        if v.is_null() {
            out.push_ascii(b"null");
            return Ok(());
        }
        if v.is_undefined() {
            out.push_ascii(b"undefined");
            return Ok(());
        }
        if let Some(sym) = v.as_symbol() {
            let d = cx.descriptive_string(sym)?;
            return out.push_js_string(cx, d);
        }
        if cx.is_bigint(v) {
            let sep = default_bool(cx, cache, 11, cache.k_num_sep, "numericSeparator")?;
            let t = bigint_text(cx, v, sep)?;
            out.push_ascii(t.as_bytes());
            return Ok(());
        }
    }
    out.push_inspect_opts(cx, v, opts)
}

/// Appends JSON text of a plain primitive (`null`, `boolean`, `number`, `string`) to `out`.
/// Returns `Ok(true)` if handled, `Ok(false)` otherwise.
#[inline]
fn push_json_plain_prim<'s>(cx: &mut Cx<'s>, v: Local<'s>, out: &mut JsonText) -> JsResult<bool> {
    if let Some(s) = v.as_string() {
        let flat = cx.flatten(s)?;
        cx.json_quote_into(flat, out);
        return Ok(true);
    }
    if v.as_int32().is_some() {
        if cx.json_push_number(v, out) {
            return Ok(true);
        }
        let s = cx.to_string(v)?;
        push_js_string(cx, s, out)?;
        return Ok(true);
    }
    if let Some(d) = v.as_number() {
        if !d.is_finite() {
            out.push_ascii(b"null");
            return Ok(true);
        }
        if cx.json_push_number(v, out) {
            return Ok(true);
        }
        let s = cx.to_string(v)?;
        push_js_string(cx, s, out)?;
        return Ok(true);
    }
    if let Some(b) = v.as_bool() {
        out.push_ascii(if b { b"true" } else { b"false" });
        return Ok(true);
    }
    if v.is_null() {
        out.push_ascii(b"null");
        return Ok(true);
    }
    Ok(false)
}

/// Fast JSON serialization directly into `out` for primitives and flat plain objects without
/// `toJSON`, accessors, symbols, nested objects, or BigInts. Writes nothing and returns `Ok(false)`
/// when the slow primordial `JSONStringify` path is needed (including when the worst-case escaped
/// size of keys and values could exceed `limit`).
fn try_push_json_fast<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    cache: FormatCache<'s>,
    out: &mut JsonText,
) -> JsResult<bool> {
    try_push_json_fast_limit(cx, v, cache, out, MAX_JSON_LEN)
}

fn try_push_json_fast_limit<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    cache: FormatCache<'s>,
    out: &mut JsonText,
    limit: usize,
) -> JsResult<bool> {
    if !v.is_object() {
        if cx.is_bigint(v) {
            return Ok(false);
        }
        if v.is_undefined() || v.is_symbol() {
            if out.len().saturating_add(9) > limit {
                return Ok(false);
            }
            out.push_ascii(b"undefined");
            return Ok(true);
        }
        if let Some(s) = v.as_string() {
            let l = cx.string_len(s);
            if l > FAST_JSON_STR_CAP
                || out
                    .len()
                    .saturating_add(l.saturating_mul(6))
                    .saturating_add(2)
                    > limit
            {
                return Ok(false);
            }
        } else if out.len().saturating_add(32) > limit {
            return Ok(false);
        }
        return push_json_plain_prim(cx, v, out);
    }
    if !cx.json_lacks_to_json(v) {
        return Ok(false);
    }
    let Some(o) = v.as_object() else {
        return Ok(false);
    };
    if cx.is_array(o) {
        return Ok(false);
    }
    let dummy_key = match cache.k_colors {
        Some(k) => k,
        None => cx.key(""),
    };
    let mut fields = [(dummy_key, Local::undefined()); FAST_JSON_FIELDS];
    let Some(n) = cx.own_enumerable_fields(o, &mut fields) else {
        return Ok(false);
    };
    let slice = fields.get(..n).unwrap_or(&[]);
    let mut est = out.len().saturating_add(2);
    for &(key, val) in slice {
        if val.is_object() || cx.is_bigint(val) {
            return Ok(false);
        }
        let Some(ks) = key.value().as_string() else {
            return Ok(false);
        };
        let klen = cx.string_len(ks);
        if klen > FAST_JSON_STR_CAP {
            return Ok(false);
        }
        let vlen = match val.as_string() {
            Some(s) => {
                let l = cx.string_len(s);
                if l > FAST_JSON_STR_CAP {
                    return Ok(false);
                }
                l
            }
            None => 32,
        };
        // Worst-case JSON quoting expands each code unit up to 6 bytes (`\uXXXX`), plus `,` `"` `"` `:` `"` `"`.
        est = est
            .saturating_add(klen.saturating_mul(6))
            .saturating_add(vlen.saturating_mul(6))
            .saturating_add(6);
        if est > limit {
            return Ok(false);
        }
    }
    out.push_ascii(b"{");
    let written = cx.json_write_members(
        o,
        limit,
        out,
        |buf| buf,
        |cx, buf, key, pre_quoted, val, any| {
            if val.is_undefined() || val.is_symbol() {
                return Ok(any);
            }
            if let Some(bytes) = pre_quoted {
                let skip = usize::from(!any);
                if let Some(s) = bytes.get(skip..) {
                    buf.push_ascii(s);
                }
            } else {
                if any {
                    buf.push_ascii(b",");
                }
                if let Some(ks) = key.value().as_string() {
                    let flat = cx.flatten(ks)?;
                    cx.json_quote_into(flat, buf);
                }
                buf.push_ascii(b":");
            }
            let _ = push_json_plain_prim(cx, val, buf)?;
            Ok(true)
        },
    )?;
    if written.is_none() {
        let mut any = false;
        for &(key, val) in slice {
            if val.is_undefined() || val.is_symbol() {
                continue;
            }
            if any {
                out.push_ascii(b",");
            }
            if let Some(ks) = key.value().as_string() {
                let flat = cx.flatten(ks)?;
                cx.json_quote_into(flat, out);
            }
            out.push_ascii(b":");
            let _ = push_json_plain_prim(cx, val, out)?;
            any = true;
        }
    }
    out.push_ascii(b"}");
    if out.len() > limit {
        return Err(cx.throw_range_error("Invalid string length"));
    }
    Ok(true)
}

/// node's `tryStringify`: fast direct serialization into `out` when safe, else primordial
/// `JSONStringify(arg)` with circular-reference `[Circular]` handling.
fn push_try_stringify<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    cache: FormatCache<'s>,
    out: &mut JsonText,
) -> JsResult<()> {
    if try_push_json_fast(cx, v, cache, out)? {
        return Ok(());
    }
    push_try_stringify_slow(cx, v, out)
}

/// Slow path of `tryStringify`: `JSONStringify(arg)`; when it throws, in node's order: the first
/// message line of the cycle error (node finds it once by a stringify of `a = {}; a.a = a`;
/// ep9 at each throw), then `err.name` (a property read: a TypeError for null and
/// undefined), and only for the name `'TypeError'` the first line of `err.message`: the same
/// line gives `[Circular]`, else `err` is thrown again. `JSONStringify` is the primordial
/// captured by `node/util/inspect_glue.rs`.
#[cold]
#[inline(never)]
fn push_try_stringify_slow<'s, S: FormatSink>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    out: &mut S,
) -> JsResult<()> {
    let f = inspect::primordial(cx, "JSONStringify")?;
    match cx.call(f, Local::undefined(), &[v]) {
        Ok(r) => {
            if let Some(s) = r.as_string() {
                out.push_js_string(cx, s)
            } else {
                let s = cx.to_string(r)?;
                out.push_js_string(cx, s)
            }
        }
        Err(t) => {
            let e = cx.catch_exception(t)?;
            let a = cx.new_object();
            cx.set(a, "a", a, true)?;
            let circular = match cx.call(f, Local::undefined(), &[a.into()]) {
                Ok(_) => None,
                Err(t) => {
                    let ce = cx.catch_exception(t)?;
                    Some(first_error_line(cx, ce)?)
                }
            };
            let name = cx.get_v(e, "name")?;
            if name.as_string().is_some() && cx.to_rust_string(name)? == "TypeError" {
                let line = first_error_line(cx, e)?;
                if circular.is_some_and(|c| c == line) {
                    out.push_ascii(b"[Circular]");
                    return Ok(());
                }
            }
            Err(cx.throw(e))
        }
    }
}

/// node's `firstErrorLine`: `StringPrototypeSplit(error.message, '\n', 1)[0]` (a TypeError
/// when the message is undefined or null, as `split` on them).
fn first_error_line<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<String> {
    let m = cx.get_v(e, "message")?;
    if m.is_undefined_or_null() {
        return Err(cx.throw_type_error("String.prototype.split called on null or undefined"));
    }
    let m = cx.to_rust_string(m)?;
    Ok(m.split('\n').next().unwrap_or("").to_string())
}

/// Appends the formatted text of one directive `%<spec>` for `v` directly into `out`.
fn push_directive<'s, S: FormatSink>(
    cx: &mut Cx<'s>,
    spec: u8,
    v: Local<'s>,
    opts: Option<Local<'s, JsObject>>,
    cache: FormatCache<'s>,
    out: &mut S,
) -> JsResult<()> {
    match spec {
        b's' => {
            if let Some(s) = v.as_string() {
                out.push_js_string(cx, s)
            } else if v.is_number() || cx.is_bigint(v) {
                push_number_no_color(cx, v, opts, cache, out)
            } else if let Some(b) = v.as_bool() {
                out.push_ascii(if b { b"true" } else { b"false" });
                Ok(())
            } else if v.is_null() {
                out.push_ascii(b"null");
                Ok(())
            } else if v.is_undefined() {
                out.push_ascii(b"undefined");
                Ok(())
            } else if let Some(sym) = v.as_symbol() {
                let d = cx.descriptive_string(sym)?;
                out.push_js_string(cx, d)
            } else if let Some(o) = v.as_object().filter(|_| !v.is_callable()) {
                if has_builtin_to_string(cx, o)? {
                    let set = [
                        ("compact", Local::number(3.0)),
                        ("colors", Local::boolean(false)),
                        ("depth", Local::number(0.0)),
                    ];
                    out.push_inspect_spread(cx, v, opts, &set)
                } else {
                    let s = cx.to_string(v)?;
                    out.push_js_string(cx, s)
                }
            } else {
                let s = cx.to_string(v)?;
                out.push_js_string(cx, s)
            }
        }
        b'j' => out.push_json(cx, v, cache),
        b'd' => {
            if v.is_number() || cx.is_bigint(v) {
                push_number_no_color(cx, v, opts, cache, out)
            } else if v.is_symbol() {
                out.push_ascii(b"NaN");
                Ok(())
            } else {
                // node: `Number(tempNum)`: ToNumeric, and a BigInt (from an object) as its
                // Number value.
                let n = cx.to_numeric(v)?;
                let n = if cx.is_bigint(n) {
                    cx.bigint_to_number(n)
                } else {
                    n.as_number().unwrap_or(f64::NAN)
                };
                push_number_no_color(cx, Local::number(n), opts, cache, out)
            }
        }
        b'i' | b'f' => {
            if spec == b'i' && cx.is_bigint(v) {
                push_number_no_color(cx, v, opts, cache, out)
            } else if v.is_symbol() {
                out.push_ascii(b"NaN");
                Ok(())
            } else {
                let name = if spec == b'i' {
                    "NumberParseInt"
                } else {
                    "NumberParseFloat"
                };
                let f = inspect::primordial(cx, name)?;
                let r = cx.call(f, Local::undefined(), &[v])?;
                let n = r.as_number().unwrap_or(f64::NAN);
                push_number_no_color(cx, Local::number(n), opts, cache, out)
            }
        }
        b'O' => out.push_inspect_opts(cx, v, opts),
        b'o' => {
            let set = [
                ("showHidden", Local::boolean(true)),
                ("showProxy", Local::boolean(true)),
                ("depth", Local::number(4.0)),
            ];
            out.push_inspect_spread(cx, v, opts, &set)
        }
        _ => Ok(()),
    }
}

/// Finds the next `'%'` at or after `start` that is followed by at least one code unit,
/// returning `(percent_idx, next_code_unit)` without allocating.
#[inline]
fn next_specifier(cx: &Cx<'_>, flat: Local<'_, FlatStr>, start: usize) -> Option<(usize, u16)> {
    match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            let limit = bytes.len().saturating_sub(1);
            let rest = bytes.get(start..limit)?;
            let rel = rest.iter().position(|&b| b == b'%')?;
            let idx = start + rel;
            Some((idx, u16::from(*bytes.get(idx + 1)?)))
        }
        JsStr::Utf16(units) => {
            let limit = units.len().saturating_sub(1);
            let rest = units.get(start..limit)?;
            let rel = rest.iter().position(|&u| u == u16::from(b'%'))?;
            let idx = start + rel;
            Some((idx, *units.get(idx + 1)?))
        }
    }
}

/// Appends the slice `[start..end)` of `flat` directly into `out` without allocating.
#[inline]
fn push_flat_slice_json(
    cx: &Cx<'_>,
    flat: Local<'_, FlatStr>,
    start: usize,
    end: usize,
    out: &mut JsonText,
) {
    if start >= end {
        return;
    }
    match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            if let Some(s) = bytes.get(start..end) {
                out.push_ascii(s);
            }
        }
        JsStr::Utf16(units) => {
            if let Some(u) = units.get(start..end) {
                out.push_units(u);
            }
        }
    }
}

/// Shared body of `formatWithOptionsInternal(inspectOptions, args)` for multi-argument calls
/// (after empty and single-string fast returns), writing directly into `out`.
fn format_into<'s, S: FormatSink>(
    cx: &mut Cx<'s>,
    opts: Option<Local<'s, JsObject>>,
    args: &Args<'s>,
    from: usize,
    cache: FormatCache<'s>,
    out: &mut S,
) -> JsResult<()> {
    let n = args.len();
    let first = args.get(from);
    let Some(first_s) = first.as_string() else {
        for idx in from..n {
            cx.poll_interrupt()?;
            if idx > from {
                out.push_ascii(b" ");
            }
            push_plain(cx, args.get(idx), opts, cache, out)?;
        }
        return Ok(());
    };
    let len = cx.string_len(first_s);
    let flat = cx.flatten(first_s)?;

    // Fast path: format string has no '%' followed by another unit (e.g. plain multi-arg calls).
    if next_specifier(cx, flat, 0).is_none() {
        out.push_flat_all(cx, flat, len);
        for idx in (from + 1)..n {
            cx.poll_interrupt()?;
            out.push_ascii(b" ");
            push_plain(cx, args.get(idx), opts, cache, out)?;
        }
        return Ok(());
    }

    let mut a = from;
    let mut last = 0usize;
    let mut i = 0usize;
    while let Some((pct, next)) = next_specifier(cx, flat, i) {
        cx.poll_interrupt()?;
        if a + 1 != n {
            match next {
                // 's', 'j', 'd', 'O', 'o', 'i', 'f'
                0x73 | 0x6a | 0x64 | 0x4f | 0x6f | 0x69 | 0x66 => {
                    a += 1;
                    out.push_flat_slice(cx, flat, last, pct);
                    push_directive(cx, next as u8, args.get(a), opts, cache, out)?;
                    last = pct + 2;
                    i = pct + 2;
                }
                // 'c'
                0x63 => {
                    a += 1;
                    out.push_flat_slice(cx, flat, last, pct);
                    last = pct + 2;
                    i = pct + 2;
                }
                // '%'
                0x25 => {
                    out.push_flat_slice(cx, flat, last, pct + 1);
                    last = pct + 2;
                    i = pct + 2;
                }
                _ => {
                    i = pct + 2;
                }
            }
        } else if next == 0x25 {
            out.push_flat_slice(cx, flat, last, pct + 1);
            last = pct + 2;
            i = pct + 2;
        } else {
            i = pct + 2;
        }
    }
    let mut join_space = false;
    if last != 0 {
        a += 1;
        join_space = true;
        if last < len {
            out.push_flat_slice(cx, flat, last, len);
        }
    }
    while a < n {
        cx.poll_interrupt()?;
        if join_space {
            out.push_ascii(b" ");
        }
        push_plain(cx, args.get(a), opts, cache, out)?;
        join_space = true;
        a += 1;
    }
    Ok(())
}

/// node's `formatWithOptionsInternal(inspectOptions, args)` of `args` from index `from`,
/// returning a `JsString` directly via `JsonText` (zero intermediate Rust `String`/`Vec<char>`).
pub(crate) fn format_with_js<'s>(
    cx: &mut Cx<'s>,
    opts: Option<Local<'s, JsObject>>,
    args: &Args<'s>,
    from: usize,
    cache: FormatCache<'s>,
) -> JsResult<Local<'s, JsString>> {
    let n = args.len();
    if from >= n {
        return cx.new_string_latin1(b"");
    }
    if from + 1 == n
        && let Some(first_s) = args.get(from).as_string()
    {
        return Ok(first_s);
    }
    let mut out = cx.json_text_begin();
    format_into(cx, opts, args, from, cache, &mut out)?;
    cx.json_text_end(out)
}

/// node's `formatWithOptionsInternal(inspectOptions, args)` of `args` from index `from`,
/// assembling directly in Rust `String` so direct `console` writes never allocate the combined
/// multi-argument message on the JS heap.
pub(crate) fn format_with<'s>(
    cx: &mut Cx<'s>,
    opts: Option<Local<'s, JsObject>>,
    args: &Args<'s>,
    from: usize,
) -> JsResult<String> {
    let n = args.len();
    if from >= n {
        return Ok(String::new());
    }
    if from + 1 == n
        && let Some(first_s) = args.get(from).as_string()
    {
        return cx.to_rust_string(first_s);
    }
    let mut out = String::new();
    format_into(cx, opts, args, from, FormatCache::none(), &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that `try_push_json_fast_limit` rejects escape-heavy keys and values whose worst-case
    /// escaped length exceeds `limit` BEFORE writing any bytes into `out` (delegating to primordial
    /// `JSON.stringify` instead of growing `out` past `MAX_JSON_LEN`).
    #[test]
    fn fast_json_rejects_oversized_escaped_keys_without_writing() {
        let Ok(mut iso) = ep9_vm::Isolate::new(ep9_vm::IsolateConfig::default()) else {
            assert_eq!("isolate", "ok");
            return;
        };
        let res = iso.with_cx(|cx| {
            let esc_key = "\u{0000}".repeat(20);
            let o = cx.new_object();
            cx.create_data_property_or_throw(o, esc_key.as_str(), Local::int32(1))?;
            // Warm the shape: `json_lacks_to_json` marks `New -> Seen` on call 1 and caches
            // `Absent` on call 2; a 3rd call warms `json_write_members`'s pre-quoted key table.
            let mut warm = cx.json_text_begin();
            let _ = try_push_json_fast_limit(cx, o.into(), FormatCache::none(), &mut warm, 4096)?;
            let _ = cx.json_text_end(warm)?;
            for _ in 0..2 {
                let mut w = cx.json_text_begin();
                assert!(try_push_json_fast_limit(
                    cx,
                    o.into(),
                    FormatCache::none(),
                    &mut w,
                    4096
                )?);
                let ws = cx.json_text_end(w)?;
                assert_eq!(cx.string_len(ws), 20 * 6 + 6);
            }

            // Tight limit: worst-case escaped key (20 * 6 = 120) exceeds 64 -> must return false
            // without appending anything to `out`.
            let mut tight = cx.json_text_begin();
            tight.push_ascii(b"pre:");
            let handled =
                try_push_json_fast_limit(cx, o.into(), FormatCache::none(), &mut tight, 64)?;
            assert!(!handled);
            assert_eq!(tight.len(), 4);
            let _ = cx.json_text_end(tight)?;

            // Primitive string whose worst-case escaped length exceeds limit also declines cleanly.
            let esc_val = cx.new_string(&esc_key)?;
            let mut tight_prim = cx.json_text_begin();
            tight_prim.push_ascii(b"p:");
            let handled_prim = try_push_json_fast_limit(
                cx,
                esc_val.into(),
                FormatCache::none(),
                &mut tight_prim,
                64,
            )?;
            assert!(!handled_prim);
            assert_eq!(tight_prim.len(), 2);
            let _ = cx.json_text_end(tight_prim)?;
            Ok(())
        });
        assert!(res.is_ok(), "unexpected error: {res:?}");
    }

    /// Verifies that direct `console.log` writes assemble multi-argument output in Rust rather
    /// than allocating the combined string on the JS heap: repeated references to one flat string
    /// succeed even when the combined length exceeds the isolate's `max_heap_bytes`.
    #[test]
    fn console_log_multi_arg_does_not_allocate_combined_js_string() {
        use std::sync::{Arc, Mutex};

        use crate::options::{Entry, EntryKind, RuntimeOptions, Stdio};
        use crate::runtime::Runtime;

        let out: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::<u8>::new()));
        let code = String::from(
            r#"
            const chunk = 'a'.repeat(4 * 1024 * 1024);
            console.log(chunk, chunk, chunk, chunk, chunk, chunk);
            "#,
        );
        let handle = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut opts = RuntimeOptions {
                    entry: Entry::Eval {
                        code,
                        kind: EntryKind::Auto,
                    },
                    stdio: Stdio::Capture(Arc::clone(&out)),
                    ..RuntimeOptions::default()
                };
                // Fits bootstrap + one 4 MiB flat string, but NOT a 24 MiB combined JS string.
                opts.heap.max_heap_bytes = 20 << 20;
                let Ok(mut rt) = Runtime::new(opts) else {
                    return (255u8, 0usize);
                };
                let rc = rt.run_main();
                let len = out.lock().ok().map_or(0, |b| b.len());
                (rc, len)
            });
        let Ok(handle) = handle else {
            assert_eq!("spawn", "ok");
            return;
        };
        let Ok((rc, len)) = handle.join() else {
            assert_eq!("join", "ok");
            return;
        };
        assert_eq!(rc, 0, "console.log failed under tight heap limit");
        // 6 * 4 MiB + 5 spaces + 1 newline.
        assert_eq!(len, 6 * 4 * 1024 * 1024 + 6);
    }
}
