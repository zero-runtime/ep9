//! The entry points of the VM for the loader hooks of a program (H40: HH-13 `Isolate::set_import_hook`,
//! HH-14 `Isolate::set_module_load_hook`, and `Cx::set_module_export`), with an in-memory module graph. Each graph runs under every dispatch
//! expansion, with and without GC stress; all runs agree. `ep9_rt` uses them for `module.registerHooks`
//! and `module.syncBuiltinESMExports` (its e2e programs: `tests/e2e/module`).

mod common;

use std::cell::RefCell;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, Cx, Dispatch, ErrorKind, Isolate, IsolateConfig, JsResult, Local,
};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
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

/// `setExport(module, name, value)`: `Cx::set_module_export`.
fn set_export<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let module = cx.to_rust_string(args.get(0))?;
    let name = cx.to_rust_string(args.get(1))?;
    Ok(Local::boolean(cx.set_module_export(
        &module,
        &name,
        args.get(2),
    )))
}

const FILES: &[(&str, &str)] = &[
    (
        "main.js",
        "globalThis.hook = (referrer, specifier) => { print('hook', referrer, specifier); gc2(); };
         const show = (what, p) => p.then((ns) => print(what, Object.keys(ns).join(), ns.default),
                                          (e) => print(what, e.name, e.message));
         (async () => {
           await show('a', import('a.js'));
           await show('again', import('a.js'));
           await show('json', import('data.json', { with: { type: 'json' } }));
           await show('to json', import('data.json'));
           await show('attribute', import('a.js', { with: { other: 'x' } }));
           await show('dropped', import('a.js', { with: { drop: 'x' } }));
           await show('throws', import('throws.js'));
           await show('no text', import({ toString() { throw new RangeError('no text'); } }));
           const a = await import('a.js');
           const c = await import('c.js');
           print(a.x, a.y, c.read());
           print(setExport('a.js', 'x', 'new x'), setExport('c.js', 'x', 'newer x'), a.x, c.read());
           print(setExport('a.js', 'nope', 1), setExport('nope.js', 'x', 1), setExport('c.js', 'all', 1));
           print(setExport('a.js', 'y', { toString: () => 'an object' }), a.y);
           const late = import('waits.js');
           await null; await null; await null;
           print(setExport('waits.js', 'z', 1));
           print((await late).z, setExport('waits.js', 'z', 2), (await late).z);
         })();",
    ),
    (
        "a.js",
        "import 'b.js'; export const x = 'x'; export let y = 'y'; export default 'default of a';",
    ),
    ("b.js", "print('b runs');"),
    ("c.js", "export { x } from 'a.js'; import { x as y } from 'a.js'; export * as all from 'a.js'; export const read = () => y;"),
    ("waits.js", "export let z = 'z'; await new Promise((resolve) => { let n = 0; (function f() { if (n++ < 9) Promise.resolve().then(f); else resolve(); })(); });"),
    ("data.json", "{\"a\": 1}"),
    ("throws.js", ""),
];

fn source(name: &str) -> Option<&'static str> {
    FILES.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

fn compile(src: &str, module: bool) -> Result<ep9_bytecode::VerifiedUnit, CompileFailure> {
    let opts = if module {
        SourceOpts::module()
    } else {
        SourceOpts::script(Strictness::Sloppy)
    };
    ep9_frontend::compile(src, opts, CompileOptions::default())
        .map_err(|_| CompileFailure::Syntax("a bad text".to_string()))
}

/// The hook of the tests: it runs the function `hook` of the program. It gives `data.json` its type, takes
/// the attribute `drop` away, and throws for `throws.js`.
fn import_hook(
    cx: &mut Cx<'_>,
    referrer: &str,
    specifier: &str,
    attributes: &mut Vec<(String, String)>,
) -> JsResult<()> {
    let g = cx.global();
    let f = cx.get(g, "hook")?;
    let args = [
        cx.new_string(referrer)?.into(),
        cx.new_string(specifier)?.into(),
    ];
    cx.call(f, Local::undefined(), &args)?;
    if specifier == "throws.js" {
        return Err(cx.throw_error(ErrorKind::RangeError, "from the hook"));
    }
    attributes.retain(|(key, _)| key != "drop");
    if specifier.ends_with(".json") && attributes.is_empty() {
        attributes.push(("type".to_string(), "json".to_string()));
    }
    Ok(())
}

