//! `eval` code (ECMA-262 PerformEval, §19.2.1.1): [`compile_eval`] turns the eval text and the
//! caller's [`EvalContext`] into a [`VerifiedUnit`] of [`CodeKind::Eval`](ep9_bytecode::CodeKind)
//! (C3, C4). The VM calls it through its compiler hook (`IsolateConfig::compiler`, C2): ep9_vm
//! has no edge to this crate.
//!
//! ```text
//! caller thread: shim text -> parse text (E8: lone surrogates, surrogate.rs), prescan (layer 0)
//! one job, on the worker or here (short texts: l1.rs); crate::parse and crate::semantic stop at the first diagnostic:
//!   oxc_parser, Script goal -------------- fatal, or an error not in the allowed set --> Syntax
//!   depth::check_ast_depth (layer 2) ----- too deep --------------------------------> Range
//!   allowed set: the spans of the new.target, super.x / super[x], super(...) and #x nodes
//!     that the caller permits (EvalContext); a parser or semantic diagnostic is dropped only
//!     when it is the context-dependent error of that node kind and its label span is the
//!     node's
//!   completion rewrite (V8 Rewriter model): `.result = <value>` stores, see below
//!   caller strict: force_strict (a synthetic "use strict" directive)
//!   oxc_semantic (new_compiler) ---------- an error not in the allowed set --------> Syntax
//!     (two declarations of one name: only if the rule of scope/redeclare.rs says so too)
//!   post-checks: `arguments` in a field initializer; every #x declared here or in
//!     EvalContext::private_names ------------------------------------------------> Syntax
//!   scope::analyze_eval (ScopeKind::Eval root; direct: free names Dynamic, indirect: Global)
//!     + the kinds of the caller's private names (E9)
//!     two declarations of one name (scope/redeclare.rs) ---------------------------> Syntax
//!   bytecodegen::generate (CodeKind::Eval; gen_eval_program)  --> VerifiedUnit
//! ```
//!
//! # Decisions
//!
//! | # | Decision | Why |
//! |---|---|---|
//! | E1 | No wrapper parse: the text is parsed as a Script. A recoverable oxc error whose label span equals an allowed node is dropped | OXC-VERIFY: oxc builds the whole AST for the 4 rows (docs/upstream/oxc-eval-parse-options.md); a wrapper accepts `return 1` |
//! | E2 | The label spans (oxc 0.165, `SemanticBuilder::new_compiler()`): `new.target` = the NewTarget node (parser error); `super.x`, `super[x]` = the Super node; `super()` = the whole CallExpression; `#x` = the PrivateIdentifier (`#x`, with the `#`). Only the error of the node's kind (`AllowKind`, matched by oxc's message) is dropped, and a Super counts only as the object of a non-optional `super.x` / `super[x]`: `super?.x`, `(super).x` and a bare `super` keep their errors | Measured, the table in `tests` and the oxc doc |
//! | E3 | `new.target` and `super` are allowed only at the eval code's own function level (also inside arrows), never inside a function, method, field initializer or static block of the eval code | Those have their own `new.target` and home object; oxc reports nothing there when they are valid |
//! | E4 | For indirect eval the context flags and `private_names` are ignored (treated as false and empty) | PerformEval: indirect eval is global code |
//! | E5 | The completion value comes from an AST rewrite before oxc_semantic: value-producing statements store into the synthetic root binding `.result` (V8 `Rewriter`, src/parsing/rewriter.cc, ported statement by statement), and function 0 returns it. A function or class value is stored through a one-element sequence, so it gets no name. (INTL W4 EVALSCRIPT) A Script from `compile_script_with_completion` (for `$262.evalScript`) gets the same rewrite (`with_script_completion`); its `.result` is a register of function 0, never a global binding | The statement generators (stmt.rs) have no completion register; the rewrite keeps the change inside this file. `eval("(function(){})").name` is `""` (node 24) |
//! | E6 | (M3-P4) `super()` in eval code (allowed only when the caller's receiver function is a derived constructor: PerformEval step 10.b.iv inDerivedConstructor, also through arrows and nested eval) reaches the caller's `.callee`, `new.target` and `this` slots by name: `super_call` (expr.rs) binds `this` with `StaLookupSlot "this"`, which the VM runs as BindThisValue, and then always calls `RunClassFieldsInitializer`. Before M3-P4 it was Unsupported | No new id or opcode (ABI 5): no source text can store to `this`, so the store to that name was free to define (slow/lookup.rs) |
//! | E7 | (M3-P2 VM-ARGS) An Annex B.3.2.3 block function of sloppy eval code: the prologue calls `DeclareEvalAnnexBFunction(name)` (ABI 5 id 46) after the eval code's own declarations and keeps its answer in a register; the declaration, when it runs, calls `StoreEvalAnnexBFunction(name, f)` (id 47) if the answer was true (`gen_eval_program`, `store_annex_b_var`). A var binding that only Annex B made gets no `DeclareEvalVar` | Whether it gets a var binding depends on the caller's environments at run time (B.3.2.3 steps ii.2.a-f): the VM decides it (`interp/slow/eval.rs`). Before M3-P2 this was Unsupported |
//! | E7-ORDER | (M3-P2, RV2-ARGS1) The E7 Annex B bindings are declared after the eval code's own function and var bindings, in V8's order. The spec runs the B.3.2.3 steps at EvalDeclarationInstantiation step 13, before steps 17-18. Only the order of new global properties differs: `var aa1; { function bb1() {} } function cc1() {}` adds cc1, aa1, bb1 (spec: bb1, cc1, aa1; node v24.22.1: aa1, cc1, bb1) | Node is the oracle (plan rule): bb1 comes last, as in V8. The names never overlap, so no binding and no error changes |
//! | E8 | (M7-P2 FE-SHIM; H05-Q3) `source` is shim text: the VM writes a lone surrogate of the JS string as U+FDD0 and 4 hex digits, and U+FDD0 as U+FDD0 U+FDD0 (`eval_source_text`). This function decodes it (surrogate.rs): oxc parses the text with U+FFFD for each lone surrogate, regex literals with one are checked again with escapes, and string, template and regex values get the real code units. Before M7-P2 the VM threw a not-implemented Error for such text. [2026-12-13, SHIM-TOSTRING:] [`compile_shim_script_with_completion`] (the test262 runner's `$262.evalScript` of a text with a lone surrogate) decodes its shim text the same way and compiles it as `compile_script_with_completion` does (`script_completion_job`) | The hook type stays `fn(&str, ..)` (the H20 core golden); 07-runtime.md §7 |
//! | E9 | (M3-P4) A `#x` that only the caller's class declares (`EvalContext::private_names`) resolves `Dynamic` in the scope pass; BytecodeGen compiles it by its kind from the `EvalContext` lists (`ScopeAnalysis::caller_private`; bytecodegen/private.rs `caller_private`): a field by `LdaLookupSlot "#x"` (the key), a method or accessor by the slots of the `#x` class context (`ResolveLookupSlot` once, then `LoadLookupSlotResolved` of `#x`, the brand and `#.set-x`). Before M3-P4 it was Unsupported | No new id or opcode (ABI 5). The kind is not in the unit's slot modes (all `const`), so the scope pass adds kind marker slots to a class whose body holds a direct eval (scope/collect.rs `private_kind_markers`), and the VM reads them (ep9_bytecode `eval_context.rs`) |
//! | E10 | (A2 PREPARSE) `on_worker` does not run 3 walks whose result it knows: the allowed set when the caller permits nothing (W1), the second layer-2 check when the bound of the new depth passes it (W2, `rewritten_depth`), the post-checks when no check can fail (W3). The job of a lazy text also parks with its parse state for the first call (keep.rs) | Speed only: the units, the errors and their order are the same. A build with debug assertions, and each test build of this crate (the corpus run of CI is one, in release), runs each walk and asserts the known result (`check_skip`) |
//! | E11 | (H04-Q2) The lazy unit of an indirect eval text comes from its skeleton when `recognize` proves every function body of its top level valid: oxc, the scope pass and BytecodeGen then see blanks for the bodies, and the scope pass gets the names that the bodies use. `oxc_semantic` does not run on it: the recognizer takes only what the full path takes, so it has no error to find (`on_skeleton`). Direct eval, a `Function()` text, a text with no such body, and every text that the recognizer does not take run the full path. The recognizer never reports an error. This job keeps no parse state (E10), only what the recognizer noted of each function (`recognize/kept.rs`): a first call compiles its function alone (`one.rs`), or the whole text, and layer 0 lets a text pass that the recognizer takes (`recognized`) | A bundle of 2 MB runs few of its functions, and its parse is the largest part of the eval. The checks: `recognize/tests.rs` (corpus and mutations against the full path); a test or debug build compiles each such text on the full path too (`check_skeleton_unit`), and runs `oxc_semantic` on the skeleton (`check_skip`) |

use std::borrow::Cow;
use std::sync::Arc;

use ep9_bytecode::{DebugInfo, EvalContext, SourceText, VerifiedUnit};
use oxc_allocator::{Allocator, CloneIn, GetAllocator, TakeIn};
use oxc_ast::ast::{
    AccessorProperty, AssignmentOperator, AssignmentTarget, CallExpression, Class, ClassElement,
    ComputedMemberExpression, Expression, Function, IdentifierReference, NewTarget,
    PrivateFieldExpression, PrivateIdentifier, PrivateInExpression, Program, PropertyDefinition,
    PropertyKey, Statement, StaticBlock, StaticMemberExpression,
};
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
#[cfg(test)]
use oxc_parser::Parser;
use oxc_parser::{Kind, Token};
use oxc_semantic::{ScopeFlags, SemanticBuilder};
use oxc_span::{GetSpan, SPAN, SourceType, Span};

use crate::bytecodegen::{
    self, CodegenError, CompileOptions, EVAL_RESULT, Lazy, LazyEval, LazyMode,
};
use crate::recognize::skeleton::Cuts;
use crate::recognize::{self, Code, Skipped};
use crate::regex_check::{self, Literals};
use crate::scope::{self, EvalKind, PrivateKind};
use crate::surrogate::Shim;
use crate::{
    AST_CAP, ByteSpan, CompileError, DepthLayer, EarlyErrors, FrontEnd, Goal, LineMap, PRESCAN_CAP,
    RangeError, RangeErrorKind, SourceOpts, Strictness, SyntaxError,
};
use crate::{buffers, keep};

/// Compile `source` as eval code for the caller described by `ctx`.
///
/// The unit's function 0 returns the completion value of the code. For direct eval the VM runs
/// it as a closure over the caller's current context (free names are looked up by name, C4);
/// for indirect eval as global code with the global this as receiver. Sloppy eval code calls
/// `DeclareEvalFunction` and `DeclareEvalVar` for its top-level declarations (see
/// `bytecodegen::gen_eval_program`).
///
/// # Errors
///
/// See [`CodegenError`]: early errors (also the eval-only ones of PerformEval), depth limits,
/// and [`CodegenError::Unsupported`] for every construct that BytecodeGen v0 does not support.
pub fn compile_eval(
    source: &str,
    ctx: &EvalContext,
    options: CompileOptions,
) -> Result<VerifiedUnit, CodegenError> {
    compile_eval_at(source, ctx, options, crate::l1::WORKER)
}

/// [`compile_eval`] with the job on `stack` (a small worker in the small-stack tests).
pub(crate) fn compile_eval_at(
    source: &str,
    ctx: &EvalContext,
    options: CompileOptions,
    stack: crate::l1::Stack,
) -> Result<VerifiedUnit, CodegenError> {
    compile_lazy_at(source, ctx, options, stack, None).map(|(unit, _)| unit)
}

/// [`compile_eval_at`]; with `lazy` (A1 EVAL-LAZY) the codegen step makes the lazy unit
/// (`bytecodegen/lazy_unit.rs`). Every step before it is the same, so every early error is
/// reported here as in the eager entry. A text with U+FDD0 (its shim form) or without its
/// embedded source is never lazy: the shim swap and the VM's second compile need the plain
/// text. The bool: the unit has stubs.
pub(crate) fn compile_lazy_at(
    source: &str,
    ctx: &EvalContext,
    options: CompileOptions,
    stack: crate::l1::Stack,
    lazy: Option<LazyMode>,
) -> Result<(VerifiedUnit, bool), CodegenError> {
    // The first call of a lazy text: from its kept parse state (keep.rs).
    if lazy.is_none()
        && let Some(unit) = keep::resume(source, ctx, options, stack)
    {
        return unit.map(|unit| (unit, false));
    }
    buffers::long_room(source);
    let made = compile_text(source, ctx, options, stack, lazy);
    buffers::make_room(source.len(), true);
    made
}

/// [`compile_lazy_at`] for a text with no kept parse state.
fn compile_text(
    source: &str,
    ctx: &EvalContext,
    options: CompileOptions,
    stack: crate::l1::Stack,
    lazy: Option<LazyMode>,
) -> Result<(VerifiedUnit, bool), CodegenError> {
    // E8: the shim text of a JS string (lone surrogates, U+FDD0) -> the parse text. A text with
    // no U+FDD0 comes back borrowed.
    let len = source.len();
    let (source, shim) = crate::surrogate::decode(source);
    let plain = matches!(source, Cow::Borrowed(_));
    let lazy = lazy.filter(|&mode| {
        let long = len >= LazyEval::MIN_TEXT || mode == LazyMode::Force;
        long && options.embed_source && plain
    });
    // E11: an indirect eval text whose functions are all valid by the recognizer. A `Function()`
    // text compiles inside a job.
    let mut shared = plain.then(|| ep9_bytecode::shared_text(&source)).flatten();
    if let Some(mode) = lazy
        && !ctx.direct
        && recognize::is_on()
        && !crate::worker::on_worker()
        && stack != crate::l1::Stack::Here
    {
        let made = if let Some(_limit) = crate::l1::LimitScope::small_here() {
            skeleton_unit(&source, shared.as_ref(), options, mode, TextOf::Eval)
        } else {
            let text = shared.get_or_insert_with(|| (&*source).into()).clone();
            let job = move || {
                let _limit = crate::l1::LimitScope::small();
                skeleton_unit(&text, Some(&text), options, mode, TextOf::Eval)
            };
            crate::l1::run(stack, job).map_err(no_worker)?
        };
        if let Some((unit, facts)) = made {
            recognize::kept::keep(&unit, facts);
            return Ok((unit, true));
        }
    }
    // A `Function()` text has layer 0 behind it, if these are the bytes that function_ctor.rs looked at.
    let looked_at = plain && crate::function_ctor::is_dynamic_function();
    let estimate = (!looked_at).then(|| crate::prescan::estimate(source.as_bytes(), false));
    if let Some(estimate) = estimate
        && estimate.depth > PRESCAN_CAP
        && !crate::depth::layer0_off()
        && (ctx.direct || !recognized(&source, stack))
    {
        return Err(too_deep(DepthLayer::PreScan, &source, estimate.at));
    }
    // The unit, the kept state and the job have this one object. The kept state can outlive the owner of
    // a lent text.
    let owned = shared.map_or_else(|| source.into(), SourceText::into_own);
    let allow = Allow::from_context(ctx);
    // A short text that keeps no parse state: here if the stack has the room, else on the worker.
    if let Some(estimate) = estimate
        && lazy.is_none()
        && stack == crate::l1::WORKER
    {
        let job = || in_job(&owned, &allow, shim.clone(), options, None);
        if let Some(made) = crate::l1::short_text_here(len, estimate.depth, job) {
            return made;
        }
    }
    let ran = match stack {
        // A `Function()` text compiles inside a job (function_ctor.rs): never kept.
        crate::l1::Stack::Worker(bytes) if lazy.is_some() && !crate::worker::on_worker() => {
            let key = keep::Key::new(owned, ctx.clone(), options);
            let job = kept_job(allow, options, lazy);
            keep::run_lazy(bytes, key, job)
        }
        _ => crate::l1::run(stack, move || in_job(&owned, &allow, shim, options, lazy)),
    };
    match ran {
        Ok(result) => result,
        Err(spawn) => Err(no_worker(spawn)),
    }
}

