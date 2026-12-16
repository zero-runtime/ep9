// ep9 code (R40 W4-3). The data files keep their own source and licence lines: see
// crates/ep9_http/README.md.

//! The vector files of `tests/data` (plan section 6): each case in 3 modes (whole, every cut,
//! byte by byte) must give exactly its `@want` list. The files are embedded with
//! `include_str!`, so no file is read at run time.

mod support;

use support::vecfile::check_file;

/// The request cases of node's `test/parallel/test-http-parser.js` (the first vector file).
#[test]
fn node_parser() {
    check_file(
        "node-parser.vec",
        include_str!("data/node-parser.vec"),
        true,
    );
}

/// The server-side refusal tests of node's `test/parallel`.
#[test]
fn node_reject() {
    check_file(
        "node-reject.vec",
        include_str!("data/node-reject.vec"),
        true,
    );
}

/// ep9's own edge cases: each rule F1 to F21 of the crate doc.
#[test]
fn ep9_extra() {
    check_file("ep9-extra.vec", include_str!("data/ep9-extra.vec"), false);
}
