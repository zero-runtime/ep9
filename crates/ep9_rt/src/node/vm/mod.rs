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

//! `node:vm` (map M4 W8; lane L5 design section 8 "later: vm"), all in Rust: a port of node's `lib/vm.js` (v24.22.1:
//! the checks of the options of Script, createContext, compileFunction and the runIn* functions, in node's order).
//! MIT (THIRD-PARTY-LICENSE, "Node.js"). A context is a realm of the isolate (`Cx::create_realm`, H22-Q3) whose
//! global object reads and writes the sandbox (`context.rs`); a script runs in it through `Cx::with_realm`. The arrow
//! lines and the wrapper of compileFunction are ep9's own code.
//!
//! | File | What |
//! |---|---|
//! | `mod.rs` | the exports, `createContext`, `isContext`, the units of the scripts, `codeGeneration.strings` |
//! | `context.rs` | the realm of a context, and its global object, which reads and writes the sandbox |
//! | `script.rs` | the classes, the options, `runIn*` |
//! | `function.rs` | `compileFunction` |
//! | `compile.rs` | the compile, the run and the import() policy |
//! | `cached.rs`, `memory.rs` | cached data, `measureMemory` |
//! | `arrow.rs` | node's arrow lines in front of a stack |
//!
//! ```text
//!  all functions of the module have one record as closure data ([`VmItem`]), of the realm of `node:vm`
//!  sandbox ─► (a WeakMap of the record) ─► the record of the context (`context.rs`) ─► its global object
//!  Script  ─► (a private field) ─► [id, code]; id ─► the unit in `Shared::vm` ([`Units`]), Rust data only
//! ```
//!
//! Refused (ERR_INVALID_ARG_VALUE, "is not supported by ep9_rt"; never dropped): `timeout` and `breakOnSigint: true` (a
//! stop of the isolate cannot be taken back, H23), `microtaskMode: 'afterEvaluate'` (one job queue per isolate; a host
//! function runs no checkpoint, H40). `codeGeneration.strings: false` marks the realm
//! ([`compile_strings`]), and `codeGeneration.wasm: false` holds as it is (no WebAssembly). Not built: the vm.Module
//! classes.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod arrow;
mod cached;
mod compile;
mod context;
mod function;
mod memory;
mod script;

use std::cell::Cell;
use std::rc::Rc;

use ep9_vm::{
    Args, Cx, ErrorKind, HostTable, IntrinsicId, JsObject, JsResult, Local, PropertyDescriptor,
    Throw, WellKnownSymbol,
};

pub(crate) use self::compile::refused_import;
use self::compile::{Compiled, Import};
use self::context::VmContext;
pub(crate) use self::function::quoted_units;
pub(crate) use self::memory::Contexts;
use super::buffer::check::old_kind;
use super::crypto::calls::{add, read, type_error};
use super::crypto::data::Data;
use super::errors::{self, validate};

/// The file that a stack names for the functions of the module.
const ENTRY_FILE: &str = "node:vm";

/// The most units that live at once (a forged or runaway count is a `RangeError`, never an
/// overflow of the id).
const MAX_UNITS: usize = 1 << 24;

/// The compiled scripts of `vm.Script` objects, by id. Rust data only (rule G-1).
#[derive(Default)]
pub(crate) struct Units {
    slots: Vec<Option<Rc<Compiled>>>,
    free: Vec<u32>,
}

impl Units {
    fn add(&mut self, unit: Rc<Compiled>) -> Option<u32> {
        if let Some(id) = self.free.pop()
            && let Some(slot) = self.slots.get_mut(id as usize)
        {
            *slot = Some(unit);
            return Some(id);
        }
        if self.slots.len() >= MAX_UNITS {
            return None;
        }
        let id = u32::try_from(self.slots.len()).ok()?;
        self.slots.push(Some(unit));
        Some(id)
    }

    fn get(&self, id: u32) -> Option<Rc<Compiled>> {
        self.slots.get(id as usize)?.clone()
    }

    fn remove(&mut self, id: u32) {
        if let Some(slot) = self.slots.get_mut(id as usize)
            && slot.take().is_some()
        {
            self.free.push(id);
        }
    }

    /// The number of live units (tests).
    #[cfg(test)]
    fn live(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }
}

