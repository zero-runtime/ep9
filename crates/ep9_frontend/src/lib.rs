//! The front end and the only crate that imports oxc: parse, semantic, depth guard, scope pass,
//! `BytecodeGen` with TS lowering, hint join from `.ep9h`, lone-surrogate shim and L1 cache.
//!
//! F1 (M0 week 3) pipeline. Everything after the pre-scan runs on the sized-stack worker (small jobs: l1.rs):
//!
//! ```text
//! source --layer 0: prescan::estimate--> estimate > PRESCAN_CAP? --> Err(Range)
//!   | copy the source; hop to the front-end worker (stack sized for the caps, stack.rs)
//!   v
//! oxc_parser (+ regex validation) ------------------- errors? --> Err(Syntax)
//!   | layer 1 (l1.rs): a stack check at each recursion entry --> stop? --> Err(Range)
//!   v strict script? insert a "use strict" directive into the AST
//! layer 2: depth::check_ast_depth ------------------ depth > AST_CAP? --> Err(Range)
//!   | layer 1: the run-time budget check (l1.rs) ------ no room? --------> Err(Range)
//!   v
//! oxc_semantic syntax checks ------------------------ errors? --> Err(Syntax)
//!   |   (two declarations of one name: only if the rule of scope/redeclare.rs says so too)
//!   v
//! scope pass v0 (scope::analyze, layer 3 checks) --> ScopeAnalysis
//!   |   two declarations of one name (scope/redeclare.rs) --> Err(Syntax)
//!   v
//! BytecodeGen v0 (bytecodegen::compile) ------------> VerifiedUnit (ep9_bytecode::ABI_VERSION)
//! ```
//!
//! - No oxc type leaves this crate (H1). Errors are plain [`SyntaxError`] / [`RangeError`] values.
//! - The source type is always set explicitly: Script or Module goal, no JSX; JS (TS: hint join).
//! - Positions are byte offsets; [`LineMap`] turns them into line and UTF-16 column.

use std::fmt;

use oxc_allocator::Allocator;
use oxc_ast::ast::{Directive, Program, StringLiteral};
use oxc_ast::builder::AstBuilder;
use oxc_diagnostics::OxcDiagnostic;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{SPAN, SourceType};

mod bytecodegen;
mod depth;
mod eval;
mod function_ctor;
mod l1;
mod position;
mod prescan;
mod regex_check;
pub mod scope;
mod site_text;
mod stack;
mod surrogate;
mod syntax_text;
mod worker;

pub use bytecodegen::{
    CodegenError, CompileOptions, Determinism, Unsupported, check_determinism, compile,
    compile_module, compile_script, compile_script_with_completion, compile_with_phases,
};
pub use depth::{AST_CAP, DepthLayer, PRESCAN_CAP};
pub use eval::{compile_eval, compile_shim_script_with_completion};
pub use function_ctor::compile_function_ctor;
pub use position::{LineMap, Position};
pub use scope::ScopeAnalysis;
pub use site_text::{site_text, trace_place};
pub use surrogate::eval_source_text;

/// The ECMA-262 goal symbol of a source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Goal {
    /// Global code (`Script`).
    Script,
    /// Module code (`Module`). Always strict.
    Module,
}

/// Strict or sloppy mode for the top level of a source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Strictness {
    /// Non-strict code. A `"use strict"` directive in the source can still make it strict.
    Sloppy,
    /// Strict code, as if the source started with a `"use strict"` directive.
    Strict,
}

/// How to parse a source text: goal and strictness.
///
/// The fields are private, so a sloppy module cannot exist.
///
/// The language is crate-private (`Lang`): every public constructor gives JS. TypeScript has
/// entries of its own ([`compile_typescript`], H3), which make JavaScript of the AST before any
/// codegen sees it. Two readers ask for a TS parse with no lowering: the hint join (hints.rs),
/// for its node keys, and the texts of error messages (site_text.rs).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceOpts {
    goal: Goal,
    strictness: Strictness,
    lang: Lang,
}

impl SourceOpts {
    /// Script goal with the given strictness.
    #[must_use]
    pub const fn script(strictness: Strictness) -> Self {
        Self::js(Goal::Script, strictness)
    }

    /// Module goal. Module code is always strict.
    #[must_use]
    pub const fn module() -> Self {
        Self::js(Goal::Module, Strictness::Strict)
    }

