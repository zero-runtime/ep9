//! (A1 EVAL-LAZY prototype, lane L1; R37 section 5.6) Lazy eval units: the VM half.
//!
//! With [`Isolate::set_lazy_eval_hooks`](crate::Isolate::set_lazy_eval_hooks), eval code and
//! (with `compile_function`) `Function()` texts compile through the lazy hook
//! (`abi/script.rs` `compile_cached`). A unit it marks `lazy` (U) has function 0 as the eager
//! unit has it, and stubs for the other functions. U's load marks the stubs' slots
//! [`LAZY`](crate::dispatch::LAZY) and keeps a [`LazyRecord`]: the compile input. U's
//! function 0 runs and makes closures of stubs; the first call of one compiles the same input
//! with the eager hook (unit E, through the eval cache with today's key), loads E once per U,
//! and points the closure at E's function (`object::set_function_info`). From then on the
//! closure is a closure of E.
//!
//! ```text
//! call of a closure f, f's info a U stub (kind LAZY: not Interp, so every path goes cold)
//!   slow::call (Call*, Construct* of bytecode)       resolve, then the bytecode path
//!   call::call_bytecode (every call from Rust)        call_lazy_from_rust: f, this, new.target
//!                                                     and the arguments to the scratch area,
//!                                                     resolve, call_bytecode with E's info
//!   call::construct_function_object                   reaches call_bytecode (above), whose
//!                                                     copy holds the receiver too
//! resolve(f) (GC point)
//!   failed?        a new error of the kept failure (every call)
//!   not resolved   E = eval_cache::get(key) or the eager hook; a failure is kept
//!                  E's scopes == U's scopes, or Internal (kept)
//!                  LoadedUnit::load(E): U's file, receiver flags, private names, referrer
//!                  push; keep the key (a miss); resolved = E's index
//!   the meta of f's function in U == in E, or Internal (kept)
//!   set_function_info(f, E's info): f is a closure of E
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | Z1 | A stub never runs: its kind byte is [`LAZY`](crate::dispatch::LAZY) from the load on, and a closure leaves the stub only by `resolve` | `LAZY != Interp`: ops.rs `call_fast` and `callee_runs_here`, construct_ic.rs, `forward_target`, `runs_bytecode` send it cold; the cold paths resolve. A stub body is `LdaUndefined; Throw` (fail-loud) |
//! | Z2 | Every function that runs is E's, the eager compile of the same input | The key and the hook are the eager path's; the scope table and the closure's meta are checked equal |
//! | Z3 | E loads once per U | `LazyRecord::resolved` |
//! | Z4 | A failure of the eager compile throws at each call, the same error | `LazyRecord::failed`; no second compile |
//! | Z5 | `resolve` is a GC point: the callee, the receiver and the arguments are rooted (caller registers in slow::call, before a construct's receiver exists; the scratch area copy in call_bytecode) | The two resolve sites (picture above) |
//! | Z6 | The eval code's own contexts are U's and E's | `LoadedUnit::same_code` in the private-name walks |

use core::cell::{Cell, RefCell};

use ep9_bytecode::{CompiledUnit, EvalContext, FunctionCtorKind};

use crate::compiler::CompileFailure;
use crate::conv::Res;
use crate::error::{not_implemented, throw_error};
use crate::eval_cache::{self, Form, Key};
use crate::interp::Cx;
use crate::object;
use crate::realm;
use crate::runtime::ErrorKind;
use crate::unit::{FunctionInfo, LoadedUnit};

/// The compile input of a lazy unit, but its text: the eval text is U's embedded source (the
/// front end refuses lazy without it and for a text with U+FDD0, so the shim text and the
/// source are the same text).
#[derive(Debug)]
pub(crate) enum LazyInput {
    /// Direct eval: the key's form part.
    Direct {
        ctx: EvalContext,
        function: (u32, u32),
        position: u64,
    },
    /// Indirect eval.
    Indirect,
    /// The `Function` constructor family: the kind, the parameter text and the body.
    Function {
        kind: FunctionCtorKind,
        params: Box<str>,
        body: Box<str>,
    },
}

