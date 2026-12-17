//! Shared helpers of the A1 tests (`cache.rs`, `bunit.rs`, `invalidation.rs`): a cache in a
//! fresh directory, the compile of a request as `ep9` does it, and unit comparison. The tree
//! state and the id text are arguments (a1-design.md section 3.6), so no test depends on the
//! state of the checkout.
#![allow(dead_code)] // each test file uses a part of this module

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use ep9_bytecode::{CompiledUnit, VerifiedUnit, unit_flags};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_unit::cache::{self, Cache, Config, Kind, Request, Tree};

/// The commit of the test id text.
pub const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

/// The id text of a test build at [`COMMIT`] (the hashed form of `build.rs`).
pub fn id_text(rustc: &str) -> String {
    format!(
        "ep9 engine build id v2\ncommit {COMMIT}\ntarget aarch64-apple-darwin\nembedder \nrustc\n\
         rustc {rustc}\n"
    )
}

/// The id text of the default test build.
pub fn default_id_text() -> String {
    id_text("1.99.1")
}

/// A new empty directory under cargo's temp dir for integration tests (never `/tmp`).
pub fn fresh_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "a1-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// The test config of `root`: a clean tree at [`COMMIT`] and the store floor 0, so each
/// file text is stored (a1-design.md section 6).
pub fn config(root: &std::path::Path) -> Config {
    let mut c = Config::new(
        root,
        Tree::Clean {
            commit: COMMIT.into(),
        },
    );
    c.min_len = 0;
    c
}

/// A cache of the default test build in a fresh directory.
pub fn open(name: &str) -> Cache {
    open_in(&fresh_dir(name), &default_id_text())
}

/// A cache of the build with `id_text` under `root`.
pub fn open_in(root: &std::path::Path, id_text: &str) -> Cache {
    cache::open_with_id_text(config(root), id_text).expect("a clean test tree opens")
}

/// The compile of `req` as `ep9` makes it (source embedded, build id 0): `None` for a compile
/// error or a TS request (H3 builds no TS yet).
pub fn compile(req: &Request<'_>) -> Option<VerifiedUnit> {
    if req.flags() & unit_flags::TYPESCRIPT != 0 {
        return None;
    }
    let strictness = if req.flags() & unit_flags::STRICT != 0 {
        Strictness::Strict
    } else {
        Strictness::Sloppy
    };
    let text = req.text();
    match req.kind() {
        Kind::Script => ep9_frontend::compile(
            text,
            SourceOpts::script(strictness),
            CompileOptions::default(),
        ),
        Kind::Module => {
            ep9_frontend::compile(text, SourceOpts::module(), CompileOptions::default())
        }
        Kind::Completion | Kind::CommonJs => {
            ep9_frontend::compile_script_with_completion(text, strictness)
        }
    }
    .ok()
}

/// A sloppy script request of `text`.
pub fn script(text: &str) -> Request<'_> {
    Request::js(Kind::Script, false, text).expect("a valid request")
}

/// `hit` is `compiled` (the build id apart), with the same content hash.
pub fn assert_same_unit(hit: &CompiledUnit, compiled: &CompiledUnit) {
    let mut h = hit.clone();
    h.header.engine_build_id = compiled.header.engine_build_id;
    assert!(
        h == *compiled,
        "the hit unit differs from the compiled unit"
    );
    assert_eq!(hit.content_hash(), compiled.content_hash());
}

/// A text of about `n` bytes that compiles as a script and as a module: a function per line.
pub fn program(seed: u32, n: usize) -> String {
    let mut s = String::new();
    let mut i = 0;
    while s.len() < n {
        s.push_str(&format!(
            "function f{seed}_{i}(a, b) {{ return a * {i} + b - {seed}; }}\n"
        ));
        i += 1;
    }
    s.push_str(&format!("var total{seed} = f{seed}_0(1, 2);\n"));
    s
}

/// A host with this build's versions, target, page size and CPU, and a test build id (so no
/// test depends on `ENGINE_BUILD_ID`).
pub fn test_host() -> ep9_unit::HostInfo {
    let mut h = ep9_unit::HostInfo::current();
    h.engine_build_id = *b"ep9-a1-test-host";
    h
}