    /// The goal symbol.
    #[must_use]
    pub const fn goal(self) -> Goal {
        self.goal
    }

    /// The top-level strictness. Always [`Strictness::Strict`] for a module.
    #[must_use]
    pub const fn strictness(self) -> Strictness {
        self.strictness
    }
}

/// A half-open byte range `start..end` into the UTF-8 source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ByteSpan {
    /// First byte.
    pub start: u32,
    /// One past the last byte.
    pub end: u32,
}

impl ByteSpan {
    pub(crate) fn of(span: oxc_span::Span) -> Self {
        Self {
            start: span.start,
            end: span.end,
        }
    }
}

/// One early error (ECMA-262 "It is a Syntax Error if ...", or a grammar error).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    /// Human-readable message. The text comes from oxc and can change on an oxc bump.
    pub message: String,
    /// Where the error is. `None` if oxc gave no location.
    pub span: Option<ByteSpan>,
    /// Line and UTF-16 column of `span.start`. `None` if `span` is `None`.
    pub position: Option<Position>,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.position {
            Some(p) => write!(f, "{}:{}: SyntaxError: {}", p.line, p.column, self.message),
            None => write!(f, "SyntaxError: {}", self.message),
        }
    }
}

/// Every early error found in one source text, in report order. Never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EarlyErrors {
    errors: Vec<SyntaxError>,
}

impl EarlyErrors {
    /// The first error. A caller that throws one `SyntaxError` throws this one.
    #[must_use]
    pub fn first(&self) -> &SyntaxError {
        &self.errors[0]
    }

    /// All errors.
    #[must_use]
    pub fn as_slice(&self) -> &[SyntaxError] {
        &self.errors
    }

    /// Number of errors (at least 1).
    #[must_use]
    pub fn len(&self) -> usize {
        self.errors.len()
    }

    /// Always `false`; here for API completeness.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.errors.is_empty()
    }

    /// Errors with these messages and places in `source`; at least one.
    pub(crate) fn at(
        source: &str,
        errors: impl Iterator<Item = (String, Option<ByteSpan>)>,
    ) -> Self {
        let mut lines: Option<LineMap> = None;
        let errors = errors.map(|(message, span)| {
            let position = span.map(|span| {
                lines
                    .get_or_insert_with(|| LineMap::new(source.as_bytes()))
                    .position(span.start)
            });
            SyntaxError {
                message,
                span,
                position,
            }
        });
        let errors: Vec<_> = errors.collect();
        assert!(!errors.is_empty(), "an error with no message");
        Self { errors }
    }

    /// Take the errors.
    #[must_use]
    pub fn into_vec(self) -> Vec<SyntaxError> {
        self.errors
    }
}

impl fmt::Display for EarlyErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.first().fmt(f)?;
        if self.errors.len() > 1 {
            write!(f, " (+{} more)", self.errors.len() - 1)?;
        }
        Ok(())
    }
}

impl std::error::Error for EarlyErrors {}

/// Why a [`RangeError`] was raised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RangeErrorKind {
    /// Nesting deeper than the cap of a depth-guard layer (H23).
    TooDeep(DepthLayer),
    /// The OS refused the front-end worker stack.
    StackUnavailable,
    /// Layer 1 (H01): the stack check of the parse or of a pass stopped it before the end of
    /// the thread stack. By design only where an input needs more stack than its pre-scan
    /// estimate or AST depth allows for, or on a small thread; tested for FORMS and T-HOLES only.
    StackLimit,
}

/// A limit was hit while compiling. The engine throws a JS `RangeError`, as V8 does for deep
/// nesting ("Maximum call stack size exceeded").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeError {
    /// Which limit.
    pub kind: RangeErrorKind,
    /// Human-readable message.
    pub message: String,
    /// Where the limit was hit, if known.
    pub span: Option<ByteSpan>,
    /// Line and UTF-16 column of `span.start`.
    pub position: Option<Position>,
}

impl RangeError {
    fn too_deep(layer: DepthLayer, source: &str, at: Option<u32>) -> Self {
        let cap = match layer {
            DepthLayer::PreScan => PRESCAN_CAP,
            DepthLayer::Ast | DepthLayer::Pass => AST_CAP,
        };
        let span = at.map(|start| ByteSpan { start, end: start });
        Self {
            kind: RangeErrorKind::TooDeep(layer),
            message: format!("Maximum call stack size exceeded (nesting depth limit {cap})"),
            span,
            position: span.map(|s| LineMap::new(source.as_bytes()).position(s.start)),
        }
    }

