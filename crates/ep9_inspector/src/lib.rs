//! The ep9 inspector (`docs/plan/08-repo.md` section 2, crate `ep9_inspector`: the CDP server,
//! later the sampling profiler and the heap-snapshot writer).
//!
//! Today it holds one module: [`session`], the debug-session model of plan 09 M4 exit 5 (lane
//! L4 item C2-a). It is plain data with no engine hook and no dependency:
//!
//! ```text
//!  CDP client --JSON-RPC--> CDP server (W9, later) --Request--> session::Session --Effect--> engine (C2-b, later)
//!                                   ^                                   ^                         |
//!                                   +--- reply, CDP error <-- Outcome / Refusal      Event <------+
//! ```
//!
//! The scripted CDP harness that checks a CDP endpoint against node is `tools/cdp`
//! (`tools/cdp/README.md`); `tests/cdp_harness.rs` runs it.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod session;
