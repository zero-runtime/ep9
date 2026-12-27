//! `node:vm` (map M4 W8; lane L5 design section 8 "later: vm"): the Rust half. A context is a
//! realm of the isolate (`Cx::create_realm`, H22-Q3); a script runs in it through
//! `Cx::with_realm`. `lib/vm.js` holds the API (`Script`, `createContext`, the `runIn*`
//! functions, `compileFunction`), node's argument checks and the sandbox sync.
//!
//! ```text
//!  n.makeContext(strings)           a new realm with a no-op console (V8's form) ─► its global;
//!                                   strings false: no code from strings in it ([`compile_strings`])
//!  n.compile(src, file, g, out, line, column)
//!                                   compile ─► an id in Shared::vm (the unit table); line and
//!                                   column: the offsets of the script (in the cache key only:
//!                                   lib/vm.js puts them into src)
//!  n.run(id, g, imp)                the unit of id, run in the realm of global g (or the main
//!                                   one), with the import() policy imp ('main', 'flag' or
//!                                   'missing'; undefined: none) of the script
//!  n.evaluate(src, file, g, out, params, body, line, column)
//!                                   compile, then run at once (no table entry); with params and
//!                                   body (strings: compileFunction), the body check runs between
//!                                   the two
//!  n.release(id)                    drops the unit (a FinalizationRegistry of lib/vm.js calls it)
//!  n.isProxy(v)                     true for a Proxy (lib/vm.js keeps no snapshot of the sync
//!                                   of a Proxy sandbox: its traps run at each read)
//!  a SyntaxError: made in the realm of g; out = [line, column, width] (1-based line and UTF-16
//!                 column of the source given, the width of the error span on that line)
//! ```
//!
//! The import() policy (Codex rt-vm finding 3; M, node 24.22.1): while a script runs, a nested
//! 3-hook module host (`Cx::with_module_text_host`, H40 rule 10) rejects the import() calls whose
//! referrer is the script's file with node's text and code ('missing':
//! ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING; 'flag', a function: node 24 without
//! `--experimental-vm-modules`, ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG). Any other referrer
//! (the main program's code that the script calls), and every import() of 'main', goes to the
//! ep9_rt loader, as in the turn's host. An import() that runs after the script returns (a
//! function of the script called later, a job, a timer) is in the turn's host: the ep9_rt
//! loader (G: the VM keeps no host data per script, so the policy cannot follow the code;
//! route RT-VM-IMPORT, ep9_vm). The check is by the referrer's file name only: with a vm file
//! name that is also the name of a module of the program (`filename: __filename` in a CommonJS
//! module), the import() calls of that module are refused too while the script runs (G).
//!
//! Each compile goes through the unit cache of the runtime (`module/units.rs`, route
//! RT-VM-UNIT-CACHE): the key is the kind (a script, or a compileFunction wrapper whose body
//! passed the body check), the file name, the offsets and the text; the import() policy and the
//! global are not in it (they act at the run). A repeated source is compiled at most twice
//! (the second compile keeps the unit); each run still loads a copy of the unit (route
//! VM-UNIT-SHARE, ep9_vm).
//!
//! The units are Rust data by id (rule G-8); no JS value is in Rust memory (rule G-1). A unit
//! runs as a sloppy script whose result is its completion value
//! (`compile_script_with_completion`). The VM keeps each unit it runs until the isolate drops
//! (`Runtime::units` only grows; the RT-S2 Codex finding F1 and Codex rt-vm finding 5, route
//! RT-UNIT-FREE, ep9_vm): each run of one `vm.Script` adds a unit.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::Cell;
use std::rc::Rc;

use ep9_bytecode::{FunctionCtorKind, VerifiedUnit};
use ep9_frontend::{CodegenError, CompileError, CompileOptions, Strictness};
use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, IntrinsicId, JsObject, JsResult, Local, PropertyDescriptor, Throw,
    WellKnownSymbol,
};

use super::{object_of, run_lib, shared};
use crate::load::{self, Compile};
use crate::module::units::{self, UnitKey, UnitKind};
use crate::module::{Hooks, ResolveError, named_token};

