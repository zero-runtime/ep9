//! `ep9_rt`: the ep9 runtime (lane L5; H40, the runtime host contract).
//!
//! Stage 1 (RT-SKEL) builds the skeleton on the public `ep9_vm` API, with 0 lines changed in the
//! engine crates: an event loop with the Node phases, the turn (one callback, then the nextTick
//! list and a microtask checkpoint), the keep table, the timer globals and a module loader for
//! relative and absolute paths. The dev binary is `ep9rt`. The `ep9` binary does not link this
//! crate before the join (stage 6).
//!
//! ```text
//!  Runtime ── Loop (timers, poll, check, close)   loop_/: no ep9_vm type
//!     │          └─ TurnHost::run_task ─► Turn: 1 callback, then the drain (turn.rs)
//!     ├─ keep table K = globalThis[Symbol.for("ep9.rt")]: JS values by u32 id (keep.rs)
//!     └─ Loader: resolve, format, graph; the 3 module hooks of every turn (module/)
//! ```
#![forbid(unsafe_code)]

mod error;
#[allow(dead_code)] // C4 removes this
mod hooks;
#[allow(dead_code)] // C4 removes this
mod loop_;
#[allow(dead_code)] // C4 removes this
mod module;
mod options;

pub use error::RtError;
pub use loop_::{LoopState, RunMode, Waker};
pub use options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};
