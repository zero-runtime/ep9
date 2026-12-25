//! (A1 EVAL-LAZY, lane L1; R37 section 5.6) Lazy eval units: the VM half.
//!
//! With [`Isolate::set_lazy_eval_hooks`](crate::Isolate::set_lazy_eval_hooks), eval code and
//! (with `compile_function`) `Function()` texts compile through the lazy hook
//! (`abi/script.rs` `compile_cached`). A unit it marks `lazy` (U) has function 0 as the eager
//! unit has it, and stubs for the other functions. U's load gives the stubs' slots the kind
//! [`LAZY`](crate::dispatch::LAZY) and keeps a [`LazyRecord`]. U's function 0 runs and makes
//! closures of stubs. At the first call of one, the VM asks the hook
//! [`compile_one`](crate::LazyEvalHooks::compile_one) for a fragment unit (F) with that function
//! alone, whose inner functions are stubs again. If the hook gives none, or when enough of the
//! text was compiled in pieces ([`Spent`]), the VM compiles the same input with the eager hook
//! (unit E, through the eval cache with the eager key), and every stub left gets its function
//! from E.
//!
//! ```text
//! text      U                      F of g                 F of h                  E (only if needed)
//!   g {     0 runs                 0 never runs           0 never runs            0 never runs
//!     h {}  1 stub g --compiled--> 1 g, runs              1 h, runs               1 g
//!   }                              2 stub h --compiled--> 2.. stubs inside h      2 h
//!   k {}    2 stub k --compiled----------------------------------------------->   3 k, runs
//! ```
//!
//! ```text
//! call of a closure f, f's info a stub (kind LAZY: not Interp, so every path goes cold)
//!   slow::call (Call*, Construct* of bytecode)       resolve, then the bytecode path
//!   call::call_bytecode (every call from Rust)        call_lazy_from_rust: f, this, new.target
//!                                                     and the arguments to the scratch area,
//!                                                     resolve, call_bytecode with the new info
//!   call::construct_function_object                   reaches call_bytecode (above), whose
//!                                                     copy holds the receiver too
//! resolve(f) (GC point)
//!   the stub is compiled?   take the info in its slot
//!   E failed?               a new error of the kept failure (every call)
//!   E is not loaded, and the text is not over the bound:
//!     a fragment that an earlier load of this text got, else compile_one(stub)
//!       function 1 of it is the stub's function (Q1), or the fragment is dropped
//!       load F: U's file, private names, referrer; the receiver flags of F's context
//!     none: go on with E
//!   E                       eval_cache::get(key) or the eager hook, load, or a kept failure
//!     the stub's function in E: the ids of its unit's functions in E (Z7), equal meta
//!   the slot of the stub keeps the info; set_function_info(f, info)
//! CreateClosure of a compiled stub    a closure of the compiled function at once
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | Z1 | A stub never runs: its kind byte is [`LAZY`](crate::dispatch::LAZY) from the load on, and a closure leaves the stub only by `resolve` | `LAZY != Interp`: ops.rs `call_fast` and `callee_runs_here`, construct_ic.rs, `forward_target`, `runs_bytecode` send it cold; the cold paths resolve. A stub is known by its body, `LdaUndefined; Throw` ([`is_stub`], fail-loud) |
//! | Z2 | Every function that runs is the one of the eager compile: E's own, or a fragment's, whose bytecode equals it (Q2, the front end's rule) | The key and the hook of E are the eager path's. The meta and the outer scopes are checked for both |
//! | Z3 | A stub compiles once per U: its slot keeps the compiled function ([`compiled`](crate::dispatch::DispatchSlot::compiled)). So does E ([`LazyCode::whole`]) | One source function has one FunctionInfo that runs, so one feedback vector and one template object per site |
//! | Z4 | A failure of the eager compile throws at each call of a stub that is left, the same error. The functions that have a fragment go on | [`LazyCode::failed`]; no second compile. `compile_one` has no errors: it gives none, and E's compile has the error |
//! | Z5 | `resolve` is a GC point: the callee, the receiver and the arguments are rooted (caller registers in slow::call, before a construct's receiver exists; the scratch area copy in call_bytecode) | The two resolve sites (picture above) |
//! | Z6 | U, its fragments and E are one eval code: one [`LoadedUnit::code`], one referrer, one private name list, one line table | `LoadedUnit::same_code` in the private-name walks; the sites of stack traces name `code` |
//! | Z7 | U can lack functions and scopes of E: those inside a function body that the front end did not parse (a skeleton unit, `ep9_frontend` `recognize`); a fragment has only its function and what is right inside. [`Fit`] pairs the functions that the compiled functions of U make, in their order ([`Fit::new`]); a fragment's functions by source range and kind ([`Fit::of_fragment`]). At a function's resolve its meta and the 2 chains of outer scopes are compared, each scope once per unit | Only the compiled functions of U run from U (function 0, and those that compile with the code around them), so no closure of another function of U exists. A context that E's code can reach belongs to a scope on the outer chain of a closure that a compiled function of U or a fragment's function made, and that chain is equal. Once per unit: else N first calls under N captured names cost N x N |
//! | Z8 | A second load of a kept text (an eval cache hit) copies the fragments that the first one got, and goes to E at once if the first one did | [`Reuse`]; the answer of `compile_one` is a function of the request (Q4), and the key of the hit is every input of it |

