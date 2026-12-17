//! The compiler hooks of the runtime's isolates (C2): `ep9_vm` does not link the front end, so
//! eval, `Function()` and run-time scripts reach it through these. A copy of the hooks of
//! `crates/ep9_cli/src/run.rs` (`COMPILER`): the bare engine of `ep9 <file>` and the runtime of `ep9 run` each have one.

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CodegenError, CompileError, CompileOptions, SourceOpts, Strictness};
use ep9_vm::{CompileFailure, CompileResult, CompilerHooks};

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

fn hook_compile_script(source: &str) -> CompileResult {
    load::count(Compile::Text);
    let opts = SourceOpts::script(Strictness::Sloppy);
    ep9_frontend::compile(source, opts, CompileOptions::default()).map_err(hook_failure)
}

/// A front-end error as the VM's [`CompileFailure`] (the message without a position).
pub(crate) fn hook_failure(e: CodegenError) -> CompileFailure {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        CodegenError::Compile(CompileError::Range(r)) => CompileFailure::Range(r.message),
        CodegenError::Unsupported(u) => CompileFailure::Unsupported(u.feature.to_string()),
        CodegenError::Limit(m) => CompileFailure::Range(m),
        CodegenError::Internal(m) => CompileFailure::Internal(m),
    }
}
