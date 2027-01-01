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

//! `vm.Script`, its parent `ContextifyScript`, and the functions `runInThisContext`, `runInContext` and
//! `runInNewContext` (`lib/vm.js` of node, v24.22.1, and the class of `src/node_contextify.cc`).
//!
//! ```text
//!  new Script(code, options)      the options ─► compile ─► an object with one private field: [id, code]
//!                                 (id: the unit in `Shared::vm`, until the object is collected)
//!  script.runInX(.., options)     the options ─► super.runInContext ─► `run`
//!  vm.runInX(code, .., options)   createScript(code, options).runInX(.., options). No program sees that object
//!                                 while `runInX` and `super.runInContext` are the ones of this file: then the unit
//!                                 runs with no object ([`Runner`])
//! ```

use std::rc::Rc;

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsFunction, JsObject, JsResult, JsString, Local, PropAttrs,
};

use super::super::source_map::cache;
use super::arrow::SourcePlace;
use super::compile::{self, Compiled, Import};
use super::context::{self, VmContext};
use super::{Data, ENTRY_FILE, VmItem, arrow, unsupported};
use crate::node::buffer::check::old_kind;
use crate::node::crypto::calls::{add, call, call_as, read, read_key, text, type_error};
use crate::node::errors::{self, validate};
use crate::node::shared;
use crate::node::source_map::items;

/// node gives an offset above this many lines or columns to V8. Here it is that many characters of text in front
/// of the code, so a larger one is not applied to the positions.
const MAX_PAD: i32 = 1 << 16;

// ---- the classes -----------------------------------------------------------------------------------

/// `class ContextifyScript` of `src/node_contextify.cc`: a function that an API of V8 made.
pub(super) fn parent_table(t: &mut HostTable) {
    let all = PropAttrs {
        writable: true,
        enumerable: true,
        configurable: true,
    };
    t.function_class("ContextifyScript", 0, construct_contextify);
    t.method("createCachedData", 0, create_cached_data)
        .attrs(all);
    t.method("runInContext", 0, contextify_run).attrs(all);
    t.constructor();
}

/// `class Script extends ContextifyScript`.
pub(super) fn script_table(t: &mut HostTable) {
    t.file(ENTRY_FILE);
    t.class("Script", 1, construct_script);
    t.method("runInThisContext", 1, script_run_here);
    t.method("runInContext", 2, script_run_in);
    t.method("runInNewContext", 2, script_run_new);
}

/// Item `item` of the record, a class: its `prototype`, which no program can replace.
fn prototype_of<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    item: VmItem,
) -> JsResult<Local<'s, JsObject>> {
    let class = data.item(cx, item);
    match read(cx, class, "prototype")?.as_object() {
        Some(proto) => Ok(proto),
        None => Err(type_error(cx, "ep9_rt vm: a class with no prototype")),
    }
}

// ---- the options -----------------------------------------------------------------------------------

/// The code and the checked options of a Script.
struct ScriptParts<'s> {
    code: Local<'s, JsString>,
    filename: Local<'s>,
    line: i32,
    column: i32,
    cached: Local<'s>,
    produce: Local<'s>,
    import: Import,
    parsing: Local<'s>,
}

/// `{ filename }`, the options for a text in place of them.
pub(super) fn options_of_name<'s>(cx: &mut Cx<'s>, name: Local<'s>) -> JsResult<Local<'s>> {
    let options = cx.new_object();
    add(cx, options, "filename", name)?;
    Ok(options.into())
}

