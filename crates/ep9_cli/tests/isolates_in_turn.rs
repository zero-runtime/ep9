//! Sequential and concurrent isolates in turn (`ep9_mem::Pages` for `VmStack` and `StubCache`):
//! verifies reuse without stale values across deep recursion, wide calls, megamorphic ICs,
//! snapshots, `trim_idle`, `trim(0)`, `trim_unused`, `Limits`, `Source::Host`, and TSan safety.
//! One test binary in a process of its own because `ep9_mem` limits and cache are process-wide.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};

use ep9_frontend::Strictness;
use ep9_mem::{Blocks, Limits, Source, set_limits, stats, trim, trim_bytes};
use ep9_vm::{Dispatch, ExecOptions, Isolate, IsolateConfig};

const MIB: usize = 1 << 20;
const WARM: bool = !cfg!(debug_assertions);

fn compile(src: &str) -> ep9_bytecode::VerifiedUnit {
    ep9_frontend::compile_script_with_completion(src, Strictness::Sloppy).expect("compile")
}

fn run_js(iso: &mut Isolate, unit: ep9_bytecode::VerifiedUnit) -> String {
    iso.with_cx_checkpoint(|cx| {
        let v = cx.run_script(unit, "t.js")?;
        Ok(cx.display(v))
    })
    .expect("run_js")
}