use core::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use ep9_bytecode::{
    CompiledUnit, EvalContext, FragmentUnit, Function, FunctionCtorKind, FunctionId, FunctionKind,
    FunctionRequest, Scope, ScopeId, SlotNames, StringId, UnitString, VerifiedUnit, is_stub,
};

use crate::compiler::CompileFailure;
use crate::conv::Res;
use crate::error::{not_implemented, throw_error};
use crate::eval_cache::{self, Form, Key};
use crate::interp::Cx;
use crate::object;
use crate::realm;
use crate::runtime::{ErrorKind, Runtime};
use crate::unit::{EvalReceiver, FunctionInfo, LoadedUnit};

/// The compile input of a lazy unit, but its context and its text: the eval text is U's embedded
/// source (the front end refuses lazy without it and for a text with U+FDD0, so the shim text and
/// the source are the same text, and no lazy unit has lone surrogates to keep).
#[derive(Debug)]
pub(crate) enum LazyInput {
    /// Direct eval: the key's form part.
    Direct { function: (u32, u32), position: u64 },
    /// Indirect eval.
    Indirect,
    /// The `Function` constructor family: the kind, the parameter text and the body. Its stubs
    /// always take E: a request cannot tell this unit from one of an eval of the same text.
    Function {
        kind: FunctionCtorKind,
        params: Box<str>,
        body: Box<str>,
    },
    /// A file (a script or a module; `ep9_frontend` `file.rs`): the unit came from the host. E comes
    /// from [`compile_one`](crate::LazyEvalHooks::compile_one) for function 0 (Q7 of
    /// `ep9_bytecode::function_request`).
    File,
}

/// One lazy eval code: what U, its fragments and E share.
#[derive(Debug)]
pub(crate) struct LazyCode {
    input: LazyInput,
    /// The context of the compile; the default for indirect eval and `Function()`.
    context: EvalContext,
    /// The realm part of the key (REALM record bits; compared for equality only). A closure
    /// of U holds U's realm, so it lives while a resolve can run.
    realm: u64,
    /// The script part of the key.
    script: u32,
    /// What the fragments cost so far.
    spent: Spent,
    /// The index of E in `Runtime::units`, once loaded.
    whole: Cell<Option<u32>>,
    /// The failure of the eager compile, or of a check of E (Z4).
    failed: RefCell<Option<CompileFailure>>,
}

/// The record of a unit with stubs, U or a fragment (`LoadedUnit::lazy`).
#[derive(Debug)]
pub(crate) struct LazyRecord {
    code: Rc<LazyCode>,
    /// For a fragment: where it comes from.
    fragment: Option<Fragment>,
    /// The fragments of this unit's functions.
    kept: Kept,
    /// The pairs of this unit and E (Z7); `None` inside when the tables of U and E are the same,
    /// so the ids too. Set at the first resolve from E.
    fit: OnceCell<Option<Fit>>,
    /// For the requests into this unit.
    names: SlotNames,
}

/// Where a fragment comes from.
#[derive(Debug)]
struct Fragment {
    /// The unit that has the stub, and the function id of the stub there.
    unit: u32,
    stub: u32,
    /// [`FragmentUnit::context`].
    context: EvalContext,
}

/// Per function of a unit: the index in `Runtime::units` of the first unit that was loaded for
/// its fragment, 0 for none (unit 0 is not one: U is older). All loads of copies of the unit
/// share it. The units stay loaded until the isolate drops, so this keeps 4 bytes per function
/// more, and the entry of the eval cache holds nothing for it.
type Kept = Rc<[Cell<u32>]>;

/// What a load of a kept unit takes from the earlier one (Z8).
#[derive(Debug)]
pub(crate) struct Reuse {
    kept: Kept,
    whole: bool,
}

/// What the fragments of one eval code cost. Over the bound, the rest of the text comes from E:
/// a text that runs whole then costs its eager compile and a part more, not a load per function
/// and a scan of its bytes per level of nesting.
///
/// ```text
/// text  g { .. h { .. } .. }     fragment of g:  read = all of g    own = g without h
/// ```
#[derive(Debug, Default)]
struct Spent {
    functions: Cell<u32>,
    /// The bytes of the functions, without the stubs inside them.
    own: Cell<usize>,
    /// The bytes of the functions with all that is inside: the front end reads them at each
    /// level of nesting. And the scopes around them ([`cost_around`]).
    read: Cell<usize>,
}