/// The most units that live at once (a forged or runaway count is a `RangeError`, never an
/// overflow of the id).
const MAX_UNITS: usize = 1 << 24;

/// The code and the text of the import() rejection with no `importModuleDynamically` (node's).
const IMPORT_MISSING: (&str, &str) = (
    "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING",
    "A dynamic import callback was not specified.",
);

/// The same with a function as `importModuleDynamically` (node 24
/// without `--experimental-vm-modules`; ep9_rt never calls the function).
const IMPORT_FLAG: (&str, &str) = (
    "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING_FLAG",
    "A dynamic import callback was invoked without --experimental-vm-modules",
);

/// The message of `compile_function_ctor` when the body text closes the function early, and
/// V8's message for the same body (the token that closes a body is always `}`).
const EARLY_CLOSE: (&str, &str) = (
    "the Function body text closes the function early",
    "Unexpected token '}'",
);

/// The methods of the console of a new context. A V8 context has a `console` whose methods do
/// nothing when no inspector is attached (M: node 24 prints nothing for
/// `vm.runInNewContext('console.log(1)')`; the e2e program `vm/new_context_console.js`).
const CONSOLE: &[&str] = &[
    "debug",
    "error",
    "info",
    "log",
    "warn",
    "dir",
    "dirxml",
    "table",
    "trace",
    "group",
    "groupCollapsed",
    "groupEnd",
    "clear",
    "count",
    "countReset",
    "assert",
    "profile",
    "profileEnd",
    "time",
    "timeLog",
    "timeEnd",
    "timeStamp",
    "context",
];

/// The compiled scripts of `vm.Script` objects, by id. Rust data only (rule G-1).
#[derive(Default)]
pub(crate) struct Units {
    slots: Vec<Option<(VerifiedUnit, String)>>,
    free: Vec<u32>,
}

impl Units {
    fn add(&mut self, unit: VerifiedUnit, file: String) -> Option<u32> {
        if let Some(id) = self.free.pop()
            && let Some(slot) = self.slots.get_mut(id as usize)
        {
            *slot = Some((unit, file));
            return Some(id);
        }
        if self.slots.len() >= MAX_UNITS {
            return None;
        }
        let id = u32::try_from(self.slots.len()).ok()?;
        self.slots.push(Some((unit, file)));
        Some(id)
    }

    fn get(&self, id: u32) -> Option<(VerifiedUnit, String)> {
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

/// `n.place(e)`: `[file, line, column]` of the first frame of the error `e`, `null` if that frame is in no
/// file, undefined if `e` has no frames or its `stack` was read.
fn place<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(e) = args.get(0).as_object() else {
        return Ok(Local::undefined());
    };
    let (frames, count) = cx.stack_frames(e);
    if count == 0 {
        return Ok(Local::undefined());
    }
    let Some(frame) = cx.stack_frame(frames, 0) else {
        return Ok(Local::undefined());
    };
    let (Some(file), Some((line, column))) = (frame.file_name(cx), frame.line_column(cx)) else {
        return Ok(Local::null());
    };
    let list = cx.new_array();
    let file = cx.new_string(&file)?;
    let parts = [
        file.into(),
        Local::number(line.into()),
        Local::number(column.into()),
    ];
    for (i, part) in parts.into_iter().enumerate() {
        cx.create_data_property_index_or_throw(list, i as u64, part)?;
    }
    Ok(list.into())
}

/// Makes `node:vm`: the host functions, then `lib/vm.js` with them.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 8] = [
        ("errors", 0, super::event_target::host_errors),
        ("place", 1, place),
        ("makeContext", 1, make_context),
        ("compile", 6, compile),
        ("run", 3, run),
        ("evaluate", 8, evaluate),
        ("release", 1, release),
        ("isProxy", 1, is_proxy),
    ];
    let n = object_of(cx, &table, k.into())?;
    let f = run_lib(cx, "node:vm", include_str!("lib/vm.js"))?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// A host function that does nothing (the console methods of a new context).
