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
// Ported for ep9 from Node.js lib/zlib.js and src/node_zlib.cc (v24.22.1).

//! The classes of `node:zlib`: `ZlibBase` above `Zlib` and `Zstd`, `Brotli` below `Zlib`, and the 11 that a program has.
//!
//! ```text
//!  _transform(chunk, enc, cb) ─► process_chunk ─► _handle.write(..)
//!                                                     │ a later turn
//!        ┌──────────── the output is full ◄── process_callback ──► push(output)
//!        ▼                                            │ the input is used up
//!  _handle.write(the rest), or after the next _read   └─► cb()
//! ```
//!
//! A program can put its own functions on a stream and on its `_handle` (minizlib and pngjs do), so each step reads
//! the function, as node's code does, and stays in Rust only if it is still the first one.

use ep9_vm::{
    Args, Cx, HostFn, HostTable, HostTableFn, IntrinsicId, JsFunction, JsObject, JsResult, Local,
    PropAttrs,
};
use ep9_zlib::Problem;

use super::handle::{self, Field, WriteCall, ZlibHandle};
use super::options::{self, Name, OfAll, Opts};
use super::{D, FILE, FLUSHES, It, KINDS, Kind, STREAMS, old_kind};
use crate::node::buffer::{self, ViewBytes};
use crate::node::crypto::calls::{self, read, read_key};
use crate::node::crypto::data::Data;
use crate::node::errors::{self, Code, Text, host, throw_with, validate};
use crate::node::net::{call_m, copy_of, write as put};
use crate::node::stream::{self, BELOW_FIELDS};

/// `Z_SYNC_FLUSH`.
const SYNC_FLUSH: i32 = 2;
/// The number of a Uint32Array among the element types.
const UINT32: u8 = 6;

fn anonymous(t: &mut HostTable, name: &'static str, length: u32, f: HostFn) {
    t.method(name, length, f)
        .named("")
        .attrs(PropAttrs::ALL)
        .constructs();
}

fn base_class(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("ZlibBase", 4, no_new);
    t.getter("_closed", get_closed).named("get").enumerable();
    anonymous(t, "reset", 0, reset);
    anonymous(t, "_flush", 1, under_flush);
    anonymous(t, "_final", 1, under_final);
    anonymous(t, "flush", 2, flush);
    anonymous(t, "close", 1, close);
    anonymous(t, "_destroy", 2, under_destroy);
    anonymous(t, "_transform", 3, under_transform);
    anonymous(t, "_processChunk", 3, under_process_chunk);
}

fn zlib_class(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("Zlib", 2, no_new);
    t.method("params", 3, params)
        .attrs(PropAttrs::ALL)
        .constructs();
}

fn brotli_class(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("Brotli", 2, no_new);
}

fn zstd_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("Zstd", 4, no_new);
}

/// A class that no program gets from the module: only the 11 below it make streams.
fn no_new<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(calls::type_error(cx, "Illegal constructor"))
}

/// Makes the classes and the functions that they share.
pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, d: D<'s>) -> JsResult<()> {
    for (at, f, length) in [
        (It::OnError, on_error as HostFn, 3),
        (It::ProcessCallback, process_callback_fn, 0),
        (It::Noop, noop, 1),
    ] {
        let f = cx.new_builtin_closure(f, "", length, d.value());
        d.put(cx, at, f)?;
    }
    let transform = d.item(cx, It::Transform).as_function();
    let child = |cx: &mut Cx<'s>, table: HostTableFn, above: Option<Local<'s, JsFunction>>| {
        cx.new_host_class(table, d.value(), above)
    };
    let base = child(cx, base_class, transform)?;
    let zlib = child(cx, zlib_class, Some(base))?;
    let brotli = child(cx, brotli_class, Some(zlib))?;
    let zstd = child(cx, zstd_class, Some(base))?;
    for (at, row) in (It::Classes as u64..).zip(&KINDS) {
        let above = match row.kind {
            Kind::BrotliCompress | Kind::BrotliDecompress => brotli,
            Kind::ZstdCompress | Kind::ZstdDecompress => zstd,
            _ => zlib,
        };
        let class = child(cx, row.table, Some(above))?;
        d.put(cx, at, class)?;
    }
    Ok(())
}

// ---- the constructors ------------------------------------------------------------------------------

/// `new X(options)`, and `X(options)` for the classes of the old kind.
pub(super) fn construct<'s, const KIND: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    construct_steps(cx, d, Kind::of(KIND), this, &args, nt)
}

fn construct_steps<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    this: Local<'s>,
    args: &Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let class = args.callee();
    let given = args.get(0);
    let mut opts = Opts::of(cx, d, given)?;
    options::fix_window(cx, kind, &mut opts)?;
    if nt.is_same_bits(&class)
        && opts.is_quiet(cx)
        && let Some(this) = construct_at_once(cx, d, kind, class.into(), &opts)?
    {
        return Ok(this);
    }
    let this = match nt.as_object() {
        Some(nt) => {
            let proto = IntrinsicId::ObjectPrototype;
            cx.ordinary_create_from_constructor(nt, proto)?.into()
        }
        None if matches!(kind, Kind::ZstdCompress | Kind::ZstdDecompress) => {
            return Err(crate::node::crypto::webcrypto::no_call(cx, args));
        }
        None => this,
    };
    if !cx.instance_of(this, class)? {
        warn_no_new(cx, d, kind)?;
        return calls::construct(cx, class.into(), &[given]);
    }
    init(cx, d, kind, this, &opts)?;
    Ok(if nt.is_undefined() { nt } else { this })
}

