//! T1 code that ends (H38-Q4), in isolates with a small cap. The programs that need `eval`,
//! promises or proxies are in `ep9_cli` (`tests/t1_code_end.rs`).

use super::*;
use crate::vm::{CHUNK_LEN, IsolateTier};
use core::ops::Range;
use ep9_vm::tier::TierWord;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::sync::Barrier;
use std::sync::atomic::{AtomicIsize, Ordering};

/// What [`capped`] saw in one isolate.
#[derive(Clone, Debug, Default)]
struct Seen {
    /// The most code memory that the isolate had.
    most: usize,
    /// The functions with T1 code after their offer, as (parameter count, address); a function can come
    /// again. The addresses are inverted, see `chunks`.
    got: Vec<(u32, usize)>,
    /// The length of `got` when the first function found no room.
    full: Option<usize>,
    /// The tier words of the functions that found no room.
    waits: Vec<TierWord>,
    /// The starts of the chunks at the last offer, the newest one last. They are inverted: a scan of the
    /// stack can see the thread locals.
    chunks: Vec<usize>,
    /// With [`HOLD`]: the chunks that went while the next one in memory stayed.
    beside: usize,
}

thread_local! {
    static CAP: Cell<usize> = const { Cell::new(0) };
    static SAW: RefCell<Seen> = RefCell::new(Seen::default());
    /// The stack of the hook names the ends of chunks ([`ends`]).
    static HOLD: Cell<bool> = const { Cell::new(false) };
}

/// If [`HOLD`] says so: the end of the lowest chunk, and of each next one that does not start at such an end.
/// So these words hold every second chunk at most, wherever other tests have theirs, and each chunk that can go
/// has its end here.
fn ends() -> [usize; 16] {
    let mut ends = [0; 16];
    if HOLD.get() {
        // Inverted, as in `Seen`: only the ends themselves may lie on the stack.
        let mut starts = SAW.with_borrow(|saw| saw.chunks.clone());
        starts.sort_unstable_by(|a, b| b.cmp(a));
        let (mut to, mut last) = (ends.iter_mut(), 0);
        for start in starts {
            if start != last {
                last = start - CHUNK_LEN;
                *to.next().expect("16 chunks at most") = !last;
            }
        }
    }
    ends
}

/// The library hook in an isolate with the cap [`CAP`]: of the sampled tier with a `reason`, of the forced
/// tier with none.
fn capped(cx: &mut TierCx<'_>, f: FunctionRef<'_>, reason: Option<HotReason>, control: Control) {
    if cx.state().is_none() {
        let tier = IsolateTier::new_with_cap(CAP.get()).expect("a tier state");
        *cx.state() = Some(Box::new(tier));
    }
    let (before, [_, _, gone, _, later]) = (f.tier().state(), ROUNDS.totals());
    let held = ends();
    core::hint::black_box(&held);
    match reason {
        Some(reason) => {
            on_hot_sampled(cx, f, reason, control, false);
        }
        None => offer(cx, f, control),
    }
    core::hint::black_box(&held);
    let got = before != TierState::Installed && f.tier().state() == TierState::Installed;
    let waits = ROUNDS.totals()[4] > later;
    let state = cx.state().as_deref();
    let tier = state
        .and_then(|s| s.downcast_ref::<IsolateTier>())
        .expect("the tier state");
    SAW.with_borrow_mut(|saw| {
        saw.most = saw.most.max(tier.committed());
        saw.got.extend(got.then(|| (f.parameter_count(), !f.id())));
        if waits {
            saw.full.get_or_insert(saw.got.len());
            saw.waits.push(f.tier());
        }
        let chunks: Vec<_> = tier.spaces().iter().map(|s| !s.base()).collect();
        if HOLD.get() {
            // The ones that stay come first, in the same order; a new one can have the place of one that went.
            let gone = (ROUNDS.totals()[2] - gone) as usize;
            let stay = &chunks[..saw.chunks.len() - gone];
            let went = saw.chunks.iter().filter(|c| !stay.contains(c));
            saw.beside += went.filter(|c| stay.contains(&(*c - CHUNK_LEN))).count();
        }
        saw.chunks = chunks;
    });
}