    /// Layer 1: [`RangeErrorKind::StackLimit`], with the V8 text, at the byte offset `at`.
    pub(crate) fn stack_limit(source: &str, at: Option<u32>) -> Self {
        let span = at.map(|start| ByteSpan { start, end: start });
        Self {
            kind: RangeErrorKind::StackLimit,
            message: "Maximum call stack size exceeded".to_owned(),
            span,
            position: span.map(|s| LineMap::new(source.as_bytes()).position(s.start)),
        }
    }
}

impl fmt::Display for RangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.position {
            Some(p) => write!(f, "{}:{}: RangeError: {}", p.line, p.column, self.message),
            None => write!(f, "RangeError: {}", self.message),
        }
    }
}

impl std::error::Error for RangeError {}

/// Why a source text did not compile. The engine throws the matching JS error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompileError {
    /// Early errors: the engine throws a `SyntaxError`.
    Syntax(EarlyErrors),
    /// A limit: the engine throws a `RangeError`.
    Range(RangeError),
}

impl CompileError {
    /// The early errors, if this is a syntax error.
    #[must_use]
    pub fn as_syntax(&self) -> Option<&EarlyErrors> {
        match self {
            Self::Syntax(errors) => Some(errors),
            Self::Range(_) => None,
        }
    }

    /// The range error, if this is one.
    #[must_use]
    pub fn as_range(&self) -> Option<&RangeError> {
        match self {
            Self::Syntax(_) => None,
            Self::Range(error) => Some(error),
        }
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(errors) => errors.fmt(f),
            Self::Range(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for CompileError {}

impl From<EarlyErrors> for CompileError {
    fn from(errors: EarlyErrors) -> Self {
        Self::Syntax(errors)
    }
}

impl From<RangeError> for CompileError {
    fn from(error: RangeError) -> Self {
        Self::Range(error)
    }
}

/// Check `source` for early errors: parse errors, regex literal errors and the static semantics
/// ("early errors") of ECMA-262 and Annex B. `Ok(())` means the source is a valid Script or
/// Module for `opts` and is within the depth caps.
///
/// It runs the depth guard (pre-scan, AST-depth pass) and, on the front-end worker,
/// oxc_parser and the regex literal check (`regex_check`), then (only if neither found an error)
/// oxc_semantic with syntax checks, and the walk of the scope pass for the rule on two declarations
/// of one name (`scope/redeclare.rs`). Both oxc stages are needed: the parser alone misses about
/// 30% of the test262 parse-phase negatives, and without regex parsing about 8% \[R04\].
///
/// # Errors
///
/// [`CompileError::Syntax`] with every error of the first stage that found one, or
/// [`CompileError::Range`] for nesting above the caps.
pub fn check_early_errors(source: &str, opts: SourceOpts) -> Result<(), CompileError> {
    with_front_end(source, opts, scope::check)
}

/// Run the whole F1 pipeline and return the scope description of every function.
///
/// # Errors
///
/// As [`check_early_errors`], plus a layer-3 [`RangeError`] from the scope pass.
pub fn analyze(source: &str, opts: SourceOpts) -> Result<ScopeAnalysis, CompileError> {
    with_front_end(source, opts, scope::analyze)
}

/// What a consumer of the front end (the scope pass, later BytecodeGen) gets, on the worker.
pub(crate) struct FrontEnd<'a> {
    /// The unit has it too, with no copy.
    pub(crate) source: &'a ep9_bytecode::SourceText,
    pub(crate) opts: SourceOpts,
    pub(crate) program: &'a Program<'a>,
    pub(crate) semantic: &'a Semantic<'a>,
}

/// Layer 0 on the caller's thread, then everything else on the front-end worker.
///
/// `consumer` runs on the worker after oxc_semantic; its result crosses back to the caller.
pub(crate) fn with_front_end<R, F>(
    source: &str,
    opts: SourceOpts,
    consumer: F,
) -> Result<R, CompileError>
where
    R: Send + 'static,
    F: for<'a> FnOnce(&FrontEnd<'a>) -> Result<R, CompileError> + Send + 'static,
{
    with_front_end_at(source, opts, l1::WORKER, consumer)
}

/// [`with_front_end`] with the job on `stack` (l1.rs): a worker of another size (the
/// small-stack tests) or the inline entry of the design (DES section 7). No public entry gives
/// a stack (H01 B1).
pub(crate) fn with_front_end_at<R, F>(
    source: &str,
    opts: SourceOpts,
    stack: l1::Stack,
    consumer: F,
) -> Result<R, CompileError>
where
    R: Send + 'static,
    F: for<'a> FnOnce(&FrontEnd<'a>) -> Result<R, CompileError> + Send + 'static,
{
    let estimate = prescan::estimate(source.as_bytes(), opts.goal == Goal::Module);
    if estimate.depth > PRESCAN_CAP && !depth::layer0_off() {
        return Err(RangeError::too_deep(DepthLayer::PreScan, source, Some(estimate.at)).into());
    }
    let owned: ep9_bytecode::SourceText = source.into();
    let job = move || {
        let allocator = crate::buffers::arena(owned.len());
        let program = parse(&allocator, &owned, opts)?;
        let semantic = semantic(&owned, &program)?;
        consumer(&FrontEnd {
            source: &owned,
            opts,
            program: &program,
            semantic: &semantic,
        })
    };
    let ran = l1::run(stack, job);
    buffers::make_room(source.len(), false);
    match ran {
        Ok(result) => result,
        Err(spawn) => Err(CompileError::Range(RangeError {
            kind: RangeErrorKind::StackUnavailable,
            message: spawn.message,
            span: None,
            position: None,
        })),
    }
}

