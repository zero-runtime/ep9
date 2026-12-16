//! The HTTP/1.1 request parser of ep9_http (R40 W4-3): a `Conn` fed the whole input, and again
//! in cuts. ep9's own target (no fuzz code of llhttp or node is copied). Not in FUZZ_SMOKE: CI
//! builds it and replays its seeds (`-runs=0`); it joins FUZZ_SMOKE only after its first clean
//! mutation run (route HTTP-FUZZ-FIRST).
//!
//! ```text
//! input: byte 0 = flags   bit 0: tiny limits (head 256, headers 8, body 512)
//!                         bit 1: the Host rule off
//!        byte 1 = k       k mod 9 cut points
//!        k u16 LE cut offsets (each mod the data length + 1), then the data (too short: no run)
//! crash = a panic, or a break of a check of crates/ep9_http/tests/support/audit.rs:
//!         the cut run gives the transcript of the whole run; an accepted head passes a plain
//!         rescan; each body equals a plain reading of the input; a Reject is 400, 413, 431
//!         or 505 and sticky, a Close is sticky; at most 2 x (data length) + 16 events
//! ```
//!
//! The same checks run on 200,000 seeded inputs in the crate's tests
//! (`crates/ep9_http/tests/mutation.rs`), so a false report shows there first.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../crates/ep9_http/tests/support/audit.rs"]
#[allow(dead_code)]
mod audit;

fuzz_target!(|data: &[u8]| {
    if let Err(e) = audit::check_raw(data) {
        panic!("http_feed: {e}");
    }
});
