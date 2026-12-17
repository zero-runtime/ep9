//! `ep9_rt`: the ep9 runtime (lane L5; H40, the runtime host contract).
//!
//! Stage 1 (RT-SKEL) builds the skeleton on the public `ep9_vm` API, with 0 lines changed in the
//! engine crates: an event loop with the Node phases, the turn (one callback, then the nextTick
//! list and a microtask checkpoint), the keep table, the timer globals and a module loader for
//! relative and absolute paths. Stage 2 (RT-PKG) adds package resolution (`oxc_resolver`), the
//! `package.json` type and the CommonJS loader. Stage 3 (RT-NODE-A) adds node's syntax
//! detection, the first `node:*` modules, the lazy globals `process` and `console`, the exit
//! events and node's exit codes (`node/`). The dev binary is `ep9rt`. The `ep9` binary does not
//! link this crate before the join (stage 6).
//!
//! ```text
//!  Runtime ── Loop (timers, poll, check, close)   loop_/: no ep9_vm type
//!     │          └─ TurnHost::run_task ─► Turn: 1 callback, then the drain (turn.rs)
//!     ├─ keep table K = globalThis[Symbol.for("ep9.rt")]: JS values by u32 id (keep.rs)
//!     ├─ Loader: resolve, format, graph; the 3 module hooks of every turn; require (module/)
//!     ├─ node:* modules and the process hooks, made at first use (node/)
//!     └─ net/: TCP on the reactor (listen, accept, read, write); no ep9_vm type
//! ```
#![forbid(unsafe_code)]

mod clone;
mod error;
mod globals;
mod hooks;
mod keep;
mod loop_;
mod module;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "W4-4 (Ep9.serve) implements ByteHandler and calls listen; the net tests do now"
    )
)]
mod net;
mod node;
mod options;
mod runtime;
mod state;
mod turn;
mod web;

pub use error::RtError;
pub use loop_::{LoopState, RunMode, Waker};
pub use options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
pub use runtime::{Runtime, run};
