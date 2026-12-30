//! BytecodeGen v0: JS source -> [`CompiledUnit`](ep9_bytecode::CompiledUnit) (bytecode ABI 7).
//!
//! ```text
//! compile_script / compile_module / compile (and eval.rs compile_eval: own parse job, Eval root)
//!   | with_front_end: parse, depth guard, oxc_semantic (on the sized-stack worker)
//!   | scope::analyze -> ScopeAnalysis (bindings, locations, hops, hole checks)
//!   v
//! UnitGen (this file)
//!   1. one scope descriptor per analysis scope (unit scope id == analysis scope id)
//!      (+ the script context descriptor as unit scope 1 when the script top level needs one)
//!   2. job queue: f0, then every function node in the order the walk meets it
//!   3. FnGen per job (func.rs, stmt.rs, expr.rs, class.rs, pattern.rs, generator.rs,
//!      class_fields.rs, private.rs, lookup.rs (dynamic callees: CallRuntimeForPair
//!      LoadLookupSlotForCall)) -> FunctionCode
//!   4. UnitBuilder::finish: interns strings, runs the verifier
//!   v
//! VerifiedUnit
//! ```
//!
//! # Design decisions (BytecodeGen v0)
//!
//! | # | Decision | Why |
//! |---|---|---|
//! | G1 | The scope pass decides every binding location; BytecodeGen never re-allocates. Named locals are `r0..register_count`; temporaries follow, stack-allocated with register marks (scope-based, deterministic) | One source of truth; `hops` from the scope pass stay valid |
//! | G2 | BytecodeGen pushes a context exactly for each scope with `needs_context`, in tree order (name scope, function scope, body scope; class scope before the heritage). An access `d` hops out uses the saved-context register of the pushed context, or the entry context register (saved at entry only when a reference needs it) | ABI F11: no `<context>` register name |
//! | G3 | Unit scope id = analysis scope id, except: a script whose top level needs a context (captured `this`, direct eval) gets the script context descriptor as unit scope 1, and later ids move up by one. Scope 0 of a script keeps the global declarations for `DeclareGlobals` and never has a context | Near-identity map; `DeclareGlobals` has no operands; every `NEEDS_CONTEXT` descriptor matches one run-time context and outer scopes come first (verifier rule) |
//! | G4 | Expressions leave their value in the accumulator. A plain local register is used directly as an operand only when the other operand cannot write a local | No register optimizer in v0; avoids `a + (a = 1)` errors |
//! | G5 | `finally` uses a token register + a value register and a `SwitchOnSmi` dispatch (V8 model). Token 0 = rethrow, -1 = fall through. The pending message is saved around the finally block | Handler tables stay static; break/continue/return through finally work |
//! | G6 | `for-of` wraps the whole loop in a try-finally with a `done` register (V8 `BuildFinalizeIteration`): the iterator is closed on break, return and throw from the body, never after `next()` fails | test262 iterator-close order |
//! | G7 | `let` loops copy their context per iteration (CreatePerIterationEnvironment) only when the loop head scope has a context; registers need no copy | Spec semantics, no cost for uncaptured loops |
//! | G8 | TDZ: a binding gets an explicit hole store at scope entry only if some reference checks it (or a dynamic lookup may reach it). Globals and module cells: the VM checks. The scope pass says which references need a check (`scope/resolve.rs` T1 to T6); of those, one that comes after a check of the same binding on each way to it has none (`known.rs`) | Fewer stores and checks; V8 rule |
//! | G9 | Runtime calls for what has no opcode: global init, direct eval, classes, super, accessors, object spread, `__proto__` (ABI 2 ids 6-18) | Opcode table unchanged |
//! | G10 | A position entry before every instruction that may throw; statement positions at every statement | M0 exit 7 (`throw` prints file:line:col) |
//! | G11 | Unsupported constructs fail the whole unit with [`CodegenError::Unsupported`] (async generators, `for await`, top-level `await`, class auto-accessors, decorators, ...) | No silent wrong code |
//! | G12 | `FunctionMeta::source_start..source_end` is the function's `[[SourceText]]` (§15.4-§15.7): the function node for a declaration, an expression and an arrow; the MethodDefinition without `static` for a class method or accessor; the property for an object literal method or accessor; the Class for a class constructor, the default one too ([`SourceTexts`]). The scope pass span (`FunctionInfo::span`) stays the function node: throw and statement positions use it | `Function.prototype.toString` copies the range (M6-P2 FN-SMALL); positions do not move |

use std::fmt;
use std::hash::RandomState;

use ep9_bytecode::{
    BuildError, CodeKind, FeedbackSlotKind, FunctionFlags, FunctionMeta, Register, RuntimeId,
    ScopeFlags, SourceText, UnitBuilder, UnitOptions, UnitString, VariableMode, VerifiedUnit,
};
use ep9_mem::{AVec, Arena, hashbrown::HashSet};
use oxc_ast::ast::{
    ArrowFunctionExpression, Class, FormalParameters, Function, MethodDefinition,
    MethodDefinitionKind, ObjectMethodProperty, Program,
};
use oxc_ast_visit::{Visit, walk};

use self::literal::Name;
use crate::buffers::{PVec, pvec, pvec_filled, release_host, release_pool, with_compile_arena};
use crate::scope::{
    BindingId, BindingKind, BindingLocation, FunctionId, FunctionInfo, FunctionKind, Resolution,
    ScopeAnalysis, ScopeId, ScopeKind,
};
use crate::{
    ByteSpan, CompileError, FrontEnd, Goal, LineMap, Position, SourceOpts, Strictness,
    with_front_end,
};

mod async_fn;
mod async_gen;
mod class;
mod class_fields;
mod expr;
mod func;
mod generator;
mod known;
mod literal;
mod lookup;
mod module;
mod pattern;
mod private;
mod stmt;

#[cfg(test)]
pub(crate) mod corpus;
#[cfg(test)]
mod ctx_check;
#[cfg(test)]
mod stack_tests;
#[cfg(test)]
mod tests;

use func::{FnGen, Gen};

/// Options for the produced unit (not the source).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileOptions {
    /// Engine build id written into the header. Not covered by the content hash.
    pub engine_build_id: [u8; 16],
    /// Embed the source text in the unit.
    pub embed_source: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            engine_build_id: [0; 16],
            embed_source: true,
        }
    }
}

/// A construct that BytecodeGen v0 does not compile yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported {
    /// Short name of the construct (stable; tests and reports group by it).
    pub feature: &'static str,
    /// Where it is.
    pub span: ByteSpan,
    /// Line and UTF-16 column of `span.start`.
    pub position: Position,
}

/// Why a source text did not compile to a unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodegenError {
    /// Early errors or a depth limit (the same as [`crate::check_early_errors`]).
    Compile(CompileError),
    /// A construct BytecodeGen v0 does not support yet. The engine throws a `SyntaxError`.
    Unsupported(Unsupported),
    /// A size limit of the bytecode format (registers, code size). The engine throws a
    /// `RangeError`.
    Limit(String),
    /// The builder or the verifier rejected the output: a BytecodeGen bug.
    Internal(String),
}

