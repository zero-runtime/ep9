//! Which functions the sampled tier compiles (H38 D8): the ones whose T1 text costs less than
//! their bytecode in T0. The forced tier does not ask: it compiles every function.
//!
//! T1 text wins the dispatch and the decode of each instruction that it runs inline. It loses
//! at each table call (a step entry, a construct, a call of a host function) and at an entry
//! through the dispatch. So a function made of table calls is faster in T0, and so is a
//! 5-instruction getter that Rust calls.
//!
//! ```text
//! sample (a poll) -> the hotness is 2, 4, 8, ..  no -> wait for the next sample
//!                 -> pays(f, reason)             no -> T0; the next samples ask again, with
//!                 -> compile (`crate::t1`)             more feedback in the vector
//!
//! gain = sum over the instructions, x 8 per loop around them     form T      form N
//!          inline with no miss path (a move, a constant, a jump)  + MOVE      + MOVE
//!          inline, no miss in the feedback                        + INLINE    + INLINE
//!          table call (step, family, miss)                        - STEP      - STEP
//!          table call that runs the T0 fast body                  - LEAN      - LEAN
//!          a megamorphic site                                     - MEGA      - MEGA
//!          a private name in the stub cache                       + INLINE    + INLINE
//!          a getter or a setter with bytecode                     - ACCESSOR  - STEP
//!            before the hotness ACCESSOR_HOT                      - STEP      - STEP
//!          the class field initializer                            + FIELDS    - STEP
//!          construct, call of a host function                     - STEP      - CALL_N
//!          another call                                           - CALL      - CALL_N
//!        0 for a basic block whose sites have no record, if a named or global one is among them
//! pays = no function of more than SIZE_MAX bytes
//!        gain >= 0          the caller has T1 code (form T): its call is direct
//!        gain >= CONSTRUCT  the same for the construct of a class
//!                           a loop poll before the 8th call: 1 call runs thousands of passes
//!        gain >= DISPATCH   each other sample (form N: DISPATCH_N)
//! ```
//!
//! A weight is the instructions retired that T1 saves or loses against T0 with the same records, from
//! loops with 1 kind of instruction on aarch64 and x86-64. The JetStream rows then picked the value
//! inside the range of a class (steps cost 70 to 140) and the 2 bounds, on x86-64 by their time. The
//! numbers of form N come from the same rows under `--dispatch=match`, where form N runs on every host.
//!
//! The feedback does not say how often a block runs, and a block with no named or global site says
//! nothing. So a rare case of a hot loop still counts as if it ran in each pass, and the gain of a very
//! large function says nothing at all: 1 run takes a small part of it, and its text costs memory and
//! time (`SIZE_MAX`).

use ep9_baseline::{Class, Control, Miss, Seam, class_of};
use ep9_bytecode::{Instruction, Opcode, OpcodeFlags as F, RuntimeId};
use ep9_vm::IsolateConfig;
use ep9_vm::tier::{FunctionRef, HotReason, SiteUse};

/// A move, a constant, a jump.
const MOVE: i64 = 5;
/// An operator or an access that hits.
const INLINE: i64 = 15;
/// A table call: the call seam, the entry, the frame of the cold body.
const STEP: i64 = 90;
/// A table call that needs no cold body: the entry runs the T0 fast body.
const LEAN: i64 = 15;
/// A megamorphic site. T1 text asks the stub cache itself, so a hit is a gain, but such a site misses
/// often. As a gain it gave code to functions whose programs then lost time (up to 4%), and no program
/// won.
const MEGA: i64 = 40;
/// A getter or a setter: form T pushes the frame, as for a call, and the site asks 1 table entry.
const ACCESSOR: i64 = 10;
/// The hotness from which an accessor counts as [`ACCESSOR`], and not as a table call. The gain of a
/// function that needs this is small, so its code pays late: with it from the second sample on, a short
/// program lost 2% of its time.
const ACCESSOR_HOT: u32 = 16;
/// The class field initializer in form T. T0 calls it from Rust.
const FIELDS: i64 = 200;
/// A call in form T, on the side of the caller.
const CALL: i64 = 10;
/// A call or a construct in form N: 2 table calls (`record_call`, `call_any`), then a call from
/// Rust. About half of its cost, as many calls of a hot function are in a path that seldom runs.
const CALL_N: i64 = 280;
/// The entry and the return through the dispatch and the ENTER stub, from Rust (from T0: 50). A
/// direct call needs no gain: T1 text pays more for a callee in T0 than for one with code. The
/// x86-64 machines need more time for these jumps than the instructions say: with 130 some rows are
/// 5% to 8% slower.
const DISPATCH: i64 = if cfg!(target_arch = "x86_64") {
    500
} else {
    130
};
/// The same in form N, where Rust makes the call: 2 times its cost from T0. The T0 that gave it
/// (`--dispatch=match`) is slower than the T0 of the hosts that need form N.
const DISPATCH_N: i64 = 1000;
/// The construct of a class from form T code: the entry is direct, but the return goes through the stub
/// frame of the construct and the dispatch.
const CONSTRUCT: i64 = 100;
/// The most bytecode of a function with code.
const SIZE_MAX: usize = 16 << 10;
/// The flag bit of a class constructor ([`FunctionRef::flags`]).
const CLASS_CONSTRUCTOR: u32 = 64;
/// The flags operand of a `DefineKeyedOwnProperty` that adds a private name.
const PRIVATE_FLAGS: i64 = ep9_vm::layout::DEFINE_PRIVATE_FLAGS as i64;
/// Each loop around an instruction counts as this many passes.
const LOOP: i64 = 8;
/// The loops that count: more change no choice.
const DEPTH_MAX: u32 = 4;