/// The steps of `constructor(code, options)` before `super(..)`.
fn script_parts<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    code: Local<'s>,
    options: Local<'s>,
) -> JsResult<ScriptParts<'s>> {
    let code = cx.to_string(code)?;
    let undefined = Local::undefined();
    let mut parts = ScriptParts {
        code,
        filename: undefined,
        line: 0,
        column: 0,
        cached: undefined,
        produce: undefined,
        import: Import::Missing,
        parsing: undefined,
    };
    if !options.is_undefined() {
        let options = if options.is_string() {
            options_of_name(cx, options)?
        } else {
            validate::object(cx, options, "options".into(), 0)?;
            options
        };
        parts.filename = read(cx, options, "filename")?;
        let line = read(cx, options, "lineOffset")?;
        let column = read(cx, options, "columnOffset")?;
        parts.cached = read(cx, options, "cachedData")?;
        parts.produce = read(cx, options, "produceCachedData")?;
        let import = read(cx, options, "importModuleDynamically")?;
        let parsing = data.key(cx, VmItem::ParsingContext)?;
        parts.parsing = read_key(cx, options, parsing)?;
        if !parts.filename.is_undefined() {
            validate::string(cx, parts.filename, "options.filename".into())?;
        }
        parts.line = offset(cx, line, "options.lineOffset")?;
        parts.column = offset(cx, column, "options.columnOffset")?;
        if !parts.cached.is_undefined() {
            validate::buffer(cx, parts.cached, "options.cachedData".into())?;
        }
        if !parts.produce.is_undefined() {
            validate::boolean(cx, parts.produce, "options.produceCachedData".into())?;
        }
        parts.import = Import::of(cx, data, import)?;
    }
    if parts.filename.is_undefined() {
        parts.filename = text(cx, "evalmachine.<anonymous>")?;
    }
    Ok(parts)
}

/// An option that is a number of lines or of columns: an int32, or undefined for 0.
pub(super) fn offset<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<i32> {
    if v.is_undefined() {
        return Ok(0);
    }
    Ok(validate::integer(cx, v, name.into(), validate::INT32)? as i32)
}

/// The place of `code` in the text to compile: `lineOffset` new lines and `columnOffset` spaces in front of it, so
/// that the positions in errors and stacks count from the offsets.
pub(super) fn place_of(filename: String, line: i32, column: i32) -> SourcePlace {
    let pad = |n: i32| match n {
        1..=MAX_PAD => n.unsigned_abs(),
        _ => 0,
    };
    SourcePlace {
        filename,
        line,
        column,
        lines: pad(line),
        columns: pad(column),
    }
}

/// The options of a run.
struct RunOptions<'s> {
    display: bool,
    break_first: Local<'s>,
}

/// `getRunInContextArgs`: the checks of node. ep9_rt has no script timeout and no SIGINT watch for vm, so
/// `timeout` and `breakOnSigint: true` are refused after them.
fn run_options<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    options: Local<'s>,
) -> JsResult<RunOptions<'s>> {
    let mut out = RunOptions {
        display: true,
        break_first: Local::boolean(false),
    };
    if options.is_undefined() {
        return Ok(out);
    }
    validate::object(cx, options, "options".into(), 0)?;
    let timeout = read(cx, options, "timeout")?;
    if !timeout.is_undefined() {
        let (_, max) = validate::UINT32;
        validate::integer(cx, timeout, "options.timeout".into(), (1.0, max))?;
    }
    let display = read(cx, options, "displayErrors")?;
    let sigint = read(cx, options, "breakOnSigint")?;
    let key = data.key(cx, VmItem::BreakFirstLine)?;
    let break_first = read_key(cx, options, key)?;
    if !break_first.is_undefined() {
        out.break_first = break_first;
    }
    if !display.is_undefined() {
        validate::boolean(cx, display, "options.displayErrors".into())?;
        out.display = display.as_bool() == Some(true);
    }
    if !sigint.is_undefined() {
        validate::boolean(cx, sigint, "options.breakOnSigint".into())?;
    }
    if !timeout.is_undefined() {
        return Err(unsupported(cx, "options.timeout", timeout));
    }
    if sigint.as_bool() == Some(true) {
        return Err(unsupported(cx, "options.breakOnSigint", sigint));
    }
    Ok(out)
}

// ---- making a Script ------------------------------------------------------------------------------