// ---- the record ------------------------------------------------------------------------------------

/// The items of the record of the module. Those from `Contexts` on are made at their first use ([`kept`]).
#[derive(Clone, Copy)]
enum VmItem {
    /// The classes `ContextifyScript` and `Script`.
    Contextify,
    Script,
    /// Their methods, for [`Cx::own_is_as`].
    ContextifyRun,
    RunHere,
    RunIn,
    RunNew,
    /// The private name of the field of a Script.
    ScriptName,
    /// A Script with its URLs, for the form of the others.
    ScriptLike,
    /// node's symbols: `kParsingContext`, `kVmBreakFirstLineSymbol` and the two of `vm.constants`.
    ParsingContext,
    BreakFirstLine,
    NoContextify,
    MainLoader,
    /// `vm.constants`.
    Constants,
    /// The WeakMap: sandbox (or the global object of a context of `DONT_CONTEXTIFY`) -> its record.
    Contexts,
    /// The FinalizationRegistry that drops the units of the scripts.
    Registry,
    /// The WeakSet of the objects with arrow lines.
    Decorated,
    /// Two more `hostDefinedOptionId`s of node.
    NoCallback,
    MissingFlag,
}

const ITEMS: usize = VmItem::MissingFlag as usize + 1;

impl From<VmItem> for u64 {
    fn from(item: VmItem) -> u64 {
        item as u64
    }
}

/// An item that `make` gives at the first use.
fn kept<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    item: VmItem,
    make: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s>>,
) -> JsResult<Local<'s>> {
    let v = data.item(cx, item);
    if !v.is_undefined() {
        return Ok(v);
    }
    let v = make(cx)?;
    data.put(cx, item, v)?;
    Ok(v)
}

fn symbol<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<Local<'s>> {
    let name = cx.new_string(name)?;
    Ok(cx.new_symbol(name)?.into())
}

// ---- the exports -----------------------------------------------------------------------------------

/// Makes `node:vm`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, _k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let data = Data::new::<ITEMS>(cx);
    let name = cx.new_private_name("#script");
    data.put(cx, VmItem::ScriptName, name.value())?;
    let symbols = [
        (VmItem::ParsingContext, "script parsing context"),
        (VmItem::BreakFirstLine, "kVmBreakFirstLineSymbol"),
        (VmItem::NoContextify, "vm_context_no_contextify"),
        (VmItem::MainLoader, "vm_dynamic_import_main_context_default"),
    ];
    for (item, name) in symbols {
        let symbol = symbol(cx, name)?;
        data.put(cx, item, symbol)?;
    }
    let constants = cx.new_object_with_proto(Local::null());
    for (name, item) in [
        ("USE_MAIN_CONTEXT_DEFAULT_LOADER", VmItem::MainLoader),
        ("DONT_CONTEXTIFY", VmItem::NoContextify),
    ] {
        let symbol = data.item(cx, item);
        add(cx, constants, name, symbol)?;
    }
    cx.set_own_integrity(constants, true)?;
    data.put(cx, VmItem::Constants, constants)?;
    let contextify = cx.new_host_class(script::parent_table, data.value(), None)?;
    data.put(cx, VmItem::Contextify, contextify)?;
    let class = cx.new_host_class(script::script_table, data.value(), Some(contextify))?;
    data.put(cx, VmItem::Script, class)?;
    script::keep_methods(cx, data, [contextify, class])?;
    let exports = cx.new_object();
    cx.define_host_members(exports, exports_table, data.value())?;
    Ok(exports.into())
}

fn exports_table(t: &mut HostTable) {
    t.file(ENTRY_FILE);
    t.item("Script", VmItem::Script as u32).enumerable();
    macro_rules! functions {
        ($($name:literal, $length:literal, $f:path;)*) => {$(
            t.method($name, $length, $f).enumerable().constructs();
        )*};
    }
    functions! {
        "createContext", 0, create_context;
        "createScript", 2, script::create_script;
        "runInContext", 3, script::run_in_context;
        "runInNewContext", 3, script::run_in_new_context;
        "runInThisContext", 2, script::run_in_this_context;
        "isContext", 1, is_context;
        "compileFunction", 2, function::compile_function;
        "measureMemory", 0, memory::measure_memory;
    }
    t.item("constants", VmItem::Constants as u32).enumerable();
}