/// The options of an isolate with [`capped`] as its hook.
fn capped_tier(dispatch: Dispatch, start: TierStart) -> ExecOptions {
    const fn table(on_hot: fn(&mut TierCx<'_>, FunctionRef<'_>, HotReason)) -> TierHooks {
        TierHooks {
            on_hot,
            on_osr: enter_loop,
            on_invalidate: |_, _| {},
        }
    }
    static FORCED: [TierHooks; 2] = [
        table(|cx, f, _| capped(cx, f, None, Control::Nested)),
        table(|cx, f, _| capped(cx, f, None, Control::Threaded)),
    ];
    static SAMPLED: [TierHooks; 2] = [
        table(|cx, f, reason| capped(cx, f, Some(reason), Control::Nested)),
        table(|cx, f, reason| capped(cx, f, Some(reason), Control::Threaded)),
    ];
    let tables = match start {
        TierStart::Sampled => &SAMPLED,
        _ => &FORCED,
    };
    let form = match control_for(dispatch) {
        Control::Nested => 0,
        Control::Threaded => 1,
    };
    let exec = ExecOptions::jit().tier_hooks(&tables[form], start);
    match start {
        // As the library: a function whose code ends leaves its mark for the records too.
        TierStart::Sampled => exec.feedback(ep9_vm::Feedback::WINDOW),
        _ => exec,
    }
}

/// Runs the scripts `src` one after the other in one isolate: the sum of their values, and what the hook
/// saw after each one.
fn run_scripts(
    dispatch: Dispatch,
    exec: ExecOptions,
    src: &[String],
) -> Result<(i32, Vec<Seen>), String> {
    run_scripts_then(dispatch, exec, src, || {})
}

/// [`run_scripts`], and `end` before the isolate goes.
fn run_scripts_then(
    dispatch: Dispatch,
    exec: ExecOptions,
    src: &[String],
    end: impl FnOnce(),
) -> Result<(i32, Vec<Seen>), String> {
    let config = IsolateConfig {
        dispatch,
        ..IsolateConfig::default()
    };
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    let (mut sum, mut saw) = (0i32, Vec::new());
    for src in src {
        let unit =
            ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
                .expect("the script compiles");
        let v = iso
            .with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()))
            .map_err(|e| e.message)?;
        sum = sum.wrapping_mul(31).wrapping_add(v.ok_or("no int32")?);
        saw.push(SAW.with_borrow(Seen::clone));
    }
    end();
    Ok((sum, saw))
}

/// [`run_tier`] with the forced tier.
fn run_capped(dispatch: Dispatch, cap: usize, src: &[String]) -> (Vec<Seen>, [u64; 5]) {
    run_tier(dispatch, TierStart::FirstEntry, cap, src)
}

/// Runs `src` in T0 and in T1 with the cap `cap`, checks that the results are equal, and gives what the
/// hook saw after each script and the change of the counts of the rounds.
fn run_tier(
    dispatch: Dispatch,
    start: TierStart,
    cap: usize,
    src: &[String],
) -> (Vec<Seen>, [u64; 5]) {
    let (t0, t1) = (src.to_vec(), src.to_vec());
    let want = guarded(move || run_scripts(dispatch, ExecOptions::jit(), &t0)).expect("T0");
    let (before, hold) = (ROUNDS.totals(), HOLD.get());
    let got = guarded(move || {
        HOLD.set(hold);
        CAP.set(cap);
        SAW.set(Seen::default());
        run_scripts(dispatch, capped_tier(dispatch, start), &t1)
    })
    .expect("T1");
    assert_eq!(got.0, want.0, "{dispatch:?}: T1 against T0");
    let after = ROUNDS.totals();
    (got.1, core::array::from_fn(|i| after[i] - before[i]))
}

/// A build with no optimization of `ep9_vm`: the frame of its interpreter has 280 KB with old
/// addresses in it, so some chunks stay there that nothing uses.
const NO_OPT: bool = cfg!(debug_assertions);

/// A debug build has no tail calls, so a long loop needs the match loop there.
const DISPATCHES: &[Dispatch] = if NO_OPT {
    &[Dispatch::Match]
} else {
    &[Dispatch::Match, Dispatch::Sibling]
};