/// Compiles the code of a Script for its realm, and gives its text too. A SyntaxError gets the arrow.
fn compile_parts<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parts: &ScriptParts<'s>,
) -> JsResult<(Rc<Compiled>, String)> {
    let filename = cx.to_rust_string(parts.filename)?;
    let place = place_of(filename, parts.line, parts.column);
    let mut source = cx.to_rust_string(parts.code)?;
    if place.lines > 0 || place.columns > 0 {
        // (a `#!` is no longer at the start: a comment of the same length)
        if source.starts_with("#!") {
            source.replace_range(..2, "//");
        }
        let lines = "\n".repeat(place.lines as usize);
        source.insert_str(0, &(lines + &" ".repeat(place.columns as usize)));
    }
    let realm = match context::find(cx, data, parts.parsing)? {
        Some(context) => Some(context.global(cx)?),
        None => None,
    };
    let unit = compile::script(cx, data, &source, parts.code, &place, realm)?;
    let compiled = Rc::new(Compiled {
        unit,
        place,
        import: parts.import,
    });
    Ok((compiled, source))
}

/// The names of the two URLs of a script.
const URLS: [&str; 2] = ["sourceURL", "sourceMapURL"];

/// The values of [`URLS`] for a script with the text `source`.
fn urls_of<'s>(cx: &mut Cx<'s>, source: &str) -> JsResult<[Local<'s>; 2]> {
    let mut values = [Local::undefined(); 2];
    for (value, url) in values.iter_mut().zip(cache::urls(source)) {
        if let Some(url) = url {
            *value = cx.new_string(url)?.into();
        }
    }
    Ok(values)
}

/// An object with the prototype `proto`, the field `kept` of a script and its URLs.
fn object_with_urls<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    proto: Local<'s, JsObject>,
    kept: Local<'s>,
    [url, map_url]: [Local<'s>; 2],
) -> JsResult<Local<'s, JsObject>> {
    let name = data.key(cx, VmItem::ScriptName)?;
    let like = super::kept(cx, data, VmItem::ScriptLike, |cx| {
        let none = Local::undefined();
        let [url, map_url] = URLS.map(|name| (cx.key(name), none));
        Ok(cx.new_template(proto, &[(name, none), url, map_url]).into())
    })?;
    if let Some(like) = like.as_object() {
        let values = [kept, url, map_url];
        let made = match cx.get_prototype_of(like)?.is_same_bits(&proto) {
            true => cx.new_object_from(like, &values),
            false => cx.new_object_below(proto, like, &values),
        };
        if let Some(script) = made {
            return Ok(script);
        }
    }
    let script = cx.new_private_object(proto, name, kept);
    for (name, url) in URLS.into_iter().zip([url, map_url]) {
        cx.put(script, name, url)?;
    }
    Ok(script)
}

/// The object of a compiled script, with the prototype `proto`; with `urls` it has their properties.
fn script_object<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    proto: Local<'s, JsObject>,
    compiled: Rc<Compiled>,
    code: Local<'s, JsString>,
    urls: Option<[Local<'s>; 2]>,
) -> JsResult<Local<'s, JsObject>> {
    let registry = super::kept(cx, data, VmItem::Registry, |cx| {
        let proto = cx.intrinsic(IntrinsicId::FinalizationRegistryPrototype);
        let release = cx.new_builtin_closure(release, "", 1, Local::undefined());
        Ok(cx.new_finalization_registry(proto, release).into())
    })?;
    let id = shared(cx)?.vm.borrow_mut().add(compiled);
    let Some(id) = id else {
        let text = format!(
            "ep9_rt vm: more than {} vm.Script objects are alive",
            super::MAX_UNITS
        );
        return Err(cx.throw_range_error(&text));
    };
    let id_val = Local::number(f64::from(id));
    let kept = cx.new_record(&[id_val, code.into()]);
    let made = match urls {
        Some(urls) => object_with_urls(cx, data, proto, kept.into(), urls),
        None => data
            .key(cx, VmItem::ScriptName)
            .map(|name| cx.new_private_object(proto, name, kept)),
    };
    let made = made.and_then(|script| {
        cx.finalization_registry_register(registry, script, id_val, Local::undefined())?;
        Ok(script)
    });
    if made.is_err() {
        shared(cx)?.vm.borrow_mut().remove(id);
    }
    made
}

