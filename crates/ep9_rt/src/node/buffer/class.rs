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
// Ported for ep9 from Node.js lib/buffer.js, with FastBuffer of lib/internal/buffer.js (v24.22.1).

//! `Buffer` and the exports of `node:buffer` as tables of host functions: the constructor, its static
//! members and the parts that node's `lib/buffer.js` has for them (a port of node v24.22.1, MIT; each
//! function names the lines that it follows). The methods are in `methods.rs`.
//!
//! ```text
//!  make ─► the record (mod.rs) = the closure data of each function
//!    FastBuffer   class, extends Uint8Array ─► its prototype object IS Buffer.prototype
//!    Buffer       function of the old kind, [[Prototype]] = Uint8Array, + the static members
//!    exports      { Buffer, SlowBuffer, transcode, .., constants, INSPECT_MAX_BYTES }
//! ```
//!
//! | Rule | |
//! |---|---|
//! | A member that a program can replace | `Buffer.alloc`, `Buffer.from`, `Buffer.poolSize`, `Buffer[Symbol.hasInstance]` and `Buffer.prototype` are read at each use, where node reads them |
//! | A view | is made directly when no step of the class FastBuffer can run code or throw; else `new FastBuffer(..)` runs |

use ep9_vm::{
    Args, Cx, HostDataForm, HostKey, HostTable, IntrinsicId, JsObject, JsResult, Local, PropAttrs,
    WellKnownSymbol,
};

use super::check::{self, old_kind};
use super::codec::{self, Enc};
use super::methods::{self, fill_all, order};
use super::{
    ALLOC_FN, CONSTANTS, COUNT, CTOR, FAST, FILL, FIRST_POOL, HAS_INSTANCE, INSTANCE_KEY, KEEPER,
    LENGTH, MAX_LENGTH, MAX_STRING, MEMORY, OFFSET, POOL_AT, PROTO, PROTOTYPE, RECORD, SAME_VALUE,
    SET, SHOWN, SLOTS, SLOW, SLOW_FN, SUBARRAY, SUBARRAY_FN, UINT8, VALUE_OF, ViewBytes, WARNED,
    allocate, from_string, own, place, pool_half, pool_view, with_text,
};
use super::{ATOB, BTOA, ENCODING_KEY, SLOW_SHOWN, exports, numbers};
use crate::keep;
use crate::node::{get, process};
use crate::web::{base64, slots};

/// What a stack trace names for the functions, as node.
const FILE: &str = "node:buffer";

/// {enumerable}: the members that node defines with no other attribute.
const SHOWN_ONLY: PropAttrs = PropAttrs {
    writable: false,
    enumerable: true,
    configurable: false,
};

/// The record: what each function of the module gets as its closure data.
#[derive(Clone, Copy)]
pub(super) struct Lib<'s> {
    pub(super) record: Local<'s>,
}

impl<'s> Lib<'s> {
    #[inline]
    pub(super) fn of(cx: &Cx<'s>, args: &Args<'s>) -> Lib<'s> {
        Lib {
            record: cx.closure_data(args.callee()),
        }
    }

    #[inline(always)]
    pub(super) fn slot(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s>> {
        if let Some(record) = self.record.as_object()
            && let Some(v) = cx.dense_element(record, i)
        {
            return Ok(v);
        }
        self.slow_slot(cx, i)
    }

    #[cold]
    #[inline(never)]
    fn slow_slot(self, cx: &mut Cx<'s>, i: u64) -> JsResult<Local<'s>> {
        let [v] = slots(cx, self.record, i)?;
        Ok(v)
    }

    /// `v[key]`, with the key in the slot `i`.
    #[inline]
    pub(super) fn read(self, cx: &mut Cx<'s>, v: Local<'s>, i: u64) -> JsResult<Local<'s>> {
        let key = self.slot(cx, i)?;
        match cx.as_key(key) {
            Some(key) => cx.get_v(v, key),
            None => Ok(Local::undefined()),
        }
    }

    /// `v.length`.
    #[inline]
    pub(super) fn length(self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
        self.read(cx, v, LENGTH)
    }

    /// Whether `v.valueOf` and `v.length` of the view `v` are the function and the getter of the engine, so
    /// that a read of them runs no code of the program.
    fn is_usual_view(self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
        let [name, value_of, count] = slots(cx, self.record, VALUE_OF)?;
        let length = self.slot(cx, LENGTH)?;
        let (Some(name), Some(length)) = (cx.as_key(name), cx.as_key(length)) else {
            return Ok(false);
        };
        if value_of.is_undefined() || count.is_undefined() {
            return Ok(false);
        }
        let mut above = v.as_object();
        let mut is_length_known = false;
        while let Some(o) = above.filter(|o| cx.is_quiet_object(*o)) {
            if !is_length_known && cx.has_own_property(o, length)? {
                if !cx.own_is_as(o, length, count, true) {
                    return Ok(false);
                }
                is_length_known = true;
            }
            if cx.has_own_property(o, name)? {
                return Ok(is_length_known && cx.own_is_as(o, name, value_of, false));
            }
            above = cx.get_prototype_of(o)?.as_object();
        }
        Ok(false)
    }
}