/// The most functions of one eval code that compile alone.
pub(crate) const MAX_FUNCTIONS: u32 = 256;

impl Spent {
    /// Whether one more function of a text of `text` bytes may compile alone: the functions so
    /// far are few, they are up to a quarter of the text or more than half of it (then the rest
    /// is less than a second compile of the whole), and the front end did not read the text more
    /// than 4 times for them.
    fn allows(&self, text: usize) -> bool {
        let own = self.own.get();
        self.functions.get() < MAX_FUNCTIONS
            && (own <= text / 4 || own > text / 2)
            && self.read.get() / 4 <= text
    }

    /// Counts the fragment `one` of the stub `id` of `u`.
    fn add(&self, u: &CompiledUnit, id: u32, one: &CompiledUnit) {
        let bytes = |f: &Function| (f.source_end - f.source_start) as usize;
        let stubs = one.functions[2..].iter().filter(|f| is_stub(f));
        let own = own_bytes(&one.functions[1], stubs.map(bytes).sum());
        self.functions.set(self.functions.get() + 1);
        self.own.set(self.own.get() + own);
        let around = cost_around(u, u.functions[id as usize].outer_scope);
        self.read
            .set(self.read.get() + bytes(&one.functions[1]) + around);
    }
}

/// What the scopes of `u` from `inner` outwards cost a compile of one function in them, as bytes
/// of text that the front end reads. It looks at each of them for each function, and the fragment
/// keeps a copy of them (some 160 bytes for a scope, 8 for a slot).
///
/// | | Bytes of text |
/// |---|---|
/// | A scope | 32 |
/// | A slot | 2 |
/// | 4 bytes of the name of a slot | 1 |
fn cost_around(u: &CompiledUnit, inner: Option<ScopeId>) -> usize {
    let name = |id: StringId| u.strings.get(id.index()).map_or(0, UnitString::len);
    let mut cost = 0;
    let mut at = inner;
    // An outer scope has a smaller id, so the walk ends.
    while let Some(s) = at.and_then(|s| u.scopes.get(s.index())) {
        let names: usize = s.slots.iter().map(|slot| name(slot.name)).sum();
        cost += 32 + 2 * s.slots.len() + names / 4;
        at = s.outer;
    }
    cost
}

/// The bytes of `f` without the `stubs` bytes inside it. The range of a class constructor is its
/// whole class (`Function.prototype.toString`): there the positions of its code tell its size.
fn own_bytes(f: &Function, stubs: usize) -> usize {
    use FunctionKind::{ClassConstructor, ClassFieldsInitializer, DerivedConstructor};
    if matches!(
        f.kind,
        ClassConstructor | DerivedConstructor | ClassFieldsInitializer
    ) {
        let at = || f.positions.iter().map(|p| p.source_offset);
        let (first, last) = (at().min().unwrap_or(0), at().max().unwrap_or(0));
        return (last - first) as usize;
    }
    ((f.source_end - f.source_start) as usize).saturating_sub(stubs)
}

impl LazyRecord {
    /// The record of a new U with `functions` functions. `reuse`: it is a copy of a kept one.
    pub(crate) fn new(
        input: LazyInput,
        context: EvalContext,
        (realm, script): (u64, u32),
        functions: usize,
        reuse: Option<Reuse>,
    ) -> LazyRecord {
        let spent = Spent::default();
        if reuse.as_ref().is_some_and(|r| r.whole) {
            spent.functions.set(MAX_FUNCTIONS);
        }
        LazyRecord {
            code: Rc::new(LazyCode {
                input,
                context,
                realm,
                script,
                spent,
                whole: Cell::new(None),
                failed: RefCell::new(None),
            }),
            fragment: None,
            kept: reuse.map_or_else(|| nothing_kept(functions), |r| r.kept),
            fit: OnceCell::new(),
            names: SlotNames::default(),
        }
    }

    /// What an eval cache hit on this unit hands to the new one (Z8).
    pub(crate) fn reuse(&self) -> Reuse {
        Reuse {
            kept: Rc::clone(&self.kept),
            whole: self.code.whole.get().is_some(),
        }
    }

    /// The context of the requests into this unit.
    fn context(&self) -> &EvalContext {
        let fragment = self.fragment.as_ref();
        fragment.map_or(&self.code.context, |f| &f.context)
    }

    /// Whether this is the record of a fragment.
    pub(crate) fn is_fragment(&self) -> bool {
        self.fragment.is_some()
    }
}

fn nothing_kept(functions: usize) -> Kept {
    (0..functions).map(|_| Cell::new(0)).collect()
}

