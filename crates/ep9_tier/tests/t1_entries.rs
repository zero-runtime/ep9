//! T1 code with the RuntimeTable entries 20 `construct` and 21 `unwind_frame` (routes
//! T1-CONSTRUCT-RECORD and T1-UNWIND-AT-FP): the hook of `common/t1.rs` translates each
//! function at its offer under `TierStart::FirstEntry`, and the next calls of the function
//! enter the code. Each script gives the T0 result.
//!
//! | Test | It shows |
//! |---|---|
//! | `t1_construct_site_facts_are_the_t0_facts` | the construct site of a T1 function gets the facts that T0 gives it (`Construct` runs the T0 arm through entry 20) |
//! | `t1_construct_results_are_the_t0_results` | a derived constructor that returns a number, a constructor that throws (each caught in the T1 frame and in the script), a native constructor, a monomorphic loop |
//! | `t1_nested_throws_give_the_t0_results` | a throw through nested T1 frames (the throw seam with entry 21) with the handler in the script, in a T1 frame in the middle, a `finally` at each level, and no handler |
//! | `t1_an_error_made_in_a_constructor_has_the_t0_stack` | the stack of an Error made in a constructor that T1 code constructs |
//!
//! Every test body runs on a worker thread with a 60 s guard.
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use ep9_vm::Isolate;
use t1::{Plan, isolate, plan, seen, t0_isolate};

/// Runs `f` on a thread with a 512 MiB stack; fails the test if it has no result after 60 s
/// (the queue has no job time limit). A hung thread ends with the test process. A panic in
/// the worker drops the sender, so the wait ends at once (`Disconnected`).
fn guarded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    rx.recv_timeout(std::time::Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("time guard: no result after 60 s ({e})"))
}

/// The id of the function `name` in the unit of `src` (its index in the unit's functions).
fn id_of(src: &str, name: &str) -> u32 {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let want: Vec<u16> = name.encode_utf16().collect();
    let i = unit
        .functions
        .iter()
        .position(|f| {
            f.name.is_some_and(|sid| {
                let s = unit.string(sid);
                s.len() == want.len() && (0..s.len()).all(|i| s.code_unit(i) == want[i])
            })
        })
        .unwrap_or_else(|| panic!("no function {name}"));
    i as u32
}

/// Runs `src` as a script in `iso`: the completion text or the message of the uncaught
/// exception, the facts records of function `f` (one line each), and the number of GCs in the
/// run.
fn run_facts(iso: &mut Isolate, src: &str, f: u32) -> (Result<String, String>, Vec<String>, u64) {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let hash = unit.content_hash();
    let before = iso.gc_stats().collections;
    let r = iso
        .with_cx(|cx| {
            let v = cx.run_script(unit, "t.js")?;
            Ok(cx.display(v))
        })
        .map_err(|e| e.message);
    let gcs = iso.gc_stats().collections - before;
    let facts = ep9_vm::abi::export_facts(iso, &hash).expect("the unit is loaded");
    let records = facts
        .records()
        .filter(|(k, _)| k.function == f)
        .map(|(k, v)| format!("{k:?} {v:?}"))
        .collect();
    (r, records, gcs)
}

/// The completion text of `src` (or the uncaught message): T0 alone, then with the hook under
/// `p`; with the offers of the T1 run.
fn both(
    src: &'static str,
    p: Plan,
) -> (
    Result<String, String>,
    Result<String, String>,
    Vec<t1::Seen>,
) {
    guarded(move || {
        plan(None);
        let (want, _, _) = run_facts(&mut t0_isolate(), src, 0);
        plan(Some(p));
        let (got, _, _) = run_facts(&mut isolate(), src, 0);
        let seen = seen();
        plan(None);
        (want, got, seen)
    })
}

/// The construct site of `mk` (a T1 function; `P` and `Q` stay T0, so its IC can hit) gets
/// the T0 facts: the hit of the second call and the cold constructs after `Q` run the T0 arm
/// through entry 20. No GC runs in either run, so the facts are compared with no GC between.
/// Both runs use the hook isolate (`TierStart::FirstEntry`: each function gets its vector at
/// its first call); the T0 run has no plan, so its hook compiles nothing. (The isolate of
/// `t0_isolate` makes a vector at the 8th call only, so its site holds 1 construct.)
#[test]
fn t1_construct_site_facts_are_the_t0_facts() {
    const SRC: &str = "function P(x) { this.x = x; } function Q(x) { this.y = x; }
        function mk(C, x) { return new C(x); }
        const cs = [P, P, Q, P, Q, Q, P, P]; let r = 0;
        for (let k = 0; k < cs.length; k++) { const o = mk(cs[k], k); r = r + (o.x === undefined ? o.y : o.x); }
        r;";
    let mk = id_of(SRC, "mk");
    let (want, got, seen) = guarded(move || {
        plan(None);
        let want = run_facts(&mut isolate(), SRC, mk);
        plan(Some(Plan {
            only: Some(mk),
            ..Plan::default()
        }));
        let got = run_facts(&mut isolate(), SRC, mk);
        let seen = seen();
        plan(None);
        (want, got, seen)
    });
    assert_eq!(want.0, Ok("28".to_string()), "T0");
    assert_eq!(got.0, want.0, "T1");
    assert_eq!((want.2, got.2), (0, 0), "no GC in the compared runs");
    // 7 of the 8 constructs ran the cold path (only the second, a P after a P, hit); the
    // first Q made the site megamorphic.
    assert!(
        want.1.len() == 1 && want.1[0].contains("count: 7") && want.1[0].contains("Megamorphic"),
        "the T0 facts of mk: {:?}",
        want.1
    );
    assert_eq!(got.1, want.1, "the facts of mk");
    let offers: Vec<_> = seen.iter().filter(|s| s.function_id == mk).collect();
    assert_eq!(offers.len(), 1, "{seen:?}");
    assert!(offers[0].result.is_ok(), "{seen:?}");
}