/// The job of a text that keeps no parse state, on the worker or here. One function, so the code of
/// [`on_worker`] is there once for both.
#[inline(never)]
fn in_job(
    source: &SourceText,
    allow: &Allow,
    mut shim: Shim,
    options: CompileOptions,
    lazy: Option<LazyMode>,
) -> Result<(VerifiedUnit, bool), CodegenError> {
    let lazy = lazy.map(|mode| Lazy { mode, eager: &[] });
    let (unit, stubs) = on_worker(source, allow, &mut shim, |parsed, analysis, _| {
        bytecodegen::lazy_unit::generate_lazy(parsed, analysis, options, lazy)
    })?;
    Ok((shim.finish(unit)?, stubs))
}

/// (`debug_info.rs`) The debug information of the eval code `source`, compiled with `ctx`.
pub(crate) fn debug_info(source: &str, ctx: &EvalContext) -> Result<DebugInfo, CodegenError> {
    let (text, allow) = (source.into(), Allow::from_context(ctx));
    crate::l1::run(crate::l1::WORKER, move || {
        on_worker(&text, &allow, &mut Shim::default(), |parsed, sa, _| {
            Ok(crate::debug_info::info_of(parsed, sa, true))
        })
    })
    .map_err(no_worker)?
}

pub(crate) fn no_worker(spawn: crate::worker::SpawnError) -> CodegenError {
    CodegenError::Compile(CompileError::Range(RangeError {
        kind: RangeErrorKind::StackUnavailable,
        message: spawn.message,
        span: None,
        position: None,
    }))
}

/// Whether the recognizer takes the indirect eval text `text`, so that its nesting is far below
/// the depth caps (`recognize`, R6). The caller asks it only when layer 0 finds the text too deep:
/// layer 0 counts some statements that stand side by side as nested, for example 25,000 times
/// `if (a) return` with a line break and no `;`. A skeleton unit has no such count for the bodies
/// that it skips, so without this question the eval passes and each first call fails.
#[cold]
fn recognized(text: &str, stack: crate::l1::Stack) -> bool {
    if !recognize::is_on() || crate::worker::on_worker() {
        return false;
    }
    let text = text.to_owned();
    let job = move || recognize::recognize(&text, Code::Script).is_ok();
    crate::l1::run(stack, job).unwrap_or(false)
}

/// So many functions of one text compile alone, then `ep9_vm` compiles the whole text
/// (`lazy_eval.rs`, `MAX_FUNCTIONS`).
const MANY: usize = 256;

/// The lazy unit of an indirect eval text from its skeleton (H04; `recognize`): the parser, the
/// checks, the scope pass and function 0's codegen see the text with blank function bodies, and
/// the scope pass gets what the bodies use. Function 0 is the eager unit's, byte for byte; the
/// functions inside the blank bodies are in no table of the unit.
///
/// ```text
/// text --recognize--> NotSure --------------------------------------+
///            |                                                      v
///            +--> skeleton --> parse, scope, codegen ---------> None: the full path
///                                                 |               (nothing was reported)
///                                                 +--> Some: the lazy unit
/// ```
///
/// `None`: the text takes the full path, which gives the unit or the error. With a stack limit
/// ([`crate::l1::LimitScope::small`]). The facts are those of the whole text, for the first calls
/// of its functions (`recognize/kept.rs`).
///
/// In [`LazyMode::Auto`] a text of more than [`MANY`] functions must have at least half of its
/// bytes in their bodies. The skeleton of a text of tiny functions costs nearly as much as the
/// text. If they all run, the text then compiles almost twice; if none runs, little is saved.
///
/// `shared`: the object of `text`, for the unit, if there is one.
pub(crate) fn skeleton_unit(
    text: &str,
    shared: Option<&SourceText>,
    options: CompileOptions,
    mode: LazyMode,
    of: TextOf,
) -> Option<(VerifiedUnit, Arc<recognize::Facts>)> {
    let code = match of {
        TextOf::Module => Code::Module,
        TextOf::Eval | TextOf::Script | TextOf::Completion => Code::Script,
    };
    let facts = match of {
        TextOf::Eval => match shared {
            Some(text) => recognize::recognize_shared(text, code),
            None => recognize::recognize(text, code),
        },
        TextOf::Script | TextOf::Completion | TextOf::Module => {
            recognize::recognize_file(text, code, mode)
        }
    };
    let facts = facts.ok()?;
    if facts.functions.is_empty() && (of == TextOf::Eval || !facts.facts.has_functions()) {
        // The skeleton is the text. (In a file arrow functions are enough: their code is a part of
        // the work that is left out.)
        return None;
    }
    if of != TextOf::Eval && crate::file::read_too_often(facts.read_again(), text.len()) {
        return None;
    }
    if mode == LazyMode::Auto {
        let few = match of {
            TextOf::Eval if facts.functions.len() > MANY => {
                let bodies = facts.functions.iter();
                let blank: usize = bodies.map(|f| (f.body_close - f.keep_to) as usize).sum();
                blank < text.len() / 2
            }
            TextOf::Eval => false,
            // In a file most functions do not run, and comments stand between them.
            TextOf::Script | TextOf::Completion | TextOf::Module => {
                facts.later_bytes() < text.len() / crate::file::LATER_PART
            }
        };
        if few {
            return None;
        }
    }
    // R6: the recognizer bounds the real nesting, so no pre-scan of an eval text. Layer 0 can count
    // statements side by side as nested; for such a text it does not decide (`recognized`). For a file
    // it does (H01 B3): over the cap the full path gives the RangeError.
    if of != TextOf::Eval && facts.facts.units > PRESCAN_CAP {
        let estimate = crate::prescan::estimate(text.as_bytes(), of == TextOf::Module);
        if estimate.depth > PRESCAN_CAP {
            return None;
        }
    }
    let skipped = Skipped::new(text, &facts);
    let codegen = |parsed: bytecodegen::Parsed<'_>, analysis: &scope::ScopeAnalysis| {
        let lazy = Lazy {
            // No H-CALL: a function that function 0 calls compiles alone, or with it (L7).
            mode: LazyMode::Force,
            eager: &facts.eager,
        };
        let parsed = bytecodegen::Parsed { shared, ..parsed };
        bytecodegen::lazy_unit::generate_lazy(parsed, analysis, options, Some(lazy))
    };
    let made = recognize::skeleton::with_short(text, &facts, |skeleton, cuts| {
        on_skeleton((skeleton, cuts), &skipped, of, codegen)
    });
    // One function: that unit is of the skeleton, so it is no eager unit of the text.
    let unit = made.ok().filter(|&(_, stubs)| stubs)?.0;
    check_skeleton_unit(text, options, &facts, &unit, of);
    Some((unit, facts.facts))
}

/// The check of [`skeleton_unit`] in test and debug builds: the full path accepts the text, gives
/// the same facts, and its unit fits.
fn check_skeleton_unit(
    text: &str,
    options: CompileOptions,
    facts: &recognize::Recognized,
    unit: &VerifiedUnit,
    of: TextOf,
) {
    #[cfg(any(test, debug_assertions))]
    {
        let fits = |parsed: bytecodegen::Parsed<'_>, analysis: &scope::ScopeAnalysis| {
            recognize::oracle::check(text, facts, parsed.program, analysis)?;
            match bytecodegen::lazy_unit::generate_lazy(parsed, analysis, options, None) {
                Ok((eager, _)) => bytecodegen::lazy_unit::lazy_unit_matches(unit, &eager),
                // The first call of a lazy function reports it (R2 of `compile_eval_lazy`).
                Err(CodegenError::Unsupported(_) | CodegenError::Limit(_)) => Ok(()),
                Err(e) => Err(format!("{e}")),
            }
        };
        let check = || match of {
            TextOf::Eval => analyzed(text, fits),
            TextOf::Script | TextOf::Completion | TextOf::Module => {
                crate::file::checked(text, of, fits)
            }
        };
        match on_big_stack(check) {
            Ok(Ok(())) => {}
            Ok(Err(difference)) => panic!("the skeleton unit is wrong: {difference}"),
            Err(e) => panic!("the recognizer accepted a text with an error: {e}"),
        }
    }
    #[cfg(not(any(test, debug_assertions)))]
    let _ = (text, options, facts, unit, of);
}

