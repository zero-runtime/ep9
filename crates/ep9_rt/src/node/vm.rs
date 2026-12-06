//! `node:vm` (map M4 W8; lane L5 design section 8 "later: vm"): the Rust half. A context is a
//! realm of the isolate (`Cx::create_realm`, H22-Q3); a script runs in it through
//! `Cx::with_realm`. `lib/vm.js` holds the API (`Script`, `createContext`, the `runIn*`
//! functions, `compileFunction`), node's argument checks and the sandbox sync.
//!
//! ```text
//!  n.makeContext()                  a new realm with a no-op console (V8's form) ─► its global
//!  n.compile(src, file, g, out)     compile ─► an id in Shared::vm (the unit table)
//!  n.run(id, g)                     the unit of id, run in the realm of global g (or the main one)
//!  n.evaluate(src, file, g, out)    compile, then run at once (no table entry)
//!  n.release(id)                    drops the unit (a FinalizationRegistry of lib/vm.js calls it)
//!  a SyntaxError: made in the realm of g; out = [line, column, width] (1-based line and UTF-16
//!                 column of the source given, the width of the error span on that line)
//! ```
//!
//! The units are Rust data by id (rule G-8); no JS value is in Rust memory (rule G-1). A unit
//! runs as a sloppy script whose result is its completion value
//! (`compile_script_with_completion`). The VM keeps each unit it runs until the isolate drops
//! (`Runtime::units` only grows; the RT-S2 Codex finding F1, routed to the ep9_vm owner).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_bytecode::VerifiedUnit;
use ep9_frontend::{CodegenError, CompileError, Strictness};
use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsObject, JsResult, Local, PropertyDescriptor, Throw};

use super::{object_of, run_lib, shared};

/// The most units that live at once (a forged or runaway count is a `RangeError`, never an
/// overflow of the id).
const MAX_UNITS: usize = 1 << 24;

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

/// Makes `node:vm`: the host functions, then `lib/vm.js` with them.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 5] = [
        ("makeContext", 0, make_context),
        ("compile", 4, compile),
        ("run", 2, run),
        ("evaluate", 4, evaluate),
        ("release", 1, release),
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

/// `n.makeContext()`: a new realm (all builtin tables) with V8's no-op `console` (writable,
/// not enumerable, configurable); gives its global object.
fn make_context<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let g = cx.create_realm()?;
    cx.with_realm(g, |cx| {
        let console = cx.new_object();
        for name in CONSOLE {
            let f = cx.new_builtin_closure(noop, name, 0, Local::undefined());
            cx.create_data_property_or_throw(console, *name, f)?;
        }
        cx.define_property_or_throw(
            g,
            "console",
            PropertyDescriptor::data(console.into(), true, false, true),
        )
    })?;
    Ok(g.into())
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
                    let width = span_width(source, span.start, span.end);
                    cx.set_index(o, 0, Local::number(f64::from(p.line)), true)?;
                    cx.set_index(o, 1, Local::number(f64::from(p.column)), true)?;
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

/// Runs `unit` as the script `file` in the realm of `global`.
fn run_in<'s>(
    cx: &mut Cx<'s>,
    unit: VerifiedUnit,
    file: &str,
    global: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    // A script can call vm again (a host function that recurses).
    cx.check_native_stack()?;
    in_realm(cx, global, |cx| cx.run_script(unit, file))
}

/// `n.compile(source, filename, global, out)`: the id of the compiled unit.
fn compile<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let source = text_arg(cx, args.get(0), "the source")?;
    let file = text_arg(cx, args.get(1), "the file name")?;
    let global = realm_arg(cx, args.get(2))?;
    let unit = compile_in(cx, &source, &file, global, args.get(3))?;
    let rt = shared(cx)?;
    let id = rt.vm.borrow_mut().add(unit, file);
    match id {
        Some(id) => Ok(Local::number(f64::from(id))),
        None => Err(cx.throw_range_error(&format!(
            "ep9_rt vm: more than {MAX_UNITS} vm.Script objects are alive"
        ))),
    }
}

/// `n.run(id, global)`: the completion value of the unit `id`, run in the realm of `global`.
fn run<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = id_arg(cx, args.get(0))?;
    let global = realm_arg(cx, args.get(1))?;
    let rt = shared(cx)?;
    // The borrow ends here: the script can make or run other scripts (rule G-5).
    let entry = rt.vm.borrow().get(id);
    let Some((unit, file)) = entry else {
        return Err(cx.throw_type_error("ep9_rt vm: the script was released"));
    };
    run_in(cx, unit, &file, global)
}

/// `n.evaluate(source, filename, global, out)`: compile, then run at once.
fn evaluate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let source = text_arg(cx, args.get(0), "the source")?;
    let file = text_arg(cx, args.get(1), "the file name")?;
    let global = realm_arg(cx, args.get(2))?;
    let unit = compile_in(cx, &source, &file, global, args.get(3))?;
    run_in(cx, unit, &file, global)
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

#[cfg(test)]
mod tests {
    use super::*;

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
