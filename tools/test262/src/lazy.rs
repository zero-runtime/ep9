//! The lazy compiler hooks of the test isolates (A1 EVAL-LAZY): `--lazy-eval off|on|force` on
//! `Isolate::set_lazy_eval_hooks`. A copy of the hooks of `crates/ep9_cli/src/lazy.rs`.
//!
//! ```text
//! LazyEval (default LazyEval::DEFAULT)    eval code          Function()
//!   off     no lazy hooks                 eager              eager
//!   on      ON                            lazy, mode Auto    eager
//!                                         (from LazyEval::MIN_TEXT on)
//!   force   FORCE                         lazy, mode Force   lazy, mode Force
//! ```

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CodegenError, CompileOptions, LazyCompiled, LazyEval, LazyMode};
use ep9_vm::{LazyCompileResult, LazyEvalHooks, LazyUnit};

use crate::exec::hook_failure;

/// The hooks of `l`; `None`: every eval and `Function()` unit is eager.
pub(crate) fn hooks(l: LazyEval) -> Option<&'static LazyEvalHooks> {
    match l {
        LazyEval::Off => None,
        LazyEval::On => Some(&ON),
        LazyEval::Force => Some(&FORCE),
    }
}

static ON: LazyEvalHooks = LazyEvalHooks {
    compile_eval: eval_auto,
    compile_function: None,
    release: Some(ep9_frontend::release_kept),
};

static FORCE: LazyEvalHooks = LazyEvalHooks {
    compile_eval: eval_force,
    compile_function: Some(function_force),
    release: Some(ep9_frontend::release_kept),
};

fn lazy_result(r: Result<LazyCompiled, CodegenError>) -> LazyCompileResult {
    r.map(|c| LazyUnit {
        unit: c.unit,
        lazy: c.lazy,
    })
    .map_err(hook_failure)
}

fn eval_auto(source: &str, ctx: &EvalContext) -> LazyCompileResult {
    let o = CompileOptions::default();
    let r = ep9_frontend::compile_eval_lazy(source, ctx, o, LazyMode::Auto);
    lazy_result(r)
}

fn eval_force(source: &str, ctx: &EvalContext) -> LazyCompileResult {
    let o = CompileOptions::default();
    let r = ep9_frontend::compile_eval_lazy(source, ctx, o, LazyMode::Force);
    lazy_result(r)
}

fn function_force(kind: FunctionCtorKind, params: &str, body: &str) -> LazyCompileResult {
    let o = CompileOptions::default();
    let r = ep9_frontend::compile_function_ctor_lazy(kind, params, body, o, LazyMode::Force);
    lazy_result(r)
}