/// `createX(options)`.
pub(super) fn create<'s, const KIND: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let class = Kind::of(KIND).class(cx, d);
    calls::construct(cx, class, &[args.get(0)])
}

/// `deprecateInstantiation`: one warning for all classes.
#[cold]
fn warn_no_new<'s>(cx: &mut Cx<'s>, d: D<'s>, kind: Kind) -> JsResult<()> {
    if d.item(cx, It::Warned).as_bool() == Some(true) {
        return Ok(());
    }
    let name = kind.name();
    let text = format!("Instantiating {name} without the 'new' keyword has been deprecated.");
    let text = calls::text(cx, &text)?;
    let of = calls::text(cx, "DeprecationWarning")?;
    let code = calls::text(cx, "DEP0184")?;
    let process = d.item(cx, It::Process);
    let class = kind.class(cx, d);
    call_m(cx, process, "emitWarning", &[text, of, code, class])?;
    d.put(cx, It::Warned, Local::boolean(true))
}

/// What this module puts on a stream after the fields of `Transform`; a kind that packs or unpacks for zlib also has
/// [`LEVELS`]. `_writeState` comes before all of it, and for zstd at the end. (The first one is the symbol `kError`.)
const OWN: [&str; 13] = [
    "",
    "bytesWritten",
    "_handle",
    "_outBuffer",
    "_outOffset",
    "_chunkSize",
    "_defaultFlushFlag",
    "_finishFlushFlag",
    "_defaultFullFlushFlag",
    "_flushBoundIdx",
    "_info",
    "_maxOutputLength",
    "_rejectGarbageAfterEnd",
];
const LEVELS: [&str; 3] = ["_level", "_strategy", "_mode"];
const MOST_FIELDS: usize = 1 + BELOW_FIELDS + OWN.len() + LEVELS.len();

/// `[the place of the fields of Transform, that of OWN, that of _writeState]`, and the count of the fields.
fn places(kind: Kind) -> ([usize; 3], usize) {
    match kind {
        Kind::ZstdCompress | Kind::ZstdDecompress => {
            let end = BELOW_FIELDS + OWN.len();
            ([0, BELOW_FIELDS, end], end + 1)
        }
        Kind::BrotliCompress | Kind::BrotliDecompress => {
            ([1, 1 + BELOW_FIELDS, 0], 1 + BELOW_FIELDS + OWN.len())
        }
        _ => ([1, 1 + BELOW_FIELDS, 0], MOST_FIELDS),
    }
}

/// The template of the streams of `kind`, at its first use.
#[cold]
fn make_like<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    transform: Local<'s, JsFunction>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let none = Local::undefined();
    let Some(above) = stream::below_fields(cx, transform)? else {
        return Ok(None);
    };
    let ([first, own, state], count) = places(kind);
    let mut fields = [(cx.key("_writeState"), none); MOST_FIELDS];
    for (to, key) in fields.iter_mut().skip(first).zip(above) {
        to.0 = key;
    }
    for (to, name) in fields
        .iter_mut()
        .skip(own)
        .take(count - own)
        .zip(OWN.iter().chain(&LEVELS))
    {
        to.0 = match *name {
            "" => d.key(cx, It::KError)?,
            name => cx.key(name),
        };
    }
    if let Some(to) = fields.get_mut(state) {
        to.0 = cx.key("_writeState");
    }
    let class = kind.class(cx, d);
    let Some(proto) = read(cx, class, "prototype")?.as_object() else {
        return Ok(None);
    };
    let like = cx.new_template(proto, fields.get(..count).unwrap_or_default());
    d.put(cx, STREAMS + kind as u64, like)?;
    Ok(Some(like))
}

/// The model object of the streams of `kind`, if the prototypes of the classes are still as this module made them.
fn like_of<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    transform: Local<'s, JsFunction>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let Some(now) = cx.prototype_changes() else {
        return Ok(None);
    };
    let is_seen = |cx: &Cx<'s>, now: u32| {
        let now = Local::number(f64::from(now));
        d.item(cx, It::ClassesFree).is_same_bits(&now)
    };
    if is_seen(cx, now) {
        return Ok(d.item(cx, STREAMS + kind as u64).as_object());
    }
    // (the templates make prototypes of the prototypes, so their changes count from now on)
    for row in &KINDS {
        let like = match d.item(cx, STREAMS + row.kind as u64).as_object() {
            Some(like) => like,
            None => match make_like(cx, d, row.kind, transform)? {
                Some(like) => like,
                None => return Ok(None),
            },
        };
        if !stream::is_free_below(cx, transform, like)? {
            return Ok(None);
        }
    }
    if let Some(now) = cx.prototype_changes() {
        d.put(cx, It::ClassesFree, Local::number(f64::from(now)))?;
    }
    Ok(d.item(cx, STREAMS + kind as u64).as_object())
}