old_kind! {
    buffer_fn => buffer;
    from_fn => from;
    alloc_fn => alloc;
    alloc_unsafe_fn => alloc_unsafe;
    alloc_unsafe_slow_fn => alloc_unsafe_slow;
    is_buffer_fn => is_buffer;
    compare_fn => compare;
    is_encoding_fn => is_encoding;
    concat_fn => concat;
    byte_length_fn => byte_length;
    copy_bytes_from_fn => exports::copy_bytes_from;
}

pub(super) fn from_is_ours<'s>(cx: &Cx<'s>, v: Local<'s>) -> bool {
    cx.runs_host(v, from_fn)
}

/// `class FastBuffer extends Uint8Array {}` (lib/internal/buffer.js 960), which `Buffer[Symbol.species]`
/// gives.
fn fast_table(t: &mut HostTable) {
    t.file("node:internal/buffer");
    t.class("FastBuffer", 0, fast_buffer);
}

fn buffer_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("Buffer", 3, buffer_fn);
    t.on_class();
    let all = PropAttrs::ALL;
    t.number("poolSize", FIRST_POOL as f64).attrs(all);
    t.method("from", 3, from_fn).attrs(all).constructs();
    t.method("copyBytesFrom", 3, copy_bytes_from_fn)
        .attrs(all)
        .constructs();
    t.method("of", 0, of).attrs(all);
    t.method("alloc", 3, alloc_fn).attrs(all).constructs();
    t.method("allocUnsafe", 1, alloc_unsafe_fn)
        .attrs(all)
        .constructs();
    t.method("allocUnsafeSlow", 1, alloc_unsafe_slow_fn)
        .attrs(all)
        .constructs();
    t.method("isBuffer", 1, is_buffer_fn)
        .attrs(all)
        .constructs()
        .short_with_data::<IsBuffer>(1);
    t.method("compare", 2, compare_fn).attrs(all).constructs();
    t.method("isEncoding", 1, is_encoding_fn)
        .attrs(all)
        .constructs();
    t.method("concat", 2, concat_fn).attrs(all).constructs();
    t.method("byteLength", 2, byte_length_fn)
        .attrs(all)
        .constructs();
    t.getter(WellKnownSymbol::SPECIES, species).named("get");
    t.same(HostKey::Item(ENCODING_KEY as u32), "isEncoding")
        .attrs(all);
}

fn exports_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.item("Buffer", CTOR as u32).attrs(all);
    t.item("SlowBuffer", SLOW_SHOWN as u32).attrs(all);
    exports::members(t);
    t.number("kMaxLength", MAX_LENGTH).attrs(all);
    t.number("kStringMaxLength", MAX_STRING as f64).attrs(all);
    t.item("btoa", BTOA as u32).attrs(all);
    t.item("atob", ATOB as u32).attrs(all);
    t.item("constants", CONSTANTS as u32).attrs(SHOWN_ONLY);
}

fn constants_table(t: &mut HostTable) {
    t.number("MAX_LENGTH", MAX_LENGTH).attrs(SHOWN_ONLY);
    t.number("MAX_STRING_LENGTH", MAX_STRING as f64)
        .attrs(SHOWN_ONLY);
}

/// The 2 functions of the accessor `INSPECT_MAX_BYTES`, whose names are not that of the property.
fn shown_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("get", 0, shown);
    t.method("set", 1, set_shown);
}