/// True if a sample with the reason `reason` compiles `f` to code of the form `control` (the
/// module docs). `f` has a vector.
pub(crate) fn pays(f: FunctionRef<'_>, reason: HotReason, control: Control) -> bool {
    // The entry code of a unit runs once, and T1 code starts at the next call. The first sample
    // decides nothing: a function with few calls gets its vector right before it, so each site
    // would count as inline, and many functions never get a second one.
    let hotness = f.tier().hotness();
    if f.function_id() == 0 || hotness < 2 || !hotness.is_power_of_two() {
        return false;
    }
    if f.bytecode().len() > SIZE_MAX {
        return false;
    }
    let few_calls = f.calls() < IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD;
    let bound = match control {
        // Only a construct calls a class constructor.
        _ if reason == HotReason::CallPoll && f.flags() & CLASS_CONSTRUCTOR != 0 => CONSTRUCT,
        _ if reason == HotReason::CallPoll => 0,
        _ if reason == HotReason::LoopPoll && few_calls => 0,
        Control::Threaded => DISPATCH,
        Control::Nested => DISPATCH_N,
    };
    gain(f, control) >= bound
}

/// The gain of one run of `f` in the form `control` (the module docs).
fn gain(f: FunctionRef<'_>, control: Control) -> i64 {
    let hot = f.tier().hotness() >= ACCESSOR_HOT;
    let accessor = if hot { ACCESSOR } else { STEP };
    let (construct, host, call, accessor, fields) = match control {
        Control::Threaded => (STEP, STEP, CALL, -accessor, FIELDS),
        Control::Nested => (CALL_N, CALL_N, CALL_N, -STEP, -STEP),
    };
    // The jump targets in order. The bytecode of a loop is one range from its header, the target of
    // the one jump that goes back, to that `JumpLoop`.
    let mut targets: Vec<(u32, bool)> = f
        .instructions()
        .filter_map(|i| i.jump_target().map(|to| (to, to <= i.offset)))
        .collect();
    targets.sort_unstable();
    let mut targets = targets.into_iter().peekable();

    let (mut total, mut depth) = (0i64, 0u32);
    let mut block = Block::default();
    for insn in f.instructions() {
        while let Some((_, header)) = targets.next_if(|t| t.0 <= insn.offset) {
            total = total.saturating_add(core::mem::take(&mut block).gain());
            depth += u32::from(header);
        }
        let used = f.site_use(&insn);
        let weight = match (class_of(insn.opcode), used) {
            // The text has the add of a private name only (the flags are part of the opcode's class).
            (Class::Inline(_), _) if insn.opcode == Opcode::DefineKeyedOwnProperty => {
                if insn.operand(2) == PRIVATE_FLAGS && f.private_site(&insn) {
                    INLINE
                } else {
                    -STEP
                }
            }
            (Class::Inline(_), SiteUse::Megamorphic) => -MEGA,
            (Class::Inline(_), SiteUse::Step) if f.accessor_site(&insn) => accessor,
            (Class::Inline(_), SiteUse::Step) if f.private_site(&insn) => INLINE,
            (Class::Inline(_), SiteUse::Step | SiteUse::Unused) => -STEP,
            (Class::Inline(Miss::None), _) => MOVE,
            (Class::Inline(_), _) => INLINE,
            (Class::Step, _) if is_lean(insn.opcode) => -LEAN,
            (Class::Step, _) if runs_initializer(&insn) => fields,
            (Class::Family(_) | Class::Step, _) => -STEP,
            (Class::Seam(Seam::Construct), _) => -construct,
            (Class::Seam(Seam::Call { .. }), SiteUse::Step) => -host,
            (Class::Seam(Seam::Call { .. }), _) => -call,
            (Class::Seam(_) | Class::Prefix, _) => 0,
        };
        block.add(weight * LOOP.pow(depth.min(DEPTH_MAX)), used);
        let flags = insn.opcode.info().flags;
        if [F::JUMP, F::SWITCH, F::TERMINATOR]
            .iter()
            .any(|&f| flags.contains(f))
        {
            total = total.saturating_add(core::mem::take(&mut block).gain());
        }
        let back = insn.jump_target().is_some_and(|to| to <= insn.offset);
        depth -= u32::from(back);
    }
    total.saturating_add(block.gain())
}