/// `new X(options)` in one step, with a template: for nobody but the class itself (`new.target`), when no code of the
/// program could run in between. `None`: the steps of node ([`init`]) make it.
fn construct_at_once<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    class: Local<'s>,
    opts: &Opts<'s>,
) -> JsResult<Option<Local<'s>>> {
    let Some(transform) = d.item(cx, It::Transform).as_function() else {
        return Ok(None);
    };
    let Some(like) = like_of(cx, d, kind, transform)? else {
        return Ok(None);
    };
    let none = Local::undefined();
    let own = options::of_kind(cx, kind, opts)?;
    let state = write_state(cx)?;
    let handle = ZlibHandle::make(cx, d, kind, own.maker, state, none)?;
    let all = options::of_all(cx, d, kind, opts)?;
    let given = !opts.v.is_undefined_or_null();
    let info = if given {
        opts.get(cx, Name::Info)?
    } else {
        none
    };
    let is_strict = given && {
        let v = opts.get(cx, Name::RejectGarbageAfterEnd)?;
        v.as_bool() == Some(true)
    };
    let zero = Local::int32(0);
    let ours = [
        Local::null(),
        zero,
        handle.value(),
        none,
        zero,
        all.chunk_size,
        all.flush,
        all.finish_flush,
        all.full_flush,
        Local::int32(options::bound_index(kind)),
        info,
        all.most_output,
        Local::boolean(is_strict),
        own.level,
        own.strategy,
        Local::int32(options::mode_number(kind)),
    ];
    let ([first, own_at, state_at], count) = places(kind);
    let mut values = [none; MOST_FIELDS];
    for (to, from) in values.iter_mut().skip(own_at).zip(ours) {
        *to = from;
    }
    if let Some(to) = values.get_mut(state_at) {
        *to = state;
    }
    let below = stream::Below {
        class,
        proto: cx.get_prototype_of(like)?,
        like,
        first,
    };
    let for_stream = if all.has_some { opts.v } else { none };
    let values = values.get_mut(..count).unwrap_or_default();
    let Some(this) = stream::new_below(cx, transform, for_stream, &below, values)? else {
        return Ok(None);
    };
    handle.set(cx, Field::Owner, this)?;
    let out = new_out(cx, d, all.chunk_size)?;
    // (the third one of OWN)
    if !cx.set_field_of(this, like, own_at + 3, out) {
        put(cx, this, "_outBuffer", out)?;
    }
    Ok(Some(this))
}

/// The steps of the 3 constructors above each other for the new stream `this`.
fn init<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    this: Local<'s>,
    opts: &Opts<'s>,
) -> JsResult<()> {
    let own = options::of_kind(cx, kind, opts)?;
    let state = write_state(cx)?;
    let is_zstd = matches!(kind, Kind::ZstdCompress | Kind::ZstdDecompress);
    if !is_zstd {
        put(cx, this, "_writeState", state)?;
    }
    let handle = ZlibHandle::make(cx, d, kind, own.maker, state, this)?;
    let all = options::of_all(cx, d, kind, opts)?;
    base(cx, d, kind, this, opts.v, handle.value(), &all)?;
    if is_zstd {
        return put(cx, this, "_writeState", state);
    }
    if !own.level.is_undefined() {
        put(cx, this, "_level", own.level)?;
        put(cx, this, "_strategy", own.strategy)?;
        put(cx, this, "_mode", Local::int32(options::mode_number(kind)))?;
    }
    Ok(())
}

/// `new Uint32Array(2)`.
fn write_state<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let array = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let proto = cx.intrinsic(IntrinsicId::Uint32ArrayPrototype);
    Ok(cx.new_typed_array_of(array, proto, UINT32, 2)?.into())
}

/// `ZlibBase` after its checks.
fn base<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    this: Local<'s>,
    opts: Local<'s>,
    handle: Local<'s>,
    all: &OfAll<'s>,
) -> JsResult<()> {
    let none = Local::undefined();
    let mut given = opts;
    if all.has_some {
        let mut is_odd = false;
        for name in ["encoding", "objectMode", "writableObjectMode"] {
            let v = read(cx, opts, name)?;
            if cx.to_boolean(v) {
                is_odd = true;
                break;
            }
        }
        if is_odd {
            let copy = copy_of(cx, opts)?;
            let no = Local::boolean(false);
            calls::add(cx, copy, "encoding", Local::null())?;
            calls::add(cx, copy, "objectMode", no)?;
            calls::add(cx, copy, "writableObjectMode", no)?;
            given = copy.into();
        }
    }
    // `{ autoDestroy: true, ...opts }`
    let for_stream = if given.is_undefined_or_null() {
        cx.new_object()
    } else {
        copy_of(cx, given)?
    };
    let key = cx.key("autoDestroy");
    if cx.get_own_property(for_stream, key)?.is_none() {
        calls::add(cx, for_stream, "autoDestroy", Local::boolean(true))?;
    }
    let transform = d.item(cx, It::Transform);
    cx.call(transform, this, &[for_stream.into()])?;

    let key = d.key(cx, It::KError)?;
    cx.put(this, key, Local::null())?;
    put(cx, this, "bytesWritten", Local::int32(0))?;
    put(cx, this, "_handle", handle)?;
    let out = new_out(cx, d, all.chunk_size)?;
    put(cx, this, "_outBuffer", out)?;
    put(cx, this, "_outOffset", Local::int32(0))?;
    put(cx, this, "_chunkSize", all.chunk_size)?;
    put(cx, this, "_defaultFlushFlag", all.flush)?;
    put(cx, this, "_finishFlushFlag", all.finish_flush)?;
    put(cx, this, "_defaultFullFlushFlag", all.full_flush)?;
    let index = Local::int32(options::bound_index(kind));
    put(cx, this, "_flushBoundIdx", index)?;
    let is_none = given.is_undefined_or_null();
    let info = if is_none {
        none
    } else {
        read(cx, given, "info")?
    };
    put(cx, this, "_info", info)?;
    put(cx, this, "_maxOutputLength", all.most_output)?;
    let strict = if is_none {
        none
    } else {
        read(cx, given, "rejectGarbageAfterEnd")?
    };
    let strict = Local::boolean(strict.as_bool() == Some(true));
    put(cx, this, "_rejectGarbageAfterEnd", strict)
}

