//! The freshness line of `ep9c` (A1 design sections 3.6 and 4.1): the same build step as `ep9`
//! (`crates/ep9_cli/build_freshness.rs`, included by `#[path]`), so both binaries read the tree
//! the same way. It sets `EP9_FRESHNESS` (`commit <sha> clean | dirty`, or `commit unknown`);
//! `ep9c build` reads it for its warning rule (`src/lib.rs`, `warning`). std only: no
//! build-dependency.

use std::path::Path;

#[path = "../ep9_cli/build_freshness.rs"]
mod build_freshness;

fn main() {
    let dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it");
    let root = Path::new(&dir).join("..").join("..");
    println!("cargo::rerun-if-changed=build.rs");
    let line = build_freshness::line(&root);
    println!("cargo::rustc-env=EP9_FRESHNESS={line}");
}
