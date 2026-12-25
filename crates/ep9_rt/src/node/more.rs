//! `node:querystring`, `node:timers/promises`, `node:stream/promises` and the older half of
//! `node:url` (`parse`, `resolve`, `format`, `Url`): ports of node's files (MIT). The vite plugins
//! of Rolldown and the compiler of Vue load them.
//!
//! ```text
//!  node:querystring      ─► lib/querystring.js ─► K.mods["ep9:querystring"] = { exports, encodeStr,
//!                           hexTable }; lib/url_legacy.js reads it at its first call that needs it
//!  timers.promises       ─► an object with 4 accessors; the first read or write of one of them, or a
//!                           load of node:timers/promises ─► lib/timers_promises.js, 4 data properties
//!  node:url              ─► web/url.rs, with the older functions of this file: host functions; the
//!                           first call of one ─► lib/url_legacy.js, then each calls its JS function
//!  node:stream/promises, stream.pipeline(), Readable.from()
//!                        ─► lib/stream.js calls n.more(s) once ─► lib/stream_more.js
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, IntrinsicId, JsObject, JsResult, Local, PropertyDescriptor, Throw};

use super::{abort, event_target, get, host_load, k_of, object_of, run_lib, string_arg};
use crate::keep;

/// The `K.mods` key of the record of `lib/querystring.js`. Not a module id.
pub(super) const QUERYSTRING: &str = "ep9:querystring";

/// Makes the record of `lib/querystring.js`.
pub(super) fn make_querystring<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 2] = [
        ("errors", 0, event_target::host_errors),
        ("load", 1, host_load),
    ];
    let n = object_of(cx, &table, k.into())?;
    let f = run_lib(cx, "node:querystring", include_str!("lib/querystring.js"))?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// The exports of `node:querystring`.
pub(super) fn querystring<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let record = get(cx, k, QUERYSTRING)?;
    cx.get_v(record, "exports")
}

// ---- node:timers/promises ------------------------------------------------------------------------

/// The `K.mods` key of the record of [`PROMISES`]. Not a module id.
pub(super) const TIMERS_PROMISES: &str = "ep9:timers/promises";

/// The places of the record, which is the data of the accessors: `K`, the object `timers.promises`,
/// and the exports of `lib/timers_promises.js` (undefined until [`settle_promises`]).
const KEEP: u64 = 0;
const OBJECT: u64 = 1;
const MADE: u64 = 2;

/// The exports of `node:timers/promises`: the name, and an accessor pair that stands for it until the
/// first read or write of one of them. (`import "node:timers"` reads `timers.promises`, and few
/// programs use it.)
const PROMISES: [(&str, HostFn, HostFn); 4] = [
    ("setTimeout", promises_get::<0>, promises_set::<0>),
    ("setImmediate", promises_get::<1>, promises_set::<1>),
    ("setInterval", promises_get::<2>, promises_set::<2>),
    ("scheduler", promises_get::<3>, promises_set::<3>),
];

/// Makes the record: the object has the 4 accessors.
pub(super) fn make_promises<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let object = cx.new_object();
    let record = cx.new_record(&[k.into(), object.into(), Local::undefined()]);
    for (name, get, set) in PROMISES {
        let get = cx.new_builtin_closure(get, "get", 0, record);
        let set = cx.new_builtin_closure(set, "set", 1, record);
        cx.define_property_or_throw(
            object,
            name,
            PropertyDescriptor {
                value: None,
                get: Some(get.into()),
                set: Some(set.into()),
                writable: None,
                enumerable: Some(true),
                configurable: Some(true),
            },
        )?;
    }
    Ok(record.into())
}

/// The object of the record `record` (a program can write `K.mods`: a wrong record is a TypeError).
fn promises_object<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(r) = record.as_object()
        && let Some(o) = cx.get_index(r, OBJECT)?.as_object()
    {
        return Ok(o);
    }
    Err(broken(cx))
}