/// Runs `check` on a new thread with the stack of a worker: this one has the limit of a small job.
#[cfg(any(test, debug_assertions))]
fn on_big_stack<R: Send>(check: impl FnOnce() -> R + Send) -> R {
    let bytes = crate::stack::WORKER_STACK_BYTES;
    std::thread::scope(|threads| {
        let thread = std::thread::Builder::new().stack_size(bytes);
        let job = || {
            crate::l1::start_thread(bytes);
            check()
        };
        let thread = thread.spawn_scoped(threads, job).expect("a thread");
        thread
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The job of a lazy eval text with no U+FDD0 (an empty shim), for [`keep::run_lazy`]: a unit with
/// stubs goes out through the desk, and the frame parks with the parse state; on a request it
/// makes the eager unit of the same state.
fn kept_job(
    allow: Allow,
    options: CompileOptions,
    lazy: Option<LazyMode>,
) -> impl FnOnce(&keep::Desk<'_>) -> Result<Option<(VerifiedUnit, bool)>, CodegenError> + Send + 'static
{
    let generate = bytecodegen::lazy_unit::generate_lazy;
    let lazy = lazy.map(|mode| Lazy { mode, eager: &[] });
    move |desk| {
        on_worker(
            desk.text(),
            &allow,
            &mut Shim::default(),
            |parsed, analysis, arena| {
                let (unit, stubs) = generate(parsed, analysis, options, lazy)?;
                if !stubs || !desk.keeps(arena.capacity()) {
                    return Ok(Some((unit, stubs)));
                }
                if !desk.park(unit) {
                    return Ok(None);
                }
                generate(parsed, analysis, options, None).map(Some)
            },
        )
    }
}

/// A unit from a lazy entry ([`compile_eval_lazy`], [`crate::compile_function_ctor_lazy`]):
/// `lazy` says whether it has stubs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LazyCompiled {
    /// The unit: the lazy unit U when `lazy`, else the eager unit.
    pub unit: VerifiedUnit,
    /// The functions other than 0 are stubs (`ep9_bytecode::is_stub`, the exact meta), but for
    /// those that run at once with the code around them.
    pub lazy: bool,
}

/// [`compile_eval`] with the lazy unit of `mode`: function 0 as the eager unit has it, and so the
/// functions that run at once with it; every other function a stub (`bytecodegen/lazy_unit.rs`, A1
/// EVAL-LAZY; `ep9_bytecode::is_stub`). Every early error is reported here as in the eager entry.
/// Eager (`lazy` false): one function, a text with U+FDD0, `embed_source` off, and in `Auto` a
/// text under [`LazyEval::MIN_TEXT`], or one with a call in function 0 (H-CALL) that the
/// recognizer does not take.
///
/// # Errors
///
/// As [`compile_eval`], but an [`CodegenError::Unsupported`], `Limit` or `Internal` error of a
/// function other than 0 is not seen here: the VM gets it when it compiles the whole text
/// eagerly, at the first call of any lazy function of the text, and keeps it for every later
/// call of any of them (R2 of the note `a1-eval-lazy-note.md` in
/// `docs/research/artifacts/roadmap-r37/`).
pub fn compile_eval_lazy(
    source: &str,
    ctx: &EvalContext,
    options: CompileOptions,
    mode: LazyMode,
) -> Result<LazyCompiled, CodegenError> {
    compile_lazy_at(source, ctx, options, crate::l1::WORKER, Some(mode))
        .map(|(unit, lazy)| LazyCompiled { unit, lazy })
}

/// What the caller permits (PerformEval steps 4-11), with the indirect-eval rule E4.
#[derive(Clone, Debug)]
struct Allow {
    direct: bool,
    strict: bool,
    new_target: bool,
    super_property: bool,
    super_call: bool,
    in_class_field_init: bool,
    /// Without the `#`. The synthetic names of class codegen (`.brand`, ...) are left out:
    /// no source text can spell them.
    private_names: Vec<String>,
    /// (E9) The kind of each private name: `Method`, `GetterSetter` (any accessor) or
    /// `Field`, and whether it is static (`EvalContext::private_methods` and friends).
    private_kinds: Vec<(PrivateKind, bool)>,
}

impl Allow {
    fn from_context(ctx: &EvalContext) -> Self {
        let d = ctx.direct;
        let private_names: Vec<String> = if d {
            ctx.private_names
                .iter()
                .filter(|n| !n.starts_with('.'))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let listed = |list: &[String], name: &str| list.iter().any(|n| n == name);
        let private_kinds = private_names
            .iter()
            .map(|n| {
                let kind = if listed(&ctx.private_accessors, n) {
                    PrivateKind::GetterSetter
                } else if listed(&ctx.private_methods, n) {
                    PrivateKind::Method
                } else {
                    PrivateKind::Field
                };
                (kind, listed(&ctx.private_static, n))
            })
            .collect();
        Self {
            direct: d,
            strict: ctx.strict,
            new_target: d && ctx.new_target_ok,
            super_property: d && ctx.super_property_ok,
            super_call: d && ctx.super_call_ok,
            in_class_field_init: d && ctx.in_class_field_init,
            private_names,
            private_kinds,
        }
    }

    fn private_name_ok(&self, name: &str) -> bool {
        self.private_names.iter().any(|n| n == name)
    }

    /// Whether [`Allowed::collect`] can find a node (W1).
    fn permits_a_node(&self) -> bool {
        self.new_target || self.super_property || self.super_call || !self.private_names.is_empty()
    }

    /// The caller's private names for BytecodeGen (E9): `#x`, kind, static.
    fn caller_private(&self) -> Vec<(Box<str>, PrivateKind, bool)> {
        self.private_names
            .iter()
            .zip(&self.private_kinds)
            .map(|(n, &(kind, is_static))| (format!("#{n}").into_boxed_str(), kind, is_static))
            .collect()
    }
}

/// What the text of a skeleton unit is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextOf {
    /// Indirect eval code.
    Eval,
    /// A sloppy script (`file.rs`).
    Script,
    /// A sloppy script whose function 0 gives its completion value ([`with_script_completion`]).
    Completion,
    /// A module.
    Module,
}

/// Why [`on_skeleton`] has no unit. None of them is an error of the text: it takes the full path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoUnit {
    /// The thread has no room for the walks.
    Room,
    /// oxc found an error in the skeleton, or its stack check stopped the parse.
    Parse,
    /// The stack check of the completion rewrite.
    Rewrite,
    /// The scope pass found the skeleton too deep.
    Scopes,
    /// A skipped body has no function in the skeleton.
    Bodies,
    /// The generator has an error or a limit.
    Code,
}

/// The most AST levels of a skeleton after [`rewrite_completion`]. The recognizer counts
/// `STEP_HEIGHT` levels for the statement that an `if`, a loop or a `with` holds, so there is room
/// for the block that the rewrite puts around it. The value of the last statement adds at most 4
/// ([`rewritten_depth`]).
const SKELETON_HEIGHT: u32 = recognize::MAX_HEIGHT + 4;

/// [`on_worker`] for the skeleton of a text that the recognizer took. The text has no
/// error, so `oxc_semantic` has none to find: it does not run, and the walk of the scope pass gives
/// the nodes their ids (as in `one.rs`, F6). Debug builds run it (`check_skip`).
///
/// It runs with a stack limit ([`crate::l1::LimitScope::small`]). What stops each walk there:
///
/// | Walk | Its stop |
/// |---|---|
/// | oxc_parser | the stack check of layer 1 at each recursion |
/// | the regex parser | does not run: the recognizer has read the literals ([`Literals::Checked`]) |
/// | [`rewrite_completion`], the scope pass, BytecodeGen | their own backstops (l1.rs) |
/// | the spans ([`Cuts::restore`]), the walks of `check_skip` | none, so they start only with the room for [`SKELETON_HEIGHT`] levels |
/// | the end of the AST | no walk: its nodes have no drop code |
fn on_skeleton<R>(
    (skeleton, cuts): (&str, &Cuts),
    skipped: &Skipped<'_>,
    of: TextOf,
    codegen: impl FnOnce(bytecodegen::Parsed<'_>, &scope::ScopeAnalysis) -> Result<R, CodegenError>,
) -> Result<R, NoUnit> {
    // The recognizer bounds the height of the AST (R6), far below the caps of the full path.
    if !crate::l1::passes_fit(SKELETON_HEIGHT) {
        return Err(NoUnit::Room);
    }
    const { assert!(!std::mem::needs_drop::<Program<'static>>()) };
    buffers::with(skeleton.len(), |allocator, kept| {
        let (opts, source_type) = match of {
            TextOf::Module => (SourceOpts::module(), SourceType::mjs()),
            TextOf::Eval | TextOf::Script | TextOf::Completion => {
                (SourceOpts::script(Strictness::Sloppy), SourceType::script())
            }
        };
        let parsed = regex_check::parse_with(allocator, skeleton, source_type, Literals::Checked);
        let mut parsed = parsed.map_err(|_| NoUnit::Parse)?;
        if parsed.fatal_error || parsed.diagnostics.has_errors() {
            return Err(NoUnit::Parse);
        }
        // From here on every offset is one of the text.
        let source = skipped.text;
        cuts.restore(&mut parsed.program, source);
        #[cfg(test)]
        let _limit = no_stack_at(NoUnit::Rewrite);
        if matches!(of, TextOf::Eval | TextOf::Completion) {
            let ast = AstBuilder::from_program(allocator, &parsed.program);
            if !rewrite_completion(&ast, &mut parsed.program) {
                return Err(NoUnit::Rewrite);
            }
        }
        let program = &parsed.program;
        check_skip(|| {
            crate::semantic(source, program).is_ok()
                && crate::check_depth_of(program, source).is_ok_and(|d| d <= SKELETON_HEIGHT)
        });
        #[cfg(test)]
        let _limit = no_stack_at(NoUnit::Scopes);
        let eval = (of == TextOf::Eval).then_some(EvalKind::Indirect);
        let buffers = std::mem::take(kept);
        let root = (of == TextOf::Module, eval);
        let analysis = scope::analyze_skeleton(program, source, skipped, root, buffers)
            .map_err(|_| NoUnit::Scopes)?;
        if !skipped.all_taken() {
            return Err(NoUnit::Bodies);
        }
        let parsed = bytecodegen::Parsed {
            source,
            shared: None,
            opts,
            program,
        };
        let made = codegen(parsed, &analysis).map_err(|_| NoUnit::Code);
        *kept = analysis;
        made
    })
}

#[cfg(test)]
std::thread_local! {
    /// The step of [`on_skeleton`] that has no stack. A text that the recognizer takes stops at none
    /// of these checks.
    static NO_STACK_AT: std::cell::Cell<Option<NoUnit>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn no_stack_at(step: NoUnit) -> Option<crate::l1::LimitScope> {
    (NO_STACK_AT.get() == Some(step)).then(|| crate::l1::LimitScope::room(0))
}

/// Everything after the pre-scan, on the front-end worker or in a small job of the caller's thread
/// (`l1::short_text_here`): the checks and the scope pass, then `codegen`, which also gets the arena
/// of the AST.
fn on_worker<R>(
    source: &SourceText,
    allow: &Allow,
    shim: &mut Shim,
    codegen: impl FnOnce(
        bytecodegen::Parsed<'_>,
        &scope::ScopeAnalysis,
        &Allocator,
    ) -> Result<R, CodegenError>,
) -> Result<R, CodegenError> {
    let allocator = crate::buffers::arena(source.len());
    // As crate::parse: oxc_parser, then the regex literal check (regex_check::parse). A
    // layer-1 stop is read before the diagnostics.
    let mut parsed = match regex_check::parse(&allocator, source, SourceType::script()) {
        Ok(parsed) => parsed,
        Err(stopped) => return Err(stopped.into_error(source).into()),
    };
    // E8, 07 §7 step 5: a regex literal with a lone surrogate is checked again.
    shim.check_regex_literals(source, &mut parsed);
    let has_parse_errors = parsed.diagnostics.has_errors();
    if parsed.fatal_error {
        return Err(syntax(source, parsed.diagnostics.errors()));
    }
    // Layer 2 before any walk of the AST (the walks below recurse), and the run-time budget
    // check of layer 1 (the oxc walks below have no backstop). On the caller (`short_text_here`),
    // a stack stop must return `StackLimit` so the text retries on the worker, which has the room
    // to filter permitted direct-eval diagnostics (`new.target`, `super`, `#x`). On the worker
    // itself, keep the existing syntax-before-depth order.
    let depth = match crate::check_depth_of(&parsed.program, source) {
        Ok(depth) => depth,
        Err(range) if range.kind == RangeErrorKind::StackLimit && !crate::worker::on_worker() => {
            return Err(CompileError::Range(range).into());
        }
        Err(_) if has_parse_errors => return Err(syntax(source, parsed.diagnostics.errors())),
        Err(range) => return Err(CompileError::Range(range).into()),
    };
    // W1: no walk when the caller permits nothing (each `add` of the walk needs a permit).
    let allowed = if allow.permits_a_node() {
        Allowed::collect(&parsed.program, allow)
    } else {
        check_skip(|| Allowed::collect(&parsed.program, allow).spans.is_empty());
        Allowed::default()
    };
    if has_parse_errors {
        let kept: Vec<&OxcDiagnostic> = parsed
            .diagnostics
            .errors()
            .filter(|d| !allowed.drops(d))
            .collect();
        if !kept.is_empty() {
            return Err(syntax(source, kept.into_iter()));
        }
    }
    // E8, 07 §7 steps 4-5: the literals get the real code units (after layer 2: it walks).
    shim.patch(&allocator, source, &mut parsed.program)?;

    let ast = AstBuilder::from_program(&allocator, &parsed.program);
    if !rewrite_completion(&ast, &mut parsed.program) {
        return Err(stack_limit(source));
    }
    if allow.strict {
        crate::force_strict(&allocator, &mut parsed.program);
    }
    // The rewrite adds levels: check again, so the worker stack stays within its budget. W2: not
    // when the bound of the new depth passes both checks.
    if shim.is_empty() && rewritten_depth_fits(depth) {
        check_skip(|| {
            crate::check_depth_of(&parsed.program, source)
                .is_ok_and(|after| after <= rewritten_depth(depth))
        });
    } else {
        crate::check_depth(&parsed.program, source).map_err(CompileError::Range)?;
    }

    let oxc_parser::ParserReturn {
        program, tokens, ..
    } = parsed;
    let built = SemanticBuilder::new_compiler().build(&program);
    if built.diagnostics.has_errors() {
        // The allowed set (E1-E3), and the redeclarations that are none.
        let kept = built.diagnostics.errors().filter(|d| !allowed.drops(d));
        let ids = built.semantic.scoping();
        scope::redeclare::declaration_errors(source, &program, ids, kept)?;
    }
    drop(allowed);
    // W3: the walk can only fail at `arguments` with that flag and at a private name.
    // (A text with no token list: the walk looks.)
    let private = !regex_check::is_listed(source) || has_private_name(&tokens);
    if allow.in_class_field_init || private {
        post_checks(source, &program, allow)?;
    } else {
        check_skip(|| !PrivateNode::any(&program) && post_checks(source, &program, allow).is_ok());
    }

    let strictness = if allow.strict {
        Strictness::Strict
    } else {
        Strictness::Sloppy
    };
    let opts = SourceOpts::script(strictness);
    let kind = if allow.direct {
        EvalKind::Direct
    } else {
        EvalKind::Indirect
    };
    let mut analysis = {
        let fe = FrontEnd {
            source,
            opts,
            program: &program,
            semantic: &built.semantic,
        };
        debug_assert_eq!(fe.opts.goal(), Goal::Script);
        scope::analyze_eval(&fe, kind)?
    };
    // `oxc_semantic` (~10-15 MiB on a 1 MB bundle) is read only by the scope pass.
    // Drop it before codegen and before `desk.park` to cut peak RSS and kept memory.
    drop(built);
    analysis.set_caller_private(allow.caller_private());
    let parsed = bytecodegen::Parsed {
        source,
        shared: Some(source),
        opts,
        program: &program,
    };
    codegen(parsed, &analysis, &allocator)
}

/// Layer 1: the backstop of `rewrite_completion` stopped the walk.
fn stack_limit(source: &str) -> CodegenError {
    CodegenError::Compile(CompileError::Range(RangeError::stack_limit(source, None)))
}

fn too_deep(layer: DepthLayer, source: &str, at: u32) -> CodegenError {
    CodegenError::Compile(CompileError::Range(RangeError::too_deep(
        layer,
        source,
        Some(at),
    )))
}

fn syntax<'d>(source: &str, diagnostics: impl Iterator<Item = &'d OxcDiagnostic>) -> CodegenError {
    CodegenError::Compile(CompileError::Syntax(crate::early_errors(
        source,
        diagnostics,
    )))
}

fn syntax_at(source: &str, message: String, span: Span) -> CodegenError {
    let span = ByteSpan::of(span);
    CodegenError::Compile(CompileError::Syntax(EarlyErrors {
        errors: vec![SyntaxError {
            message,
            span: Some(span),
            position: Some(LineMap::new(source.as_bytes()).position(span.start)),
        }],
    }))
}

// ---------------------------------------------------------------------------------------------
// The allowed set (E1-E3)

/// The context-dependent early errors that a caller can permit (E2), each known by oxc's
/// message (oxc gives these diagnostics no code). A `#x` has two: outside any class of the
/// eval code, and inside one that does not declare it (AllPrivateIdentifiersValid).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum AllowKind {
    NewTarget,
    SuperProperty,
    SuperCall,
    PrivateName,
}

impl AllowKind {
    /// The kind of `d`, if it is one of the four errors.
    fn of(d: &OxcDiagnostic) -> Option<AllowKind> {
        let m: &str = &d.message;
        Some(match m {
            "Unexpected new.target expression" => Self::NewTarget,
            "'super' can only be referenced in members of derived classes or object literal \
             expressions." => Self::SuperProperty,
            "Super calls are not permitted outside constructors or in nested functions inside \
             constructors." => Self::SuperCall,
            _ if m.starts_with("Private identifier '#")
                && m.ends_with("' is not allowed outside class bodies")
                || m.starts_with("Private field '#")
                    && m.ends_with("' must be declared in an enclosing class") =>
            {
                Self::PrivateName
            }
            _ => return None,
        })
    }
}

/// The nodes whose context-dependent oxc diagnostic is dropped.
#[derive(Default)]
struct Allowed {
    /// Sorted, deduplicated `(start, end, kind)`.
    spans: Vec<(u32, u32, AllowKind)>,
}

impl Allowed {
    fn collect(program: &Program<'_>, allow: &Allow) -> Self {
        let mut walk = AllowWalk {
            allow,
            functions: 0,
            out: Allowed::default(),
        };
        walk.visit_program(program);
        let mut out = walk.out;
        out.spans.sort_unstable();
        out.spans.dedup();
        out
    }

    /// The diagnostic is the error of an allowed node's kind, and its label (primary, else
    /// the first) is exactly that node.
    fn drops(&self, d: &OxcDiagnostic) -> bool {
        let Some(kind) = AllowKind::of(d) else {
            return false;
        };
        let Some(label) = d
            .labels
            .iter()
            .find(|l| l.primary())
            .or_else(|| d.labels.first())
        else {
            return false;
        };
        let start = label.offset();
        self.spans
            .binary_search(&(start, start.saturating_add(label.len()), kind))
            .is_ok()
    }
}

struct AllowWalk<'s> {
    allow: &'s Allow,
    /// Functions, methods, field initializers and static blocks of the eval code around the
    /// current node (arrows do not count): `new.target` and `super` there are not the
    /// caller's.
    functions: u32,
    out: Allowed,
}

impl AllowWalk<'_> {
    fn add(&mut self, span: Span, kind: AllowKind) {
        self.out.spans.push((span.start, span.end, kind));
    }

    /// `super` as the object of a non-optional `super.x` / `super[x]` (§13.3.7
    /// SuperProperty) at the eval code's own function level.
    fn super_object(&mut self, object: &Expression<'_>, optional: bool) {
        if let Expression::Super(sup) = object
            && !optional
            && self.functions == 0
            && self.allow.super_property
        {
            self.add(sup.span, AllowKind::SuperProperty);
        }
    }

    fn nested(&mut self, f: impl FnOnce(&mut Self)) {
        self.functions += 1;
        f(self);
        self.functions -= 1;
    }
}

impl<'a> Visit<'a> for AllowWalk<'_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.nested(|w| walk::walk_function(w, it, flags));
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if it.key.is_computed() {
            self.visit_property_key(&it.key);
        }
        if let Some(value) = &it.value {
            self.nested(|w| w.visit_expression(value));
        }
    }

    fn visit_accessor_property(&mut self, it: &AccessorProperty<'a>) {
        if it.key.is_computed() {
            self.visit_property_key(&it.key);
        }
        if let Some(value) = &it.value {
            self.nested(|w| w.visit_expression(value));
        }
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        self.nested(|w| walk::walk_static_block(w, it));
    }

    fn visit_new_target(&mut self, it: &NewTarget) {
        if self.functions == 0 && self.allow.new_target {
            self.add(it.span, AllowKind::NewTarget);
        }
    }

    /// `super.x`. Any other `super` (optional, parenthesized, bare) is never added.
    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        self.super_object(&it.object, it.optional);
        walk::walk_static_member_expression(self, it);
    }

    /// `super[x]`.
    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        self.super_object(&it.object, it.optional);
        walk::walk_computed_member_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if matches!(it.callee, Expression::Super(_)) {
            if self.functions == 0 && self.allow.super_call {
                self.add(it.span, AllowKind::SuperCall);
            }
            self.visit_arguments(&it.arguments);
            return;
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        if self.allow.private_name_ok(it.field.name.as_str()) {
            self.add(it.field.span, AllowKind::PrivateName);
        }
        walk::walk_private_field_expression(self, it);
    }

    fn visit_private_in_expression(&mut self, it: &PrivateInExpression<'a>) {
        if self.allow.private_name_ok(it.left.name.as_str()) {
            self.add(it.left.span, AllowKind::PrivateName);
        }
        walk::walk_private_in_expression(self, it);
    }
}

// ---------------------------------------------------------------------------------------------
// Post-checks (PerformEval steps 10-11 and AllPrivateIdentifiersValid)

/// The checks. A `#x` that only the caller's class declares passes (E9).
fn post_checks(source: &str, program: &Program<'_>, allow: &Allow) -> Result<(), CodegenError> {
    let mut walk = PostWalk {
        allow,
        functions: 0,
        classes: Vec::new(),
        error: None,
    };
    walk.visit_program(program);
    match walk.error {
        None => Ok(()),
        Some((message, span)) => Err(syntax_at(source, message, span)),
    }
}

/// W3: a text of these tokens holds a private name. The parser makes each private name node from
/// a token of this kind, and the list holds every token of the final AST (`regex_check.rs`).
fn has_private_name(tokens: &[Token]) -> bool {
    tokens.iter().any(|t| t.kind() == Kind::PrivateIdentifier)
}