/// The callback of the registry: drops the unit of a Script that the collector freed.
fn release<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(id) = args.get(0).as_number() {
        shared(cx)?.vm.borrow_mut().remove(id as u32);
    }
    Ok(Local::undefined())
}

/// `ContextifyScript::New` for checked options: the object of the prototype of `new_target`.
fn contextify<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parts: &ScriptParts<'s>,
    new_target: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let proto = cx.get_prototype_from_constructor(new_target, IntrinsicId::ObjectPrototype)?;
    let (compiled, source) = compile_parts(cx, data, parts)?;
    let urls = urls_of(cx, &source)?;
    let is_rejected = !parts.cached.is_undefined();
    let is_produced = parts.produce.as_bool() == Some(true);
    // (the URLs are the last properties)
    let first = (!is_rejected && !is_produced).then_some(urls);
    let script: Local<'s> = script_object(cx, data, proto, compiled, parts.code, first)?.into();
    if is_rejected {
        cx.put(script, "cachedDataRejected", Local::boolean(true))?;
    }
    if is_produced {
        cx.put(script, "cachedDataProduced", Local::boolean(false))?;
    }
    if first.is_none() {
        for (name, url) in URLS.into_iter().zip(urls) {
            cx.put(script, name, url)?;
        }
    }
    Ok(script)
}

fn no_new<'s>(cx: &mut Cx<'s>, class: &str) -> JsResult<Local<'s>> {
    let text = format!("Class constructor {class} cannot be invoked without 'new'");
    Err(type_error(cx, &text))
}

/// `new Script(code, options)`
fn construct_script<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return no_new(cx, "Script");
    };
    let data = Data::of(cx, &args)?;
    let parts = script_parts(cx, data, args.get(0), args.get(1))?;
    construct_parts(cx, data, &parts, target)
}

/// `super(code, filename, …)` in the class Script.
fn construct_parts<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    parts: &ScriptParts<'s>,
    target: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let class = data.object(cx, VmItem::Script)?;
    let above = cx.get_prototype_of(class)?;
    if above.is_same_bits(&data.item(cx, VmItem::Contextify)) {
        return contextify(cx, data, parts, target);
    }
    if !cx.is_constructor(above) {
        let shown = cx.display(above);
        let text = format!("Super constructor {shown} of Script is not a constructor");
        return Err(type_error(cx, &text));
    }
    let host = parts.import.symbol(cx, data)?;
    let produce = match parts.produce.is_undefined() {
        true => Local::boolean(false),
        false => parts.produce,
    };
    let list = [
        parts.code.into(),
        parts.filename,
        Local::int32(parts.line),
        Local::int32(parts.column),
        parts.cached,
        produce,
        parts.parsing,
        host,
    ];
    Ok(cx.construct_super(class, &list, target.into())?.into())
}

/// `new ContextifyScript(code, filename, lineOffset, columnOffset, cachedData, produceCachedData, parsingContext,
/// hostDefinedOptionId)`: node ends the process for other arguments; here they give an object with no script.
fn construct_contextify<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return no_new(cx, "ContextifyScript");
    };
    let data = Data::of(cx, &args)?;
    let (Some(code), true) = (args.get(0).as_string(), args.get(1).is_string()) else {
        let empty = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
        return Ok(empty.into());
    };
    let number = |v: Local<'s>| v.as_number().map_or(0, |n| n as i32);
    let parts = ScriptParts {
        code,
        filename: args.get(1),
        line: number(args.get(2)),
        column: number(args.get(3)),
        cached: args.get(4),
        produce: args.get(5),
        import: Import::of_symbol(cx, data, args.get(7)),
        parsing: args.get(6),
    };
    contextify(cx, data, &parts, target)
}