fn noop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `n.makeContext(strings)`: a new realm (all builtin tables) with V8's no-op `console` (writable,
/// not enumerable, configurable) and the stack trace API of the realm (`stack.rs`: its own
/// `Error.captureStackTrace` and `Error.stackTraceLimit`; no `Error.prepareStackTrace`, as in
/// node); gives its global object. `strings` false: `codeGeneration.strings: false`
/// ([`refuse_strings`]).
fn make_context<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let refuse = args.get(0).as_bool() == Some(false);
    let k = crate::keep::of_global(cx)?;
    let main = super::stack::Main::of(cx)?;
    let g = cx.create_realm()?;
    cx.with_realm(g, |cx| {
        crate::keep::hide(cx, k)?;
        super::stack::install(cx, Some(main))?;
        let console = cx.new_object();
        for name in CONSOLE {
            let f = cx.new_builtin_closure(noop, name, 0, Local::undefined());
            cx.create_data_property_or_throw(console, *name, f)?;
        }
        if refuse {
            refuse_strings(cx, g)?;
        }
        cx.define_property_or_throw(
            g,
            "console",
            PropertyDescriptor::data(console.into(), true, false, true),
        )
    })?;
    Ok(g.into())
}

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
/// code still reaches it).
pub(crate) fn compile_strings(
    cx: &mut Cx<'_>,
    _parameters: &[String],
    _body: &str,
    _direct: bool,
) -> JsResult<()> {
    if !MARKS.get() {
        return Ok(());
    }
    let marked = cx.intrinsic(MARKED);
    let mark = cx.well_known_symbol(MARK);
    match cx.get_own_property(marked, mark)? {
        None => Ok(()),
        Some(_) => Err(cx.throw_error(ErrorKind::EvalError, NO_STRINGS)),
    }
}

/// The global object argument `v` of a host function: an object, or undefined for the main
/// realm. `Cx::with_realm` throws a `TypeError` for an object that is not a realm's global.
fn realm_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
    if v.is_undefined() {
        return Ok(None);
    }
    match v.as_object() {
        Some(o) => Ok(Some(o)),
        None => Err(cx.throw_type_error("ep9_rt vm: the context global is not an object")),
    }
}

/// A string argument of the internal API (lib/vm.js checks the user's values first).
fn text_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>, what: &str) -> JsResult<String> {
    match v.as_string() {
        Some(s) => cx.to_rust_string(s),
        None => Err(cx.throw_type_error(&format!("ep9_rt vm: {what} is not a string"))),
    }
}

/// The unit id argument: an integer in `0..2^32`.
fn id_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<u32> {
    match v.as_number() {
        Some(n) if n >= 0.0 && n <= f64::from(u32::MAX) && n.fract() == 0.0 => Ok(n as u32),
        _ => Err(cx.throw_type_error("ep9_rt vm: not a script id")),
    }
}

/// An offset argument of the internal API: an int32, else 0 (lib/vm.js checks the user's value).
fn offset_arg(v: Local<'_>) -> i32 {
    match v.as_number() {
        Some(n) if n.fract() == 0.0 && n >= f64::from(i32::MIN) && n <= f64::from(i32::MAX) => {
            n as i32
        }
        _ => 0,
    }
}

/// Runs `f` in the realm of `global` (the main realm for `None`).
fn in_realm<'s, R>(
    cx: &mut Cx<'s>,
    global: Option<Local<'s, JsObject>>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<R> {
    match global {
        Some(g) => cx.with_realm(g, f),
        None => f(cx),
    }
}

/// The UTF-16 width of the bytes `start..end` of `source` up to the end of their line (the `^`
/// marks under a SyntaxError): at least 1, but 0 at the end of the source (V8 marks nothing for
/// an error at the end of the input; M, node 26: an empty mark line for
/// `vm.compileFunction('return (')`).
fn span_width(source: &str, start: u32, end: u32) -> u32 {
    let (s, e) = (start as usize, end as usize);
    if s >= source.len() {
        return 0;
    }
    let text = source.get(s..e.max(s)).unwrap_or("");
    let line = text
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or("");
    let w: usize = line.chars().map(char::len_utf16).sum();
    u32::try_from(w.max(1)).unwrap_or(1)
}

