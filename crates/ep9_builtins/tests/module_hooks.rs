//! The entry points of the VM for a module loader with `require` (H40: HH-4 `Cx::require_module`,
//! HH-5 `Cx::run_script_in_wrapper`, HH-9 `Isolate::set_module_error_hook`), with an in-memory module
//! graph. Each graph runs under every dispatch expansion, with and without GC stress; all runs agree.
//! `ep9_rt` uses them for its loader, and its e2e programs (`tests/e2e/interop`) hold node's results.

mod common;

use std::cell::RefCell;

use ep9_frontend::{CodegenError, CompileError, CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, Cx, Dispatch, ErrorKind, Isolate, IsolateConfig, JsResult, Local,
    ModuleFailure, RequiredModule, TerminateHandle,
};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static TERM: RefCell<Option<TerminateHandle>> = const { RefCell::new(None) };
}

fn say(line: String) {
    OUT.with_borrow_mut(|o| o.push(line));
}

fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    say(parts.join(" "));
    Ok(Local::undefined())
}

/// `stop()`: terminates the running code at its next interrupt poll.
fn stop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    TERM.with_borrow(|t| t.as_ref().expect("a handle").terminate());
    Ok(Local::undefined())
}

/// `require(name)`: `Cx::require_module`. A name with `cjs` in it counts as a CommonJS file that runs.
fn require<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = cx.to_rust_string(args.get(0))?;
    match cx.require_module(&name, &mut |name| name.contains("cjs"))? {
        RequiredModule::Done(ns) => Ok(ns.into()),
        RequiredModule::Async => Ok(cx.new_string("async")?.into()),
        RequiredModule::Running { module, importer } => {
            let text = format!("running {module} {importer:?}");
            Ok(cx.new_string(&text)?.into())
        }
    }
}

type Files = &'static [(&'static str, &'static str)];

fn source(files: Files, name: &str) -> Option<&'static str> {
    files.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

fn compile(src: &str, module: bool) -> Result<ep9_bytecode::VerifiedUnit, CompileFailure> {
    let opts = if module {
        SourceOpts::module()
    } else {
        SourceOpts::script(Strictness::Sloppy)
    };
    ep9_frontend::compile(src, opts, CompileOptions::default()).map_err(|e| match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        e => CompileFailure::Internal(format!("{e:?}")),
    })
}

/// The hook of the tests: it says what it gets. A failure whose text has `keep` in it stays with the
/// VM (`Ok`), one with `silent` is an `Err` with nothing thrown, any other is a RangeError.
fn failed(cx: &mut Cx<'_>, failure: ModuleFailure<'_>) -> JsResult<()> {
    let text = format!("{failure:?}");
    say(text.clone());
    if text.contains("keep") {
        return Ok(());
    }
    if text.contains("silent") {
        return Err(ep9_vm::Throw);
    }
    Err(cx.throw_error(ErrorKind::RangeError, "from the hook"))
}

/// Runs the file `main.js` of `files` as a script inside `Isolate::with_module_host`.
fn run_in(files: Files, hook: bool, dispatch: Dispatch, stress: bool) -> Vec<String> {
    let mut iso = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    iso.register_host_function("print", 1, print);
    iso.register_host_function("stop", 0, stop);
    iso.register_host_function("require", 1, require);
    iso.set_module_error_hook(hook.then_some(failed));
    TERM.set(Some(iso.terminate_handle()));
    OUT.with_borrow_mut(Vec::clear);
    let mut resolve = |referrer: &str, name: &str| {
        source(files, name)
            .map(|_| name.to_string())
            .ok_or_else(|| format!("no {name} for {referrer}"))
    };
    let mut load = |name: &str| match source(files, name) {
        Some(text) => compile(text, true),
        None => Err(CompileFailure::Internal(format!("no file {name}"))),
    };
    iso.with_module_host(&mut resolve, &mut load, |iso| {
        let unit = compile(source(files, "main.js").expect("main.js"), false).expect("compiles");
        let r = iso.with_cx(|cx| cx.run_script(unit, "main.js").map(|_| ()));
        let c = iso.perform_microtask_checkpoint();
        if let Err(e) = r.and(c) {
            say(format!("uncaught {}", e.message));
        }
    });
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    OUT.take()
}