/// The call of the class field initializer, for which form T pushes a frame.
fn runs_initializer(insn: &Instruction<'_>) -> bool {
    insn.opcode == Opcode::CallRuntime
        && insn.operand(0) == RuntimeId::RunClassFieldsInitializer as i64
}

/// The class S opcodes whose step runs the T0 fast body to its end.
fn is_lean(op: Opcode) -> bool {
    matches!(
        op,
        Opcode::TypeOf | Opcode::StaGlobal | Opcode::CreateObjectLiteral
    )
}

/// The sum over a basic block, and what its sites say about its runs.
#[derive(Default)]
struct Block {
    sum: i64,
    /// A site has a record.
    ran: bool,
    /// A site that keeps a record of its runs has none.
    unused: bool,
}

impl Block {
    fn add(&mut self, weight: i64, used: SiteUse) {
        self.sum = self.sum.saturating_add(weight);
        self.unused |= used == SiteUse::Unused;
        self.ran |= !matches!(used, SiteUse::Unused | SiteUse::Plain);
    }

    /// 0 for a block that never ran: an error path, a case that this program does not have. In a
    /// block that ran, a site with no record has a case that no IC keeps, which is a table call.
    fn gain(self) -> i64 {
        if self.unused && !self.ran {
            0
        } else {
            self.sum
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use ep9_baseline::Control;
    use ep9_vm::tier::{FunctionRef, HotReason, TierCx, TierHooks, TierStart, TierState};
    use ep9_vm::{Dispatch, ExecOptions, Isolate, IsolateConfig};

    use super::{CONSTRUCT, DISPATCH, DISPATCH_N, gain};

    /// One sample: the name of the function, the reason, its gain, and its state after the hook.
    type Sample = (String, HotReason, i64, TierState);

    thread_local! {
        static SAMPLES: RefCell<Vec<Sample>> = const { RefCell::new(Vec::new()) };
    }

    /// The library hook of the sampled tier, then the record of the sample.
    fn sampled(cx: &mut TierCx<'_>, f: FunctionRef<'_>, reason: HotReason, control: Control) {
        let gain = if f.has_vector() { gain(f, control) } else { 0 };
        (crate::t1::hooks(false, control).on_hot)(cx, f, reason);
        let text = format!("{f:?}");
        let name = text.split('"').nth(1).unwrap_or_default().to_owned();
        SAMPLES.with(|s| s.borrow_mut().push((name, reason, gain, f.tier().state())));
    }

    static NESTED: TierHooks = TierHooks {
        on_hot: |cx, f, reason| sampled(cx, f, reason, Control::Nested),
        on_osr: |_, _, _| 0,
        on_invalidate: |_, _| {},
    };
    static THREADED: TierHooks = TierHooks {
        on_hot: |cx, f, reason| sampled(cx, f, reason, Control::Threaded),
        on_osr: |_, _, _| 0,
        on_invalidate: |_, _| {},
    };

    /// The completion value of `src` as an int32 with `exec` under `dispatch`.
    fn run(dispatch: Dispatch, exec: ExecOptions, src: &str) -> i32 {
        let config = IsolateConfig {
            dispatch,
            ..IsolateConfig::default()
        };
        let mut iso = Isolate::new_with(config, exec).expect("an isolate");
        iso.register_host_function("host", 1, |_, _, _, new_target| Ok(new_target));
        iso.register_host_function("symbol", 0, |cx, _, _, undefined| {
            Ok(cx.new_symbol(undefined)?.into())
        });
        let unit =
            ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
                .expect("the script compiles");
        iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()))
            .expect("no throw")
            .expect("an int32")
    }

    const FORMS: [Control; 2] = [Control::Threaded, Control::Nested];