/// The record of a lazy unit (`LoadedUnit::lazy`).
#[derive(Debug)]
pub(crate) struct LazyRecord {
    pub input: LazyInput,
    /// The realm part of the key (REALM record bits; compared for equality only). A closure
    /// of U holds U's realm, so it lives while a resolve can run.
    pub realm: u64,
    /// The script part of the key.
    pub script: u32,
    /// The index of E in `Runtime::units`, once loaded.
    pub resolved: Cell<Option<u32>>,
    /// The failure of the eager compile, or of a check (Z4).
    pub failed: RefCell<Option<CompileFailure>>,
}

impl LazyRecord {
    pub(crate) fn new(input: LazyInput, realm: u64, script: u32) -> LazyRecord {
        LazyRecord {
            input,
            realm,
            script,
            resolved: Cell::new(None),
            failed: RefCell::new(None),
        }
    }
}

/// Points the closure `f` (a stub of a lazy unit: kind [`LAZY`](crate::dispatch::LAZY)) at
/// the function of the eager unit, loading that unit at the first resolve of the lazy unit,
/// and returns its info. In `f`'s realm. GC point (the compile and the load); the caller
/// keeps `f` and its call's values rooted (Z5).
#[cold]
#[inline(never)]
pub(crate) fn resolve<'a>(cx: &mut Cx, f: u64) -> Res<&'a FunctionInfo> {
    let saved = realm::enter_realm_of(cx, f);
    let r = resolve_in(cx, f);
    realm::leave(cx, saved);
    r
}

fn resolve_in<'a>(cx: &mut Cx, f: u64) -> Res<&'a FunctionInfo> {
    let fi = object::function_info(f);
    let Some(u) = fi.loaded_unit() else {
        return Err(throw_failure(cx, internal("a lazy stub with no unit")));
    };
    let Some(rec) = u.lazy.get() else {
        return Err(throw_failure(
            cx,
            internal("a lazy stub of a unit with no record"),
        ));
    };
    let failed = rec.failed.borrow().clone();
    if let Some(e) = failed {
        return Err(throw_failure(cx, e));
    }
    let index = match rec.resolved.get() {
        Some(i) => i,
        None => match load_eager(cx, u, rec) {
            Ok(i) => i,
            Err(e) => return Err(keep_failure(cx, rec, e)),
        },
    };
    let rt = cx.rt();
    let info: *const FunctionInfo = {
        let units = rt.units.borrow();
        let e = &units[index as usize];
        if let Err(m) = same_meta(&u.unit, &e.unit, fi.function_id as usize) {
            drop(units);
            return Err(keep_failure(cx, rec, m));
        }
        &e.infos[fi.function_id as usize]
    };
    object::set_function_info(f, info);
    // SAFETY: a LoadedUnit lives in its Box until the isolate drops (`Runtime::units` only
    // grows), so its infos outlive every cell of the isolate (as `object::function_info`).
    Ok(unsafe { &*info })
}