/// [`run_in`] under every dispatch expansion, with and without GC stress; all runs give `want`.
#[track_caller]
fn check(files: Files, hook: bool, want: &[&str]) {
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let got = common::on_big_stack(move || run_in(files, hook, d, stress));
            assert_eq!(got, want, "{} stress={stress}", d.name());
        }
    }
}

/// `require_module` gives the one namespace, runs each module once and runs no job.
#[test]
fn hh4_a_module_runs_at_once() {
    const FILES: Files = &[
        (
            "main.js",
            "Promise.resolve().then(() => print('a job'));
             const a = require('a.mjs');
             print(a.x, a === require('a.mjs'), Object.prototype.toString.call(a));
             a.next(); print(a.x);
             import('a.mjs').then((m) => print('import', m === a));",
        ),
        (
            "a.mjs",
            "import { y } from 'b.mjs'; print('a runs'); export let x = y; export const next = () => x++;",
        ),
        ("b.mjs", "print('b runs'); export const y = 1;"),
    ];
    let want = [
        "b runs",
        "a runs",
        "1 true [object Module]",
        "2",
        "a job",
        "import true",
    ];
    check(FILES, false, &want);
}

/// A graph with a top-level `await` does not run, also when it ran before; one that threw throws the
/// same error again; one that runs, or whose CommonJS file runs, is refused.
#[test]
fn hh4_the_graphs_that_do_not_run() {
    const FILES: Files = &[
        (
            "main.js",
            "globalThis.again = (name) => { try { const v = require(name); return typeof v === 'string' ? v : 'ran'; } catch (e) { return e; } };
             print(again('tla.mjs'), again('over.mjs'));
             const e = again('bad.mjs'); print(e.message, e === again('bad.mjs'), n);
             print(again('self.mjs'));
             print(again('uses.mjs'));
             print(again('none.mjs').message);
             import('tla.mjs').then(() => print('then', again('tla.mjs')));",
        ),
        ("tla.mjs", "print('tla runs'); await 1;"),
        ("over.mjs", "import 'tla.mjs'; print('never');"),
        ("bad.mjs", "globalThis.n = (globalThis.n ?? 0) + 1; throw new Error('bad');"),
        ("self.mjs", "import 'other.mjs'; print(again('self.mjs')); print(again('top.mjs'));"),
        ("other.mjs", "print('other runs'); print(again('self.mjs'));"),
        ("top.mjs", "import 'self.mjs';"),
        ("uses.mjs", "import 'x.cjs'; print('never');"),
        ("x.cjs", "print('never');"),
    ];
    let want = [
        "async async",
        "bad true 1",
        "other runs",
        "running self.mjs None",
        "running self.mjs None",
        "running self.mjs Some((\"top.mjs\", \"self.mjs\"))",
        "ran",
        "running x.cjs Some((\"uses.mjs\", \"x.cjs\"))",
        "ep9 internal error: module none.mjs: no file none.mjs",
        "tla runs",
        "then async",
    ];
    check(FILES, false, &want);
}

/// A module of the graph that runs now, linked with it and not run yet: `require` of it runs it in
/// the middle, and the outer evaluation finds it done.
#[test]
fn hh4_a_module_of_the_running_graph() {
    const FILES: Files = &[
        ("main.js", "require('top.mjs');"),
        (
            "top.mjs",
            "import 'first.mjs'; import { v } from 'later.mjs'; print('top', v); export const t = 1;",
        ),
        (
            "first.mjs",
            "const later = require('later.mjs'); print('first', later.v);
             print(require('back.mjs'));",
        ),
        ("later.mjs", "print('later runs'); export const v = 5;"),
        ("back.mjs", "import { t } from 'top.mjs'; print(t);"),
    ];
    // `back.mjs` is a new graph with a module of the running one in it: refused.
    let want = [
        "later runs",
        "first 5",
        "running top.mjs Some((\"back.mjs\", \"top.mjs\"))",
        "top 5",
    ];
    check(FILES, false, &want);
}