old_kind! {
    create_context => create_context_steps;
    is_context => is_context_steps;
}

/// An option value that asks for a feature that ep9_rt does not have: refused before any code runs, never dropped.
fn unsupported<'s>(cx: &mut Cx<'s>, name: &str, v: Local<'s>) -> Throw {
    errors::invalid_arg_value(cx, &name.into(), v, &"is not supported by ep9_rt".into())
}

// ---- contexts --------------------------------------------------------------------------------------

/// The context of `v` after the check of `isContext`: an object.
fn checked_find<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
) -> JsResult<Option<VmContext<'s>>> {
    validate::object(cx, v, "object".into(), validate::ALLOW_ARRAY)?;
    context::find(cx, data, v)
}

/// The global object of the context of `v`; `None` if it has none (`worker_threads.moveMessagePortToContext`).
pub(crate) fn global_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let vm = crate::node::get(cx, k, "node:vm")?;
    let f = cx.get_v(vm, "isContext")?;
    let Some(data) = Data::from(cx.closure_data(f)) else {
        return Ok(None);
    };
    match context::find(cx, data, v)? {
        Some(context) => Ok(Some(context.global(cx)?)),
        None => Ok(None),
    }
}

/// `isContext(object)`
fn is_context_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let context = checked_find(cx, data, args.get(0))?;
    Ok(Local::boolean(context.is_some()))
}

/// `createContext(contextObject, options)`
fn create_context_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    create(
        cx,
        data,
        args.get(0),
        ContextOptions::Object(args.get(1)),
        None,
    )
}

/// The options of `createContext`.
#[derive(Clone, Copy)]
enum ContextOptions<'s> {
    /// The argument of the program.
    Object(Local<'s>),
    /// `name`, `origin`, `codeGeneration` and `microtaskMode` of an object that [`context_options`] stands for.
    Values([Local<'s>; 4]),
}

/// `getContextOptions`: the options of `createContext` from those of `runInNewContext` (`contextName`,
/// `contextOrigin`, `contextCodeGeneration`, `microtaskMode`), in node's order.
fn context_options<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<ContextOptions<'s>> {
    if !cx.to_boolean(options) {
        let empty = cx.new_object();
        return Ok(ContextOptions::Object(empty.into()));
    }
    let name = read(cx, options, "contextName")?;
    let origin = read(cx, options, "contextOrigin")?;
    let microtasks = read(cx, options, "microtaskMode")?;
    let mut code_generation = Local::undefined();
    if !name.is_undefined() {
        validate::string(cx, name, "options.contextName".into())?;
    }
    if !origin.is_undefined() {
        validate::string(cx, origin, "options.contextOrigin".into())?;
    }
    const GENERATION: &str = "contextCodeGeneration";
    if !read(cx, options, GENERATION)?.is_undefined() {
        let v = read(cx, options, GENERATION)?;
        validate::object(cx, v, "options.contextCodeGeneration".into(), 0)?;
        let v = read(cx, options, GENERATION)?;
        let strings = read(cx, v, "strings")?;
        let wasm = read(cx, v, "wasm")?;
        if !strings.is_undefined() {
            let name = "options.contextCodeGeneration.strings";
            validate::boolean(cx, strings, name.into())?;
        }
        if !wasm.is_undefined() {
            validate::boolean(cx, wasm, "options.contextCodeGeneration.wasm".into())?;
        }
        let both = cx.new_object();
        add(cx, both, "strings", strings)?;
        add(cx, both, "wasm", wasm)?;
        code_generation = both.into();
    }
    if !read(cx, options, "microtaskMode")?.is_undefined() {
        let v = read(cx, options, "microtaskMode")?;
        validate::string(cx, v, "options.microtaskMode".into())?;
    }
    Ok(ContextOptions::Values([
        name,
        origin,
        code_generation,
        microtasks,
    ]))
}

/// `createContext(object, getContextOptions(options))` for `runInNewContext`: reads `options` in node's order
/// before validating `object`, while rejecting re-entrant `createContext(object)` triggered by an option getter
/// on a fresh sandbox.
fn create_with_context_options<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    object: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let was_context = !object.is_same_bits(&data.item(cx, VmItem::NoContextify))
        && !object.is_undefined()
        && context::find(cx, data, object)?.is_some();
    let of_context = context_options(cx, options)?;
    create(cx, data, object, of_context, Some(was_context))
}