/// Makes the module: the record in `K.mods`, and the exports of `node:buffer`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let record = cx.new_record(&[Local::undefined(); SLOTS]);
    let put = |cx: &mut Cx<'s>, i: u64, v: Local<'s>| {
        cx.set_dense_item(record, i, v);
    };
    put(cx, KEEPER, k.into());
    put(cx, POOL_AT, Local::int32(0));
    put(cx, WARNED, Local::int32(0));
    put(cx, SHOWN, Local::int32(50));
    for (i, name) in [
        (CTOR + 1, "poolSize"),
        (LENGTH, "length"),
        (SUBARRAY, "subarray"),
        (VALUE_OF, "valueOf"),
        (PROTOTYPE, "prototype"),
        (SLOW, "allocUnsafeSlow"),
        (MEMORY, "buffer"),
        (OFFSET, "byteOffset"),
    ] {
        let key = cx.key(name);
        put(cx, i, key.into());
    }
    // (the functions of before any program, as node's primordials)
    let functions = cx.intrinsic(IntrinsicId::FunctionPrototype);
    let v = check::typed_method(cx, "set");
    put(cx, SET, v);
    let v = check::typed_method(cx, "fill");
    put(cx, FILL, v);
    let key = cx.well_known_symbol(WellKnownSymbol::HAS_INSTANCE);
    put(cx, INSTANCE_KEY, key.into());
    let v = cx.get(functions, key)?;
    put(cx, HAS_INSTANCE, v);
    let [same, count] = check::engine_reads(cx)?;
    put(cx, SAME_VALUE, same);
    put(cx, COUNT, count);

    let name = cx.new_string("kIsEncodingSymbol")?;
    let key = cx.new_symbol(name)?;
    put(cx, ENCODING_KEY, key.into());
    let [atob, btoa] = base64::functions(cx, k)?;
    put(cx, ATOB, atob);
    put(cx, BTOA, btoa);

    let parent: Local<'s> = cx.intrinsic(IntrinsicId::Uint8Array).into();
    let fast = cx.new_host_class(fast_table, record, parent.as_function())?;
    let class = cx.new_host_class(buffer_table, record, None)?;
    cx.set_prototype_of(class, parent)?;
    let proto = cx.get(fast, "prototype")?;
    cx.put(class, "prototype", proto)?;
    cx.put(proto, "constructor", class)?;
    if let Some(proto) = proto.as_object() {
        cx.define_host_members(proto, numbers::table, record)?;
        cx.define_host_members(proto, methods::table, record)?;
        let v = cx.get(proto, "subarray")?;
        put(cx, SUBARRAY_FN, v);
    }
    for (i, name) in [(ALLOC_FN, "alloc"), (SLOW_FN, "allocUnsafeSlow")] {
        let v = cx.get(class, name)?;
        put(cx, i, v);
    }
    put(cx, FAST, fast.into());
    put(cx, PROTO, proto);
    put(cx, CTOR, class.into());
    keep::mods_set(cx, k, RECORD, record.into())?;

    let constants = cx.new_object();
    cx.define_host_members(constants, constants_table, Local::undefined())?;
    put(cx, CONSTANTS, constants.into());
    let slow = exports::slow_buffer(cx, record.into())?;
    put(cx, SLOW_SHOWN, slow.into());
    let exports = cx.new_object();
    cx.define_host_members(exports, exports_table, record)?;
    let pair = cx.new_object();
    cx.define_host_members(pair, shown_table, record)?;
    let accessor = ep9_vm::PropertyDescriptor {
        value: None,
        writable: None,
        get: Some(cx.get(pair, "get")?),
        set: Some(cx.get(pair, "set")?),
        enumerable: Some(true),
        configurable: Some(true),
    };
    cx.define_property_or_throw(exports, "INSPECT_MAX_BYTES", accessor)?;
    Ok(exports.into())
}

/// `get INSPECT_MAX_BYTES()` of the exports.
fn shown<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Lib::of(cx, &args).slot(cx, SHOWN)
}

/// `set INSPECT_MAX_BYTES(val)` of the exports.
fn set_shown<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    check::number(cx, args.get(0), "INSPECT_MAX_BYTES", None)?;
    cx.set_dense_item(lib.record, SHOWN, args.get(0));
    Ok(Local::undefined())
}