/// `Buffer.allocUnsafe(size)`.
fn new_out<'s>(cx: &mut Cx<'s>, d: D<'s>, size: Local<'s>) -> JsResult<Local<'s>> {
    let class = d.item(cx, It::Buffer);
    call_m(cx, class, "allocUnsafe", &[size])
}

/// A Buffer with no byte.
fn empty<'s>(cx: &mut Cx<'s>, d: D<'s>) -> JsResult<Local<'s>> {
    let k = d.object(cx, It::Keep)?;
    buffer::new_buffer(cx, k, &[])
}

// ---- the methods -----------------------------------------------------------------------------------

old_kind! {
    reset => reset_steps;
    under_flush => under_flush_steps;
    under_final => under_final_steps;
    flush => flush_steps;
    close => close_steps;
    under_destroy => under_destroy_steps;
    under_transform => under_transform_steps;
    under_process_chunk => under_process_chunk_steps;
    params => params_steps;
    noop => noop_steps;
}

fn noop_steps<'s>(_cx: &mut Cx<'s>, _this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

fn get_closed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let handle = read(cx, this, "_handle")?;
    Ok(Local::boolean(!cx.to_boolean(handle)))
}

/// `assert(this._handle, 'zlib binding closed')`: the handle.
fn open_handle<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let handle = read(cx, this, "_handle")?;
    if cx.to_boolean(handle) {
        return Ok(handle);
    }
    Err(assertion(cx, "zlib binding closed"))
}

/// `assert(false, why)` of node's `internal/assert`.
#[cold]
fn assertion(cx: &mut Cx<'_>, why: &str) -> ep9_vm::Throw {
    let mut text = Text::new();
    text.push(why);
    text.push(
        "\nThis is caused by either a bug in Node.js or incorrect usage of Node.js internals.\n\
         Please open an issue with this stack trace at https://github.com/nodejs/node/issues\n",
    );
    errors::throw(cx, Code::InternalAssertion, text)
}

fn reset_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    let handle = open_handle(cx, this)?;
    call_m(cx, handle, "reset", &[])
}

fn under_flush_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let chunk = empty(cx, d)?;
    let text = cx.key("").value();
    call_m(cx, this, "_transform", &[chunk, text, args.get(0)])?;
    Ok(Local::undefined())
}

fn under_final_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    calls::call_as(cx, args.get(0), Local::undefined(), "callback", &[])?;
    Ok(Local::undefined())
}

/// The numbers of the flushes from the weakest to the strongest: `Z_NO_FLUSH`, `Z_BLOCK`, `Z_PARTIAL_FLUSH`,
/// `Z_SYNC_FLUSH`, `Z_FULL_FLUSH`, `Z_FINISH`.
const FLUSHINESS: [i32; 6] = [0, 5, 1, 2, 3, 4];

/// `flushiness[flag]`.
fn strength(flag: Local<'_>) -> Option<usize> {
    let n = flag.as_number()?;
    FLUSHINESS.iter().position(|f| f64::from(*f) == n)
}

/// `maxFlush(a, b)` of two numbers of flushes.
pub(super) fn stronger(a: u32, b: u32) -> u32 {
    let place = |n: u32| FLUSHINESS.iter().position(|f| f.cast_unsigned() == n);
    if place(a) > place(b) { a } else { b }
}

/// The buffer with no byte whose write means the flush `kind`.
fn flush_buffer<'s>(cx: &mut Cx<'s>, d: D<'s>, kind: Local<'s>) -> JsResult<Local<'s>> {
    let n = kind.as_number().unwrap_or(-1.0);
    if !(0.0..=5.0).contains(&n) || n.trunc() != n {
        return Ok(Local::undefined());
    }
    let at = FLUSHES + n as u64;
    let made = d.item(cx, at);
    if !made.is_undefined() {
        return Ok(made);
    }
    let made = empty(cx, d)?;
    d.put(cx, at, made)?;
    Ok(made)
}

/// The flush that `chunk` means, if it is a [`flush_buffer`].
fn flush_of<'s>(cx: &Cx<'s>, d: D<'s>, chunk: Local<'s>) -> Option<i32> {
    (0..6).find(|n| {
        let made = d.item(cx, FLUSHES + *n as u64);
        !made.is_undefined() && made.is_same_bits(&chunk)
    })
}

fn flush_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (mut kind, mut callback) = (args.get(0), args.get(1));
    if kind.is_callable() || (kind.is_undefined() && !cx.to_boolean(callback)) {
        callback = kind;
        kind = read(cx, this, "_defaultFullFlushFlag")?;
    }
    flush_with(cx, d, this, kind, callback)?;
    Ok(Local::undefined())
}

