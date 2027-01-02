//! What the options of node's command line change in a program (`cli/node.rs` reads them).
//!
//! | Option | What | Where |
//! |---|---|---|
//! | `-r`, `--import` | modules before the program | [`require_all`], [`import_all`] |
//! | `-p` | the value of the text at the end | [`print_at_end`] |
//! | `-e`, `-p` | the built-in modules as names | [`name_modules`] |
//! | `--stack-trace-limit`, `--disable-proto`, `--title` | the first values | [`start`] |
//! | `--no-deprecation`, `--trace-warnings` and the like | members of `process` | [`name_options`] |
//! | `--unhandled-rejections` | who gets a rejection | `process.rs` |
//! | `--no-warnings`, `--disable-warning`, `--redirect-warnings` | the listener of `'warning'` | `process/warning.rs` |
//! | `--conditions` | the names in `exports` | `module/resolve.rs` |
//! | `--max-http-header-size`, `--dns-result-order`, `--no-network-family-autoselection` | defaults | their modules |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, IntrinsicId, JsObject, JsResult, Local, PropertyDescriptor};

use super::child::channel::{CHANNEL_FD, CHANNEL_MODE};
use crate::cli::NodeOptions;
use crate::module::builtin;
use crate::{keep, module};

/// The first values that options change, before any code of the program.
pub(crate) fn start(cx: &mut Cx<'_>, node: &NodeOptions) -> JsResult<()> {
    if let Some(limit) = node.whole("--stack-trace-limit") {
        let error = cx.intrinsic(IntrinsicId::Error);
        cx.put(error, "stackTraceLimit", Local::number(limit as f64))?;
    }
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    match node.text("--disable-proto") {
        Some("delete") => {
            cx.delete(proto, "__proto__")?;
        }
        Some(_) => {
            let refuse = cx.new_builtin_closure(no_proto, "", 0, Local::undefined());
            let accessor = PropertyDescriptor {
                get: Some(refuse.into()),
                set: Some(refuse.into()),
                enumerable: Some(false),
                configurable: Some(false),
                ..PropertyDescriptor::default()
            };
            cx.define_property_or_throw(proto, "__proto__", accessor)?;
        }
        None => {}
    }
    Ok(())
}

/// `setupChildProcessIpcChannel()`: the channel to the process that started this one, if there is one. Then
/// `initializeClusterIPC()`: this process is a worker of a cluster.
pub(crate) fn channel_to_parent(cx: &mut Cx<'_>) -> JsResult<()> {
    // (`process.env` does not have the two: no child of this process gets them)
    let fd = std::env::var_os(CHANNEL_FD);
    if let Some(fd) = fd.and_then(|fd| fd.to_str()?.parse().ok()) {
        let advanced = std::env::var_os(CHANNEL_MODE).is_some_and(|mode| mode == "advanced");
        let k = keep::of_global(cx)?;
        super::child::channel_to_parent(cx, k, fd, advanced)?;
    }
    if std::env::var_os(super::cluster::UNIQUE_ID).is_some() {
        let k = keep::of_global(cx)?;
        super::cluster::set_up_worker(cx, k)?;
    }
    Ok(())
}

fn no_proto<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(super::errors::throw_with(
        cx,
        super::errors::Code::ProtoAccess,
        &[],
    ))
}

/// The members of `process` that show options (node's `patchProcessObject`): read-only.
pub(super) fn name_options<'s>(
    cx: &mut Cx<'s>,
    process: Local<'s, JsObject>,
    node: &NodeOptions,
    is_worker: bool,
) -> JsResult<()> {
    let show = |cx: &mut Cx<'s>, name: &str, value: Local<'s>| {
        let member = PropertyDescriptor::data(value, false, true, true);
        cx.define_property_or_throw(process, name, member)
    };
    if !is_worker {
        if let Some(code) = node.text("--eval") {
            let code = cx.new_string(code)?.into();
            show(cx, "_eval", code)?;
        }
        for (name, option) in [
            ("_print_eval", "--print"),
            ("_syntax_check_only", "--check"),
        ] {
            if node.on(option) {
                show(cx, name, Local::boolean(true))?;
            }
        }
    }
    let list = cx.new_array();
    for (i, id) in (0u64..).zip(node.list("--require")) {
        let id = cx.new_string(id)?;
        cx.create_data_property_index_or_throw(list, i, id)?;
    }
    show(cx, "_preload_modules", list.into())?;
    for (name, option, on) in [
        ("noDeprecation", "--deprecation", false),
        ("noProcessWarnings", "--warnings", false),
        ("traceProcessWarnings", "--trace-warnings", true),
        ("throwDeprecation", "--throw-deprecation", true),
        ("traceDeprecation", "--trace-deprecation", true),
    ] {
        if node.on(option) == on {
            show(cx, name, Local::boolean(true))?;
        }
    }
    Ok(())
}

/// `-r`: `require` of each name, from the current directory.
pub(crate) fn require_all<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    node: &NodeOptions,
    cwd: &std::path::Path,
) -> JsResult<()> {
    let names = node.list("--require");
    if names.is_empty() {
        return Ok(());
    }
    let require = module::cjs::require_from(cx, k, cwd)?;
    let rt = super::shared(cx)?;
    rt.preloading.set(true);
    let mut r = Ok(());
    for name in names {
        let name = cx.new_string(name)?.into();
        r = cx.call(require, Local::undefined(), &[name]).map(drop);
        if r.is_err() {
            break;
        }
    }
    rt.preloading.set(false);
    r
}