/// A unit of a file that has stubs gets its record, before its function 0 runs. The host gives such
/// a unit only to an isolate with the lazy hooks. (Every other unit has no stub: the walk looks at 2
/// bytes of each function.)
pub(crate) fn begin_file(u: &LoadedUnit) {
    if !u.unit.functions.iter().skip(1).any(is_stub) {
        return;
    }
    mark_stubs(u, 1);
    let functions = u.unit.functions.len();
    let context = EvalContext::default();
    let record = LazyRecord::new(LazyInput::File, context, (0, 0), functions, None);
    let _ = u.lazy.set(Box::new(record));
}

/// Gives the stubs of `u` from function `first` on the slot kind of a stub (Z1), before any
/// closure of them exists.
pub(crate) fn mark_stubs(u: &LoadedUnit, first: usize) {
    for (info, f) in u.infos.iter().zip(&u.unit.functions).skip(first) {
        if is_stub(f) {
            info.slot.mark_lazy();
        }
    }
}

/// The info for a new closure of the function of `info`: the compiled function of a stub that has
/// one (Z3). So a function that runs often and makes closures of a stub does not resolve each.
#[inline(always)]
pub(crate) fn info_for_closure(info: &FunctionInfo) -> *const FunctionInfo {
    if info.slot.is_lazy()
        && let Some(compiled) = info.slot.compiled()
    {
        return compiled.as_ptr();
    }
    info
}

/// Points the closure `f` (a stub of a lazy unit: kind [`LAZY`](crate::dispatch::LAZY)) at its
/// compiled function, which the first resolve of the stub compiles and loads, and returns its
/// info. In `f`'s realm. GC point (the compile and the load); the caller keeps `f` and its call's
/// values rooted (Z5).
#[cold]
#[inline(never)]
pub(crate) fn resolve<'a>(cx: &mut Cx, f: u64) -> Res<&'a FunctionInfo> {
    let stub = object::function_info(f);
    let info = if let Some(info) = stub.slot.compiled() {
        info.as_ptr().cast_const()
    } else {
        let saved = realm::enter_realm_of(cx, f);
        let r = compile(cx, stub);
        realm::leave(cx, saved);
        r?
    };
    object::set_function_info(f, info);
    // SAFETY: a LoadedUnit lives in its Box until the isolate drops (`Runtime::units` only
    // grows), so its infos outlive every cell of the isolate (as `object::function_info`).
    Ok(unsafe { &*info })
}

/// Compiles the function of `stub` and keeps its info in the slot of the stub (Z3). GC point.
fn compile(cx: &mut Cx, stub: &FunctionInfo) -> Res<*const FunctionInfo> {
    let Some(u) = stub.loaded_unit() else {
        return Err(throw_failure(cx, internal("a lazy stub with no unit")));
    };
    let Some(rec) = u.lazy.get() else {
        return Err(throw_failure(
            cx,
            internal("a lazy stub of a unit with no record"),
        ));
    };
    let failed = rec.code.failed.borrow().clone();
    if let Some(e) = failed {
        return Err(throw_failure(cx, e));
    }
    let (rt, id) = (cx.rt(), stub.function_id);
    let alone = match rec.code.whole.get() {
        None => load_fragment(rt, u, rec, id),
        Some(_) => None,
    };
    let place = match alone {
        Some(unit) => Ok((unit, 1)),
        None => find_in_whole(rt, u, rec, id),
    };
    match place {
        Ok((unit, function)) => {
            let units = rt.units.borrow();
            let info = &units[unit as usize].infos[function];
            stub.slot.set_compiled(info);
            Ok(info)
        }
        Err(e) => {
            *rec.code.failed.borrow_mut() = Some(e.clone());
            Err(throw_failure(cx, e))
        }
    }
}

/// Loads the fragment of the stub `id` of `u`: its index. `None`: the function comes from E,
/// because the text is over the bound, or the hook gave no unit, or one of another function (a
/// bug of the front end: E is right all the same). GC point.
fn load_fragment(rt: &Runtime, u: &LoadedUnit, rec: &LazyRecord, id: u32) -> Option<u32> {
    let code = &rec.code;
    let text = u.unit.source.as_deref()?;
    let allowed = match code.input {
        // A file runs functions as long as the program runs: the bound of an eval text would take
        // the whole of a large file for a few of them. So nothing counts them (`Spent`). What the
        // front end reads again for all of them has a bound at the load (L7 of its `file.rs`).
        LazyInput::File => true,
        LazyInput::Function { .. } => false,
        LazyInput::Direct { .. } | LazyInput::Indirect => code.spent.allows(text.len()),
    };
    if !allowed {
        return None;
    }
    let compile_one = crate::host::lazy_eval_hooks(rt)?.compile_one?;
    let place = &rec.kept[id as usize];
    let (FragmentUnit { unit, context }, kept) = match place.get() {
        0 => {
            let one = compile_one(&FunctionRequest {
                unit: &u.unit,
                function: FunctionId(id),
                context: rec.context(),
                names: &rec.names,
            })?;
            let fits = answers(&u.unit, id, &one.unit);
            debug_assert!(fits, "the fragment of function {id} is of another function");
            if !fits {
                return None;
            }
            let kept = nothing_kept(one.unit.functions.len());
            (one, kept)
        }
        index => copy_of(rt, index)?,
    };
    if !matches!(code.input, LazyInput::File) {
        code.spent.add(&u.unit, id, &unit);
    }
    let record = LazyRecord {
        code: Rc::clone(code),
        fragment: Some(Fragment {
            unit: u.index,
            stub: id,
            context,
        }),
        kept,
        fit: OnceCell::new(),
        names: SlotNames::default(),
    };
    let index = load(rt, unit, u, Some(record));
    if place.get() == 0 {
        place.set(index);
    }
    Some(index)
}