/// The unit and the code of a Script.
fn compiled_of<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    this: Local<'s>,
) -> JsResult<(Rc<Compiled>, Local<'s, JsString>)> {
    let name = data.key(cx, VmItem::ScriptName)?;
    let kept = cx.private_get(this, name);
    let [id, code] = items(cx, kept.unwrap_or(Local::undefined()), 0);
    let unit = match id.as_number() {
        // (the borrow ends here: the script can make or run other scripts)
        Some(id) => shared(cx)?.vm.borrow().get(id as u32),
        None => None,
    };
    match (unit, code.as_string()) {
        (Some(unit), Some(code)) => Ok((unit, code)),
        _ => Err(type_error(cx, "Illegal invocation")),
    }
}

/// `ContextifyScript.prototype.createCachedData()`: there is no cached data.
fn create_cached_data<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    compiled_of(cx, data, this)?;
    let of_bytes = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let proto = cx.intrinsic(IntrinsicId::Uint8ArrayPrototype);
    let empty = cx.new_typed_array_of(of_bytes, proto, crate::node::buffer::UINT8, 0)?;
    Ok(empty.into())
}

// ---- running a Script -----------------------------------------------------------------------------

/// Runs a unit in `context` (`None`: the main realm), with the sync of the sandbox. If the run throws, that throw
/// leaves vm: a throw of the exit sync (a setter of the sandbox or a trap) does not replace it (node 24.22.1).
fn run<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    unit: &Compiled,
    code: Local<'s, JsString>,
    context: Option<VmContext<'s>>,
    display: bool,
) -> JsResult<Local<'s>> {
    let (before, realm) = match context {
        Some(context) => (context::enter(cx, context)?, Some(context.global(cx)?)),
        None => (Local::undefined(), None),
    };
    let thrown = match compile::run_unit(cx, unit, realm) {
        Ok(v) => {
            if let Some(context) = context {
                context::exit(cx, context, before)?;
            }
            return Ok(v);
        }
        Err(t) => cx.catch_exception(t)?,
    };
    if display {
        arrow::on_throw(cx, data, thrown, code, &unit.place)?;
    }
    if let Some(context) = context
        && let Err(t) = context::exit(cx, context, before)
    {
        // (the throw of the run wins)
        cx.catch_exception(t)?;
    }
    Err(cx.throw(thrown))
}

/// The script of a run.
enum Runner<'s> {
    /// The receiver of a method.
    This(Local<'s>),
    /// The script that a function of the module made, with no object.
    Ready(Rc<Compiled>, Local<'s, JsString>),
}

impl<'s> Runner<'s> {
    /// The object, made now if there is none.
    fn object(self, cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s>> {
        match self {
            Runner::This(this) => Ok(this),
            Runner::Ready(unit, code) => {
                let proto = prototype_of(cx, data, VmItem::Script)?;
                let source = cx.to_rust_string(code)?;
                let urls = urls_of(cx, &source)?;
                Ok(script_object(cx, data, proto, unit, code, Some(urls))?.into())
            }
        }
    }
}

/// `super.runInContext` of the class Script: `None` for the function of this file as a plain property.
fn replaced_super<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
    let proto = prototype_of(cx, data, VmItem::Script)?;
    let above = cx.get_prototype_of(proto)?;
    let Some(above) = above.as_object() else {
        let text = "Cannot read properties of null (reading 'runInContext')";
        return Err(type_error(cx, text));
    };
    let key = cx.key("runInContext");
    let ours = data.item(cx, VmItem::ContextifyRun);
    Ok((!cx.own_is_as(above, key, ours, false)).then_some(above))
}

/// `ReflectApply(super.runInContext, this, [contextifiedObject, timeout, displayErrors, breakOnSigint,
/// breakFirstLine])`. `context`: the object that the program gave and its context.
fn run_by_super<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    runner: Runner<'s>,
    context: Option<(Local<'s>, VmContext<'s>)>,
    options: RunOptions<'s>,
) -> JsResult<Local<'s>> {
    let Some(above) = replaced_super(cx, data)? else {
        let (unit, code) = match runner {
            Runner::This(this) => compiled_of(cx, data, this)?,
            Runner::Ready(unit, code) => (unit, code),
        };
        let context = context.map(|(_, context)| context);
        return run(cx, data, &unit, code, context, options.display);
    };
    let this = runner.object(cx, data)?;
    let f = cx.get_with_receiver(above, "runInContext", this)?;
    let list = [
        context.map_or(Local::null(), |(object, _)| object),
        Local::int32(-1),
        Local::boolean(options.display),
        Local::boolean(false),
        options.break_first,
    ];
    if !f.is_callable() {
        return Err(type_error(
            cx,
            "Function.prototype.apply was called on a value that is not a function",
        ));
    }
    call(cx, f, this, &list)
}