/// The language of a parse. Crate-private: every public constructor of [`SourceOpts`] gives
/// [`Lang::Js`]. The hint join (hints.rs) parses a `.ts` text (not `.mts` or `.cts`) as TS, for its
/// keys (H37 A1h), and site_text.rs the text of a unit from TypeScript. That unit has the flags of
/// H3 here (`bytecodegen/ts`). The items stand below the line that H01 cites last
/// (`with_front_end_at`), so no cited line moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Lang {
    /// JavaScript, no JSX.
    Js,
    /// TypeScript, no JSX (not a `.d.ts` file): the AST of the parser.
    Ts,
    /// TypeScript that the lowering made JavaScript, with the flags of its unit.
    Unit(bytecodegen::ts::PackedFlags),
}

impl SourceOpts {
    /// JS with this goal and strictness: the form of every public constructor.
    const fn js(goal: Goal, strictness: Strictness) -> Self {
        Self {
            goal,
            strictness,
            lang: Lang::Js,
        }
    }

    /// These options with the language `lang` ([`Lang`]).
    #[must_use]
    pub(crate) const fn with_lang(self, lang: Lang) -> Self {
        Self { lang, ..self }
    }
}

/// The derived form for JS options (`SourceOpts { goal: .., strictness: .. }`), so the Debug text
/// of every public `SourceOpts` stays as it was: the bytecode corpus digest keys each unit by
/// it (`bytecodegen/corpus.rs`, `format!("{opts:?}")`). A TS parse (the hint join) adds `lang`.
impl fmt::Debug for SourceOpts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("SourceOpts");
        out.field("goal", &self.goal)
            .field("strictness", &self.strictness);
        if self.lang != Lang::Js {
            out.field("lang", &self.lang);
        }
        out.finish()
    }
}