/// A copy of the loaded fragment `index`, and the fragments of its stubs (Z8).
fn copy_of(rt: &Runtime, index: u32) -> Option<(FragmentUnit, Kept)> {
    let units = rt.units.borrow();
    let u = units.get(index as usize)?;
    let rec = u.lazy.get()?;
    let one = FragmentUnit {
        unit: u.unit.clone(),
        context: rec.context().clone(),
    };
    Some((one, Rc::clone(&rec.kept)))
}

/// Loads a unit of the eval code of `u`: a fragment with its `record`, or E without one; its
/// index. GC point (the unit's strings and constants); `u` is in its Box (it does not move).
fn load(rt: &Runtime, unit: VerifiedUnit, u: &LoadedUnit, record: Option<LazyRecord>) -> u32 {
    let index = u32::try_from(rt.units.borrow().len()).expect("fewer than 2^32 units");
    let load = match record {
        Some(_) => LoadedUnit::load_fragment,
        None => LoadedUnit::load,
    };
    let mut l = load(rt, unit, u.file.clone(), index);
    l.code = u.code;
    l.head.set(u.head.get());
    l.eval_private = u.eval_private.clone();
    l.script_or_module = u.script_or_module.clone();
    if let Some(record) = record {
        l.eval_receiver = EvalReceiver::of(record.context());
        mark_stubs(&l, 2);
        let _ = l.lazy.set(Box::new(record));
    } else if let Some(rec) = u.lazy.get() {
        l.eval_receiver = EvalReceiver::of(&rec.code.context);
    }
    rt.units.borrow_mut().push(l);
    index
}

/// The function of E for the stub `id` of `u` (Z2): E's index and the id. GC point (E's load).
fn find_in_whole(
    rt: &Runtime,
    u: &LoadedUnit,
    rec: &LazyRecord,
    id: u32,
) -> Result<(u32, usize), CompileFailure> {
    let index = match rec.code.whole.get() {
        Some(index) => index,
        None => load_whole(rt, u, &rec.code)?,
    };
    let units = rt.units.borrow();
    let e = &units[index as usize].unit;
    let fit = fit_in_whole(&units, u, e)?;
    let function = same_meta(&u.unit, e, id as usize, fit)?;
    Ok((index, function))
}

/// Compiles and loads E (Z3) for the eval code of `u`; its index. GC point.
fn load_whole(rt: &Runtime, u: &LoadedUnit, code: &LazyCode) -> Result<u32, CompileFailure> {
    if matches!(code.input, LazyInput::File) {
        let unit = compile_file(rt, u, code)?;
        let index = load(rt, unit, u, None);
        code.whole.set(Some(index));
        return Ok(index);
    }
    let Some(hooks) = rt.compiler else {
        return Err(internal("a lazy unit with no compiler hooks"));
    };
    let source = u.unit.source.as_deref();
    let (form, text, hook) = match &code.input {
        LazyInput::Direct { function, position } => (
            Form::Direct {
                ctx: &code.context,
                function: *function,
                position: *position,
            },
            source,
            hooks.compile_eval as usize,
        ),
        LazyInput::Indirect => (Form::Indirect, source, hooks.compile_eval as usize),
        LazyInput::Function { kind, params, body } => (
            Form::Function {
                kind: *kind,
                params,
            },
            Some(&**body),
            hooks.compile_function as usize,
        ),
        LazyInput::File => return Err(internal("a file has another way")),
    };
    let Some(text) = text else {
        return Err(internal("a lazy eval unit with no source"));
    };
    let compile = || match &code.input {
        LazyInput::Direct { .. } | LazyInput::Indirect => (hooks.compile_eval)(text, &code.context),
        LazyInput::Function { kind, params, body } => (hooks.compile_function)(*kind, params, body),
        LazyInput::File => Err(internal("a file has another way")),
    };
    let (unit, key) = if crate::call::human_fast_paths(rt) {
        let key = Key::new(form, text, code.realm, code.script, hook);
        match eval_cache::get(rt, &key) {
            Some(hit) => {
                debug_assert!(hit.reuse.is_none(), "an eager key gave a lazy unit");
                (hit.unit, None)
            }
            None => (compile()?, Some(key)),
        }
    } else {
        (compile()?, None)
    };
    let index = load(rt, unit, u, None);
    if let Some(key) = key {
        eval_cache::keep(rt, &key, index);
    }
    code.whole.set(Some(index));
    Ok(index)
}