/// `ContextifyScript.prototype.runInContext(sandbox, timeout, displayErrors, breakOnSigint, breakFirstLine)`:
/// node ends the process for other arguments.
fn contextify_run<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let (unit, code) = compiled_of(cx, data, this)?;
    let sandbox = args.get(0);
    let context = match sandbox.is_undefined_or_null() {
        true => None,
        false => Some(checked_context(cx, data, sandbox)?),
    };
    let timeout = args.get(1);
    if timeout.as_number().is_some_and(|n| n >= 0.0) {
        return Err(unsupported(cx, "options.timeout", timeout));
    }
    let sigint = args.get(3);
    if sigint.as_bool() == Some(true) {
        return Err(unsupported(cx, "options.breakOnSigint", sigint));
    }
    let display = args.get(2).as_bool() != Some(false);
    run(cx, data, &unit, code, context, display)
}

/// `validateContext`
fn checked_context<'s>(cx: &mut Cx<'s>, data: Data<'s>, v: Local<'s>) -> JsResult<VmContext<'s>> {
    match super::checked_find(cx, data, v)? {
        Some(context) => Ok(context),
        None => {
            let (name, class) = ("contextifiedObject".into(), "vm.Context".into());
            Err(errors::invalid_arg_type(cx, &name, &[class], v))
        }
    }
}

/// `script.runInThisContext(options)`
fn script_run_here<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let options = run_options(cx, data, args.get(0))?;
    run_by_super(cx, data, Runner::This(this), None, options)
}

/// `script.runInContext(contextifiedObject, options)`
fn script_run_in<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    run_in(cx, data, Runner::This(this), args.get(0), args.get(1))
}

fn run_in<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    runner: Runner<'s>,
    contextified: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let context = checked_context(cx, data, contextified)?;
    let options = run_options(cx, data, options)?;
    run_by_super(cx, data, runner, Some((contextified, context)), options)
}

/// `script.runInNewContext(contextObject, options)`
fn script_run_new<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    run_new(cx, data, Runner::This(this), args.get(0), args.get(1))
}

fn run_new<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    runner: Runner<'s>,
    sandbox: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let context = super::create_with_context_options(cx, data, sandbox, options)?;
    let runner = match runner {
        Runner::Ready(..) if is_ours(cx, data, "runInContext", VmItem::RunIn)? => {
            return run_in(cx, data, runner, context, options);
        }
        runner => runner.object(cx, data)?,
    };
    let f = read(cx, runner, "runInContext")?;
    call_as(cx, f, runner, "this.runInContext", &[context, options])
}

// ---- the functions of the module -------------------------------------------------------------------

/// Whether the method `name` of `Script.prototype` is still item `item` of the record.
fn is_ours<'s>(cx: &mut Cx<'s>, data: Data<'s>, name: &str, item: VmItem) -> JsResult<bool> {
    let proto = prototype_of(cx, data, VmItem::Script)?;
    let key = cx.key(name);
    let ours = data.item(cx, item);
    Ok(cx.own_is_as(proto, key, ours, false))
}

/// `createScript(code, options)[name]`: the script with no object, if both the parent of the class and the method
/// are the ones of this file; else the object and the function to call.
fn created<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    [code, options]: [Local<'s>; 2],
    (name, item): (&str, VmItem),
) -> JsResult<Result<Runner<'s>, (Local<'s>, Local<'s>)>> {
    let parts = script_parts(cx, data, code, options)?;
    let class = data.object(cx, VmItem::Script)?;
    let above = cx.get_prototype_of(class)?;
    let is_plain = above.is_same_bits(&data.item(cx, VmItem::Contextify))
        && parts.cached.is_undefined()
        && parts.produce.as_bool() != Some(true);
    let script = if is_plain {
        let runner = Runner::Ready(compile_parts(cx, data, &parts)?.0, parts.code);
        if is_ours(cx, data, name, item)? {
            return Ok(Ok(runner));
        }
        runner.object(cx, data)?
    } else {
        construct_parts(cx, data, &parts, class)?
    };
    let f = read(cx, script, name)?;
    Ok(Err((script, f)))
}