/// Runs `lib/timers_promises.js`, once, and makes each accessor of the object that is still there a data
/// property, as in node. Gives the exports of the file.
fn settle_promises<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let object = promises_object(cx, record)?;
    let Some(record) = record.as_object() else {
        return Err(broken(cx));
    };
    if let Some(made) = cx.get_index(record, MADE)?.as_object() {
        return Ok(made);
    }
    let Some(k) = cx.get_index(record, KEEP)?.as_object() else {
        return Err(broken(cx));
    };
    let table: [(&str, u32, HostFn); 3] = [
        ("errors", 0, event_target::host_errors),
        ("eventTarget", 0, event_target::host_event_target),
        ("unref", 1, abort::host_unref),
    ];
    let n = object_of(cx, &table, k.into())?;
    // New functions: a program can have written the ones of node:timers.
    let data = keep::timers(cx, k)?;
    let timers = object_of(cx, &crate::globals::TIMERS, data)?;
    cx.create_data_property_or_throw(n, "timers", timers)?;
    // (a program can have written the global `Promise`)
    let promise = cx.intrinsic(IntrinsicId::Promise);
    cx.create_data_property_or_throw(n, "Promise", promise)?;
    let f = run_lib(
        cx,
        "node:timers/promises",
        include_str!("lib/timers_promises.js"),
    )?;
    let Some(made) = cx.call(f, Local::undefined(), &[n.into()])?.as_object() else {
        return Err(broken(cx));
    };
    cx.set_index(record, MADE, made, true)?;
    for (name, _, _) in PROMISES {
        let v = cx.get(made, name)?;
        if is_ours(cx, object, name, record)? {
            // (no change if a program made the object frozen: the accessor gives the value)
            cx.define_own_property(object, name, PropertyDescriptor::data(v, true, true, true))?;
        }
    }
    Ok(made)
}

/// Whether the property `name` is still the accessor that [`make_promises`] made: a program can have
/// defined one of its own.
fn is_ours<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    name: &str,
    record: Local<'s, JsObject>,
) -> JsResult<bool> {
    let getter = cx.get_own_property(o, name)?.and_then(|d| d.get);
    Ok(getter.is_some_and(|f| cx.closure_data(f).is_same_bits(&record)))
}

fn is_accessor<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, name: &str) -> JsResult<bool> {
    Ok(cx
        .get_own_property(o, name)?
        .is_some_and(|d| d.is_accessor()))
}

/// The getter of the export `I` of [`PROMISES`].
fn promises_get<'s, const I: usize>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let made = settle_promises(cx, record)?;
    match PROMISES.get(I) {
        Some((name, _, _)) => cx.get(made, *name),
        None => Ok(Local::undefined()),
    }
}

/// The setter of the export `I`: the write of a program, on the data property.
fn promises_set<'s, const I: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    settle_promises(cx, record)?;
    let object = promises_object(cx, record)?;
    if let Some((name, _, _)) = PROMISES.get(I)
        && let Some(o) = this.as_object()
        && !is_accessor(cx, object, name)?
    {
        cx.set(o, *name, args.get(0), false)?;
    }
    Ok(Local::undefined())
}

/// The getter of `timers.promises`: the object, still with its accessors.
pub(super) fn timers_get_promises<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let record = get(cx, k, TIMERS_PROMISES)?;
    Ok(promises_object(cx, record)?.into())
}

/// The exports of `node:timers/promises`: the same object, with its data properties.
pub(super) fn timers_promises<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let record = get(cx, k, TIMERS_PROMISES)?;
    settle_promises(cx, record)?;
    Ok(promises_object(cx, record)?.into())
}

/// The error of a record that a program changed.
fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: a record of the keep table is broken")
}

// ---- node:stream/promises ------------------------------------------------------------------------

/// The exports of `node:stream/promises`: `stream.promises`.
pub(super) fn stream_promises<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let stream = get(cx, k, "node:stream")?;
    cx.get_v(stream, "promises")
}

/// `n.more(s)` of `lib/stream.js`: the record of `lib/stream_more.js`, made with the parts `s` of
/// that file.
pub(super) fn host_stream_more<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let table: [(&str, u32, HostFn); 2] = [
        ("errors", 0, event_target::host_errors),
        ("load", 1, host_load),
    ];
    let n = object_of(cx, &table, k.into())?;
    let f = run_lib(
        cx,
        "node:internal/streams/pipeline",
        include_str!("lib/stream_more.js"),
    )?;
    cx.call(f, Local::undefined(), &[n.into(), args.get(0)])
}

