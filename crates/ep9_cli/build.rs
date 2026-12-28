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

#[path = "build_host_units.rs"]
mod build_host_units;

fn main() {
    let dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it");
    let root = Path::new(&dir).join("..").join("..");
    println!("cargo::rerun-if-changed=build.rs");
    let out = std::env::var_os("OUT_DIR").expect("cargo sets it");
    build_host_units::write(&root.join("crates/ep9_rt/src"), Path::new(&out));
    let line = build_freshness::line(&root);
    if target_is("OS", "macos") && target_is("ARCH", "aarch64") {
        // The pointers of the constant data (about 65,000) as chained fixups. The older form, which
        // ld takes for a deployment target below macOS 12, writes each one at the start of the
        // process: it copies all 106 pages of that data, 8 M of the 35 M instructions of `ep9 -e 0`.
        // With the chains, a page is fixed when it is read first (macOS 13 and later; dyld walks
        // the chains at the start before that).
        println!("cargo::rustc-link-arg-bins=-Wl,-fixup_chains");
    }
    if target_is("OS", "linux") && target_is("ENV", "gnu") {
        // The C library first in the list of the needed libraries: the loader looks for each of the
        // 150 functions of the system there before libgcc_s and libm. Measured on linux-arm64:
        // 15,600 of the 2,868,000 instructions of `ep9 -e 0`.
        println!("cargo::rustc-link-lib=dylib=c");
    }
    println!("cargo::rustc-env=EP9_FRESHNESS={line}");
    startup_snapshot(Path::new(&out));
    if std::env::var_os("CARGO_FEATURE_NAPI").is_some() {
        export_napi(&root.join("crates/ep9_napi/exports.txt"), Path::new(&out));
    }
}

/// `startup.snapshot` and the cfg `ep9_snapshot_inside` for `src/snapshot.rs`, if `EP9_SNAPSHOT_FILE`
/// names a file, which `ep9 snapshot build` of the same source wrote. `cargo xtask snapshot`, which runs both
/// builds, sets it: `src/snapshot.rs` says who may, and what a file of another tree can do.
fn startup_snapshot(out: &Path) {
    println!("cargo::rerun-if-env-changed=EP9_SNAPSHOT_FILE");
    println!("cargo::rustc-check-cfg=cfg(ep9_snapshot_inside)");
    let file = std::env::var("EP9_SNAPSHOT_FILE").unwrap_or_default();
    if !file.is_empty() {
        println!("cargo::rerun-if-changed={file}");
        println!("cargo::rustc-cfg=ep9_snapshot_inside");
        std::fs::copy(&file, out.join("startup.snapshot"))
            .unwrap_or_else(|e| panic!("EP9_SNAPSHOT_FILE={file}: {e}"));
    }
}

/// The functions of Node-API in the export table of `ep9`, and no other name: native addons look for them
/// in the program that loads them. The list also keeps the functions: no code of `ep9` calls them.
fn export_napi(list: &Path, out: &Path) {
    println!("cargo::rerun-if-changed={}", list.display());
    let names = std::fs::read_to_string(list).expect("the list of the functions");
    let names: Vec<&str> = names.lines().filter(|n| !n.is_empty()).collect();
    let each = |f: fn(&str) -> String| names.iter().map(|n| f(n)).collect::<String>();
    let (file, text, flag) = if target_is("OS", "macos") {
        let text = each(|n| format!("_{n}\n"));
        ("napi.txt", text, "-Wl,-exported_symbols_list,")
    } else if target_is("OS", "windows") {
        let text = format!("EXPORTS\n{}", each(|n| format!("    {n}\n")));
        ("napi.def", text, "/DEF:")
    } else {
        // The list alone takes no function out of a library: a build with no LTO needs `-u`.
        let wanted = each(|n| format!(",-u,{n}"));
        println!("cargo::rustc-link-arg-bin=ep9=-Wl{wanted}");
        let text = format!("{{\n{}}};\n", each(|n| format!("  {n};\n")));
        ("napi.list", text, "-Wl,--dynamic-list=")
    };
    let file = out.join(file);
    std::fs::write(&file, text).expect("the list for the linker");
    println!("cargo::rustc-link-arg-bin=ep9={flag}{}", file.display());
}

/// Whether `CARGO_CFG_TARGET_<key>` of the target is `value`.
fn target_is(key: &str, value: &str) -> bool {
    std::env::var(format!("CARGO_CFG_TARGET_{key}")).is_ok_and(|v| v == value)
}
