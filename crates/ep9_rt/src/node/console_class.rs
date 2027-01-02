//! The class `Console` and the members of the global `console` that only a program with an interest in the class reads: a
//! port of node's lib/internal/console/constructor.js (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  new Console({ stdout, stderr, .. })
//!     its own log, warn ..   the methods of the prototype, bound to it
//!     _stdout, _stderr       the streams; a method reads them at each call
//!     [kGroupIndentationString], _times, [counts], [kColorMode]   its state, as in node
//!  c.log(..) ─► the options of the stream ─► `format_with` ─► [`write`] ─► stream.write(text, handler)
//! ```
//!
//! The global `console` has no Console in it (`console.rs` writes to the files at once); it gets the members of an
//! instance by getters, and `console instanceof Console` holds.

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, JsString, Local, ObjectClass, PropAttrs,
    PropertyDescriptor, Rest, WellKnownSymbol,
};

use super::console::{self, FormatCache, STDERR, STDOUT};
use super::console_state::{self, time_text};
use super::crypto::calls::call_as;
use super::errors::{self, Code, validate};
use super::event_target::data::{Data, Item};
use super::event_target::js;
use super::inspect::{self, Options};
use super::util::colors::should_colorize;
use super::{diagnostics_channel, get, shared};

const FILE: &str = "node:internal/console/constructor";

/// The items of the record of the class.
#[derive(Clone, Copy)]
enum Co {
    K,
    /// The global `console`.
    Global,
    Class,
    // symbols
    IsConsole,
    Counts,
    ColorMode,
    Width,
    Indent,
    /// WeakMap: a Console ─► the Map of its `inspectOptions`.
    Options,
    Noop,
    /// What the program put at `_stdout` and `_stderr` of the global console.
    Stdout,
    Stderr,
    Len,
}

impl Item for Co {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

const SYMBOLS: [(Co, &str); 5] = [
    (Co::IsConsole, "kIsConsole"),
    (Co::Counts, "counts"),
    (Co::ColorMode, "kColorMode"),
    (Co::Width, "kGroupIndentWidth"),
    (Co::Indent, "kGroupIndentationString"),
];

/// node's `kMaxGroupIndentation`.
const MOST_INDENT: f64 = 1000.0;

/// A writable, configurable property that no listing shows.
const HIDDEN: PropAttrs = PropAttrs {
    writable: true,
    enumerable: false,
    configurable: true,
};

fn table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("Console", 1, new_console);
    for (name, f) in [
        ("log", log::<0> as ep9_vm::HostFn),
        ("info", log::<1>),
        ("debug", log::<2>),
        ("warn", log::<4>),
        ("error", log::<3>),
    ] {
        t.method(name, 0, f).attrs(PropAttrs::ALL);
    }
    t.method("dir", 2, dir).attrs(PropAttrs::ALL);
    t.method("time", 0, time).attrs(PropAttrs::ALL);
    t.method("timeEnd", 0, time_end).attrs(PropAttrs::ALL);
    t.method("timeLog", 0, time_log).attrs(PropAttrs::ALL);
    t.method("trace", 0, trace)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("assert", 1, assert).attrs(PropAttrs::ALL);
    t.method("clear", 0, clear).attrs(PropAttrs::ALL);
    t.method("count", 0, count).attrs(PropAttrs::ALL);
    t.method("countReset", 0, count_reset).attrs(PropAttrs::ALL);
    t.method("group", 0, group).attrs(PropAttrs::ALL);
    t.method("groupEnd", 0, group_end).attrs(PropAttrs::ALL);
    t.method("table", 2, table_method).attrs(PropAttrs::ALL);
    t.on_class();
    t.method(WellKnownSymbol::HAS_INSTANCE, 1, has_instance)
        .attrs(PropAttrs {
            writable: false,
            enumerable: false,
            configurable: false,
        });
}

