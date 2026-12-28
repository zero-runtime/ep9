//! The JS and TS files of the runtime as bytecode: a build step of `ep9` (`build.rs`).
//!
//! ```text
//!  crates/ep9_rt/src/**/lib/*.js  ─► ep9_frontend, as `ep9_rt::node::run_lib` compiles them
//!     (a strict script with a completion value) ─► the unit with no source inside
//!  crates/ep9_rt/src/**/lib/*.mjs ─► the same, as a module
//!  crates/ep9_rt/src/**/lib/*.ts  ─► ep9_frontend::compile_typescript_script_with_completion
//!     (strict script with completion value; `*.d.ts` excluded)
//!  crates/ep9_rt/src/**/lib/*.mts ─► ep9_frontend::compile_typescript (module; `*.d.mts` excluded)
//!     ─► $OUT_DIR/host_units.bin (little-endian, the files in the order of the paths):
//!        the count of the files: u32
//!        for each file: the length of its text: u32 | the length of its unit: u32
//!        for each file: the kind tag: u8 (0 = JsScript, 1 = JsModule, 2 = TsScript, 3 = TsModule)
//!        the count of raw-source binding digest entries: u32
//!        for each raw-source entry: file index: u32 | binding digest: [u8; 32]
//!        for each file: the unit (no source section when raw text == unit source; with the
//!                       stripped source section when a TS file had types erased)
//!        (all lengths, kinds and hashes stand together, so a start reads only the pages of the
//!         units that it runs)
//!     ─► src/runtime.rs reads it and gives the units to `ep9_rt::load::set_host_units` before a
//!        runtime starts
//! ```
//!
//! `ep9 run` reads these files at each start (`boot.ts`, `entry.mts`, `entry_serve.mts`, and the
//! remaining `node/lib/*.js` / `*.ts` files), and a compile of them was about half of the start of
//! an empty program. The table is only a faster way to the same unit: the runtime takes a unit
//! when its length, kind and SHA-256 are those of the text that it would compile, after the check
//! of the bytes and the verifier, else it compiles the text. The front end of this step is the one
//! of the binary (one build), and it gives equal bytes on every host.

use std::path::{Path, PathBuf};

use ep9_bytecode::TsFlags;
use ep9_frontend::{CompileOptions, Goal, SourceOpts, Strictness};

/// The stack of the compile thread: the main thread of a Windows process has 1 MiB, and a front end
/// with no optimization needs more for a deep file.
const STACK: usize = 64 << 20;

/// Kind tag bytes matching `crates/ep9_cli/src/runtime.rs` (`HostKind`).
const KIND_JS_SCRIPT: u8 = 0;
const KIND_JS_MODULE: u8 = 1;
const KIND_TS_SCRIPT: u8 = 2;
const KIND_TS_MODULE: u8 = 3;

/// One compiled host unit produced at build time.
struct BuiltHostUnit {
    source_len: usize,
    kind: u8,
    raw_hash: Option<[u8; 32]>,
    bytes: Vec<u8>,
}

/// SHA-256 binding a raw TypeScript source text to its serialized `CompiledUnit` bytes.
/// Must match `ep9_rt::load::host_ts_digest`.
fn host_ts_digest(raw: &[u8], unit_bytes: &[u8]) -> [u8; 32] {
    let mut h = ep9_bytecode::sha256::Sha256::new();
    h.update(b"ep9-host-ts-v1\0");
    h.update(&(raw.len() as u64).to_le_bytes());
    h.update(raw);
    h.update(unit_bytes);
    h.finish()
}

/// Writes the units of the JS and TS files below `rt` (`crates/ep9_rt/src`) and their table to
/// `out`. `build_freshness.rs` watches the whole `crates` folder, so no rerun line is needed here.
pub fn write(rt: &Path, out: &Path) {
    let mut files = Vec::new();
    find(rt, &mut files);
    files.sort();
    assert!(
        !files.is_empty(),
        "no lib/*.{{js,mjs,ts,mts}} file below {}: build_host_units.rs looks in the wrong place",
        rt.display()
    );
    let units: Vec<BuiltHostUnit> = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || files.iter().map(|f| unit_of(f)).collect())
        .expect("the compile thread starts")
        .join()
        .expect("each JS/TS file of the runtime compiles");
    let mut table = Vec::new();
    let put = |table: &mut Vec<u8>, n: usize| {
        let n = u32::try_from(n).expect("a file of less than 4 GiB");
        table.extend_from_slice(&n.to_le_bytes());
    };
    put(&mut table, units.len());
    for u in &units {
        put(&mut table, u.source_len);
        put(&mut table, u.bytes.len());
    }
    for u in &units {
        table.push(u.kind);
    }
    let raw_count = units.iter().filter(|u| u.raw_hash.is_some()).count();
    put(&mut table, raw_count);
    for (i, u) in units.iter().enumerate() {
        if let Some(hash) = &u.raw_hash {
            put(&mut table, i);
            table.extend_from_slice(hash);
        }
    }
    for u in &units {
        table.extend_from_slice(&u.bytes);
    }
    std::fs::write(out.join("host_units.bin"), table).expect("a file in OUT_DIR");
}

/// Adds each `lib/*.{js,mjs,ts,mts}` file (excluding `.d.ts` and `.d.mts`) below `dir` to `files`.
fn find(dir: &Path, files: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("a folder entry").path();
        if path.is_dir() {
            find(&path, files);
        } else if dir.ends_with("lib") && is_host_source(&path) {
            files.push(path);
        }
    }
}

/// Whether `path` is a runtime JS or TS source file (not a `.d.ts`/`.d.mts` declaration file).
fn is_host_source(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.ends_with(".d.ts") || name.ends_with(".d.mts") {
        return false;
    }
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("js" | "mjs" | "ts" | "mts")
    )
}

/// Compiles `file` and returns its table metadata and serialized unit.
fn unit_of(file: &Path) -> BuiltHostUnit {
    let source =
        std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    let (kind, unit) = match ext {
        "mjs" => (
            KIND_JS_MODULE,
            ep9_frontend::compile(&source, SourceOpts::module(), CompileOptions::default()),
        ),
        "js" => (
            KIND_JS_SCRIPT,
            ep9_frontend::compile_script_with_completion(&source, Strictness::Strict),
        ),
        "mts" => (
            KIND_TS_MODULE,
            ep9_frontend::compile_typescript(
                &source,
                Goal::Module,
                TsFlags::DEFAULT,
                CompileOptions::default(),
            ),
        ),
        "ts" => (
            KIND_TS_SCRIPT,
            ep9_frontend::compile_typescript_script_with_completion(
                &source,
                Strictness::Strict,
                TsFlags::DEFAULT,
            ),
        ),
        other => panic!(
            "{}: unexpected host lib extension {other:?}",
            file.display()
        ),
    };
    let mut unit = unit
        .unwrap_or_else(|e| panic!("{} does not compile: {e:?}", file.display()))
        .into_inner();
    let keep_stripped = unit.source.as_deref() != Some(source.as_str());
    if !keep_stripped {
        unit.source = None;
    }
    let bytes = unit.to_bytes();
    let raw_hash = keep_stripped.then(|| host_ts_digest(source.as_bytes(), &bytes));
    BuiltHostUnit {
        source_len: source.len(),
        kind,
        raw_hash,
        bytes,
    }
}
