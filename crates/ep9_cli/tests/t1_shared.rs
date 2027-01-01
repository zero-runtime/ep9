//! The shared routines of T1 (`ep9_baseline` `templates/shared.rs`) with every builtin: the e2e
//! programs of this file run in T0 and under `--force-tier=baseline`. `e2e.rs` compares their output
//! with the expected one, as for each program of the corpus; this file compares what it does not:
//!
//! | Test | It shows |
//! |---|---|
//! | `forced_t1_writes_the_facts_of_t0` | rule R11 of H38: the feedback facts of the script after the run (`--facts-out`) are those of T0, byte for byte |
//! | `forced_t1_gives_the_output_under_gc_stress` | the expected output with a collection before every 31st allocation (every 331st in the programs of the steps) and the heap check after it |
//!
//! The programs: `arith/bit-operands.js` (ToInt32 of doubles, shifts by a register, `* n`, `-x`),
//! `arrays/element-sites.js`, `equality/operand-kinds.js`, `functions/many-sites*.js` (270 copies of
//! each access in 1 function: a block of the site, the routine, no in-line path),
//! `objects/add-fields.js`, `objects/instance-of-sites.js`, each way out of a private name, an
//! accessor, a class field initializer and a megamorphic name (`classes/private-ways.js`,
//! `classes/field-ways.js`, `objects/accessor-ways.js`, `objects/accessor-throws.js`,
//! `objects/engine-getters.js`, `objects/megamorphic-ways.js`),
//! `arith/wide-results.js` (a result that is no int32), `functions/known-state.js` and
//! `known-ways.js` (what a template leaves out, `templates/block.rs`, and the ways on which it must
//! not), `misc/known-truth.js` (`!0`, `!!x`, a compare as a value), `conv/masks-and-constants.js`,
//! `scope/context-areas.js` (contexts of other sizes in 1 function: a debug build stops at an access that
//! asks for too many slots, `TestControls::context_trap`), `equality/order-kinds.js` and
//! `arrays/literal-elements.js` (the steps of T0 behind them).
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::path::{Path, PathBuf};
use std::process::Command;

const PROGRAMS: [&str; 27] = [
    "arith/bit-operands",
    "arrays/element-sites",
    "arrays/literal-elements",
    "classes/construct-refits",
    "classes/construct-ways",
    "classes/default-chains",
    "classes/field-ways",
    "classes/private-ways",
    "equality/operand-kinds",
    "equality/order-kinds",
    "functions/many-sites",
    "functions/many-sites-lengths",
    "functions/many-sites-mixed",
    "functions/many-sites-operators",
    "functions/many-sites-stores",
    "objects/accessor-throws",
    "objects/accessor-ways",
    "objects/engine-getters",
    "objects/add-fields",
    "objects/instance-of-sites",
    "objects/megamorphic-ways",
    "arith/wide-results",
    "functions/known-state",
    "functions/known-ways",
    "misc/known-truth",
    "conv/masks-and-constants",
    "scope/context-areas",
];

/// The programs of the paths in the place of a step (`ep9_baseline` `templates/{typed,for_in,make}.rs`,
/// `ep9_vm` `t1_step.rs`): each class of operand, and each way out. None allocates so much that a
/// collection runs.
const STEP_PROGRAMS: [&str; 6] = [
    "arrays/keyed-views-and-characters",
    "arrays/literals_with_each_value",
    "arrays/missing-elements",
    "loops/for_in_shapes_that_change",
    "strings/joins_of_each_kind",
    "typeof/sites_of_each_type",
];

fn program(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/e2e/{name}.js"))
}

/// The standard output of `ep9 <args> <file>`, which must exit with 0.
fn ep9(file: &Path, args: &[&str]) -> String {
    ep9_out_err(file, args).0
}

/// The standard output and the standard error of `ep9 <args> <file>`, which must exit with 0.
fn ep9_out_err(file: &Path, args: &[&str]) -> (String, String) {
    let name = file.display();
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(args)
        .arg(file)
        .env_remove("EP9_CLI_FAULT")
        .output()
        .expect("run ep9");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{name} {args:?}: {err}");
    (String::from_utf8(out.stdout).expect("UTF-8"), err.into())
}

/// False in a build where each handler keeps a native frame (opt-level 0): 100,000 turns of a loop
/// then end the run with "ran out of native stack".
fn handlers_jump() -> bool {
    Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(["--tier=interpreter", "--dispatch=sibling"])
        .args(["-e", "for (var i = 0; i < 1e5; i++);"])
        .output()
        .expect("run ep9")
        .status
        .success()
}

/// Form T only: in form N a construct of a function with code records each time (`t1_ic.rs` of
/// ep9_tier, `same_fact`). The big stack: a sibling call of a debug build can be a
/// real call. A build without optimization keeps a native frame for each instruction, and no stack is
/// big enough for these programs: the test says so and ends (the CI job `build + test` has the
/// optimized debug profile and runs it).
#[test]
fn forced_t1_writes_the_facts_of_t0() {
    if !handlers_jump() {
        eprintln!("skipped: the handlers of this build call each other");
        return;
    }
    let dir = std::env::temp_dir().join(format!("ep9-t1-shared-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create a temp dir");
    for name in PROGRAMS.into_iter().chain(STEP_PROGRAMS) {
        // No collection runs in a compared run: the shapes in a fact are weak, and the native
        // stack of a debug build keeps some of them alive.
        let src = std::fs::read_to_string(program(name)).expect("the program");
        let js = dir.join("program.js");
        std::fs::write(&js, src.replace("gc()", "0")).expect("write the program");
        let run = |tier: &[&str]| {
            let file = dir.join("facts");
            let path = file.to_str().expect("a UTF-8 path");
            let form_t = ["--dispatch=sibling", "--stack-size", "512", "--gc-stats"];
            let (out, err) =
                ep9_out_err(&js, &[&form_t[..], tier, &["--facts-out", path]].concat());
            assert!(err.contains("gc collections=0 "), "{name} {tier:?}: {err}");
            (out, std::fs::read(&file).expect("the facts"))
        };
        // T0 gives each function its vector at the first call, as the forced tier does. Without the
        // name of the tier this side is the default of ep9: T1 against T1, once that is T1.
        let (want, facts) = run(&["--tier=interpreter", "--feedback-threshold=0"]);
        let (got, t1_facts) = run(&["--force-tier=baseline"]);
        assert_eq!(got, want, "{name}");
        assert!(facts.len() > 500, "{name}: {} bytes of facts", facts.len());
        assert!(t1_facts == facts, "{name}: the facts of T1 are not T0's");
    }
    std::fs::remove_dir_all(&dir).expect("remove the temp dir");
}

#[test]
fn forced_t1_gives_the_output_under_gc_stress() {
    // The programs of the steps have some thousands of allocations more.
    let often = PROGRAMS.map(|p| (p, "--gc-stress=31"));
    let seldom = STEP_PROGRAMS.map(|p| (p, "--gc-stress=331"));
    for (name, stress) in often.into_iter().chain(seldom) {
        let want = std::fs::read_to_string(program(name).with_extension("out")).expect("the .out");
        let got = ep9(&program(name), &["--force-tier=baseline", stress]);
        assert_eq!(got, want.replace("\r\n", "\n"), "{name}");
    }
}
