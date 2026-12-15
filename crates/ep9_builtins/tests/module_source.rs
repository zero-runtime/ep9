//! %AbstractModuleSource% and its prototype (module `module_source`, block 48; MOD-P1). No
//! global names the constructor, so the script gets it from the host function
//! `abstractModuleSource()` (`Cx::intrinsic`, as test262's `$262.AbstractModuleSource`), and
//! `createRealm()` makes a realm with the same host functions (as test262's
//! `$262.createRealm()`). The script runs on a fresh isolate with `ep9_builtins::TABLE`, with
//! and without GC stress (a collection before every allocation, then the heap verifier).
//!
//! The expected lines are node v26.14.0's output for the same script, where
//! `abstractModuleSource()` is `Object.getPrototypeOf(WebAssembly.Module)` and `createRealm()`
//! a `vm.createContext` realm with the two host functions. The last line: the TypeError of the
//! other realm's constructor is that realm's TypeError (H20 R5).

mod common;

use std::cell::RefCell;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, Cx, HostFn, IntrinsicId, Isolate, IsolateConfig, JsResult, Local, PropertyDescriptor,
};

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `print(...args)`: ToString of each argument, joined by a space.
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
    OUT.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

/// `abstractModuleSource()`: %AbstractModuleSource% of the function's realm.
fn abstract_module_source<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.intrinsic(IntrinsicId::AbstractModuleSource).into())
}

/// `createRealm()`: a new realm with [`HOST`] made in it; returns its global.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let global = cx.create_realm()?;
    cx.with_realm(global, |cx| {
        for (name, length, f) in HOST {
            let func = cx.new_builtin_closure(f, name, length, Local::undefined());
            let desc = PropertyDescriptor::data(func.into(), true, false, true);
            cx.define_property_or_throw(global, name, desc)?;
        }
        Ok(())
    })?;
    Ok(global.into())
}

/// The host functions of every realm.
const HOST: [(&str, u32, HostFn); 3] = [
    ("print", 1, print),
    ("abstractModuleSource", 0, abstract_module_source),
    ("createRealm", 0, create_realm),
];

/// One run of the sloppy script `src` on a fresh isolate: the printed lines, or the uncaught
/// exception as "Name: message". Then collects and verifies the heap.
fn run(src: &str, stress: bool) -> Result<Vec<String>, String> {
    let unit = ep9_frontend::compile(
        src,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .map_err(|e| format!("compile error: {e:?}"))?;
    let mut iso = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: u32::from(stress),
            verify_after_gc: stress,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    for (name, length, f) in HOST {
        iso.register_host_function(name, length, f);
    }
    OUT.with(|o| o.borrow_mut().clear());
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "module_source.js").map(|_| ()));
    let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    r.map(|_| out).map_err(|e| e.message)
}

const SCRIPT: &str = r#"
var AMS = abstractModuleSource();
var P = AMS.prototype;
function d(o, k) {
  var x = Object.getOwnPropertyDescriptor(o, k);
  return [x.writable, x.enumerable, x.configurable].join('/');
}
function isConstructor(f) {
  try { Reflect.construct(function () {}, [], f); return true; } catch (e) { return false; }
}
function thrown(f) {
  try { f(); return 'no throw'; } catch (e) { return (e.constructor === TypeError) + ' ' + e.name + ': ' + e.message; }
}
print(typeof AMS, AMS.name, AMS.length, isConstructor(AMS));
print(Reflect.ownKeys(AMS).map(String).join(), Reflect.ownKeys(P).map(String).join());
print(Object.getPrototypeOf(AMS) === Function.prototype, Object.getPrototypeOf(P) === Object.prototype);
print(d(AMS, 'length'), d(AMS, 'name'), d(AMS, 'prototype'), d(P, 'constructor'), P.constructor === AMS);
var g = Object.getOwnPropertyDescriptor(P, Symbol.toStringTag);
print(typeof g.get, g.set, g.enumerable, g.configurable, g.get.name, g.get.length, isConstructor(g.get));
print(g.get.call(262), g.get.call(P), g.get.call({}), g.get.call(AMS), P[Symbol.toStringTag]);
print(thrown(function () { AMS(); }));
print(thrown(function () { new AMS(); }));
print(thrown(function () { class X extends AMS {} new X(); }));
print(Object.prototype.toString.call(P), 'AbstractModuleSource' in globalThis, abstractModuleSource() === AMS);
var other = createRealm();
var AMS2 = other.abstractModuleSource();
print(AMS2 === AMS, Object.getPrototypeOf(AMS2) === other.Function.prototype, AMS2.prototype.constructor === AMS2);
print(thrown(function () { new AMS2(); }).split(':')[0], (function () { try { new AMS2(); } catch (e) { return e instanceof other.TypeError; } })());
"#;

/// node v26.14.0's lines for [`SCRIPT`].
const EXPECTED: [&str; 12] = [
    "function AbstractModuleSource 0 true",
    "length,name,prototype constructor,Symbol(Symbol.toStringTag)",
    "true true",
    "false/false/true false/false/true false/false/false true/false/true true",
    "function undefined false true get [Symbol.toStringTag] 0 false",
    "undefined undefined undefined undefined undefined",
    "true TypeError: Illegal invocation",
    "true TypeError: Illegal invocation",
    "true TypeError: Illegal invocation",
    "[object Object] false true",
    "false true true",
    "false TypeError true",
];

#[test]
fn abstract_module_source_matches_node() {
    let plain = common::on_big_stack(|| run(SCRIPT, false));
    let stress = common::on_big_stack(|| run(SCRIPT, true));
    assert_eq!(plain, stress, "GC stress changed the result");
    assert_eq!(plain, Ok(EXPECTED.iter().map(|s| s.to_string()).collect()));
}
