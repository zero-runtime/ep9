//! `stream.compose` and `stream.duplexPair`: ports of Node.js v24.22.1 `lib/internal/streams/compose.js` and
//! `duplexpair.js` (MIT: `THIRD-PARTY-LICENSE`).
//!
//! ```text
//!  compose(a, b, c)     d = new Duplex     d._write ─► a.write   pipeline(a, b, c)   c 'data' ─► d.push ─► d._read: c.resume
//!  duplexPair()         a._write ─► b.push, and the callback of the write waits for b._read
//! ```
//!
//! ep9 has no web streams: a stage that is one (of a library) throws.

use ep9_vm::{Args, Cx, HostFn, HostTable, JsArray, JsFunction, JsObject, JsResult, Local};

use super::data::{
    StreamData, StreamItem, call_method, closure_state, invoke_key, invoke_name, new_abort_error,
    next_tick, opt_read_key, rest_to_array, set_slot, slot, stream_old_members, truthy_key,
    write_key,
};
use super::destroy::destroyer_steps;
use super::eos::eos_call;
use super::pipeline::pipeline_list;
use super::utils::{is_node_stream, is_readable_val, is_web_stream, is_writable_val};
use crate::node::errors::{self, Code, Text};

const FILE_PAIR: &str = "node:internal/streams/duplexpair";

// ---- compose ---------------------------------------------------------------------------------------------

/// The items of the state of a composed stream.
mod cs {
    pub(super) const DUPLEX: u64 = 1;
    pub(super) const HEAD: u64 = 2;
    pub(super) const TAIL: u64 = 3;
    pub(super) const ON_DRAIN: u64 = 4;
    pub(super) const ON_FINISH: u64 = 5;
    /// undefined, the callback of `_destroy`, or null after the end.
    pub(super) const ON_CLOSE: u64 = 6;
    /// It reads or writes.
    pub(super) const IS_ANY: u64 = 7;
    pub(super) const SLOTS: usize = 8;
}

stream_old_members! {
    pub(super) host_compose = compose_body;
    pub(super) host_duplex_pair = duplex_pair;
    pub(super) host_duplex_from = duplex_from;
}

fn compose_body<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let list = rest_to_array(cx, args.rest(0))?;
    compose(cx, d, list)
}

/// `Duplex.from(body)`.
fn duplex_from<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    super::duplexify::duplexify(cx, d, args.get(0), "body")
}

/// `compose(...streams)`.
pub(super) fn compose<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    given: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    let n = cx.array_length(given).unwrap_or(0);
    if n == 0 {
        return Err(errors::missing_args(cx, &["streams"]));
    }
    let list = cx.new_array();
    for i in 0..n {
        let mut stream = slot(cx, given, i);
        if n == 1 || (i == 0 || i == n - 1) && stream.is_callable() {
            stream = super::duplexify::duplexify(cx, d, stream, "body")?;
        }
        cx.create_data_property_index_or_throw(list, i, stream)?;
    }
    if n == 1 {
        return Ok(slot(cx, list, 0));
    }
    for i in 0..n {
        let stream = slot(cx, list, i);
        if is_web_stream(cx, d, stream)? {
            return Err(errors::throw_with(
                cx,
                Code::MethodNotImplemented,
                &["stream.compose() with a web stream"],
            ));
        }
        if !is_node_stream(cx, d, stream)? {
            continue;
        }
        let reads = is_readable_val(cx, d, stream)?;
        let why = if i < n - 1 && !cx.to_boolean(reads) {
            "must be readable"
        } else {
            let writes = is_writable_val(cx, d, stream)?;
            if i == 0 || cx.to_boolean(writes) {
                continue;
            }
            "must be writable"
        };
        let name = format!("streams[{i}]");
        let given = slot(cx, given, i);
        return Err(errors::invalid_arg_value(
            cx,
            &name.as_str().into(),
            given,
            &why.into(),
        ));
    }

    let none = Local::undefined();
    let mut items = [none; cs::SLOTS];
    let head = slot(cx, list, 0);
    for (at, v) in [
        (0, d.value()),
        (cs::HEAD, head),
        (cs::IS_ANY, Local::boolean(true)),
    ] {
        if let Some(item) = items.get_mut(at as usize) {
            *item = v;
        }
    }
    let s = cx.new_record(&items);
    let finished = closure(cx, s, on_finished, 1);
    let tail = pipeline_list(cx, d, list.into(), finished)?;
    set_slot(cx, s, cs::TAIL, tail)?;
    let writes = is_writable_val(cx, d, head)?;
    let writes = cx.to_boolean(writes);
    let reads = is_readable_val(cx, d, tail)?;
    let reads = cx.to_boolean(reads);

    let options = cx.new_object();
    for (name, stream) in [("writableObjectMode", head), ("readableObjectMode", tail)] {
        let item = match name {
            "writableObjectMode" => StreamItem::KeyWritableObjectMode,
            _ => StreamItem::KeyReadableObjectMode,
        };
        let mode = opt_read_key(cx, d, stream, item)?;
        let mode = Local::boolean(cx.to_boolean(mode));
        cx.create_data_property_or_throw(options, name, mode)?;
    }
    cx.create_data_property_or_throw(options, "writable", Local::boolean(writes))?;
    cx.create_data_property_or_throw(options, "readable", Local::boolean(reads))?;
    let class = d.item(cx, StreamItem::DuplexClass);
    let duplex: Local<'s> = cx.construct(class, &[options.into()], class)?.into();
    set_slot(cx, s, cs::DUPLEX, duplex)?;
    set_slot(cx, s, cs::IS_ANY, Local::boolean(reads || writes))?;

    if writes {
        let f = closure(cx, s, write, 3);
        write_key(cx, d, duplex, StreamItem::KeyUnderWrite, f)?;
        let f = closure(cx, s, finish, 1);
        write_key(cx, d, duplex, StreamItem::KeyUnderFinal, f)?;
        on(cx, d, head, StreamItem::KeyDrain, (s, on_drain, 0))?;
        let f = closure(cx, s, on_read_end, 0);
        eos_call(cx, d, tail, none, f, false)?;
    }
    if reads {
        let f = closure(cx, s, read, 0);
        write_key(cx, d, duplex, StreamItem::KeyUnderRead, f)?;
        on(cx, d, tail, StreamItem::KeyData, (s, on_data, 1))?;
        on(cx, d, tail, StreamItem::KeyEnd, (s, on_end, 0))?;
    }
    let f = closure(cx, s, destroy, 2);
    write_key(cx, d, duplex, StreamItem::KeyUnderDestroy, f)?;
    Ok(duplex)
}