/// `new Console(options)`, `new Console(stdout, stderr, ignoreErrors)`.
fn new_console<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        let class = args.callee();
        return Ok(cx.construct_args(class, args.rest(0), class)?.into());
    }
    let d = Data::of(cx, &args)?;
    let first = args.get(0);
    let one_stream = !cx.to_boolean(first) || js::get(cx, first, "write")?.is_callable();
    let mut ignore = Local::boolean(true);
    let mut color = Local::undefined();
    let (mut inspect_options, mut width) = (Local::undefined(), Local::undefined());
    let (stdout, mut stderr) = if one_stream {
        if !args.get(2).is_undefined() {
            ignore = args.get(2);
        }
        (first, args.get(1))
    } else {
        let stdout = js::get(cx, first, "stdout")?;
        let stderr = js::get(cx, first, "stderr")?;
        let given = js::get(cx, first, "ignoreErrors")?;
        if !given.is_undefined() {
            ignore = given;
        }
        color = js::get(cx, first, "colorMode")?;
        inspect_options = js::get(cx, first, "inspectOptions")?;
        width = js::get(cx, first, "groupIndentation")?;
        (stdout, stderr)
    };
    if stderr.is_undefined() {
        stderr = stdout;
    }
    for (stream, name) in [(stdout, "stdout"), (stderr, "stderr")] {
        if !cx.to_boolean(stream) || !js::get(cx, stream, "write")?.is_callable() {
            return Err(errors::throw_with(cx, Code::ConsoleWritableStream, &[name]));
        }
    }
    let given_mode = !color.is_undefined();
    if !given_mode {
        color = cx.key("auto").value();
    }
    let allowed = [
        cx.key("auto").value(),
        Local::boolean(true),
        Local::boolean(false),
    ];
    let allowed = cx.new_record(&allowed);
    validate::one_of(cx, color, "colorMode".into(), allowed)?;
    if !width.is_undefined() {
        validate::integer(cx, width, "groupIndentation".into(), (0.0, MOST_INDENT))?;
    }
    let nt_object = cx.to_object(nt)?;
    let proto = cx.get_prototype_from_constructor(nt_object, IntrinsicId::ObjectPrototype)?;
    let this = cx.new_object_with_proto(proto);
    if !inspect_options.is_undefined() {
        let map = options_map(cx, inspect_options, [stdout, stderr], given_mode)?;
        let all = d.object(cx, Co::Options)?;
        cx.collection_set(all, ObjectClass::WeakMap, this, map)?;
    }
    let class = d.object(cx, Co::Class)?;
    let proto = cx.get(class, "prototype")?;
    let keys = inspect::primordial(cx, "ObjectKeys")?;
    let keys = js::call(cx, keys, Local::undefined(), &[proto])?;
    let keys = cx.to_object(keys)?;
    let function = cx.intrinsic(IntrinsicId::FunctionPrototype);
    let bind = cx.get(function, "bind")?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let name = cx.get_index(keys, i)?;
        let key = cx.to_property_key(name)?;
        let f = js::get_key(cx, this.into(), key)?;
        let bound = js::call(cx, bind, f, &[Local::from(this)])?;
        cx.set(this, key, bound, true)?;
        let bound = cx.to_object(bound)?;
        let named = PropertyDescriptor {
            value: Some(name),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(bound, "name", named)?;
    }
    hide(cx, this, "_stdout", stdout)?;
    hide(cx, this, "_stderr", stderr)?;
    for (name, at) in [
        ("_stdoutErrorHandler", STDOUT),
        ("_stderrErrorHandler", STDERR),
    ] {
        let record = cx.new_record(&[this.into(), Local::int32(at), d.item(cx, Co::Noop)]);
        let f = cx.new_builtin_closure(write_error, "", 1, record);
        hide(cx, this, name, f)?;
    }
    let ignore = cx.to_boolean(ignore);
    hide(cx, this, "_ignoreErrors", Local::boolean(ignore))?;
    let (times, counts) = (new_map(cx), new_map(cx));
    hide(cx, this, "_times", times)?;
    let width = match width.is_undefined() {
        true => Local::int32(2),
        false => width,
    };
    let empty = cx.new_string("")?;
    for (at, v) in [
        (Co::Counts, Local::from(counts)),
        (Co::ColorMode, color),
        (Co::IsConsole, Local::boolean(true)),
        (Co::Width, width),
        (Co::Indent, empty.into()),
    ] {
        let key = d.key(cx, at)?;
        cx.define_property_or_throw(this, key, PropertyDescriptor::data(v, true, false, true))?;
    }
    let tag = cx.well_known_symbol(WellKnownSymbol::TO_STRING_TAG);
    let name = cx.new_string("console")?;
    let name = PropertyDescriptor::data(name.into(), false, false, true);
    cx.define_property_or_throw(this, tag, name)?;
    Ok(this.into())
}