/// Scripts that add the functions `ids` to the array `fs`, 500 in each script: the code of a script that
/// makes thousands of functions fills chunks, and the script holds it while it runs.
fn functions(ids: Range<usize>) -> Vec<String> {
    let mut all = Vec::new();
    for from in ids.clone().step_by(500) {
        let (mut src, mut list) = (String::new(), String::new());
        for i in from..(from + 500).min(ids.end) {
            let _ = writeln!(
                src,
                "function f{i}(x) {{ let s = x + {i}; if (s > 5) {{ s = s - 1; }} else {{ s = s + 1; }} return s; }}"
            );
            let _ = write!(list, "f{i},");
        }
        all.push(format!("{src}fs.push({list}); 0;"));
    }
    all
}

/// Each function runs 2 times, one after the other. The last ones get T1 code as the first ones do,
/// and the code memory stays below the cap.
#[test]
fn functions_one_after_the_other_get_code_below_the_cap() {
    let _l = lock();
    let n = if NO_OPT { 8_000 } else { 40_000 };
    let mut src = vec!["var fs = []; 0;".to_string()];
    src.extend(functions(0..n));
    for (from, to) in [(0, n - 100), (n - 100, n)] {
        src.push(format!(
            "r = 0; for (let i = {from}; i < {to}; i++) {{ r = (r + fs[i](1)) | 0; r = (r + fs[i](2)) | 0; }} r;"
        ));
    }
    let cap = 8 * CHUNK_LEN;
    for &dispatch in DISPATCHES {
        let refused = report().refused[usize::from(CAUSE_SPACE)];
        let (saw, [rounds, ended, chunks, _, later]) = run_capped(dispatch, cap, &src);
        let [.., most, last] = &saw[..] else {
            unreachable!()
        };
        let got = last.got.len();
        let what = format!(
            "{dispatch:?}: rounds={rounds} ended={ended} chunks={chunks} later={later} most={} \
             got={got} of {n}, {} before the last 100",
            last.most,
            most.got.len()
        );
        let after = report().refused[usize::from(CAUSE_SPACE)];
        assert_eq!(after, refused, "{what}: no refusal for ever");
        assert!(last.most > cap / 2 && last.most <= cap, "{what}");
        assert!(rounds > 0 && ended > chunks, "{what}");
        if NO_OPT {
            // Old words can hold more and more chunks (see `NO_OPT`), and then the last functions wait. But
            // functions got code after the memory was full, a chunk of them or more (200): there was room only
            // because a chunk went.
            let full = last.full.expect("a round, which only looks");
            assert!(
                chunks > 0 && got >= full + 200,
                "{what}, {full} at the first round"
            );
        } else {
            // The first round only looks, and 65 functions wait. A later one makes 1/8 of the cap free, which
            // is 1 chunk.
            assert!(later >= 65 && 10 * chunks >= 9 * rounds, "{what}");
            assert!(ended >= 200 * chunks, "{what}");
            assert!(got + 80 > n && got - most.got.len() > 95, "{what}");
        }
    }
}

/// A chunk goes when the next one in memory stays. The end of its range is the entry of the first function
/// there, which the stack names here ([`ends`]). The running script holds a chunk too, and so do 1 or 2 old
/// words of the stack: with 16 chunks some others are left that can go.
#[test]
fn a_chunk_goes_beside_one_that_stays() {
    let _l = lock();
    let n = 14_000;
    let mut src = vec!["var fs = []; 0;".to_string()];
    src.extend(functions(0..n));
    src.push(format!(
        "r = 0; for (let i = 0; i < {n}; i++) {{ r = (r + fs[i](1)) | 0; r = (r + fs[i](2)) | 0; }} r;"
    ));
    for &dispatch in DISPATCHES {
        HOLD.set(true);
        let (saw, counts) = run_capped(dispatch, 16 * CHUNK_LEN, &src);
        HOLD.set(false);
        let last = saw.last().expect("a script");
        let (beside, got) = (last.beside, last.got.len());
        let what = format!("{dispatch:?}: {counts:?} beside={beside}, {got} of {n}");
        println!("{what}");
        // (Old words can hold all chunks in a build with no optimization.)
        assert!(NO_OPT || beside >= 4, "{what}");
    }
}