impl fmt::Display for CodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compile(e) => e.fmt(f),
            Self::Unsupported(u) => write!(
                f,
                "{}:{}: SyntaxError: ep9 BytecodeGen v0 does not support {} yet",
                u.position.line, u.position.column, u.feature
            ),
            Self::Limit(m) => write!(f, "RangeError: {m}"),
            Self::Internal(m) => write!(f, "internal BytecodeGen error: {m}"),
        }
    }
}

impl std::error::Error for CodegenError {}

impl From<CompileError> for CodegenError {
    fn from(e: CompileError) -> Self {
        Self::Compile(e)
    }
}

/// Compile a Script.
///
/// # Errors
///
/// See [`CodegenError`].
pub fn compile_script(source: &str, strictness: Strictness) -> Result<VerifiedUnit, CodegenError> {
    compile(
        source,
        SourceOpts::script(strictness),
        CompileOptions::default(),
    )
}

/// Compile a Module. v0 has no module record section (H02-Q3): imports and exports are module
/// cells. Exported top-level bindings are cells `1, 2, ...` and imports `-1, -2, ...`, both in
/// binding order.
///
/// # Errors
///
/// See [`CodegenError`].
pub fn compile_module(source: &str) -> Result<VerifiedUnit, CodegenError> {
    compile(source, SourceOpts::module(), CompileOptions::default())
}

/// Compile `source` with explicit options.
///
/// # Errors
///
/// See [`CodegenError`].
pub fn compile(
    source: &str,
    opts: SourceOpts,
    options: CompileOptions,
) -> Result<VerifiedUnit, CodegenError> {
    with_front_end(source, opts, move |fe| {
        let analysis = crate::scope::analyze(fe)?;
        Ok(generate(fe, &analysis, options))
    })?
}

/// [`compile`], with `import defer * as x` and `import source x` as plain imports; [`compile`] refuses
/// them, so that no program runs in another way than it says. For the test262 runner and the corpus:
/// some files of test262 need no more than the syntax.
///
/// # Errors
///
/// See [`CodegenError`].
pub fn compile_with_phases(
    source: &str,
    opts: SourceOpts,
    options: CompileOptions,
) -> Result<VerifiedUnit, CodegenError> {
    with_front_end(source, opts, move |fe| {
        let analysis = crate::scope::analyze(fe)?;
        Ok(generate_with(fe, &analysis, options, regopt::DEFAULT))
    })?
}

/// Test only: compile `source` twice from one scope analysis, with the register optimizer off
/// and in the merged mode, and give the named-local count of each function (G1; the H24 R4
/// guard test).
#[cfg(test)]
pub(crate) fn compile_both(
    source: &str,
    opts: SourceOpts,
) -> Result<(VerifiedUnit, VerifiedUnit, Vec<u32>), CodegenError> {
    with_front_end(source, opts, move |fe| {
        let analysis = crate::scope::analyze(fe)?;
        let named: Vec<u32> = analysis
            .functions()
            .iter()
            .map(|f| f.register_count)
            .collect();
        Ok(generate_with(
            fe,
            &analysis,
            CompileOptions::default(),
            regopt::Mode::Plain,
        )
        .and_then(|plain| {
            generate_with(fe, &analysis, CompileOptions::default(), regopt::DEFAULT)
                .map(|opt| (plain, opt, named))
        }))
    })?
}

/// The result of [`check_determinism`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Determinism {
    /// Both builds gave the same bytes. The content hash (SHA-256) of the unit.
    Same([u8; 32]),
    /// The builds differ: the two content hashes.
    Different([u8; 32], [u8; 32]),
}

/// Compile `source` twice (the second time on a new thread, so hash-map seeds and the worker
/// differ) and compare the serialized bytes (M0 exit 12, H2 determinism rule).
///
/// # Errors
///
/// The first compile error.
pub fn check_determinism(source: &str, opts: SourceOpts) -> Result<Determinism, CodegenError> {
    let first = compile_with_phases(source, opts, CompileOptions::default())?;
    let owned = source.to_owned();
    let again = move || compile_with_phases(&owned, opts, CompileOptions::default());
    let second = std::thread::spawn(again)
        .join()
        .map_err(|_| CodegenError::Internal("second build panicked".into()))??;
    let (a, b) = (first.to_bytes(), second.to_bytes());
    let (ha, hb) = (first.content_hash(), second.content_hash());
    if a == b && ha == hb {
        Ok(Determinism::Same(ha))
    } else {
        Ok(Determinism::Different(ha, hb))
    }
}

// ---------------------------------------------------------------------------------------------
// Unit generation

/// One function to generate. Function nodes are queued when the walk of the parent meets them.
#[derive(Clone, Copy)]
pub(crate) enum Job<'a> {
    /// Function 0.
    Program,
    /// A `function` node: declaration, expression, method, getter, setter, constructor.
    Function {
        node: &'a Function<'a>,
        id: FunctionId,
        name: Option<Name<'a>>,
    },
    /// An arrow function.
    Arrow {
        node: &'a ArrowFunctionExpression<'a>,
        id: FunctionId,
        name: Option<Name<'a>>,
    },
    /// The synthetic default constructor of a class, or its instance or static members
    /// initializer (P2-CLS-CG, D1): `gen_default_constructor` dispatches on the function kind.
    DefaultConstructor {
        class: &'a Class<'a>,
        id: FunctionId,
        name: Option<Name<'a>>,
    },
}

impl<'a> Job<'a> {
    fn name(&self) -> Option<Name<'a>> {
        match self {
            Job::Program => None,
            Job::Function { name, .. }
            | Job::Arrow { name, .. }
            | Job::DefaultConstructor { name, .. } => *name,
        }
    }
}

/// Unit-wide data shared by every function generator.
pub(crate) struct UnitCtx<'s> {
    pub(crate) arena: &'s Arena,
    pub(crate) source: &'s str,
    pub(crate) sa: &'s ScopeAnalysis,
    pub(crate) module: bool,
    /// The code kind of the unit (and of function 0).
    pub(crate) code: CodeKind,
    /// Contexts from the root down to each scope (inclusive).
    pub(crate) depth: &'s [u32],
    /// Per binding: a TDZ binding that needs an explicit hole store at scope entry.
    pub(crate) needs_hole: PVec<bool>,
    /// Per function: the entry context must be saved in a register.
    pub(crate) needs_entry_ctx: Vec<bool>,
    /// Per binding: module cell index (> 0 export, < 0 import), 0 if none.
    pub(crate) cells: Vec<i32>,
    /// The descriptor of the script top-level context (G3): unit scope 1, when it exists.
    pub(crate) script_ctx_scope: Option<ep9_bytecode::ScopeId>,
    pub(crate) lines: std::cell::OnceCell<LineMap>,
    /// The `[[SourceText]]` ranges that are not the function node (G12).
    pub(crate) source_texts: SourceTexts,
    /// The register optimizer mode (`regopt.rs`; on, except in the tests that compare with the
    /// plain output).
    pub(crate) regopt: regopt::Mode,
    /// The buffers of the function generators. A function takes them at its start and gives them
    /// back at its end ([`FnGen::finish`]), so the next one needs no new buffers.
    pub(crate) scratch: std::cell::Cell<Option<Box<regopt::Scratch>>>,
    /// Where `source` starts in the source of the unit (wrapping; `one.rs`).
    pub(crate) base: u32,
}