fn hide<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    name: &str,
    v: impl Into<Local<'s>>,
) -> JsResult<()> {
    let d = PropertyDescriptor::data(
        v.into(),
        HIDDEN.writable,
        HIDDEN.enumerable,
        HIDDEN.configurable,
    );
    cx.define_property_or_throw(o, name, d)
}

fn new_map<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(IntrinsicId::MapPrototype);
    cx.new_collection(proto, ObjectClass::Map)
}

/// The Map of `inspectOptions`: the one of the program, or one with the same options for both streams.
fn options_map<'s>(
    cx: &mut Cx<'s>,
    given: Local<'s>,
    streams: [Local<'s>; 2],
    has_mode: bool,
) -> JsResult<Local<'s, JsObject>> {
    validate::object(cx, given, "options.inspectOptions".into(), 0)?;
    let o = cx.to_object(given)?;
    let map = match cx.object_class(o) {
        Some(ObjectClass::Map) => o,
        _ => {
            let map = new_map(cx);
            for stream in streams {
                cx.collection_set(map, ObjectClass::Map, stream, given)?;
            }
            map
        }
    };
    let mut cur = cx.collection_cursor(map, ObjectClass::Map)?;
    while let Some((_, v)) = cx.collection_next(&mut cur) {
        if !js::get(cx, v, "colors")?.is_undefined() && has_mode {
            let names = ["options.inspectOptions.color", "colorMode"];
            return Err(errors::throw_with(cx, Code::IncompatibleOptionPair, &names));
        }
    }
    Ok(map)
}

/// `createWriteErrorHandler`: an error of a write that no listener takes is dropped.
fn write_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(record) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let [this, fd, noop] =
        [0, 1, 2].map(|i| cx.dense_element(record, i).unwrap_or(Local::undefined()));
    let stream = stream_of(cx, this, fd.as_int32().unwrap_or(STDOUT))?;
    if args.get(0).is_null() {
        return Ok(Local::undefined());
    }
    let state = js::get(cx, stream, "_writableState")?;
    let emitted = js::get(cx, state, "errorEmitted")?;
    if !cx.to_boolean(emitted) {
        quiet(cx, stream, noop)?;
    }
    Ok(Local::undefined())
}

/// `stream.once('error', noop)` if nobody listens for the error.
fn quiet<'s>(cx: &mut Cx<'s>, stream: Local<'s>, noop: Local<'s>) -> JsResult<()> {
    let error = cx.key("error").value();
    let f = js::get(cx, stream, "listenerCount")?;
    let n = js::call(cx, f, stream, &[error])?;
    if n.as_number() == Some(0.0) {
        let f = js::get(cx, stream, "once")?;
        js::call(cx, f, stream, &[error, noop])?;
    }
    Ok(())
}

fn nothing<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

fn has_instance<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Co::IsConsole)?;
    js::get_key(cx, args.get(0), key)
}

// ---- what the methods share ------------------------------------------------------------------------------

fn stream_of<'s>(cx: &mut Cx<'s>, this: Local<'s>, fd: i32) -> JsResult<Local<'s>> {
    js::get(cx, this, if fd == STDOUT { "_stdout" } else { "_stderr" })
}