// ---- the classes ---------------------------------------------------------------------------------

/// `new FastBuffer(...args)`: `super(...args)`.
fn fast_buffer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return Err(
            cx.throw_type_error("Class constructor FastBuffer cannot be invoked without 'new'")
        );
    }
    // (%Uint8Array% looks at 3 arguments)
    let list = [args.get(0), args.get(1), args.get(2)];
    let list = list.get(..args.len()).unwrap_or(&list);
    Ok(cx.construct_super(args.callee(), list, new_target)?.into())
}

/// `new FastBuffer(...args)` with all its steps.
pub(super) fn new_fast<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let fast = lib.slot(cx, FAST)?;
    Ok(cx.construct(fast, args, fast)?.into())
}

/// `new FastBuffer()`.
pub(super) fn empty<'s>(cx: &mut Cx<'s>, lib: Lib<'s>) -> JsResult<Local<'s>> {
    let proto = lib.slot(cx, PROTO)?;
    own(cx, proto, &[], 0)
}

/// `new FastBuffer(len)`: `len` bytes of 0.
pub(super) fn zeroed<'s>(cx: &mut Cx<'s>, record: Local<'s>, len: u64) -> JsResult<Local<'s>> {
    let [proto] = slots(cx, record, PROTO)?;
    let of_bytes = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    Ok(cx.new_typed_array_of(of_bytes, proto, UINT8, len)?.into())
}

/// `get [Symbol.species]()` (lib/buffer.js 318).
fn species<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Lib::of(cx, &args).slot(cx, FAST)
}

/// `Buffer(arg, encodingOrOffset, length)`, with and without `new` (lib/buffer.js 306-316).
fn buffer<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    warn_of_old_form(cx, lib)?;
    let (arg, second) = (args.get(0), args.get(1));
    let class = lib.slot(cx, CTOR)?;
    if arg.is_number() {
        if second.is_string() {
            return Err(check::invalid_type(cx, "string", &["string"], arg));
        }
        return invoke(cx, class, "alloc", "Buffer.alloc", &[arg]);
    }
    let list = [arg, second, args.get(2)];
    invoke(cx, class, "from", "Buffer.from", &list)
}

/// `this[name](...args)`; `text` is what node's error names when it is no function.
fn invoke<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    name: &str,
    text: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = cx.get_v(this, name)?;
    if !cx.is_callable(f) {
        return Err(cx.throw_type_error(&format!("{text} is not a function")));
    }
    cx.call(f, this, args)
}

/// node's `showFlaggedDeprecation` (lib/buffer.js 209-226): one warning in the life of the program, for a
/// caller that is in no `node_modules` folder. It looks at 10,000 callers at most.
fn warn_of_old_form<'s>(cx: &mut Cx<'s>, lib: Lib<'s>) -> JsResult<()> {
    let count = match lib.slot(cx, WARNED)?.as_int32() {
        Some(n) if n < 10_000 => n + 1,
        _ => return Ok(()),
    };
    cx.set_dense_item(lib.record, WARNED, Local::int32(count));
    let mut inside = false;
    cx.each_running_file(|file| {
        inside = in_node_modules(file);
        false
    });
    if inside {
        return Ok(());
    }
    let Some(k) = lib.slot(cx, KEEPER)?.as_object() else {
        return Ok(());
    };
    let process = get(cx, k, "node:process")?;
    let text = cx.new_string(
        "Buffer() is deprecated due to security and usability issues. Please use the Buffer.alloc(), \
         Buffer.allocUnsafe(), or Buffer.from() methods instead.",
    )?;
    let kind = cx.new_string("DeprecationWarning")?;
    let code = cx.new_string("DEP0005")?;
    let list = [text.into(), kind.into(), code.into()];
    invoke(cx, process, "emitWarning", "process.emitWarning", &list)?;
    cx.set_dense_item(lib.record, WARNED, Local::boolean(true));
    Ok(())
}

/// Whether a folder `node_modules` is in the path of a file that is not one of node's.
fn in_node_modules(file: &str) -> bool {
    // (the file of eval code is `<eval>` or `<anonymous>`)
    if file.starts_with("node:") || file.starts_with('<') {
        return false;
    }
    let mut folders = file.split(['/', '\\']);
    folders.next();
    folders.next_back();
    folders.any(|name| name == "node_modules")
}

