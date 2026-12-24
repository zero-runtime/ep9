//! Values that live over a budget GC at an interrupt poll (`ep9_vm` `interp/stack_clear.rs`; H10),
//! in frames that go to the heap or call back into JS: an async function, an async generator, and
//! a callback of a builtin. The loop of `fill` polls, so nearly all GCs of the script run there.

mod common;

use common::{global_text, isolate, on_big_stack};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};

const SCRIPT: &str = r#"
var result = 0;
function fill() {
    let a = [];
    for (let i = 0; i < 20000; i++) a = [i, { i }, 'x' + i];
    return a[1].i;
}
async function job(n) {
    let o = { v: 0 };
    for (let i = 0; i < n; i++) { fill(); o = { v: o.v + 1 }; await null; }
    return o;
}
async function* gen(n) {
    let o = { v: 0 };
    for (let i = 0; i < n; i++) { fill(); o = { v: o.v + 1 }; yield o; }
}
(async () => {
    let sum = 0;
    for await (const o of gen(8)) sum += o.v;
    const mapped = [1, 2, 3, 4].map((x) => { fill(); return { x }; }).map((o) => o.x);
    result = (await job(8)).v * 1e7 + sum * 1e4 + Number(mapped.join(''));
})();
"#;

#[test]
fn values_live_over_a_gc_at_a_poll() {
    on_big_stack(|| {
        let unit = ep9_frontend::compile(
            SCRIPT,
            SourceOpts::script(Strictness::Sloppy),
            CompileOptions::default(),
        )
        .unwrap();
        let mut iso = isolate(false);
        let before = iso.gc_stats().collections;
        iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()))
            .unwrap();
        assert_eq!(global_text(&mut iso, "result").unwrap(), "80361234");
        assert!(iso.gc_stats().collections >= before + 4, "the budget GCs");
        iso.collect_garbage();
        iso.verify_heap().unwrap();
    });
}