/// Each try looks for the running file again: the first one leaves nothing linked.
#[test]
fn hh4_a_second_try_is_refused_too() {
    const FILES: Files = &[
        (
            "main.js",
            "for (let i = 0; i < 3; i++) print(require('user.mjs')); print(require('deep.mjs'));",
        ),
        (
            "user.mjs",
            "import { late } from 'file.cjs'; print('never', late);",
        ),
        ("deep.mjs", "import 'user.mjs'; print('never');"),
        ("file.cjs", "print('never'); export const late = 1;"),
    ];
    let user = "running file.cjs Some((\"user.mjs\", \"file.cjs\"))";
    check(FILES, false, &[user; 4]);
}

/// A module that an earlier graph linked can run, whatever runs below it: node looks only at the modules
/// that this `require` links.
#[test]
fn hh4_a_linked_module_runs() {
    const FILES: Files = &[
        (
            "main.js",
            "import('top.mjs').then((ns) => print('top', ns.t));",
        ),
        (
            "top.mjs",
            "import 'first.mjs'; import { v } from 'linked.mjs'; export const t = v;",
        ),
        (
            "first.mjs",
            "print('linked', require('linked.mjs').v); print('over', require('over.mjs').w);
             print(require('back.mjs'));",
        ),
        (
            "linked.mjs",
            "import * as top from 'top.mjs'; import { x } from 'file.cjs';
             export const v = x + 1; export default () => top;",
        ),
        ("file.cjs", "print('file'); export const x = 1;"),
        (
            "over.mjs",
            "import { v } from 'linked.mjs'; export const w = v + 1;",
        ),
        ("back.mjs", "import 'over.mjs'; import 'top.mjs';"),
    ];
    let want = [
        "file",
        "linked 2",
        "over 3",
        "running top.mjs Some((\"back.mjs\", \"top.mjs\"))",
        "top 2",
    ];
    check(FILES, false, &want);
}

/// A termination in a module that `require` runs is not caught.
#[test]
fn hh4_a_termination_ends_the_run() {
    const FILES: Files = &[
        (
            "main.js",
            "try { require('a.mjs'); } catch (e) { print('caught'); } print('never');",
        ),
        ("a.mjs", "stop(); for (;;) {}"),
    ];
    let out = common::on_big_stack(|| run_in(FILES, false, Dispatch::DEFAULT, false));
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].starts_with("uncaught"), "{out:?}");
}

/// With no module host in use there is nothing that finds the module.
#[test]
fn hh4_no_module_host_is_an_error() {
    let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    let e = iso
        .with_cx(|cx| cx.require_module("a.mjs", &mut |_| false).map(|_| ()))
        .unwrap_err();
    assert!(e.message.contains("module host"), "{}", e.message);
}

/// The columns of line 1 are those of the text behind the head, the other lines do not change.
#[test]
fn hh5_line_1_counts_from_the_text() {
    const HEAD: &str = "(function () { ";
    for (text, want) in [
        ("throw new Error(1)", "file.cjs:1:7"),
        ("  null.x", "file.cjs:1:8"),
        ("\n  null.x", "file.cjs:2:8"),
        (
            "const f = () => { throw new Error(1) };\nf();",
            "file.cjs:1:25",
        ),
    ] {
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .unwrap();
        let unit = || compile(&format!("{HEAD}{text}\n}})()"), false).expect("compiles");
        let mut at = |head| {
            let e = iso
                .with_cx(|cx| {
                    cx.run_script_in_wrapper(unit(), "file.cjs", head)
                        .map(|_| ())
                })
                .unwrap_err();
            (
                e.location.expect("a place").to_string(),
                e.stack.expect("a stack"),
            )
        };
        let (location, stack) = at(HEAD.len() as u32);
        assert_eq!(location, want, "{text}");
        assert!(stack.contains(want), "{text}: {stack}");
        // With no head the columns are those of the whole text.
        let (location, _) = at(0);
        assert_eq!(
            location == want,
            text.starts_with('\n'),
            "{text}: {location}"
        );
    }
}