struct PostWalk<'s> {
    allow: &'s Allow,
    /// Non-arrow functions around the node (ContainsArguments does not look inside them).
    functions: u32,
    /// The private names declared by the classes of the eval code around the node.
    classes: Vec<Vec<String>>,
    /// The first error (source order of the walk).
    error: Option<(String, Span)>,
}

impl PostWalk<'_> {
    fn fail(&mut self, message: String, span: Span) {
        if self.error.is_none() {
            self.error = Some((message, span));
        }
    }

    fn private_ref(&mut self, name: &str, span: Span) {
        if self.classes.iter().any(|c| c.iter().any(|n| n == name))
            || self.allow.private_name_ok(name)
        {
            return;
        }
        self.fail(
            format!("Private field '#{name}' must be declared in an enclosing class"),
            span,
        );
    }
}

impl<'a> Visit<'a> for PostWalk<'_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.functions += 1;
        walk::walk_function(self, it, flags);
        self.functions -= 1;
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        // PerformEval step 10.b / 11: inClassFieldInitializer and ContainsArguments.
        if self.allow.in_class_field_init && self.functions == 0 && it.name == "arguments" {
            self.fail(
                "'arguments' is not allowed in class field initializer or static \
                 initialization block"
                    .to_owned(),
                it.span,
            );
        }
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        // The heritage sees the outer private names only (ClassTail AllPrivateIdentifiersValid).
        if let Some(heritage) = &it.heritage {
            self.visit_expression(&heritage.expression);
        }
        let declared = it
            .body
            .body
            .iter()
            .filter_map(|e| match e {
                ClassElement::MethodDefinition(m) => Some(&m.key),
                ClassElement::PropertyDefinition(p) => Some(&p.key),
                ClassElement::AccessorProperty(p) => Some(&p.key),
                _ => None,
            })
            .filter_map(|k| match k {
                PropertyKey::PrivateIdentifier(id) => Some(id.name.as_str().to_owned()),
                _ => None,
            })
            .collect();
        self.classes.push(declared);
        self.visit_class_body(&it.body);
        self.classes.pop();
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        self.private_ref(it.field.name.as_str(), it.field.span);
        walk::walk_private_field_expression(self, it);
    }

    fn visit_private_in_expression(&mut self, it: &PrivateInExpression<'a>) {
        self.private_ref(it.left.name.as_str(), it.left.span);
        walk::walk_private_in_expression(self, it);
    }
}

// ---------------------------------------------------------------------------------------------
// The completion value (E5): V8 `Processor` (src/parsing/rewriter.cc), on the oxc AST

/// Rewrite `program` so that it stores its completion value (ECMA-262 UpdateEmpty rules) into
/// `.result`. Walks statements backwards; `is_set` = every path from here on stores a value
/// first, so the statement need not store; `breakable` = inside a loop, switch or labeled
/// statement, where a `break` or `continue` can skip the later stores.
///
/// Returns false when the layer-1 backstop stopped the walk (l1.rs; only on a thread smaller than
/// the budget). The program is then only partly rewritten and must not be used.
#[must_use]
pub(crate) fn rewrite_completion<'a>(ast: &AstBuilder<'a>, program: &mut Program<'a>) -> bool {
    let mut r = Rewriter {
        ast,
        is_set: false,
        breakable: false,
        backups: 0,
        stopped: false,
    };
    r.process(&mut program.body);
    if r.stopped {
        return false;
    }
    // Directives are ExpressionStatements too (`eval("'a'")` is "a"); they run first, so the
    // last one is the value only when no statement stores one.
    if !r.is_set
        && let Some(last) = program.directives.last()
    {
        let lit = last.expression.clone_in(ast.allocator());
        let value = Expression::StringLiteral(oxc_allocator::Box::new_in(lit, ast));
        let store = r.store(value, last.span);
        program.body.insert(0, store);
    }
    true
}

/// The front end of a Script compiled with its completion value
/// ([`bytecodegen::compile_script_with_completion`]): the `crate::with_front_end` steps, with
/// the E5 rewrite between the parse and oxc_semantic. Only that entry calls it, so a Script
/// compiled on any other path does not change.
///
/// ```text
/// caller thread: prescan (layer 0)
/// front-end worker: crate::parse (sloppy: the rewrite reads the source's own directives)
///   rewrite_completion (`.result` stores; scope/resolve.rs places `.result` in a register)
///   strict: force_strict; layer 2 again (the rewrite adds at most 2 levels)
///   crate::semantic; `consumer` (the scope pass and BytecodeGen)
/// ```
///
/// A Script has no allowed set and no shim (E1-E3, E8): every parser and semantic error stays
/// an error, as in `crate::with_front_end`. (SHIM-TOSTRING) Only
/// [`compile_shim_script_with_completion`] gives the job a shim.
pub(crate) fn with_script_completion<R, F>(
    source: &str,
    strictness: Strictness,
    consumer: F,
) -> Result<R, CodegenError>
where
    R: Send + 'static,
    F: for<'f> FnOnce(&FrontEnd<'f>) -> Result<R, CodegenError> + Send + 'static,
{
    with_script_completion_at(source, strictness, crate::l1::WORKER, consumer)
}

/// [`with_script_completion`] with the job on `stack` (a small worker in the small-stack tests).
pub(crate) fn with_script_completion_at<R, F>(
    source: &str,
    strictness: Strictness,
    stack: crate::l1::Stack,
    consumer: F,
) -> Result<R, CodegenError>
where
    R: Send + 'static,
    F: for<'f> FnOnce(&FrontEnd<'f>) -> Result<R, CodegenError> + Send + 'static,
{
    let consumer = move |fe: &FrontEnd<'_>, _: &Shim| consumer(fe);
    script_completion_job(source, Shim::default(), strictness, stack, consumer)
}

/// Compile the shim text `source` (E8: the form of [`crate::eval_source_text`]) as a Script
/// whose function 0 returns the Script's completion value, as
/// [`compile_script_with_completion`](crate::compile_script_with_completion) does
/// (SHIM-TOSTRING). The test262 runner calls it for `$262.evalScript` of a JS string with a
/// lone surrogate, which no `&str` can hold (07-runtime.md §7, H05-Q3).
///
/// The text is decoded as eval code is (surrogate.rs): a lone surrogate is fine in a comment
/// and in a string, template or regex literal, whose value gets the real code units, and a
/// SyntaxError elsewhere. The unit's source is the parse text (U+FFFD for each lone
/// surrogate, H05 A2). A text with no U+FDD0 gives the unit of
/// `compile_script_with_completion`.
///
/// # Errors
///
/// See [`CodegenError`].
pub fn compile_shim_script_with_completion(
    source: &str,
    strictness: Strictness,
) -> Result<VerifiedUnit, CodegenError> {
    let (text, shim) = crate::surrogate::decode(source);
    script_completion_job(
        &text,
        shim,
        strictness,
        crate::l1::WORKER,
        |fe: &FrontEnd<'_>, shim: &Shim| {
            let analysis = scope::analyze(fe)?;
            let unit = bytecodegen::generate(fe, &analysis, CompileOptions::default())?;
            shim.finish(unit)
        },
    )
}

/// The job of [`with_script_completion_at`] and [`compile_shim_script_with_completion`] on
/// the parse text `source` with its `shim` (SHIM-TOSTRING). With an empty shim it runs the
/// steps of `with_script_completion` (`crate::parse`). Else, as `on_worker` does for eval code
/// (07 §7 steps 4-5), the regex check runs again between the parse and its error check
/// (`function_ctor::parse_part`), and the literals get the real code units (`Shim::patch`)
/// before the rewrite; `consumer` gets the shim for `Shim::finish`.
fn script_completion_job<R, F>(
    source: &str,
    mut shim: Shim,
    strictness: Strictness,
    stack: crate::l1::Stack,
    consumer: F,
) -> Result<R, CodegenError>
where
    R: Send + 'static,
    F: for<'f> FnOnce(&FrontEnd<'f>, &Shim) -> Result<R, CodegenError> + Send + 'static,
{
    let estimate = crate::prescan::estimate(source.as_bytes(), false);
    if estimate.depth > PRESCAN_CAP && !crate::depth::layer0_off() {
        return Err(too_deep(DepthLayer::PreScan, source, estimate.at));
    }
    let owned: SourceText = source.into();
    let job = move || {
        let allocator = crate::buffers::arena(owned.len());
        let mut program = if shim.is_empty() {
            let sloppy = SourceOpts::script(Strictness::Sloppy);
            crate::parse(&allocator, &owned, sloppy)?
        } else {
            let mut program = crate::function_ctor::parse_part(&allocator, &owned, &shim)?;
            shim.patch(&allocator, &owned, &mut program)?;
            program
        };
        let ast = AstBuilder::from_program(&allocator, &program);
        if !rewrite_completion(&ast, &mut program) {
            return Err(stack_limit(&owned));
        }
        if strictness == Strictness::Strict {
            crate::force_strict(&allocator, &mut program);
        }
        crate::check_depth(&program, &owned).map_err(CompileError::Range)?;
        let semantic = crate::semantic(&owned, &program)?;
        consumer(
            &FrontEnd {
                source: &owned,
                opts: SourceOpts::script(strictness),
                program: &program,
                semantic: &semantic,
            },
            &shim,
        )
    };
    let ran = crate::l1::run(stack, job);
    buffers::make_room(source.len(), false);
    match ran {
        Ok(result) => result,
        Err(spawn) => Err(CompileError::Range(RangeError {
            kind: RangeErrorKind::StackUnavailable,
            message: spawn.message,
            span: None,
            position: None,
        })
        .into()),
    }
}

/// The bound of the AST depth (`depth.rs`) after [`rewrite_completion`] and `crate::force_strict`
/// of a program of depth `depth`: `2 * depth + 4`.
///
/// A path of the new AST is a path of the old one (at most `depth` nodes) with these additions:
///
/// | Addition | Levels |
/// |---|---|
/// | `wrap_undefined_before`: a block around the one statement that an `if`, a loop or a `with` holds. Each of these parents is a node of the old path, and `Program` is not one | at most `depth - 1` |
/// | `store`: the assignment, and the sequence of a function or class value, around the expression of a statement. The rewrite does not go into an expression, so once on a path | at most 2 |
/// | or the path ends in a statement that the rewrite made: statement, assignment, `void`, `0`. Its parent is an old node or a block counted above | 4 |
///
/// So at most `depth + (depth - 1) + 4`. The directive of `force_strict` is at depth 3.
const fn rewritten_depth(depth: u32) -> u32 {
    2 * depth + 4
}

/// W2: a program of AST depth `depth` (at most `AST_CAP`) passes `crate::check_depth` after the
/// rewrite. One level more than the bound, as `depth::check_ast_depth` asks of its backstop.
fn rewritten_depth_fits(depth: u32) -> bool {
    let bound = rewritten_depth(depth);
    bound <= AST_CAP && crate::l1::passes_fit(bound + 1)
}

/// W1 to W3: a build with debug assertions, and each test build of this crate, runs the skipped
/// walk `known` and asserts that its result is the known one. The release corpus run of CI
/// (`bytecodegen/corpus.rs`) is a test build and compiles every corpus file as eval code.
#[track_caller]
fn check_skip(known: impl FnOnce() -> bool) {
    if cfg!(any(test, debug_assertions)) {
        assert!(known(), "a skipped walk has another result (W1 to W3)");
    }
}

/// The check of W3's rule: no private name token means no private name node. The post-checks alone
/// do not show a wrong answer of [`has_private_name`]: for an indirect eval (all corpus files)
/// oxc_semantic reports an undeclared name before them.
struct PrivateNode(bool);

impl PrivateNode {
    fn any(program: &Program<'_>) -> bool {
        let mut walk = Self(false);
        walk.visit_program(program);
        walk.0
    }
}

impl<'a> Visit<'a> for PrivateNode {
    fn visit_private_identifier(&mut self, _: &PrivateIdentifier<'a>) {
        self.0 = true;
    }
}

struct Rewriter<'r, 'a> {
    ast: &'r AstBuilder<'a>,
    is_set: bool,
    breakable: bool,
    /// Backup bindings made so far (`.result_backup0`, ...).
    backups: u32,
    /// Layer 1: the backstop stopped the walk.
    stopped: bool,
}

