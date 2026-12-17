//! The test files that turn the human fast paths off (`Cx::set_human_fast_paths`), as the modules
//! of 1 test binary that runs with `--test-threads=1`. The switch is process-wide: while 1 isolate
//! has it off, no isolate of the process takes the forwarded call path, so a test of another file
//! that counts hits could fail by chance. `all.rs` has the other files and the reason for the 2
//! binaries; `table.rs` has the test that checks the 2 lists.
#![allow(clippy::duplicate_mod)] // each file says `mod common;`

#[path = "array.rs"]
mod array;
#[path = "await_fast.rs"]
mod await_fast;
#[path = "charcode_arm.rs"]
mod charcode_arm;
#[path = "eval.rs"]
mod eval;
#[path = "fastpath_diff.rs"]
mod fastpath_diff;
#[path = "json_parse_fast.rs"]
mod json_parse_fast;
#[path = "promise.rs"]
mod promise;
#[path = "regexp_glue.rs"]
mod regexp_glue;