impl UnitCtx<'_> {
    /// The unit scope id of an analysis scope (G3): the identity, except that ids from 1 up
    /// move up by one when the script context descriptor (unit scope 1) exists.
    pub(crate) fn unit_scope(&self, s: ScopeId) -> ep9_bytecode::ScopeId {
        unit_scope_id(s, self.script_ctx_scope.is_some())
    }

    /// The unit scope whose context is current inside analysis scope `s` at its top: scope 0
    /// of a script maps to the script context descriptor when it exists.
    pub(crate) fn context_scope(&self, s: ScopeId) -> ep9_bytecode::ScopeId {
        match self.script_ctx_scope {
            Some(ctx) if s.0 == 0 => ctx,
            _ => self.unit_scope(s),
        }
    }

    pub(crate) fn position(&self, offset: u32) -> Position {
        self.lines
            .get_or_init(|| LineMap::new(self.source.as_bytes()))
            .position(offset)
    }

    pub(crate) fn unsupported(&self, feature: &'static str, span: oxc_span::Span) -> CodegenError {
        CodegenError::Unsupported(Unsupported {
            feature,
            span: ByteSpan::of(span),
            position: self.position(span.start),
        })
    }
}

/// Module cell numbering (v0, until the module record section exists, H02-Q3): exported
/// top-level bindings are `1, 2, ...` and imports `-1, -2, ...`, both in binding order.
pub(crate) fn module_cells(sa: &ScopeAnalysis) -> Vec<i32> {
    let mut cells = vec![0; sa.bindings().len()];
    let (mut exports, mut imports) = (0i32, 0i32);
    for (i, b) in sa.bindings().iter().enumerate() {
        if b.location != BindingLocation::Module {
            continue;
        }
        if b.kind == BindingKind::Import {
            imports += 1;
            cells[i] = -imports;
        } else {
            exports += 1;
            cells[i] = exports;
        }
    }
    cells
}

/// The parsed program for codegen: everything `bytecodegen` reads from [`FrontEnd`].
/// `oxc_semantic` is read only by the scope pass and may be dropped before codegen and before
/// parking a kept lazy-eval parse state (`keep.rs`).
#[derive(Clone, Copy)]
pub(crate) struct Parsed<'a> {
    pub(crate) source: &'a str,
    /// The object of `source`, if it is one that the unit can share.
    pub(crate) shared: Option<&'a SourceText>,
    pub(crate) opts: SourceOpts,
    pub(crate) program: &'a Program<'a>,
}

impl<'a> Parsed<'a> {
    pub(crate) fn from_front_end(fe: &FrontEnd<'a>) -> Self {
        Self {
            source: fe.source,
            shared: Some(fe.source),
            opts: fe.opts,
            program: fe.program,
        }
    }
}

/// The unit for `fe` from its scope analysis. The code kind follows the goal, and eval code
/// (`eval.rs`) is recognized by its [`ScopeKind::Eval`] root.
pub(crate) fn generate(
    fe: &FrontEnd<'_>,
    sa: &ScopeAnalysis,
    options: CompileOptions,
) -> Result<VerifiedUnit, CodegenError> {
    if let Some((feature, span)) = module::phase_import(fe.program) {
        let position = LineMap::new(fe.source.as_bytes()).position(span.start);
        return Err(CodegenError::Unsupported(Unsupported {
            feature,
            span: ByteSpan::of(span),
            position,
        }));
    }
    generate_with(fe, sa, options, regopt::DEFAULT)
}

/// [`generate`], with the register optimizer on or off.
pub(crate) fn generate_with(
    fe: &FrontEnd<'_>,
    sa: &ScopeAnalysis,
    options: CompileOptions,
    regopt: regopt::Mode,
) -> Result<VerifiedUnit, CodegenError> {
    generate_unit(Parsed::from_front_end(fe), sa, options, regopt, None).map(|(unit, _)| unit)
}

/// [`generate_with`]; with `lazy` (A1 EVAL-LAZY, `lazy_unit.rs`) the unit of function
/// 0 and stubs. The bool: the functions other than 0 are stubs. `None` is the loop of before.
pub(crate) fn generate_unit(
    parsed: Parsed<'_>,
    sa: &ScopeAnalysis,
    options: CompileOptions,
    regopt: regopt::Mode,
    lazy: Option<Lazy<'_>>,
) -> Result<(VerifiedUnit, bool), CodegenError> {
    with_compile_arena(|arena| {
        let module = parsed.opts.goal() == Goal::Module;
        let code = if module {
            CodeKind::Module
        } else if sa.scopes()[0].kind == ScopeKind::Eval {
            CodeKind::Eval
        } else {
            CodeKind::Script
        };
        let mut scratch = regopt::Scratch::kept();
        let mut tables = std::mem::take(&mut scratch.tables);
        tables.fill(sa);
        let mut cx = UnitCtx {
            arena,
            source: parsed.source,
            sa,
            module,
            code,
            depth: sa.depths(),
            needs_hole: tables.needs_hole,
            needs_entry_ctx: tables.needs_entry_ctx,
            cells: if module { module_cells(sa) } else { Vec::new() },
            script_ctx_scope: None,
            lines: std::cell::OnceCell::new(),
            source_texts: SourceTexts::of(parsed, sa),
            regopt,
            scratch: std::cell::Cell::new(None),
            base: 0,
        };
        let strict = sa.functions()[0].strict;
        let unit_options = UnitOptions {
            code_kind: code,
            strict,
            typescript: parsed.opts.typescript(),
            engine_build_id: options.engine_build_id,
            embed_source: options.embed_source,
        };
        let mut unit = match parsed.shared {
            Some(text) if options.embed_source => {
                debug_assert_eq!(text.as_ptr(), parsed.source.as_ptr());
                UnitBuilder::with_text(text.clone(), unit_options, scratch.take_builder())
            }
            _ => UnitBuilder::with_scratch(parsed.source, unit_options, scratch.take_builder()),
        };
        cx.script_ctx_scope = add_scopes(&mut unit, sa, code, 0);
        cx.scratch.set(Some(scratch.for_unit(&mut unit)));

        let mut done = tables.done;
        let mut queue: AVec<'_, Job<'_>> = Vec::with_capacity_in(sa.functions().len(), arena);
        queue.push(Job::Program);
        let mut head = 0usize;
        let mut stubs = false;
        if let Some(lazy) = lazy.filter(|_| sa.functions().len() > 1) {
            stubs = lazy_unit::program_then_stubs(
                &cx, parsed, &mut unit, &mut queue, &mut head, &mut done, lazy,
            )?;
        }
        while head < queue.len() {
            let job = queue[head];
            head += 1;
            let (id, code, jobs) = gen_job(&cx, parsed, job).map_err(|e| *e)?;
            if std::mem::replace(&mut done[id.index()], true) {
                return Err(CodegenError::Internal(format!(
                    "function {} generated twice",
                    id.0
                )));
            }
            unit.set_function(ep9_bytecode::FunctionId(id.0), code);
            queue.extend(jobs);
        }
        if let Some(missing) = done.iter().position(|d| !d) {
            let f = &sa.functions()[missing];
            return Err(CodegenError::Internal(format!(
                "function {missing} ({:?} at {}) was never generated",
                f.kind, f.span.start
            )));
        }
        drop(queue);
        let mut scratch = cx.scratch.take().unwrap_or_default();
        scratch.give_back(&mut unit);
        scratch.tables = UnitTables {
            needs_hole: cx.needs_hole,
            needs_entry_ctx: cx.needs_entry_ctx,
            done,
        };
        // ABI 5 section 5 (module.rs).
        if module {
            unit.set_module_records(
                module::module_records(parsed.program, sa, &cx.cells).map_err(|e| *e)?,
            );
        }
        let (unit, builder) = unit.finish_scratch();
        scratch.keep_builder(builder);
        scratch.keep();
        unit.map_err(build_error).map(|unit| (unit, stubs))
    })
}