/// The construct scripts: each defines `mk`, which constructs.
const CONSTRUCTS: &[&str] = &[
    // (a) A derived constructor that returns a number: the TypeError, caught in mk.
    "class D extends Object { constructor() { super(); return 5; } }
     function mk(C) { try { return new C(); } catch (e) { return e.message; } }
     let s = ''; for (let k = 0; k < 3; k++) s = mk(D); s;",
    // (b) The same, caught in the script.
    "class D extends Object { constructor() { super(); return 5; } }
     function mk(C) { return new C(); }
     let s = ''; for (let k = 0; k < 3; k++) { try { s = mk(D); } catch (e) { s = e.message; } } s;",
    // (c) A constructor that throws for x > 1, caught in mk.
    "function T(x) { if (x > 1) throw x * 10; this.x = x; }
     function mk(x) { try { return new T(x).x; } catch (e) { return e; } }
     let r = 0; for (let k = 0; k < 4; k++) r = r * 100 + mk(k); r;",
    // (d) The same, caught in the script.
    "function T(x) { if (x > 1) throw x * 10; this.x = x; }
     function mk(x) { return new T(x).x; }
     let r = 0; for (let k = 0; k < 4; k++) { try { r = r * 100 + mk(k); } catch (e) { r = r * 100 + e; } } r;",
    // (e) A native constructor.
    "function mk() { return new TypeError('m').message.length; }
     let r = 0; for (let k = 0; k < 3; k++) r = r + mk(); r;",
    // (f) A monomorphic site: 20 constructs, the IC hits.
    "function P(x) { this.x = x; } function mk(x) { return new P(x).x; }
     let r = 0; for (let k = 0; k < 20; k++) r = r + mk(k); r;",
];

/// Each construct script gives the T0 result with T1 code for `mk` only and for every
/// function (then the constructors are T1 code too, and the arm enters them natively).
#[test]
fn t1_construct_results_are_the_t0_results() {
    let want = [
        "Derived constructors may only return object or undefined",
        "Derived constructors may only return object or undefined",
        "12030",
        "12030",
        "3",
        "190",
    ];
    for (src, want) in CONSTRUCTS.iter().copied().zip(want) {
        let mk = id_of(src, "mk");
        let only = Plan {
            only: Some(mk),
            ..Plan::default()
        };
        for p in [only, Plan::default()] {
            let (t0, got, seen) = both(src, p);
            assert_eq!(t0, Ok(want.to_string()), "{src}: T0");
            assert_eq!(got, t0, "{src}: T1 {p:?} (offers {seen:?})");
            assert!(
                seen.iter().any(|s| s.function_id == mk && s.result.is_ok()),
                "{src}: mk got no code: {seen:?}"
            );
        }
    }
}

/// A throw through nested T1 frames gives the T0 result: the handler in the script (51
/// levels), in a T1 function in the middle (21 levels), a `finally` at each level, and no
/// handler. (The count of the frames each throw seam walks is the L1 test
/// `t1_entries_unwind_frame_walks_one_frame_per_level` of ep9_vm.)
#[test]
fn t1_nested_throws_give_the_t0_results() {
    const R: &str = "function r(n) { if (n === 0) throw 7; return r(n - 1); }";
    let scripts: [(String, Result<String, String>); 4] = [
        (
            format!(
                "{R} let s = 0; for (let k = 0; k < 3; k++) {{ try {{ r(50); }} catch (e) {{ s = s + e; }} }} s;"
            ),
            Ok("21".to_string()),
        ),
        (
            format!(
                "{R} function m(n) {{ try {{ return r(n); }} catch (e) {{ return e + 2; }} }}
                 let s = 0; for (let k = 0; k < 3; k++) s = s + m(20); s;"
            ),
            Ok("27".to_string()),
        ),
        (
            "let c = 0; function f(n) { try { if (n === 0) throw 7; return f(n - 1); } finally { c++; } }
             for (let k = 0; k < 3; k++) { try { f(30); } catch (e) {} } c;"
                .to_string(),
            Ok("93".to_string()),
        ),
        (
            format!("{R} try {{ r(5); }} catch (e) {{}} r(50);"),
            Err("7".to_string()),
        ),
    ];
    for (src, want) in scripts {
        let src: &'static str = Box::leak(src.into_boxed_str());
        let (t0, got, seen) = both(src, Plan::default());
        assert_eq!(t0, want, "{src}: T0");
        assert_eq!(got, t0, "{src}: T1 (offers {seen:?})");
        assert!(
            seen.iter().any(|s| s.function_id != 0 && s.result.is_ok()),
            "{src}: no code: {seen:?}"
        );
    }
}

/// The stack of an Error made in a constructor that the T1 code of `mk` constructs is the T0
/// stack: the frame of `mk` shows its `Construct` site (entry 20 wrote its offset).
#[test]
fn t1_an_error_made_in_a_constructor_has_the_t0_stack() {
    const SRC: &str = "function E() { this.s = new Error('x').stack; }
        function mk() { return new E().s; }
        let s = ''; for (let k = 0; k < 3; k++) s = mk(); s;";
    let mk = id_of(SRC, "mk");
    let p = Plan {
        only: Some(mk),
        ..Plan::default()
    };
    let (t0, got, seen) = both(SRC, p);
    let text = t0.clone().expect("T0 completes");
    assert!(text.contains("Error: x") && text.contains("mk"), "{text}");
    assert_eq!(got, t0, "T1 (offers {seen:?})");
}