/// `--import`: an `import()` of each name by `import`, all at once. The promise of all.
pub(crate) fn import_all<'s>(
    cx: &mut Cx<'s>,
    node: &NodeOptions,
    import: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = cx.new_array();
    for (i, name) in (0u64..).zip(node.list("--import")) {
        let name = cx.new_string(name)?;
        let promise = cx.call(import, Local::undefined(), &[name.into()])?;
        cx.create_data_property_index_or_throw(list, i, promise)?;
    }
    let promise: Local<'s> = cx.intrinsic(IntrinsicId::Promise).into();
    let all = cx.get_v(promise, "all")?;
    cx.call(all, promise, &[list.into()])
}

/// The record of a name of [`name_modules`]: its text, and its module once it is loaded.
const NAME: u64 = 0;
const MODULE: u64 = 1;

/// The built-in modules as members of the global object, loaded at their first use (node's
/// `addBuiltinLibsToObject`: only code of `-e` and `-p` has them).
pub(crate) fn name_modules(cx: &mut Cx<'_>) -> JsResult<()> {
    let global = cx.global();
    for name in builtin::BARE {
        if name.starts_with('_') || name.contains('/') || cx.has_own_property(global, *name)? {
            continue;
        }
        let text = cx.new_string(name)?;
        let record = cx.new_record(&[text.into(), Local::undefined()]);
        let (get, set) = (
            cx.new_builtin_closure(get_module, "get", 0, record),
            cx.new_builtin_closure(set_module, "set", 1, record),
        );
        let accessor = PropertyDescriptor {
            get: Some(get.into()),
            set: Some(set.into()),
            enumerable: Some(false),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(global, *name, accessor)?;
    }
    Ok(())
}

fn get_module<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(record) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    if let Some(module) = cx
        .dense_element(record, MODULE)
        .filter(|m| !m.is_undefined())
    {
        return Ok(module);
    }
    let name = cx.dense_element(record, NAME).unwrap_or(Local::undefined());
    let id = format!("node:{}", cx.to_rust_string(name)?);
    let k = keep::of_global(cx)?;
    let module = super::get(cx, k, &id)?;
    cx.create_data_property_index_or_throw(record, MODULE, module)?;
    Ok(module)
}

/// An assignment makes a usual member of the global object.
fn set_module<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(record) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let name = cx.dense_element(record, NAME).unwrap_or(Local::undefined());
    let key = cx.to_property_key(name)?;
    let global = cx.global();
    cx.delete(global, key)?;
    cx.put(global, key, args.get(0))?;
    Ok(Local::undefined())
}

/// `process._eval` of a text from stdin (a `fork()` leaves `-e` and this text out of its arguments).
pub(crate) fn name_text<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, code: &str) -> JsResult<()> {
    let process = super::get(cx, k, "node:process")?;
    let code = cx.new_string(code)?;
    cx.put(process, "_eval", code)
}

/// `-p`: `value` goes to `console.log` at `'beforeExit'`, or at `'exit'` if that does not come.
pub(crate) fn print_at_end<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    value: Local<'s>,
) -> JsResult<()> {
    let process = super::get(cx, k, "node:process")?;
    let record = cx.new_record(&[value, process, Local::undefined()]);
    let at_exit = cx.new_builtin_closure(print_value, "printResult", 0, record);
    cx.create_data_property_index_or_throw(record, 2, at_exit)?;
    let before = cx.new_builtin_closure(print_before, "", 0, record);
    for (method, event, f) in [("on", "exit", at_exit), ("once", "beforeExit", before)] {
        let method = cx.get_v(process, method)?;
        let event = cx.new_string(event)?;
        cx.call(method, process, &[event.into(), f.into()])?;
    }
    Ok(())
}

fn print_value<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(record) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let value = cx.dense_element(record, 0).unwrap_or(Local::undefined());
    let k = keep::of_global(cx)?;
    let console = super::get(cx, k, "node:console")?;
    let log = cx.get_v(console, "log")?;
    cx.call(log, console, &[value])
}

fn print_before<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(record) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let process = cx.dense_element(record, 1).unwrap_or(Local::undefined());
    let at_exit = cx.dense_element(record, 2).unwrap_or(Local::undefined());
    cx.call(at_exit, Local::undefined(), &[])?;
    let off = cx.get_v(process, "off")?;
    let event = cx.new_string("exit")?;
    cx.call(off, process, &[event.into(), at_exit])
}

/// The code of `-e` with node's rule for the name `crypto`: it is the module there, not the one of the web.
pub(crate) fn with_crypto(code: String, print: bool) -> String {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let named = code.match_indices("crypto").any(|(i, name)| {
        let before = code.get(..i).and_then(|t| t.chars().next_back());
        let behind = code.get(i + name.len()..).and_then(|t| t.chars().next());
        !before.is_some_and(is_word) && !behind.is_some_and(is_word)
    });
    match (named, print) {
        (false, _) => code,
        (true, true) => format!("let crypto=require(\"node:crypto\");{{{code}}}"),
        (true, false) => format!("(crypto=>{{{{{code}}}}})(require('node:crypto'))"),
    }
}
