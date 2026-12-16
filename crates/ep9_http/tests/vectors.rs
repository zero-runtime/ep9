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

/// The request cases of llhttp v9.4.4 `test/request/connection.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_connection() {
    check_file(
        "llhttp-connection.vec",
        include_str!("data/llhttp-connection.vec"),
        true,
    );
}

/// The request cases of llhttp v9.4.4 `test/request/content-length.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_content_length() {
    check_file(
        "llhttp-content-length.vec",
        include_str!("data/llhttp-content-length.vec"),
        true,
    );
}

/// The request cases of llhttp v9.4.4 `test/request/invalid.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_invalid() {
    check_file(
        "llhttp-invalid.vec",
        include_str!("data/llhttp-invalid.vec"),
        true,
    );
}

/// The request cases of llhttp v9.4.4 `test/request/lenient-header-value-relaxed.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_lenient_header_value_relaxed() {
    check_file(
        "llhttp-lenient-header-value-relaxed.vec",
        include_str!("data/llhttp-lenient-header-value-relaxed.vec"),
        true,
    );
}

/// The request cases of llhttp v9.4.4 `test/request/lenient-headers.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_lenient_headers() {
    check_file(
        "llhttp-lenient-headers.vec",
        include_str!("data/llhttp-lenient-headers.vec"),
        true,
    );
}

/// The request cases of llhttp v9.4.4 `test/request/method.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_method() {
    check_file(
        "llhttp-method.vec",
        include_str!("data/llhttp-method.vec"),
        true,
    );
}

/// The request cases of llhttp v9.4.4 `test/request/pipelining.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_pipelining() {
    check_file(
        "llhttp-pipelining.vec",
        include_str!("data/llhttp-pipelining.vec"),
        true,
    );
}

/// The request cases of llhttp v9.4.4 `test/request/sample.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_sample() {
    check_file(
        "llhttp-sample.vec",
        include_str!("data/llhttp-sample.vec"),
        true,
    );
}

/// The request cases of llhttp v9.4.4 `test/request/transfer-encoding.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_transfer_encoding() {
    check_file(
        "llhttp-transfer-encoding.vec",
        include_str!("data/llhttp-transfer-encoding.vec"),
        true,
    );
}

/// The request cases of llhttp v9.4.4 `test/request/uri.md` (made by
/// `data/port-llhttp.py`).
#[test]
fn llhttp_uri() {
    check_file("llhttp-uri.vec", include_str!("data/llhttp-uri.vec"), true);
}