fn gen_job<'a, 's>(
    cx: &'s UnitCtx<'s>,
    parsed: Parsed<'a>,
    job: Job<'a>,
) -> func::Gen<Generated<'a, 's>> {
    let meta = nameless_meta(cx, &job);
    gen_with_meta(cx, parsed, job, meta)
}

/// A function's id, its code, and the functions that it makes.
type Generated<'a, 's> = (FunctionId, ep9_bytecode::FunctionCode, AVec<'s, Job<'a>>);

/// Hard cap on speculative per-function pre-reservation (covers ~32k statements / ~12 MiB of
/// optimizer events; larger inputs still grow on demand).
const MAX_SPECULATIVE_STMTS: usize = 32_768;

/// Returns true for statements that emit bytecode (excluding empty statements, imports,
/// re-exports without a declaration, and TypeScript-only declarations).
fn emits_code(stmt: &oxc_ast::ast::Statement<'_>) -> bool {
    use oxc_ast::ast::Statement as S;
    !matches!(
        stmt,
        S::EmptyStatement(_)
            | S::ImportDeclaration(_)
            | S::ExportAllDeclaration(_)
            | S::ExportNamedDeclaration(_)
            | S::ExportFromDeclaration(_)
            | S::TSTypeAliasDeclaration(_)
            | S::TSInterfaceDeclaration(_)
            | S::TSEnumDeclaration(_)
            | S::TSExternalModuleDeclaration(_)
            | S::TSNamespaceDeclaration(_)
            | S::TSGlobalDeclaration(_)
            | S::TSImportEqualsDeclaration(_)
            | S::TSExportAssignment(_)
            | S::TSNamespaceExportDeclaration(_)
    )
}