#[test]
fn isolates_in_turn_safety_and_limits() {
    set_limits(Limits::default());
    trim(0);

    // 1. Empty isolates (plain + snapshot) reuse VM stack and keep only small warm bytes.
    let base_reserved = stats().reserved;
    let mut first_stack = 0..0;
    let mut reused_stack = false;
    let mut caching = false;
    for i in 0..6 {
        let iso = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("empty iso");
        let range = ep9_vm::internals::vm_stack_addresses(&iso);
        if i == 0 {
            first_stack = range;
        } else if range == first_stack {
            reused_stack = true;
        }
        drop(iso);
        if i == 0 {
            caching = stats().free_warm > 0;
        }
    }
    assert!(!(caching && !WARM), "debug builds must keep nothing warm");
    if caching {
        assert!(reused_stack, "expected VM stack address reuse in release");
    }
    #[cfg(not(windows))]
    assert!(
        stats().free_warm <= 128 << 10,
        "empty isolates kept too much warm: {:?}",
        stats()
    );
    trim(0);
    assert_eq!(stats().free_warm, 0);
    assert_eq!(trim_bytes(), 0);
    assert_eq!(stats().reserved, base_reserved);

    // 2. Deep recursion (fills the whole VM stack to RangeError), wide `apply` (255 & 300 args),
    // wide `bind`, wide missing parameters, megamorphic property ICs + private fields + GC flush,
    // followed by fresh isolates that immediately run GC (catches any stale VM stack root or
    // stale StubCache entry).
    let deep = compile(
        "var d = 0; function f(a, b, c) { d++; return f(a + 1, b + 2, c + 3); } \
         try { f(1, 2, 3); } catch (e) { e.name + ':' + d; }",
    );
    let wide = compile(
        "function sum() { var s = 0; for (var i = 0; i < arguments.length; i++) s += arguments[i]; return s; } \
         var a255 = [], a300 = []; \
         for (var i = 0; i < 300; i++) { a300.push(i); if (i < 255) a255.push(i); } \
         var bnd = sum.bind(null, ...a300); \
         var r1 = sum.apply(null, a255); \
         var r2 = sum.apply(null, a300); \
         var r3 = bnd(1, 2, 3); \
         [r1, r2, r3].join(',');",
    );
    let missing_params = {
        let params = (0..1000)
            .map(|i| format!("p{i}"))
            .collect::<Vec<_>>()
            .join(",");
        compile(&format!(
            "function big({params}) {{ return p0 === undefined && p999 === undefined; }} big();"
        ))
    };
    let mega_ic = compile(
        "(function () { \
         class C { #x = 1; getX() { return this.#x; } setX(v) { this.#x = v; } } \
         function read(o) { return o.a + o.b; } \
         var objs = []; \
         for (var i = 0; i < 40; i++) { \
           var o = {}; o['k' + i] = i; o.a = i; o.b = i * 2; objs.push(o); \
         } \
         var sum = 0; \
         for (var r = 0; r < 5; r++) { \
           for (var i = 0; i < objs.length; i++) { sum += read(objs[i]); sum += objs[i]['k' + i]; } \
         } \
         var c = new C(); c.setX(42); \
         return sum + ':' + c.getX(); \
         })();",
    );

    let mut depth_out = None;
    for round in 0..4 {
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("iso");
        // Immediately collect garbage on the fresh (reused) stack before running any JS.
        iso.collect_garbage();
        let d = run_js(&mut iso, deep.clone());
        assert!(d.starts_with("RangeError:"), "round {round}: {d}");
        if let Some(prev) = &depth_out {
            assert_eq!(prev, &d, "recursion depth changed on reused stack");
        } else {
            depth_out = Some(d);
        }
        assert_eq!(run_js(&mut iso, wide.clone()), "32385,44850,44856");
        assert_eq!(run_js(&mut iso, missing_params.clone()), "true");
        let m = run_js(&mut iso, mega_ic.clone());
        assert_eq!(m, "15600:42");
        iso.collect_garbage();
        // Verify mega IC still works after GC flush + re-populate right before drop.
        assert_eq!(run_js(&mut iso, mega_ic.clone()), "15600:42");
        drop(iso);
    }

    // 3. `Isolate::trim_idle()` and `collect_garbage()` (`trim_unused()`) release the cached stack.
    let mut watcher = Isolate::new(IsolateConfig::default()).expect("watcher");
    // Drop another filled isolate while `watcher` is alive so a full 8 MiB stack sits in `Pages`.
    {
        let mut filler = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("filler");
        let _ = run_js(&mut filler, deep.clone());
    }
    if caching {
        assert!(
            stats().free_warm >= 4 * MIB,
            "expected filled stack warm: {:?}",
            stats()
        );
        // Trigger heap allocation so `idle_trim_due` sees activity, then `trim_idle` drops warm pages.
        let _ = watcher.with_cx(|cx| cx.new_string(&"x".repeat(4096)).map(|_| ()));
        assert!(watcher.idle_trim_due());
        watcher.trim_idle();
        assert_eq!(stats().free_warm, 0);
    }
    // `trim_unused()` (2 consecutive GCs) also drops an unused filled stack.
    {
        let mut filler = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("filler 2");
        let _ = run_js(&mut filler, deep.clone());
    }
    watcher.collect_garbage();
    watcher.collect_garbage();
    assert_eq!(stats().free_warm, 0);
    drop(watcher);
    trim(0);

    // 4. Snapshot isolates in turn (explicit snapshot built for this binary).
    let secs = ep9_vm::build_snapshot(Some(&ep9_builtins::TABLE)).expect("snapshot");
    let leaked: [&'static [u8]; ep9_vm::SNAPSHOT_SECTIONS] = secs.map(|v| &*Vec::leak(v));
    // SAFETY: `leaked` was just built by `ep9_vm::build_snapshot` in this binary for `&ep9_builtins::TABLE`.
    let snap = unsafe { ep9_vm::Snapshot::new(leaked, Some(&ep9_builtins::TABLE)) };
    for _ in 0..4 {
        let mut iso = Isolate::from_snapshot(
            IsolateConfig {
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            },
            ExecOptions::default(),
            Some(snap),
        )
        .expect("snap iso");
        assert!(iso.started_from_snapshot());
        assert_eq!(run_js(&mut iso, mega_ic.clone()), "15600:42");
    }
    trim(0);

    // 5. `Limits::keep_bytes`, `Limits::max_bytes`, and `Source::Host`.
    set_limits(Limits {
        keep_bytes: 0,
        ..Limits::default()
    });
    {
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("keep 0");
        let _ = run_js(&mut iso, deep.clone());
    }
    assert_eq!(stats().free_warm, 0);

    set_limits(Limits {
        keep_bytes: 4 * MIB,
        ..Limits::default()
    });
    {
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("keep 4m");
        let _ = run_js(&mut iso, deep.clone());
    }
    assert!(
        stats().free_warm <= 4 * MIB,
        "filled 8 MiB stack exceeded 4 MiB keep_bytes: {:?}",
        stats()
    );

    set_limits(Limits {
        max_bytes: MIB,
        ..Limits::default()
    });
    {
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("max 1m");
        let _ = run_js(&mut iso, deep.clone());
    }
    assert!(
        stats().free_warm <= MIB,
        "warm exceeded max_bytes 1 MiB: {:?}",
        stats()
    );

    set_limits(Limits {
        source: Source::Host,
        ..Limits::default()
    });
    for _ in 0..3 {
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("host iso");
        let _ = run_js(&mut iso, deep.clone());
    }
    assert_eq!(stats().free_warm, 0);

    // 6. Concurrent multi-thread isolate churn + trim + limits toggle (TSan stress target).
    set_limits(Limits::default());
    let stop = Arc::new(AtomicBool::new(false));
    let start = Arc::new(Barrier::new(5));
    let stop_c = Arc::clone(&stop);
    let start_c = Arc::clone(&start);
    let trimmer = std::thread::spawn(move || {
        start_c.wait();
        let mut n = 0usize;
        while !stop_c.load(Ordering::Relaxed) {
            match n % 4 {
                0 => {
                    let _ = trim(0);
                }
                1 => {
                    let _ = ep9_mem::trim_unused();
                }
                2 => {
                    set_limits(Limits {
                        source: Source::Host,
                        ..Limits::default()
                    });
                }
                _ => {
                    set_limits(Limits::default());
                }
            }
            let _ = stats();
            n += 1;
            std::thread::yield_now();
        }
    });
    std::thread::scope(|scope| {
        for tid in 0..4 {
            let deep = deep.clone();
            let mega = mega_ic.clone();
            let start = Arc::clone(&start);
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn_scoped(scope, move || {
                    start.wait();
                    for i in 0..8 {
                        let mut iso = Isolate::new(IsolateConfig {
                            builtins: Some(&ep9_builtins::TABLE),
                            vm_stack_slots: if (tid + i) % 3 == 0 { 1 << 20 } else { 1 << 16 },
                            ..IsolateConfig::default()
                        })
                        .expect("thread iso");
                        iso.collect_garbage();
                        if i % 2 == 0 {
                            let d = run_js(&mut iso, deep.clone());
                            assert!(d.starts_with("RangeError:"), "tid={tid} i={i}: {d}");
                        } else {
                            assert_eq!(run_js(&mut iso, mega.clone()), "15600:42");
                        }
                    }
                })
                .expect("worker thread");
        }
    });
    stop.store(true, Ordering::Relaxed);
    trimmer.join().expect("trimmer thread");

    set_limits(Limits::default());
    trim(0);
    assert_eq!(stats().free_warm, 0);

    // 7. Regression: `call_short::enter` must check `budget <= 1` before storing `RECEIVER` past
    // untouched zero pages when `argc < parameter_count` (`more` path). Terminating at that exact
    // budget poll must leave zero dirty words anywhere in the recycled `VmStack`.
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let burn100 = compile("for (var i = 0; i < 100; i++) {}");
            let burn1 = compile("for (var i = 0; i < 1; i++) {}");
            // Probe exact isolate budget in chunks so debug `Dispatch::Sibling` never overflows.
            let budget_total = {
                let mut probe = Isolate::new(IsolateConfig {
                    builtins: Some(&ep9_builtins::TABLE),
                    dispatch: Dispatch::Sibling,
                    feedback_threshold: 0,
                    ..IsolateConfig::default()
                })
                .expect("probe iso");
                let term = probe.terminate_handle();
                term.terminate();
                let mut total = 0usize;
                while probe
                    .with_cx(|cx| cx.run_script(burn100.clone(), "b100.js").map(|_| ()))
                    .is_ok()
                {
                    total += 100;
                    assert!(total < 100_000, "unexpectedly large budget");
                }
                drop(probe);
                let mut probe2 = Isolate::new(IsolateConfig {
                    builtins: Some(&ep9_builtins::TABLE),
                    dispatch: Dispatch::Sibling,
                    feedback_threshold: 0,
                    ..IsolateConfig::default()
                })
                .expect("probe2 iso");
                let term2 = probe2.terminate_handle();
                term2.terminate();
                for _ in 0..(total / 100) {
                    probe2
                        .with_cx(|cx| cx.run_script(burn100.clone(), "b100.js").map(|_| ()))
                        .expect("chunk");
                }
                while probe2
                    .with_cx(|cx| cx.run_script(burn1.clone(), "b1.js").map(|_| ()))
                    .is_ok()
                {
                    total += 1;
                }
                total
            };

            // Parameter gap >= 2 runtime OS pages so at least one full untouched zero page
            // separates `dive(0)` from `o.big()`'s `RECEIVER` store on 4 KiB, 16 KiB, and 64 KiB
            // kernels alike.
            let page = ep9_platform::page_size().max(4096);
            let param_count = ((2 * page) / size_of::<u64>()).max(2048);
            let params_gap = (0..param_count)
                .map(|i| format!("p{i}"))
                .collect::<Vec<_>>()
                .join(",");
            let setup = compile(&format!(
                "var o = {{ big: function({params_gap}) {{ entered = 1; return 1; }} }}; \
                 var entered = 0, at_call = 0; \
                 o.big(); \
                 entered = 0; \
                 function dive(d) {{ \
                   var a0=0,a1=1,a2=2,a3=3,a4=4,a5=5,a6=6,a7=7,\
                       a8=8,a9=9,a10=10,a11=11,a12=12,a13=13,a14=14,a15=15,\
                       a16=16,a17=17,a18=18,a19=19,a20=20,a21=21,a22=22,a23=23,\
                       a24=24,a25=25,a26=26,a27=27,a28=28,a29=29,a30=30,a31=31; \
                   if (d > 0) return dive(d - 1) + a0 + a31; \
                   at_call = 1; \
                   return o.big(); \
                 }}"
            ));
            // Push `dive` past the pages touched during `setup`'s `o.big()` call.
            let dive_bytes = param_count * size_of::<u64>() + 2 * page;
            let depth = (dive_bytes / 280)
                .max(80)
                .min(budget_total.saturating_sub(30));
            let full_chunks = budget_total.saturating_sub(depth + 40) / 100;
            let rem_base = budget_total
                .saturating_sub(full_chunks * 100)
                .saturating_sub(depth);
            let mut hit_exact_bailout = false;
            for rem in rem_base.saturating_sub(15)..=(rem_base + 15) {
                let trigger = compile(&format!(
                    "for (var i = 0; i < {rem}; i++) {{}} dive({depth});"
                ));
                let mut iso1 = Isolate::new(IsolateConfig {
                    builtins: Some(&ep9_builtins::TABLE),
                    dispatch: Dispatch::Sibling,
                    feedback_threshold: 0,
                    ..IsolateConfig::default()
                })
                .expect("iso1");
                run_js(&mut iso1, setup.clone());
                let term = iso1.terminate_handle();
                term.terminate();
                for _ in 0..full_chunks {
                    if iso1
                        .with_cx(|cx| cx.run_script(burn100.clone(), "b100.js").map(|_| ()))
                        .is_err()
                    {
                        break;
                    }
                }
                let res = iso1.with_cx(|cx| cx.run_script(trigger, "trig.js").map(|_| ()));
                let at_call = iso1
                    .with_cx(|cx| Ok(cx.global_binding("at_call")?.map(|v| cx.display(v))))
                    .ok()
                    .flatten();
                let entered = iso1
                    .with_cx(|cx| Ok(cx.global_binding("entered")?.map(|v| cx.display(v))))
                    .ok()
                    .flatten();
                let addr1 = ep9_vm::internals::vm_stack_addresses(&iso1);
                drop(iso1);

                if res.is_err()
                    && at_call.as_deref() == Some("1")
                    && entered.as_deref() == Some("0")
                {
                    hit_exact_bailout = true;
                    let iso2 = Isolate::new(IsolateConfig {
                        builtins: Some(&ep9_builtins::TABLE),
                        dispatch: Dispatch::Sibling,
                        feedback_threshold: 0,
                        ..IsolateConfig::default()
                    })
                    .expect("iso2");
                    let addr2 = ep9_vm::internals::vm_stack_addresses(&iso2);
                    if caching {
                        assert_eq!(addr2, addr1, "expected recycled VM stack mapping");
                    }
                    let ptr = std::ptr::with_exposed_provenance::<u64>(addr2.start);
                    let nwords = addr2.len() / size_of::<u64>();
                    // SAFETY: `iso2` owns its live VM stack mapping `[addr2.start, addr2.end)` and
                    // has not executed any JS yet, so reading every word is valid and must yield 0.
                    let words = unsafe { std::slice::from_raw_parts(ptr, nwords) };
                    if let Some((slot, &w)) = words.iter().enumerate().find(|&(_, &w)| w != 0) {
                        panic!(
                            "stale non-zero word leaked into next isolate VM stack at slot {slot}: {w:#x}"
                        );
                    }
                    drop(iso2);
                    break;
                }
            }
            assert!(
                hit_exact_bailout,
                "failed to trigger budget bailout at o.big() (budget_total={budget_total}, depth={depth})"
            );
            trim(0);
        })
        .expect("repro1 thread")
        .join()
        .expect("repro1 join");

    // 8. Regression: dropping `StubCache` right after `VmStack` during `Isolate::drop` trims
    // `POOL` rather than evicting the just-recycled 8 MiB `VmStack`.
    if caching {
        set_limits(Limits::default());
        trim(0);
        {
            let mut probe = Isolate::new(IsolateConfig {
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            })
            .expect("probe warm");
            let _ = run_js(&mut probe, deep.clone());
        }
        let iso_warm = stats().free_warm;
        assert!(
            iso_warm >= 4 * MIB,
            "expected full isolate warm: {iso_warm}"
        );
        trim(0);

        // Set `keep_bytes` so `8 MiB (pool) + VmStack` fits, while `+ StubCache` exceeds `keep`.
        set_limits(Limits {
            keep_bytes: 8 * MIB + iso_warm - 1,
            ..Limits::default()
        });
        let mut pool_block = Vec::<u8, Blocks>::new_in(Blocks);
        pool_block.resize(8 * MIB, 0xA5);
        drop(pool_block);
        assert_eq!(stats().free_warm, 8 * MIB);

        let mut iso1 = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("iso1 reuse");
        let _ = run_js(&mut iso1, deep.clone());
        let addr1 = ep9_vm::internals::vm_stack_addresses(&iso1);
        drop(iso1);

        let iso2 = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("iso2 reuse");
        let addr2 = ep9_vm::internals::vm_stack_addresses(&iso2);
        assert_eq!(
            addr2, addr1,
            "StubCache::drop evicted just-recycled VmStack instead of trimming POOL"
        );
        drop(iso2);
    }

    set_limits(Limits::default());
    trim(0);
    assert_eq!(stats().free_warm, 0);
}