// ---- node:url ------------------------------------------------------------------------------------

/// The places of the record that is the data of `Url` and of the functions of [`OLDER`]: `K`, the
/// record of `web/lib/url.js`, the class `Url`, then `Url` of `lib/url_legacy.js` (it writes the
/// fields) and the functions of that file in the order of [`OLDER`], undefined until it opens.
const URL_RECORD: usize = 1;
const URL_CLASS: usize = 2;
const URL_FIELDS: usize = 3;
const URL_FIRST: usize = 4;

/// The older functions, by their names in `lib/url_legacy.js` and in node, with node's `length`: the
/// first [`URL_METHODS`] are the methods of `Url`, the others exports. The first call of one of them
/// opens the file: most programs import `node:url` for `fileURLToPath`.
const OLDER: [(&str, u32, HostFn); 10] = [
    ("parse", 3, older::<0>),
    ("format", 0, older::<1>),
    ("resolve", 1, older::<2>),
    ("resolveObject", 1, older::<3>),
    ("parseHost", 0, older::<4>),
    ("urlParse", 3, older::<5>),
    ("urlResolve", 2, older::<6>),
    ("urlResolveObject", 2, older::<7>),
    ("urlFormat", 2, older::<8>),
    ("fileURLToPathBuffer", 1, older::<9>),
];
const URL_METHODS: usize = 5;

/// The keys of `node:url` that [`older_url`] gives, in its order: the class, then the exports of
/// [`OLDER`].
const OLDER_KEYS: [&str; 6] = [
    "Url",
    "parse",
    "resolve",
    "resolveObject",
    "format",
    "fileURLToPathBuffer",
];

/// The older half of `node:url`: each key with its value. `record` is the one of `web/lib/url.js`.
pub(crate) fn older_url<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    record: Local<'s, JsObject>,
) -> JsResult<[(&'static str, Local<'s>); 6]> {
    let mut items = [Local::undefined(); URL_FIRST + OLDER.len()];
    let [keep, web, ..] = &mut items;
    (*keep, *web) = (k.into(), record.into());
    let data = cx.new_record(&items);
    let proto = cx.new_object();
    let class = cx.new_builtin_constructor(url_class, "Url", 0, data, proto);
    cx.set_index(data, URL_CLASS as u64, class, true)?;
    let hidden = PropertyDescriptor::data(class.into(), true, false, true);
    cx.define_property_or_throw(proto, "constructor", hidden)?;
    let mut out = OLDER_KEYS.map(|key| (key, Local::from(class)));
    let mut exports = out.iter_mut().skip(1);
    for (i, (name, length, f)) in OLDER.into_iter().enumerate() {
        let f = cx.new_builtin_closure(f, name, length, data);
        if i < URL_METHODS {
            cx.create_data_property_or_throw(proto, name, f)?;
        } else if let Some((_, v)) = exports.next() {
            *v = f.into();
        }
    }
    Ok(out)
}

