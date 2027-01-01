//! Node-API version 10 for ep9: addons in C, C++ and Rust that were built for node.
//!
//! ```text
//!  addon (.node)                    ep9
//!  napi_xxx(env, ...) ────────────► abi/*.rs        the functions of the C API, exported by the program
//!        ▲                          env.rs          napi_env, the state of a runtime, napi_value
//!        │ callback(env, info)      call.rs         the borders in both directions
//!        └────────────────────────  refs.rs         references, wraps, finalizers
//!                                   life.rs         the end of a runtime
//!                                   threads.rs      thread-safe functions, async work
//!  dlopen ◄───────────────────────  loader.rs       libraries and their entry points
//!                                   seam.rs         what ep9_rt uses
//! ```
//!
//! | Rule | How |
//! |---|---|
//! | No Value, `Local` or address of a cell is in Rust memory | ids of `ep9_vm` roots (`GlobalId`, `WeakId`), indices of its handle stack |
//! | A wrong pointer of an addon gives a status | every env, handle and id is looked up before use (`env.rs`, `slab.rs`) |
//! | No code of an addon runs inside a GC | `refs.rs`: a list, then a turn of the loop |
//! | No panic crosses the C border | `extern "C"` functions abort at a panic; the files of `abi` deny the calls that can; what leaves an addon ends the process (`call::guarded`) |
//! | Nothing runs before the first `dlopen` | no constructor, no table of pointers, state made by [`seam::load`] |
//!
//! `exports.txt` is the list of the functions; `ep9_cli` gives it to the linker.

mod abi;
mod call;
mod env;
mod fail;
mod fp;
mod life;
mod loader;
mod refs;
mod seam;
mod slab;
mod text;
mod threads;
mod types;

#[cfg(test)]
mod tests;

pub use seam::{
    Host, LoadError, Permit, Request, Resource, after_turn, drain, end, finish_works, gone, load,
};
pub use threads::{Job, again, closed, next_job, run};