old_kind! {
    create_script => create_script_steps;
    run_in_this_context => run_in_this_context_steps;
    run_in_context => run_in_context_steps;
    run_in_new_context => run_in_new_context_steps;
}

/// `createScript(code, options)`
fn create_script_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let parts = script_parts(cx, data, args.get(0), args.get(1))?;
    let class = data.object(cx, VmItem::Script)?;
    construct_parts(cx, data, &parts, class)
}

/// `runInThisContext(code, options)`
fn run_in_this_context_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let options = match args.get(1) {
        name if name.is_string() => options_of_name(cx, name)?,
        options => options,
    };
    let method = ("runInThisContext", VmItem::RunHere);
    match created(cx, data, [args.get(0), options], method)? {
        Ok(runner) => {
            let options = run_options(cx, data, options)?;
            run_by_super(cx, data, runner, None, options)
        }
        Err((script, f)) => {
            let shown = "createScript(...).runInThisContext";
            call_as(cx, f, script, shown, &[options])
        }
    }
}

/// `{ ...options, [kParsingContext]: context }`
fn options_with_context<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    options: Local<'s>,
    context: Local<'s>,
) -> JsResult<Local<'s>> {
    let copy = match options.is_undefined_or_null() {
        true => cx.new_object(),
        false => {
            let from = cx.to_object(options)?;
            crate::node::source_map::spread(cx, from)?
        }
    };
    let key = data.key(cx, VmItem::ParsingContext)?;
    cx.create_data_property_or_throw(copy, key, context)?;
    Ok(copy.into())
}

/// `runInContext(code, contextifiedObject, options)`
fn run_in_context_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let contextified = args.get(1);
    checked_context(cx, data, contextified)?;
    let options = match args.get(2) {
        name if name.is_string() => options_of_name(cx, name)?,
        options => options,
    };
    let options = options_with_context(cx, data, options, contextified)?;
    let method = ("runInContext", VmItem::RunIn);
    match created(cx, data, [args.get(0), options], method)? {
        Ok(runner) => run_in(cx, data, runner, contextified, options),
        Err((script, f)) => {
            let shown = "createScript(...).runInContext";
            call_as(cx, f, script, shown, &[contextified, options])
        }
    }
}

/// `runInNewContext(code, contextObject, options)`
fn run_in_new_context_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let options = match args.get(2) {
        name if name.is_string() => options_of_name(cx, name)?,
        options => options,
    };
    let context = super::create_with_context_options(cx, data, args.get(1), options)?;
    let options = options_with_context(cx, data, options, context)?;
    let method = ("runInNewContext", VmItem::RunNew);
    match created(cx, data, [args.get(0), options], method)? {
        Ok(runner) => run_new(cx, data, runner, context, options),
        Err((script, f)) => {
            let shown = "createScript(...).runInNewContext";
            call_as(cx, f, script, shown, &[context, options])
        }
    }
}

/// The functions that [`is_ours`] and [`replaced_super`] compare with, from the new classes.
pub(super) fn keep_methods<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    [contextify, script]: [Local<'s, JsFunction>; 2],
) -> JsResult<()> {
    let list = [
        (contextify, "runInContext", VmItem::ContextifyRun),
        (script, "runInThisContext", VmItem::RunHere),
        (script, "runInContext", VmItem::RunIn),
        (script, "runInNewContext", VmItem::RunNew),
    ];
    for (class, name, item) in list {
        let proto = read(cx, class.into(), "prototype")?;
        let f = read(cx, proto, name)?;
        data.put(cx, item, f)?;
    }
    Ok(())
}