fn collect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.collect_garbage();
    Ok(Local::undefined())
}

/// Runs `main.js` as a script inside `Cx::with_module_text_host`.
fn run(hook: bool, dispatch: Dispatch, stress: bool) -> Vec<String> {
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
    iso.register_host_function("gc2", 0, collect);
    iso.register_host_function("setExport", 3, set_export);
    iso.set_import_hook(hook.then_some(import_hook));
    OUT.with_borrow_mut(Vec::clear);
    let mut resolve = |referrer: &str, name: &str| {
        source(name)
            .map(|_| name.to_string())
            .ok_or_else(|| format!("no {name} for {referrer}"))
    };
    let mut load = |name: &str| match source(name) {
        Some(text) => compile(text, true),
        None => Err(CompileFailure::Internal(format!("no file {name}"))),
    };
    let mut text = |name: &str, _ty: &str| Ok(source(name).unwrap_or_default().to_string());
    let unit = compile(source("main.js").expect("main.js"), false).expect("compiles");
    let r = iso.with_cx(|cx| {
        cx.with_module_text_host(&mut resolve, &mut load, &mut text, |cx| {
            cx.run_script(unit, "main.js")?;
            cx.perform_microtask_checkpoint()
        })
    });
    if let Err(e) = r {
        say(format!("uncaught {}", e.message));
    }
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    OUT.take()
}

/// [`run`] under every dispatch expansion, with and without GC stress; all runs give `want`.
#[track_caller]
fn check(hook: bool, want: &[&str]) {
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let got = common::on_big_stack(move || run(hook, d, stress));
            assert_eq!(got, want, "{} stress={stress}", d.name());
        }
    }
}

/// The hook runs JS before each `import()`, changes the attributes, and its error rejects the promise.
#[test]
fn hh13_the_hook_runs_before_an_import() {
    let want = [
        "hook main.js a.js",
        "b runs",
        "a default,x,y default of a",
        "hook main.js a.js",
        "again default,x,y default of a",
        "hook main.js data.json",
        "json default [object Object]",
        "hook main.js data.json",
        "to json default [object Object]",
        "hook main.js a.js",
        "attribute TypeError Import attribute \"other\" with value \"x\" is not supported",
        "hook main.js a.js",
        "dropped default,x,y default of a",
        "hook main.js throws.js",
        "throws RangeError from the hook",
        "no text RangeError no text",
        "hook main.js a.js",
        "hook main.js c.js",
        "x y x",
        "true true newer x newer x",
        "false false false",
        "true an object",
        "hook main.js waits.js",
        "false",
        "z true 2",
    ];
    check(true, &want);
}

/// With no hook, the attributes are those of the program.
#[test]
fn hh13_no_hook_changes_nothing() {
    let want = [
        "b runs",
        "a default,x,y default of a",
        "again default,x,y default of a",
        "json default [object Object]",
        "to json SyntaxError a bad text",
        "attribute TypeError Import attribute \"other\" with value \"x\" is not supported",
        "dropped TypeError Import attribute \"drop\" with value \"x\" is not supported",
        "throws  undefined",
        "no text RangeError no text",
        "x y x",
        "true true newer x newer x",
        "false false false",
        "true an object",
        "false",
        "z true 2",
    ];
    check(false, &want);
}

/// The module load hook of the test: it says the name, reads a JS value, and refuses `closed.js`.
fn load_hook(cx: &mut Cx<'_>, name: &str) -> JsResult<()> {
    let g = cx.global();
    let open = cx.get(g, "open")?.as_bool() == Some(true);
    say(format!("load hook {name} open {open}"));
    if name == "closed.js" && !open {
        return Err(cx.throw_error(ErrorKind::RangeError, "closed"));
    }
    Ok(())
}