/// The steps of `createContext`. An object that was already a context comes back at once, and no option is read;
/// one that became a context re-entrantly while reading options throws `TypeError` instead of dropping the outer
/// `codeGeneration` policy.
fn create<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    object: Local<'s>,
    options: ContextOptions<'s>,
    already_context: Option<bool>,
) -> JsResult<Local<'s>> {
    let sandbox = if object.is_same_bits(&data.item(cx, VmItem::NoContextify)) {
        None
    } else if object.is_undefined() {
        Some(cx.new_object())
    } else {
        if checked_find(cx, data, object)?.is_some() {
            if already_context == Some(false) {
                return Err(type_error(
                    cx,
                    "The contextObject was already contextified during options validation",
                ));
            }
            return Ok(object);
        }
        object.as_object()
    };
    let options = match options {
        ContextOptions::Object(options) => options,
        ContextOptions::Values(values) => {
            let options = cx.new_object();
            let names = ["name", "origin", "codeGeneration", "microtaskMode"];
            for (name, v) in names.into_iter().zip(values) {
                add(cx, options, name, v)?;
            }
            options.into()
        }
    };
    let options = checked_options(cx, data, options)?;
    if let Some(s) = sandbox
        && context::find(cx, data, s.into())?.is_some()
    {
        return Err(type_error(
            cx,
            "The contextObject was already contextified during options validation",
        ));
    }
    Ok(context::make(cx, data, sandbox, options)?.into())
}

/// What a new context does.
#[derive(Clone, Copy)]
struct NewContext {
    /// `codeGeneration.strings`.
    strings: bool,
}

/// The checks of the options of `createContext`. `wasm: false` holds: there is no WebAssembly.
fn checked_options<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    options: Local<'s>,
) -> JsResult<NewContext> {
    if options.is_undefined() {
        return Ok(NewContext { strings: true });
    }
    validate::object(cx, options, "options".into(), 0)?;
    let name = read(cx, options, "name")?;
    let origin = read(cx, options, "origin")?;
    let code_generation = read(cx, options, "codeGeneration")?;
    let microtasks = read(cx, options, "microtaskMode")?;
    let import = read(cx, options, "importModuleDynamically")?;
    if !name.is_undefined() {
        validate::string(cx, name, "options.name".into())?;
    }
    if !origin.is_undefined() {
        validate::string(cx, origin, "options.origin".into())?;
    }
    let mut strings = Local::undefined();
    if !code_generation.is_undefined() {
        validate::object(cx, code_generation, "options.codeGeneration".into(), 0)?;
        strings = read(cx, code_generation, "strings")?;
        let wasm = read(cx, code_generation, "wasm")?;
        if !strings.is_undefined() {
            validate::boolean(cx, strings, "options.codeGeneration.strings".into())?;
        }
        if !wasm.is_undefined() {
            validate::boolean(cx, wasm, "options.codeGeneration.wasm".into())?;
        }
    }
    if !microtasks.is_undefined() {
        let after = cx.new_string("afterEvaluate")?;
        let allowed = cx.create_array_from_list(&[after.into(), Local::undefined()])?;
        validate::one_of(cx, microtasks, "options.microtaskMode".into(), allowed)?;
    }
    Import::of(cx, data, import)?;
    if !microtasks.is_undefined() {
        return Err(unsupported(cx, "options.microtaskMode", microtasks));
    }
    Ok(NewContext {
        strings: strings.as_bool() != Some(false),
    })
}

// ---- code from strings ----------------------------------------------------------------------------

/// V8's message of the EvalError for code from a string in a realm that allows none.
const NO_STRINGS: &str = "Code generation from strings disallowed for this context";

/// The mark of a realm that allows no code from strings: an own property of an object that each
/// realm has and that no JS code gets (as the second place of `K`, `keep.rs`). So the mark lives
/// as long as the realm, and Rust holds no JS value (rule G-1).
const MARKED: IntrinsicId = IntrinsicId::AsyncFromSyncIteratorPrototype;
const MARK: WellKnownSymbol = WellKnownSymbol::TO_PRIMITIVE;