/// E of a file. The load checked the text, so only a limit of the compiler can stop this: then the
/// call throws a RangeError, as a text that is too large or too deep does.
fn compile_file(
    rt: &Runtime,
    u: &LoadedUnit,
    code: &LazyCode,
) -> Result<VerifiedUnit, CompileFailure> {
    let hooks = crate::host::lazy_eval_hooks(rt);
    let Some(compile_one) = hooks.and_then(|h| h.compile_one) else {
        return Err(internal("a file with stubs and no hook"));
    };
    let units = rt.units.borrow();
    let whole = compile_one(&FunctionRequest {
        unit: &units[u.code as usize].unit,
        function: FunctionId(0),
        context: &code.context,
        names: &SlotNames::default(),
    });
    whole.map(|one| one.unit).ok_or_else(|| {
        CompileFailure::Range(format!("{}: the file is too large to compile", u.file))
    })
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

/// The names of 2 slots are equal, or one of them is blank: a fragment has no names for the slots
/// around it that its function cannot use (`ep9_bytecode::function_request` Q6).
fn same_slot_name(u: &CompiledUnit, a: StringId, e: &CompiledUnit, b: StringId) -> bool {
    let (a, b) = (u.strings.get(a.index()), e.strings.get(b.index()));
    (a.is_some() && a == b) || is_blank(a) || is_blank(b)
}

fn is_blank(s: Option<&UnitString>) -> bool {
    matches!(s, Some(UnitString::Latin1(name)) if name.is_empty())
}

/// A fragment of a file has only some of the slots around its function
/// (`ep9_bytecode::function_request` Q8): those are the same in the scope `a` of `u` and in `b` of
/// `e`. Each comes with its places; one of the two is of such a fragment.
fn same_places(
    u: &CompiledUnit,
    (a, a_places): (&Scope, Option<&[u32]>),
    e: &CompiledUnit,
    (b, b_places): (&Scope, Option<&[u32]>),
) -> bool {
    let (few, few_places, all, all_places, us, es) = match b_places {
        None => (a, a_places, b, b_places, u, e),
        Some(_) => (b, b_places, a, a_places, e, u),
    };
    few.slots.iter().enumerate().all(|(i, x)| {
        let place = few_places.map_or(i as u32, |places| places[i]);
        let j = match all_places {
            None => Some(place as usize),
            Some(places) => places.binary_search(&place).ok(),
        };
        let y = j.and_then(|j| all.slots.get(j));
        y.is_some_and(|y| x.mode == y.mode && same_name(us, x.name, es, y.name))
    })
}

/// The pairs of `u`, U or a fragment, and E (Z7); `None`: the same ids. A fragment needs the id of
/// its own function first, which its stub has in the unit around it. So the walk goes out to a
/// unit whose pairs are known, or to U, and comes back.
fn fit_in_whole<'u>(
    units: &'u [Box<LoadedUnit>],
    u: &'u LoadedUnit,
    e: &CompiledUnit,
) -> Result<Option<&'u Fit>, CompileFailure> {
    let record = |u: &'u LoadedUnit| u.lazy.get().ok_or_else(|| internal("no record"));
    let fit_of = |rec: &'u LazyRecord| rec.fit.get().and_then(Option::as_ref);
    let mut todo = vec![u];
    let mut at = record(u)?;
    while at.fit.get().is_none()
        && let Some(fragment) = &at.fragment
    {
        let outer: &LoadedUnit = &units[fragment.unit as usize];
        todo.push(outer);
        at = record(outer)?;
    }
    while let Some(v) = todo.pop() {
        let rec = record(v)?;
        if rec.fit.get().is_some() {
            continue;
        }
        let fit = match &rec.fragment {
            None if same_tables(&v.unit, e) => None,
            None => Some(Fit::new(&v.unit, e)?),
            Some(fragment) => {
                let outer = record(&units[fragment.unit as usize])?;
                let g = id_in(fit_of(outer), fragment.stub as usize);
                let Some(function) = g.and_then(|g| e.functions.get(g)) else {
                    return Err(internal("a fragment of no function"));
                };
                // Function 0 of a fragment stands for the code around g.
                let around = function.parent.map_or(0, |p| p.0);
                let g = g.map_or(0, |g| g as u32);
                Some(Fit::of_fragment(&v.unit, vec![around, g], e)?)
            }
        };
        rec.fit.get_or_init(|| fit);
    }
    Ok(fit_of(record(u)?))
}