/// Computes the speculative statement count for [`reserve_large_fn`]: excludes no-op declarations
/// and caps against both the function's source span and [`MAX_SPECULATIVE_STMTS`].
pub(crate) fn speculative_stmt_count(
    body: &[oxc_ast::ast::Statement<'_>],
    hoisted: usize,
    span_len: usize,
) -> (usize, usize) {
    let cap = (span_len / 128).min(MAX_SPECULATIVE_STMTS);
    if body.len().max(hoisted) <= 64 || cap <= 64 {
        return (0, 0);
    }
    let stmts = body.iter().filter(|s| emits_code(s)).count().min(cap);
    let big = stmts.max(hoisted).min(cap);
    if big > 64 { (big, stmts) } else { (0, 0) }
}

/// Pre-reserves function buffers for large top-level scripts or bodies (best-effort, fallible),
/// ignoring statements that emit no bytecode and capping speculative capacity so pathological
/// inputs cannot exhaust commit limits on Windows.
fn reserve_large_fn(
    g: &mut func::FnGen<'_, '_>,
    sa: &ScopeAnalysis,
    info: &FunctionInfo,
    body: &[oxc_ast::ast::Statement<'_>],
) {
    let hoisted = sa.scope(info.scope).hoisted_functions.len();
    let span_len = info.span.end.saturating_sub(info.span.start) as usize;
    let (big, stmts) = speculative_stmt_count(body, hoisted, span_len);
    if big > 64 {
        g.b.reserve_events(big.saturating_mul(12));
        g.b.reserve_function(
            big.saturating_mul(32),
            big.saturating_mul(2) + 16,
            stmts.saturating_mul(2) + 16,
            big.saturating_mul(2),
            big,
        );
        let _ = g.jobs.try_reserve(big.min(sa.functions().len()));
    }
}

/// [`gen_job`] with the metadata `meta`.
fn gen_with_meta<'a, 's>(
    cx: &'s UnitCtx<'s>,
    parsed: Parsed<'a>,
    job: Job<'a>,
    meta: FunctionMeta,
) -> func::Gen<Generated<'a, 's>> {
    let sa = cx.sa;
    let name = job.name();
    match job {
        Job::Program => {
            let info = &sa.functions()[0];
            let mut g = FnGen::new(cx, info, meta, name);
            reserve_large_fn(&mut g, sa, info, &parsed.program.body);
            g.key_root = key_once::KeyRoot::Program(parsed.program);
            match cx.code {
                CodeKind::Eval => g.gen_eval_program(parsed.program)?,
                CodeKind::Module => g.gen_module_program(parsed.program)?,
                CodeKind::Script => g.gen_program(parsed.program)?,
            }
            let (code, jobs) = g.finish()?;
            Ok((info.id, code, jobs))
        }
        Job::Function { node, id, .. } => {
            let info = sa.function(id);
            let mut g = FnGen::new(cx, info, meta, name);
            if let Some(body) = &node.body {
                reserve_large_fn(&mut g, sa, info, &body.statements);
            }
            g.key_root = key_once::KeyRoot::Function(node);
            g.gen_function(node)?;
            let (code, jobs) = g.finish()?;
            Ok((id, code, jobs))
        }
        Job::Arrow { node, id, .. } => {
            let info = sa.function(id);
            let mut g = FnGen::new(cx, info, meta, name);
            g.key_root = key_once::KeyRoot::Arrow(node);
            g.gen_arrow(node)?;
            let (code, jobs) = g.finish()?;
            Ok((id, code, jobs))
        }
        Job::DefaultConstructor { class, id, .. } => {
            let info = sa.function(id);
            let mut g = FnGen::new(cx, info, meta, name);
            g.key_root = key_once::KeyRoot::Class(class);
            g.gen_default_constructor(class)?;
            let (code, jobs) = g.finish()?;
            Ok((id, code, jobs))
        }
    }
}

/// The metadata of `job`, as [`gen_job`] gives it to the function (A1 EVAL-LAZY: the stubs of
/// `lazy_unit.rs` get the same).
pub(crate) fn job_meta(cx: &UnitCtx<'_>, job: &Job<'_>) -> FunctionMeta {
    let mut meta = nameless_meta(cx, job);
    meta.name = job.name().and_then(|name| match name {
        Name::Text(t) => Some(UnitString::new(t)),
        Name::Id(id) => {
            let scratch = cx.scratch.take();
            let name = scratch.as_ref().and_then(|s| s.text(id).cloned());
            cx.scratch.set(scratch);
            name
        }
    });
    meta
}

/// [`job_meta`] without the name.
fn nameless_meta(cx: &UnitCtx<'_>, job: &Job<'_>) -> FunctionMeta {
    let sa = cx.sa;
    match job {
        Job::Program => {
            let info = &sa.functions()[0];
            let mut meta = FunctionMeta::entry(
                cx.code,
                info.strict,
                u32::try_from(cx.source.len()).unwrap_or(u32::MAX),
            );
            if cx.module {
                // A resumable function 0 (module.rs, M3-P2-MODULE-F0).
                meta.flags = meta.flags | FunctionFlags::ASYNC;
            }
            meta
        }
        Job::Function { node, id, .. } => {
            function_meta(cx, sa.function(*id), Some(&node.params), None)
        }
        Job::Arrow { node, id, .. } => {
            function_meta(cx, sa.function(*id), Some(&node.params), None)
        }
        Job::DefaultConstructor { id, .. } => function_meta(cx, sa.function(*id), None, None),
    }
}

/// Builder errors: a size limit is a [`CodegenError::Limit`]; anything else (including a
/// verifier failure, prefixed `verifier:`) is a BytecodeGen bug.
/// A BytecodeGen bug, as a generator error.
pub(crate) fn internal(message: impl Into<String>) -> Box<CodegenError> {
    Box::new(CodegenError::Internal(message.into()))
}

pub(crate) fn build_error(e: BuildError) -> CodegenError {
    match e {
        BuildError::Limit(what) => CodegenError::Limit(format!("bytecode limit: {what}")),
        BuildError::Verify(v) => CodegenError::Internal(format!("verifier: {v}")),
        other => CodegenError::Internal(format!("builder: {other:?}")),
    }
}

/// Function metadata from the scope pass and the parameter list.
pub(crate) fn function_meta(
    cx: &UnitCtx<'_>,
    info: &FunctionInfo,
    params: Option<&FormalParameters<'_>>,
    name: Option<UnitString>,
) -> FunctionMeta {
    use ep9_bytecode::FunctionKind as K;
    let kind = match info.kind {
        FunctionKind::Script => K::Script,
        FunctionKind::Module => K::Module,
        FunctionKind::Normal => K::Normal,
        FunctionKind::Arrow => K::Arrow,
        FunctionKind::Method => K::Method,
        FunctionKind::Getter => K::Getter,
        FunctionKind::Setter => K::Setter,
        FunctionKind::ClassConstructor | FunctionKind::DefaultConstructor => K::ClassConstructor,
        FunctionKind::DerivedConstructor | FunctionKind::DefaultDerivedConstructor => {
            K::DerivedConstructor
        }
        FunctionKind::InstanceMembersInitializer | FunctionKind::StaticMembersInitializer => {
            K::ClassFieldsInitializer
        }
    };
    let mut flags = FunctionFlags::default();
    if info.strict {
        flags = flags | FunctionFlags::STRICT;
    }
    if info.is_generator {
        flags = flags | FunctionFlags::GENERATOR;
    }
    if info.is_async {
        flags = flags | FunctionFlags::ASYNC;
    }
    if info.simple_params {
        flags = flags | FunctionFlags::SIMPLE_PARAMETERS;
    }
    let source = match (info.kind, info.outer_scope) {
        // G12: the default constructor's [[SourceText]] is its class. The span of the function is
        // the class body, and the closure is made in the class scope.
        (
            FunctionKind::DefaultConstructor | FunctionKind::DefaultDerivedConstructor,
            Some(class),
        ) => cx.sa.scope(class).span,
        _ => cx.source_texts.of_function(info),
    };
    let (parameter_count, length) = match params {
        Some(p) => {
            let count = u32::try_from(p.items.len()).unwrap_or(u32::MAX);
            let length = p
                .items
                .iter()
                .take_while(|item| {
                    item.initializer.is_none()
                        && !matches!(
                            item.pattern,
                            oxc_ast::ast::BindingPattern::AssignmentPattern(_)
                        )
                })
                .count();
            (count, u32::try_from(length).unwrap_or(u32::MAX))
        }
        None => (0, 0),
    };
    FunctionMeta {
        kind,
        flags,
        name,
        parent: info.parent.map(|p| ep9_bytecode::FunctionId(p.0)),
        outer_scope: info.outer_scope.map(|s| cx.context_scope(s)),
        source_start: source.start.wrapping_add(cx.base),
        source_end: source.end.wrapping_add(cx.base),
        parameter_count,
        length,
    }
}

/// The `[[SourceText]]` ranges of the methods, accessors and class constructors of a unit
/// (G12), by the start of their function node: the oxc `Function` of a method starts at its
/// parameters, so its own span is not the text. Empty when the unit has no such function
/// (no walk then).
pub(crate) struct SourceTexts {
    /// (function node start, `[[SourceText]]`), sorted by the start.
    at: Vec<(u32, ByteSpan)>,
}

impl SourceTexts {
    fn of(parsed: Parsed<'_>, sa: &ScopeAnalysis) -> Self {
        let needed = sa.functions().iter().any(|f| {
            matches!(
                f.kind,
                FunctionKind::Method
                    | FunctionKind::Getter
                    | FunctionKind::Setter
                    | FunctionKind::ClassConstructor
                    | FunctionKind::DerivedConstructor
            )
        });
        let mut walk = SourceTextWalk {
            source: parsed.source,
            classes: Vec::new(),
            at: Vec::new(),
        };
        if needed {
            walk.visit_program(parsed.program);
        }
        walk.at.sort_unstable_by_key(|&(start, _)| start);
        Self { at: walk.at }
    }

    /// The `[[SourceText]]` range of `info`: the recorded one, else the function node.
    fn of_function(&self, info: &FunctionInfo) -> ByteSpan {
        match self
            .at
            .binary_search_by_key(&info.span.start, |&(start, _)| start)
        {
            Ok(i) => self.at[i].1,
            Err(_) => info.span,
        }
    }
}

/// The walk of [`SourceTexts::of`].
struct SourceTextWalk<'s> {
    source: &'s str,
    /// The spans of the classes around the walk.
    classes: Vec<oxc_span::Span>,
    at: Vec<(u32, ByteSpan)>,
}

impl<'a> Visit<'a> for SourceTextWalk<'_> {
    fn visit_class(&mut self, it: &Class<'a>) {
        self.classes.push(it.span);
        walk::walk_class(self, it);
        self.classes.pop();
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        let text = match (it.kind, self.classes.last()) {
            // ClassTail: the constructor's [[SourceText]] is the class (§15.7.14 step 14).
            (MethodDefinitionKind::Constructor, Some(&class)) => ByteSpan::of(class),
            _ => {
                // ClassElement : static MethodDefinition: the text is the MethodDefinition.
                let mut start = it.decorators.last().map_or(it.span.start, |d| d.span.end);
                if it.r#static {
                    start = after_static(self.source, start);
                }
                ByteSpan {
                    start,
                    end: it.span.end,
                }
            }
        };
        self.at.push((it.value.span.start, text));
        walk::walk_method_definition(self, it);
    }

    fn visit_object_method_property(&mut self, it: &ObjectMethodProperty<'a>) {
        // PropertyDefinition : MethodDefinition: the whole property.
        self.at.push((it.value.span.start, ByteSpan::of(it.span)));
        walk::walk_object_method_property(self, it);
    }
}