/// `a0` calls `b0`, `b0` calls `c0` through a conversion (a native level), and `c0` runs functions until
/// rounds have come. The code of the 3 stays while they are on the stack, and they return into it, or throw
/// through it. The chunks of 3 other such groups, which wait, go. (Old words on the native stack can hold
/// chunks too, so not all 3 must go.) Then all of them run in T0, and in new code when they are hot.
#[test]
fn code_with_a_frame_stays() {
    let _l = lock();
    let calls = |k: usize| {
        format!(
            "function c{k}(x, to) {{ let r = 0; for (let i = 0; i < to; i++) {{ r = (r + fs[i](1)) | 0; r = (r + fs[i](2)) | 0; }} if (x === 2) throw r; return r + x; }}
             function b{k}(x, to) {{ const o = {{ valueOf() {{ return c{k}(x, to); }} }}; return o + 1; }}
             function a{k}(x, to) {{ try {{ return b{k}(x, to) + 1; }} catch (e) {{ return e + 2; }} }}
             var r = 0; for (let i = 0; i < 4; i++) r = (r + a{k}(i, 1)) | 0; r;"
        )
    };
    let cap = 12 * CHUNK_LEN;
    let hot = if NO_OPT { 20_000 } else { 400_000 };
    for &dispatch in DISPATCHES {
        for x in [1, 2] {
            let mut src = vec!["var fs = [(x) => x]; 0;".to_string()];
            // The place of the script of each group, with the code of other scripts between them.
            let at = [0, 1, 2, 3].map(|k| {
                src.push(calls(k));
                src.extend(functions(1 + k * 3_000..1 + (k + 1) * 3_000));
                src.len() - 7
            });
            let ready = src.len() - 1;
            src.push(format!("a0({x}, 12000)"));
            let held = src.len() - 1;
            src.push(format!(
                "var t = 0; for (let i = 0; i < {hot}; i++) t = (t + a0(i & 3, 1) + a1(i & 3, 1) + a2(i & 3, 1) + a3(i & 3, 1)) | 0; t;"
            ));
            let (saw, [rounds, ended, chunks, again, _]) = run_capped(dispatch, cap, &src);
            let of = |k: usize| *saw[at[k]].chunks.last().expect("a chunk");
            let what = format!(
                "{dispatch:?} {x}: rounds={rounds} ended={ended} chunks={chunks} again={again} most={}",
                saw[ready].most
            );
            // Each group has its own chunk, and no round came before the 3 frames.
            assert!(
                saw[ready].most < cap && (0..3).all(|k| of(k) != of(k + 1)),
                "{what}"
            );
            assert!(
                rounds > 0 && saw[held].got.len() > saw[ready].got.len(),
                "{what}"
            );
            // The last offer of the script comes from `c0`, below the 3 frames.
            assert!(saw[held].chunks.contains(&of(0)), "{what}");
            // The 4 functions of a group or more got new code.
            assert!(NO_OPT || again >= 4, "{what}");
        }
    }
}

/// A throw leaves the code of `spin`, and its loop comes back into the code at the next poll. Then it runs new
/// functions until rounds have come. The code of `spin` stays, as its frame names it, and the loop goes on in it;
/// also after 1 more throw.
#[test]
fn code_that_a_loop_came_into_stays() {
    let _l = lock();
    let n = 12_000;
    let mut src = vec![
        "var fs = []; var r = 0;
         function spin(n, a, b) {
             let r = 0;
             for (let i = 0; i < n; i++) {
                 try { if (i === 5 || i === 60000) throw i; r = (r ^ i) | 0; } catch (e) { r = (r + e) | 0; }
                 if (i >= 30000 && i % 8 === 0) r = (r + fs[(i - 30000) / 8](i)) | 0;
             }
             return r;
         } 0;"
            .to_string(),
    ];
    src.extend(functions(0..n));
    src.push(format!("spin({}, 0, 0);", 30_000 + 8 * n));
    for &dispatch in DISPATCHES {
        let entered = ENTERED.load(Ordering::Relaxed);
        let (saw, [rounds, ended, ..]) = run_capped(dispatch, 8 * CHUNK_LEN, &src);
        let entered = ENTERED.load(Ordering::Relaxed) - entered;
        let last = saw.last().expect("a script");
        let what = format!("{dispatch:?}: rounds={rounds} ended={ended} entered={entered}");
        assert!(rounds > 0 && ended > 0, "{what}");
        assert_eq!(with_code(last, 3), (1, 1), "{what}: the code of `spin`");
        let want = if dispatch == Dispatch::Match { 0 } else { 2 };
        assert_eq!(entered, want, "{what}");
    }
}

