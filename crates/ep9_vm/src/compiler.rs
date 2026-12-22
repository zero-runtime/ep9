//! The compiler hook (C2): ep9_vm has no edge to ep9_frontend (guard 12 checks that the ep9
//! binary links the front end, and that ep9_vm does not), so the VM reaches the compiler
//! through function pointers that the embedder passes in [`IsolateConfig::compiler`].
//!
//! ```text
//! embedder (ep9_cli run.rs, ep9_test262 exec.rs)       ep9_vm
//!   static HOOKS: CompilerHooks { .. } ---------------> IsolateConfig::compiler
//!     compile_eval      -> ep9_frontend::compile_eval        PerformEval (P3-EVAL-VM)
//!     compile_function  -> ep9_frontend::compile_function_ctor  CreateDynamicFunction (P3-FNCTOR)
//!     compile_script    -> ep9_frontend::compile (sloppy Script)  script entry (ABI script.rs)
//! ```
//!
//! The callers (P3-EVAL-VM): direct eval (`interp/slow/eval.rs`), the global `eval`, `Function`
//! and `GeneratorFunction` (`natives.rs`, `generator.rs`) and `Cx::evaluate_script`, all through
//! `abi/script.rs`. No hooks: they throw an `EvalError` ("code generation from strings is not
//! available"). A [`CompileFailure::Unsupported`] result throws the v0 not-implemented `Error`
//! (`"unsupported: <construct>"`), never a `SyntaxError`. A `compile_function` unit is eval code
//! whose function 0 returns the new closure (no context, `this` = the global this). A hook is a
//! function of its inputs: the eval cache (`eval_cache.rs`) loads a copy for the same input.
//!
//! [`IsolateConfig::compiler`]: crate::IsolateConfig::compiler

use ep9_bytecode::{EvalContext, FragmentUnit, FunctionCtorKind, FunctionRequest, VerifiedUnit};

/// Why a compiler hook gave no unit. The VM turns it into the thrown error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompileFailure {
    /// An early error: the VM throws a `SyntaxError` with this message.
    Syntax(String),
    /// A compile-time limit (depth, registers, code size): the VM throws a `RangeError` with
    /// this message.
    Range(String),
    /// The compiler does not build this construct yet (BytecodeGen v0 `Unsupported`); the text
    /// names the construct.
    Unsupported(String),
    /// A compiler bug (the builder or the verifier rejected its output).
    Internal(String),
}

/// The result of a compiler hook.
pub type CompileResult = Result<VerifiedUnit, CompileFailure>;

/// Compiler entry points for code made at run time (C2). Every unit a hook returns is
/// verified; the VM loads it like a script unit.
#[derive(Clone, Copy, Debug)]
pub struct CompilerHooks {
    /// Eval code (PerformEval, ECMA-262 §19.2.1.1): `source` for the caller that `ctx`
    /// describes (strictness, direct or indirect, what `new.target`, `super` and `#x` may
    /// name).
    pub compile_eval: fn(source: &str, ctx: &EvalContext) -> CompileResult,
    /// The `Function` constructor family (CreateDynamicFunction, §20.2.1.1.1): a function of
    /// `kind` from the parameter text `params` (the arguments joined with `,`) and `body`.
    pub compile_function: fn(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult,
    /// A sloppy-mode Script from source text (an embedder or `$262.evalScript` entry).
    pub compile_script: fn(source: &str) -> CompileResult,
}

/// A unit from a lazy compiler hook ([`LazyEvalHooks`], A1 EVAL-LAZY).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LazyUnit {
    /// The unit. With `lazy`, its functions other than 0 can be stubs that the VM never runs:
    /// at the first call of a closure of one, the VM compiles that function alone
    /// ([`LazyEvalHooks::compile_one`]) or the same input with the eager hook
    /// ([`CompilerHooks`]), and runs the function of that unit.
    pub unit: VerifiedUnit,
    /// The unit has stubs.
    pub lazy: bool,
}

/// The result of a lazy compiler hook.
pub type LazyCompileResult = Result<LazyUnit, CompileFailure>;

/// The lazy compiler hooks of an isolate (A1 EVAL-LAZY):
/// [`Isolate::set_lazy_eval_hooks`](crate::Isolate::set_lazy_eval_hooks). Each takes the
/// inputs of its [`CompilerHooks`] twin and gives the same early errors. The VM has no default
/// for them: a host that wants the engine default sets the hooks of
/// `ep9_frontend::LazyEval::DEFAULT`, as `ep9`, `ep9_rt` and the test262 runner do.
#[derive(Clone, Copy, Debug)]
pub struct LazyEvalHooks {
    /// Eval code: the twin of [`CompilerHooks::compile_eval`].
    pub compile_eval: fn(source: &str, ctx: &EvalContext) -> LazyCompileResult,
    /// The `Function` constructor family: the twin of [`CompilerHooks::compile_function`].
    /// `None`: `Function()` takes the eager hook.
    pub compile_function:
        Option<fn(kind: FunctionCtorKind, params: &str, body: &str) -> LazyCompileResult>,
    /// Compiles one stub of a lazy eval unit, or of a unit that this hook made, at its first call
    /// (the rules Q1-Q4 of `ep9_bytecode`, `function_request.rs`). `None` as the answer: the VM
    /// compiles the whole text with the eager hook. `None` here: it always does. Never asked for
    /// a unit of `compile_function`.
    pub compile_one: Option<fn(request: &FunctionRequest<'_>) -> Option<FragmentUnit>>,
    /// Drops what the host keeps of the last lazy compile for the first call (for
    /// `ep9_frontend`: `release_kept`). Runs on the isolate's thread after the marking of each
    /// collection, minor and major, and when these hooks end (other hooks, or the isolate
    /// ends). It must not wait, panic or use the isolate. `None`: the host keeps nothing.
    pub release: Option<fn()>,
    /// Gets the lowest address of the stack of the isolate's thread when the hooks are set, on
    /// that thread. The compiler can then compile there what needs little stack, with no switch
    /// to a thread of its own (for `ep9_frontend`: `run_small_jobs_here`). `None`: it is not told.
    pub thread_stack: Option<fn(low: usize)>,
}