/// A function with no name and the state `s`.
pub(super) fn closure<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsArray>,
    f: HostFn,
    length: u32,
) -> Local<'s> {
    cx.new_builtin_closure(f, "", length, s).into()
}

/// `stream.on(event, f)`.
pub(super) fn on<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    event: StreamItem,
    (s, f, length): (Local<'s, JsArray>, HostFn, u32),
) -> JsResult<()> {
    let f = closure(cx, s, f, length);
    let event = d.item(cx, event);
    invoke_key(cx, d, stream, StreamItem::KeyOn, "stream.on", &[event, f])?;
    Ok(())
}

/// Calls the callback at item `at`, and takes it away first. False: there is none.
pub(super) fn call_once<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsArray>,
    at: u64,
    args: &[Local<'s>],
) -> JsResult<bool> {
    let f = slot(cx, s, at);
    if !cx.to_boolean(f) {
        return Ok(false);
    }
    set_slot(cx, s, at, Local::null())?;
    call_method(cx, f, Local::undefined(), "cb", args)?;
    Ok(true)
}

/// Host functions whose data is a state: `fn name(cx, d, s, args) -> JsResult<()>`.
macro_rules! on_state {
    ($($name:ident = $steps:path;)*) => {$(
        fn $name<'s>(
            cx: &mut ep9_vm::Cx<'s>,
            _this: ep9_vm::Local<'s>,
            args: ep9_vm::Args<'s>,
            _nt: ep9_vm::Local<'s>,
        ) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
            if let Some((s, d)) = $crate::node::stream::data::closure_state(cx, &args)? {
                $steps(cx, d, s, args)?;
            }
            Ok(ep9_vm::Local::undefined())
        }
    )*};
}
pub(super) use on_state;

on_state! {
    on_finished = on_finished_steps;
    write = write_steps;
    finish = finish_steps;
    on_drain = on_drain_steps;
    on_read_end = on_read_end_steps;
    read = read_steps;
    on_data = on_data_steps;
    on_end = on_end_steps;
    destroy = destroy_steps;
}

/// The end of the pipeline.
fn on_finished_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let e = args.get(0);
    let f = slot(cx, s, cs::ON_CLOSE);
    set_slot(cx, s, cs::ON_CLOSE, Local::null())?;
    if cx.to_boolean(f) {
        cx.call(f, Local::undefined(), &[e])?;
        return Ok(());
    }
    let duplex = slot(cx, s, cs::DUPLEX);
    if cx.to_boolean(e) {
        invoke_key(cx, d, duplex, StreamItem::KeyDestroy, "d.destroy", &[e])?;
    } else if slot(cx, s, cs::IS_ANY).as_bool() != Some(true) {
        invoke_key(cx, d, duplex, StreamItem::KeyDestroy, "d.destroy", &[])?;
    }
    Ok(())
}