fn flush_with<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    this: Local<'s>,
    kind: Local<'s>,
    callback: Local<'s>,
) -> JsResult<()> {
    let index = read(cx, this, "_flushBoundIdx")?.as_int32();
    let limits = (0.0, options::flush_limit(index));
    let kind = match validate::range(cx, kind, "kind".into(), limits)? {
        Some(_) => kind,
        None => read(cx, this, "_defaultFullFlushFlag")?,
    };
    let has_callback = cx.to_boolean(callback);
    if is_true(cx, this, "writableFinished")? {
        if has_callback {
            tick(cx, d, &[callback])?;
        }
    } else if is_true(cx, this, "writableEnded")? {
        if has_callback {
            let end = cx.key("end").value();
            call_m(cx, this, "once", &[end, callback])?;
        }
    } else {
        let chunk = flush_buffer(cx, d, kind)?;
        let text = cx.key("").value();
        call_m(cx, this, "write", &[chunk, text, callback])?;
    }
    Ok(())
}

fn is_true<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str) -> JsResult<bool> {
    let v = read(cx, v, key)?;
    Ok(cx.to_boolean(v))
}

/// `process.nextTick(...args)`.
fn tick<'s>(cx: &mut Cx<'s>, d: D<'s>, args: &[Local<'s>]) -> JsResult<()> {
    let process = d.item(cx, It::Process);
    call_m(cx, process, "nextTick", args)?;
    Ok(())
}

fn close_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let callback = args.get(0);
    if cx.to_boolean(callback) {
        let d = Data::of(cx, &args)?;
        let finished = d.item(cx, It::Finished);
        cx.call(finished, Local::undefined(), &[this, callback])?;
    }
    call_m(cx, this, "destroy", &[])?;
    Ok(Local::undefined())
}

fn under_destroy_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    close_handle(cx, d, this)?;
    let (e, callback) = (args.get(0), args.get(1));
    calls::call_as(cx, callback, Local::undefined(), "callback", &[e])?;
    Ok(Local::undefined())
}

/// `_close(engine)`.
fn close_handle<'s>(cx: &mut Cx<'s>, d: D<'s>, this: Local<'s>) -> JsResult<()> {
    let v = read(cx, this, "_handle")?;
    if !v.is_undefined_or_null() {
        let f = read(cx, v, "close")?;
        match own_handle(cx, d, v, f, handle::close)? {
            Some(handle) => handle.close(cx)?,
            None => {
                calls::call_as(cx, f, v, "engine._handle?.close", &[])?;
            }
        }
    }
    put(cx, this, "_handle", Local::null())
}

/// The handle `v`, if a call of its function `f` is a step of this module: `f` is still `first`.
fn own_handle<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    v: Local<'s>,
    f: Local<'s>,
    first: HostFn,
) -> JsResult<Option<ZlibHandle<'s>>> {
    match cx.runs_host(f, first) {
        true => ZlibHandle::of(cx, d, v),
        false => Ok(None),
    }
}

fn under_transform_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let chunk = args.get(0);
    let len = byte_length(cx, chunk)?;
    let mut flag = read(cx, this, "_defaultFlushFlag")?;
    if len.as_number() == Some(0.0)
        && let Some(n) = flush_of(cx, d, chunk)
    {
        flag = Local::int32(n);
    }
    // For the last chunk, also apply `_finishFlushFlag`.
    if is_true(cx, this, "writableEnded")?
        && read(cx, this, "writableLength")?.as_number() == len.as_number()
    {
        let last = read(cx, this, "_finishFlushFlag")?;
        if !matches!((strength(flag), strength(last)), (Some(a), Some(b)) if a > b) {
            flag = last;
        }
    }
    process_chunk(cx, d, this, chunk, flag, args.get(2))?;
    Ok(Local::undefined())
}

/// `chunk.byteLength`: what the program says (a write checks it against the bytes that are there).
fn byte_length<'s>(cx: &mut Cx<'s>, chunk: Local<'s>) -> JsResult<Local<'s>> {
    read(cx, chunk, "byteLength")
}

fn under_process_chunk_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (chunk, flag, callback) = (args.get(0), args.get(1), args.get(2));
    if callback.is_callable() {
        process_chunk(cx, d, this, chunk, flag, callback)?;
        return Ok(Local::undefined());
    }
    process_chunk_sync(cx, d, this, chunk, flag)
}

fn params_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (level, strategy, callback) = (args.get(0), args.get(1), args.get(2));
    validate::range(cx, level, "level".into(), (-1.0, 9.0))?;
    validate::range(cx, strategy, "strategy".into(), (0.0, 4.0))?;
    let same = |cx: &mut Cx<'s>, name, v| {
        let now = read(cx, this, name)?;
        Ok(cx.is_strictly_equal(now, v))
    };
    if same(cx, "_level", level)? && same(cx, "_strategy", strategy)? {
        tick(cx, d, &[callback])?;
        return Ok(Local::undefined());
    }
    let data = cx.new_record(&[d.value(), this, level, strategy, callback]);
    let then = cx.new_builtin_closure(params_after, "bound paramsAfterFlushCallback", 0, data);
    let kind = Local::int32(SYNC_FLUSH);
    call_m(cx, this, "flush", &[kind, then.into()])?;
    Ok(Local::undefined())
}

/// `paramsAfterFlushCallback`.
fn params_after<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let [_, this, level, strategy, callback] = bound(cx, &args)?;
    let handle = open_handle(cx, this)?;
    call_m(cx, handle, "params", &[level, strategy])?;
    if !is_true(cx, this, "destroyed")? {
        put(cx, this, "_level", level)?;
        put(cx, this, "_strategy", strategy)?;
        if cx.to_boolean(callback) {
            calls::call_as(cx, callback, none, "callback", &[])?;
        }
    }
    Ok(none)
}