/// `v instanceof Buffer` (InstanceofOperator, sec-instanceofoperator).
pub(super) fn is_instance<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, v: Local<'s>) -> JsResult<bool> {
    let class = lib.slot(cx, CTOR)?;
    if let Some(known) = cx.known_instance(v, class) {
        return Ok(known);
    }
    let usual = lib.slot(cx, HAS_INSTANCE)?;
    let f = lib.read(cx, class, INSTANCE_KEY)?;
    if !f.is_same_bits(&usual) && !f.is_undefined_or_null() {
        let r = cx.call(f, class, &[v])?;
        return Ok(cx.to_boolean(r));
    }
    // OrdinaryHasInstance steps 3 to 7.
    let Some(mut o) = v.as_object() else {
        return Ok(false);
    };
    let proto = lib.read(cx, class, PROTOTYPE)?;
    if !proto.is_object() {
        // (the function throws the error of the engine)
        let r = cx.call(usual, class, &[v])?;
        return Ok(cx.to_boolean(r));
    }
    let mut hops = 0;
    while let Some(above) = cx.prototype_walk_step(o, &mut hops)?.as_object() {
        if above.is_same_bits(&proto) {
            return Ok(true);
        }
        o = above;
    }
    Ok(false)
}

/// `Buffer.isBuffer(v)` (and detached `isBuffer(v)`) with no host frame, when `instanceof` runs
/// no code of the program.
struct IsBuffer;

impl HostDataForm for IsBuffer {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        data: Local<'s>,
        this: Local<'s>,
        v: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let ctor = if cx.runs_host(this, buffer_fn) {
            this
        } else {
            cx.dense_element(data.as_object()?, CTOR)?
        };
        cx.known_instance(v, ctor).map(Local::boolean)
    }
}

/// `Buffer.isBuffer(b)` (lib/buffer.js 602).
fn is_buffer<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    Ok(Local::boolean(is_instance(cx, lib, args.get(0))?))
}

// ---- new buffers ---------------------------------------------------------------------------------

/// `Buffer.alloc(size, fill, encoding)` (lib/buffer.js 440-447).
fn alloc<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let size = check::size(cx, args.get(0))?;
    let b = zeroed(cx, lib.record, place(args.get(0)))?;
    let fill = args.get(1);
    if fill.is_undefined() || fill.as_number() == Some(0.0) || size <= 0.0 {
        return Ok(b);
    }
    let end = lib.length(cx, b)?;
    fill_all(cx, lib, b, [fill, Local::int32(0), end, args.get(2)])
}

/// The Buffer of 7 bytes of 0 that `f(7)` gives, if `f` is `Buffer.alloc` of this file.
pub(in crate::node) fn alloc_as_ours<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    len: u64,
) -> JsResult<Option<Local<'s>>> {
    if !cx.runs_host(f, alloc_fn) {
        return Ok(None);
    }
    let record = cx.closure_data(f);
    zeroed(cx, record, len).map(Some)
}

/// `Buffer.allocUnsafe(size)` (lib/buffer.js 454).
fn alloc_unsafe<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    check::size(cx, args.get(0))?;
    allocate(cx, lib.record, place(args.get(0)))
}

/// `Buffer.allocUnsafeSlow(size)` (lib/buffer.js 466).
pub(super) fn alloc_unsafe_slow<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    check::size(cx, args.get(0))?;
    zeroed(cx, lib.record, place(args.get(0)))
}

/// `Buffer.of(...items)` (lib/buffer.js 424-431): an arrow function, so it has no `new`.
fn of<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let b = zeroed(cx, record, args.len() as u64)?;
    for (i, v) in (0..).zip(args.iter()) {
        cx.typed_put(b, i, v)?;
    }
    Ok(b)
}

/// `Buffer.from(value, encodingOrOffset, length)` (lib/buffer.js 337-369).
fn from<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    from_value(cx, lib, args.get(0), args.get(1), args.get(2))
}

/// The most objects in objects that `Buffer.from` looks at: node calls itself for each, up to the end of
/// its stack.
const MOST_INNER: u32 = 10_000;