/// `kGetInspectOptions`.
fn options<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    fd: i32,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let stream = stream_of(cx, this, fd)?;
    let key = d.key(cx, Co::ColorMode)?;
    let mut color = js::get_key(cx, this, key)?;
    if color.is_string() {
        let k = d.object(cx, Co::K)?;
        let process = get(cx, k, "node:process")?;
        color = Local::boolean(should_colorize(cx, process, stream)?);
    }
    let all = d.object(cx, Co::Options)?;
    if let Some(map) = cx.collection_get(all, ObjectClass::WeakMap, this)?
        && let Some(map) = map.as_object()
        && let Some(options) = cx.collection_get(map, ObjectClass::Map, stream)?
        && let Some(options) = options.as_object()
    {
        if cx.get(options, "colors")?.is_undefined() {
            cx.set(options, "colors", color, true)?;
        }
        return Ok(Some(options));
    }
    if !cx.to_boolean(color) {
        return Ok(None);
    }
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "colors", Local::boolean(true))?;
    Ok(Some(o))
}

/// `kFormatForStdout` and `kFormatForStderr`: the text of the arguments from `from` on.
fn format<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    fd: i32,
    (args, from): (&Args<'s>, usize),
) -> JsResult<Local<'s, JsString>> {
    if args.len() == from + 1
        && let Some(s) = args.get(from).as_string()
    {
        return Ok(s);
    }
    let options = options(cx, d, this, fd)?;
    console::format_with_js(cx, options, args, from, FormatCache::none())
}

/// `kWriteToConsole`.
fn write<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    fd: i32,
    text: Local<'s, JsString>,
) -> JsResult<()> {
    let ignore = js::get(cx, this, "_ignoreErrors")?;
    let key = d.key(cx, Co::Indent)?;
    let indent = js::get_key(cx, this, key)?;
    let stream = stream_of(cx, this, fd)?;
    let handler = match fd {
        STDOUT => "_stdoutErrorHandler",
        _ => "_stderrErrorHandler",
    };
    let handler = js::get(cx, this, handler)?;
    let mut line = text;
    if let Some(indent) = indent.as_string()
        && cx.string_len(indent) != 0
    {
        let spaces = cx.to_rust_string(indent)?;
        let text = cx.to_rust_string(text)?;
        let text = text.replace('\n', &format!("\n{spaces}"));
        line = cx.new_string(&format!("{spaces}{text}"))?;
    }
    let end = cx.new_string("\n")?;
    let line = cx.concat_all(&[line, end])?;
    let write = |cx: &mut Cx<'s>, args: &[Local<'s>]| {
        let f = js::get(cx, stream, "write")?;
        js::call(cx, f, stream, args)
    };
    if ignore.as_bool() == Some(false) {
        write(cx, &[line.into()])?;
        return Ok(());
    }
    let noop = d.item(cx, Co::Noop);
    let ended = quiet(cx, stream, noop).and_then(|()| write(cx, &[line.into(), handler]));
    let thrown = match ended {
        Ok(_) => None,
        Err(t) => {
            let e = cx.catch_exception(t)?;
            is_stack_overflow(cx, e)?.then_some(e)
        }
    };
    let f = js::get(cx, stream, "removeListener")?;
    let error = cx.key("error").value();
    call_as(cx, f, stream, "stream.removeListener", &[error, noop])?;
    match thrown {
        Some(e) => Err(cx.throw(e)),
        None => Ok(()),
    }
}

/// node's `isStackOverflowError`.
fn is_stack_overflow<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<bool> {
    if !e.is_object() || !cx.is_error(e) {
        return Ok(false);
    }
    let message = js::get(cx, e, "message")?;
    Ok(message.is_string() && cx.to_rust_string(message)? == "Maximum call stack size exceeded")
}