/// Compiles and loads E for the lazy unit `u` (Z2, Z3); its index. GC point.
fn load_eager(cx: &mut Cx, u: &LoadedUnit, rec: &LazyRecord) -> Result<u32, CompileFailure> {
    let rt = cx.rt();
    let Some(hooks) = rt.compiler else {
        return Err(internal("a lazy unit with no compiler hooks"));
    };
    let default = EvalContext::default();
    let (form, text, hook) = match &rec.input {
        LazyInput::Direct {
            ctx,
            function,
            position,
        } => (
            Form::Direct {
                ctx,
                function: *function,
                position: *position,
            },
            u.unit.source.as_deref(),
            hooks.compile_eval as usize,
        ),
        LazyInput::Indirect => (
            Form::Indirect,
            u.unit.source.as_deref(),
            hooks.compile_eval as usize,
        ),
        LazyInput::Function { kind, params, body } => (
            Form::Function {
                kind: *kind,
                params,
            },
            Some(&**body),
            hooks.compile_function as usize,
        ),
    };
    let Some(text) = text else {
        return Err(internal("a lazy eval unit with no source"));
    };
    let compile = || match &rec.input {
        LazyInput::Direct { ctx, .. } => (hooks.compile_eval)(text, ctx),
        LazyInput::Indirect => (hooks.compile_eval)(text, &default),
        LazyInput::Function { kind, params, body } => (hooks.compile_function)(*kind, params, body),
    };
    let (unit, key) = if crate::call::human_fast_paths(rt) {
        let key = Key::new(form, text, rec.realm, rec.script, hook);
        match eval_cache::get(rt, &key) {
            Some((unit, _, lazy)) => {
                debug_assert!(!lazy, "an eager key gave a lazy unit");
                (unit, None)
            }
            None => (compile()?, Some(key)),
        }
    } else {
        (compile()?, None)
    };
    same_scopes(&u.unit, &unit)?;
    if unit.functions.len() != u.unit.functions.len() {
        return Err(internal("the eager unit has another function count"));
    }
    let index = u32::try_from(rt.units.borrow().len()).expect("fewer than 2^32 units");
    // GC point (the unit's strings and constants); `u` is in its Box (it does not move).
    let mut e = LoadedUnit::load(rt, unit, u.file.clone(), index);
    e.eval_receiver = u.eval_receiver;
    e.eval_private = u.eval_private.clone();
    e.script_or_module = u.script_or_module.as_ref().map(|r| r.twin(rt));
    e.lazy_twin = Some(u.index);
    rt.units.borrow_mut().push(e);
    if let Some(key) = key {
        eval_cache::keep(rt, &key, index);
    }
    rec.resolved.set(Some(index));
    Ok(index)
}

/// Keeps `e` in `rec` (Z4) and throws it.
fn keep_failure(cx: &mut Cx, rec: &LazyRecord, e: CompileFailure) -> ep9_value::Throw {
    *rec.failed.borrow_mut() = Some(e.clone());
    throw_failure(cx, e)
}

fn internal(m: &str) -> CompileFailure {
    CompileFailure::Internal(format!("lazy eval: {m}"))
}

/// The error of a compile failure, as `Cx::compile_with` throws it (D7).
fn throw_failure(cx: &mut Cx, f: CompileFailure) -> ep9_value::Throw {
    match f {
        CompileFailure::Syntax(m) => throw_error(cx, ErrorKind::SyntaxError, &m),
        CompileFailure::Range(m) => throw_error(cx, ErrorKind::RangeError, &m),
        CompileFailure::Unsupported(what) => not_implemented(cx, &format!("unsupported: {what}")),
        CompileFailure::Internal(m) => {
            throw_error(cx, ErrorKind::Error, &format!("ep9 internal error: {m}"))
        }
    }
}

/// U's and E's scope tables are the same (Z2): the same scopes, and the same text at each slot
/// name.
fn same_scopes(u: &CompiledUnit, e: &CompiledUnit) -> Result<(), CompileFailure> {
    let names_equal = || {
        u.scopes.iter().flat_map(|s| &s.slots).all(|slot| {
            u.strings.get(slot.name.index()).is_some()
                && u.strings.get(slot.name.index()) == e.strings.get(slot.name.index())
        })
    };
    if u.scopes == e.scopes && names_equal() {
        Ok(())
    } else {
        Err(internal("the eager unit has another scope table"))
    }
}

/// The meta of function `id` is the same in U and E (Z2), with the same name text.
fn same_meta(u: &CompiledUnit, e: &CompiledUnit, id: usize) -> Result<(), CompileFailure> {
    let (Some(a), Some(b)) = (u.functions.get(id), e.functions.get(id)) else {
        return Err(internal(&format!("no function {id} in the eager unit")));
    };
    let name = |unit: &CompiledUnit, f: &ep9_bytecode::Function| {
        f.name.map(|n| unit.strings.get(n.index()).cloned())
    };
    let same = a.kind == b.kind
        && a.flags == b.flags
        && a.parent == b.parent
        && a.outer_scope == b.outer_scope
        && a.source_start == b.source_start
        && a.source_end == b.source_end
        && a.parameter_count == b.parameter_count
        && a.length == b.length
        && name(u, a) == name(e, b);
    if same {
        Ok(())
    } else {
        Err(internal(&format!(
            "function {id} has another meta in the eager unit"
        )))
    }
}