/// The id in E of function `id`, by the pairs `fit` of its unit.
fn id_in(fit: Option<&Fit>, id: usize) -> Option<usize> {
    let Some(fit) = fit else { return Some(id) };
    let j = *fit.functions.get(id)?;
    (j != NONE).then_some(j as usize)
}

/// The pairs of a unit with stubs, U or a fragment, and E (Z7).
#[derive(Debug)]
pub(crate) struct Fit {
    /// E's id for each function of the unit; [`NONE`] for a function of U that no compiled
    /// function of U makes.
    functions: Box<[u32]>,
    /// E's id of each scope of the unit that a resolve compared; [`NONE`] before.
    scopes: Box<[Cell<u32>]>,
}

/// No id: a unit has fewer than 2^32 - 1 functions, and scopes.
const NONE: u32 = u32::MAX;

#[cfg(test)]
std::thread_local! {
    /// The scopes that [`same_chain`] compared on this thread.
    pub(crate) static SCOPES_COMPARED: Cell<usize> = const { Cell::new(0) };
}

impl Fit {
    /// The pairs of U and E. U lacks only functions inside skipped bodies, and a compiled
    /// function of U has no skipped body (`ep9_frontend` `lazy_unit.rs` L6, L7). So the n-th
    /// function that the compiled functions of U make is the n-th one that their functions in E
    /// make; both tables are in preorder, so a function comes after the one that makes it. The
    /// resolve of a function compares its source range and the rest of its meta. Function 0 and
    /// the functions that function 0 makes are paired as before the compiled functions of U
    /// other than 0 existed.
    pub(crate) fn new(u: &CompiledUnit, e: &CompiledUnit) -> Result<Fit, CompileFailure> {
        let mut functions = vec![NONE; u.functions.len()].into_boxed_slice();
        // The functions of E that run: the pairs of the compiled functions of U.
        let mut runs = vec![false; e.functions.len()];
        if let (Some(program), Some(first)) = (functions.first_mut(), runs.first_mut()) {
            (*program, *first) = (0, true);
        }
        let compiled = |f: &Function| !is_stub(f);
        let made =
            |f: &Function, compiled: &dyn Fn(FunctionId) -> bool| f.parent.is_some_and(compiled);
        let (mut us, mut es) = (1..u.functions.len(), 1..e.functions.len());
        loop {
            let a = us.find(|&i| {
                made(&u.functions[i], &|p| {
                    u.functions.get(p.index()).is_some_and(compiled)
                })
            });
            let b = es.find(|&j| made(&e.functions[j], &|p| runs.get(p.index()) == Some(&true)));
            match (a, b) {
                (Some(a), Some(b)) => {
                    functions[a] = b as u32;
                    runs[b] = compiled(&u.functions[a]);
                }
                (None, None) => break,
                _ => return Err(internal("the eager unit lacks a function of the lazy unit")),
            }
        }
        Ok(Fit {
            functions,
            scopes: u.scopes.iter().map(|_| Cell::new(NONE)).collect(),
        })
    }

    /// The pairs of the fragment `u`, whose first functions are `known`. Both tables are in
    /// preorder, and `u`'s lacks only functions inside skipped bodies: a source range inside
    /// such a body is not the range of a function outside it. So the first function of the same
    /// range and kind after the last pair is the right one.
    pub(crate) fn of_fragment(
        u: &CompiledUnit,
        known: Vec<u32>,
        e: &CompiledUnit,
    ) -> Result<Fit, CompileFailure> {
        let after = known.last().map_or(0, |&id| id as usize + 1);
        let mut rest = e.functions.iter().zip(0u32..).skip(after);
        let mut functions = known;
        for f in u.functions.iter().skip(functions.len()) {
            let same = |g: &Function| {
                (g.source_start, g.source_end, g.kind) == (f.source_start, f.source_end, f.kind)
            };
            let Some((_, id)) = rest.find(|(g, _)| same(g)) else {
                return Err(internal("the eager unit lacks a function of the lazy unit"));
            };
            functions.push(id);
        }
        Ok(Fit {
            functions: functions.into(),
            scopes: u.scopes.iter().map(|_| Cell::new(NONE)).collect(),
        })
    }

    /// [`same_chain`] of the unit `u` of these pairs and E. It stops at a pair that an earlier
    /// walk compared. A walk that finds a difference leaves its pairs here too: the caller keeps
    /// that failure for the whole eval code (Z4), so no later walk reads them.
    pub(crate) fn same_chain(
        &self,
        u: &CompiledUnit,
        us: Option<ScopeId>,
        e: &CompiledUnit,
        es: Option<ScopeId>,
    ) -> bool {
        same_chain(u, us, e, es, |a, b| {
            let seen = self.scopes.get(a.index());
            seen.is_some_and(|s| s.replace(b.0) == b.0)
        })
    }
}

