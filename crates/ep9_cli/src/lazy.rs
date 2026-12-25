//! The lazy compiler hooks of the CLI's isolates (A1 EVAL-LAZY): the lazy entries of
//! `ep9_frontend` behind `Isolate::set_lazy_eval_hooks`.
//!
//! ```text
//! LazyEval (--lazy-eval; default LazyEval::DEFAULT)      eval code              Function()
//!   off     no lazy hooks                                eager                  eager
//!   on      ON                                           lazy, mode Auto        eager
//!                                                        (from LazyEval::MIN_TEXT on)
//!   force   FORCE                                        lazy, mode Force       lazy, mode Force
//! ```
//!
//! `run.rs` sets them for `ep9 <file>`; `reprl.rs` wraps each one, so that an internal error or
//! a difference between the lazy and the eager unit ends the fuzz child.
//!
//! Both modes compile one function of eval code at its first call (`compile_one`), or the whole
//! text again with the eager hook.
//!
//! Each hook call that gives a unit is 1 string compile of `--load-stats`, as in `units.rs`
//! (`COMPILER`): a lazy text, each function compiled alone, and the whole text again.

use ep9_bytecode::{EvalContext, FragmentUnit, FunctionCtorKind, FunctionRequest};
use ep9_frontend::{CodegenError, CompileOptions, LazyCompiled, LazyEval, LazyMode};
use ep9_rt::load::{self, Compile};
use ep9_vm::{LazyCompileResult, LazyEvalHooks, LazyUnit};

use crate::run::hook_failure;

/// The settings of an isolate that `--lazy-eval` and `--debug-stress` give.
pub(crate) fn set_up(isolate: &mut ep9_vm::Isolate, opts: &crate::args::Options) {
    isolate.set_lazy_eval_hooks(hooks(opts.lazy_eval));
    if opts.debug_stress {
        isolate.debug_stress();
    }
}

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
    compile_one: Some(one_function),
    release: Some(ep9_frontend::release_kept),
    thread_stack: Some(ep9_frontend::run_small_jobs_here),
};

static FORCE: LazyEvalHooks = LazyEvalHooks {
    compile_eval: eval_force,
    compile_function: Some(function_force),
    compile_one: Some(one_function),
    release: Some(ep9_frontend::release_kept),
    thread_stack: Some(ep9_frontend::run_small_jobs_here),
};

fn lazy_result(r: Result<LazyCompiled, CodegenError>) -> LazyCompileResult {
    r.map(|c| LazyUnit {
        unit: c.unit,
        lazy: c.lazy,
    })
    .map_err(hook_failure)
}

pub(crate) fn eval_auto(source: &str, ctx: &EvalContext) -> LazyCompileResult {
    load::count(Compile::Text);
    let o = CompileOptions::default();
    lazy_result(ep9_frontend::compile_eval_lazy(
        source,
        ctx,
        o,
        LazyMode::Auto,
    ))
}

pub(crate) fn eval_force(source: &str, ctx: &EvalContext) -> LazyCompileResult {
    load::count(Compile::Text);
    let o = CompileOptions::default();
    lazy_result(ep9_frontend::compile_eval_lazy(
        source,
        ctx,
        o,
        LazyMode::Force,
    ))
}

pub(crate) fn function_force(
    kind: FunctionCtorKind,
    params: &str,
    body: &str,
) -> LazyCompileResult {
    load::count(Compile::Text);
    let o = CompileOptions::default();
    let r = ep9_frontend::compile_function_ctor_lazy(kind, params, body, o, LazyMode::Force);
    lazy_result(r)
}

/// One function of a lazy eval unit, at its first call.
pub(crate) fn one_function(request: &FunctionRequest<'_>) -> Option<FragmentUnit> {
    let unit = ep9_frontend::compile_one(request)?;
    load::count(Compile::Text);
    Some(unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each value has the hooks of its modes (`LazyEval::eval_mode`, `function_mode`), and the
    /// hooks give a lazy unit for a text with an inner function. `on` keeps a text eager whose top
    /// level calls and that the recognizer does not take (mode Auto); `force` does not.
    #[test]
    fn each_value_has_the_hooks_of_its_modes() {
        let ctx = EvalContext::default();
        for l in LazyEval::ALL {
            let h = hooks(l);
            assert_eq!(h.is_some(), l.eval_mode().is_some(), "{l:?}");
            let f = h.and_then(|h| h.compile_function);
            assert_eq!(f.is_some(), l.function_mode().is_some(), "{l:?}");
            let Some(h) = h else { continue };
            let lazy = |s: &str| {
                let long = format!("{s}{}", " ".repeat(LazyEval::MIN_TEXT));
                (h.compile_eval)(&long, &ctx).expect(s).lazy
            };
            assert!(lazy("function f() { return 1 }"), "{l:?}");
            assert!(!lazy("1 + 2"), "{l:?}");
            assert!(lazy("function f() { return 1 } f()"), "{l:?}");
            assert_eq!(
                lazy("function f() { eval('') } f()"),
                l.eval_mode() == Some(LazyMode::Force),
                "{l:?}"
            );
            if let Some(f) = f {
                let u = f(FunctionCtorKind::Normal, "a", "return a").expect("compiles");
                assert!(u.lazy, "{l:?}");
            }
        }
    }

    /// `release` is set in both tables, and it drops the parse state that a lazy compile kept for
    /// the first call (A2 PREPARSE). The direct eval keeps the text from the recognizer, whose
    /// texts have no such state.
    #[test]
    fn release_drops_the_kept_parse_state() {
        let blanks = " ".repeat(LazyEval::MIN_TEXT);
        let text = format!("function f() {{ eval('') }}{blanks}");
        for l in [LazyEval::On, LazyEval::Force] {
            let h = hooks(l).expect("lazy hooks");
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