impl<'a> Rewriter<'_, 'a> {
    fn name(&self, text: &str) -> &'a str {
        self.ast.allocator().alloc_str(text)
    }

    /// `.result = value` (or `.x = value` for a backup) as an expression statement.
    fn assign(&self, target: &'a str, value: Expression<'a>, span: Span) -> Statement<'a> {
        let left = AssignmentTarget::new_assignment_target_identifier(
            Span::empty(span.start),
            target,
            self.ast,
        );
        let expr = Expression::new_assignment_expression(
            span,
            AssignmentOperator::Assign,
            left,
            value,
            self.ast,
        );
        Statement::new_expression_statement(span, expr, self.ast)
    }

    /// `.result = value`. A function or class value goes through a one-element sequence, so
    /// NamedEvaluation does not name it `.result`.
    fn store(&self, value: Expression<'a>, span: Span) -> Statement<'a> {
        let value = if is_function_like(&value) {
            let list = oxc_allocator::Vec::from_array_in([value], self.ast);
            Expression::new_sequence_expression(span, list, self.ast)
        } else {
            value
        };
        self.assign(self.name(EVAL_RESULT), value, span)
    }

    fn store_undefined(&self, span: Span) -> Statement<'a> {
        let at = Span::empty(span.start);
        self.store(Expression::new_void_0(at, self.ast), at)
    }

    /// `{ .result = void 0; s }` in place of `s` (a single-statement position).
    fn wrap_undefined_before(&self, s: &mut Statement<'a>) {
        let span = s.span();
        let inner = s.take_in(self.ast);
        let list = oxc_allocator::Vec::from_array_in([self.store_undefined(span), inner], self.ast);
        *s = Statement::new_block_statement(span, list, self.ast);
    }

    fn single(&mut self, s: &mut Statement<'a>) {
        if self.visit(s) {
            self.wrap_undefined_before(s);
        }
    }

    /// V8 `Process`: backwards, and only as far as a store can still matter.
    fn process(&mut self, list: &mut oxc_allocator::Vec<'a, Statement<'a>>) {
        let mut i = list.len();
        while i > 0 && (self.breakable || !self.is_set) {
            i -= 1;
            if self.visit(&mut list[i]) {
                let store = self.store_undefined(list[i].span());
                list.insert(i, store);
            }
        }
    }

    fn breakable(&mut self, f: impl FnOnce(&mut Self)) {
        let saved = self.breakable;
        self.breakable = true;
        f(self);
        self.breakable = saved;
    }

    /// Rewrites `s`. Returns true if `.result = undefined` must run just before it (V8
    /// `AssignUndefinedBefore`).
    fn visit(&mut self, s: &mut Statement<'a>) -> bool {
        // Layer 1 backstop (l1.rs): the walk recurses with the statement nesting.
        if self.stopped || crate::l1::below_limit() {
            self.stopped = true;
            return false;
        }
        match s {
            Statement::BlockStatement(b) => {
                self.process(&mut b.body);
                false
            }
            Statement::ExpressionStatement(e) => {
                if !self.is_set {
                    let span = e.expression.span();
                    let value = e.expression.take_in(self.ast);
                    let Statement::ExpressionStatement(store) = self.store(value, span) else {
                        unreachable!("store makes an expression statement")
                    };
                    e.expression = store.unbox().expression;
                    self.is_set = true;
                }
                false
            }
            Statement::IfStatement(i) => {
                let set_after = self.is_set;
                self.single(&mut i.consequent);
                let set_in_then = self.is_set;
                self.is_set = set_after;
                if let Some(alternate) = &mut i.alternate {
                    self.single(alternate);
                }
                let before = !(set_in_then && self.is_set);
                self.is_set = true;
                before
            }
            Statement::ForStatement(_)
            | Statement::ForInStatement(_)
            | Statement::ForOfStatement(_)
            | Statement::WhileStatement(_)
            | Statement::DoWhileStatement(_) => {
                self.breakable(|r| r.single(loop_body(s)));
                self.is_set = true;
                true
            }
            Statement::TryStatement(t) => {
                let t = &mut **t;
                let Some(finalizer) = &mut t.finalizer else {
                    let handler = t.handler.as_mut().expect("a try has a catch or a finally");
                    return self.try_catch(&mut t.block.body, &mut handler.body.body);
                };
                if self.breakable {
                    // A break or continue in the finally block replaces the completion.
                    self.is_set = true;
                    self.process(&mut finalizer.body);
                    if !self.is_set {
                        let store = self.store_undefined(finalizer.span);
                        finalizer.body.insert(0, store);
                    }
                    // On a normal completion the finally block keeps the value it found.
                    let backup = self.name(&format!("{EVAL_RESULT}_backup{}", self.backups));
                    self.backups += 1;
                    let at = Span::empty(finalizer.span.start);
                    let end = Span::empty(finalizer.span.end);
                    let result = self.name(EVAL_RESULT);
                    let read = Expression::new_identifier(at, result, self.ast);
                    let save = self.assign(backup, read, at);
                    let read_backup = Expression::new_identifier(end, backup, self.ast);
                    let restore = self.assign(result, read_backup, end);
                    finalizer.body.insert(0, save);
                    finalizer.body.push(restore);
                    self.is_set = false;
                }
                let before = match &mut t.handler {
                    Some(handler) => self.try_catch(&mut t.block.body, &mut handler.body.body),
                    None => {
                        self.process(&mut t.block.body);
                        !self.is_set
                    }
                };
                self.is_set = true;
                before
            }
            Statement::SwitchStatement(sw) => {
                self.breakable(|r| {
                    for case in sw.cases.iter_mut().rev() {
                        r.process(&mut case.consequent);
                    }
                });
                self.is_set = true;
                true
            }
            Statement::BreakStatement(_) | Statement::ContinueStatement(_) => {
                self.is_set = false;
                false
            }
            Statement::WithStatement(w) => {
                self.single(&mut w.body);
                let before = !self.is_set;
                self.is_set = true;
                before
            }
            // A labeled statement is a break target. Its `.result = undefined` goes before the
            // label: a labeled loop must stay a loop (`continue l`).
            Statement::LabeledStatement(l) => {
                let mut before = false;
                self.breakable(|r| before = r.visit(&mut l.body));
                before
            }
            // `throw` never completes; `return` is an early error in eval code.
            Statement::ThrowStatement(_) | Statement::ReturnStatement(_) => {
                self.is_set = true;
                false
            }
            // Declarations, `;` and `debugger` produce no value.
            _ => false,
        }
    }

    /// V8 `VisitTryCatchStatement`.
    fn try_catch(
        &mut self,
        block: &mut oxc_allocator::Vec<'a, Statement<'a>>,
        catch: &mut oxc_allocator::Vec<'a, Statement<'a>>,
    ) -> bool {
        let set_after = self.is_set;
        self.process(block);
        let set_in_try = self.is_set;
        self.is_set = set_after;
        self.process(catch);
        if !self.is_set {
            let at = catch.first().map_or(SPAN, GetSpan::span);
            let store = self.store_undefined(at);
            catch.insert(0, store);
        }
        self.is_set = true;
        !set_in_try
    }
}

/// The body of a loop statement.
fn loop_body<'s, 'a>(s: &'s mut Statement<'a>) -> &'s mut Statement<'a> {
    match s {
        Statement::ForStatement(f) => &mut f.body,
        Statement::ForInStatement(f) => &mut f.body,
        Statement::ForOfStatement(f) => &mut f.body,
        Statement::WhileStatement(w) => &mut w.body,
        Statement::DoWhileStatement(d) => &mut d.body,
        _ => unreachable!("not a loop"),
    }
}

/// A function, arrow or class expression, maybe in parentheses: an assignment would name it.
fn is_function_like(e: &Expression<'_>) -> bool {
    match e {
        Expression::ParenthesizedExpression(p) => is_function_like(&p.expression),
        Expression::FunctionExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::ClassExpression(_) => true,
        _ => false,
    }
}

