//! The arenas of the parses are blocks of the pool of the process (`buffers.rs`, `ep9_mem`, H41). One test in a
//! process of its own, because it reads the numbers of the pool and sets its limits.
//!
//! A build with debug assertions keeps no freed block, nor does one with the feature `check` of `ep9_mem`.

use ep9_bytecode::EvalContext;
use ep9_frontend::{CompileOptions, SourceOpts, compile, compile_eval};
use ep9_mem::{Blocks, Huge, Limits, Source, set_limits, stats, trim};

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;
/// What a compile thread keeps of its small jobs: one `Kept` slab (up to 2 MiB on the worker)
/// plus the 64 KiB first chunk of `COMPILE_ARENA` on at most two threads (`buffers.rs`).
const KEPT: usize = 2 * MIB;
const COMPILE_ARENA_KEPT: usize = 2 * 64 * KIB;

fn library(bytes: usize) -> String {
    let mut text = String::from("(function () { var lib = {};\n");
    for i in 0.. {
        if text.len() >= bytes {
            break;
        }
        text.push_str(&format!(
            "lib.f{i} = function (a, b) {{ var c = a * {i} + b; return eval('c') + /[a-z]{{{i}}}/.test(b); }};\n"
        ));
    }
    text + "return lib; })()"
}

fn units(text: &str) -> [Vec<u8>; 2] {
    let options = CompileOptions::default();
    let eval = compile_eval(text, &EvalContext::default(), options).expect("eval code");
    let module = compile(text, SourceOpts::module(), options).expect("a module");
    [eval.to_bytes(), module.to_bytes()]
}

#[test]
fn a_compile_gives_its_blocks_back() {
    drop(Vec::<u8, _>::with_capacity_in(MIB, Blocks));
    let keeps = trim(0) > 0;
    assert!(!(keeps && cfg!(debug_assertions)));
    // The second one has huge pages and a block above the keep limit. The blocks of the last one stay warm.
    let texts = [100, 600 << 10, 70 << 10].map(library);
    let want = texts.each_ref().map(|text| units(text));
    let limits = [
        Limits::default(),
        // Each text takes other blocks than the one before: none stay, or all.
        Limits {
            keep_bytes: 0,
            ..Limits::default()
        },
        Limits {
            keep_bytes: usize::MAX,
            huge: Huge::Never,
            ..Limits::default()
        },
        // The blocks of the allocator of the host.
        Limits {
            source: Source::Host,
            ..Limits::default()
        },
        // A parse needs more than the host allows: it has no error for that, so the rest is in malloc.
        Limits {
            keep_bytes: 0,
            max_bytes: 3 * MIB,
            ..Limits::default()
        },
        Limits {
            keep_bytes: 0,
            max_bytes: 0,
            ..Limits::default()
        },
    ];
    for limits in limits {
        set_limits(limits);
        for _ in 0..2 {
            for (text, want) in texts.iter().zip(&want) {
                assert!(units(text) == *want);
                let now = stats();
                let slabs = now.kept_slabs * (64 * KIB);
                assert_eq!(now.kept_in_use, 0, "{now:?}");
                assert!(slabs <= KEPT, "{now:?}");
                assert!(
                    now.in_use.saturating_sub(slabs) <= COMPILE_ARENA_KEPT,
                    "{now:?}"
                );
                assert!(now.free_warm <= limits.keep_bytes, "{now:?}");
            }
        }
        let warm = stats().free_warm;
        let expected = keeps && limits.keep_bytes > 0 && limits.source == Source::Own;
        assert_eq!(warm > 0, expected, "{limits:?}: {warm}");
        assert_eq!(trim(0), warm);
        assert_eq!(stats().free_warm, 0);
    }
}