thread_local! {
    /// True once a context of this thread had a [`MARK`]: until then the hook reads no realm.
    static MARKS: Cell<bool> = const { Cell::new(false) };
}

/// `codeGeneration.strings: false` for the current realm, whose global object is `g`: the
/// [`MARK`] that [`compile_strings`] reads, and an `eval` that always throws. ECMA-262 returns
/// `eval(7)` before it asks the host (PerformEval step 2); node refuses each value there. A
/// direct eval calls this function too, because it is not `%eval%`.
fn refuse_strings<'s>(cx: &mut Cx<'s>, g: Local<'s, JsObject>) -> JsResult<()> {
    MARKS.set(true);
    let marked = cx.intrinsic(MARKED);
    let mark = cx.well_known_symbol(MARK);
    let yes = PropertyDescriptor::data(Local::boolean(true), false, false, false);
    cx.define_property_or_throw(marked, mark, yes)?;
    let eval = cx.new_builtin_closure(refused_eval, "eval", 1, Local::undefined());
    let eval = PropertyDescriptor::data(eval.into(), true, false, true);
    cx.define_property_or_throw(g, "eval", eval)
}

/// `eval` of a context with `codeGeneration.strings: false`.
fn refused_eval<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_error(ErrorKind::EvalError, NO_STRINGS))
}