/// `d._write(chunk, encoding, callback)`.
fn write_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let (head, callback) = (slot(cx, s, cs::HEAD), args.get(2));
    let chunk = [args.get(0), args.get(1)];
    let more = invoke_key(cx, d, head, StreamItem::KeyWrite, "head.write", &chunk)?;
    if cx.to_boolean(more) {
        call_method(cx, callback, Local::undefined(), "callback", &[])?;
        return Ok(());
    }
    set_slot(cx, s, cs::ON_DRAIN, callback)
}

fn finish_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let head = slot(cx, s, cs::HEAD);
    invoke_key(cx, d, head, StreamItem::KeyEnd, "head.end", &[])?;
    set_slot(cx, s, cs::ON_FINISH, args.get(0))
}

fn on_drain_steps<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    s: Local<'s, JsArray>,
    _args: Args<'s>,
) -> JsResult<()> {
    call_once(cx, s, cs::ON_DRAIN, &[]).map(|_| ())
}

fn on_read_end_steps<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    s: Local<'s, JsArray>,
    _args: Args<'s>,
) -> JsResult<()> {
    call_once(cx, s, cs::ON_FINISH, &[]).map(|_| ())
}

fn read_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    _args: Args<'s>,
) -> JsResult<()> {
    let tail = slot(cx, s, cs::TAIL);
    invoke_key(cx, d, tail, StreamItem::KeyResume, "tail.resume", &[])?;
    Ok(())
}

fn on_data_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let (duplex, tail) = (slot(cx, s, cs::DUPLEX), slot(cx, s, cs::TAIL));
    let chunk = [args.get(0)];
    let more = invoke_key(cx, d, duplex, StreamItem::KeyPush, "d.push", &chunk)?;
    if !cx.to_boolean(more) {
        invoke_key(cx, d, tail, StreamItem::KeyPause, "tail.pause", &[])?;
    }
    Ok(())
}

fn on_end_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    _args: Args<'s>,
) -> JsResult<()> {
    let duplex = slot(cx, s, cs::DUPLEX);
    let null = [Local::null()];
    invoke_key(cx, d, duplex, StreamItem::KeyPush, "d.push", &null)?;
    Ok(())
}

/// `d._destroy(err, callback)`.
fn destroy_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let (mut e, callback) = (args.get(0), args.get(1));
    if !cx.to_boolean(e) && !slot(cx, s, cs::ON_CLOSE).is_null() {
        e = new_abort_error(cx, d, None)?;
    }
    set_slot(cx, s, cs::ON_DRAIN, Local::null())?;
    set_slot(cx, s, cs::ON_FINISH, Local::null())?;
    let tail = slot(cx, s, cs::TAIL);
    if is_node_stream(cx, d, tail)? {
        destroyer_steps(cx, d, tail, e)?;
    }
    if slot(cx, s, cs::ON_CLOSE).is_null() {
        call_method(cx, callback, Local::undefined(), "callback", &[e])?;
        return Ok(());
    }
    set_slot(cx, s, cs::ON_CLOSE, callback)
}

// ---- duplexPair ------------------------------------------------------------------------------------------

#[cold]
fn side_class(t: &mut HostTable) {
    t.file(FILE_PAIR);
    t.class("DuplexSide", 1, new_side);
    t.method("_read", 0, side_read);
    t.method("_write", 3, side_write);
    t.method("_final", 1, side_final);
    t.method("_destroy", 2, side_destroy);
}

/// `duplexPair(options)`.
fn duplex_pair<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let mut class = d.item(cx, StreamItem::DuplexSideClass);
    if class.is_undefined() {
        let parent: Option<Local<'s, JsFunction>> =
            d.item(cx, StreamItem::DuplexClass).as_function();
        let text = cx.new_string("Callback")?;
        let callback = cx.new_symbol(text)?;
        d.put(cx, StreamItem::DuplexSideCallback, callback.into())?;
        let other = cx.new_private_name("#otherSide");
        d.put(cx, StreamItem::DuplexSideOther, other.value())?;
        class = cx.new_host_class(side_class, d.value(), parent)?.into();
        d.put(cx, StreamItem::DuplexSideClass, class)?;
    }
    let a: Local<'s, JsObject> = cx.construct(class, &[args.get(0)], class)?;
    let b = cx.construct(class, &[args.get(0)], class)?;
    let name = d.key(cx, StreamItem::DuplexSideOther)?;
    cx.private_set(a, name, b);
    cx.private_set(b, name, a);
    Ok(cx.create_array_from_list(&[a.into(), b.into()])?.into())
}

