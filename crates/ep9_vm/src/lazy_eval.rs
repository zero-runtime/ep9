//! (A1 EVAL-LAZY, lane L1; R37 section 5.6) Lazy eval units: the VM half.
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
//!                  E's scopes == U's scopes, or the pairs of function ids (Z7)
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
//! | Z7 | U can lack functions and scopes of E: those inside a function body that the front end did not parse (a skeleton unit, `ep9_frontend` `recognize`). [`Fit`] pairs the functions that function 0 makes, in their order; at the resolve of one its meta and the 2 chains of outer scopes are compared, each scope once per U | Only U's function 0 runs from U, so no closure of another function of U exists. A context of U that E's code can reach belongs to a scope on the outer chain of a closure that function 0 made. Once per U: else N first calls under N captured names cost N x N |

use core::cell::{Cell, OnceCell, RefCell};

use ep9_bytecode::{CompiledUnit, EvalContext, FunctionCtorKind, FunctionId, ScopeId, StringId};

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
    /// The pairs of U and E, when their tables differ (Z7). Set before `resolved`.
    pub fit: OnceCell<Fit>,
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
            fit: OnceCell::new(),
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
        match same_meta(&u.unit, &e.unit, fi.function_id as usize, rec.fit.get()) {
            Ok(id) => &e.infos[id],
            Err(m) => {
                drop(units);
                return Err(keep_failure(cx, rec, m));
            }
        }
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
    if !same_tables(&u.unit, &unit) {
        // An earlier try can have set it (its failure is kept, so none is left): the same pairs.
        let fit = Fit::new(&u.unit, &unit)?;
        rec.fit.get_or_init(|| fit);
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

/// U and E have the same scopes, with the same text at each slot name, and as many functions
/// (Z2): then a function has one id in both.
fn same_tables(u: &CompiledUnit, e: &CompiledUnit) -> bool {
    u.functions.len() == e.functions.len()
        && u.scopes == e.scopes
        && u.scopes
            .iter()
            .flat_map(|s| &s.slots)
            .all(|slot| same_name(u, slot.name, e, slot.name))
}

fn same_name(u: &CompiledUnit, a: StringId, e: &CompiledUnit, b: StringId) -> bool {
    let a = u.strings.get(a.index());
    a.is_some() && a == e.strings.get(b.index())
}

/// The pairs of a skeleton unit U with its eager unit E (Z7).
#[derive(Debug)]
pub(crate) struct Fit {
    /// E's id of function 0 and of each function that function 0 makes, by U's id; [`NONE`] for
    /// the others.
    functions: Box<[u32]>,
    /// E's id of each scope of U that a resolve compared, by U's id; [`NONE`] before.
    scopes: Box<[Cell<u32>]>,
}

/// No id: a unit has fewer than 2^32 - 1 functions, and scopes.
const NONE: u32 = u32::MAX;

#[cfg(test)]
std::thread_local! {
    /// The scopes that [`Fit::same_chain`] compared on this thread.
    pub(crate) static SCOPES_COMPARED: Cell<usize> = const { Cell::new(0) };
}

impl Fit {
    /// Both tables are in preorder, and U lacks only functions inside skipped bodies. Function 0
    /// makes none of these, so the n-th function that it makes is the same one in both; the
    /// resolve of a function compares its source range and the rest of its meta.
    pub(crate) fn new(u: &CompiledUnit, e: &CompiledUnit) -> Result<Fit, CompileFailure> {
        let mut functions = vec![NONE; u.functions.len()].into_boxed_slice();
        let (mut us, mut es) = (made_by_function_0(u), made_by_function_0(e));
        loop {
            match (us.next(), es.next()) {
                (Some(a), Some(b)) => functions[a as usize] = b,
                (None, None) => break,
                _ => return Err(internal("the eager unit lacks a function of the lazy unit")),
            }
        }
        if let Some(program) = functions.first_mut() {
            *program = 0;
        }
        Ok(Fit {
            functions,
            scopes: vec![Cell::new(NONE); u.scopes.len()].into_boxed_slice(),
        })
    }

    /// E's id of function `id` of U.
    fn function(&self, id: usize) -> Option<usize> {
        let j = *self.functions.get(id)?;
        (j != NONE).then_some(j as usize)
    }

    /// The outer scopes from `us` in U and from `es` in E are alike, scope by scope, up to the
    /// root: a context that U's function 0 made fits the code of E. It stops at a pair that an
    /// earlier walk compared. A walk that finds a difference leaves its pairs here too: the
    /// caller keeps that failure for all of U (Z4), so no later walk reads them.
    pub(crate) fn same_chain(
        &self,
        u: &CompiledUnit,
        mut us: Option<ScopeId>,
        e: &CompiledUnit,
        mut es: Option<ScopeId>,
    ) -> bool {
        while let (Some(x), Some(y)) = (us, es) {
            let (Some(a), Some(b), Some(seen)) = (
                u.scopes.get(x.index()),
                e.scopes.get(y.index()),
                self.scopes.get(x.index()),
            ) else {
                return false;
            };
            if seen.replace(y.0) == y.0 {
                return true;
            }
            #[cfg(test)]
            SCOPES_COMPARED.set(SCOPES_COMPARED.get() + 1);
            let same = a.kind == b.kind
                && a.flags == b.flags
                && a.slots.len() == b.slots.len()
                && a.slots
                    .iter()
                    .zip(&b.slots)
                    .all(|(x, y)| x.mode == y.mode && same_name(u, x.name, e, y.name));
            if !same {
                return false;
            }
            // An outer scope has a smaller id, so both walks end.
            (us, es) = (a.outer, b.outer);
        }
        us.is_none() && es.is_none()
    }
}

/// The ids of the functions that function 0 makes, in their order.
fn made_by_function_0(unit: &CompiledUnit) -> impl Iterator<Item = u32> + '_ {
    let functions = unit.functions.iter().zip(0u32..);
    functions.filter_map(|(f, id)| (f.parent == Some(FunctionId(0))).then_some(id))
}

/// The meta of function `id` of U is the same in E (Z2), with the same name text; its id in E.
/// `fit`: U is a skeleton unit (Z7), so ids differ and the scopes are compared here.
fn same_meta(
    u: &CompiledUnit,
    e: &CompiledUnit,
    id: usize,
    fit: Option<&Fit>,
) -> Result<usize, CompileFailure> {
    let in_e = |id: usize| fit.map_or(Some(id), |f| f.function(id));
    let pair = in_e(id).and_then(|j| Some((j, u.functions.get(id)?, e.functions.get(j)?)));
    let Some((j, a, b)) = pair else {
        return Err(internal(&format!("no function {id} in the eager unit")));
    };
    let name = |unit: &CompiledUnit, f: &ep9_bytecode::Function| {
        f.name.map(|n| unit.strings.get(n.index()).cloned())
    };
    let outer = match fit {
        None => a.outer_scope == b.outer_scope,
        Some(fit) => fit.same_chain(u, a.outer_scope, e, b.outer_scope),
    };
    let same = a.kind == b.kind
        && a.flags == b.flags
        && a.parent.and_then(|p| in_e(p.index())) == b.parent.map(FunctionId::index)
        && outer
        && a.source_start == b.source_start
        && a.source_end == b.source_end
        && a.parameter_count == b.parameter_count
        && a.length == b.length
        && name(u, a) == name(e, b);
    if same {
        Ok(j)
    } else {
        Err(internal(&format!(
            "function {id} has another meta in the eager unit"
        )))
    }
}