fn from_value<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    mut value: Local<'s>,
    second: Local<'s>,
    length: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut depth = 0;
    loop {
        if let Some(s) = value.as_string() {
            return from_text(cx, lib, s, second);
        }
        if !value.is_object() || cx.is_callable(value) {
            break;
        }
        if is_any_array_buffer(cx, value) {
            return from_array_buffer(cx, lib, value, second, length);
        }
        if let Some(b) = from_view(cx, lib, value)? {
            return Ok(b);
        }
        // `value.valueOf && value.valueOf()`: 2 reads.
        let mut inner = cx.get_v(value, "valueOf")?;
        if cx.to_boolean(inner) {
            inner = invoke(cx, value, "valueOf", "value.valueOf", &[])?;
        }
        if inner.is_same_bits(&value)
            || !inner.is_string() && (!inner.is_object() || cx.is_callable(inner))
        {
            break;
        }
        depth += 1;
        if depth > MOST_INNER {
            return Err(cx.throw_range_error("Maximum call stack size exceeded"));
        }
        value = inner;
    }
    if value.is_object() && !cx.is_callable(value) {
        if let Some(b) = from_object(cx, lib, value)? {
            return Ok(b);
        }
        let to_primitive = cx.well_known_symbol(WellKnownSymbol::TO_PRIMITIVE);
        let f = cx.get_v(value, to_primitive)?;
        if cx.is_callable(f) {
            // (node reads it again for the call)
            let f = cx.get_v(value, to_primitive)?;
            let hint = cx.new_string("string")?;
            let v = cx.call(f, value, &[hint.into()])?;
            if let Some(s) = v.as_string() {
                return from_text(cx, lib, s, second);
            }
        }
    }
    let kinds = [
        "string",
        "Buffer",
        "ArrayBuffer",
        "Array",
        "Array-like Object",
    ];
    Err(check::invalid_type(cx, "first argument", &kinds, value))
}

fn is_any_array_buffer<'s>(cx: &Cx<'s>, v: Local<'s>) -> bool {
    v.is_object() && (cx.is_array_buffer(v) || cx.is_shared_array_buffer(v))
}

/// node's `fromString` (lib/buffer.js 529-540): an encoding that is no string is utf8.
fn from_text<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    s: Local<'s, ep9_vm::JsString>,
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    let enc = match encoding.as_string() {
        Some(name) if cx.string_len(name) > 0 => check::known_encoding(cx, encoding)?,
        _ => Enc::Utf8,
    };
    from_string(cx, lib.record, s, enc)
}

/// node's `fromArrayBuffer` (lib/buffer.js 542-569).
fn from_array_buffer<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    buffer: Local<'s>,
    offset: Local<'s>,
    length: Local<'s>,
) -> JsResult<Local<'s>> {
    let at = if offset.is_undefined() {
        0.0
    } else {
        let n = cx.to_number(offset)?;
        if n.is_nan() { 0.0 } else { n }
    };
    let have = cx.get_v(buffer, "byteLength")?;
    let most = cx.to_number(have)? - at;
    if most < 0.0 {
        return Err(check::out_of_bounds(cx, Some("offset")));
    }
    let mut len = length;
    if !length.is_undefined() {
        let n = cx.to_number(length)?;
        if n > most {
            return Err(check::out_of_bounds(cx, Some("length")));
        }
        len = Local::number(if n > 0.0 { n } else { 0.0 });
    }
    let at = Local::number(at);
    let proto = lib.slot(cx, PROTO)?;
    match cx.typed_view_in_place(proto, UINT8, buffer, at, len) {
        Some(b) => Ok(b.into()),
        None => new_fast(cx, lib, &[buffer, at, len]),
    }
}

/// `Buffer.from(view)` for a TypedArray whose `valueOf` and `length` are those of the engine: the steps of
/// [`from_value`] with no read. `None`: nothing is done.
fn from_view<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, v: Local<'s>) -> JsResult<Option<Local<'s>>> {
    if cx.typed_array_element(v).is_none() || !lib.is_usual_view(cx, v)? {
        return Ok(None);
    }
    let n = cx.typed_array_length(v)?.unwrap_or(0);
    from_items(cx, lib, v, n as f64).map(Some)
}