// FUZZ-SMALL-STACK (plan v18 §5): the sized compile entry of the cargo-fuzz target
// `frontend_small_stack` (fuzz/fuzz_targets/frontend_small_stack.rs). Only `cargo fuzz build`
// sets `cfg(fuzzing)`. Every other build has this impl block empty, so no public item changes and
// no public entry gives a stack (H01 B1). The `allow` is on the impl block: the workspace
// check-cfg list does not name `fuzzing`, and a lint level on the cfg item itself does not reach
// this lint (the form of DL M2-P4-WIN-CFG).
#[allow(
    unexpected_cfgs,
    reason = "cfg(fuzzing) comes only from cargo fuzz build"
)]
impl CompileOptions {
    /// [`compile`] with the job on a small worker: 2 MiB of room above the layer-1 limit, then
    /// RED. The result is the [`compile`] result, or RangeError StackLimit where the input needs
    /// more stack than 2 MiB.
    ///
    /// Call it from one thread that makes no other front-end call: a thread keeps its larger
    /// worker (worker.rs), and a job there would not test the small stack. The job asserts that.
    ///
    /// # Errors
    ///
    /// As [`compile`].
    #[cfg(fuzzing)]
    #[doc(hidden)]
    pub fn fuzz_compile_small_stack(
        self,
        source: &str,
        opts: SourceOpts,
    ) -> Result<ep9_bytecode::VerifiedUnit, CodegenError> {
        const SMALL_WORKER: usize = (2 << 20) + stack::RED;
        with_front_end_at(source, opts, l1::Stack::Worker(SMALL_WORKER), move |fe| {
            let room = l1::stack_address().saturating_sub(l1::thread_limit());
            assert!(
                room < SMALL_WORKER,
                "the small-stack job ran on a larger worker"
            );
            let analysis = scope::analyze(fe)?;
            Ok(bytecodegen::generate(fe, &analysis, self))
        })?
    }
}

/// Parse (with regex validation), make a strict script strict, and run layer 2.
pub(crate) fn parse<'a>(
    allocator: &'a Allocator,
    source: &'a str,
    opts: SourceOpts,
) -> Result<Program<'a>, CompileError> {
    let source_type = match (opts.lang, opts.goal) {
        (Lang::Js | Lang::Unit(_), Goal::Script) => SourceType::script(),
        (Lang::Js | Lang::Unit(_), Goal::Module) => SourceType::mjs(),
        // (Lang) A TS text, with the goal that its path or caller gives.
        (Lang::Ts, Goal::Script) => SourceType::ts().with_script(true),
        (Lang::Ts, Goal::Module) => SourceType::ts().with_module(true),
    };
    // oxc_parser, then the regex literal check (regex_check::parse). A layer-1 stop is read
    // before the diagnostics.
    let mut parsed = match regex_check::parse(allocator, source, source_type) {
        Ok(parsed) => parsed,
        Err(stopped) => return Err(stopped.into_error(source)),
    };
    if parsed.diagnostics.has_errors() {
        return Err(early_errors(source, parsed.diagnostics.errors()).into());
    }
    if opts.goal == Goal::Script && opts.strictness == Strictness::Strict {
        force_strict(allocator, &mut parsed.program);
    }
    check_depth(&parsed.program, source)?;
    Ok(parsed.program)
}

/// Layer 2, then the run-time budget check of layer 1 (l1.rs, DES section 3.3), before the
/// recursive walks after the parse (oxc_semantic, the eval-path walks, the scope pass). The one
/// helper of every layer-2 call site (here, eval.rs, function_ctor.rs).
///
/// # Errors
///
/// TooDeep(Ast) above `AST_CAP`. StackLimit when the layer-2 backstop stopped the walk, or when
/// the AST depth at `PASS_PER_LEVEL` with the margin does not fit the stack above the limit
/// (only on a thread smaller than the budget).
pub(crate) fn check_depth(program: &Program<'_>, source: &str) -> Result<(), RangeError> {
    check_depth_of(program, source).map(drop)
}

/// [`check_depth`], which gives the AST depth that it measured.
pub(crate) fn check_depth_of(program: &Program<'_>, source: &str) -> Result<u32, RangeError> {
    match depth::check_ast_depth(program, AST_CAP) {
        Ok(depth) if l1::passes_fit(depth) => Ok(depth),
        Ok(_) => Err(RangeError::stack_limit(source, None)),
        Err(deep) if deep.stack_limit => {
            Err(RangeError::stack_limit(source, Some(deep.span.start)))
        }
        Err(deep) => Err(RangeError::too_deep(
            DepthLayer::Ast,
            source,
            Some(deep.span.start),
        )),
    }
}

/// oxc_semantic with syntax checks. Call only on a program that passed [`parse`] (layer 2), so
/// the recursive visitors stay within the worker stack. A redeclaration that is none is dropped,
/// and the scope pass finds those that oxc does not see (`scope/redeclare.rs`).
pub(crate) fn semantic<'a>(
    source: &str,
    program: &'a Program<'a>,
) -> Result<Semantic<'a>, CompileError> {
    semantic_of(source, program, true)
}