/// A function with 1 loop over the objects of `o`, and a part that never runs with most of its T1 text (62 to
/// 83 KB). So 6 to 8 of them fill a chunk, and the tests here count on 6 at least. Form T on x86-64 has the
/// longest text for a named load: 114 bytes. `extra` more parameters tell groups of such functions apart.
fn large(dispatch: Dispatch, name: &str, extra: &str) -> String {
    let form_t = control_for(dispatch) == Control::Threaded;
    let loads = match (form_t, cfg!(target_arch = "x86_64")) {
        (true, true) => 600,
        (true, false) => 1060,
        (false, true) => 700,
        (false, false) => 1064,
    };
    let rare: String = (0..loads).map(|i| format!("o.p{i};")).collect();
    format!(
        "function {name}(o, n{extra}) {{ let s = 1, p = o.list; for (let i = 0; i < n; i++) {{ s = (s + p.a * 3 + p.b) & 0xffff; p = p.next; }} if (o.rare) {{ {rare} }} return s; }}"
    )
}

/// Defines `n` [`large`] functions with `extra` in the array `name`, and `run_name(laps)`, which runs them in
/// turn.
fn group(dispatch: Dispatch, name: &str, extra: &str, n: usize) -> String {
    let all: Vec<_> = (0..n).map(|k| format!("{name}{k}")).collect();
    let src: String = (all.iter())
        .map(|f| large(dispatch, f, extra) + "\n")
        .collect();
    format!(
        "{src} var {name} = [{}]; function run_{name}(laps) {{ let r = 0; for (let l = 0; l < laps; l++) for (let k = 0; k < {n}; k++) r = (r * 3 + {name}[k](o, 20000)) | 0; return r; }} 0;",
        all.join(",")
    )
}

/// The list that a [`large`] function reads.
const LIST: &str = "var o = { rare: 0, list: { a: 1, b: 2, next: { a: 5, b: 6, next: null } } }; o.list.next.next = o.list; 0;";

/// The functions of `saw` with `params` parameters: how many got code, and how often.
fn with_code(saw: &Seen, params: u32) -> (usize, usize) {
    let mut ids: Vec<_> = (saw.got.iter().filter(|g| g.0 == params))
        .map(|g| g.1)
        .collect();
    let often = ids.len();
    ids.sort_unstable();
    ids.dedup();
    (ids.len(), often)
}