/// HostEnsureCanCompileStrings (sec-hostensurecancompilestrings) of a runtime: an EvalError of the
/// callee realm if that realm has the [`MARK`] (the `Function` constructors, and `%eval%` where
/// code still reaches it). A source map that the text names is kept, if they are on.
pub(crate) fn compile_strings(
    cx: &mut Cx<'_>,
    _parameters: &[String],
    body: &str,
    _direct: bool,
) -> JsResult<()> {
    if MARKS.get() {
        let marked = cx.intrinsic(MARKED);
        let mark = cx.well_known_symbol(MARK);
        if cx.get_own_property(marked, mark)?.is_some() {
            return Err(cx.throw_error(ErrorKind::EvalError, NO_STRINGS));
        }
    }
    match crate::state::current() {
        Some(shared) if shared.source_maps.is_on() => {
            super::source_map::cache::generated(cx, &shared, body)
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex, PoisonError};

    use crate::{ClockKind, Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

    /// R32 4.4: the unit cache pins no realm. A context runs a Script, a runInContext script
    /// and a compileFunction function twice each (so the cache keeps their 3 units); after the
    /// program drops the context and collects, the context's global is gone (a WeakRef) while
    /// the cache still holds the 3 units. The freed line is checked in release builds only: a
    /// debug ep9rt keeps any WeakRef target across `gc()` (M: a plain `{}` made in a timer, with
    /// no node:vm; the heap also scans the native stack, and debug frames are larger: G).
    #[test]
    fn a_context_realm_is_freed_while_the_cache_holds_its_units() {
        let code = "const vm = require('node:vm');\n\
            const src = 'var a = [1, 2, 3].map((x) => x * 2); function f(o) { return o.k + a.length; } f({ k: 1 }) + f({ k: 2 });';\n\
            let wr;\n\
            (function () {\n\
              const ctx = vm.createContext({ s: 1 });\n\
              const out = [];\n\
              for (let i = 0; i < 2; i++) {\n\
                out.push(new vm.Script(src, { filename: 'held.js' }).runInContext(ctx));\n\
                out.push(vm.runInContext(src, ctx, { filename: 'held2.js' }));\n\
                out.push(vm.compileFunction('return s + 1', [], { parsingContext: ctx })());\n\
              }\n\
              print(out.join());\n\
              wr = new WeakRef(vm.runInContext('globalThis', ctx));\n\
            })();\n\
            setTimeout(() => { gc(); setTimeout(() => { gc(); print('freed', wr.deref() === undefined); }, 1); }, 1);\n";
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let joined = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut rt = Runtime::new(opts).ok()?;
                let status = rt.run_main();
                let kept = rt.shared().loader.borrow().unit_cache().len();
                Some((status, kept))
            })
            .ok()
            .and_then(|t| t.join().ok())
            .flatten();
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        assert_eq!(joined, Some((0, 3)), "{out}");
        let (runs, freed) = out.split_once('\n').unwrap_or((&out, ""));
        assert_eq!(runs, "9,9,2,9,9,2");
        if !cfg!(debug_assertions) {
            assert_eq!(freed, "freed true\n");
        }
    }

    #[test]
    fn unit_ids_are_reused_after_a_release() {
        let sloppy = ep9_frontend::Strictness::Sloppy;
        let compiled = ep9_frontend::compile_script_with_completion("1", sloppy);
        assert!(compiled.is_ok(), "{:?}", compiled.as_ref().err());
        let Ok(unit) = compiled else { return };
        let one = |filename: &str| {
            Rc::new(Compiled {
                unit: unit.clone(),
                place: script::place_of(filename.into(), 0, 0),
                import: Import::Main,
            })
        };
        let mut u = Units::default();
        let a = u.add(one("a"));
        let b = u.add(one("b"));
        assert_eq!((a, b), (Some(0), Some(1)));
        u.remove(0);
        u.remove(0);
        assert_eq!(u.live(), 1);
        assert!(u.get(0).is_none());
        assert_eq!(u.add(one("c")), Some(0));
        assert_eq!(
            u.get(0).map(|c| c.place.file().to_owned()).as_deref(),
            Some("c")
        );
        assert!(u.get(7).is_none());
        u.remove(7);
        assert_eq!(u.live(), 2);
    }

    /// FASTDIFF: `Error.prepareStackTrace` (cold error registry), `node:vm`, `CallSite` and `SourceMap` give the
    /// same output with the fast paths of the engine (`Cx::set_human_fast_paths`) on or off.
    #[test]
    fn fast_paths_off_gives_the_same_results() {
        let code = "const out = [];\n\
            out.push(Error.prepareStackTrace(new Error('cold'), []));\n\
            out.push(Error.prepareStackTrace(new Error('cold'), ['a', 'b']));\n\
            const vm = require('node:vm');\n\
            const { SourceMap } = require('node:module');\n\
            const s = { a: 1, b: 2 };\n\
            const c = vm.createContext(s);\n\
            out.push(vm.runInContext('var x = a + b; x', c), s.x);\n\
            s.a = 10; delete s.b; s.c = 5;\n\
            out.push(vm.runInContext('a + c + x', c));\n\
            const orig = Error.prepareStackTrace;\n\
            let mSite, cSite;\n\
            Error.prepareStackTrace = (e, l) => { mSite = l[0]; return l.length; };\n\
            out.push(new Error('m').stack > 0, mSite.getLineNumber() > 0);\n\
            Error.prepareStackTrace = (e, l) => { cSite = l[0]; return l.length; };\n\
            out.push(vm.runInContext('new Error(\"c\").stack', c) > 0);\n\
            Error.prepareStackTrace = orig;\n\
            out.push(Object.getPrototypeOf(mSite).getFileName.call(cSite));\n\
            const sm = new SourceMap({ version: 3, sources: ['a.js'], names: ['n'], mappings: 'AAAAA' }, { lineLengths: [3] });\n\
            const sm2 = new SourceMap({ sections: [{ offset: { line: '0', column: 0 }, map: { sources: ['b.js'], names: [], mappings: 'AAAA' } }] });\n\
            out.push(sm.findOrigin(1, 1).fileName, sm.lineLengths.join(), sm2.findEntry(0, 0).originalSource);\n\
            print(out.join('|'));\n";
        let run = |on: bool| -> (u8, String) {
            let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
            let opts = RuntimeOptions {
                entry: Entry::Eval {
                    code: code.to_string(),
                    kind: EntryKind::Auto,
                },
                stdio: Stdio::Capture(Arc::clone(&buf)),
                clock: ClockKind::Test,
                ..RuntimeOptions::default()
            };
            let status = std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn(move || {
                    let mut rt = Runtime::new(opts).ok()?;
                    let _ = rt.isolate().with_cx(|cx| {
                        cx.set_human_fast_paths(on);
                        Ok(())
                    });
                    Some(rt.run_main())
                })
                .ok()
                .and_then(|t| t.join().ok())
                .flatten()
                .unwrap_or(u8::MAX);
            let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
                .into_owned();
            (status, out)
        };
        let (s_on, out_on) = run(true);
        let (s_off, out_off) = run(false);
        assert_eq!(s_on, 0, "{out_on}");
        assert_eq!(s_off, 0, "{out_off}");
        assert_eq!(out_on, out_off);
    }

    /// Re-entrant `createContext` inside an options getter must never silently discard `codeGeneration.strings: false`
    /// or overwrite an inner context across `createContext`, `vm.runInNewContext`, and `Script.prototype.runInNewContext`,
    /// while an already-contextified object still reuses the existing context.
    #[test]
    fn reentrant_create_context_is_refused() {
        let code = "const vm = require('node:vm');\n\
            const out = [];\n\
            const evalCheck = (s) => { try { return vm.runInContext('eval(\"1+1\")', s); } catch (e) { return e.name; } };\n\
            // 1. vm.createContext: outer strings:false vs inner default, inner strings:false vs outer default, pre-existing reuse.\n\
            const s1 = {};\n\
            try {\n\
              vm.createContext(s1, { get codeGeneration() { vm.createContext(s1); return { strings: false }; } });\n\
              out.push('no-throw-1');\n\
            } catch (e) { out.push(e.name); }\n\
            out.push(vm.isContext(s1), evalCheck(s1));\n\
            const s2 = {};\n\
            try {\n\
              vm.createContext(s2, { get name() { vm.createContext(s2, { codeGeneration: { strings: false } }); return 'n'; } });\n\
              out.push('no-throw-2');\n\
            } catch (e) { out.push(e.name); }\n\
            out.push(evalCheck(s2));\n\
            let reads = 0;\n\
            out.push(vm.createContext(s2, { get codeGeneration() { reads++; return {}; } }) === s2, reads);\n\
            // 2. vm.runInNewContext: outer strings:false vs inner default, inner strings:false vs outer default, pre-existing reuse.\n\
            const s3 = {};\n\
            try {\n\
              vm.runInNewContext('eval(\"1+1\")', s3, { get contextCodeGeneration() { vm.createContext(s3); return { strings: false }; } });\n\
              out.push('no-throw-3');\n\
            } catch (e) { out.push(e.name); }\n\
            out.push(vm.isContext(s3), evalCheck(s3));\n\
            const s4 = {};\n\
            try {\n\
              vm.runInNewContext('eval(\"1+1\")', s4, { get contextName() { vm.createContext(s4, { codeGeneration: { strings: false } }); return 'n'; } });\n\
              out.push('no-throw-4');\n\
            } catch (e) { out.push(e.name); }\n\
            out.push(evalCheck(s4));\n\
            out.push(vm.runInNewContext('1 + 2', s4, { contextCodeGeneration: { strings: true } }));\n\
            // 3. Script.prototype.runInNewContext: same three cases.\n\
            const script = new vm.Script('eval(\"1+1\")');\n\
            const s5 = {};\n\
            try {\n\
              script.runInNewContext(s5, { get contextCodeGeneration() { vm.createContext(s5); return { strings: false }; } });\n\
              out.push('no-throw-5');\n\
            } catch (e) { out.push(e.name); }\n\
            out.push(vm.isContext(s5), evalCheck(s5));\n\
            const s6 = {};\n\
            try {\n\
              script.runInNewContext(s6, { get contextName() { vm.createContext(s6, { codeGeneration: { strings: false } }); return 'n'; } });\n\
              out.push('no-throw-6');\n\
            } catch (e) { out.push(e.name); }\n\
            out.push(evalCheck(s6));\n\
            out.push(new vm.Script('3 + 4').runInNewContext(s6, { contextCodeGeneration: { strings: true } }));\n\
            print(out.join('|'));\n";
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            clock: ClockKind::Test,
            ..RuntimeOptions::default()
        };
        let status = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let mut rt = Runtime::new(opts).ok()?;
                Some(rt.run_main())
            })
            .ok()
            .and_then(|t| t.join().ok())
            .flatten();
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        assert_eq!(status, Some(0), "{out}");
        assert_eq!(
            out,
            "TypeError|true|2|TypeError|EvalError|true|0|\
             TypeError|true|2|TypeError|EvalError|3|\
             TypeError|true|2|TypeError|EvalError|7\n"
        );
    }
}
