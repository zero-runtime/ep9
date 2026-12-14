//! The freshness line of `ep9 --version` (route P0-BUILDID; M6-ORCH-148, -150): the commit the
//! binary was built from and whether the engine paths had uncommitted changes, so a bench tool
//! can name the binary it measured, not the checkout it runs in. It sets `EP9_FRESHNESS` for
//! `src/main.rs`:
//!
//! ```text
//! commit <git rev-parse HEAD> clean    no change in ENGINE_PATHS (git status, untracked too)
//!                                      and each fork checkout is its pin plus its patches
//! commit <git rev-parse HEAD> dirty    a change in ENGINE_PATHS, or a fork checkout that is
//!                                      not its pin plus its patches (or cannot be checked)
//! commit unknown                       no git, or not a checkout
//! ```
//!
//! The step is `build_freshness.rs` (ENGINE_PATHS, the fork check, the rerun lines), one file
//! that `crates/ep9c/build.rs` includes too (A1 design section 3.6), so both binaries read the
//! tree the same way.

use std::path::Path;

#[path = "build_freshness.rs"]
mod build_freshness;

fn main() {
    let dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it");
    let root = Path::new(&dir).join("..").join("..");
    println!("cargo::rerun-if-changed=build.rs");
    let line = build_freshness::line(&root);
    println!("cargo::rustc-env=EP9_FRESHNESS={line}");
}