/// Compiles `source` (a sloppy script with its completion value). A compile failure throws in
/// the realm of `global`, with the texts of `module/cjs.rs`: a `SyntaxError` with node's message
/// only and `out = [line, column, width]` (lib/vm.js adds node's arrow lines), a `SyntaxError`
/// for a construct that BytecodeGen v0 does not support, a `RangeError` for a limit.
fn compile_in<'s>(
    cx: &mut Cx<'s>,
    source: &str,
    file: &str,
    global: Option<Local<'s, JsObject>>,
    out: Local<'s>,
) -> JsResult<VerifiedUnit> {
    load::count(Compile::Text);
    let e = match ep9_frontend::compile_script_with_completion(source, Strictness::Sloppy) {
        Ok(u) => return Ok(u),
        Err(e) => e,
    };
    let t: Throw = in_realm(cx, global, |cx| {
        Ok(match &e {
            CodegenError::Compile(CompileError::Syntax(errors)) => {
                let first = errors.first();
                if let (Some(o), Some(p), Some(span)) =
                    (out.as_object(), first.position, first.span)
                {
                    let (column, width) = named_token(source, p.line, p.column, &first.message)
                        .unwrap_or_else(|| (p.column, span_width(source, span.start, span.end)));
                    cx.set_index(o, 0, Local::number(f64::from(p.line)), true)?;
                    cx.set_index(o, 1, Local::number(f64::from(column)), true)?;
                    cx.set_index(o, 2, Local::number(f64::from(width)), true)?;
                }
                cx.throw_error(ErrorKind::SyntaxError, &first.message)
            }
            CodegenError::Compile(CompileError::Range(r)) => cx.throw_range_error(&r.message),
            CodegenError::Unsupported(u) => {
                let (line, column) = (u.position.line, u.position.column);
                let msg = format!(
                    "{file}:{line}:{column}: ep9 BytecodeGen v0 does not support {} yet",
                    u.feature
                );
                cx.throw_error(ErrorKind::SyntaxError, &msg)
            }
            CodegenError::Limit(m) => cx.throw_range_error(&format!("{file}: {m}")),
            CodegenError::Internal(m) => cx.throw_error(
                ErrorKind::Error,
                &format!("{file}: internal BytecodeGen error: {m}"),
            ),
        })
    })?;
    Err(t)
}

/// What import() does in a script's code while the script runs (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Import {
    /// `constants.USE_MAIN_CONTEXT_DEFAULT_LOADER`: the ep9_rt loader.
    Main,
    /// A function: rejected ([`IMPORT_FLAG`]).
    Flag,
    /// No option: rejected ([`IMPORT_MISSING`]).
    Missing,
}

/// The policy argument of `n.run`: undefined (no host of its own: vm's own code), or the
/// text of lib/vm.js `importPolicy`.
fn import_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Import>> {
    if v.is_undefined() {
        return Ok(None);
    }
    Ok(Some(match text_arg(cx, v, "the import policy")?.as_str() {
        "main" => Import::Main,
        "flag" => Import::Flag,
        _ => Import::Missing,
    }))
}

/// Runs `f` in a nested 3-hook module host: the hooks of the turn (the ep9_rt loader), but an
/// import() whose referrer is `file` is rejected unless `policy` is [`Import::Main`].
fn with_import<'s, R>(
    cx: &mut Cx<'s>,
    policy: Import,
    file: &str,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<R> {
    let hooks = Hooks::new(Rc::clone(&shared(cx)?.loader));
    let refuse = match policy {
        Import::Main => None,
        Import::Flag => Some(IMPORT_FLAG),
        Import::Missing => Some(IMPORT_MISSING),
    };
    let mut resolve = |r: &str, s: &str| match refuse {
        Some((code, text)) if r == file => {
            Err(hooks.fail(ResolveError::new(code, text.to_string())))
        }
        _ => hooks.resolve(r, s),
    };
    let mut load = |n: &str| hooks.load(n);
    let mut text = |n: &str, t: &str| hooks.text(n, t);
    // The hooks of the program do not run for an import that is refused (`custom::import_hook`).
    let rt = shared(cx)?;
    let before = rt.refused.replace(refuse.map(|_| file.to_string()));
    let r = cx.with_module_text_host(&mut resolve, &mut load, &mut text, f);
    rt.refused.replace(before);
    r
}