/// The offset after the `static` keyword at `i` and the white space, line terminators and
/// comments around it; `i` past leading trivia when no `static` is there.
fn after_static(source: &str, i: u32) -> u32 {
    let mut at = skip_trivia(source, i as usize);
    if source[at..].starts_with("static") {
        at = skip_trivia(source, at + "static".len());
    }
    u32::try_from(at).unwrap_or(i)
}

/// Skip white space, line terminators and comments from byte `i` of `source`. The comments
/// include the Annex B HTML-like ones of script code (B.1.1): `<!--`, and `-->` after a line
/// terminator (in white space or in a `/* */` comment). Module code has neither text here: a
/// module with it does not parse.
fn skip_trivia(source: &str, mut i: usize) -> usize {
    const LINE_TERMINATORS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];
    // A line terminator comes after the last token: `-->` here starts a comment.
    let mut line_start = false;
    loop {
        let rest = &source[i..];
        let single_line = rest
            .strip_prefix("//")
            .or_else(|| rest.strip_prefix("<!--"))
            .or_else(|| rest.strip_prefix("-->").filter(|_| line_start));
        if let Some(comment) = single_line {
            let end = comment.find(LINE_TERMINATORS).unwrap_or(comment.len());
            i += rest.len() - comment.len() + end;
        } else if let Some(comment) = rest.strip_prefix("/*") {
            match comment.find("*/") {
                Some(end) => {
                    line_start |= comment[..end].contains(LINE_TERMINATORS);
                    i += 2 + end + 2;
                }
                None => return i,
            }
        } else {
            match rest.chars().next() {
                Some(c) if c.is_whitespace() || c == '\u{FEFF}' => {
                    line_start |= LINE_TERMINATORS.contains(&c);
                    i += c.len_utf8();
                }
                _ => return i,
            }
        }
    }
}

/// The tables of [`UnitCtx`] and of the loop over the functions. The units of a thread use the same
/// buffers, one after the other (`regopt::Scratch`).
#[derive(Debug)]
pub(crate) struct UnitTables {
    needs_hole: PVec<bool>,
    needs_entry_ctx: Vec<bool>,
    /// Per function: the unit has its code.
    done: Vec<bool>,
}

impl Default for UnitTables {
    fn default() -> Self {
        Self {
            needs_hole: pvec(),
            needs_entry_ctx: Vec::new(),
            done: Vec::new(),
        }
    }
}

impl UnitTables {
    /// The tables of a unit with the analysis `sa`.
    fn fill(&mut self, sa: &ScopeAnalysis) {
        hole_bindings(sa, &mut self.needs_hole);
        entry_contexts(sa, &mut self.needs_entry_ctx);
        self.done.clear();
        self.done.resize(sa.functions().len(), false);
    }

    pub(crate) fn release_pool(&mut self) {
        release_pool(&mut self.needs_hole);
        release_host(&mut self.needs_entry_ctx);
        release_host(&mut self.done);
    }

    #[cfg(test)]
    fn with_room(bytes: usize) -> Self {
        Self {
            needs_hole: Vec::with_capacity_in(bytes, ep9_mem::HugeParseBlocks),
            ..Self::default()
        }
    }

    /// The bytes that the buffers have room for.
    fn capacity(&self) -> usize {
        self.needs_hole.capacity() + self.needs_entry_ctx.capacity() + self.done.capacity()
    }
}

/// Bindings that need a hole store at scope entry (G8).
fn hole_bindings(sa: &ScopeAnalysis, needs: &mut PVec<bool>) {
    let n = sa.bindings().len();
    if needs.capacity() < n {
        *needs = pvec_filled(false, n);
    } else {
        needs.clear();
        needs.resize(n, false);
    }
    for r in sa.references() {
        match r.resolution {
            Resolution::Binding {
                binding,
                hole_check: true,
                ..
            } => needs[binding.index()] = true,
            Resolution::Dynamic {
                fallback: Some(binding),
            } => needs[binding.index()] = true,
            _ => {}
        }
    }
    for (i, b) in sa.bindings().iter().enumerate() {
        let scope = sa.scope(b.scope);
        // A direct eval below the scope can read the binding before its initialization.
        if scope.contains_eval {
            needs[i] = true;
        }
        // `this` of a derived constructor: `super()` checks that it is still the hole.
        if b.kind == BindingKind::This && sa.function(scope.function).kind.is_derived_constructor()
        {
            needs[i] = true;
        }
        if !b.tdz
            || !matches!(
                b.location,
                BindingLocation::Register(_) | BindingLocation::Context { .. }
            )
        {
            needs[i] = false;
        }
    }
}

/// Functions that must save their entry context: a reference reaches more than 0 contexts out
/// of the function while the function has pushed none (G2).
fn entry_contexts(sa: &ScopeAnalysis, needs: &mut Vec<bool>) {
    let depth = sa.depths();
    needs.clear();
    needs.resize(sa.functions().len(), false);
    for r in sa.references() {
        let Resolution::Binding { binding, hops, .. } = r.resolution else {
            continue;
        };
        if hops == 0
            || !matches!(
                sa.binding(binding).location,
                BindingLocation::Context { .. }
            )
        {
            continue;
        }
        let f = sa.function(r.function);
        let entry = f.outer_scope.map_or(0, |s| depth[s.index()]);
        if depth[r.scope.index()] == entry {
            needs[r.function.index()] = true;
        }
    }
}

/// The runtime scope kind of an analysis scope.
fn unit_scope_kind(kind: ScopeKind) -> ep9_bytecode::ScopeKind {
    use ep9_bytecode::ScopeKind as K;
    match kind {
        ScopeKind::Script => K::Script,
        ScopeKind::Module => K::Module,
        ScopeKind::Eval => K::Eval,
        ScopeKind::Function => K::Function,
        ScopeKind::Catch => K::Catch,
        ScopeKind::With => K::With,
        ScopeKind::Class => K::Class,
        ScopeKind::FunctionName
        | ScopeKind::FunctionBody
        | ScopeKind::Block
        | ScopeKind::For
        | ScopeKind::Switch
        | ScopeKind::StaticBlock => K::Block,
    }
}

pub(crate) fn variable_mode(kind: BindingKind) -> VariableMode {
    match kind {
        BindingKind::Let => VariableMode::Let,
        BindingKind::Const
        | BindingKind::Using
        | BindingKind::ClassInner
        | BindingKind::Import
        | BindingKind::PrivateName { .. } => VariableMode::Const,
        BindingKind::Function | BindingKind::BlockFunction => VariableMode::Function,
        BindingKind::Class => VariableMode::Class,
        BindingKind::FunctionName => VariableMode::FunctionName,
        BindingKind::Var
        | BindingKind::Parameter
        | BindingKind::CatchParameter
        | BindingKind::This
        | BindingKind::NewTarget
        | BindingKind::Arguments
        | BindingKind::HomeObject
        | BindingKind::Callee
        | BindingKind::EvalExt => VariableMode::Var,
    }
}