/// node's `fromObject` (lib/buffer.js 587-598).
fn from_object<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let length = lib.length(cx, o)?;
    let is_list = !length.is_undefined() || {
        let buffer = cx.get_v(o, "buffer")?;
        is_any_array_buffer(cx, buffer)
    };
    if is_list {
        return if lib.length(cx, o)?.is_number() {
            from_array_like(cx, lib, o).map(Some)
        } else {
            empty(cx, lib).map(Some)
        };
    }
    let kind = cx.get_v(o, "type")?;
    let is_json = match kind.as_string() {
        Some(s) if cx.string_len(s) == 6 => cx.to_rust_string(kind)? == "Buffer",
        _ => false,
    };
    if is_json {
        let data = cx.get_v(o, "data")?;
        if cx.is_array_or_throw(data)? {
            let data = cx.get_v(o, "data")?;
            return from_array_like(cx, lib, data).map(Some);
        }
    }
    Ok(None)
}

/// node's `fromArrayLike` (lib/buffer.js 571-585).
pub(super) fn from_array_like<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    o: Local<'s>,
) -> JsResult<Local<'s>> {
    let length = lib.length(cx, o)?;
    let n = check::compared(cx, length)?;
    from_items(cx, lib, o, n)
}

/// The rest of [`from_array_like`] for `n` items.
fn from_items<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: Local<'s>, n: f64) -> JsResult<Local<'s>> {
    if n <= 0.0 {
        return empty(cx, lib);
    }
    if n < pool_half(cx, lib.record)? as f64 {
        let b = pool_view(cx, lib.record, n as u64)?;
        set_all(cx, lib, b, o, 0)?;
        return Ok(b);
    }
    new_fast(cx, lib, &[o])
}

/// `%TypedArray%.prototype.set.call(target, source, at)` for a new Buffer `target`.
pub(super) fn set_all<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    target: Local<'s>,
    source: Local<'s>,
    at: u64,
) -> JsResult<()> {
    let to = ViewBytes::of(cx, target)?.part(at, u64::MAX);
    if let Some(from) = ViewBytes::of_uint8(cx, source)?
        && from.len > 0
        && from.len <= to.len
    {
        super::copy_span(cx, from, to)?;
        return Ok(());
    }
    if let Some(n) = cx.array_length(source).filter(|n| *n <= to.len) {
        let mut done = 0;
        while done < n {
            match cx.typed_store_numbers(target, at + done, source, done, n) {
                0 => break,
                some => done += some,
            }
        }
        if done == n {
            return Ok(());
        }
    }
    let set = lib.slot(cx, SET)?;
    cx.call(set, target, &[source, Local::number(at as f64)])?;
    Ok(())
}

// ---- the other static members --------------------------------------------------------------------

/// `Buffer.compare(buf1, buf2)` (lib/buffer.js 606-620).
fn compare<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let (a, b) = (args.get(0), args.get(1));
    check::uint8(cx, a, "buf1")?;
    check::uint8(cx, b, "buf2")?;
    if a.is_same_bits(&b) {
        return Ok(Local::int32(0));
    }
    let (a, b) = (ViewBytes::of(cx, a)?, ViewBytes::of(cx, b)?);
    Ok(Local::int32(order(cx, a, b)? as i32))
}

/// `Buffer.isEncoding(encoding)` (lib/buffer.js 622).
fn is_encoding<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let known = super::name_enc(cx, args.get(0))?;
    Ok(Local::boolean(known.is_some()))
}

/// `Buffer.byteLength(string, encoding)` (lib/buffer.js 854-887).
fn byte_length<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let v = args.get(0);
    let Some(s) = v.as_string() else {
        if process::is_view(cx, v) || is_any_array_buffer(cx, v) {
            return cx.get_v(v, "byteLength");
        }
        let kinds = ["string", "Buffer", "ArrayBuffer"];
        return Err(check::invalid_type(cx, "string", &kinds, v));
    };
    let name = args.get(1);
    let enc = if name.is_undefined() || cx.string_len(s) == 0 || !cx.to_boolean(name) {
        Enc::Utf8
    } else {
        // (node: an unknown name is utf8)
        check::encoding_ops(cx, name)?.unwrap_or(Enc::Utf8)
    };
    let n = with_text(cx, s, |t| codec::byte_len(t, enc))?;
    Ok(Local::number(n as f64))
}

