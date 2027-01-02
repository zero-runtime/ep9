//! A guarded global object (`Cx::guard_global`): JS-level tests of the paths of the engine that reach the global
//! object of a realm by another way than a property access: declarations of sloppy `eval` code, names with no known
//! scope, strict stores and deletes, and the integrity levels. The hooks here are short forms of those of `node:vm`
//! (crates/ep9_rt/src/node/vm/context.rs, which has the whole rule of node): the sandbox first, then the object of the
//! realm.
//!
//! The expected lines are those of node v24.22.1 for `vm.runInContext(code, vm.createContext(sandbox))`. Each line
//! runs with and without a collection at each 13th allocation (each one makes a realm).

mod common;

use ep9_bytecode::EvalContext;
use ep9_frontend::{CodegenError, CompileError, CompileOptions, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    CompileFailure, CompileResult, CompilerHooks, Cx, GlobalHooks, Guarded, Isolate, IsolateConfig,
    JsArray, JsObject, JsResult, Local, PropertyDescriptor,
};

static HOOKS: GlobalHooks = GlobalHooks {
    own: |cx, of, key| {
        let s = sandbox(of);
        match cx.get_own_property(s, key)? {
            Some(d) => Ok(Some(d)),
            None => cx.get_own_property(of.inner, key),
        }
    },
    define: |cx, of, key, d| {
        let s = sandbox(of);
        Ok(cx.define_own_property(s, key, d)? && cx.define_own_property(of.inner, key, d)?)
    },
    has: |cx, of, key| {
        let s = sandbox(of);
        Ok(cx.has_property(s, key)? || cx.has_property(of.inner, key)?)
    },
    binds: |cx, of, key| {
        let s = sandbox(of);
        Ok(cx.has_property(s, key)? || cx.has_property(of.inner, key)?)
    },
    get: |cx, of, key, _| {
        let s = sandbox(of);
        for o in [s, of.inner] {
            if cx.has_property(o, key)? {
                return cx.get(o, key).map(Some);
            }
        }
        Ok(None)
    },
    set: |cx, of, key, v, _| {
        let s = sandbox(of);
        let read_only = |d: PropertyDescriptor<'_>| d.writable == Some(false);
        if cx.get_own_property(s, key)?.is_some_and(read_only)
            || cx.get_own_property(of.inner, key)?.is_some_and(read_only)
        {
            return Ok(false);
        }
        Ok(cx.set(s, key, v, false)? && cx.set(of.inner, key, v, false)?)
    },
    delete: |cx, of, key| {
        let s = sandbox(of);
        Ok(cx.delete(s, key)? && cx.delete(of.inner, key)?)
    },
    keys: |cx, of| keys(cx, of),
};

fn keys<'s>(cx: &mut Cx<'s>, of: &Guarded<'s>) -> JsResult<Local<'s, JsArray>> {
    let s = sandbox(of);
    cx.own_property_keys(s)
}

fn sandbox<'s>(of: &Guarded<'s>) -> Local<'s, JsObject> {
    of.data.as_object().expect("the sandbox")
}

fn failure(e: CodegenError) -> CompileFailure {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        e => CompileFailure::Internal(format!("{e:?}")),
    }
}

fn hook_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    ep9_frontend::compile_eval(source, ctx, CompileOptions::default()).map_err(failure)
}

fn hook_script(source: &str) -> CompileResult {
    // (the scripts of node:vm give their completion value)
    ep9_frontend::compile_script_with_completion(source, Strictness::Sloppy).map_err(failure)
}

static COMPILER: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: |_, _, _| Err(CompileFailure::Unsupported("Function".into())),
    compile_script: hook_script,
};

/// The result of each of `lines`, one script each, in a new context: as text, or the error.
fn run(lines: &'static [&'static str], stress: bool) -> Vec<String> {
    common::on_big_stack(move || {
        let mut iso = Isolate::new(IsolateConfig {
            heap: HeapConfig {
                gc_stress: if stress { 13 } else { 0 },
                verify_after_gc: stress,
                ..HeapConfig::default()
            },
            builtins: Some(&ep9_builtins::TABLE),
            compiler: Some(&COMPILER),
            ..IsolateConfig::default()
        })
        .expect("an isolate");
        let mut out = Vec::new();
        for line in lines {
            let r = iso.with_cx(|cx| {
                let s = cx.new_object();
                let fixed = PropertyDescriptor::data(Local::int32(1), false, true, false);
                cx.define_property_or_throw(s, "ro", fixed)?;
                cx.set(s, "here", Local::int32(7), true)?;
                let above = cx.new_object();
                cx.set(above, "far", Local::int32(3), true)?;
                cx.set_prototype_of(s, above)?;
                let inner = cx.create_realm()?;
                let guarded = cx.guard_global(inner, &HOOKS, s).expect("a realm");
                let v = cx.evaluate_script_in(guarded, line, "guarded.js")?;
                let own: Vec<String> = ["v", "f", "q", "far", "ro"]
                    .into_iter()
                    .filter(|name| cx.has_own_property(s, *name).unwrap_or(false))
                    .map(str::to_owned)
                    .collect();
                Ok(format!("{} [{}]", cx.to_rust_string(v)?, own.join(",")))
            });
            out.push(r.unwrap_or_else(|e| e.message));
            iso.verify_heap().expect("a valid heap");
        }
        out
    })
}