/// The entry `at` of the data of the host function `args.callee()`, after `lib/url_legacy.js` opened.
fn older_function<'s>(cx: &mut Cx<'s>, args: &Args<'s>, at: usize) -> JsResult<Local<'s>> {
    let Some(data) = cx.closure_data(args.callee()).as_object() else {
        return Err(broken(cx));
    };
    let f = cx.get_index(data, at as u64)?;
    if !f.is_undefined() {
        return Ok(f);
    }
    let k = cx.get_index(data, KEEP)?;
    let table: [(&str, u32, HostFn); 6] = [
        ("errors", 0, event_target::host_errors),
        ("load", 1, host_load),
        ("querystring", 0, host_querystring),
        ("toASCII", 1, host_to_ascii),
        ("toUnicode", 1, host_to_unicode),
        ("isInsideNodeModules", 0, host_in_node_modules),
    ];
    let n = object_of(cx, &table, k)?;
    for (name, at) in [("record", URL_RECORD), ("Url", URL_CLASS)] {
        let v = cx.get_index(data, at as u64)?;
        cx.create_data_property_or_throw(n, name, v)?;
    }
    let platform = cx.new_string(super::process::platform())?;
    cx.create_data_property_or_throw(n, "platform", platform)?;
    let open = run_lib(cx, "node:url", include_str!("lib/url_legacy.js"))?;
    let made = cx.call(open, Local::undefined(), &[n.into()])?;
    let fields = cx.get_v(made, "Url")?;
    cx.set_index(data, URL_FIELDS as u64, fields, true)?;
    let class = cx.get_index(data, URL_CLASS as u64)?;
    let proto = cx.get_v(class, "prototype")?;
    for (i, (name, _, _)) in OLDER.into_iter().enumerate() {
        let f = cx.get_v(made, name)?;
        cx.set_index(data, (URL_FIRST + i) as u64, f, true)?;
        // The file calls the methods of `Url` a lot: from now on they are its own functions, where a
        // program did not write others.
        if i < URL_METHODS
            && let Some(proto) = proto.as_object()
            && let Some(old) = cx.get_own_property(proto, name)?.and_then(|d| d.value)
            && cx.closure_data(old).is_same_bits(&data)
        {
            cx.create_data_property_or_throw(proto, name, f)?;
        }
    }
    cx.get_index(data, at as u64)
}

/// The function `I` of [`OLDER`]. (None of them reads `arguments.length`, and 3 is the most of node.)
fn older<'s, const I: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = older_function(cx, &args, URL_FIRST + I)?;
    cx.call(f, this, &[args.get(0), args.get(1), args.get(2)])
}

/// `new Url()`: an object with the 12 fields. Without `new` it writes them to `this`, as node's
/// function does (the old form of a class of a program that extends it).
fn url_class<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let fields = older_function(cx, &args, URL_FIELDS)?;
    let Some(new_target) = new_target.as_object() else {
        return cx.call(fields, this, &[]);
    };
    let o = cx.ordinary_create_from_constructor(new_target, IntrinsicId::ObjectPrototype)?;
    cx.call(fields, o, &[])?;
    Ok(o.into())
}

/// `n.isInsideNodeModules()`: node's function of src/node_util.cc with the limit 4, for the function
/// that calls it: whether the first of the 4 frames from there that is in a file, and in none of
/// node's, is in a `node_modules` folder.
fn host_in_node_modules<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // (an error with no prototype: no name or message of a program is in its text)
    let proto = cx.new_object_with_proto(Local::null());
    let e = cx.new_error_object(proto, None);
    let text = cx.get(e, "stack")?;
    let text = string_arg(cx, text, "stack")?;
    // `Error`, then lines of the form `    at name (file:1:2)` or `    at file:1:2`; the file of eval
    // code is `<eval>` or `<anonymous>`.
    let files = text.lines().skip(1).take(4).map(|line| {
        let named = line.strip_suffix(')').and_then(|l| l.split_once(" ("));
        named.map_or(line.trim_start_matches("    at "), |(_, file)| file)
    });
    let folders = [
        "/node_modules/",
        "\\node_modules\\",
        "/node_modules\\",
        "\\node_modules/",
    ];
    let inside = files
        .into_iter()
        .find(|file| !file.starts_with("node:") && !file.starts_with('<'))
        .is_some_and(|file| folders.iter().any(|folder| file.contains(folder)));
    Ok(Local::boolean(inside))
}

/// `n.querystring()`: the record of `lib/querystring.js`.
fn host_querystring<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    get(cx, k, QUERYSTRING)
}

/// `n.toASCII(domain)`: node's `ToASCII` of src/encoding_binding.cc: `idna::to_ascii`, `""` for a
/// domain that has no such form.
fn host_to_ascii<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let domain = string_arg(cx, args.get(0), "domain")?;
    let ascii = ep9_url::idna::to_ascii(domain.as_bytes()).unwrap_or_default();
    Ok(cx.new_string(&ascii)?.into())
}

/// `n.toUnicode(host)`: `idna::to_unicode`, which `Format` of src/node_url.cc calls for the host.
fn host_to_unicode<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let host = string_arg(cx, args.get(0), "host")?;
    Ok(cx.new_string(&ep9_url::idna::to_unicode(&host))?.into())
}
