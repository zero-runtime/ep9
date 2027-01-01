//! The front of an Array: `shift`, `unshift`, `splice` and `push` when the start of the elements store
//! moves (`ep9_vm` `abi/dense/front.rs`). `array_front/random.js` makes a program of each seed; its lines must
//! be the same with the fast paths and with the steps of the spec, and with a collection at many
//! allocations. (Another JS engine gives the same lines: the file has no host function but `print`.)

use std::cell::RefCell;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local};

const PROGRAMS: &str = include_str!("array_front/random.js");

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let line = cx.to_rust_string(args.get(0))?;
    OUT.with(|o| o.borrow_mut().push(line));
    Ok(Local::undefined())
}

/// How the programs run: with the human fast paths, and with a collection (and the heap verifier) at each
/// `stress`th allocation (0: at none).
#[derive(Clone, Copy)]
struct Way {
    fast: bool,
    stress: u32,
}

/// The lines of the seeds `from..from + n`.
fn lines(from: u32, n: u32, proto: bool, long: u32, way: Way) -> Vec<String> {
    let config = IsolateConfig {
        heap: HeapConfig {
            gc_stress: way.stress,
            verify_after_gc: way.stress > 0,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    let mut iso = Isolate::new(config).expect("an isolate");
    iso.register_host_function("print", 1, print);
    let to = from + n;
    let src = format!("{PROGRAMS}\nrun({from}, {to}, {proto}, {long}, print);");
    let script = SourceOpts::script(Strictness::Sloppy);
    let unit = ep9_frontend::compile(&src, script, CompileOptions::default()).expect("it compiles");
    let r = iso.with_cx(|cx| {
        cx.set_human_fast_paths(way.fast);
        cx.run_script(unit, "random.js").map(|_| ())
    });
    r.unwrap_or_else(|e| panic!("{}", e.message));
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    let out = OUT.take();
    assert_eq!(out.len(), n as usize);
    out
}

/// Compares two runs and names the first seed that differs.
fn same(a: &[String], b: &[String], what: &str) {
    for (a, b) in a.iter().zip(b) {
        assert_eq!(a, b, "{what}: the first word is the seed");
    }
}

const FAST: Way = Way {
    fast: true,
    stress: 0,
};

#[test]
fn random_programs_give_the_lines_of_the_spec_steps() {
    // (with an index key on a prototype the ways of every later program change: a realm of its own)
    // (272: `shift` of an Array whose `length` is past its empty store)
    for (proto, from) in [(false, 255), (true, 1_000)] {
        let spec = Way {
            fast: false,
            ..FAST
        };
        let ways = [FAST, spec].map(|way| lines(from, 24, proto, 1_500, way));
        same(
            &ways[0],
            &ways[1],
            "fast paths against the steps of the spec",
        );
    }
}

#[test]
fn random_programs_with_many_collections() {
    let often = Way { stress: 61, ..FAST };
    let ways = [FAST, often].map(|way| lines(2_000, 12, false, 1_100, way));
    same(&ways[0], &ways[1], "a collection at each 61st allocation");
}
