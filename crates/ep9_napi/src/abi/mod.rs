//! The functions of Node-API version 10, as C code calls them. `exports.txt` has their names; a test keeps
//! the two equal. Each file has the functions of one part of node's headers; the body of each follows
//! `js_native_api_v8.cc` or `node_api.cc` of node v24.22.1: the same checks in the same order.
//!
//! # Safety
//!
//! This is the contract of every function here, the one of the C API:
//!
//! - `env`, a `napi_value`, a `napi_ref`, a scope, a deferred, a callback info and the like can be any
//!   number: ep9 looks each one up and reads nothing through it.
//! - A pointer to a result is NULL or valid for one write; a pointer to an input (a text, a list, a
//!   descriptor) is NULL or valid for reads of the length that comes with it. An address that is neither
//!   cannot be told from a good one, here as in node.
//! - A function pointer is NULL or a C function of the type that the header gives.
//!
//! No function here calls another one, and none unwinds: the release build aborts at a panic, and a panic
//! that would leave an `extern "C"` function aborts in every build.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]
#![allow(clippy::missing_safety_doc)] // The contract above is the one of all.

pub(crate) mod buffers;
mod errors;
pub(crate) mod functions;
pub(crate) mod life;
pub(crate) mod numbers;
pub(crate) mod objects;
mod promises;
mod runtime;
pub(crate) mod strings;
mod threads;
mod values;