/// The hook runs before each `load` of the host: once for a module of the realm, not for JSON, and again
/// after it refused one.
#[test]
fn hh14_the_hook_runs_before_a_load() {
    let files = |name: &str| {
        match name {
        "main.js" => Some(
            "const show = (what, p) => p.then((ns) => print(what, ns.default), (e) => print(what, e.name, e.message));
             (async () => {
               await show('a', import('a.js'));
               await show('a again', import('a.js'));
               await show('data', import('data.json', { with: { type: 'json' } }));
               await show('closed', import('closed.js'));
               globalThis.open = true;
               await show('open', import('closed.js'));
             })();",
        ),
        "a.js" => Some("import { b } from 'b.js'; import 'b.js'; export default 'a ' + b;"),
        "b.js" => Some("export const b = 'b';"),
        "closed.js" => Some("import 'a.js'; export default 'was closed';"),
        "data.json" => Some("7"),
        _ => None,
    }
    };
    let want = [
        "load hook a.js open false",
        "load a.js",
        "load hook b.js open false",
        "load b.js",
        "a a b",
        "a again a b",
        "data 7",
        "load hook closed.js open false",
        "closed RangeError closed",
        "load hook closed.js open true",
        "load closed.js",
        "open was closed",
    ];
    for &d in Dispatch::ALL {
        for stress in [false, true] {
            let got = common::on_big_stack(move || {
                run_files(
                    files,
                    |iso| iso.set_module_load_hook(Some(load_hook)),
                    d,
                    stress,
                )
            });
            assert_eq!(got, want, "{} stress={stress}", d.name());
        }
    }
}

/// Runs `main.js` of `files` as a script; each `load` says its name.
fn run_files(
    files: fn(&str) -> Option<&'static str>,
    set: fn(&mut Isolate),
    dispatch: Dispatch,
    stress: bool,
) -> Vec<String> {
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
    set(&mut iso);
    OUT.with_borrow_mut(Vec::clear);
    let mut resolve = |_: &str, name: &str| Ok(name.to_string());
    let mut load = |name: &str| {
        say(format!("load {name}"));
        compile(files(name).unwrap_or_default(), true)
    };
    let mut text = |name: &str, _ty: &str| Ok(files(name).unwrap_or_default().to_string());
    let unit = compile(files("main.js").expect("main.js"), false).expect("compiles");
    iso.with_cx(|cx| {
        cx.with_module_text_host(&mut resolve, &mut load, &mut text, |cx| {
            cx.run_script(unit, "main.js")?;
            cx.perform_microtask_checkpoint()
        })
    })
    .expect("no error");
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    OUT.take()
}

/// A realm with many modules: each name has its own module, once, also in a second realm. (The list of
/// the modules of a realm grows with an index of the names.)
#[test]
fn a_realm_with_many_modules_has_each_name_once() {
    const COUNT: usize = 300;
    let source = "const all = [];
         (async () => {
           for (let i = 0; i < 300; i++) all.push(await import('m' + i));
           let wrong = 0;
           for (let i = 299; i >= 0; i--) {
             if (all[i].i !== i || all[i] !== await import('m' + i) || all[i].other.i !== (i * 7) % 300) wrong++;
           }
           print(new Set(all).size, wrong);
         })();";
    for stress in [0, 50] {
        let got = common::on_big_stack(move || {
            let mut iso = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    gc_stress: stress,
                    ..HeapConfig::default()
                },
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            iso.register_host_function("print", 1, print);
            OUT.with_borrow_mut(Vec::clear);
            let mut loads = 0;
            let mut resolve = |_: &str, name: &str| Ok(name.to_string());
            let mut load = |name: &str| {
                loads += 1;
                let i: usize = name[1..].parse().expect("a number");
                let text = format!(
                    "import * as other from 'm{}'; export {{ other }}; export const i = {i};",
                    i * 7 % COUNT
                );
                compile(&text, true)
            };
            let mut text = |_: &str, _: &str| Err("no text".to_string());
            iso.with_cx(|cx| {
                cx.with_module_text_host(&mut resolve, &mut load, &mut text, |cx| {
                    let second = cx.create_realm()?;
                    let g = cx.global();
                    let print = cx.get(g, "print")?;
                    cx.set(second, "print", print, true)?;
                    for realm in [g, second] {
                        let unit = compile(source, false).expect("compiles");
                        cx.with_realm(realm, |cx| {
                            cx.run_script(unit, "main.js")?;
                            cx.perform_microtask_checkpoint()
                        })?;
                    }
                    Ok(())
                })
            })
            .expect("no error");
            say(format!("{loads} loads"));
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            OUT.take()
        });
        assert_eq!(got, ["300 0", "300 0", "600 loads"], "stress {stress}");
    }
}