/// What a function of this file was made with.
fn bound<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<[Local<'s>; 5]> {
    let data = cx.closure_data(args.callee());
    match data.as_array() {
        Some(data) => {
            Ok([0, 1, 2, 3, 4].map(|i| cx.dense_element(data, i).unwrap_or(Local::undefined())))
        }
        None => Err(calls::type_error(cx, "ep9_rt: a function with no state")),
    }
}

// ---- a chunk ---------------------------------------------------------------------------------------

/// The 7 arguments of `handle.write` for a stream.
struct StreamWrite<'s> {
    flag: Local<'s>,
    chunk: Local<'s>,
    in_off: Local<'s>,
    in_len: Local<'s>,
    out: Local<'s>,
    out_off: Local<'s>,
    out_len: Local<'s>,
}

impl<'s> StreamWrite<'s> {
    fn args(&self) -> [Local<'s>; 7] {
        [
            self.flag,
            self.chunk,
            self.in_off,
            self.in_len,
            self.out,
            self.out_off,
            self.out_len,
        ]
    }

    /// `handle.write(..)`.
    fn write(&self, cx: &mut Cx<'s>, d: D<'s>, handle: Local<'s>) -> JsResult<()> {
        let f = read(cx, handle, "write")?;
        match own_handle(cx, d, handle, f, handle::write)? {
            Some(own) => {
                let call = WriteCall::of(cx, self.args())?;
                own.write_later(cx, &call)
            }
            None => {
                calls::call_as(cx, f, handle, "handle.write", &self.args())?;
                Ok(())
            }
        }
    }

    /// `handle.writeSync(..)`.
    fn write_sync(&self, cx: &mut Cx<'s>, d: D<'s>, handle: Local<'s>) -> JsResult<()> {
        let f = read(cx, handle, "writeSync")?;
        match own_handle(cx, d, handle, f, handle::write_sync)? {
            Some(own) => {
                let call = WriteCall::of(cx, self.args())?;
                own.write_now(cx, &call)
            }
            None => {
                calls::call_as(cx, f, handle, "handle.writeSync", &self.args())?;
                Ok(())
            }
        }
    }
}

/// Writes a field of the handle `v`, which can be an object of the program.
fn set_field<'s>(
    cx: &mut Cx<'s>,
    own: Option<ZlibHandle<'s>>,
    v: Local<'s>,
    field: Field,
    to: Local<'s>,
) -> JsResult<()> {
    match own {
        Some(own) => own.set(cx, field, to),
        None => {
            let name = handle::FIELDS.get(field as usize).copied().unwrap_or("");
            put(cx, v, name, to)
        }
    }
}

/// `processChunk(self, chunk, flushFlag, cb)`.
fn process_chunk<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    this: Local<'s>,
    chunk: Local<'s>,
    flag: Local<'s>,
    callback: Local<'s>,
) -> JsResult<()> {
    let handle = read(cx, this, "_handle")?;
    if !cx.to_boolean(handle) {
        return tick(cx, d, &[callback]);
    }
    let zero = Local::int32(0);
    let own = ZlibHandle::of(cx, d, handle)?;
    set_field(cx, own, handle, Field::Buffer, chunk)?;
    set_field(cx, own, handle, Field::Cb, callback)?;
    let out_off = read(cx, this, "_outOffset")?;
    let out_len = room_after(cx, this, out_off)?;
    set_field(cx, own, handle, Field::AvailOutBefore, out_len)?;
    let in_len = byte_length(cx, chunk)?;
    set_field(cx, own, handle, Field::AvailInBefore, in_len)?;
    set_field(cx, own, handle, Field::InOff, zero)?;
    set_field(cx, own, handle, Field::FlushFlag, flag)?;
    let out = read(cx, this, "_outBuffer")?;
    let ask = StreamWrite {
        flag,
        chunk,
        in_off: zero,
        in_len,
        out,
        out_off,
        out_len,
    };
    ask.write(cx, d, handle)
}

/// `self._chunkSize - self._outOffset`.
fn room_after<'s>(cx: &mut Cx<'s>, this: Local<'s>, off: Local<'s>) -> JsResult<Local<'s>> {
    let size = read(cx, this, "_chunkSize")?;
    let room = cx.to_number(size)? - cx.to_number(off)?;
    Ok(Local::number(room))
}

fn process_callback_fn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if let Some(handle) = ZlibHandle::of(cx, d, this)? {
        process_callback(cx, d, handle)?;
    }
    Ok(Local::undefined())
}

/// `cb()` of the write that `handle` works for.
fn done<'s>(cx: &mut Cx<'s>, handle: ZlibHandle<'s>, args: &[Local<'s>]) -> JsResult<()> {
    let callback = handle.get(cx, Field::Cb)?;
    calls::call_as(cx, callback, handle.value(), "this.cb", args)?;
    Ok(())
}