/// `this[name](...first, ...rest)`.
fn forward<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    name: &str,
    first: &[Local<'s>],
    rest: Rest<'s>,
) -> JsResult<()> {
    let f = js::get(cx, this, name)?;
    let mut all = cx.args_builder();
    for v in first {
        all.push(cx, *v)?;
    }
    for v in rest.iter() {
        all.push(cx, v)?;
    }
    cx.call_built(f, this, all)?;
    Ok(())
}

/// `this.log(text)`.
fn log_text<'s>(cx: &mut Cx<'s>, this: Local<'s>, text: &str) -> JsResult<()> {
    let text = cx.new_string(text)?;
    let f = js::get(cx, this, "log")?;
    js::call(cx, f, this, &[text.into()])?;
    Ok(())
}

// ---- the methods --------------------------------------------------------------------------------------------

/// `log`, `info`, `debug`, `error` and `warn`: `AT` is the place in `console::CHANNELS`.
fn log<'s, const AT: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if diagnostics_channel::any(&*shared(cx)?)
        && let Some(name) = console::CHANNELS.get(AT)
    {
        diagnostics_channel::tell(cx, name, |cx| {
            let list = cx.new_array();
            for (i, v) in (0..).zip(args.rest(0).iter()) {
                cx.create_data_property_index_or_throw(list, i, v)?;
            }
            Ok(list.into())
        })?;
    }
    let fd = if AT < 3 { STDOUT } else { STDERR };
    let text = format(cx, d, this, fd, (&args, 0))?;
    write(cx, d, this, fd, text)?;
    Ok(Local::undefined())
}

fn dir<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let all = cx.new_object();
    cx.create_data_property_or_throw(all, "customInspect", Local::boolean(false))?;
    if let Some(o) = options(cx, d, this, STDOUT)? {
        inspect::copy_data_properties(cx, all, o)?;
    }
    if !args.get(1).is_undefined_or_null() {
        let given = cx.to_object(args.get(1))?;
        inspect::copy_data_properties(cx, all, given)?;
    }
    let o = Options::from_call(cx, 2, all.into(), Local::undefined(), Local::undefined())?;
    let text = inspect::inspect_with_js(cx, args.get(0), &o)?;
    write(cx, d, this, STDOUT, text)?;
    Ok(Local::undefined())
}

/// The label of `time` and `count`: `default`, or the string of the argument.
fn label<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsString>> {
    match args.get(0).is_undefined() {
        true => cx.new_string("default"),
        false => cx.to_string(args.get(0)),
    }
}

/// The Map `_times` of a Console.
fn times<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let times = js::get(cx, this, "_times")?;
    cx.to_object(times)
}

fn now(cx: &mut Cx<'_>) -> JsResult<f64> {
    Ok(shared(cx)?.proc.start.elapsed().as_secs_f64() * 1000.0)
}

fn time<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let label = label(cx, &args)?;
    let times = times(cx, this)?;
    if cx.collection_has(times, ObjectClass::Map, label)? {
        let label = cx.to_rust_string(label)?;
        let text = format!("Label '{label}' already exists for console.time()");
        console_state::warn(cx, &text)?;
        return Ok(Local::undefined());
    }
    let now = Local::number(now(cx)?);
    cx.collection_set(times, ObjectClass::Map, label, now)?;
    Ok(Local::undefined())
}

/// The time of a label as a text; a warning if the label is not known.
fn elapsed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    label: Local<'s, JsString>,
    method: &str,
) -> JsResult<Option<String>> {
    let times = times(cx, this)?;
    let start = cx.collection_get(times, ObjectClass::Map, label)?;
    match start.and_then(|s| s.as_number()) {
        Some(start) => Ok(Some(time_text(now(cx)? - start))),
        None => {
            let label = cx.to_rust_string(label)?;
            let text = format!("No such label '{label}' for console.{method}()");
            console_state::warn(cx, &text)?;
            Ok(None)
        }
    }
}