/// Runs `unit` as the script `file` in the realm of `global`, in the import() host of
/// `policy` (none: the host that is set). `head`: the characters of a wrapper at the start of the text.
fn run_in<'s>(
    cx: &mut Cx<'s>,
    unit: VerifiedUnit,
    file: &str,
    global: Option<Local<'s, JsObject>>,
    policy: Option<Import>,
    head: u32,
) -> JsResult<Local<'s>> {
    // A script can call vm again (a host function that recurses).
    cx.check_native_stack()?;
    match policy {
        None => in_realm(cx, global, |cx| cx.run_script_in_wrapper(unit, file, head)),
        Some(p) => with_import(cx, p, file, |cx| {
            in_realm(cx, global, |cx| cx.run_script_in_wrapper(unit, file, head))
        }),
    }
}

/// compileFunction's body check: the message of the SyntaxError for the body `body` with the
/// parameter text `params`, or `None`. The wrapper script of lib/vm.js runs at once, so a body
/// that closes the wrapper's function early would run code at compile time; node parses the
/// body alone. `compile_function_ctor` (the `Function` constructor's frontend, as `hooks.rs`
/// calls it) parses the body alone in its own wrapper and checks that it ends there. Only a
/// SyntaxError counts: the lib/vm.js wrapper with the same text compiled, so another result (a
/// construct that BytecodeGen v0 does not build, a limit) says nothing about the body's end.
fn body_check(params: &str, body: &str) -> Option<String> {
    load::count(Compile::Text);
    match ep9_frontend::compile_function_ctor(
        FunctionCtorKind::Normal,
        params,
        body,
        CompileOptions::default(),
    ) {
        Err(CodegenError::Compile(CompileError::Syntax(errors))) => {
            let message = &errors.first().message;
            Some(if message == EARLY_CLOSE.0 {
                EARLY_CLOSE.1.to_string()
            } else {
                message.clone()
            })
        }
        _ => None,
    }
}

/// `n.compile(source, filename, global, out, line, column)`: the id of the compiled unit (from
/// the unit cache, or compiled now and kept there).
fn compile<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let source = text_arg(cx, args.get(0), "the source")?;
    let file = text_arg(cx, args.get(1), "the file name")?;
    let global = realm_arg(cx, args.get(2))?;
    let key = UnitKey {
        kind: UnitKind::Script,
        file: &file,
        line: offset_arg(args.get(4)),
        column: offset_arg(args.get(5)),
        text: &source,
    };
    let rt = shared(cx)?;
    let out = args.get(3);
    let unit = units::compile_cached(&rt.loader, &key, || {
        compile_in(cx, &source, &file, global, out)
    })?;
    let id = rt.vm.borrow_mut().add(unit, file);
    match id {
        Some(id) => Ok(Local::number(f64::from(id))),
        None => Err(cx.throw_range_error(&format!(
            "ep9_rt vm: more than {MAX_UNITS} vm.Script objects are alive"
        ))),
    }
}

/// `n.run(id, global, imp)`: the completion value of the unit `id`, run in the realm of
/// `global` with the import() policy `imp`.
fn run<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = id_arg(cx, args.get(0))?;
    let global = realm_arg(cx, args.get(1))?;
    let policy = import_arg(cx, args.get(2))?;
    let rt = shared(cx)?;
    // The borrow ends here: the script can make or run other scripts (rule G-5).
    let entry = rt.vm.borrow().get(id);
    let Some((unit, file)) = entry else {
        return Err(cx.throw_type_error("ep9_rt vm: the script was released"));
    };
    run_in(cx, unit, &file, global, policy, 0)
}