/// `processCallback`: the output of one write is in `_outBuffer`, and its numbers are in `_writeState`.
pub(super) fn process_callback<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    handle: ZlibHandle<'s>,
) -> JsResult<()> {
    let null = Local::null();
    let this = handle.get(cx, Field::Owner)?;
    if is_true(cx, this, "destroyed")? {
        handle.set(cx, Field::Buffer, null)?;
        return done(cx, handle, &[]);
    }
    let (out_after, in_after) = state_of(cx, this)?;
    let in_before = handle.get(cx, Field::AvailInBefore)?;
    let in_delta = cx.to_number(in_before)? - in_after;
    add(cx, this, "bytesWritten", in_delta)?;

    let out_before = handle.get(cx, Field::AvailOutBefore)?;
    let have = cx.to_number(out_before)? - out_after;
    let mut is_full = false;
    if have > 0.0 {
        let out = part_of_out(cx, d, this, have)?;
        add(cx, this, "_outOffset", have)?;
        let more = call_m(cx, this, "push", &[out])?;
        is_full = !cx.to_boolean(more);
    } else if have < 0.0 {
        return Err(assertion(cx, "have should not go down"));
    }
    if is_true(cx, this, "destroyed")? {
        return done(cx, handle, &[]);
    }

    // The output buffer is used up: a new one.
    let size = read(cx, this, "_chunkSize")?;
    let off = read(cx, this, "_outOffset")?;
    if out_after == 0.0 || cx.to_number(off)? >= cx.to_number(size)? {
        handle.set(cx, Field::AvailOutBefore, size)?;
        put(cx, this, "_outOffset", Local::int32(0))?;
        let out = new_out(cx, d, size)?;
        put(cx, this, "_outBuffer", out)?;
    }
    if out_after == 0.0 {
        // Not done: once more, with the rest of the input.
        let off = handle.get(cx, Field::InOff)?;
        let off = cx.to_number(off)? + in_delta;
        handle.set(cx, Field::InOff, Local::number(off))?;
        handle.set(cx, Field::AvailInBefore, Local::number(in_after))?;
        if !is_full {
            return write_rest(cx, d, handle, this);
        }
        let old = read(cx, this, "_read")?;
        let none = Local::undefined();
        let data = cx.new_record(&[d.value(), handle.value(), this, old, none]);
        let read_then_write = cx.new_builtin_closure(read_rest, "", 1, data);
        return put(cx, this, "_read", read_then_write);
    }

    if in_after > 0.0 {
        // There is more input and more room: the codec wants no more, so the packed data ended before the input did.
        if is_true(cx, this, "_rejectGarbageAfterEnd")? {
            let e = host::error_of(cx, Code::TrailingJunkAfterStreamEnd, &[])?;
            call_m(cx, this, "destroy", &[e])?;
            return done(cx, handle, &[e]);
        }
        call_m(cx, this, "push", &[null])?;
    }
    handle.set(cx, Field::Buffer, null)?;
    done(cx, handle, &[])
}

/// `[availOutAfter, availInAfter]` of `self._writeState`.
fn state_of<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<(f64, f64)> {
    let state = read(cx, this, "_writeState")?;
    let Some(state) = state.as_object() else {
        return Err(calls::type_error(cx, "the stream has no _writeState"));
    };
    let (a, b) = (cx.get_index(state, 0)?, cx.get_index(state, 1)?);
    Ok((cx.to_number(a)?, cx.to_number(b)?))
}

/// `this[key] += n`.
fn add<'s>(cx: &mut Cx<'s>, this: Local<'s>, key: &str, n: f64) -> JsResult<()> {
    let old = read(cx, this, key)?;
    let sum = cx.to_number(old)? + n;
    put(cx, this, key, Local::number(sum))
}

/// `self._outBuffer.slice(self._outOffset, self._outOffset + have)`.
fn part_of_out<'s>(cx: &mut Cx<'s>, d: D<'s>, this: Local<'s>, have: f64) -> JsResult<Local<'s>> {
    let out = read(cx, this, "_outBuffer")?;
    let off = read(cx, this, "_outOffset")?;
    let from = cx.to_number(off)?;
    slice(cx, d, out, from, from + have)
}

/// `buffer.slice(from, to)`.
fn slice<'s>(cx: &mut Cx<'s>, d: D<'s>, out: Local<'s>, from: f64, to: f64) -> JsResult<Local<'s>> {
    match ViewBytes::of_uint8(cx, out)? {
        Some(view) if from >= 0.0 => {
            let k = d.object(cx, It::Keep)?;
            buffer::view_of(cx, k, view.part(from as u64, to as u64))
        }
        _ => call_m(cx, out, "slice", &[Local::number(from), Local::number(to)]),
    }
}

/// `this.write(..)` with what the last output left of the input.
fn write_rest<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    handle: ZlibHandle<'s>,
    this: Local<'s>,
) -> JsResult<()> {
    let ask = StreamWrite {
        flag: handle.get(cx, Field::FlushFlag)?,
        chunk: handle.get(cx, Field::Buffer)?,
        in_off: handle.get(cx, Field::InOff)?,
        in_len: handle.get(cx, Field::AvailInBefore)?,
        out: read(cx, this, "_outBuffer")?,
        out_off: read(cx, this, "_outOffset")?,
        out_len: read(cx, this, "_chunkSize")?,
    };
    ask.write(cx, d, handle.value())
}

/// The `_read` of a stream whose reader was full: it goes on with the input, and is the old `_read` again.
fn read_rest<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let [d, handle, this, old, _] = bound(cx, &args)?;
    put(cx, this, "_read", old)?;
    let Some(d) = Data::from(d) else {
        return Ok(Local::undefined());
    };
    if let Some(handle) = ZlibHandle::of(cx, d, handle)? {
        write_rest(cx, d, handle, this)?;
    }
    call_m(cx, this, "_read", &[args.get(0)])?;
    Ok(Local::undefined())
}

