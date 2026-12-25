//! The ep9 inspector (`docs/plan/08-repo.md` section 2, crate `ep9_inspector`: the CDP server,
//! later the sampling profiler and the heap-snapshot writer).
//!
//! Now it has the debugger's side of the protocol, as plain data: no engine, no thread, no socket and
//! no dependency.
//!
//! ```text
//!            guard: may this request?     ws: frames       agent: methods and events
//!  client --HTTP head--> ep9_rt/src/inspect/server.rs --texts--> agent::Agent --Request, Event--> session::Session
//!                                                                    |  ^                              |
//!                                                                    v  |                              v
//!                                                     agent::Engine (ep9_rt/src/inspect/engine.rs)   Outcome / Refusal
//! ```
//!
//! | Module | What |
//! |---|---|
//! | [`session`] | the state of a debug session: which request and which pause is legal, and its effects |
//! | [`agent`] | the methods and events of the Chrome DevTools Protocol |
//! | [`json`] | a JSON value, its reader and its writer |
//! | [`ws`] | WebSocket frames |
//! | [`guard`] | which HTTP requests get an answer: the security rules |
//!
//! `tools/cdp` (`tools/cdp/README.md`) checks an endpoint against node; `tests/cdp_harness.rs` runs it.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod agent;
pub mod guard;
pub mod json;
pub mod session;
pub mod ws;
