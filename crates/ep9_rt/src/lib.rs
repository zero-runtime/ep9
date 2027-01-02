//! `ep9_rt`: the ep9 runtime (lane L5; H40, the runtime host contract).
//!
//! Stage 1 (RT-SKEL) builds the skeleton on the public `ep9_vm` API, with 0 lines changed in the
//! engine crates: an event loop with the Node phases, the turn (one callback, then the nextTick
//! list and a microtask checkpoint), the keep table, the timer globals and a module loader for
//! relative and absolute paths. Stage 2 (RT-PKG) adds package resolution (`oxc_resolver`), the
//! `package.json` type and the CommonJS loader. Stage 3 (RT-NODE-A) adds node's syntax
//! detection, the first `node:*` modules, the lazy globals `process` and `console`, the exit
//! events and node's exit codes (`node/`). The join (stage 6) makes the crate a root member: `ep9 run`
//! (`ep9_cli`) and the dev binary `ep9rt` are the 2 binaries with its command line (`cli.rs`).
//!
//! ```text
//!  Runtime ── Loop (timers, poll, check, close)   loop_/: no ep9_vm type
//!     │          └─ TurnHost::run_task ─► Turn: 1 callback, then the drain (turn.rs)
//!     ├─ keep table K = globalThis[Symbol.for("ep9.rt")]: JS values by u32 id (keep.rs)
//!     ├─ Loader: resolve, format, graph; the 3 module hooks of every turn; require (module/)
//!     │        load.rs: the bytecode unit of a module file, if the binary has one; --load-stats
//!     ├─ node:* modules and the process hooks, made at first use (node/)
//!     ├─ flow.rs: a library function that waits for values of the program, as steps in Rust
//!     ├─ port.rs: the queues of the message ports (node/worker_threads.rs); no ep9_vm value
//!     ├─ net/: TCP on the reactor (listen, accept, read, write) and the HTTP/1.1 handler
//!     │        (net/http.rs over the crate ep9_http); no ep9_vm type
//!     ├─ serve.rs: Ep9.serve, the request turn's dispatch and the answers (R40 W4-4)
//!     └─ inspect/: the debugger endpoint of --inspect: std threads, the protocol crate ep9_inspector
//! ```
#![forbid(unsafe_code)]

pub mod cli;
mod clone;
mod error;
mod flow;
mod globals;
mod hooks;
mod inspect;
mod keep;
pub mod load;
mod loop_;
mod module;
mod net;
mod node;
mod options;
mod port;
mod runtime;
mod serve;
mod state;
mod turn;
mod watch;
mod web;

pub use error::RtError;
pub use inspect::InspectOptions;
pub use loop_::{LoopState, RunMode, Waker};
pub use node::TestOptions;
pub use options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
pub use runtime::{Runtime, run, set_snapshot};