fn time_end<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let label = label(cx, &args)?;
    if let Some(time) = elapsed(cx, this, label, "timeEnd")? {
        let form = cx.new_string("%s: %s")?;
        let time = cx.new_string(&time)?;
        let f = js::get(cx, this, "log")?;
        js::call(cx, f, this, &[form.into(), label.into(), time.into()])?;
        let times = times(cx, this)?;
        cx.collection_delete(times, ObjectClass::Map, label)?;
    }
    Ok(Local::undefined())
}

fn time_log<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let label = label(cx, &args)?;
    if let Some(time) = elapsed(cx, this, label, "timeLog")? {
        let form = cx.new_string("%s: %s")?;
        let time = cx.new_string(&time)?;
        let first = [form.into(), label.into(), time.into()];
        forward(cx, this, "log", &first, args.rest(1))?;
    }
    Ok(Local::undefined())
}

fn trace<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, nt)?;
    let d = Data::of(cx, &args)?;
    let message = format(cx, d, this, STDERR, (&args, 0))?;
    let e = cx.new_object();
    let name = cx.new_string("Trace")?;
    cx.create_data_property_or_throw(e, "name", name)?;
    cx.create_data_property_or_throw(e, "message", message)?;
    cx.capture_stack_trace(e, args.callee().into())?;
    let stack = cx.get(e, "stack")?;
    let f = js::get(cx, this, "error")?;
    js::call(cx, f, this, &[stack])?;
    Ok(js::made(this, nt, Local::undefined()))
}

fn assert<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.to_boolean(args.get(0)) {
        return Ok(Local::undefined());
    }
    let (text, rest) = match args.get(1).as_string() {
        Some(s) => {
            let head = cx.new_string("Assertion failed: ")?;
            (cx.concat_all(&[head, s])?, args.rest(2))
        }
        None => (cx.new_string("Assertion failed")?, args.rest(1)),
    };
    forward(cx, this, "warn", &[text.into()], rest)?;
    Ok(Local::undefined())
}

fn clear<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let stream = js::get(cx, this, "_stdout")?;
    let tty = js::get(cx, stream, "isTTY")?;
    if !cx.to_boolean(tty) {
        return Ok(Local::undefined());
    }
    let k = d.object(cx, Co::K)?;
    let process = get(cx, k, "node:process")?;
    let env = js::get(cx, process, "env")?;
    let term = js::get(cx, env, "TERM")?;
    if term.is_string() && cx.to_rust_string(term)? == "dumb" {
        return Ok(Local::undefined());
    }
    // `cursorTo(stream, 0, 0)`, `clearScreenDown(stream)`
    for text in ["\x1b[1;1H", "\x1b[0J"] {
        let text = cx.new_string(text)?;
        let f = js::get(cx, stream, "write")?;
        js::call(cx, f, stream, &[text.into()])?;
    }
    Ok(Local::undefined())
}

fn counts<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let key = d.key(cx, Co::Counts)?;
    let counts = js::get_key(cx, this, key)?;
    cx.to_object(counts)
}

fn count<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let label = label(cx, &args)?;
    let counts = counts(cx, d, this)?;
    let old = cx.collection_get(counts, ObjectClass::Map, label)?;
    let n = old.and_then(|n| n.as_number()).unwrap_or(0.0) + 1.0;
    cx.collection_set(counts, ObjectClass::Map, label, Local::number(n))?;
    let label = cx.to_rust_string(label)?;
    log_text(cx, this, &format!("{label}: {n}"))?;
    Ok(Local::undefined())
}

fn count_reset<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let label = label(cx, &args)?;
    let counts = counts(cx, d, this)?;
    if !cx.collection_has(counts, ObjectClass::Map, label)? {
        let label = cx.to_rust_string(label)?;
        console_state::warn(cx, &format!("Count for '{label}' does not exist"))?;
        return Ok(Local::undefined());
    }
    cx.collection_delete(counts, ObjectClass::Map, label)?;
    Ok(Local::undefined())
}

