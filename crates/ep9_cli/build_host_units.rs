//! The JS files of the runtime as bytecode: a build step of `ep9` (`build.rs`).
//!
//! ```text
//!  crates/ep9_rt/src/**/lib/*.js ─► ep9_frontend, as `ep9_rt::node::run_lib` compiles them
//!     (a strict script with a completion value) ─► the unit with no source inside
//!  crates/ep9_rt/src/**/lib/*.mjs ─► the same, as a module (the entry wrapper of `ep9_rt::module`)
//!     ─► $OUT_DIR/host_units.bin (little-endian, the files in the order of the paths):
//!        the count of the files: u32
//!        for each file: the length of its text: u32 | the length of its unit: u32
//!        for each file: the unit
//!        (all lengths stand together, so a start reads only the pages of the units that it runs)
//!     ─► src/runtime.rs reads it and gives the units to `ep9_rt::load::set_host_units` before a
//!        runtime starts
//! ```
//!
//! `ep9 run` reads these files at each start (`node:events`, `node:process`, the fetch classes, ..),
//! and a compile of them was about half of the start of an empty program. The table is only a
//! faster way to the same unit: the runtime takes a unit when its length and its SHA-256 are those
//! of the text that it would compile, after the check of the bytes and the verifier, else it
//! compiles the text. The front end of this step is the one of the binary (one build), and it gives
//! equal bytes on every host.

use std::path::{Path, PathBuf};

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};

/// The stack of the compile thread: the main thread of a Windows process has 1 MiB, and a front end
/// with no optimization needs more for a deep file.
const STACK: usize = 64 << 20;

/// Writes the units of the JS files below `rt` (`crates/ep9_rt/src`) and their table to `out`.
/// `build_freshness.rs` watches the whole `crates` folder, so no rerun line is needed here.
pub fn write(rt: &Path, out: &Path) {
    let mut files = Vec::new();
    find(rt, &mut files);
    files.sort();
    assert!(
        !files.is_empty(),
        "no lib/*.js file below {}: build_host_units.rs looks in the wrong place",
        rt.display()
    );
    let units: Vec<(usize, Vec<u8>)> = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || files.iter().map(|f| unit_of(f)).collect())
        .expect("the compile thread starts")
        .join()
        .expect("each JS file of the runtime compiles");
    let mut table = Vec::new();
    let mut put = |n: usize| {
        let n = u32::try_from(n).expect("a file of less than 4 GiB");
        table.extend_from_slice(&n.to_le_bytes());
    };
    put(units.len());
    for (source_len, unit) in &units {
        put(*source_len);
        put(unit.len());
    }
    for (_, unit) in &units {
        table.extend_from_slice(unit);
    }
    std::fs::write(out.join("host_units.bin"), table).expect("a file in OUT_DIR");
}

/// Adds each `lib/*.js` and `lib/*.mjs` file below `dir` to `files`.
fn find(dir: &Path, files: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("a folder entry").path();
        if path.is_dir() {
            find(&path, files);
        } else if path.extension().is_some_and(|e| e == "js" || e == "mjs") && dir.ends_with("lib")
        {
            files.push(path);
        }
    }
}

/// The length of the text of `file`, and its unit with no source inside.
fn unit_of(file: &Path) -> (usize, Vec<u8>) {
    let source =
        std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    let unit = if file.extension().is_some_and(|e| e == "mjs") {
        ep9_frontend::compile(&source, SourceOpts::module(), CompileOptions::default())
    } else {
        ep9_frontend::compile_script_with_completion(&source, Strictness::Strict)
    };
    let mut unit = unit
        .unwrap_or_else(|e| panic!("{} does not compile: {e:?}", file.display()))
        .into_inner();
    unit.source = None;
    (source.len(), unit.to_bytes())
}