/// `n.evaluate(source, filename, global, out, params, body, line, column, head)`: compile, then run
/// at once. `head`: the length of the wrapper text in front of the body, which no stack counts.
/// With `params` and `body` (strings), the body check of compileFunction runs before the run; its
/// SyntaxError is made in the realm of `global` (no arrow: `out` stays empty). The unit cache keeps a
/// wrapper of compileFunction only after its body passed the check ([`UnitKind::Function`]), so a hit
/// runs at once. The check is a function of the key: one wrapper text comes from one (params, body)
/// pair, as lib/vm.js builds it (`(function (` and the `with` levels, the params joined by `, `, `) {`,
/// the body, then a suffix fixed by the levels), and a param has no `)`, `,` or space (`badParam`).
fn evaluate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let source = text_arg(cx, args.get(0), "the source")?;
    let file = text_arg(cx, args.get(1), "the file name")?;
    let global = realm_arg(cx, args.get(2))?;
    let function = match (args.get(4).as_string(), args.get(5).as_string()) {
        (Some(p), Some(b)) => Some((cx.to_rust_string(p)?, cx.to_rust_string(b)?)),
        _ => None,
    };
    let key = UnitKey {
        kind: if function.is_some() {
            UnitKind::Function
        } else {
            UnitKind::Script
        },
        file: &file,
        line: offset_arg(args.get(6)),
        column: offset_arg(args.get(7)),
        text: &source,
    };
    let rt = shared(cx)?;
    let unit = match units::cached(&rt.loader, &key) {
        Some(unit) => unit,
        None => {
            let unit = compile_in(cx, &source, &file, global, args.get(3))?;
            if let Some((params, body)) = &function
                && let Some(message) = body_check(params, body)
            {
                let t = in_realm(cx, global, |cx| {
                    Ok(cx.throw_error(ErrorKind::SyntaxError, &message))
                })?;
                return Err(t);
            }
            units::keep(&rt.loader, &key, &unit);
            unit
        }
    };
    let head = offset_arg(args.get(8)).unsigned_abs();
    run_in(cx, unit, &file, global, None, head)
}

/// `n.release(id)`: drops the unit of a `vm.Script` that the collector freed.
fn release<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = id_arg(cx, args.get(0))?;
    let rt = shared(cx)?;
    rt.vm.borrow_mut().remove(id);
    Ok(Local::undefined())
}

/// `n.isProxy(v)`: true if `v` is a Proxy (runs no JS).
fn is_proxy<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(cx.is_proxy(args.get(0))))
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
        let compiled = ep9_frontend::compile_script_with_completion("1", Strictness::Sloppy);
        assert!(compiled.is_ok(), "{:?}", compiled.as_ref().err());
        let Ok(one) = compiled else { return };
        let mut u = Units::default();
        let a = u.add(one.clone(), "a".into());
        let b = u.add(one.clone(), "b".into());
        assert_eq!((a, b), (Some(0), Some(1)));
        u.remove(0);
        u.remove(0);
        assert_eq!(u.live(), 1);
        assert!(u.get(0).is_none());
        assert_eq!(u.add(one, "c".into()), Some(0));
        assert_eq!(u.get(0).map(|(_, f)| f).as_deref(), Some("c"));
        assert!(u.get(7).is_none());
        u.remove(7);
        assert_eq!(u.live(), 2);
    }

    #[test]
    fn a_body_that_closes_the_function_early_is_refused() {
        // Codex rt-vm finding 1: the body alone must be a function body.
        assert_eq!(
            body_check("", "}); globalThis.ran = 1; (function () {").as_deref(),
            Some("Unexpected token '}'")
        );
        assert_eq!(
            body_check("a,b", "}) + (globalThis.ran = 2) + (function () {").as_deref(),
            Some("Unexpected token '}'")
        );
        assert!(body_check("", "} }); x(); (function () { {").is_some());
        assert_eq!(body_check("a,b", "return a + b"), None);
        assert_eq!(body_check("", "if (1) { return {}; }\n// }"), None);
        assert_eq!(body_check("", "return '})'"), None);
    }

    #[test]
    fn the_span_width_stops_at_the_line_end() {
        assert_eq!(span_width("let x = ;", 8, 9), 1);
        assert_eq!(span_width("foo bar baz", 4, 7), 3);
        assert_eq!(span_width("a\nb", 0, 3), 1);
        assert_eq!(span_width("ab", 1, 1), 1);
        assert_eq!(span_width("x", 1, 1), 0);
        assert_eq!(span_width("x", 9, 2), 0);
        // é is 2 bytes and 1 UTF-16 unit; 𝒳 is 4 bytes and 2 units.
        assert_eq!(span_width("é𝒳z", 0, 7), 4);
    }
}
