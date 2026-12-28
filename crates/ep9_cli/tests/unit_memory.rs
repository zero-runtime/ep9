//! The memory of the tables of units (`ep9_mem::Kept`, H41) with whole isolates: it goes back with the isolates,
//! and no limit of a host makes a unit fail. One test in a process of its own, because the counts and the limits
//! belong to the process.

use std::sync::{Arc, Barrier};
use std::time::Duration;

use ep9_bytecode::EvalContext;
use ep9_frontend::{CodegenError, CompileOptions, SourceOpts, Strictness};
use ep9_mem::{Blocks, Limits, Source, set_limits, stats};
use ep9_vm::{CompileFailure, CompileResult, CompilerHooks, Isolate, IsolateConfig};

fn failure(e: CodegenError) -> CompileFailure {
    CompileFailure::Internal(e.to_string())
}

fn script(source: &str) -> CompileResult {
    let opts = SourceOpts::script(Strictness::Sloppy);
    ep9_frontend::compile(source, opts, CompileOptions::default()).map_err(failure)
}

static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: |source, context: &EvalContext| {
        ep9_frontend::compile_eval(source, context, CompileOptions::default()).map_err(failure)
    },
    compile_function: |kind, parameters, body| {
        let options = CompileOptions::default();
        ep9_frontend::compile_function_ctor(kind, parameters, body, options).map_err(failure)
    },
    compile_script: script,
};

/// 50 units that stay, one of them with a table of more than 1 MiB. Gives how many functions ran.
const PROGRAM: &str = "
    var count = 0, kept = [];
    for (var i = 0; i < 49; i++) {
        var f = (0, eval)('(function (a, b) { var o = { a: a, b: b, k' + i + ': ' + i + ' };'
            + ' function g(x) { return x + a + ' + i + '; } return [o.a + g(b), \"text ' + i + '\", /a+/]; })');
        kept.push(f);
        if (f(1, 2)[0] === 4 + i) count++;
    }
    var long = 'var t = 0;';
    for (var i = 0; i < 20000; i++) long += 't = (t * ' + i + ' + 1) | 0; ';
    (0, eval)(long);
    if (typeof t === 'number') count++;
";

/// One isolate that runs [`PROGRAM`] and stays alive so its units remain in `Kept`.
fn start() -> Isolate {
    let mut isolate = Isolate::new(IsolateConfig {
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&HOOKS),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    let count = isolate.with_cx_checkpoint(|cx| {
        let unit = script(PROGRAM).unwrap_or_else(|_| panic!("the program compiles"));
        cx.run_script(unit, "units.js")?;
        let count = cx.global_binding("count")?.expect("count");
        cx.to_rust_string(count)
    });
    assert_eq!(count.map_err(|e| e.message).as_deref(), Ok("50"));
    isolate
}

/// One isolate that runs [`PROGRAM`].
fn run() {
    drop(start());
}

/// `isolates` isolates, one after the other, on each of 4 threads.
fn on_threads(isolates: usize) {
    std::thread::scope(|scope| {
        for _ in 0..4 {
            std::thread::Builder::new()
                .stack_size(64 << 20) // a debug build has no tail calls
                .spawn_scoped(scope, move || (0..isolates).for_each(|_| run()))
                .expect("a thread");
        }
    });
}

/// The bytes in use and the slabs, after the front-end workers of the threads have ended: nobody waits for them.
fn kept() -> (usize, usize) {
    let kept = || (stats().kept_in_use, stats().kept_slabs);
    for _ in 0..2000 {
        if kept() == (0, 0) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    kept()
}

#[test]
fn the_tables_go_with_their_isolates() {
    on_threads(1);
    assert_eq!(kept(), (0, 0));
    on_threads(5);
    assert_eq!(kept(), (0, 0));

    // A host with a limit that has no room for the tables: they do not count for it.
    let max_bytes = stats().in_use + (64 << 10);
    set_limits(Limits {
        max_bytes,
        ..Limits::new()
    });
    on_threads(1);
    assert_eq!(kept(), (0, 0));

    // Lowering `max_bytes` while an isolate's units are live must not eat the new budget.
    set_limits(Limits::new());
    let ready = Arc::new(Barrier::new(2));
    let done = Arc::new(Barrier::new(2));
    let (r, d) = (Arc::clone(&ready), Arc::clone(&done));
    let holder = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let live = start();
            r.wait();
            d.wait();
            drop(live);
        })
        .expect("a thread");
    ready.wait();
    let live_stats = stats();
    assert!(live_stats.kept_in_use > 0);
    if live_stats.kept_slabs > 0 {
        let cap = live_stats.in_use;
        let want = live_stats.kept_slabs * (64 << 10);
        set_limits(Limits {
            max_bytes: cap,
            ..Limits::new()
        });
        let mut budgeted = Vec::<u8, _>::new_in(Blocks);
        budgeted
            .try_reserve_exact(want)
            .expect("Kept must not consume max_bytes");
        drop(budgeted);
        let mut over = Vec::<u8, _>::new_in(Blocks);
        assert!(over.try_reserve_exact(cap + (64 << 10)).is_err());
        on_threads(1);
    }
    done.wait();
    holder.join().unwrap();
    set_limits(Limits::new());
    assert_eq!(kept(), (0, 0));

    // A host whose allocator gives all blocks.
    set_limits(Limits {
        source: Source::Host,
        ..Limits::new()
    });
    on_threads(1);
    assert_eq!(kept(), (0, 0));
    set_limits(Limits::new());
    on_threads(1);
    assert_eq!(kept(), (0, 0));
}