/// The spaces of one group, and those of now.
fn indent<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<(usize, usize)> {
    let (width, now) = (d.key(cx, Co::Width)?, d.key(cx, Co::Indent)?);
    let width = js::get_key(cx, this, width)?;
    let width = width.as_number().unwrap_or(0.0) as usize;
    let now = match js::get_key(cx, this, now)?.as_string() {
        Some(s) => cx.string_len(s),
        None => 0,
    };
    Ok((width, now))
}

fn set_indent<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>, n: usize) -> JsResult<()> {
    let key = d.key(cx, Co::Indent)?;
    let text = cx.new_string(&" ".repeat(n))?;
    let this = cx.to_object(this)?;
    cx.set(this, key, text, true)?;
    Ok(())
}

fn group<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if !args.is_empty() {
        forward(cx, this, "log", &[], args.rest(0))?;
    }
    let (width, now) = indent(cx, d, this)?;
    set_indent(cx, d, this, now + width)?;
    Ok(Local::undefined())
}

fn group_end<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (width, now) = indent(cx, d, this)?;
    set_indent(cx, d, this, now.saturating_sub(width))?;
    Ok(Local::undefined())
}

fn table_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (data, properties) = (args.get(0), args.get(1));
    if !properties.is_undefined() {
        validate::array(cx, properties, "properties".into())?;
    }
    let Some(o) = data.as_object().filter(|_| !data.is_callable()) else {
        let f = js::get(cx, this, "log")?;
        js::call(cx, f, this, &[data])?;
        return Ok(Local::undefined());
    };
    let options = options(cx, d, this, STDOUT)?;
    let text = console_state::table_text(cx, o, properties, options)?;
    log_text(cx, this, &text)?;
    Ok(Local::undefined())
}

// ---- the global console --------------------------------------------------------------------------------------

/// The members of the global `console` behind its methods. All but the first are as no listing shows them.
fn global_table(t: &mut HostTable) {
    t.file("node:internal/console/global");
    t.accessor("Console", get_class, set_class).enumerable();
    for name in ["profile", "profileEnd", "timeStamp"] {
        t.method(name, 0, nothing).attrs(PropAttrs::ALL);
    }
    t.method("context", 1, context).attrs(PropAttrs::ALL);
    t.method("createTask", 0, create_task).attrs(PropAttrs::ALL);
    t.accessor("_stdout", stream::<true>, set_stream::<true>);
    t.accessor("_stderr", stream::<false>, set_stream::<false>);
    t.getter("_times", get_times);
}

/// Puts them on the global `console`.
pub(super) fn add<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    console: Local<'s, JsObject>,
) -> JsResult<()> {
    let d = Data::make::<{ Co::Len as usize }>(cx);
    d.put(cx, Co::K, k)?;
    d.put(cx, Co::Global, console)?;
    cx.define_host_members(console, global_table, d.value())?;
    hide(cx, console, "_ignoreErrors", Local::boolean(true))
}

/// The class, made at the first use.
fn class_of<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(class) = d.item(cx, Co::Class).as_object() {
        return Ok(class);
    }
    for (at, name) in SYMBOLS {
        let name = cx.new_string(name)?;
        let symbol = cx.new_symbol(name)?;
        d.put(cx, at, symbol)?;
    }
    let proto = cx.intrinsic(IntrinsicId::WeakMapPrototype);
    let all = cx.new_collection(proto, ObjectClass::WeakMap);
    d.put(cx, Co::Options, all)?;
    let noop = cx.new_builtin_closure(nothing, "noop", 0, Local::undefined());
    d.put(cx, Co::Noop, noop)?;
    let class = cx.new_host_class(table, d.value(), None)?;
    let proto = js::get(cx, class, "prototype")?;
    let proto = cx.to_object(proto)?;
    for (name, of) in [("dirxml", "log"), ("groupCollapsed", "group")] {
        let f = cx.get(proto, of)?;
        cx.create_data_property_or_throw(proto, name, f)?;
    }
    d.put(cx, Co::Class, class)?;
    let (global, key) = (d.object(cx, Co::Global)?, d.key(cx, Co::IsConsole)?);
    let yes = PropertyDescriptor::data(Local::boolean(true), true, false, true);
    cx.define_property_or_throw(global, key, yes)?;
    Ok(class.into())
}

