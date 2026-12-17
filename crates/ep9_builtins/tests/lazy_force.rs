//! A1 EVAL-LAZY: the 9 test files that give their isolates compiler hooks
//! (`common::lazy_default`), once more with the hooks of `LazyEval::Force`.
//!
//! As targets of their own these files run in the mode of `LazyEval::DEFAULT`. Here every eval
//! and `Function()` text with an inner function compiles lazily, and every test must give the
//! same result, whatever the default is. `common` knows this target by its crate name.
//!
//! Release builds only (the CI job `release-tests`): 6 s there, against 7 min in debug. In debug
//! `tests/eval_lazy.rs` and the `import()` tests of `tests/module.rs` run the lazy path.
#![cfg(not(debug_assertions))]
#![allow(clippy::duplicate_mod)] // each file has its own `mod common;`

#[path = "async_fn.rs"]
mod async_fn;
#[path = "async_gen.rs"]
mod async_gen;
#[path = "await_fast.rs"]
mod await_fast;
#[path = "eval.rs"]
mod eval;
#[path = "function_to_string.rs"]
mod function_to_string;
#[path = "module.rs"]
mod module;
#[path = "realm.rs"]
mod realm;
#[path = "realm_r5.rs"]
mod realm_r5;
#[path = "spec_builtins4.rs"]
mod spec_builtins4;