// ---- a chunk at once -------------------------------------------------------------------------------

/// `new ERR_BUFFER_TOO_LARGE(most)`.
pub(super) fn too_large<'s>(cx: &mut Cx<'s>, most: Local<'s>) -> JsResult<Local<'s>> {
    let most = cx.to_string(most)?;
    let most = cx.to_rust_string(most)?;
    host::error_of(cx, Code::BufferTooLarge, &[&most])
}

/// `processChunkSync(self, chunk, flushFlag)`.
pub(super) fn process_chunk_sync<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    this: Local<'s>,
    chunk: Local<'s>,
    flag: Local<'s>,
) -> JsResult<Local<'s>> {
    let in_len = byte_length(cx, chunk)?;
    let mut in_before = cx.to_number(in_len)?;
    let size_v = read(cx, this, "_chunkSize")?;
    let size = cx.to_number(size_v)?;
    let off = read(cx, this, "_outOffset")?;
    let mut offset = cx.to_number(off)?;
    let mut out_before = size - offset;
    let (mut in_off, mut n_read, mut input_read) = (0.0, 0.0, 0.0);
    let parts = cx.new_array();
    let mut count = 0;
    let handle = read(cx, this, "_handle")?;
    let mut out = read(cx, this, "_outBuffer")?;
    let k_error = d.key(cx, It::KError)?;

    // (an error comes by `[kError]` in this turn, and as an event in a later one: somebody must listen)
    let (event, listener) = (cx.key("error").value(), d.item(cx, It::Noop));
    call_m(cx, this, "on", &[event, listener])?;

    let in_after = loop {
        let ask = StreamWrite {
            flag,
            chunk,
            in_off: Local::number(in_off),
            in_len: Local::number(in_before),
            out,
            out_off: Local::number(offset),
            out_len: Local::number(out_before),
        };
        ask.write_sync(cx, d, handle)?;
        let e = read_key(cx, this, k_error)?;
        if cx.to_boolean(e) {
            return Err(cx.throw(e));
        }
        let (out_after, in_after) = state_of(cx, this)?;
        let in_delta = in_before - in_after;
        input_read += in_delta;
        let have = out_before - out_after;
        if have > 0.0 {
            let part = slice(cx, d, out, offset, offset + have)?;
            offset += have;
            cx.create_data_property_index_or_throw(parts, count, part)?;
            count += 1;
            n_read += have;
            let most = read(cx, this, "_maxOutputLength")?;
            if n_read > cx.to_number(most)? {
                close_handle(cx, d, this)?;
                let e = too_large(cx, most)?;
                return Err(cx.throw(e));
            }
        } else if have < 0.0 {
            return Err(assertion(cx, "have should not go down"));
        }
        // The output buffer is used up: a new one.
        if out_after == 0.0 || offset >= size {
            out_before = size;
            offset = 0.0;
            out = new_out(cx, d, size_v)?;
        }
        if out_after != 0.0 {
            break in_after;
        }
        in_off += in_delta;
        in_before = in_after;
    };

    if in_after > 0.0 && is_true(cx, this, "_rejectGarbageAfterEnd")? {
        close_handle(cx, d, this)?;
        return Err(throw_with(cx, Code::TrailingJunkAfterStreamEnd, &[]));
    }
    put(cx, this, "bytesWritten", Local::number(input_read))?;
    close_handle(cx, d, this)?;
    match count {
        0 => empty(cx, d),
        1 => Ok(cx.dense_element(parts, 0).unwrap_or(Local::undefined())),
        _ => {
            // (minizlib puts a function here that gives the parts)
            let class = d.item(cx, It::Buffer);
            call_m(cx, class, "concat", &[parts.into(), Local::number(n_read)])
        }
    }
}

// ---- errors ----------------------------------------------------------------------------------------

/// The error of `zlibOnError`.
pub(super) fn error_of<'s>(cx: &mut Cx<'s>, problem: &Problem) -> JsResult<Local<'s>> {
    let message = calls::text(cx, &problem.message)?;
    let code = calls::text(cx, &problem.code)?;
    make_error(cx, message, Local::int32(problem.errno), code)
}

fn make_error<'s>(
    cx: &mut Cx<'s>,
    message: Local<'s>,
    errno: Local<'s>,
    code: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(text) = code.as_string()
        && cx.to_rust_string(text)? == Code::TrailingJunkAfterStreamEnd.name()
    {
        return host::error_of(cx, Code::TrailingJunkAfterStreamEnd, &[]);
    }
    let message = cx.to_string(message)?;
    let message = cx.to_rust_string(message)?;
    let t = calls::error(cx, &message);
    let e = cx.catch_exception(t)?;
    if let Some(o) = e.as_object() {
        calls::add(cx, o, "errno", errno)?;
        calls::add(cx, o, "code", code)?;
    }
    Ok(e)
}

/// `zlibOnError(message, errno, code)`: there is no way back for the stream.
fn on_error<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let owner = d.key(cx, It::Owner)?;
    let stream = read_key(cx, this, owner)?;
    let e = make_error(cx, args.get(0), args.get(1), args.get(2))?;
    call_m(cx, stream, "destroy", &[e])?;
    let key = d.key(cx, It::KError)?;
    cx.put(stream, key, e)?;
    Ok(Local::undefined())
}