/// A bytecode unit of `unit` (compiled from `source`) for `host`, laid out by the tests' own
/// encoder (`tests/common/mod.rs`, not the `aot` writer): the A1 header values, a `bytecode`
/// section with no source inside and `host`'s build id, and a `source` section.
pub fn bytecode_unit(
    unit: &CompiledUnit,
    source: &str,
    host: &ep9_unit::HostInfo,
) -> crate::common::TestUnit {
    let mut header = crate::common::header_for(host, 0);
    header.source_flags = cache::unit_source_flags(&unit.header);
    header.runtime_table_len = 0;
    header.unit_data_slot = 0;
    header.root_shapes = [0; 8];
    header.codegen_flags = [0; 8];
    crate::common::TestUnit {
        header,
        sections: vec![
            (
                ep9_unit::SectionKind::Bytecode,
                cache::stored_unit_bytes(unit, &host.engine_build_id),
            ),
            (ep9_unit::SectionKind::Source, source.as_bytes().to_vec()),
        ],
        extensions: Vec::new(),
    }
}

/// The CompiledUnit bytes of `unit` with its content hash made right after `change`.
pub fn changed_unit_bytes(
    unit: &CompiledUnit,
    build_id: &[u8; 16],
    change: impl Fn(&mut Vec<u8>),
) -> Vec<u8> {
    let mut b = cache::stored_unit_bytes(unit, build_id);
    change(&mut b);
    let h = ep9_bytecode::compute_content_hash(&b);
    let at = ep9_bytecode::header_offsets::CONTENT_HASH;
    b[at..at + 32].copy_from_slice(&h);
    b
}

/// A change of a test unit.
pub type Change = Box<dyn Fn(&mut crate::common::TestUnit)>;

fn ch(f: impl Fn(&mut crate::common::TestUnit) + 'static) -> Change {
    Box::new(f)
}

/// The step-4 changes of row E3 (`bunit.rs`; `crates/ep9_cli/tests/a1.rs`): each one made with the
/// content hash right again.
pub fn step4_changes(host: &ep9_unit::HostInfo) -> Vec<(&'static str, Change)> {
    use ep9_unit::{Contract, SectionKind, cpu, target_abi, target_arch};
    let mut out: Vec<(&'static str, Change)> = Vec::new();
    for c in Contract::ALL {
        if c == Contract::BytecodeAbi {
            continue;
        }
        out.push((
            c.name(),
            ch(move |t| {
                let v = t.header.versions.get(c);
                t.header.versions.set(c, v.wrapping_add(1));
            }),
        ));
    }
    let other_arch = if host.target_arch == target_arch::AARCH64 {
        target_arch::X86_64
    } else {
        target_arch::AARCH64
    };
    let other_abi = if host.target_abi == target_abi::LINUX {
        target_abi::WINDOWS
    } else {
        target_abi::LINUX
    };
    let missing = cpu::DEFINED & !host.cpu_features;
    let missing = if missing == 0 {
        1 << 63
    } else {
        missing.isolate_lowest_one()
    };
    let table = host.runtime_table_len + 1;
    out.push((
        "target_arch",
        ch(move |t| t.header.target_arch = other_arch),
    ));
    out.push(("target_abi", ch(move |t| t.header.target_abi = other_abi)));
    out.push(("cpu_required", ch(move |t| t.header.cpu_required = missing)));
    out.push(("heap_page_log2", ch(|t| t.header.heap_page_log2 += 1)));
    out.push((
        "runtime_table_len",
        ch(move |t| t.header.runtime_table_len = table),
    ));
    out.push(("root_shapes", ch(|t| t.header.root_shapes = *b"another!")));
    out.push((
        "codegen_flags",
        ch(|t| t.header.codegen_flags = *b"codegen2"),
    ));
    out.push(("unit_data_slot", ch(|t| t.header.unit_data_slot = 64)));
    out.push(("incompat_flags", ch(|t| t.header.incompat_flags = 1 << 31)));
    out.push((
        "deps section",
        ch(|t| t.sections.push((SectionKind::Deps, vec![1; 8]))),
    ));
    out.push((
        "extension the native code needs",
        ch(|t| {
            t.extensions
                .push(crate::common::extension(0x1234, true, 3, vec![2; 8]))
        }),
    ));
    out
}
