//! The compiler hooks of the runtime's isolates (C2): `ep9_vm` does not link the front end, so
//! eval, `Function()` and run-time scripts reach it through these. A copy of the hooks of
//! `crates/ep9_cli/src/run.rs` (`COMPILER`): the bare engine of `ep9 <file>` and the runtime of `ep9 run` each have one.

use ep9_bytecode::{EvalContext, FragmentUnit, FunctionCtorKind, FunctionRequest};
use ep9_frontend::{
    CodegenError, CompileError, CompileOptions, LazyCompiled, LazyEval, LazyMode, Strictness,
};
use ep9_vm::{
    CompileFailure, CompileResult, CompilerHooks, LazyCompileResult, LazyEvalHooks, LazyUnit,
};

use crate::load::{self, Compile};

pub(crate) static COMPILER: CompilerHooks = CompilerHooks {
    compile_eval: hook_compile_eval,
    compile_function: hook_compile_function,
    compile_script: hook_compile_script,
};

fn hook_compile_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    load::count(Compile::Text);
    ep9_frontend::compile_eval(source, ctx, CompileOptions::default()).map_err(hook_failure)
}

fn hook_compile_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    load::count(Compile::Text);
    ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
        .map_err(hook_failure)
}

/// A text of `Cx::evaluate_script`: in this crate only the debugger evaluates one, for its value.
fn hook_compile_script(source: &str) -> CompileResult {
    load::count(Compile::Text);
    ep9_frontend::compile_script_with_completion(source, Strictness::Sloppy).map_err(hook_failure)
}

/// The lazy hooks of `RuntimeOptions::lazy_eval` (A1 EVAL-LAZY); `None`: every eval and
/// `Function()` unit is eager. A copy of `crates/ep9_cli/src/lazy.rs`.
/// Each hook call that gives a unit is 1 string compile of `--load-stats`: a lazy text, each
/// function compiled alone at its first call, and the whole text compiled again.
pub(crate) fn lazy_hooks(l: LazyEval) -> Option<&'static LazyEvalHooks> {
    static ON: LazyEvalHooks = LazyEvalHooks {
        compile_eval: hook_lazy_eval_auto,
        compile_function: None,
        compile_one: Some(hook_one_function),
        release: Some(ep9_frontend::release_kept),
        thread_stack: Some(ep9_frontend::run_small_jobs_here),
    };
    static FORCE: LazyEvalHooks = LazyEvalHooks {
        compile_eval: hook_lazy_eval_force,
        compile_function: Some(hook_lazy_function_force),
        compile_one: Some(hook_one_function),
        release: Some(ep9_frontend::release_kept),
        thread_stack: Some(ep9_frontend::run_small_jobs_here),
    };
    match l {
        LazyEval::Off => None,
        LazyEval::On => Some(&ON),
        LazyEval::Force => Some(&FORCE),
    }
}

fn lazy_result(r: Result<LazyCompiled, CodegenError>) -> LazyCompileResult {
    r.map(|c| LazyUnit {
        unit: c.unit,
        lazy: c.lazy,
    })
    .map_err(hook_failure)
}

fn hook_lazy_eval_auto(source: &str, ctx: &EvalContext) -> LazyCompileResult {
    load::count(Compile::Text);
    let o = CompileOptions::default();
    let r = ep9_frontend::compile_eval_lazy(source, ctx, o, LazyMode::Auto);
    lazy_result(r)
}

fn hook_lazy_eval_force(source: &str, ctx: &EvalContext) -> LazyCompileResult {
    load::count(Compile::Text);
    let o = CompileOptions::default();
    let r = ep9_frontend::compile_eval_lazy(source, ctx, o, LazyMode::Force);
    lazy_result(r)
}

fn hook_lazy_function_force(kind: FunctionCtorKind, params: &str, body: &str) -> LazyCompileResult {
    load::count(Compile::Text);
    let o = CompileOptions::default();
    let r = ep9_frontend::compile_function_ctor_lazy(kind, params, body, o, LazyMode::Force);
    lazy_result(r)
}

fn hook_one_function(request: &FunctionRequest<'_>) -> Option<FragmentUnit> {
    let unit = ep9_frontend::compile_one(request)?;
    load::count(Compile::Text);
    Some(unit)
}

/// A front-end error as the VM's [`CompileFailure`] (the message without a position).
pub(crate) fn hook_failure(e: CodegenError) -> CompileFailure {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        CodegenError::Compile(CompileError::Range(r)) => CompileFailure::Range(r.message),
        // As for a file. node gives a SyntaxError for an `accessor` field and `import.defer()` too.
        CodegenError::Unsupported(u) => CompileFailure::Syntax(format!(
            "ep9 BytecodeGen v0 does not support {} yet",
            u.feature
        )),
        CodegenError::Limit(m) => CompileFailure::Range(m),
        CodegenError::Internal(m) => CompileFailure::Internal(m),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `release` is set in both tables, and it drops the parse state that a lazy compile kept for
    /// the first call (A2 PREPARSE). The direct eval keeps the text from the recognizer, whose
    /// texts have no such state.
    #[test]
    fn release_drops_the_kept_parse_state() {
        let blanks = " ".repeat(LazyEval::MIN_TEXT);
        let text = format!("function f() {{ eval('') }}{blanks}");
        for l in [LazyEval::On, LazyEval::Force] {
            let h = lazy_hooks(l).expect("lazy hooks");
            let before = ep9_frontend::keep_counts();
            let u = (h.compile_eval)(&text, &EvalContext::default()).expect("compiles");
            assert!(u.lazy, "{l:?}");
            h.release.expect("a release hook")();
            let after = ep9_frontend::keep_counts();
            assert_eq!(after.parked - before.parked, 1, "{l:?}");
            assert_eq!(after.dropped - before.dropped, 1, "{l:?}");
        }
    }
}