/// `console.Console` as a plain property from now on.
fn settle<'s>(cx: &mut Cx<'s>, d: Data<'s>, v: Local<'s>) -> JsResult<()> {
    let global = d.object(cx, Co::Global)?;
    cx.define_property_or_throw(
        global,
        "Console",
        PropertyDescriptor::data(v, true, true, true),
    )
}

fn get_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let class = class_of(cx, d)?;
    settle(cx, d, class.into())?;
    Ok(class.into())
}

fn set_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    settle(cx, d, args.get(0))?;
    Ok(Local::undefined())
}

fn stream<'s, const OUT: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let k = d.object(cx, Co::K)?;
    let process = get(cx, k, "node:process")?;
    js::get(cx, process, if OUT { "stdout" } else { "stderr" })
}

/// `console._stdout = stream`: the global console writes to it from now on.
fn set_stream<'s, const OUT: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (name, fd) = if OUT {
        ("_stdout", STDOUT)
    } else {
        ("_stderr", STDERR)
    };
    let global = d.object(cx, Co::Global)?;
    hide(cx, global, name, args.get(0))?;
    d.put(cx, if OUT { Co::Stdout } else { Co::Stderr }, args.get(0))?;
    let rt = shared(cx)?;
    if rt.console.data.get().is_none() {
        let data = cx.new_global(d.value());
        rt.console.data.set(Some(data));
    }
    rt.console.own.set(rt.console.own.get() | fd as u8);
    Ok(Local::undefined())
}

/// Writes `text` to the stream that the program put at `console._stdout` or `_stderr`. False: it put none there.
pub(super) fn write_own<'s>(
    cx: &mut Cx<'s>,
    rt: &crate::state::Shared,
    fd: i32,
    text: &str,
) -> JsResult<bool> {
    let data = rt.console.data.get();
    if rt.console.own.get() & fd as u8 == 0 {
        return Ok(false);
    }
    let Some(data) = data.and_then(|d| cx.global_value(d)) else {
        return Ok(false);
    };
    let Some(d) = Data::from(data) else {
        return Ok(false);
    };
    let stream = d.item(cx, if fd == STDOUT { Co::Stdout } else { Co::Stderr });
    let text = cx.new_string(text)?;
    let f = js::get(cx, stream, "write")?;
    js::call(cx, f, stream, &[text.into()])?;
    Ok(true)
}

/// `console._times`: a Map of the timers that run now (the global console keeps them in Rust).
fn get_times<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let map = new_map(cx);
    for (label, start) in rt.console.timers(rt.proc.start) {
        let label = cx.new_string(&label)?;
        cx.collection_set(map, ObjectClass::Map, label, Local::number(start))?;
    }
    Ok(map.into())
}

/// `console.context(name)`: a console of its own on the two streams of the program.
fn context<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let class = class_of(cx, d)?;
    let k = d.object(cx, Co::K)?;
    let process = get(cx, k, "node:process")?;
    Ok(js::construct(cx, class.into(), &[process])?.into())
}

/// `console.createTask(name)`: V8's object with `run(f)`. No debugger joins the two stacks here.
fn create_task<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let empty = match args.get(0).as_string() {
        Some(s) => cx.string_len(s) == 0,
        None => true,
    };
    if empty {
        let text = "First argument must be a non-empty string.";
        return Err(cx.throw_error(ep9_vm::ErrorKind::Error, text));
    }
    let task = cx.new_object();
    let run = cx.new_builtin_closure(run_task, "run", 0, Local::undefined());
    cx.create_data_property_or_throw(task, "run", run)?;
    Ok(task.into())
}

fn run_task<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !args.get(0).is_callable() {
        let text = "First argument must be a function.";
        return Err(cx.throw_error(ep9_vm::ErrorKind::Error, text));
    }
    js::call(cx, args.get(0), Local::undefined(), &[])
}