/// `list.length` of an Array or a proxy of one, as a side of `<`.
#[inline]
fn count<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, list: Local<'s>) -> JsResult<f64> {
    if let Some(n) = cx.array_length(list) {
        return Ok(n as f64);
    }
    let n = lib.length(cx, list)?;
    check::compared(cx, n)
}

/// `list[i]`.
#[inline]
fn item<'s>(cx: &mut Cx<'s>, list: Local<'s, JsObject>, i: u64) -> JsResult<Local<'s>> {
    match cx.dense_element(list, i) {
        Some(v) => Ok(v),
        None => cx.get_index(list, i),
    }
}

/// The count of the bytes of `list[i]`, which must be a Uint8Array. `again`: node reads the item a second
/// time for the error.
#[inline]
fn length_of_part<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsObject>,
    i: u64,
    again: bool,
) -> JsResult<u64> {
    let mut v = item(cx, list, i)?;
    if let Some(span) = ViewBytes::of_uint8(cx, v)? {
        return Ok(span.len);
    }
    if again {
        v = item(cx, list, i)?;
    }
    let name = format!("list[{i}]");
    Err(check::invalid_type(cx, &name, &["Buffer", "Uint8Array"], v))
}

/// The first items of the Array `list` as long as no step for them can run code or throw: Uint8Arrays with
/// bytes, which fit into `to`. Copies them there if it is given. The count of the items and of their bytes.
fn usual_parts<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s>,
    to: Option<ViewBytes<'s>>,
) -> JsResult<(u64, u64)> {
    let mut run = [Local::undefined(); 16];
    let (mut done, mut at) = (0, 0u64);
    loop {
        let n = cx.dense_items(list, done, &mut run);
        for v in run.iter().take(n) {
            // (a view with no bytes can be one on a detached buffer, for which `set` throws)
            let Some(span) = ViewBytes::of_uint8(cx, *v)?.filter(|s| s.len > 0) else {
                return Ok((done, at));
            };
            if let Some(to) = to {
                let room = to.part(at, u64::MAX);
                if span.len > room.len {
                    return Ok((done, at));
                }
                super::copy_span(cx, span, room)?;
            }
            at += span.len;
            done += 1;
        }
        if n < run.len() {
            return Ok((done, at));
        }
    }
}

/// `Buffer.concat(list, length)` (lib/buffer.js 628-697).
fn concat<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args);
    let v = args.get(0);
    let list = match v.as_object() {
        Some(list) if cx.is_array_or_throw(v)? => list,
        _ => return Err(check::invalid_type(cx, "list", &["Array"], v)),
    };
    let first = match cx.array_length(v) {
        Some(n) => Local::number(n as f64),
        None => {
            // (the first read is that of node's validateArray)
            count(cx, lib, v)?;
            lib.length(cx, v)?
        }
    };
    if first.as_number() == Some(0.0) {
        return empty(cx, lib);
    }
    let limit = args.get(1);
    let given = !limit.is_undefined();
    if given {
        check::whole(cx, limit, "length", MAX_LENGTH)?;
    }
    let (mut i, mut sum) = usual_parts(cx, v, None)?;
    while (i as f64) < count(cx, lib, v)? {
        sum += length_of_part(cx, list, i, given)?;
        i += 1;
    }
    let total = if given { place(limit) } else { sum };
    let out = allocate(cx, lib.record, total)?;
    let whole = ViewBytes::of(cx, out)?;
    let (mut i, mut at) = usual_parts(cx, v, Some(whole))?;
    while (i as f64) < count(cx, lib, v)? {
        let part = item(cx, list, i)?;
        let len = methods::byte_length_of(cx, part)?;
        if given && at + len > total {
            // (node: a set of a subarray)
            let from = ViewBytes::of(cx, part)?;
            super::copy_span(cx, from, whole.part(at, total))?;
            at = total;
            break;
        }
        set_all(cx, lib, out, part, at)?;
        at += len;
        i += 1;
    }
    // The bytes behind the last one are 0, also in the pool.
    if at < total {
        let rest = whole.part(at, total);
        cx.fill_buffer_bytes(rest.buffer, rest.offset, rest.len, |bytes| bytes.fill(0))?;
    }
    Ok(out)
}