    /// 8 objects with 8 shapes.
    const MANY: &str = "const M = [{ v: 1 }, { a: 1, v: 1 }, { b: 1, v: 1 }, { c: 1, v: 1 },
                                   { d: 1, v: 1 }, { e: 1, v: 1 }, { f: 1, v: 1 }, { g: 1, v: 1 }];";

    /// The samples of `src` under the sampled tier with code of the form `control`, but the
    /// vector samples. Its result is the one of T0. `None`: this host has no form T.
    fn samples(control: Control, src: &str) -> Option<Vec<Sample>> {
        // The default of a debug build is the match loop too. Form T code never runs under it
        // (`the_library_form_follows_the_dispatch`), but the choice is the same; a release build
        // also runs the code.
        let (dispatch, table) = match control {
            Control::Nested => (Dispatch::Match, &NESTED),
            Control::Threaded => (Dispatch::DEFAULT, &THREADED),
        };
        if cfg!(windows) && control == Control::Threaded {
            return None;
        }
        crate::permit::grant_for_tests();
        let src = src.to_owned();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let want = run(dispatch, ExecOptions::jit(), &src);
                let exec = ExecOptions::jit().tier_hooks(table, TierStart::Sampled);
                let got = run(dispatch, exec, &src);
                assert_eq!(got, want, "the sampled tier against T0");
                let mut s = SAMPLES.with(RefCell::take);
                s.retain(|s| s.1 != HotReason::VectorMade);
                let _ = tx.send(s);
            })
            .unwrap();
        let s = rx.recv_timeout(std::time::Duration::from_secs(60));
        Some(s.expect("the time guard, or a failure in the thread"))
    }

    /// The samples of `name` in `s`; each test needs one at least.
    fn of<'a>(s: &'a [Sample], name: &str) -> Vec<&'a Sample> {
        let s: Vec<_> = s.iter().filter(|s| s.0 == name).collect();
        assert!(!s.is_empty(), "no sample of {name}");
        s
    }

    fn has_code(s: &[Sample], name: &str) -> bool {
        of(s, name).iter().any(|s| s.3 == TierState::Installed)
    }

    /// Each sample of `name` finds a loss, and the function stays Idle: a later one may ask again.
    fn loses(s: &[Sample], name: &str) -> bool {
        of(s, name)
            .iter()
            .all(|s| s.3 == TierState::Idle && s.2 < 0)
    }

    /// The poll of a loop with 1 call comes at the loop: the leaf has only the samples of the
    /// calls that take the last unit.
    #[test]
    fn a_leaf_of_a_loop_gets_code() {
        let Some(s) = samples(
            Control::Threaded,
            "function leaf(a, b) { return (((a ^ b) + (a & 7)) | 0) - ((b >> 3) + (a << 1)) | 0; }
             function loop(n) { let s = 1; for (let i = 0; i < n; i++) s = leaf(s, i); return s; }
             let r = 0; for (let k = 0; k < 20; k++) r = (r + loop(5000)) | 0; r;",
        ) else {
            return;
        };
        assert!(has_code(&s, "leaf") && has_code(&s, "loop"), "{s:?}");
    }

    /// Each call of form N goes through Rust: a function that does little but call gets code in
    /// form T only. A loop with no call gets code in both.
    #[test]
    fn a_function_of_calls_stays_in_t0_in_form_n() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
                 function mix(n) { let s = 0; for (let i = 0; i < n; i++) s = (s ^ i) & 1023; return s; }
                 let r = 0; for (let k = 0; k < 20; k++) r = (r + fib(18) + mix(5000)) | 0; r;",
            ) else {
                continue;
            };
            assert!(has_code(&s, "mix"), "{control:?}: {s:?}");
            if control == Control::Threaded {
                assert!(has_code(&s, "fib"), "{s:?}");
            } else {
                assert!(loses(&s, "fib"), "{s:?}");
            }
        }
    }

    /// The first sample decides nothing: here the poll makes the vector, which has no feedback yet.
    /// The next one does.
    #[test]
    fn the_first_sample_decides_nothing() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "function doubles(n) {
                     let t = 0.5, s = 0;
                     for (let i = 0.5; i < n; i++) { t = t - 1; s = s + t; t = t + 2; s = s - 1; t = t - 1; }
                     return s;
                 }
                 function ints(n) { let s = 0; for (let i = 0; i < n; i++) s = (s ^ i) & 1023; return s; }
                 let r = 0; for (let k = 0; k < 4; k++) r = (r + doubles(30000) + ints(30000)) | 0; r;",
            ) else {
                continue;
            };
            let doubles = of(&s, "doubles");
            let gains: Vec<_> = doubles.iter().map(|s| s.2).collect();
            assert!(gains.len() > 2 && gains[0] >= 0, "{doubles:?}");
            assert!(gains[1..].iter().all(|&g| g < 0), "{doubles:?}");
            assert!(
                doubles.iter().all(|s| s.3 == TierState::Idle),
                "{doubles:?}"
            );
            let ints: Vec<_> = of(&s, "ints").iter().map(|s| s.3).collect();
            assert_eq!(ints, [TierState::Idle, TierState::Installed], "{control:?}");
        }
    }

    /// Rust calls a getter with a computed name: only the larger one pays for the entry through the
    /// dispatch, which costs more in form N and on x86-64. The small one gets code where the text
    /// calls it, which form T does for a plain name.
    #[test]
    fn a_call_from_rust_needs_a_larger_gain() {
        // No sum that leaves int32: the next `| 0` would convert a double.
        let rounds = |n: u32| -> String {
            (1..=n)
                .map(|k| {
                    format!(
                        "x = (x ^ (x >> {}) ^ (x << {})) & 65535;\n",
                        k % 9 + 1,
                        k % 7 + 1
                    )
                })
                .collect()
        };
        let (large, middle) = (rounds(30), rounds(3));
        for control in FORMS {
            let Some(s) = samples(
                control,
                &format!(
                    "const o = {{
                         v: 5,
                         get hash() {{ let x = this.v; {large} return x & 1023; }},
                         get middle() {{ let x = this.v; {middle} return x & 1023; }},
                         get small() {{ return ((this.v + 1) ^ 3) & 7; }},
                     }};
                     const HASH = 'hash', MIDDLE = 'middle', SMALL = 'small';
                     function loop(n) {{
                         let s = 0;
                         for (let i = 0; i < n; i++) {{
                             o.v = i & 255;
                             s = (s + o[HASH] + o[MIDDLE] + o[SMALL]) | 0;
                         }}
                         return s;
                     }}
                     let r = 0; for (let k = 0; k < 20; k++) r = (r + loop(5000)) | 0; r;"
                ),
            ) else {
                continue;
            };
            let small = of(&s, "get small");
            // The gains lie on the 2 sides of the bound, so the choice below shows the rule.
            assert!(of(&s, "get hash")[0].2 >= DISPATCH_N, "{s:?}");
            assert!((0..DISPATCH).contains(&small[0].2), "{small:?}");
            assert!(has_code(&s, "get hash"), "{s:?}");
            assert!(
                small.iter().all(|s| s.1 == HotReason::DispatchCall),
                "{small:?}"
            );
            assert!(!has_code(&s, "get small"), "{control:?}: {small:?}");
            let middle = of(&s, "get middle");
            assert!((130..500).contains(&middle[0].2), "{middle:?}");
            let pays = control == Control::Threaded && !cfg!(target_arch = "x86_64");
            assert_eq!(has_code(&s, "get middle"), pays, "{control:?}: {middle:?}");
        }
    }

    /// The same small leaf: T1 text that calls it gives it code, and a caller that stays in T0 (the
    /// entry code of the unit) does not. A small getter that polls at a call of its own gets none
    /// either: its frame names Rust as its caller.
    #[test]
    fn a_small_leaf_gets_code_only_below_t1_code() {
        let leaf = "(a, b) { return (a ^ b) & 1023; }";
        let Some(s) = samples(
            Control::Threaded,
            &format!(
                "function below{leaf}
                 function alone{leaf}
                 const o = {{ v: 3, get back() {{ return alone(this.v, 1); }} }};
                 function loop(n) {{ let s = 1; for (let i = 0; i < n; i++) s = below(s, i); return s; }}
                 let r = 0;
                 for (let k = 0; k < 20; k++) r = (r + loop(5000)) | 0;
                 for (let k = 0; k < 60000; k++) r = (r + alone(k, r)) | 0;
                 for (let k = 0; k < 60000; k++) r = (r + o.back) | 0;
                 r;"
            ),
        ) else {
            return;
        };
        // A debug build runs no form T code, so there the caller of `below` is a T0 frame; its
        // function has code from its first poll on.
        assert!(has_code(&s, "loop") && has_code(&s, "below"), "{s:?}");
        for name in ["alone", "get back"] {
            let alone = of(&s, name);
            assert!(!has_code(&s, name), "{alone:?}");
            assert!(
                alone
                    .iter()
                    .all(|s| s.1 == HotReason::DispatchCall && s.2 < DISPATCH),
                "{alone:?}"
            );
        }
    }

    /// The feedback counts: the same body gains with one kind of operand and loses with another.
    #[test]
    fn a_function_of_steps_stays_in_t0() {
        let six = |text: &str| (0..6).map(|_| text).collect::<Vec<_>>().join(" ");
        let body = |text: &str| format!("(x, y) {{ let r = 0; {} return r; }}", six(text));
        // The body, the arguments of a call that gains, the ones of a call that loses.
        let rows = [
            // An index of an Array; a name of an object.
            ("r = x[y];", "[1, 2], 1", "{ a: 1 }, 'a'"),
            // A constant operand is inline for int32 only.
            ("r = x + 1; y--;", "i, i", "i + .5, i + .25"),
            // `>>>` has no path for doubles. (Its result is an int32 here.)
            ("r = x >>> y;", "i, 1", "i + .5, 1.5"),
            // A number, a string.
            ("r = x < y;", "i, 2.5", "S[i & 1], 'b'"),
            // A getter in 1 of the 2 shapes of the site: the first one or the second one.
            ("r = x.v;", "O[i & 1]", "G[i & 1]"),
            ("r = x.v;", "O[i & 1]", "G[~i & 1]"),
            // More shapes than an IC keeps.
            ("r = x.v;", "O[i & 1]", "M[i & 7]"),
            // No IC keeps a load from a number, and the site before it shows that the block runs.
            ("r = y.v; r = x.v;", "A, A", "i, A"),
            // A function with bytecode, a host function.
            ("r = x(y) | 1;", "f, i", "host, i"),
        ];
        for (text, gains, loses_with) in rows {
            let Some(s) = samples(
                Control::Threaded,
                &format!(
                    "{MANY}
                     const A = {{ v: 1 }}, O = [A, {{ w: 1, v: 2 }}];
                     const G = [A, {{ get v() {{ return 3; }} }}], S = ['a', 'bc'];
                     const f = (a) => a;
                     function gains{0}
                     function steps{0}
                     function loop(n) {{
                         for (let i = 0; i < n; i++) {{ gains({gains}); steps({loses_with}); }}
                     }}
                     for (let k = 0; k < 40; k++) loop(2500);
                     1;",
                    body(text)
                ),
            ) else {
                return;
            };
            assert!(has_code(&s, "gains"), "{text}: {s:?}");
            // A call names its target in the first units after a poll only, so an early sample may
            // not know it (its gain is 90 then: too small for a T0 caller, and `loop` is none).
            let steps = of(&s, "steps");
            assert!(steps.last().unwrap().2 < 0, "{text}: {s:?}");
            assert!(text.contains("x(y)") || loses(&s, "steps"), "{text}: {s:?}");
        }
    }

    /// The operands that T1 text has a path for since its cold code is shared: ToInt32 of a
    /// double, strings in an equality test, a missing property, the add of a field.
    #[test]
    fn a_function_of_shared_routines_gets_code() {
        for (text, args) in [
            (
                "r = x | y; r = x ^ y; r = ~x; r = x << 2; r = x >> y;",
                "i + .5, i + .25",
            ),
            ("r = x === y; r = x == y;", "S[i & 1], S[i & 3]"),
            ("r = x.none;", "O[i & 1], 0"),
            // A table call with no cold body costs less than the operators around it gain.
            ("r = typeof x; r = x ^ y; r = typeof y; r = x | y;", "i, 3"),
            ("B = x; r = x ^ y; B = y; r = x | y;", "i, 3"),
            ("r = { v: x }; r = { v: y };", "i, i"),
            ("r = x.v; r = y ^ 3; r = y | 1;", "M[i & 7], i"),
            (
                "r = { }; r.a = x; r.b = y; r.c = x; r.d = y; r.e = x; r.f = y; r.g = x; r.h = y;",
                "i, i",
            ),
        ] {
            let Some(s) = samples(
                Control::Threaded,
                &format!(
                    "const O = [{{ v: 1 }}, {{ w: 1, v: 2 }}], S = ['a', 'bc', 'de', 'fgh'];
                     {MANY}
                     let B = 0;
                     function gains(x, y) {{ let r = 0; {text} return r; }}
                     function loop(n) {{ for (let i = 0; i < n; i++) gains({args}); }}
                     for (let k = 0; k < 40; k++) loop(2500);
                     1;"
                ),
            ) else {
                return;
            };
            assert!(has_code(&s, "gains"), "{text}: {s:?}");
        }
    }

    /// A global that the site saw in 2 states (a new global between them) is a table call.
    #[test]
    fn a_global_with_2_cases_is_a_step() {
        let body = "(x) { let r = GG; r = GG; r = GG; r = GG; return x; }";
        let Some(s) = samples(
            Control::Threaded,
            &format!(
                "var GG = 1;
                 function two{body}
                 function one{body}
                 for (let i = 0; i < 20; i++) two(i);
                 this.another = 1;
                 function loop(n) {{ for (let i = 0; i < n; i++) {{ one(i); two(i); }} }}
                 for (let k = 0; k < 40; k++) loop(2500);
                 1;"
            ),
        ) else {
            return;
        };
        assert!(has_code(&s, "one"), "{s:?}");
        assert!(loses(&s, "two"), "{s:?}");
    }

    /// A path that never ran does not count: here an error path with 5 table calls in a hot loop.
    /// The same path counts once it runs.
    #[test]
    fn a_path_that_never_ran_does_not_count() {
        for control in FORMS {
            let body = "(n, bad) {
                 let c = 0;
                 for (let i = 0; i < n; i++) {
                     if (i === bad) c = { v: LL, w: [`at ${i}`, `of ${n}`] }.v;
                     c = (c + i) & 1023;
                     c = (c ^ (c >> 3)) & 511;
                 }
                 return c;
             }";
            let Some(s) = samples(
                control,
                &format!(
                    "const LL = 1;
                     function never{body}
                     function once{body}
                     let r = 0;
                     for (let k = 0; k < 60; k++) r = (r + never(2300, -1) + once(3100, 7)) | 0;
                     r;"
                ),
            ) else {
                continue;
            };
            assert!(has_code(&s, "never"), "{control:?}: {s:?}");
            // (The vector of its first sample is new.)
            let once = &of(&s, "once")[1..];
            assert!(
                !once.is_empty() && once.iter().all(|s| s.3 == TierState::Idle && s.2 < 0),
                "{control:?}: {s:?}"
            );
        }
    }

    /// The choice asks at the hotness 2, 4, 8, ..: a function that begins to gain after sample 4 gets
    /// its code at sample 8.
    #[test]
    fn the_choice_asks_at_the_powers_of_2() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "const H = { v: 1 };
                 function late(n, hot) {
                     let r = 0;
                     for (let i = 0; i < n; i++) {
                         r = i % 7;
                         if (hot) { r = r ^ H.v; r = r ^ H.v; r = r ^ H.v; r = r ^ H.v; r = r ^ H.v; }
                     }
                     return r;
                 }
                 late(45000, false) + late(60000, true);",
            ) else {
                continue;
            };
            let late = of(&s, "late");
            assert!(late.len() >= 8, "{late:?}");
            assert!(late[..4].iter().all(|s| s.2 < 0), "{late:?}");
            assert!(late[4..8].iter().all(|s| s.2 >= 0), "{late:?}");
            let states: Vec<_> = late[..8].iter().map(|s| s.3).collect();
            let mut want = [TierState::Idle; 8];
            want[7] = TierState::Installed;
            assert_eq!(states, want, "{control:?}");
        }
    }

    /// Each form of a call samples its callee when it takes the last budget unit, also one whose
    /// frame a direct path pushes. Form T text enters only the class constructor directly.
    #[test]
    fn each_call_form_gives_its_callee_code() {
        let rounds: String = (1..=30)
            .map(|k| {
                format!(
                    "x = (x ^ (x >> {}) ^ (x << {})) & 65535;\n",
                    k % 9 + 1,
                    k % 7 + 1
                )
            })
            .collect();
        for control in FORMS {
            for call in [
                "new F(i, 1)",
                "new F(...A)",
                "new K(i, 1)",
                "new K(...A)",
                "F(...A)",
                "F(i, ...A)",
            ] {
                let Some(s) = samples(
                    control,
                    &format!(
                        "const A = [1, 2];
                         function F(x) {{ {rounds} if (new.target) this.v = x; }}
                         class K {{ constructor(x) {{ {rounds} this.v = x; }} }}
                         function loop(n) {{ for (let i = 0; i < n; i++) {call}; }}
                         for (let k = 0; k < 20; k++) loop(5000);
                         1;"
                    ),
                ) else {
                    continue;
                };
                let name = if call.contains('K') { "K" } else { "F" };
                assert!(has_code(&s, name), "{control:?} {call}: {s:?}");
                let callee = of(&s, name);
                let direct = control == Control::Threaded && call == "new K(i, 1)";
                assert!(
                    callee
                        .iter()
                        .all(|s| s.1 == HotReason::DispatchCall || direct),
                    "{control:?} {call}: {callee:?}"
                );
                let last = callee.last().unwrap().1;
                assert_eq!(last == HotReason::CallPoll, direct, "{call}: {callee:?}");
            }
        }
    }

    /// A construct returns through the dispatch, also in T1 text: a small constructor gets no code,
    /// where the same function gets it as a plain call. That of a class needs less than that of a
    /// plain function, and its field initializer is a gain.
    #[test]
    fn a_small_constructor_gets_no_code() {
        let Some(s) = samples(
            Control::Threaded,
            "const o = { v: 0 };
             function plain(p, x) { p.v = x; }
             function Made(p, x) { p.v = x; }
             class Klass { constructor(p, x) { p.v = x; } }
             class Middle { constructor(p, x) { p.v = x; p.v = x; p.v = x; p.v = x; p.v = x; p.v = x; } }
             class Fields { f = 1; constructor(p, x) { p.v = x; } }
             function calls(n) { for (let i = 0; i < n; i++) plain(o, i); }
             function makes(n) {
                 // Enough inline work for the loop to get code.
                 let r = 0;
                 for (let i = 0; i < n; i++) {
                     new Made(o, i); new Klass(o, i); new Middle(o, i); new Fields(o, i);
                     r = (r ^ i ^ (i >> 1) ^ (i >> 2) ^ (i >> 3) ^ (i >> 4) ^ (i >> 5) ^ (i >> 6)) & 1023;
                     r = (r ^ i ^ (i >> 1) ^ (i >> 2) ^ (i >> 3) ^ (i >> 4) ^ (i >> 5) ^ (i >> 6)) & 1023;
                     r = (r ^ i ^ (i >> 1) ^ (i >> 2) ^ (i >> 3) ^ (i >> 4) ^ (i >> 5) ^ (i >> 6)) & 1023;
                 }
                 return r;
             }
             for (let k = 0; k < 60; k++) { calls(2500); makes(2500); }
             1;",
        ) else {
            return;
        };
        for name in ["calls", "makes", "plain", "Middle", "Fields"] {
            assert!(has_code(&s, name), "{name}: {s:?}");
        }
        for (name, class) in [("Made", false), ("Klass", true)] {
            let made = of(&s, name);
            assert!(!has_code(&s, name), "{name}: {made:?}");
            // The gain is enough for a direct call.
            assert!(made.iter().all(|s| s.2 >= 0), "{name}: {made:?}");
            let direct = made.iter().any(|s| s.1 == HotReason::CallPoll);
            assert_eq!(direct, class, "{name}: {made:?}");
        }
        // Too small for the dispatch, and large enough for the construct of a class.
        let middle = of(&s, "Middle").last().unwrap().2;
        assert!((CONSTRUCT..DISPATCH).contains(&middle), "{middle}");
    }

    /// A keyed site with a symbol key: a private name is inline in form T and form N, and a public
    /// symbol is a table call (here in a class with a computed field name, which has a hidden slot).
    #[test]
    fn a_private_name_is_no_step() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "const K = symbol();
                 class P {
                     #a = 1; #b = 2;
                     static hidden(o) { return o.#a + o.#b + o.#a + o.#b; }
                     static inc(o) { o.#a = (o.#a + 1) & 7; return o.#a; }
                 }
                 class Q { [K] = 1; static open(o) { return o[K] + o[K] + o[K] + o[K]; } }
                 const p = new P, q = new Q;
                 function loop(n) {
                     let r = 0;
                     for (let i = 0; i < n; i++) r = (r + P.hidden(p) + P.inc(p) + Q.open(q)) & 1023;
                     return r;
                 }
                 let r = 0; for (let k = 0; k < 60; k++) r = (r + loop(2500)) | 0; r;",
            ) else {
                continue;
            };
            for name in ["hidden", "inc"] {
                let gains = of(&s, name);
                assert!(gains.iter().all(|s| s.2 > 0), "{control:?}: {gains:?}");
                // Only form T calls the function directly, and the gain is small.
                let code = control == Control::Threaded;
                assert_eq!(has_code(&s, name), code, "{control:?}: {gains:?}");
            }
            assert!(loses(&s, "open"), "{control:?}: {s:?}");
        }
    }

    /// An accessor costs as much as a table call until the sample [`ACCESSOR_HOT`]: a function that gains
    /// only without that cost gets its code there, and in form N never.
    #[test]
    fn an_accessor_costs_little_in_a_hot_function() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "const o = { v: 3, get a() { return this.v + 1; }, get b() { return this.v ^ 1; } };
                 function reads(o) { let r = o.a; r = r ^ 5; r = r & 1023; r = (r + 7) & 511; return r ^ o.b; }
                 function loop(n) { let s = 0; for (let i = 0; i < n; i++) s = (s ^ reads(o)) & 1023; return s; }
                 let r = 0; for (let k = 0; k < 100; k++) r = (r + loop(5000)) | 0; r;",
            ) else {
                continue;
            };
            let reads = of(&s, "reads");
            if control == Control::Nested {
                assert!(reads.len() > 16 && loses(&s, "reads"), "{reads:?}");
                continue;
            }
            // The sample that made the vector is not in the list.
            let at = reads.iter().position(|s| s.2 >= 0).expect("a gain");
            assert!((14..16).contains(&at), "{at}: {reads:?}");
            assert_eq!(reads[at].3, TierState::Installed, "{reads:?}");
            assert!(reads[..at].iter().all(|s| s.3 == TierState::Idle));
        }
    }

    /// The gain of a very large function says nothing: it gets no code, also from a loop poll.
    #[test]
    fn a_very_large_function_gets_no_code() {
        let line = "s = (s ^ i ^ (s >> 1)) & 1023;\n";
        // The long part never runs, so the test is short. It has no named site, so it counts.
        for control in FORMS {
            let body = |lines: usize| {
                let text = line.repeat(lines);
                format!(
                    "(n) {{ let s = 0; for (let i = 0; i < n; i++) {{ s = (s ^ i) & 1023; if (i < 0) {{ {text} }} }} return s; }}"
                )
            };
            let Some(s) = samples(
                control,
                &format!(
                    "function large{}
                     function huge{}
                     large(50000) + huge(50000);",
                    body(500),
                    body(1500)
                ),
            ) else {
                continue;
            };
            assert!(has_code(&s, "large"), "{control:?}: {s:?}");
            assert!(!has_code(&s, "huge"), "{control:?}: {s:?}");
            assert!(of(&s, "huge").iter().any(|s| s.2 >= DISPATCH_N), "{s:?}");
        }
    }

    /// The entry code of a unit runs once: its loop polls, and it gets no code.
    #[test]
    fn the_entry_code_gets_no_code() {
        for control in FORMS {
            let src = "var r = 0; for (var i = 0; i < 50000; i++) r = (r + i) | 0; r;";
            let Some(s) = samples(control, src) else {
                continue;
            };
            assert!(
                s.len() >= 4 && s.iter().all(|s| s.3 == TierState::Idle),
                "{control:?}: {s:?}"
            );
        }
    }
}