/// The sampled tier. The code of 3 groups ends while other functions run, and when they run again they get
/// new code. The function `find` of a group has its gain on the way out of its loop. `pays` sees that at its
/// first question only, in form T.
#[test]
#[cfg_attr(debug_assertions, ignore = "too slow: 100 million passes of a loop")]
fn functions_whose_code_ended_get_code_again() {
    let _l = lock();
    let tree = |k: usize| {
        format!(
            "class Node{k} {{ constructor(k) {{ this.k = k; this.l = this.r = null; }} }}
             function find{k}(n, k, a, b, c) {{ for (;;) {{ if (k === n.k) return n.k & 7;
               if (k < n.k) {{ if (!n.l) {{ n.l = new Node{k}(k); new Node{k}(k); new Node{k}(k); return 1; }} n = n.l; }}
               else {{ if (!n.r) {{ n.r = new Node{k}(k); new Node{k}(k); new Node{k}(k); return 2; }} n = n.r; }} }} }}
             function trees{k}(n) {{ let s = 0, x = 7, root = new Node{k}(4096); for (let i = 0; i < n; i++) {{ x = (x * 4801 + 283) & 8191; s = (s + find{k}(root, x)) & 1023; }} return s; }}
             r = 0; for (let i = 0; i < 40; i++) r = (r * 3 + trees{k}(10000)) | 0; r;"
        )
    };
    for &dispatch in DISPATCHES {
        let mut src = vec![LIST.to_string(), "var r = 0; 0;".to_string()];
        for k in 0..3 {
            // More than a chunk of code, so the next group has its code in another one.
            src.push(tree(k));
            src.push(group(dispatch, &format!("a{k}"), ", x", 8));
            src.push(format!("run_a{k}(8)"));
        }
        src.push(group(dispatch, "b", "", 60));
        src.push("run_b(60)".to_string());
        let ended = src.len() - 1;
        src.push(
            "r = 0; for (let l = 0; l < 300; l++) { for (const f of [run_a0, run_a1, run_a2]) r = (r * 3 + f(1)) | 0;
             if (l % 4 === 0) for (const f of [trees0, trees1, trees2]) r = (r * 3 + f(10000)) | 0; } r;"
                .to_string(),
        );
        let (saw, counts) = run_tier(dispatch, TierStart::Sampled, 4 * CHUNK_LEN, &src);
        let last = saw.last().expect("a script");
        let [find, a] =
            [5, 3].map(|params| (with_code(&saw[ended], params), with_code(last, params)));
        let what = format!("{dispatch:?}: {counts:?} find={find:?} a={a:?}");
        println!("{what}");
        let trees = usize::from(control_for(dispatch) == Control::Threaded) * 3;
        // Each of them got code once. Then the hottest ones, `find`, get code again, and some of the others: a
        // round makes room for a chunk only, and 64 asks go by before the next one.
        assert_eq!((find.0, a.0), ((trees, trees), (24, 24)), "{what}");
        assert!(find.1.1 + 1 >= 2 * trees && a.1.1 >= 24 + 4, "{what}");
    }
}

/// The sampled tier. More code than the cap runs in turn: most of it stays. If all code that looks cold went
/// at a round, each function would get code 3 times and more.
#[test]
#[cfg_attr(debug_assertions, ignore = "too slow: 100 million passes of a loop")]
fn code_above_the_cap_that_runs_in_turn_mostly_stays() {
    let _l = lock();
    let (cap, n) = (8 * CHUNK_LEN, 76);
    for &dispatch in DISPATCHES {
        let src = [
            LIST.to_string(),
            group(dispatch, "a", "", n),
            "run_a(30)".to_string(),
        ];
        let (saw, counts) = run_tier(dispatch, TierStart::Sampled, cap, &src);
        let (got, often) = with_code(&saw[2], 2);
        let what = format!("{dispatch:?}: {counts:?} {got} of {n} got code, {often} times");
        println!("{what}");
        // If this fails, the text of a named load has another size: change the number of loads in `large`.
        let fit = saw[2].full.expect("a round, which only looks") / 8;
        assert!((6..=9).contains(&fit), "{what}: {fit} fill a chunk");
        assert!(counts[0] > 0 && got > n / 2 && often < n * 3 / 2, "{what}");
    }
}

/// The sampled tier. Code fills the memory and never runs again: the look of the first round makes it cold,
/// so it goes in the next ones. The functions that found no room are not refused: they wait, and get code
/// then.
#[test]
#[cfg_attr(debug_assertions, ignore = "too slow: 100 million passes of a loop")]
fn functions_that_found_no_room_get_code_when_other_code_is_cold() {
    let _l = lock();
    let (cap, n) = (8 * CHUNK_LEN, 40);
    for &dispatch in DISPATCHES {
        let src = [
            LIST.to_string(),
            group(dispatch, "a", "", 48),
            "run_a(8)".to_string(),
            group(dispatch, "b", ", x", n),
            "run_b(200)".to_string(),
        ];
        let (saw, counts) = run_tier(dispatch, TierStart::Sampled, cap, &src);
        let (got, often) = with_code(&saw[4], 3);
        let waits = &saw[4].waits;
        let later = saw[4].got.len() - saw[4].full.expect("a round, which only looks");
        let what = format!(
            "{dispatch:?}: {counts:?} {got} of {n} got code, {often} times, {later} after the first round, {} waits",
            waits.len()
        );
        println!("{what}");
        // The code of 2 chunks at least, and 64 asks go by before each one.
        assert!(later >= 8 && waits.len() > 128, "{what}");
        // The hotness starts at 0 again. The function has 1 end: no code was made and thrown away, or once.
        let wait = |w: &TierWord| {
            (w.state(), w.hotness()) == (TierState::Idle, 0) && matches!(w.ends(), 1..=2)
        };
        assert!(waits.iter().all(wait), "{what}: {waits:?}");
    }
}