/// One descriptor per analysis scope, in analysis order (G3). A script whose top level needs a
/// context (captured `this`, direct eval) gets the script context descriptor as unit scope 1
/// (kind Function, outer scope 0); every later scope moves up by one, and the children of
/// scope 0 get it as their outer scope. Scope 0 of a script lists the global declarations for
/// `DeclareGlobals` and never has a context. Scope 0 of eval code (kind Eval) is an ordinary
/// scope: its own context (`CreateEvalContext`) when it needs one. The unit has the first `from`
/// scopes already (a fragment, `lazy_unit.rs`).
fn add_scopes(
    unit: &mut UnitBuilder,
    sa: &ScopeAnalysis,
    code: CodeKind,
    from: usize,
) -> Option<ep9_bytecode::ScopeId> {
    let slot = |&b: &BindingId| {
        let b = sa.binding(b);
        (sa.name(b.name), variable_mode(b.kind))
    };
    let root = &sa.scopes()[0];
    let script = code == CodeKind::Script;
    let script_ctx = (script && root.needs_context).then_some(ep9_bytecode::ScopeId(1));
    let shifted = script_ctx.is_some();
    // Exact sizes: one descriptor per analysis scope (plus the script context), and one code
    // per analysis function (`set_function` fills them). Here, not at `UnitBuilder::new`
    // above, so the ADR cites of the lines above keep their line numbers.
    unit.reserve(
        sa.scopes().len() - from + usize::from(shifted),
        sa.functions().len(),
    );
    let strings = (sa.name_count() + sa.name_count() / 2).max(sa.functions().len() * 2);
    if strings > 256 {
        unit.reserve_strings(strings);
    }
    for s in &sa.scopes()[from..] {
        let mut flags = ScopeFlags::default();
        if s.strict {
            flags = flags | ScopeFlags::STRICT;
        }
        if s.sloppy_eval {
            flags = flags | ScopeFlags::CALLS_SLOPPY_EVAL;
        }
        if s.parameter_env {
            flags = flags | ScopeFlags::PARAMETER_ENV;
        }
        let script_top = s.id.0 == 0 && script;
        if s.needs_context && !script_top {
            flags = flags | ScopeFlags::NEEDS_CONTEXT;
        }
        let parent = s.parent.map(|p| match script_ctx {
            Some(ctx) if p.0 == 0 => ctx,
            _ => unit_scope_id(p, shifted),
        });
        let kind = unit_scope_kind(s.kind);
        let id = if script_top {
            // GlobalDeclarationInstantiation reads the declarations from scope 0.
            let globals = s.bindings.iter().filter(|&&b| {
                matches!(
                    sa.binding(b).location,
                    BindingLocation::Global | BindingLocation::GlobalLexical
                )
            });
            unit.add_scope_texts(kind, flags, parent, globals.map(slot))
        } else {
            unit.add_scope_texts(kind, flags, parent, s.context_slots.iter().map(slot))
        };
        debug_assert_eq!(id, unit_scope_id(s.id, shifted));
        if script_top && let Some(ctx) = script_ctx {
            let mut flags = ScopeFlags::NEEDS_CONTEXT;
            if s.strict {
                flags = flags | ScopeFlags::STRICT;
            }
            let id = unit.add_scope_texts(
                ep9_bytecode::ScopeKind::Function,
                flags,
                Some(ep9_bytecode::ScopeId(0)),
                s.context_slots.iter().map(slot),
            );
            debug_assert_eq!(id, ctx);
        }
    }
    script_ctx
}

/// Unit scope id of analysis scope `s` (ids from 1 up move by one when `shifted`).
fn unit_scope_id(s: ScopeId, shifted: bool) -> ep9_bytecode::ScopeId {
    ep9_bytecode::ScopeId(if s.0 == 0 || !shifted { s.0 } else { s.0 + 1 })
}

// ToPropertyKey once for `o[k] op= v` (key_once.rs). Declared here for the reason below.
mod key_once;

// The register optimizer: every FnGen emits through it. Declared here, not with the modules at
// the top, so that the ADR cites of the lines above keep their line numbers.
pub(crate) mod regopt;

// A1 EVAL-LAZY: the lazy unit of eval code (function 0 and stubs). Declared here for
// the reason above.
pub(crate) mod lazy_unit;

// TypeScript (H03): the lowering before the scope pass. Declared here for the reason above.
pub(crate) mod ts;
pub(crate) use lazy_unit::{Lazy, LazyEval, LazyMode};

/// A fresh function builder with the named locals reserved, through the register optimizer
/// unless the mode of the unit is [`regopt::Mode::Plain`] (`regopt.rs`).
pub(crate) fn new_builder(
    cx: &UnitCtx<'_>,
    info: &FunctionInfo,
    meta: FunctionMeta,
) -> regopt::Emitter {
    let scratch = cx.scratch.take().unwrap_or_default();
    let mut b = regopt::Emitter::with_scratch(meta, info.register_count, cx.regopt, scratch);
    b.set_base(cx.base);
    b
}

/// Test only (LDAR-ELIDE): compile `source` once per mode from one scope analysis, and give the
/// named-local count of each function.
#[cfg(test)]
pub(crate) fn compile_modes(
    source: &str,
    opts: SourceOpts,
    modes: &[regopt::Mode],
) -> Result<(Vec<VerifiedUnit>, Vec<u32>), CodegenError> {
    let modes = modes.to_vec();
    with_front_end(source, opts, move |fe| {
        let analysis = crate::scope::analyze(fe)?;
        let named: Vec<u32> = analysis
            .functions()
            .iter()
            .map(|f| f.register_count)
            .collect();
        let units: Result<Vec<_>, _> = modes
            .iter()
            .map(|&m| generate_with(fe, &analysis, CompileOptions::default(), m))
            .collect();
        Ok(units.map(|u| (u, named)))
    })?
}

// ---------------------------------------------------------------------------------------------
// Eval code

/// The completion value binding of eval code: a root binding (`scope/resolve.rs`
/// `declare_synthetic`) that every value-producing statement of the rewritten program stores
/// into (`eval.rs`, the V8 Rewriter model). No JS source can name it.
pub(crate) const EVAL_RESULT: &str = ".result";

/// Compile a Script whose function 0 returns the Script's completion value (ECMA-262
/// ScriptEvaluation, §16.1.6: the value of the script body), not undefined. The test262 host
/// hook of `$262.evalScript` needs it (INTERPRETING.md: evalScript returns that value).
///
/// The completion comes from the eval code rewrite (`eval.rs` E5, `with_script_completion`):
/// value-producing statements store into `.result`, a register of function 0 that never
/// becomes a global binding or a property of the global object. A Script compiled by
/// [`compile_script`] or [`compile`] does not get the rewrite and does not change.
///
/// # Errors
///
/// See [`CodegenError`].
pub fn compile_script_with_completion(
    source: &str,
    strictness: Strictness,
) -> Result<VerifiedUnit, CodegenError> {
    crate::eval::with_script_completion(source, strictness, |fe| {
        let analysis = crate::scope::analyze(fe)?;
        generate(fe, &analysis, CompileOptions::default())
    })
}