/// The full path of the plain indirect eval text `source` up to codegen, for the check of the
/// recognizer (`recognize/oracle.rs`): `f` gets the AST and the scope analysis. On a front-end
/// worker. As in [`compile_lazy_at`], layer 0 does not stop a text that the recognizer takes.
#[cfg(any(test, debug_assertions))]
pub(crate) fn analyzed<R>(
    source: &str,
    f: impl FnOnce(bytecodegen::Parsed<'_>, &scope::ScopeAnalysis) -> R,
) -> Result<R, CodegenError> {
    let estimate = crate::prescan::estimate(source.as_bytes(), false);
    let takes = || recognize::recognize(source, Code::Script).is_ok();
    if estimate.depth > PRESCAN_CAP && !takes() {
        return Err(too_deep(DepthLayer::PreScan, source, estimate.at));
    }
    let allow = Allow::from_context(&EvalContext::default());
    on_worker(
        &source.into(),
        &allow,
        &mut Shim::default(),
        |parsed, sa, _| Ok(f(parsed, sa)),
    )
}

/// Test only, the T-PASS columns of `probe::measure_forms`: the 4 walks of the eval path after
/// layer 2 on the shim text `source`, in the order of `on_worker` (`Allowed::collect`,
/// `Shim::patch`, `rewrite_completion`, `post_checks`), and the one of a skeleton
/// ([`Cuts::restore`]), each one run by `measure`, which gives the stack bytes that it used. Give `source` a lone surrogate (shim text), else `Shim::patch`
/// does not walk. `None` if the text has an error (it is no eval code).
#[cfg(test)]
pub(crate) fn measure_walks(
    source: &str,
    measure: &mut dyn FnMut(&mut dyn FnMut()) -> usize,
) -> Option<[usize; 5]> {
    let (text, mut shim) = crate::surrogate::decode(source);
    let text: &str = &text;
    let allocator = crate::buffers::arena(text.len());
    let mut parsed = crate::regex_check::parse(&allocator, text, SourceType::script()).ok()?;
    if parsed.diagnostics.has_errors() {
        return None;
    }
    let allow = Allow::from_context(&EvalContext::default());
    let collect = measure(&mut || {
        std::hint::black_box(Allowed::collect(&parsed.program, &allow));
    });
    let cuts = Cuts::one();
    let restore = measure(&mut || cuts.restore(&mut parsed.program, text));
    let mut patched = Ok(());
    let patch = measure(&mut || patched = shim.patch(&allocator, text, &mut parsed.program));
    let ast = AstBuilder::from_program(&allocator, &parsed.program);
    let mut rewritten = true;
    let rewrite = measure(&mut || rewritten = rewrite_completion(&ast, &mut parsed.program));
    let mut checked = Ok(());
    let post = measure(&mut || checked = post_checks(text, &parsed.program, &allow));
    let used = [collect, patch, rewrite, post, restore];
    (patched.is_ok() && rewritten && checked.is_ok()).then_some(used)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Layer 1: the backstop of `rewrite_completion` (l1.rs; T-PASS). With a limit 32 KiB below
    /// the walk (as on a thread smaller than the budget), a deep block nest stops the rewrite
    /// (`on_worker` then gives StackLimit); with the limit of the real worker it does not.
    #[test]
    fn the_rewrite_stops_at_the_stack_limit() {
        let src = format!("{}0;{}", "{".repeat(3_000), "}".repeat(3_000));
        let (stopped, full) = crate::worker::run(crate::stack::WORKER_STACK_BYTES, move || {
            let allocator = crate::buffers::arena(src.len());
            let mut parsed = Parser::new(&allocator, &src, SourceType::script()).parse();
            assert!(!parsed.diagnostics.has_errors());
            let ast = AstBuilder::from_program(&allocator, &parsed.program);
            let stopped = {
                let _tight = crate::l1::LimitScope::room(32 << 10);
                !rewrite_completion(&ast, &mut parsed.program)
            };
            let mut again = Parser::new(&allocator, &src, SourceType::script()).parse();
            (stopped, rewrite_completion(&ast, &mut again.program))
        })
        .unwrap();
        assert!(stopped, "the rewrite did not stop at the limit");
        assert!(full, "the rewrite stopped on the real worker");
    }

    /// A direct eval in a plain function of a sloppy script.
    fn direct() -> EvalContext {
        EvalContext {
            direct: true,
            in_function: true,
            new_target_ok: true,
            ..EvalContext::default()
        }
    }

    /// The front-end answer for `src` (the checks and the scope pass, no BytecodeGen: class
    /// fields and private names are P2-CLS-CG's codegen).
    fn outcome(src: &str, ctx: &EvalContext) -> String {
        let allow = Allow::from_context(ctx);
        let owned = src.into();
        let r = crate::worker::run(crate::stack::WORKER_STACK_BYTES, move || {
            on_worker(&owned, &allow, &mut Shim::default(), |_, _, _| Ok(()))
        })
        .expect("a worker");
        match r {
            Ok(()) => "ok".to_owned(),
            Err(CodegenError::Compile(CompileError::Syntax(e))) => {
                format!("syntax: {}", e.first().message)
            }
            Err(CodegenError::Unsupported(u)) => format!("unsupported: {}", u.feature),
            Err(e) => format!("other: {e}"),
        }
    }

    fn disasm(src: &str, ctx: &EvalContext) -> String {
        let unit = compile_eval(src, ctx, CompileOptions::default()).expect("compiles");
        ep9_bytecode::disassemble(unit.unit())
    }

    /// The 6 rows of docs/upstream/oxc-eval-parse-options.md, each in a context that allows
    /// the construct and in one that does not (the spec answer; node v24 agrees).
    #[test]
    fn the_six_oxc_rows() {
        let none = EvalContext {
            direct: true,
            ..EvalContext::default()
        };
        let method = EvalContext {
            in_method: true,
            super_property_ok: true,
            ..direct()
        };
        let derived = EvalContext {
            in_derived_ctor: true,
            super_property_ok: true,
            super_call_ok: true,
            ..direct()
        };
        let private = EvalContext {
            private_names: vec!["x".to_owned()],
            ..direct()
        };
        let field = EvalContext {
            in_class_field_init: true,
            ..direct()
        };
        let strict = EvalContext {
            strict: true,
            ..direct()
        };
        let rows: [(&str, &EvalContext, &str); 12] = [
            ("new.target", &direct(), "ok"),
            (
                "new.target",
                &none,
                "syntax: new.target expression is not allowed here",
            ),
            ("super.x", &method, "ok"),
            (
                "super.x",
                &direct(),
                "syntax: 'super' keyword unexpected here",
            ),
            ("super()", &derived, "ok"),
            (
                "super()",
                &method,
                "syntax: 'super' keyword unexpected here",
            ),
            ("this.#x", &private, "ok"),
            (
                "this.#x",
                &direct(),
                "syntax: Private field '#x' must be declared in an enclosing class",
            ),
            (
                "arguments",
                &field,
                "syntax: 'arguments' is not allowed in class field initializer or static \
                 initialization block",
            ),
            ("arguments", &direct(), "ok"),
            (
                "with (o) {}",
                &strict,
                "syntax: Strict mode code may not include a with statement",
            ),
            ("with (o) {}", &direct(), "ok"),
        ];
        for (src, ctx, want) in rows {
            assert_eq!(outcome(src, ctx), want, "{src} in {ctx:?}");
        }
    }

    #[test]
    fn script_only_errors_stay_errors() {
        let indirect = EvalContext::default();
        assert_eq!(
            outcome("return 1", &direct()),
            "syntax: Illegal return statement"
        );
        assert_eq!(
            outcome("new.target", &indirect),
            "syntax: new.target expression is not allowed here"
        );
        // Indirect eval ignores the caller flags (E4).
        let flags = EvalContext {
            direct: false,
            new_target_ok: true,
            super_property_ok: true,
            private_names: vec!["x".to_owned()],
            ..EvalContext::default()
        };
        assert!(outcome("new.target", &flags).starts_with("syntax: "));
        assert!(outcome("super.x", &flags).starts_with("syntax: "));
        assert!(outcome("this.#x", &flags).starts_with("syntax: "));
        // An allowed node does not hide another error.
        assert_eq!(
            outcome("new.target; return", &direct()),
            "syntax: Illegal return statement"
        );
        // `yield` and `await` are identifiers in a sloppy Script.
        assert_eq!(
            outcome("var yield = 1, await = 2; yield + await", &direct()),
            "ok"
        );
    }

    /// A caller that allows `super.x` allows only a plain member access on `super`
    /// (§13.3.7 SuperProperty): an optional chain on `super`, a parenthesized `super` and a
    /// bare `super` stay SyntaxErrors (node v24: "'super' keyword unexpected here").
    #[test]
    fn only_a_plain_super_member_is_allowed() {
        let method = EvalContext {
            in_method: true,
            super_property_ok: true,
            ..direct()
        };
        for src in [
            "super?.x",
            "super?.[\"x\"]",
            "super?.x()",
            "(super)?.x",
            "(super).x",
            "(super)[0]",
            "super",
            "super?.()",
        ] {
            let got = outcome(src, &method);
            assert!(got.starts_with("syntax: "), "{src}: {got}");
        }
        for src in [
            "super.x",
            "super[0]",
            "super.x?.y",
            "super[0]?.()",
            "super.x()",
            "super.x = 1",
            "super.x++",
            "[super.x] = [1]",
            "() => super.x",
        ] {
            assert_eq!(outcome(src, &method), "ok", "{src}");
        }
    }

    /// Only the context-dependent diagnostic of each allowed node is dropped: another
    /// diagnostic whose label is the same span stays.
    #[test]
    fn only_the_allowed_kind_is_dropped() {
        let allocator = crate::buffers::arena(0);
        let src = "new.target; super.x; this.#x; super()";
        let parsed = Parser::new(&allocator, src, SourceType::script()).parse();
        let allow = Allow::from_context(&EvalContext {
            in_derived_ctor: true,
            super_property_ok: true,
            super_call_ok: true,
            private_names: vec!["x".to_owned()],
            ..direct()
        });
        let allowed = Allowed::collect(&parsed.program, &allow);
        let rows = [
            (Span::new(0, 10), "Unexpected new.target expression"),
            (
                Span::new(12, 17),
                "'super' can only be referenced in members of derived classes or object \
                 literal expressions.",
            ),
            (
                Span::new(26, 28),
                "Private identifier '#x' is not allowed outside class bodies",
            ),
            (
                Span::new(26, 28),
                "Private field '#x' must be declared in an enclosing class",
            ),
            (
                Span::new(30, 37),
                "Super calls are not permitted outside constructors or in nested functions \
                 inside constructors.",
            ),
        ];
        for (span, message) in rows {
            let d = OxcDiagnostic::error(message).with_label(span);
            assert!(allowed.drops(&d), "{message} at {span:?}");
            let other = OxcDiagnostic::error("Unexpected token").with_label(span);
            assert!(!allowed.drops(&other), "another error at {span:?}");
        }
        // The right message at another node's span stays too.
        let d = OxcDiagnostic::error(rows[0].1).with_label(rows[1].0);
        assert!(!allowed.drops(&d));
    }

    /// W1: the walk finds a node only if the caller permits something. Each permit alone lets it
    /// find its node; with none it finds nothing in the same text.
    #[test]
    fn without_a_permit_the_allow_walk_finds_nothing() {
        let allocator = crate::buffers::arena(0);
        let src = "new.target; super.x; super[0]; this.#x; #x in this; super(); () => new.target";
        let parsed = Parser::new(&allocator, src, SourceType::script()).parse();
        let none = EvalContext {
            direct: true,
            in_class_field_init: true,
            ..EvalContext::default()
        };
        let every = EvalContext {
            new_target_ok: true,
            super_property_ok: true,
            super_call_ok: true,
            private_names: vec!["x".to_owned()],
            ..none.clone()
        };
        let rows = [
            (none.clone(), 0),
            (
                EvalContext {
                    direct: false,
                    ..every.clone()
                },
                0,
            ),
            (
                EvalContext {
                    private_names: vec![".brand".to_owned()],
                    ..none.clone()
                },
                0,
            ),
            (
                EvalContext {
                    new_target_ok: true,
                    ..none.clone()
                },
                2,
            ),
            (
                EvalContext {
                    super_property_ok: true,
                    ..none.clone()
                },
                2,
            ),
            (
                EvalContext {
                    super_call_ok: true,
                    ..none.clone()
                },
                1,
            ),
            (
                EvalContext {
                    private_names: vec!["x".to_owned()],
                    ..none.clone()
                },
                2,
            ),
            (every, 7),
        ];
        for (ctx, nodes) in rows {
            let allow = Allow::from_context(&ctx);
            let found = Allowed::collect(&parsed.program, &allow).spans.len();
            assert_eq!(found, nodes, "{ctx:?}");
            assert_eq!(allow.permits_a_node(), nodes > 0, "{ctx:?}");
        }
    }

    /// W3: a private name in any place is a token of its kind; a `#` of another kind is not.
    #[test]
    fn a_private_name_is_always_in_the_token_list() {
        for (src, private) in [
            ("this.#x", true),
            ("#x in this", true),
            ("a?.b.#x", true),
            ("class C { #x }", true),
            ("class C { static async *#x() {} }", true),
            ("class C { get #x() { return 1 } }", true),
            ("(a = b.#x) => a", true),
            ("`${`${a.#x}`}`", true),
            ("this.#\\u0078", true),
            ("this.#x\\u0078", true),
            ("'#x' + \"#y\" + `#z${1}#w`; // #c", false),
            ("/#x/.test('a'); /* this.#x */ ({ '#k': 1 })['#k']", false),
            ("#!/usr/bin/env node\nclass C { x = 1 }", false),
        ] {
            let allocator = crate::buffers::arena(src.len());
            let _scope = crate::l1::LimitScope::room(1 << 20);
            let parsed = crate::regex_check::parse(&allocator, src, SourceType::script());
            let parsed = parsed.expect(src);
            assert!(!parsed.fatal_error, "{src}");
            assert_eq!(has_private_name(&parsed.tokens), private, "{src}");
        }
    }

    /// W2: the AST depth after the rewrite and `force_strict` is within the bound, for the
    /// shapes that add levels on every node of a path.
    #[test]
    fn the_rewrite_stays_within_its_depth_bound() {
        let nest = |open: &str, middle: &str, close: &str, n: usize| {
            format!("{}{middle}{}", open.repeat(n), close.repeat(n))
        };
        let mut texts: Vec<String> = [
            "",
            ";",
            "1",
            "'use strict'",
            "'a'",
            "(function () {})",
            "(class {})",
            "((() => 1))",
            "if (a);",
            "for (;;) break;",
        ]
        .map(str::to_owned)
        .to_vec();
        for n in [1, 2, 7, 40] {
            for (open, middle, close) in [
                ("if (a) ", "b", ""),
                ("if (a) ", ";", ""),
                ("if (a) ", "(() => 1)", ""),
                ("if (a); else ", ";", ""),
                ("while (a) ", ";", ""),
                ("for (;;) ", "break;", ""),
                ("for (var k in o) ", "var v;", ""),
                ("do ", ";", " while (a);"),
                ("with (o) ", ";", ""),
                ("l: while (a) ", "{}", ""),
                ("if (a) while (b) with (c) ", "{}", ""),
                ("{ ", "1", " }"),
                ("while (a) { ", "1;", " break; }"),
                ("try { ", "1", " } finally { 2 }"),
                ("while (a) try { ", "", " } finally { break }"),
                ("while (a) try { b } finally { ", "", " }"),
                ("try { } catch { ", "", " }"),
                ("while (a) try { b } catch { ", "", " } finally { }"),
                ("switch (a) { case 1: ", "", " }"),
                ("while (a) switch (b) { default: if (c) ", ";", " }"),
            ] {
                // A label may not hold itself: one name per level.
                let mut text = nest(open, middle, close, n);
                for i in 0..n {
                    text = text.replacen("l: ", &format!("l{i}: "), 1);
                }
                texts.push(text);
            }
        }
        let mut closest = u32::MAX;
        for src in &texts {
            let allocator = crate::buffers::arena(src.len());
            let mut parsed = Parser::new(&allocator, src, SourceType::script()).parse();
            assert!(!parsed.diagnostics.has_errors(), "{src}");
            let before = crate::depth::check_ast_depth(&parsed.program, AST_CAP).expect(src);
            let ast = AstBuilder::from_program(&allocator, &parsed.program);
            assert!(rewrite_completion(&ast, &mut parsed.program), "{src}");
            crate::force_strict(&allocator, &mut parsed.program);
            let after = crate::depth::check_ast_depth(&parsed.program, AST_CAP).expect(src);
            let bound = rewritten_depth(before);
            assert!(after <= bound, "{src}: {before} -> {after}, bound {bound}");
            closest = closest.min(bound - after);
        }
        // The bound is tight: an empty program gets the directive of `force_strict`.
        assert!(closest <= 3, "{closest}");
        // The skip needs room under the cap.
        assert!(rewritten_depth_fits(AST_CAP / 2 - 2));
        assert!(!rewritten_depth_fits(AST_CAP / 2 - 1));
    }

    /// E3: only the eval code's own function level (and arrows in it) sees the caller's
    /// `new.target` and `super`.
    #[test]
    fn nested_functions_have_their_own_new_target_and_super() {
        let method = EvalContext {
            super_property_ok: true,
            ..direct()
        };
        assert_eq!(outcome("() => super.x", &method), "ok");
        assert_eq!(outcome("(() => new.target)()", &direct()), "ok");
        assert!(outcome("function f() { super.x }", &method).starts_with("syntax: "));
        assert_eq!(
            outcome("function f() { new.target }", &EvalContext::default()),
            "ok"
        );
        assert_eq!(
            outcome("({ m() { super.x } })", &EvalContext::default()),
            "ok"
        );
        assert_eq!(
            outcome("class C { x = new.target }", &EvalContext::default()),
            "ok"
        );
        let field = EvalContext {
            in_class_field_init: true,
            ..direct()
        };
        // ContainsArguments does not look into functions, but does look into arrows.
        assert_eq!(outcome("function f() { arguments }", &field), "ok");
        assert!(outcome("() => arguments", &field).starts_with("syntax: "));
        assert!(outcome("({ [arguments]() {} })", &field).starts_with("syntax: "));
    }

    #[test]
    fn private_names_follow_the_caller_and_the_eval_classes() {
        let names = EvalContext {
            private_names: vec!["x".to_owned(), ".brand".to_owned()],
            ..direct()
        };
        // E9: a caller name passes the checks.
        let caller = "ok";
        assert_eq!(outcome("#x in this", &names), caller);
        assert_eq!(outcome("this?.#x", &names), caller);
        assert_eq!(
            outcome("class C { #y; m() { return this.#y + this.#x } }", &names),
            caller
        );
        assert_eq!(
            outcome("class C { #y; m() { return this.#y } }", &names),
            "ok"
        );
        // A name that neither the caller nor a class of the eval code declares.
        assert_eq!(
            outcome("this.#x; class C { m() { this.#y } }", &names),
            "syntax: Private field '#y' must be declared in an enclosing class"
        );
        assert_eq!(
            outcome("class C { m() { this.#y } }", &names),
            "syntax: Private field '#y' must be declared in an enclosing class"
        );
        // The heritage sees only the outer names.
        assert_eq!(
            outcome("class C extends (this.#x, Object) { #x }", &names),
            caller
        );
        assert_eq!(
            outcome("class C extends Object { #x; m() { this.#x } }", &names),
            "ok"
        );
        assert!(
            outcome("class C extends (this.#z, Object) { #z }", &names).starts_with("syntax: ")
        );
    }

    /// E9: a `#x` of the caller's class is compiled by its kind from the `EvalContext`: a
    /// field reads its key by name; a method or accessor resolves the `#x` class context once
    /// and reads the brand (static or not), the method or getter and the setter from it.
    #[test]
    fn caller_private_names_are_read_by_name() {
        let ctx = EvalContext {
            private_names: ["f", "m", "s", "a"].map(str::to_owned).to_vec(),
            private_methods: vec!["m".to_owned(), "s".to_owned()],
            private_accessors: vec!["a".to_owned()],
            private_static: vec!["s".to_owned()],
            in_method: true,
            strict: true,
            ..direct()
        };
        let named = |text: &str, op: &str, name: &str| {
            text.lines()
                .any(|l| l.contains(op) && l.contains(&format!("\"{name}\"")))
        };
        let text = disasm("this.#f", &ctx);
        assert!(named(&text, "LdaLookupSlot", "#f"), "{text}");
        assert!(text.contains("GetKeyedProperty"), "{text}");
        assert!(!text.contains("ResolveLookupSlot"), "{text}");
        let text = disasm("this.#m()", &ctx);
        assert!(text.contains("CallRuntime ResolveLookupSlot"), "{text}");
        for name in ["#.brand", "#m"] {
            assert!(named(&text, "LdaConstant", name), "{name} in\n{text}");
        }
        assert!(
            text.contains("CallRuntime LoadLookupSlotResolved"),
            "{text}"
        );
        let text = disasm("#s in this", &ctx);
        assert!(named(&text, "LdaConstant", "#.static-brand"), "{text}");
        assert!(text.contains("TestIn"), "{text}");
        let text = disasm("this.#a = this.#a + 1", &ctx);
        for name in ["#.brand", "#a", "#.set-a"] {
            assert!(named(&text, "LdaConstant", name), "{name} in\n{text}");
        }
        // A class of the eval code declares its own `#f`: a static binding.
        let text = disasm("class C { #f; g() { return this.#f } }", &ctx);
        assert!(!named(&text, "LdaLookupSlot", "#f"), "{text}");
    }

    #[test]
    fn eval_units_have_the_eval_code_kind() {
        let text = disasm("1", &EvalContext::default());
        assert!(text.contains("unit kind=eval strict=false"), "{text}");
        assert!(text.contains("function f0 eval "), "{text}");
        let strict = EvalContext {
            strict: true,
            ..direct()
        };
        let text = disasm("1", &strict);
        assert!(text.contains("unit kind=eval strict=true"), "{text}");
        let text = disasm("'use strict'; var a", &EvalContext::default());
        assert!(text.contains("unit kind=eval strict=true"), "{text}");
    }

    /// Free names: Dynamic in direct eval (C4), Global in indirect eval. Sloppy declarations
    /// go through DeclareEvalVar / DeclareEvalFunction; strict ones are local.
    #[test]
    fn free_names_and_declarations() {
        let has = |text: &str, op: &str, name: &str| {
            text.lines()
                .any(|l| l.contains(op) && l.contains(&format!("\"{name}\"")))
        };
        let text = disasm("var a = 1; function f() { return a + b; } f()", &direct());
        assert!(text.contains("CallRuntime DeclareEvalFunction"), "{text}");
        for (op, name) in [
            ("StaLookupSlot", "a"),
            ("LdaLookupSlot", "a"),
            ("LdaLookupSlot", "b"),
            ("LdaConstant", "f"),
        ] {
            assert!(has(&text, op, name), "missing {op} {name} in\n{text}");
        }
        // The callee `f` of `f()` is a dynamic callee: its value and receiver come from one
        // CallRuntimeForPair LoadLookupSlotForCall (bytecodegen/lookup.rs, P2-LOOKUP).
        assert!(
            text.contains("CallRuntimeForPair LoadLookupSlotForCall"),
            "{text}"
        );
        assert!(text.contains("CallRuntime DeclareEvalVar"), "{text}");
        assert!(
            text.find("DeclareEvalFunction") < text.find("DeclareEvalVar"),
            "functions first:\n{text}"
        );
        let text = disasm("var a = 1; a + b", &EvalContext::default());
        assert!(text.contains("CallRuntime DeclareEvalVar"), "{text}");
        assert!(text.contains("StaGlobal"), "{text}");
        assert!(text.contains("LdaGlobal"), "{text}");
        assert!(!text.contains("LookupSlot"), "{text}");
        let strict = EvalContext {
            strict: true,
            ..direct()
        };
        let text = disasm("var a = 1; function f() { return a; } a + b", &strict);
        assert!(!text.contains("DeclareEval"), "{text}");
        assert!(text.contains("CreateEvalContext"), "{text}");
        assert!(text.contains("LdaLookupSlot k"), "b is dynamic:\n{text}");
        // A lexical declaration is local in sloppy eval code too.
        let text = disasm("let c = 1; c", &direct());
        assert!(
            !text.contains("DeclareEval") && !text.contains("LookupSlot"),
            "{text}"
        );
    }

    /// E6: `super()` in direct eval code reads `.callee` and `new.target` by name, binds
    /// `this` with `StaLookupSlot "this"` (BindThisValue in the VM), then always calls
    /// `RunClassFieldsInitializer` and leaves `this` in the accumulator. Also from an arrow of
    /// the eval code.
    #[test]
    fn super_call_binds_this_by_name() {
        let derived = EvalContext {
            in_method: true,
            in_derived_ctor: true,
            super_property_ok: true,
            super_call_ok: true,
            ..direct()
        };
        for src in ["super(1, 2)", "(() => super(...[1]))()"] {
            let text = disasm(src, &derived);
            let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what}: {text}"));
            assert!(at("LdaLookupSlot k") < at("GetSuperConstructor"), "{text}");
            assert!(
                text.lines()
                    .any(|l| l.contains("LdaLookupSlot") && l.contains("\".callee\"")),
                "{text}"
            );
            assert!(
                text.lines()
                    .any(|l| l.contains("LdaLookupSlot") && l.contains("\"new.target\"")),
                "{text}"
            );
            let bind = text
                .lines()
                .position(|l| l.contains("StaLookupSlot") && l.contains("\"this\""))
                .unwrap_or_else(|| panic!("no StaLookupSlot this: {text}"));
            let fields = text
                .lines()
                .position(|l| l.contains("CallRuntime RunClassFieldsInitializer"))
                .unwrap_or_else(|| panic!("no initializer call: {text}"));
            assert!(bind < fields, "{text}");
            assert!(!text.contains("ThrowSuperAlreadyCalledIfNotHole"), "{text}");
        }
    }

    /// The caller's `this`, `new.target`, home object and `arguments` are found by name in
    /// direct eval code (also from an arrow); indirect eval code uses its receiver.
    #[test]
    fn this_and_friends() {
        let method = EvalContext {
            super_property_ok: true,
            ..direct()
        };
        let text = disasm("() => [this, new.target, super.x, arguments]", &method);
        for name in [
            "\"this\"",
            "\"new.target\"",
            "\".home_object\"",
            "\"arguments\"",
        ] {
            assert!(
                text.lines()
                    .any(|l| l.contains("LdaLookupSlot") && l.contains(name)),
                "{name} in\n{text}"
            );
        }
        assert!(!text.contains("<this>"), "{text}");
        let text = disasm("x => this", &EvalContext::default());
        assert!(text.contains("Ldar <this>"), "{text}");
        assert!(text.contains("CreateEvalContext"), "{text}");
    }

    #[test]
    fn annex_b_functions_in_sloppy_eval_compile() {
        // E7: the prologue asks the VM after the eval code's own declarations; the
        // declaration copies the function only if the answer was true.
        let text = disasm("var v; { function f() {} }", &direct());
        let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what}: {text}"));
        assert!(at("CallRuntime DeclareEvalVar") < at("CallRuntime DeclareEvalAnnexBFunction"));
        assert!(at("CallRuntime DeclareEvalAnnexBFunction") < at("JumpIfFalse"));
        assert!(at("JumpIfFalse") < at("CallRuntime StoreEvalAnnexBFunction"));
        // A var binding that only Annex B made gets no DeclareEvalVar.
        let text = disasm("if (1) function f() {}", &EvalContext::default());
        assert!(!text.contains("DeclareEvalVar"), "{text}");
        assert_eq!(
            text.matches("DeclareEvalAnnexBFunction").count(),
            1,
            "{text}"
        );
        // One var binding for two block functions of one name.
        let text = disasm("{ function f() {} } { function f() {} }", &direct());
        assert_eq!(
            text.matches("DeclareEvalAnnexBFunction").count(),
            1,
            "{text}"
        );
        assert_eq!(text.matches("StoreEvalAnnexBFunction").count(), 2, "{text}");
        // Strict eval code has no Annex B; inside a function of the eval code, Annex B is the
        // function's own business.
        let strict = EvalContext {
            strict: true,
            ..direct()
        };
        assert!(!disasm("{ function f() {} }", &strict).contains("AnnexB"));
        let text = disasm("function g() { { function f() {} } }", &direct());
        assert!(!text.contains("AnnexB"), "{text}");
        assert_eq!(outcome("{ function f() {} }", &direct()), "ok");
    }

    #[test]
    fn two_compiles_give_the_same_bytes() {
        let src = "var a = 1; function f() { return a + b; } let c = this; try { f() } finally {}";
        let ctx = direct();
        let a = compile_eval(src, &ctx, CompileOptions::default()).unwrap();
        let owned = (src.to_owned(), ctx.clone());
        let b = std::thread::spawn(move || {
            compile_eval(&owned.0, &owned.1, CompileOptions::default()).unwrap()
        })
        .join()
        .unwrap();
        assert_eq!(a.to_bytes(), b.to_bytes());
        assert_eq!(a.content_hash(), b.content_hash());
    }

    // ---- The completion rewrite (E5) ----

    /// The rewritten program as text: `.result` stores in the statement structure, with the
    /// source text of the other expressions.
    fn rewritten(src: &str) -> String {
        let allocator = crate::buffers::arena(src.len());
        let mut parsed = Parser::new(&allocator, src, SourceType::script()).parse();
        assert!(!parsed.diagnostics.has_errors(), "{src}");
        let ast = AstBuilder::from_program(&allocator, &parsed.program);
        // A test thread has no layer-1 limit: the backstop never stops the rewrite here.
        assert!(rewrite_completion(&ast, &mut parsed.program), "{src}");
        let mut out = String::new();
        for s in &parsed.program.body {
            print_statement(src, s, &mut out);
        }
        out.trim_end().to_owned()
    }

    fn print_statement(src: &str, s: &Statement<'_>, out: &mut String) {
        let text = |span: Span| &src[span.start as usize..span.end as usize];
        match s {
            Statement::ExpressionStatement(e) => match &e.expression {
                Expression::AssignmentExpression(a)
                    if matches!(&a.left, AssignmentTarget::AssignmentTargetIdentifier(id)
                        if id.name.as_str().starts_with(EVAL_RESULT)) =>
                {
                    let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left else {
                        unreachable!()
                    };
                    let value = match &a.right {
                        Expression::UnaryExpression(_) if a.right.span().is_empty() => {
                            "undefined".to_owned()
                        }
                        Expression::Identifier(r) => r.name.as_str().to_owned(),
                        Expression::SequenceExpression(q) => {
                            format!("({})", text(q.expressions[0].span()))
                        }
                        v => text(v.span()).to_owned(),
                    };
                    out.push_str(&format!("{} = {value}; ", id.name.as_str()));
                }
                other => out.push_str(&format!("{}; ", text(other.span()))),
            },
            Statement::BlockStatement(b) => {
                out.push_str("{ ");
                for s in &b.body {
                    print_statement(src, s, out);
                }
                out.push_str("} ");
            }
            Statement::IfStatement(i) => {
                out.push_str(&format!("if ({}) ", text(i.test.span())));
                print_statement(src, &i.consequent, out);
                if let Some(a) = &i.alternate {
                    out.push_str("else ");
                    print_statement(src, a, out);
                }
            }
            Statement::DoWhileStatement(d) => {
                out.push_str("do ");
                print_statement(src, &d.body, out);
                out.push_str(&format!("while ({}); ", text(d.test.span())));
            }
            Statement::WhileStatement(w) => {
                out.push_str(&format!("while ({}) ", text(w.test.span())));
                print_statement(src, &w.body, out);
            }
            Statement::TryStatement(t) => {
                out.push_str("try { ");
                for s in &t.block.body {
                    print_statement(src, s, out);
                }
                out.push_str("} ");
                if let Some(h) = &t.handler {
                    out.push_str("catch { ");
                    for s in &h.body.body {
                        print_statement(src, s, out);
                    }
                    out.push_str("} ");
                }
                if let Some(f) = &t.finalizer {
                    out.push_str("finally { ");
                    for s in &f.body {
                        print_statement(src, s, out);
                    }
                    out.push_str("} ");
                }
            }
            Statement::LabeledStatement(l) => {
                out.push_str(&format!("{}: ", l.label.name.as_str()));
                print_statement(src, &l.body, out);
            }
            other => {
                let t = text(other.span());
                let semi = if t.ends_with(';') { "" } else { ";" };
                out.push_str(&format!("{t}{semi} "));
            }
        }
    }

    #[test]
    fn completion_rewrite() {
        let cases = [
            ("1; 2", "1; .result = 2;"),
            ("1; var x;", ".result = 1; var x;"),
            ("'a'; 'b'", ".result = 'b';"),
            ("'a'; var x", ".result = 'a'; var x;"),
            ("(function () {})", ".result = ((function () {}));"),
            (
                "1; if (a) 2;",
                "1; .result = undefined; if (a) .result = 2;",
            ),
            (
                "1; if (a) 2; else 3;",
                "1; if (a) .result = 2; else .result = 3;",
            ),
            (
                "1; do { 2; break; 3; } while (0)",
                "1; .result = undefined; do { .result = 2; break; .result = 3; } while (0);",
            ),
            ("1; l: { 2; break l; }", "1; l: { .result = 2; break l; }"),
            (
                "1; l: while (a) { 2; continue l; }",
                "1; .result = undefined; l: while (a) { .result = 2; continue l; }",
            ),
            (
                "1; try { 2 } catch { 3 }",
                "1; try { .result = 2; } catch { .result = 3; }",
            ),
            (
                "1; try { } catch { }",
                "1; .result = undefined; try { } catch { .result = undefined; }",
            ),
            (
                "1; try { 2 } finally { 3 }",
                "1; try { .result = 2; } finally { 3; }",
            ),
            (
                "do { try { 1 } finally { 2; break } } while (0)",
                ".result = undefined; do { try { .result = 1; } finally { \
                 .result_backup0 = .result; .result = 2; break; .result = .result_backup0; } } \
                 while (0);",
            ),
        ];
        for (src, want) in cases {
            assert_eq!(rewritten(src), want, "{src}");
        }
    }

    /// The eval text or the `Function()` text of `what`, compiled on this thread or on its worker.
    #[derive(Clone, Debug)]
    enum Short {
        Eval(String, EvalContext),
        Function(ep9_bytecode::FunctionCtorKind, String, String),
    }

    impl Short {
        fn compile(&self) -> Result<VerifiedUnit, CodegenError> {
            let o = CompileOptions::default();
            match self {
                Self::Eval(text, ctx) => compile_eval(text, ctx, o),
                Self::Function(kind, params, body) => {
                    crate::compile_function_ctor(*kind, params, body, o)
                }
            }
        }

        /// The answer of this thread alone, which has no worker yet. `None`: the text needs one.
        fn compile_here(&self) -> Option<Result<VerifiedUnit, CodegenError>> {
            crate::worker::NO_THREADS.set(true);
            let made = self.compile();
            crate::worker::NO_THREADS.set(false);
            // Every way out of the job gives the state of the thread back.
            assert_eq!(crate::l1::thread_limit(), 0);
            assert!(!crate::function_ctor::is_dynamic_function());
            match &made {
                Err(CodegenError::Compile(CompileError::Range(e)))
                    if e.kind == RangeErrorKind::StackUnavailable =>
                {
                    None
                }
                _ => Some(made),
            }
        }
    }

    /// Runs `f` on a thread with the stack of an isolate, which has no worker yet.
    fn as_an_isolate(f: impl FnOnce() + Send + 'static) {
        let thread = std::thread::Builder::new().stack_size(64 << 20);
        let job = move || {
            let bounds = ep9_platform::current_thread_stack_bounds().expect("bounds");
            crate::run_small_jobs_here(bounds.low);
            f();
        };
        let ended = thread.spawn(job).expect("a thread").join();
        ended.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    }

    /// The contexts of an eval: indirect, and direct with each permit.
    fn contexts() -> [EvalContext; 3] {
        let direct = EvalContext {
            direct: true,
            strict: true,
            in_function: true,
            new_target_ok: true,
            super_property_ok: true,
            private_names: vec!["p".to_owned()],
            ..EvalContext::default()
        };
        let field = EvalContext {
            direct: true,
            in_class_field_init: true,
            ..EvalContext::default()
        };
        [EvalContext::default(), direct, field]
    }

    /// A short text has the same unit or the same error on the thread of the caller as on the worker, and
    /// needs no worker.
    #[test]
    fn a_short_text_has_one_answer_on_both_threads() {
        use ep9_bytecode::FunctionCtorKind::{Async, Generator, Normal};
        let lone = |text: &str| {
            let units: Vec<u16> = text.encode_utf16().collect();
            let lone = units
                .iter()
                .map(|&u| if u == u16::from(b'~') { 0xd800 } else { u });
            crate::eval_source_text(&lone.collect::<Vec<_>>())
        };
        let mut texts: Vec<String> = [
            "",
            "1 + 1",
            "var a = 1; let b = 2; function f(x) { return x + a; } f(b)",
            "'use strict'; ({ m() { return (x) => x; } })",
            "class C { #q = 1; static { this.r = #q in this; } get g() { return this.#q; } } new C().g",
            "new.target",
            "super.x",
            "o.#p",
            "arguments",
            "`a${1}b`; /a(b)c/gu",
            // Errors of each step, with their positions.
            "var a = ;",
            "let a; let a;",
            "\n  /(/",
            "return 1",
            "with (a) b",
            "{ function* g() {} var g; }",
            "a => { 'use strict'; delete a }",
            "class C { accessor x = 1 }",
        ]
        .map(str::to_owned)
        .into();
        texts.extend(["'~'", "/[~]/", "/(~/u", "`${'~'}~`", "a ~ b", "'\u{fdd0}~'"].map(lone));
        for form in crate::forms::FORMS.iter().filter(|form| !form.module) {
            for n in [1, 3, 40] {
                texts.push((form.build)(n));
            }
        }
        let mut all = Vec::new();
        for text in &texts {
            all.extend(contexts().map(|ctx| Short::Eval(text.clone(), ctx)));
            for kind in [Normal, Generator, Async] {
                all.push(Short::Function(kind, "a, b".into(), text.clone()));
                all.push(Short::Function(kind, text.clone(), "return 1".into()));
            }
        }
        // This thread did not say where its stack ends, so each text goes to the worker.
        assert!(all[0].compile_here().is_none());
        let there: Vec<_> = all.iter().map(Short::compile).collect();
        let good = there.iter().filter(|made| made.is_ok()).count();
        assert!(
            good > 300 && there.len() - good > 300,
            "{good} of {}",
            there.len()
        );
        as_an_isolate(move || {
            for (short, there) in all.iter().zip(there) {
                let here = short.compile_here();
                assert_eq!(here.expect("no worker needed"), there, "{short:?}");
            }
        });
    }

    /// What sends a text to the worker: its length, its depth, and a stop of the stack. The answer is that
    /// of the worker then.
    #[test]
    fn a_text_that_is_not_short_goes_to_the_worker() {
        use crate::l1::{SHORT_DEPTH, SHORT_TEXT};
        use ep9_bytecode::FunctionCtorKind;
        let eval = |text: String| Short::Eval(text, EvalContext::default());
        let body = |text: String| Short::Function(FunctionCtorKind::Normal, String::new(), text);
        let spaces = |n: usize| format!("1{}", " ".repeat(n - 1));
        let nested = |n: usize| format!("{}0{}", "[".repeat(n), "]".repeat(n));
        // The text itself is one unit; for a function, the `(` and the `{` around the body are two more.
        let depth = SHORT_DEPTH as usize - 1;
        let estimate = crate::prescan::estimate(nested(depth).as_bytes(), false);
        assert_eq!(estimate.depth, SHORT_DEPTH);
        let wrapper = "(function anonymous(\n) {\n\n})".len();
        let cases = [
            (eval(spaces(SHORT_TEXT)), true),
            (eval(spaces(SHORT_TEXT + 1)), false),
            (eval(nested(depth)), true),
            (eval(nested(depth + 1)), false),
            (body(spaces(SHORT_TEXT - wrapper)), true),
            (body(spaces(SHORT_TEXT - wrapper + 1)), false),
            (body(nested(depth - 2)), true),
            (body(nested(depth - 1)), false),
            // An operator chain has a low estimate and a high tree. The stack stops it: about 2,750 levels
            // in debug builds, 7,000 in release builds. The worker takes up to 20,000.
            (eval(format!("1{}", "+1".repeat(500))), true),
            (eval(format!("1{}", "+1".repeat(8_000))), false),
            (body(format!("return 1{}", "+1".repeat(8_000))), false),
            // A chain in the text that has an error behind it: SyntaxError on both ways.
            (eval(format!("1{} ]", "+1".repeat(500))), true),
        ];
        let there: Vec<_> = cases.iter().map(|(short, _)| short.compile()).collect();
        assert_eq!(there.iter().filter(|made| made.is_err()).count(), 1);
        as_an_isolate(move || {
            // First each text with no worker, then those that need one.
            let here: Vec<_> = cases
                .iter()
                .map(|(short, _)| short.compile_here())
                .collect();
            for (i, ((short, stays), there)) in cases.iter().zip(there).enumerate() {
                assert_eq!(here[i].is_some(), *stays, "case {i}");
                let here = here[i].clone().unwrap_or_else(|| short.compile());
                assert_eq!(here, there, "case {i}");
            }
        });
        // Both caps, their layers and their positions come from the worker.
        as_an_isolate(move || {
            for text in ["[".repeat(16_000), format!("a{}", ".b".repeat(8_000))] {
                let made = eval(text.clone()).compile();
                let fresh = std::thread::spawn(move || eval(text).compile()).join();
                assert_eq!(made, fresh.expect("no panic"));
            }
        });
    }

    /// A caller stack stop in `check_depth_of` must fall back to the worker before `has_parse_errors`
    /// turns permitted direct-eval diagnostics (`new.target`, `super`, `#p`) into a SyntaxError.
    #[test]
    fn a_caller_stack_stop_falls_back_before_filtering_direct_eval_diagnostics() {
        let chain = "+1".repeat(8_000);
        let derived = EvalContext {
            direct: true,
            strict: true,
            in_function: true,
            new_target_ok: true,
            super_property_ok: true,
            super_call_ok: true,
            private_names: vec!["p".to_owned()],
            ..EvalContext::default()
        };
        let cases = [
            // Permitted `new.target` with a flat chain that fits 16 KiB and layer 0, but exceeds
            // the caller's `SMALL_ROOM` pass budget in both debug and release builds.
            (Short::Eval(format!("new.target; 1{chain}"), direct()), true),
            (
                Short::Eval(format!("super(); super.x; this.#p; 1{chain}"), derived),
                true,
            ),
            // Permitted `new.target` plus a real non-fatal parse error (`super.x` not permitted):
            // the worker filters `new.target` out and reports only `super.x`.
            (
                Short::Eval(format!("new.target; super.x; 1{chain}"), direct()),
                false,
            ),
        ];
        for (short, _) in &cases {
            let Short::Eval(text, _) = short else {
                unreachable!()
            };
            assert!(text.len() <= crate::l1::SHORT_TEXT, "len {}", text.len());
            let est = crate::prescan::estimate(text.as_bytes(), false);
            assert!(est.depth <= crate::l1::SHORT_DEPTH, "depth {}", est.depth);
        }
        let there: Vec<_> = cases.iter().map(|(short, _)| short.compile()).collect();
        for ((_, expect_ok), made) in cases.iter().zip(&there) {
            assert_eq!(made.is_ok(), *expect_ok, "worker result: {made:?}");
        }
        // The third case must report `super`, not `new.target`.
        match &there[2] {
            Err(CodegenError::Compile(CompileError::Syntax(e))) => {
                assert!(e.first().message.contains("super"), "{}", e.first().message);
            }
            other => panic!("expected SyntaxError for super.x, got {other:?}"),
        }
        as_an_isolate(move || {
            // First each text with no worker yet, then with the worker.
            let here: Vec<_> = cases
                .iter()
                .map(|(short, _)| short.compile_here())
                .collect();
            for (i, ((short, _), there)) in cases.iter().zip(there).enumerate() {
                assert!(
                    here[i].is_none(),
                    "case {i} must fall back to the worker on StackLimit"
                );
                assert_eq!(short.compile(), there, "case {i}");
            }
        });
        // On a small worker itself (`worker::on_worker()`), preserve the existing worker ordering:
        // parse diagnostics win over a depth/stack stop.
        let small = crate::l1::Stack::Worker(4 << 20);
        let text = format!("new.target; 1{chain}");
        let on_small_worker = std::thread::spawn(move || {
            compile_eval_at(
                &text,
                &EvalContext::default(),
                CompileOptions::default(),
                small,
            )
        })
        .join()
        .expect("no panic");
        assert!(
            matches!(
                on_small_worker,
                Err(CodegenError::Compile(CompileError::Syntax(_)))
            ),
            "small worker must keep syntax-before-depth ordering, got {on_small_worker:?}"
        );
    }

    /// The second depth check (W2): the rewrite puts a block around the body of each `if`, so a
    /// text under the cap can come out of it over the cap. This check is then the only guard of
    /// the walks after it (oxc_semantic has no backstop).
    #[test]
    fn the_depth_check_after_the_rewrite_runs_when_the_bound_is_over_the_cap() {
        let ifs = |n: usize| format!("{};", "if(a)".repeat(n));
        // The AST depth before and after the rewrite.
        let depths = |src: String| {
            let job = move || {
                let allocator = crate::buffers::arena(src.len());
                let mut parsed = Parser::new(&allocator, &src, SourceType::script()).parse();
                let depth = |p: &Program<'_>| crate::depth::check_ast_depth(p, u32::MAX).unwrap();
                let before = depth(&parsed.program);
                let ast = AstBuilder::from_program(&allocator, &parsed.program);
                assert!(rewrite_completion(&ast, &mut parsed.program));
                (before, depth(&parsed.program))
            };
            crate::worker::run(crate::stack::WORKER_STACK_BYTES, job).expect("a worker")
        };
        let cases = [
            // The bound is under the cap: no second check.
            (9_000, "ok"),
            // The bound is over the cap and the depth is under it: the check runs and passes.
            (9_997, "ok"),
            // The depth is over the cap, only after the rewrite.
            (10_100, "too deep"),
            (12_000, "too deep"),
        ];
        for (n, want) in cases {
            let (before, after) = depths(ifs(n));
            assert!(before <= AST_CAP, "{n}: {before}");
            assert_eq!(after <= AST_CAP, want == "ok", "{n}: {before} -> {after}");
            assert_eq!(rewritten_depth_fits(before), n == 9_000, "{n}: {before}");
            for lazy in [None, Some(LazyMode::Force)] {
                let (ctx, o) = (EvalContext::default(), CompileOptions::default());
                let got = compile_lazy_at(&ifs(n), &ctx, o, crate::l1::WORKER, lazy);
                let word = match got {
                    Ok(_) => "ok",
                    Err(CodegenError::Compile(CompileError::Range(RangeError {
                        kind: RangeErrorKind::TooDeep(DepthLayer::Ast),
                        ..
                    }))) => "too deep",
                    Err(e) => panic!("{n} {lazy:?}: {e}"),
                };
                assert_eq!(word, want, "{n} {lazy:?}: {before} -> {after}");
            }
        }
    }

    /// The lazy unit of `text` from its skeleton, on this thread. `None`: the full path.
    fn from_skeleton(text: &str) -> Option<VerifiedUnit> {
        let made = skeleton_unit(
            text,
            None,
            CompileOptions::default(),
            LazyMode::Force,
            TextOf::Eval,
        );
        made.map(|(unit, _)| unit)
    }

    /// Texts whose skeletons use each buffer of the scope pass.
    fn skeleton_texts() -> Vec<String> {
        let many = |n: usize| {
            let part = |i| format!("var v{i} = w{i}; function f{i}(a) {{ return a + v{i}; }}\n");
            (0..n).map(part).collect::<String>()
        };
        let mut texts: Vec<String> = [
            "function f() { return 1; }",
            "'use strict'; let a = 1; function f() { return a; } f",
            "var o = { m() { return super.x; }, get g() { return this; } }; o",
            "class C { constructor() { this.a = 1; } m() { return C; } } class D extends C {}",
            "for (let i = 0; i < 3; i++) { fs.push(function () { return i; }); }",
            "try { a; } catch ({ b }) { c = function () { return b; }; } finally { d }",
            "if (a) 1; else (() => { function g() { return this; } return g; })()",
            "l: while (a) { switch (b) { case 1: let c = () => function () { return c; }; } }",
        ]
        .map(String::from)
        .into();
        texts.extend([many(3), many(300), many(3)]);
        texts
    }

    /// The buffers that a thread keeps do not change a unit: each text gives the unit that it has on
    /// a new thread, in each order, and after each kind of job that stops.
    #[test]
    fn a_thread_that_keeps_buffers_makes_the_units_of_a_new_thread() {
        let texts = skeleton_texts();
        let new = |text: &String| on_big_stack(|| from_skeleton(text));
        let want: Vec<_> = texts.iter().map(new).collect();
        for (text, want) in texts.iter().zip(&want) {
            assert!(want.is_some(), "the recognizer does not take {text}");
        }
        on_big_stack(|| {
            let facts = recognize::recognize("1", Code::Script).expect("valid");
            let skipped = |text| Skipped::new(text, &facts);
            let whole = Cuts::default();
            let between: [&dyn Fn(); 4] = [
                &|| (),
                &|| assert!(from_skeleton("function f() { return }}").is_none()),
                &|| {
                    let made =
                        on_skeleton(("(", &whole), &skipped("("), TextOf::Eval, |_, _| Ok(()));
                    assert_eq!(made, Err(NoUnit::Parse));
                },
                &|| {
                    let stop = |_: bytecodegen::Parsed<'_>, _: &scope::ScopeAnalysis| {
                        std::panic::resume_unwind(Box::new("a test"))
                    };
                    let text = "a; b; c";
                    let job =
                        || on_skeleton::<()>((text, &whole), &skipped(text), TextOf::Eval, stop);
                    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                    assert!(made.is_err());
                    assert_eq!(buffers::kept_bytes(), None);
                },
            ];
            for before in between {
                for (text, want) in texts.iter().zip(&want) {
                    before();
                    assert!(from_skeleton(text) == *want, "{text}");
                }
                for (text, want) in texts.iter().zip(&want).rev() {
                    before();
                    assert!(from_skeleton(text) == *want, "{text}");
                }
            }
            // A compile inside the codegen of another text.
            let mut inside = None;
            let (text, of) = ("a; b", TextOf::Eval);
            let made = on_skeleton((text, &whole), &skipped(text), of, |parsed, analysis| {
                inside = from_skeleton(&texts[9]);
                let names = analysis.references().iter().map(|r| analysis.name(r.name));
                assert!(names.eq(["a", EVAL_RESULT, "b"]));
                Ok(parsed.program.body.len())
            });
            assert_eq!(made, Ok(2));
            assert!(inside == want[9]);
        });
    }

    /// A thread keeps the buffers of small texts, and never more than the limits.
    #[test]
    fn a_thread_keeps_buffers_up_to_the_limits() {
        let limit = 1 << 20;
        on_big_stack(|| {
            let after = |text: &str| {
                assert!(from_skeleton(text).is_some());
                buffers::kept_bytes().expect("buffers")
            };
            let small = "var a = b; function f() { return a; }";
            let (arena, analysis) = after(small);
            assert!(arena > 0 && analysis > 0);
            for _ in 0..50 {
                assert_eq!(after(small), (arena, analysis));
            }
            // A larger arena than a thread keeps; an arena that only this text had (64 KiB and more); a
            // name that is longer than the limit; and too many references.
            let many = |n: usize| format!("{} function f() {{}}", "a;".repeat(n));
            let long_name = format!("{} = 1; function f() {{}}", "a".repeat(limit + 1));
            for (text, kept, max_analysis) in [
                (many(30_000), 0, buffers::POOL_UNIT),
                (many(40_000), arena, buffers::POOL_UNIT),
                (long_name, arena, 0),
            ] {
                let (got_arena, got_analysis) = after(&text);
                assert_eq!(got_arena, kept);
                assert!(
                    got_analysis <= max_analysis,
                    "{got_analysis} > {max_analysis}"
                );
                assert_eq!(after(small).0, arena);
            }
        });
    }

    /// A caller that offers the text as an object ([`ep9_bytecode::with_shared_text`]) gets a unit with
    /// that object, on each way through the compiler: here, on a worker, from a skeleton or from the
    /// whole text. A unit of a decoded text has its own.
    #[test]
    fn a_unit_has_the_text_that_the_caller_offers() {
        let (indirect, direct) = (EvalContext::default(), direct());
        let options = CompileOptions::default();
        let compile = |text: &str, ctx: &EvalContext, lazy: Option<LazyMode>| {
            let text: SourceText = text.into();
            let stack = crate::l1::WORKER;
            let made = ep9_bytecode::with_shared_text(&text, || {
                compile_lazy_at(&text, ctx, options, stack, lazy)
            });
            let (unit, stubs) = made.expect("a unit");
            let shared = unit.source.as_ref().expect("a source").is_same(&text);
            (shared, stubs)
        };
        let ways = |which: &str| {
            let text = |n: u32| format!("function f() {{ return {n}; }} f // {which}");
            let force = Some(LazyMode::Force);
            assert_eq!(compile(&text(1), &indirect, force), (true, true));
            assert_eq!(compile(&text(2), &indirect, None), (true, false));
            assert_eq!(compile(&text(3), &direct, force), (true, true));
            assert_eq!(compile(&text(4), &direct, None), (true, false));
            recognize::OFF_HERE.set(true);
            assert_eq!(compile(&text(5), &indirect, force), (true, true));
            recognize::OFF_HERE.set(false);
            let shim = format!("{} \u{FDD0}D800", text(6));
            assert_eq!(compile(&shim, &indirect, force), (false, false));
        };
        ways("on a worker");
        on_big_stack(|| ways("here"));
    }

    /// Each way out of [`on_skeleton`].
    #[test]
    fn a_skeleton_with_no_unit_says_why() {
        let blocks = format!("{}0{}", "{".repeat(150), "}".repeat(150));
        let function = "function f() {}";
        let run = |text: &str, skeleton: &str| {
            let facts = recognize::recognize(text, Code::Script).expect("valid");
            on_skeleton(
                (skeleton, &Cuts::default()),
                &Skipped::new(text, &facts),
                TextOf::Eval,
                |_, _| Ok(()),
            )
        };
        on_big_stack(|| {
            let _limit = crate::l1::LimitScope::small();
            assert_eq!(run(&blocks, &blocks), Ok(()));
            assert_eq!(run(function, function), Ok(()));
            {
                let _limit = crate::l1::LimitScope::room(256 << 10);
                assert_eq!(run("1", "1"), Err(NoUnit::Room));
            }
            // A fatal error, one that the parser recovers from, and the stack check of the parser.
            let deep = format!("{}0{}", "(".repeat(200_000), ")".repeat(200_000));
            for skeleton in ["(", "new.target", &deep] {
                assert_eq!(run("1", skeleton), Err(NoUnit::Parse));
            }
            for step in [NoUnit::Rewrite, NoUnit::Scopes] {
                NO_STACK_AT.set(Some(step));
                assert_eq!(run(&blocks, &blocks), Err(step));
                NO_STACK_AT.set(None);
            }
            assert_eq!(run(function, "1"), Err(NoUnit::Bodies));
            let facts = recognize::recognize("1", Code::Script).expect("valid");
            let (skeleton, skipped) = (("1", &Cuts::default()), Skipped::new("1", &facts));
            let made = on_skeleton(skeleton, &skipped, TextOf::Eval, |_, _| {
                Err::<(), _>(CodegenError::Internal("a test".into()))
            });
            assert_eq!(made, Err(NoUnit::Code));
        });
    }

    /// S4 of `skeleton.rs`: `oxc_semantic` (`check_skip`) reads a string literal of strict code by its
    /// span, so the program of a short skeleton has the text of these spans. In the first text the
    /// string stands behind the end of the skeleton. In the second one the skeleton has `\1\` at its
    /// place, which strict code cannot have.
    #[test]
    fn a_long_text_with_strings_in_strict_code() {
        let long = format!("function f() {{{}}}", "z;".repeat(150_000));
        let behind = format!("{long} class A {{ a = 'b'; }}");
        let (short, string) = ("z;".repeat(50), r"\\1".repeat(100));
        let other =
            format!("'use strict'; function g() {{{short}  }} h = '{string}'; {short} {long}");
        for text in [behind, other] {
            assert!(on_big_stack(|| from_skeleton(&text)).is_some());
        }
    }

    /// The check of the test builds that `oxc_semantic` finds nothing.
    #[test]
    #[should_panic(expected = "a skipped walk has another result")]
    fn a_skeleton_with_an_early_error_is_found() {
        on_big_stack(|| {
            let facts = recognize::recognize("1", Code::Script).expect("valid");
            let text = "let a; let a";
            let _ = on_skeleton(
                (text, &Cuts::default()),
                &Skipped::new(text, &facts),
                TextOf::Eval,
                |_, _| Ok(()),
            );
        });
    }

    /// [`SKELETON_HEIGHT`]: the rewrite of the deepest texts that the recognizer takes, with a block
    /// around each statement of the nest.
    #[test]
    fn a_rewritten_skeleton_stays_within_its_height() {
        on_big_stack(|| {
            for open in ["if (a) ", "while (a) ", "for (;;) ", "if (a) ; else "] {
                let mut most = 0;
                for n in 150..=200 {
                    let text = format!("{}1; function f() {{}}", open.repeat(n));
                    if from_skeleton(&text).is_some() {
                        most = n;
                    }
                }
                assert!((150..200).contains(&most), "{open}: {most}");
            }
        });
    }
}