/// One isolate on each of many threads: each one gets code memory, keeps to its share, and gives it back.
/// Together they stay below 96 MiB, or 2 MiB for each isolate.
#[test]
fn isolates_on_many_threads_share_the_code_memory() {
    let _l = lock();
    let (threads, n) = if NO_OPT { (16, 2_000) } else { (64, 4_000) };
    /// The code memory of all isolates of this test, and the most of it.
    static ALL: AtomicIsize = AtomicIsize::new(0);
    static MOST: AtomicIsize = AtomicIsize::new(0);
    /// All isolates have their state from here on, and all have it still at the end: each one knows its
    /// share.
    static ALL_HERE: std::sync::OnceLock<Barrier> = std::sync::OnceLock::new();
    thread_local! { static MINE: Cell<isize> = const { Cell::new(0) }; }
    static HOOKS: TierHooks = TierHooks {
        on_hot: |cx, f, _| {
            let first = cx.state().is_none();
            capped(cx, f, None, Control::Nested);
            let state = cx.state().as_deref();
            let tier = state.and_then(|s| s.downcast_ref::<IsolateTier>());
            let now = tier.map_or(0, |t| t.committed()) as isize;
            let all = ALL.fetch_add(now - MINE.get(), Ordering::Relaxed) + now - MINE.replace(now);
            MOST.fetch_max(all, Ordering::Relaxed);
            if first {
                ALL_HERE.get().expect("the barrier").wait();
            }
        },
        on_osr: |_, _, _| 0,
        on_invalidate: |_, _| {},
    };
    let _ = ALL_HERE.set(Barrier::new(threads));
    let mut src = vec!["var fs = []; 0;".to_string()];
    src.extend(functions(0..n));
    src.push(format!(
        "r = 0; for (let i = 0; i < {n}; i++) {{ r = (r + fs[i](1)) | 0; r = (r + fs[i](2)) | 0; }} r;"
    ));
    let t0 = src.clone();
    let want = on_stack(16, 60, move || {
        run_scripts(Dispatch::Match, ExecOptions::jit(), &t0)
    });
    let want = want.expect("T0").0;
    let seen: Vec<Seen> = std::thread::scope(|s| {
        let one = |_| {
            let src = src.clone();
            s.spawn(move || {
                let got = on_stack(16, 240, move || {
                    CAP.set(crate::vm::ISOLATE_CODE_CAP);
                    let exec = ExecOptions::jit().tier_hooks(&HOOKS, TierStart::FirstEntry);
                    run_scripts_then(Dispatch::Match, exec, &src, || {
                        ALL_HERE.get().expect("the barrier").wait();
                    })
                });
                let (sum, mut saw) = got.expect("T1");
                assert_eq!(sum, want, "T1 against T0");
                saw.pop().expect("a script")
            })
        };
        let all: Vec<_> = (0..threads).map(one).collect();
        all.into_iter()
            .map(|t| t.join().expect("a thread"))
            .collect()
    });
    let share = crate::vm::share(crate::vm::ISOLATE_CODE_CAP, threads);
    let most = MOST.load(Ordering::Relaxed);
    let got: Vec<_> = seen.iter().map(|s| (s.most >> 10, s.got.len())).collect();
    let what = format!("most={most} (KiB, functions with code)={got:?}");
    println!("{what}");
    assert!(seen.iter().all(|s| s.most <= share), "{what}");
    assert!(most as usize <= (96 << 20).max(threads * share), "{what}");
    if !NO_OPT {
        // More code than the share: a round ran in each isolate.
        assert!(got.iter().all(|&(_, n_got)| n_got > n / 10 * 9), "{what}");
    }
}