const FAILURES: Files = &[
    (
        "main.js",
        "const say = (e) => print(e.name + ': ' + e.message);
         const all = ['gone.mjs', 'export.mjs', 'syntax.mjs', 'deep.mjs', 'throws.mjs',
           'export-keep.mjs', 'keep-gone.mjs', 'export-silent.mjs', 'renames.mjs', 'both.mjs'];
         (async () => {
           for (const name of all) await import(name).catch(say);
           await import('ok.mjs', { with: { more: 'yes' } }).catch(say);
           await import('ok.mjs', { with: { type: 'keep' } }).catch(say);
           try { require('export.mjs'); } catch (e) { say(e); }
         })();",
    ),
    ("ok.mjs", "export const a = 1;"),
    ("export.mjs", "import { b } from 'ok.mjs';"),
    ("export-keep.mjs", "import { b } from 'ok.mjs';"),
    ("export-silent.mjs", "import { b } from 'ok.mjs';"),
    ("renames.mjs", "export { b as c } from 'ok.mjs';"),
    ("both.mjs", "import { a } from 'stars.mjs';"),
    (
        "stars.mjs",
        "export * from 'ok.mjs'; export * from 'ok-2.mjs';",
    ),
    ("ok-2.mjs", "export const a = 2;"),
    ("syntax.mjs", "let = ;"),
    ("deep.mjs", "import 'gone.mjs';"),
    ("throws.mjs", "throw new TypeError('its own');"),
];

/// The hook gives the error of each failure of the loader; the error of a module's code does not come
/// to it. An `Err` with no throw is an Error all the same.
#[test]
fn hh9_the_hook_gives_the_error() {
    let want = [
        "Host",
        "RangeError: from the hook",
        "Export { module: \"ok.mjs\", importer: \"export.mjs\", specifier: \"ok.mjs\", name: \"b\" }",
        "RangeError: from the hook",
        "Host",
        "RangeError: from the hook",
        "Host",
        "RangeError: from the hook",
        "TypeError: its own",
        "Export { module: \"ok.mjs\", importer: \"export-keep.mjs\", specifier: \"ok.mjs\", name: \"b\" }",
        "SyntaxError: The requested module 'ok.mjs' does not provide an export named 'b'",
        "Host",
        "RangeError: from the hook",
        "Export { module: \"ok.mjs\", importer: \"export-silent.mjs\", specifier: \"ok.mjs\", name: \"b\" }",
        "Error: the module error host hook failed with no exception",
        "Export { module: \"ok.mjs\", importer: \"renames.mjs\", specifier: \"ok.mjs\", name: \"b\" }",
        "RangeError: from the hook",
        "Ambiguous { importer: \"both.mjs\", specifier: \"stars.mjs\", name: \"a\" }",
        "RangeError: from the hook",
        "Attribute { key: \"more\", value: \"yes\", referrer: \"main.js\", specifier: \"ok.mjs\" }",
        "RangeError: from the hook",
        "Attribute { key: \"type\", value: \"keep\", referrer: \"main.js\", specifier: \"ok.mjs\" }",
        "TypeError: Import attribute type \"keep\" is not supported",
        "Export { module: \"ok.mjs\", importer: \"export.mjs\", specifier: \"ok.mjs\", name: \"b\" }",
        "RangeError: from the hook",
    ];
    check(FAILURES, true, &want);
}

/// With no hook the errors are those of the VM.
#[test]
fn hh9_no_hook_changes_nothing() {
    let want = [
        "Error: no gone.mjs for main.js",
        "SyntaxError: The requested module 'ok.mjs' does not provide an export named 'b'",
        "SyntaxError: Unexpected token ';'",
        "Error: no gone.mjs for deep.mjs",
        "TypeError: its own",
        "SyntaxError: The requested module 'ok.mjs' does not provide an export named 'b'",
        "Error: no keep-gone.mjs for main.js",
        "SyntaxError: The requested module 'ok.mjs' does not provide an export named 'b'",
        "SyntaxError: The requested module 'ok.mjs' does not provide an export named 'b'",
        "SyntaxError: The requested module 'stars.mjs' contains conflicting star exports for name 'a'",
        "TypeError: Import attribute \"more\" with value \"yes\" is not supported",
        "TypeError: Import attribute type \"keep\" is not supported",
        "SyntaxError: The requested module 'ok.mjs' does not provide an export named 'b'",
    ];
    check(FAILURES, false, &want);
}