impl<'a> FnGen<'a, '_> {
    /// The completion value of function 0 into the accumulator: the root binding `.result`
    /// when the E5 rewrite made one (eval code, a completion Script), else undefined.
    pub(crate) fn load_completion_value(&mut self) {
        let result = self
            .sa
            .scope(ScopeId(0))
            .bindings
            .iter()
            .copied()
            .find(|&b| self.sa.name(self.binding(b).name) == EVAL_RESULT);
        match result {
            Some(b) => self.load_binding_here(b, false),
            None => {
                self.b.lda_undefined();
            }
        }
    }
    /// Function 0 of eval code: ECMA-262 EvalDeclarationInstantiation (§19.2.1.3), the body,
    /// and the completion value (PerformEval steps 29-30).
    ///
    /// ```text
    /// [CreateEvalContext scope0, [n]; PushContext]   the eval scope needs a context
    /// [Ldar <this>; Sta.. this]                      indirect eval: `this` in a context slot
    /// hole stores (G8)
    /// strict:  CreateClosure + store, per hoisted function (local bindings)
    /// sloppy:  CreateClosure; CallRuntime DeclareEvalFunction (name, closure), per function
    ///          CallRuntime DeclareEvalVar (name), per other `var` name
    ///          CallRuntime DeclareEvalAnnexBFunction (name); Star <flag>, per Annex B name
    /// statements
    /// load .result (or LdaUndefined); Return
    /// ```
    ///
    /// Sloppy functions follow the spec order of `functionsToInitialize`: one per name, the
    /// last declaration wins, ordered by that declaration, all before the `var` names (in
    /// declaration order). The VM does the checks of EvalDeclarationInstantiation steps 3-8
    /// in the two runtime functions (P3-EVAL-VM).
    pub(crate) fn gen_eval_program(&mut self, program: &'a Program<'a>) -> Gen {
        let root = ScopeId(0);
        self.scope = root;
        let root_info = self.sa.scope(root);
        if root_info.needs_context {
            let n = root_info.context_slots.len() as u32;
            self.push_context(root, |g| {
                let k = g.b.scope_constant(g.cx.unit_scope(root));
                g.b.create_eval_context(k, n);
            });
        }
        // Indirect eval code has its own `this` (the global this, as the VM's receiver);
        // direct eval code looks the caller's up by name.
        if let Some(t) = self.info.this
            && matches!(self.binding(t).location, BindingLocation::Context { .. })
        {
            self.b.ldar(Register::RECEIVER);
            self.store_binding_init(t);
        }
        self.init_holes(root);
        if root_info.strict {
            self.hoist_functions(root)?;
        } else {
            self.declare_eval_bindings(root)?;
        }
        self.statements(&program.body)?;
        self.load_completion_value();
        self.b.return_();
        Ok(())
    }

    /// The sloppy eval prologue: `DeclareEvalFunction` and `DeclareEvalVar` (ids 27-28), then
    /// `DeclareEvalAnnexBFunction` (ABI 5 id 46) per var binding of an Annex B block function
    /// (B.3.2.3 step ii, after the checks of steps 3-9 and after the bindings of the eval
    /// code's own functions and vars, which step ii.2.g.i skips). Its answer stays in a register
    /// of function 0 ([`FnGen::eval_annex_b`]) until the block function declaration runs.
    fn declare_eval_bindings(&mut self, root: ScopeId) -> Gen {
        let root_info = self.sa.scope(root);
        let arena = self.cx.arena;
        // functionsToInitialize: walk the declarations backwards, keep the first of each name,
        // and put it in front.
        let hoisted = root_info.hoisted_functions.len();
        let mut functions: AVec<'_, (BindingId, crate::scope::FunctionId)> =
            Vec::with_capacity_in(hoisted, arena);
        let mut seen: HashSet<BindingId, RandomState, &Arena> =
            HashSet::with_capacity_and_hasher_in(hoisted, RandomState::new(), arena);
        for &(b, f) in root_info.hoisted_functions.iter().rev() {
            if seen.insert(b) {
                functions.push((b, f));
            }
        }
        functions.reverse();
        // Annex B.3.2.3: the var bindings of the block functions, one per name. A var binding
        // that only Annex B made (the scope pass gives it the block function's span) is not a
        // `var` of the eval code: it gets no DeclareEvalVar.
        let mut annex: AVec<'_, BindingId> = Vec::new_in(arena);
        let mut annex_seen: HashSet<BindingId, RandomState, &Arena> =
            HashSet::with_hasher_in(RandomState::new(), arena);
        let mut annex_only: HashSet<BindingId, RandomState, &Arena> =
            HashSet::with_hasher_in(RandomState::new(), arena);
        for b in self.sa.bindings() {
            let Some(var) = b.annex_b_var else { continue };
            if self.binding(var).scope != root {
                continue;
            }
            if annex_seen.insert(var) {
                annex.push(var);
            }
            if self.binding(var).span == b.span {
                annex_only.insert(var);
            }
        }
        let mut vars: AVec<'_, BindingId> = Vec::new_in(arena);
        vars.extend(
            root_info
                .bindings
                .iter()
                .copied()
                .filter(|&b| self.binding(b).kind == BindingKind::Var && !annex_only.contains(&b)),
        );
        if functions.is_empty() && vars.is_empty() && annex.is_empty() {
            return Ok(());
        }
        self.b.set_statement_position(0);
        for (b, f) in functions {
            let info = self.sa.function(f);
            let span = oxc_span::Span::new(info.span.start, info.span.end);
            if info.is_generator {
                self.check_generator(info.is_async, span)?;
            } else if info.is_async {
                self.async_closure(span)?;
            }
            self.enter(span)?;
            let m = self.mark();
            let args = self.temps(2);
            let k = self.b.function_constant(ep9_bytecode::FunctionId(f.0));
            let s = self.slot(FeedbackSlotKind::CreateClosure);
            self.b.create_closure(k, s, 0);
            self.b.star(args.get(1));
            let name = self.name_const(self.binding(b).name);
            self.b.lda_constant(name).star(args.get(0));
            self.runtime(RuntimeId::DeclareEvalFunction, args);
            self.release(m);
            self.leave();
        }
        for b in vars {
            let m = self.mark();
            let args = self.temps(1);
            let name = self.name_const(self.binding(b).name);
            self.b.lda_constant(name).star(args.get(0));
            self.runtime(RuntimeId::DeclareEvalVar, args);
            self.release(m);
        }
        for var in annex {
            // The flag register lives until the end of function 0.
            let flag = self.temp();
            let m = self.mark();
            let args = self.temps(1);
            let name = self.name_const(self.binding(var).name);
            self.b.lda_constant(name).star(args.get(0));
            self.runtime(RuntimeId::DeclareEvalAnnexBFunction, args);
            self.b.star(flag);
            self.release(m);
            self.eval_annex_b.push((var, flag));
        }
        // For the binary search of `store_annex_b_var` (stmt.rs). The calls above are in the
        // order of `annex`.
        self.eval_annex_b.sort_unstable_by_key(|&(var, _)| var);
        Ok(())
    }
}