/// [`semantic`]. `report` is false for the TypeScript lowering, which reads the scopes of a program
/// that is not JavaScript yet: its errors come after the lowering. One function for both, because a
/// second caller of oxc's builder makes the code of the first one slower (measured).
#[inline(never)]
pub(crate) fn semantic_of<'a>(
    source: &str,
    program: &'a Program<'a>,
    report: bool,
) -> Result<Semantic<'a>, CompileError> {
    let built = SemanticBuilder::new_compiler().build(program);
    if built.diagnostics.has_errors() && report {
        let (ids, errors) = (built.semantic.scoping(), built.diagnostics.errors());
        scope::redeclare::declaration_errors(source, program, ids, errors)?;
    }
    Ok(built.semantic)
}

/// Make a Script strict without changing the source text.
///
/// oxc 0.165 has no strict-script option: only the Module goal is strict. But its parser has no
/// strict state either. Every strict-only early error is in oxc_semantic, which makes the
/// top-level scope strict when `Program::has_use_strict_directive()` holds. So a synthetic
/// directive at index 0 gives the same result as a `"use strict";` source prefix, keeps every
/// byte offset, and works with a hashbang. The test262 runner checks this against the prefix
/// method on the whole suite (`ep9-test262 parse --strict-by opts`).
///
/// The directive has an empty span. oxc_semantic reads string literal text through the span,
/// so it sees an empty raw text and finds no octal escape in it.
fn force_strict<'a>(allocator: &'a Allocator, program: &mut Program<'a>) {
    if program.has_use_strict_directive() {
        return;
    }
    let ast = AstBuilder::from_program(allocator, program);
    let literal = StringLiteral::new(SPAN, "use strict", None, &ast);
    program
        .directives
        .insert(0, Directive::new(SPAN, literal, "use strict", &ast));
}

fn early_errors<'d>(
    source: &str,
    diagnostics: impl Iterator<Item = &'d OxcDiagnostic>,
) -> EarlyErrors {
    EarlyErrors::at(source, diagnostics.map(|d| error_of(source, d)))
}

/// The message and the place of `diagnostic`: its primary label if there is one, else the first.
fn error_of(source: &str, diagnostic: &OxcDiagnostic) -> (String, Option<ByteSpan>) {
    let label = diagnostic
        .labels
        .iter()
        .find(|label| label.primary())
        .or_else(|| diagnostic.labels.first());
    let span = label.map(|label| ByteSpan {
        start: label.offset(),
        end: label.offset().saturating_add(label.len()),
    });
    let text = span
        .as_ref()
        .and_then(|s| syntax_text::text(source, diagnostic, s.start as usize, s.end as usize));
    (text.unwrap_or_else(|| diagnostic.message.to_string()), span)
}

#[cfg(test)]
mod depth_tests;
#[cfg(test)]
mod forms;
pub mod hints;
// L1 lazy compile, the C3-a frame (H04). Below every line that docs cite, so no cite moves.
pub mod lazy;
// A1 EVAL-LAZY: the lazy unit of eval code, and `LazyEval`, the switch of the hosts with its one
// default. Here for the same reason.
pub use bytecodegen::lazy_unit::{LazyEval, LazyMode, lazy_unit_matches};
pub use eval::{LazyCompiled, compile_eval_lazy};
mod one;
pub use function_ctor::compile_function_ctor_lazy;
pub use one::compile_one;
// A2 PREPARSE: the kept parse state of the newest lazy eval text.
mod keep;
pub use keep::{KeepCounts, keep_counts, release_kept};
// H04, the pre-parser: the recognizer of eval texts, and the skeleton text that oxc parses.
mod recognize;
pub use l1::run_small_jobs_here;
pub use recognize::set_eval_recognizer;
// The buffers that a thread keeps from one skeleton or first call to the next.
mod buffers;

mod file;
pub use file::{
    FileKind, MIN_FILE, compile_file, compile_file_lazy, compile_whole_if, set_lazy_files,
};
// TypeScript (H03).
pub use bytecodegen::ts::{
    check_typescript, compile_typescript, compile_typescript_script_with_completion,
    compile_typescript_wrapper,
};
// The scopes and spans for a debugger: made from the text again, on demand.
mod debug_info;
pub use debug_info::{DebugGoal, debug_info};
mod body_error;
#[cfg(test)]
mod probe;
#[cfg(test)]
mod tests;
pub use body_error::body_error;
