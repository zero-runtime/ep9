//! The test files that turn the human fast paths off (`Cx::set_human_fast_paths`), as the modules
//! of 1 test binary that runs with `--test-threads=1`. The switch is process-wide: while 1 isolate
//! has it off, no isolate of the process takes the forwarded call path, so a test of another file
//! that counts hits could fail by chance. `all.rs` has the other files and the reason for the 2
//! binaries; `table.rs` has the test that checks the 2 lists.
#![allow(clippy::duplicate_mod)] // each file says `mod common;`

#[path = "array.rs"]
mod array;
#[path = "array_front.rs"]
mod array_front;
#[path = "async_context.rs"]
mod async_context;
#[path = "async_noawait.rs"]
mod async_noawait;
#[path = "await_fast.rs"]
mod await_fast;
#[path = "charcode_arm.rs"]
mod charcode_arm;
#[path = "collection_fast.rs"]
mod collection_fast;
#[path = "default_constructors.rs"]
mod default_constructors;
#[path = "eval.rs"]
mod eval;
#[path = "fastpath_diff.rs"]
mod fastpath_diff;
#[path = "host_leaf.rs"]
mod host_leaf;
#[path = "host_stop.rs"]
mod host_stop;
#[path = "iter_result.rs"]
mod iter_result;
#[path = "json_parse_fast.rs"]
mod json_parse_fast;
#[path = "json_stringify_fast.rs"]
mod json_stringify_fast;
#[path = "lazy_force.rs"]
mod lazy_force;
#[path = "noelem_scoped.rs"]
mod noelem_scoped;
#[path = "object_refits.rs"]
mod object_refits;
#[path = "promise.rs"]
mod promise;
#[path = "promise_all_fast.rs"]
mod promise_all_fast;
#[path = "promise_cells.rs"]
mod promise_cells;
#[path = "promise_direct.rs"]
mod promise_direct;
#[path = "promise_finally_fast.rs"]
mod promise_finally_fast;
#[path = "promise_jobs.rs"]
mod promise_jobs;
#[path = "promise_resolve_fast.rs"]
mod promise_resolve_fast;
#[path = "regexp_glue.rs"]
mod regexp_glue;
#[path = "regexp_kept.rs"]
mod regexp_kept;
#[path = "regexp_one_call.rs"]
mod regexp_one_call;
#[path = "thenable_job_fast.rs"]
mod thenable_job_fast;