fn new_side<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    if nt.is_undefined() {
        let text = "Class constructor DuplexSide cannot be invoked without 'new'";
        return Err(cx.throw_type_error(text));
    }
    let parent = d.item(cx, StreamItem::DuplexClass);
    let side: Local<'s> = cx.construct(parent, &[args.get(0)], nt)?.into();
    let other = d.key(cx, StreamItem::DuplexSideOther)?;
    cx.private_define(side, other, Local::null());
    write_key(cx, d, side, StreamItem::DuplexSideCallback, Local::null())?;
    Ok(side)
}

/// The other side of `this`.
fn other_of<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let name = d.key(cx, StreamItem::DuplexSideOther)?;
    match cx.private_get(this, name) {
        Some(other) => Ok(other),
        None => Err(cx.throw_type_error(
            "Cannot read private member #otherSide from an object whose class did not declare it",
        )),
    }
}

/// node's `assert` of its own state.
fn must<'s>(cx: &mut Cx<'s>, holds: bool) -> JsResult<()> {
    if holds {
        return Ok(());
    }
    let mut text = Text::new();
    text.push(
        "This is caused by either a bug in Node.js or incorrect usage of Node.js internals.\n",
    );
    text.push(
        "Please open an issue with this stack trace at https://github.com/nodejs/node/issues\n",
    );
    Err(errors::throw(cx, Code::InternalAssertion, text))
}

fn callback_of<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, side: Local<'s>) -> JsResult<Local<'s>> {
    super::data::read_key(cx, d, side, StreamItem::DuplexSideCallback)
}

fn side_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let callback = callback_of(cx, d, this)?;
    if cx.to_boolean(callback) {
        write_key(cx, d, this, StreamItem::DuplexSideCallback, Local::null())?;
        call_method(cx, callback, Local::undefined(), "callback", &[])?;
    }
    Ok(Local::undefined())
}

fn side_write<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (chunk, callback) = (args.get(0), args.get(2));
    let other = other_of(cx, d, this)?;
    must(cx, !other.is_null())?;
    let waits = callback_of(cx, d, other)?;
    must(cx, waits.is_null())?;
    let length = super::data::read_key(cx, d, chunk, StreamItem::KeyLength)?;
    if length.as_number() == Some(0.0) {
        next_tick(cx, d, callback, &[])?;
    } else {
        invoke_key(
            cx,
            d,
            other,
            StreamItem::KeyPush,
            "this.#otherSide.push",
            &[chunk],
        )?;
        write_key(cx, d, other, StreamItem::DuplexSideCallback, callback)?;
    }
    Ok(Local::undefined())
}

fn side_final<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let other = other_of(cx, d, this)?;
    let end = d.item(cx, StreamItem::KeyEnd);
    let on = [end, args.get(0)];
    invoke_key(cx, d, other, StreamItem::KeyOn, "this.#otherSide.on", &on)?;
    let null = [Local::null()];
    invoke_key(
        cx,
        d,
        other,
        StreamItem::KeyPush,
        "this.#otherSide.push",
        &null,
    )?;
    Ok(Local::undefined())
}

fn side_destroy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let (e, callback) = (args.get(0), args.get(1));
    let other = other_of(cx, d, this)?;
    if !other.is_null() && !truthy_key(cx, d, other, StreamItem::KeyDestroyed)? {
        let has_error = Local::boolean(cx.to_boolean(e));
        let s = cx.new_record(&[d.value(), other, has_error]);
        // (in a tick: the other side can be in the middle of a parser)
        let f = closure(cx, s, end_other, 0);
        next_tick(cx, d, f, &[])?;
    }
    call_method(cx, callback, Local::undefined(), "callback", &[e])?;
    Ok(Local::undefined())
}

fn end_other<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let other = slot(cx, s, 1);
    if truthy_key(cx, d, other, StreamItem::KeyDestroyed)? {
        return Ok(Local::undefined());
    }
    if slot(cx, s, 2).as_bool() == Some(true) {
        invoke_name(cx, other, "destroy", "otherSide.destroy", &[])?;
    } else {
        let null = [Local::null()];
        invoke_key(cx, d, other, StreamItem::KeyPush, "otherSide.push", &null)?;
    }
    Ok(Local::undefined())
}