fn check(cases: &'static [(&'static str, &'static str)]) {
    let lines: &'static [&'static str] = Box::leak(
        cases
            .iter()
            .map(|(code, _)| *code)
            .collect::<Box<[&'static str]>>(),
    );
    for stress in [false, true] {
        let got = run(lines, stress);
        for ((code, want), got) in cases.iter().zip(got) {
            assert_eq!(&got, want, "{code:?}, stress {stress}");
        }
    }
}

/// A `var` and a function of sloppy `eval` code are properties of the sandbox too. (These went past the hooks: an
/// assertion in a debug build, a wrong answer in the others.)
#[test]
fn eval_code_declares_in_the_sandbox() {
    check(&[
        ("eval('var v = 1'); v + typeof this.v", "1number [v,ro]"),
        (
            "eval('var v'); typeof v + ('v' in this)",
            "undefinedtrue [ro]",
        ),
        (
            "eval('function f() { return 5 }'); f() + this.f()",
            "10 [f,ro]",
        ),
        ("eval('{ function q() { return 6 } }'); q()", "6 [q,ro]"),
        ("eval('var here'); here", "7 [ro]"),
        (
            "eval('var v = 2; eval(\"var q = v + 1\")'); q",
            "3 [v,q,ro]",
        ),
        (
            "(function () { eval('var v = 1') })(); typeof v",
            "undefined [ro]",
        ),
    ]);
}

/// A name of `eval` code has no known scope: the strict store looks where the read looks.
#[test]
fn a_strict_store_finds_what_a_read_finds() {
    check(&[
        ("'use strict'; eval('far = 2'); far", "2 [far,ro]"),
        ("'use strict'; far = 2; far", "2 [far,ro]"),
        (
            "'use strict'; eval('none = 2')",
            "ReferenceError: none is not defined",
        ),
        (
            "'use strict'; none = 2",
            "ReferenceError: none is not defined",
        ),
        ("eval('none = 2'); none", "2 [ro]"),
        ("eval('typeof none')", "undefined [ro]"),
        ("with ({}) { far = 4 } far", "4 [far,ro]"),
    ]);
}

/// The texts of V8 for a store and a delete that the global object refuses.
#[test]
fn a_refused_store_has_the_text_of_v8() {
    check(&[
        (
            "'use strict'; ro = 2",
            "TypeError: Cannot redefine property: ro",
        ),
        (
            "'use strict'; this.ro = 2",
            "TypeError: Cannot redefine property: ro",
        ),
        ("ro = 2; this.ro = 3; ro", "1 [ro]"),
        (
            "'use strict'; NaN = 1",
            "TypeError: Cannot assign to read only property 'NaN' of object '[object Object]'",
        ),
        (
            "'use strict'; this.NaN = 1",
            "TypeError: Cannot assign to read only property 'NaN' of object '[object global]'",
        ),
        ("'use strict'; delete this.ro", "false [ro]"),
        (
            "'use strict'; delete this.NaN",
            "TypeError: Cannot delete property 'NaN' of [object global]",
        ),
        ("delete this.NaN", "false [ro]"),
        (
            "'use strict'; delete this.here + typeof here",
            "trueundefined [ro]",
        ),
    ]);
}

/// V8 refuses an integrity level for an object with interceptors, and changes nothing.
#[test]
fn a_guarded_global_object_stays_extensible() {
    check(&[
        ("Object.freeze(this)", "TypeError: Cannot freeze"),
        ("Object.seal(this)", "TypeError: Cannot seal"),
        (
            "Object.preventExtensions(this)",
            "TypeError: Cannot prevent extensions",
        ),
        ("Reflect.preventExtensions(this)", "false [ro]"),
        (
            "try { Object.freeze(this) } catch {} v = 1; v + String(Object.isExtensible(this))",
            "1true [v,ro]",
        ),
    ]);
}