/// The outer scopes from `us` in `u` and from `es` in `e` are alike, scope by scope, up to the
/// root or to a pair that is `seen` (Z7): a context that a function of `u` made fits the code of
/// `e`.
fn same_chain(
    u: &CompiledUnit,
    mut us: Option<ScopeId>,
    e: &CompiledUnit,
    mut es: Option<ScopeId>,
    seen: impl Fn(ScopeId, ScopeId) -> bool,
) -> bool {
    // The last blank name of `e`. A fragment has one, and it names most slots around it.
    let mut blank = None;
    while let (Some(x), Some(y)) = (us, es) {
        let (Some(a), Some(b)) = (u.scopes.get(x.index()), e.scopes.get(y.index())) else {
            return false;
        };
        if seen(x, y) {
            return true;
        }
        #[cfg(test)]
        SCOPES_COMPARED.set(SCOPES_COMPARED.get() + 1);
        let (a_places, b_places) = (u.places_of(x), e.places_of(y));
        let part = a_places.is_some() || b_places.is_some();
        let same = a.kind == b.kind
            && a.flags == b.flags
            && if part {
                same_places(u, (a, a_places), e, (b, b_places))
            } else {
                a.slots.len() == b.slots.len()
                    && a.slots.iter().zip(&b.slots).all(|(x, y)| {
                        if blank != Some(y.name) && is_blank(e.strings.get(y.name.index())) {
                            blank = Some(y.name);
                        }
                        x.mode == y.mode
                            && (blank == Some(y.name) || same_slot_name(u, x.name, e, y.name))
                    })
            };
        if !same {
            return false;
        }
        // An outer scope has a smaller id, so both walks end.
        (us, es) = (a.outer, b.outer);
    }
    us.is_none() && es.is_none()
}

/// `a` of the unit `u` and `b` of `e` are the same function of the source, as a closure of it
/// shows it: the kind, the flags, the range, the parameters and the name.
fn same_function(u: &CompiledUnit, a: &Function, e: &CompiledUnit, b: &Function) -> bool {
    let name = match (a.name, b.name) {
        (Some(x), Some(y)) => same_name(u, x, e, y),
        (x, y) => x.is_none() && y.is_none(),
    };
    name && a.kind == b.kind
        && a.flags == b.flags
        && a.source_start == b.source_start
        && a.source_end == b.source_end
        && a.parameter_count == b.parameter_count
        && a.length == b.length
}

/// `a` and `b` have the same source text. A fragment shares the text of the unit that it is made
/// from, so this seldom reads it: a compare of the bytes at each first call costs the text again.
fn same_source(a: &CompiledUnit, b: &CompiledUnit) -> bool {
    match (&a.source, &b.source) {
        (Some(x), Some(y)) => Arc::ptr_eq(x, y) || x == y,
        (x, y) => x.is_none() && y.is_none(),
    }
}

/// `one` answers the request for function `id` of `u` (Q1): its function 1 is that function,
/// over the same outer scopes.
pub(crate) fn answers(u: &CompiledUnit, id: u32, one: &CompiledUnit) -> bool {
    let (Some(a), Some(b)) = (u.functions.get(id as usize), one.functions.get(1)) else {
        return false;
    };
    one.header.code_kind == u.header.code_kind
        && same_source(u, one)
        && same_function(u, a, one, b)
        && same_chain(u, a.outer_scope, one, b.outer_scope, |_, _| false)
}

/// The meta of function `id` of U is the same in E (Z2), with the same name text; its id in E.
/// `fit`: U is a skeleton unit or a fragment (Z7), so ids differ and the scopes are compared here.
fn same_meta(
    u: &CompiledUnit,
    e: &CompiledUnit,
    id: usize,
    fit: Option<&Fit>,
) -> Result<usize, CompileFailure> {
    let pair = id_in(fit, id).and_then(|j| Some((j, u.functions.get(id)?, e.functions.get(j)?)));
    let Some((j, a, b)) = pair else {
        return Err(internal(&format!("no function {id} in the eager unit")));
    };
    let outer = match fit {
        None => a.outer_scope == b.outer_scope,
        Some(fit) => fit.same_chain(u, a.outer_scope, e, b.outer_scope),
    };
    let parent = a.parent.and_then(|p| id_in(fit, p.index()));
    if outer && parent == b.parent.map(FunctionId::index) && same_function(u, a, e, b) {
        Ok(j)
    } else {
        Err(internal(&format!(
            "function {id} has another meta in the eager unit"
        )))
    }
}
