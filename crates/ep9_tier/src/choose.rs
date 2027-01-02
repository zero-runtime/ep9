//! Which functions the sampled tier compiles (H38 D8): the ones whose T1 text costs less than
//! their bytecode in T0. The forced tier does not ask: it compiles every function.
//!
//! T1 text wins the dispatch and the decode of each instruction that it runs inline. It loses
//! at each table call (a step entry, a construct, a call of a host function) and at an entry
//! through the dispatch. So a function made of table calls is faster in T0, and so is a
//! 5-instruction getter that Rust calls.
//!
//! ```text
//! sample (a poll) -> asks: the hotness is a      no -> wait for the next sample
//!                    power of 2, or the calls
//!                    became direct ones
//!                 -> pays(f, reason)             no -> T0; the next samples ask again, with
//!                 -> compile (`crate::t1`)             more feedback in the vector
//!
//! gain = sum over the instructions, x 8 per loop around them     form T      form N
//!          inline with no miss path (a move, a constant, a jump)  + MOVE      + MOVE
//!            a ToBoolean ([`no_miss`])                            + INLINE    + INLINE
//!          inline, no miss in the feedback                        + INLINE    + INLINE
//!          table call (step, family, miss)                        - STEP      - STEP
//!          table call that runs the T0 body and nothing more      - LEAN      - LEAN
//!            a body that is always a call                         - LEAN_COLD - LEAN_COLD
//!          a step with a short body for the common case           0           0
//!          a megamorphic site                                     - MEGA      - MEGA
//!          a private name in the stub cache                       + INLINE    + INLINE
//!          a keyed load of an object by a name                    0           0
//!          a keyed load of a character                            + INLINE    + INLINE
//!          a getter or a setter with bytecode                     - ACCESSOR  - STEP
//!            before the hotness ACCESSOR_HOT                      - STEP      - STEP
//!          the class field initializer                            + FIELDS    - STEP
//!          a suspend with its resume (`SUSPEND`)                  + SUSPEND   - 2 steps
//!            and each register that it saves                      + SAVED     0
//!            with more registers than the text copies             - 2 steps   - 2 steps
//!          construct                                              - STEP      - CALL_N
//!          call of a host function                                - HOST      - CALL_N
//!          another call                                           - CALL      - CALL_N
//!        0 for a basic block that never ran, as far as the feedback and the flow say (`never_run`)
//!        form T: a function whose loops go back often in each call (`loops_run`) also gets code if it gains
//!        enough with each loop only around the blocks that come back to its header (`leave_loops`)
//! pays = no function of more than SIZE_MAX bytes
//!        gain >= 0          T1 code makes the call or the construct directly (form T), and made the
//!                           last ones too (DIRECT)
//!                           a loop poll before the 8th call, with no loop at the place of the frame
//!        gain >= DISPATCH   each other sample (form N: DISPATCH_N); at a loop poll DISPATCH_LOOP
//!        gain >= GENERATOR  the same for a generator function (form N: it stays in T0)
//!        gain >= EARLY      a call from T0 before the hotness FIRST_CALLS
//! ```
//!
//! A weight is what 1 instruction of that kind costs less or more in T1 than in T0, from loops with
//! 1 kind of instruction: in instructions retired on aarch64, in units of 0.1 ns on x86-64, where the
//! machines of the tests have no counters.
//!
//! ```text
//!                                    aarch64 (instructions)   x86-64 (0.1 ns, 4 models)
//!   an inline access or operator     + 10 to 30               + 5 to 30
//!   lean, a fast T0 body             - 19 to 28               - 10 to 60
//!   lean, a body that is a call      - 52 to 94               - 60 to 90
//!   a host call                      - 10 to 21               - 13 to 75
//!   another table call               - 90 to 130              - 70 to 120
//!   an entry from T0, from Rust      - 130, - 90 to 290       - 80, - 80 to 210
//! ```
//!
//! A keyed load by a name is a gain of 50 instructions if the stub cache has its case, and a loss of up to
//! 190 if it can have none (an object in dictionary mode, a getter). The record does not tell them apart.
//!
//! Programs then gave the 2 bounds and `FIRST_CALLS`, by their time on 8 processor models. The numbers
//! of form N come from the same programs under `--dispatch=match`, where form N runs on every host.
//!
//! The feedback does not say how often a block runs, and a block with no record of its own and no
//! neighbour that says more counts as one that runs. So a rare case of a hot loop counts as if it ran in
//! each pass, and the gain of a very large function says nothing at all: 1 run takes a small part of it,
//! and its text costs memory and time (`SIZE_MAX`).
//!
//! A construct counts as a step although form T pushes its frames as for a call. A `new` is often in a
//! path that seldom runs (the object for a miss of a cache). As a call it gave code to more small
//! functions, and one program then took 4% to 7% more time on x86-64 machines of AMD.
//!
//! # A loop that runs
//!
//! In form T a T0 frame goes on in the code at the header of its loop (`crate::t1`, `enter_loop`). So before the
//! 8th call of a function the choice at a loop poll is about the outermost loop around the frame ([`Pass`]), not
//! about the function: what is before and behind the loop runs once. The entry code of a script or a module gets
//! code for its loops this way, and for nothing else.
//!
//! ```text
//! gain of 1 pass  = the sum over the blocks of the loop that ran, with the weights `Weights::PASS`
//! passes so far   = the period of the budget x hotness / back edges of 1 pass
//! code            = gain > 0, and gain x passes so far >= COMPILE x bytes of bytecode of the function
//! ```
//!
//! Nobody knows how long a loop still runs. The rule waits until the passes so far would have paid for the
//! compile, so a loop that ends right after it costs at most twice what it could have won. A function that is
//! called often and whose own bound says no gets code by the same rule, if the passes of a call also pay for the
//! entry from T0 ([`Pass::pays_the_entries`]).
//!
//! The weights of a whole function are too heavy here. They count the entry, the ways out and a text that is not
//! in the instruction cache; a loop that runs thousands of passes has its text there.
//!
//! # In a server
//!
//! A function that pays also has to run [`RUNS`] times in 1 request. A handler runs each function a few
//! times, and then the kernel, the parser and the runtime work for as long. On a processor whose front
//! end is full by then (Neoverse N2) the text comes back from memory in each request, and that costs more
//! than some runs win. The host says where a request ends (`Isolate::request_ended`), and
//! `TierCx::runs_on` counts the runs. A host that serves nothing never says it, and then nothing here
//! differs.
//!
//! ```text
//! pays -> no end of a request seen in this isolate                         -> code
//!      -> no request ended for more than a period of the budget (a timer,
//!         a computation, a large request)                                   -> code
//!      -> else the function waits; a look counts its runs from 1 poll on:
//!           RUNS runs before the end of the request                         -> code
//!           the request goes on for 1,000 units                             -> code at its next run
//!           the request ends first                                          -> T0; the next look comes
//!                                                                              some periods later
//! ```
//!
//! The rule is for handlers that answer in their own task. One that waits (a timer, a socket) gives the
//! thread to other requests, and nothing ends there: a look adds up the parts of requests until the next
//! answer. So more functions get code there, up to the choice of a host with no requests.

use ep9_baseline::request::flags;
use ep9_baseline::{Class, Control, GENERATOR_LIST_MAX, Miss, Seam, class_of};
use ep9_bytecode::{Constant, Instruction, Opcode, OpcodeFlags as F, OperandScale, RuntimeId};
use ep9_vm::IsolateConfig;
use ep9_vm::tier::{FunctionRef, HOTNESS_MAX, HotReason, SiteUse, TierCx, is_lean_step};

/// The family of the processor. The unit is 1 instruction on aarch64 and 0.1 ns on x86-64.
const X64: bool = cfg!(target_arch = "x86_64");
/// A move, a constant, a jump.
const MOVE: i64 = 5;
/// An operator or an access that hits.
const INLINE: i64 = 15;
/// A table call: the call seam, the entry, the frame of the cold body.
const STEP: i64 = 90;
/// A table call that runs the T0 fast body of the opcode and nothing around it
/// (`ep9_vm::tier::is_lean_step`).
const LEAN: i64 = if X64 { 50 } else { 20 };
/// The same for an opcode whose T0 body is its cold one.
const LEAN_COLD: i64 = 70;
/// A table call with a short body of its own for the common case (`ep9_vm`, `t1_step`): it saves about what the
/// call costs.
const QUICK: i64 = 0;
/// The call of a host function in form T: entry 26 runs it with no frame of its own.
const HOST: i64 = if X64 { 90 } else { 20 };
/// A construct in form T.
const CONSTRUCT: i64 = STEP;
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
/// The entry and the return through the dispatch and the ENTER stub. A direct call needs no gain: T1
/// text pays more for a callee in T0 than for one with code. The numbers are larger than an entry
/// costs. The gain counts each block that ran as if it ran in each call, and text that runs once in a
/// call from T0 is often not in the instruction cache. On x86-64 the jumps also leave the return stack
/// of the processor out of step: with 700 there a program lost 12% more time than with 1000, and with
/// 1500 an HTTP server answered 4% to 7% fewer requests on 2 of 3 routes. On aarch64 a program won 4%
/// with 500 and nothing with 2000. (No number here helps a server whose functions run about once in a
/// request on a Neoverse N2: it lost 25% of its requests with 500 and 15% with 2000. See [`RUNS`].)
const DISPATCH: i64 = if X64 { 1000 } else { 500 };
/// The same for a sample in a loop of the function: 1 entry pays for the passes of the loop. (With 2000
/// here, a program of small loops lost 13% of its time on x86-64.)
const DISPATCH_LOOP: i64 = 500;
/// The same in form N, where Rust makes the call: 2 times its cost from T0. The T0 that gave it
/// (`--dispatch=match`) is slower than the T0 of the hosts that need form N.
const DISPATCH_N: i64 = 1000;
/// A suspend and the resume after it, with their switch and with the entry from Rust that the resume is: the
/// 3 inline steps save more than the entry costs. (In T0 a `next()` of a small generator takes 960
/// instructions on aarch64 and 63 ns on x86-64, in T1 863 and 50.) In form T only: see [`GENERATOR`].
const SUSPEND: i64 = if X64 { 150 } else { 50 };
/// Each register that a suspend saves and a resume puts back.
const SAVED: i64 = 8;
/// The bound of a generator function. Its gain counts the entry of each resume already ([`SUSPEND`]), so
/// only the call that makes the generator has to pay. (With the bounds of the other functions, 2 programs
/// with many small generators took 3% to 5% more time.)
///
/// In form N a generator function gets no code, and the suspends of an async function count as steps. The
/// entry of a resume costs more there than the text gains: with this bound and [`SUSPEND`] in form N, a
/// tokenizer took 1.3 times its time and a program of short generators 1.6 times.
const GENERATOR: i64 = 100;
/// The hotness of the first question at a call from T0 (a loop poll, a direct call: 2). Each sample is
/// about 10,000 calls, so the text of a function pays for its compile and for its place in the
/// caches only if the function stays hot.
const FIRST_CALLS: u32 = 8;
/// The bound of a call from T0 before that: a function that gains so much pays at once. (Without it a
/// program with 400,000 calls of 1 large function took 1.4 times its time.)
const EARLY: i64 = 4000;
/// The samples of its calls in a row that must come from T1 code before a function counts as called
/// from there: this many, and 1 more for each `DIRECT_PART` of its samples, up to `DIRECT_MAX`. T1 text
/// pays more for a callee in T0 than for one with code, so a callee gets its code soon after its caller.
/// But a small function that 1 caller with code and many callers in T0 share would pay the entry for each
/// of the others. (With 1 call from T1 code as the whole rule, a program lost 8% of its time to a
/// function of 19 bytes on x86-64. With an average over the last calls, programs lost up to 20% of their
/// first run to callees that waited.)
const DIRECT: u32 = 2;
const DIRECT_PART: u32 = 8;
const DIRECT_MAX: u32 = 64;
/// The hotness up to which the choice believes the flow around a block with no record ([`never_run`]).
/// The flow is wrong for a block that ran and left no record (a property of a number), and then a hot
/// function has no gain at all. So its loss ends here, after about 10 million calls or passes.
const FLOW_MAX: u32 = 1024;
/// In a server: the runs of a function (its calls and the passes of its loops) in 1 request from which
/// on its code pays (`TierCx::runs_on`). By the requests per second of 25 handlers on a Neoverse N2, a
/// Neoverse V3 and 5 models of x86-64: with 8 the N2 lost 4% to 8% in 4 of them, and with 32 a handler
/// with a loop of 30 passes lost 22% on the V3 and 12% on x86-64.
pub(crate) const RUNS: u32 = 16;
/// The back edges and calls of 1 period of the budget.
const PERIOD: i64 = 10_000;
/// The compile of 1 byte of bytecode.
const COMPILE: i64 = 1000;
/// The most bytecode of a function with code.
const SIZE_MAX: usize = 16 << 10;
/// The flags operand of a `DefineKeyedOwnProperty` that adds a private name.
const PRIVATE_FLAGS: i64 = ep9_vm::layout::DEFINE_PRIVATE_FLAGS as i64;
/// Each loop around an instruction counts as this many passes.
const LOOP: i64 = 8;
/// A call of a function runs many passes ([`loops_run`]) with so many samples at a back edge, and `PASSES`
/// more for each other sample. (By 4 programs whose loop goes back 0 to 12 times in a call, on 5 models of
/// x86-64: code for the ways out loses up to 17% with 0 times, wins on 4 models and loses 6% on 1 with 0 to 2
/// times, and wins on all of them from a mean of 2 on.)
const PASSES_MIN: u32 = 4;
const PASSES: u32 = 2;
/// The loops that count: more change no choice.
const DEPTH_MAX: u32 = 4;

/// True if a sample with the reason `reason` compiles `f` to code of the form `control` (the
/// module docs). `f` has a vector.
pub(crate) fn pays(
    cx: &TierCx<'_>,
    f: FunctionRef<'_>,
    reason: HotReason,
    control: Control,
) -> bool {
    if f.bytecode().len() > SIZE_MAX {
        return false;
    }
    let Some(ask) = asks(
        f.tier().hotness(),
        f.tier().direct(),
        reason,
        cx.records_came(),
    ) else {
        return false;
    };
    pays_as(
        cx,
        f,
        (reason, ask),
        control,
        [&Weights::CALL, &Weights::PASS],
    )
}

/// The samples of a function in T0 from which on T2 takes it, whatever [`pays`] says ([`pays_in_t2`]).
const LONG: u32 = 16;

/// The same for a function whose T1 text does not pay by itself and that T2 takes after it (rule P7 of
/// `crate::t2`). Two kinds of functions:
///
/// - One with elements of typed arrays: they count as inline.
/// - One that is in T0 at so many samples that the entries of its text do not count. Its callers are hot too:
///   from T2 code the call of a function in T0 costs more than the function, and the call of one in T2 code
///   costs almost nothing.
pub(crate) fn pays_in_t2(
    cx: &TierCx<'_>,
    f: FunctionRef<'_>,
    reason: HotReason,
    control: Control,
) -> bool {
    if f.bytecode().len() > SIZE_MAX {
        return false;
    }
    let word = f.tier();
    let Some(ask) = asks(word.hotness(), word.direct(), reason, cx.records_came()) else {
        return false;
    };
    if word.hotness() >= LONG && f.function_id() != 0 {
        return true;
    }
    let view = |insn: Instruction<'_>| f.view_site(&insn);
    let weights = [&Weights::CALL_T2, &Weights::PASS_T2];
    f.instructions().any(view) && pays_as(cx, f, (reason, ask), control, weights)
}

/// The answer with the weights of a whole function and of 1 pass of a loop.
fn pays_as(
    cx: &TierCx<'_>,
    f: FunctionRef<'_>,
    (reason, ask): (HotReason, Ask),
    control: Control,
    [call, pass]: [&Weights; 2],
) -> bool {
    let few_calls = f.calls() < IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD;
    // The frame that polls goes on in the code if it is in a loop (form T: `crate::t1`, `enter_loop`).
    let here = control == Control::Threaded && cx.runs(f);
    if here
        && few_calls
        && let Some(pass) = Pass::at(f, cx.offset(), pass)
    {
        return ep9_vm::tier::STRESS || pass.pays(f);
    }
    // The entry code of a unit runs once.
    if f.function_id() == 0 {
        return false;
    }
    let generator = f.flags() & (flags::GENERATOR | flags::ASYNC_GENERATOR) != 0;
    let bound = match control {
        // No gain is enough.
        Control::Nested if generator => i64::MAX,
        _ if ask == Ask::Direct => 0,
        _ if reason == HotReason::LoopPoll && few_calls => 0,
        _ if ask == Ask::Early => EARLY,
        _ if generator => GENERATOR,
        Control::Threaded if reason == HotReason::LoopPoll => DISPATCH_LOOP,
        Control::Threaded => DISPATCH,
        Control::Nested => DISPATCH_N,
    };
    let pays = ep9_vm::tier::STRESS
        || gain_from(f, control, bound, call).is_some_and(|gain| gain >= bound);
    // A long loop in each call pays for the entries with less. (The bound of a generator is small already.)
    let pays = pays
        || here
            && !generator
            && reason == HotReason::LoopPoll
            && Pass::at(f, cx.offset(), pass).is_some_and(|p| p.pays(f) && p.pays_the_entries(f));
    // The other questions come right after a period with records.
    pays && !(ask == Ask::Direct && cx.waits_for_records(f))
}

/// True if `f`, which runs T1 text that nobody asked [`pays`] about (the baseline code of its unit) and
/// that T2 refused, does not lose by it: the whole function gains, or the loop of the frame that polls does. The text is there, so only the
/// work counts.
pub(crate) fn keeps(cx: &TierCx<'_>, f: FunctionRef<'_>, control: Control) -> bool {
    let pass = || Pass::at(f, cx.offset(), &Weights::PASS).is_some_and(|p| p.gain > 0);
    gain_from(f, control, 0, &Weights::CALL).is_some_and(|gain| gain >= 0)
        || control == Control::Threaded && cx.runs(f) && pass()
}

/// What 1 pass of a loop gains, from its header to its back edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pass {
    /// The gain of the blocks that ran, with [`LOOP`] passes for each loop in it.
    gain: i64,
    /// The back edges: its own, and the ones of the loops in it.
    edges: i64,
    /// The samples at these back edges.
    polls: u32,
}

impl Pass {
    /// The outermost loop of `f` around the instruction at bytecode offset `at`, in form T; `None`: no loop
    /// is there. What is not in that loop counts nothing: a frame that comes in at a header runs it once.
    fn at(f: FunctionRef<'_>, at: u32, weights: &Weights) -> Option<Pass> {
        let code = Code::of(f);
        let mut blocks = blocks(f, Control::Threaded, &code, weights);
        let end = |i: usize| blocks.get(i + 1).map_or(u32::MAX, |b| b.at);
        let loops = blocks.iter().enumerate().flat_map(|(i, b)| {
            let heads = b.to.iter().filter(|&to| to <= b.at);
            heads.map(move |head| (head, i))
        });
        // The loops around 1 place are one in another, so the first header has the last back edge.
        let (head, last) = loops
            .filter(|&(head, i)| head <= at && at < end(i))
            .min_by_key(|&(head, i)| (head, core::cmp::Reverse(i)))?;
        let mut ways = Ways::of(&blocks);
        let returned = f.calls() >= IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD;
        never_run(
            &mut blocks,
            &mut ways,
            returned,
            f.tier().hotness() < FLOW_MAX,
        );
        leave_loops(&mut blocks, &ways);
        let mut pass = Pass {
            gain: 0,
            edges: 0,
            polls: 0,
        };
        for b in blocks.iter().take(last + 1).filter(|b| b.at >= head) {
            // A block with no loop left is on a way out.
            let Some(inner) = b.loops.checked_sub(1).filter(|_| !b.never) else {
                continue;
            };
            let runs = passes(inner);
            pass.polls = pass.polls.saturating_add(b.polls);
            pass.gain = pass.gain.saturating_add(b.sum.saturating_mul(runs));
            let edges = b.to.iter().filter(|&to| to <= b.at).count() as i64;
            pass.edges = pass.edges.saturating_add(edges.saturating_mul(runs));
        }
        Some(pass)
    }

    /// True if the passes so far had paid for the compile of `f`. (A loop that ran for some time mostly runs
    /// for as long again, so in the worst case the compile takes as much time as the passes lost before it.)
    fn pays(self, f: FunctionRef<'_>) -> bool {
        let periods = i64::from(f.tier().hotness());
        let won = self.gain.saturating_mul(PERIOD).saturating_mul(periods);
        let cost = COMPILE.saturating_mul(f.bytecode().len() as i64);
        self.gain > 0 && won >= cost.saturating_mul(self.edges.max(1))
    }

    /// True if the passes of a call gain more than its entry from T0 costs. The other samples of `f` are its
    /// calls and the calls that it makes, so a call has `polls / others` back edges, or more:
    ///
    /// ```text
    /// gain of a back edge x back edges of a call >= DISPATCH
    /// ```
    ///
    /// The bound of the whole function (`DISPATCH_LOOP`) knows no number of passes: a loop with a small gain
    /// stayed in T0 for ever, also with 1,000 passes in each call.
    fn pays_the_entries(self, f: FunctionRef<'_>) -> bool {
        let hotness = f.tier().hotness();
        // As in `loops_run`: from here on nothing is known.
        if hotness > HOTNESS_MAX / 2 {
            return false;
        }
        let Some(others) = hotness.checked_sub(self.polls) else {
            return false;
        };
        let gains = self.gain.saturating_mul(self.polls.into());
        let entries = DISPATCH.saturating_mul(i64::from(others) + 1);
        gains >= entries.saturating_mul(self.edges.max(1))
    }
}

/// What a sample asks ([`asks`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    /// T1 code calls the function directly, and did so at its last samples.
    Direct,
    /// A call from T0 of a function that is not hot yet.
    Early,
    /// Another call, or a loop.
    Dispatch,
}

/// The question of a sample with the reason `reason`, of a function with this hotness and so many direct
/// calls in a row ([`ep9_vm::tier::TierWord::direct`]); `None`: it waits.
///
/// The first sample decides nothing: a function with few calls gets its vector right before it, so each
/// site would count as inline, and many functions never get a second one.
///
/// `again`: the last question waited for new records ([`TierCx::records_came`]), and this sample brings them.
fn asks(hotness: u32, direct: u32, reason: HotReason, again: bool) -> Option<Ask> {
    #[cfg(test)]
    let first = tests::FIRST.get();
    #[cfg(not(test))]
    let first = FIRST_CALLS;
    let need = (DIRECT + hotness / DIRECT_PART).min(DIRECT_MAX);
    // The first sample with enough direct calls asks too: a callee gets its code right after its caller.
    let turn = hotness.is_power_of_two() && hotness > 1;
    if reason == HotReason::CallPoll && direct >= need && (turn || direct == need || again) {
        return Some(Ask::Direct);
    }
    let early = reason != HotReason::LoopPoll && hotness < first;
    turn.then_some(if early { Ask::Early } else { Ask::Dispatch })
}

/// The whole gain of one run of `f` in the form `control`.
#[cfg(test)]
fn gain(f: FunctionRef<'_>, control: Control) -> i64 {
    gain_from(f, control, i64::MIN, &Weights::CALL).unwrap_or(i64::MIN)
}

/// The gain of one run of `f` in the form `control` (the module docs), or `None` as soon as it cannot
/// reach `bound`. Most samples of a short program end that way:
///
/// ```text
/// 1. the opcodes          each instruction at its best weight                       < bound -> None
/// 2. and the feedback     each block with a gain, as if the others never ran        < bound -> None
/// 3. and the flow         the blocks that ran (`never_run`)
/// ```
fn gain_from(f: FunctionRef<'_>, control: Control, bound: i64, weights: &Weights) -> Option<i64> {
    let code = Code::of(f);
    if code.most() < bound {
        return None;
    }
    let mut blocks = blocks(f, control, &code, weights);
    let gains = blocks.iter().map(|b| b.gain().max(0));
    if gains.fold(0, i64::saturating_add) < bound {
        return None;
    }
    let mut ways = Ways::of(&blocks);
    let returned = f.calls() >= IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD;
    let hotness = f.tier().hotness();
    never_run(&mut blocks, &mut ways, returned, hotness < FLOW_MAX);
    let text = ran(&blocks);
    let polls = blocks.iter().map(|b| b.polls).fold(0, u32::saturating_add);
    // Not in form N. Each call goes through Rust there, the one of the function and the ones on its way out,
    // and that costs more than some passes win. A tokenizer with object literals took 46% to 56% (on Windows)
    // more time than T0, and cursors whose loop goes back 1 or 2 times in a call 4% to 36%.
    if control == Control::Nested || !loops_run(polls, hotness) {
        return Some(text);
    }
    leave_loops(&mut blocks, &ways);
    // The larger one: a function whose loop mostly ends in its first pass (a cache that finds the entry at
    // the front) has its gain on the way out.
    Some(text.max(ran(&blocks)))
}

/// True if a call of the function runs many passes of its loops, by its samples: `polls` of them came at a
/// back edge, and the others at a call of the function or at a call that it makes. A call that takes the last
/// budget unit samples its callee, and the poll then comes at the next back edge. So there is 1 poll for each
/// time that the loop goes back in a call, and 1 more:
///
/// ```text
/// the loop goes back, in a call   0 times    1 time      2 times    7 times
/// polls : other samples           0 : 1      2 : 1       3 : 1      8 : 1
///                                 false      the limit   true       true: the ways out count once
/// ```
///
/// (Measured with a cursor that makes no call; calls on the way out give more of the other samples.) At the
/// limit it is true sooner or later, and form T mostly wins there too. A function that works through a long
/// text in 1 call has hardly another sample than its polls, whatever its inner loops do.
///
/// More polls than all samples: nothing is known, because a look of a server counted each pass.
fn loops_run(polls: u32, hotness: u32) -> bool {
    // From here on the hotness may have started again at its half, and the polls go on: nothing is known.
    if hotness > HOTNESS_MAX / 2 {
        return false;
    }
    let others = hotness.checked_sub(polls);
    others.is_some_and(|n| polls >= n.saturating_mul(PASSES).saturating_add(PASSES_MIN))
}

/// The sum over the blocks that ran.
fn ran(blocks: &[Block]) -> i64 {
    let ran = blocks.iter().filter(|b| !b.never).map(Block::gain);
    ran.fold(0, i64::saturating_add)
}

/// How often the text in so many loops counts in 1 run of the function.
fn passes(loops: u32) -> i64 {
    LOOP.pow(loops.min(DEPTH_MAX))
}

/// The bytecode of a function, decoded once.
struct Code<'t> {
    bytes: &'t [u8],
    steps: Vec<Step>,
    /// The starts of blocks in order: the targets of jumps and the handlers.
    starts: Vec<u32>,
}

/// An instruction of [`Code`].
struct Step {
    at: u32,
    opcode: Opcode,
    scale: OperandScale,
    /// The loops around it. The bytecode of a loop is one range from its header, the target of the one
    /// jump that goes back, to that `JumpLoop`.
    loops: i32,
}

impl<'t> Code<'t> {
    fn of(f: FunctionRef<'t>) -> Code<'t> {
        let bytes = f.bytecode();
        let mut steps: Vec<Step> = Vec::with_capacity(bytes.len() / 2);
        let mut starts: Vec<u32> = f.handlers().iter().map(|h| h.target).collect();
        // `loops` is the change at the instruction first: + 1 at a header, - 1 after a `JumpLoop`.
        let mut change = 0;
        for insn in f.instructions() {
            steps.push(Step {
                at: insn.offset,
                opcode: insn.opcode,
                scale: insn.scale,
                loops: core::mem::take(&mut change),
            });
            each_target(f, &insn, |to| {
                starts.push(to);
                if to <= insn.offset {
                    let header = steps.partition_point(|s| s.at < to);
                    if let Some(header) = steps.get_mut(header) {
                        header.loops += 1;
                        change -= 1;
                    }
                }
            });
        }
        let mut loops = 0;
        for s in &mut steps {
            loops += s.loops;
            s.loops = loops;
        }
        starts.sort_unstable();
        Code {
            bytes,
            steps,
            starts,
        }
    }

    /// The most that the gain can be: each instruction with the best weight of its opcode in [`blocks`].
    fn most(&self) -> i64 {
        let best = |s: &Step| match class_of(s.opcode) {
            _ if s.opcode == Opcode::SuspendGenerator => SUSPEND + SAVED * GENERATOR_LIST_MAX,
            Class::Inline(Miss::None) => no_miss(s.opcode),
            Class::Inline(_) => INLINE,
            Class::Step if s.opcode == Opcode::CallRuntime => FIELDS,
            Class::Step => path(s.opcode).unwrap_or(0),
            _ => 0,
        };
        let gains = self.steps.iter().map(|s| best(s) * passes(s.loops()));
        gains.fold(0, i64::saturating_add)
    }

    /// The instructions, each with the loops around it.
    fn instructions(&self) -> impl Iterator<Item = (Instruction<'t>, u32)> {
        let ends = self.steps.iter().skip(1).map(|s| s.at as usize);
        let ends = ends.chain([self.bytes.len()]);
        self.steps.iter().zip(ends).map_while(|(s, end)| {
            let insn = Instruction {
                offset: s.at,
                opcode: s.opcode,
                scale: s.scale,
                bytes: self.bytes.get(s.at as usize..end)?,
            };
            Some((insn, s.loops()))
        })
    }
}

impl Step {
    fn loops(&self) -> u32 {
        self.loops.unsigned_abs()
    }
}

/// The weight of an instruction whose text has no table call.
const fn no_miss(op: Opcode) -> i64 {
    match op {
        // Up to 4 tests of the value, as an operator has.
        Opcode::JumpIfToBooleanTrue
        | Opcode::JumpIfToBooleanFalse
        | Opcode::ToBoolean
        | Opcode::ToBooleanLogicalNot => INLINE,
        _ => MOVE,
    }
}

/// The weight of an opcode that the class table has as a step and whose text has a path of its own
/// (`ep9_baseline` `Emitter::path_class`).
const fn path(op: Opcode) -> Option<i64> {
    match op {
        Opcode::ForInStep | Opcode::JumpIfForInDone | Opcode::SetPendingMessage => Some(MOVE),
        Opcode::ForInNext
        | Opcode::ForInPrepare
        | Opcode::StaInArrayLiteral
        | Opcode::ToString
        | Opcode::TypeOf => Some(INLINE),
        _ => None,
    }
}

/// The weights of form T.
struct Weights {
    /// [`MOVE`], [`INLINE`].
    mov: i64,
    inline: i64,
    /// [`LEAN`], [`LEAN_COLD`], [`STEP`].
    steps: [i64; 3],
    /// A keyed load that no inline path and no routine takes: a typed array, an object with index keys.
    keyed: i64,
    /// The gain of an element or the `length` of a typed array in the code of T2 ([`pays_in_t2`]).
    view: Option<i64>,
    /// [`QUICK`].
    quick: i64,
    /// `**`, a [`STEP`].
    exp: i64,
    /// [`MEGA`].
    mega: i64,
    host: i64,
    /// Another call.
    call: i64,
    /// A construct of a class or a function with bytecode, and another one.
    construct: i64,
    new_host: i64,
    /// Before the hotness [`ACCESSOR_HOT`], and from there on.
    accessor: i64,
    accessor_hot: i64,
}

impl Weights {
    /// In the gain of a whole function. Programs with many functions gave these numbers: they count that a call
    /// often runs a part of the text only, and that the text is often not in the instruction cache.
    const CALL: Weights = Weights {
        mov: MOVE,
        inline: INLINE,
        steps: [LEAN, LEAN_COLD, STEP],
        keyed: STEP,
        view: None,
        quick: QUICK,
        exp: STEP,
        mega: MEGA,
        host: HOST,
        call: CALL,
        construct: CONSTRUCT,
        new_host: CONSTRUCT,
        accessor: STEP,
        accessor_hot: ACCESSOR,
    };
    /// In a loop that runs ([`Pass`]): what 1 more of them in a loop wins or costs, measured with loops of 2 and 6
    /// of them, in 0.1 ns (an instruction is about as much). The first part: 2 models of AMD, 1 of Intel and a
    /// Neoverse N2. The second part changed its code later and was measured again, on an AMD of the family Zen 5
    /// and the N2; the numbers have the other operators of the line in them (a load of the variable, an index).
    ///
    /// ```text
    ///   an operator, a load that hits; a move        9; 2
    ///   an array or an object literal                + 2 to - 39
    ///   `in`, a BigInt                               - 17 to - 43, - 11 to - 23
    ///   a call of a host function                    + 110 to - 28, most + 30
    ///   a load with 8 shapes                         0 (without its index)
    ///
    ///                                                x86-64          aarch64
    ///   `**` (see `exp`)                             + 9 to + 116    - 34 to - 28
    ///   a load from a typed array                    - 31 to - 22    - 25 to - 21
    ///   a store into one; one with a symbol          + 1 to + 5, - 31  - 5 to 0, - 62
    ///   `()=>1`, `[]`, `{}`, `/x/`, a join of texts  + 3 to + 69     + 12 to + 121
    ///   a character `s[i]`                           + 15 to + 22    + 49 to + 71
    ///   for-in with 1 key, `finally`, `[i, s]`       + 95 to + 194   + 133 to + 175
    ///   a call of a function with code               + 10 to + 22    + 33 to + 49
    ///   a construct of one with bytecode             + 31 to + 132   + 68 to + 236
    ///   another construct (`new Map()`)              - 26 to - 18    - 89 to - 78
    ///   a getter; a setter                           + 84, + 21      + 108, + 81
    /// ```
    const PASS: Weights = Weights {
        mov: 2,
        inline: 9,
        steps: [20, 40, 50],
        // With 60 loops of 1 to 4 such loads, some with stores, took 1.05 to 1.37 times their time in T0. A store
        // costs less.
        keyed: 90,
        view: None,
        quick: 0,
        // On a Neoverse N2 a loop of 1 `(i & 7) ** 2` takes 1.12 times its time in T0.
        exp: if X64 { 50 } else { 90 },
        mega: 5,
        host: 0,
        call: -10,
        construct: -20,
        new_host: 90,
        accessor: -10,
        accessor_hot: -10,
    };
    /// [`Weights::CALL`] and [`Weights::PASS`] for the code of T2.
    const CALL_T2: Weights = Weights {
        view: Some(INLINE),
        ..Weights::CALL
    };
    const PASS_T2: Weights = Weights {
        view: Some(9),
        ..Weights::PASS
    };

    fn step(&self, op: Opcode) -> i64 {
        match step(op) {
            QUICK => self.quick,
            LEAN => self.steps[0],
            LEAN_COLD => self.steps[1],
            _ if matches!(op, Opcode::Exp | Opcode::ExpSmi) => self.exp,
            _ => self.steps[2],
        }
    }

    /// The gain of an inline text, of [`no_miss`] or [`path`].
    fn scale(&self, gain: i64) -> i64 {
        match gain {
            MOVE => self.mov,
            _ => self.inline,
        }
    }
}

/// The basic blocks of `f` in bytecode order. `weights`: of form T.
fn blocks(f: FunctionRef<'_>, control: Control, code: &Code<'_>, weights: &Weights) -> Vec<Block> {
    let hot = f.tier().hotness() >= ACCESSOR_HOT;
    let weights = match control {
        Control::Threaded => weights,
        Control::Nested if weights.view.is_some() => &Weights::CALL_T2,
        Control::Nested => &Weights::CALL,
    };
    let accessor = if hot {
        weights.accessor_hot
    } else {
        weights.accessor
    };
    let ([lean, _, miss], inline) = (weights.steps, weights.inline);
    let (construct, new_host, host, call, accessor, fields) = match control {
        Control::Threaded => (
            weights.construct,
            weights.new_host,
            weights.host,
            weights.call,
            -accessor,
            FIELDS,
        ),
        Control::Nested => (CALL_N, CALL_N, CALL_N, CALL_N, -STEP, -STEP),
    };
    let mut starts = code.starts.iter().peekable();
    let mut blocks = Vec::with_capacity(2 * code.starts.len() + 1);
    blocks.push(Block::default());
    for (insn, loops) in code.instructions() {
        while starts.next_if(|&&at| at <= insn.offset).is_some() {
            start(&mut blocks, insn.offset);
        }
        let Some(block) = blocks.last_mut() else {
            break;
        };
        let used = f.site_use(&insn);
        let weight = match (class_of(insn.opcode), used) {
            _ if generator_step(&insn) => generator_gain(&insn, control),
            // The text has the add of a private name only (the flags are part of the opcode's class).
            (Class::Inline(_), _) if insn.opcode == Opcode::DefineKeyedOwnProperty => {
                if insn.operand(2) == PRIVATE_FLAGS && f.private_site(&insn) {
                    inline
                } else {
                    -lean
                }
            }
            (Class::Inline(_), SiteUse::Megamorphic) => -weights.mega,
            // As a step it kept a program that fills a cache made from an object, and one with defaults
            // for options, at 1.2 to 1.35 times their time. Loops over a large dictionary lose 6% to 10%.
            (Class::Inline(_), SiteUse::Name) => 0,
            (Class::Inline(_), SiteUse::Char) => inline,
            (Class::Inline(_), SiteUse::Step) if weights.view.is_some() && f.view_site(&insn) => {
                weights.view.unwrap_or(0)
            }
            (Class::Inline(_), SiteUse::Step) if f.accessor_site(&insn) => accessor,
            (Class::Inline(_), SiteUse::Step) if f.private_site(&insn) => inline,
            (Class::Inline(_), SiteUse::Step) if f.text_site(&insn) => -weights.quick,
            (Class::Inline(_), SiteUse::Step) if insn.opcode == Opcode::GetKeyedProperty => {
                -weights.keyed
            }
            (Class::Inline(_), SiteUse::Step | SiteUse::Unused) => -miss,
            (Class::Inline(Miss::None), _) => weights.scale(no_miss(insn.opcode)),
            (Class::Inline(_), _) => inline,
            (Class::Step, _) if runs_initializer(&insn) => fields,
            (Class::Family(_) | Class::Step, _) => match path(insn.opcode) {
                Some(gain) => weights.scale(gain),
                None => -weights.step(insn.opcode),
            },
            // The record names a constructor with bytecode only.
            (Class::Seam(Seam::Construct), SiteUse::Inline) => -construct,
            (Class::Seam(Seam::Construct), _) => -new_host,
            (Class::Seam(Seam::Call { .. }), SiteUse::Step) => -host,
            (Class::Seam(Seam::Call { .. }), _) => -call,
            (Class::Seam(_) | Class::Prefix, _) => 0,
        };
        block.loops = loops;
        block.add(weight, used);
        // (In form N: a call costs `CALL_N` there. In form T such a function gains with code.)
        block.quiet |= control == Control::Nested && used == SiteUse::Plain && f.quiet_site(&insn);
        block.sure |= used == SiteUse::Unused
            && !matches!(
                insn.opcode,
                Opcode::GetNamedProperty | Opcode::GetNamedPropertyStar
            );
        each_target(f, &insn, |to| block.to.push(to));
        let flags = insn.opcode.info().flags;
        if [F::JUMP, F::SWITCH, F::TERMINATOR]
            .iter()
            .any(|&f| flags.contains(f))
        {
            block.never |= matches!(insn.opcode, Opcode::Throw | Opcode::ReThrow);
            block.ends = flags.contains(F::TERMINATOR);
            block.returns = insn.opcode == Opcode::Return;
            block.suspends = insn.opcode == Opcode::SuspendGenerator;
            block.polls = f.loop_polls(&insn);
            start(&mut blocks, insn.next_offset());
        }
    }
    blocks
}

/// Starts a block at `at`, if the last one has an instruction already.
fn start(blocks: &mut Vec<Block>, at: u32) {
    if blocks.last().is_none_or(|b| b.at != at) {
        blocks.push(Block {
            at,
            ..Block::default()
        });
    }
}

/// Calls `to` with each offset where `insn` can go, but for the next instruction.
fn each_target(f: FunctionRef<'_>, insn: &Instruction<'_>, mut to: impl FnMut(u32)) {
    let table = match insn.opcode {
        Opcode::SwitchOnSmi => insn.operand(0),
        Opcode::SwitchOnGeneratorState => insn.operand(1),
        _ => return insn.jump_target().into_iter().for_each(to),
    };
    let table = usize::try_from(table)
        .ok()
        .and_then(|k| f.constants().get(k));
    if let Some(Constant::JumpTable(t)) = table {
        // The distance 0 is a hole of the table.
        let all = t.iter().filter(|&&d| d != 0);
        all.filter_map(|&d| insn.offset.checked_add(d))
            .for_each(&mut to);
    }
}

/// Takes a loop away from each block of its text that does not come back to its header. Such a block is on
/// a way out (a `return`, a `break`, a `throw`), and 1 run of the loop takes 1 way out ([`loops_run`] says
/// if a run has more passes than that):
///
/// ```text
/// header -> test -> body -> JumpLoop to the header        each block counts 8 times
///             |
///             +---> `new`, a store, `return`              each block counts 1 time
/// ```
///
/// Each loop walks back from its end, up to `DEPTH_MAX` or more around each block. The work has a bound,
/// because very many loops can be one in another: the ones after it keep all of their text.
fn leave_loops(blocks: &mut [Block], ways: &Ways) {
    if blocks.iter().all(|b| b.loops == 0) {
        return;
    }
    // The number of the last loop that has the block.
    let mut within = vec![0u32; blocks.len()];
    let mut loops = 0;
    let mut left = 4 * DEPTH_MAX as usize * blocks.len();
    let mut work = Vec::new();
    for last in 0..blocks.len() {
        for &head in &ways.to.all[ways.to.of(last)] {
            let head = head as usize;
            if head > last {
                continue;
            }
            loops += 1;
            within[last] = loops;
            within[head] = loops;
            if head < last {
                work.push(last);
            }
            while let Some(i) = work.pop() {
                let from = &ways.from.all[ways.from.of(i)];
                left = left.saturating_sub(1 + from.len());
                // A generator goes on behind its suspend.
                let resumed = (i > 0 && blocks[i - 1].suspends).then(|| i - 1);
                for p in from.iter().map(|&p| p as usize).chain(resumed) {
                    if (head..=last).contains(&p) && within[p] != loops {
                        within[p] = loops;
                        work.push(p);
                    }
                }
            }
            for i in head..=last {
                if within[i] != loops {
                    blocks[i].loops = blocks[i].loops.saturating_sub(1);
                }
            }
            left = left.saturating_sub(last - head);
            if left == 0 {
                return;
            }
        }
    }
}

/// Marks the blocks that never ran as far as the feedback and the flow say. A block is one of them
///
/// ```text
/// - if its sites have no record, and a named or global one is among them
/// - if it ends in a throw (`blocks`)
/// - if each way to it comes from such a block; no way goes to the entry of an exception handler
/// - if no site of it has a record and each way from it goes to such a block
/// ```
///
/// So the exits of a `for-of` loop that close its iterator count nothing: only a throw or a `break`
/// takes them.
///
/// In form N under the feedback mode `window` nothing is known of a block if each of its sites with no record
/// that keeps one of its runs is a named load, and another site is a quiet one (`FunctionRef::quiet_site`). It can
/// be the call of a method of a number, and `full` would show that it ran. So it counts as one that runs. (As one
/// that never ran it left the 2 calls of a loop out, and the program took longer than in T0 on Windows.)
///
/// No IC keeps a named load from a number, a boolean or a symbol, so a block with such a load looks as
/// if it never ran, and by the flow the blocks behind it too. The entry of the function ran for sure.
/// For another block the flow is not believed, and each block with no record counts nothing by itself
/// alone, when
///
/// ```text
/// - it says that a block with a record never ran (the end of a loop with a poll has one)
/// - it leaves no way to a return, and the function has returned (`returned`)
/// - the function is very hot (`flow` is false: FLOW_MAX)
/// ```
fn never_run(blocks: &mut [Block], ways: &mut Ways, returned: bool, flow: bool) {
    let Some(entry) = blocks.first_mut() else {
        return;
    };
    entry.ran = true;
    // The throws and the handlers. A record there says only that they ran once.
    let rare = |i: &usize| blocks[*i].never || ways.ins[*i] == 0;
    let rare: Vec<usize> = (0..blocks.len()).filter(rare).collect();
    ways.close(blocks, rare, None);
    let unused = |i: &usize| {
        let b = &blocks[*i];
        !b.never && b.unused && !b.ran && (b.sure || !b.quiet)
    };
    let unused: Vec<usize> = (0..blocks.len()).filter(unused).collect();
    if unused.is_empty() {
        return;
    }
    let returns = |blocks: &[Block]| blocks.iter().any(|b| b.returns && !b.never);
    let needs_return = returned && returns(blocks);
    let before: Vec<bool> = blocks.iter().map(|b| b.never).collect();
    let by_rare = ways.closed.clone();
    if flow
        && ways.close(blocks, unused.clone(), Some(&by_rare))
        && (!needs_return || returns(blocks))
    {
        return;
    }
    for (b, never) in blocks.iter_mut().zip(before) {
        b.never = never;
    }
    for i in unused {
        blocks[i].never = true;
    }
}

/// The ways between the blocks of a function.
struct Ways {
    /// The blocks where each block goes, and the ones from where it is reached.
    to: Lists,
    from: Lists,
    /// The ways out of and into each block that may run. The entry has one from outside.
    outs: Vec<u32>,
    ins: Vec<u32>,
    /// A way into the block does not run.
    closed: Vec<bool>,
}

/// A list of numbers for each block, one after another.
struct Lists {
    /// Where the list of each block starts, and the end of the last one.
    at: Vec<u32>,
    all: Vec<u32>,
}

impl Lists {
    /// The place of the list of `i`.
    fn of(&self, i: usize) -> core::ops::Range<usize> {
        self.at[i] as usize..self.at[i + 1] as usize
    }

    fn lengths(&self) -> Vec<u32> {
        self.at.windows(2).map(|w| w[1] - w[0]).collect()
    }
}

impl Ways {
    fn of(blocks: &[Block]) -> Ways {
        let n = blocks.len();
        let place = |to: u32| blocks.binary_search_by_key(&to, |b| b.at).ok();
        let mut to = Lists {
            at: Vec::with_capacity(n + 1),
            all: Vec::with_capacity(2 * n),
        };
        // First the number of ways into each block, 1 place further on; then where its list goes on.
        let mut into = vec![0u32; n + 1];
        for (i, b) in blocks.iter().enumerate() {
            to.at.push(to.all.len() as u32);
            let next = (!b.ends && i + 1 < n).then_some(i + 1);
            for t in b.to.iter().filter_map(place).chain(next) {
                to.all.push(t as u32);
                into[t + 1] += 1;
            }
        }
        to.at.push(to.all.len() as u32);
        for i in 0..n {
            into[i + 1] += into[i];
        }
        let mut from = Lists {
            at: into.clone(),
            all: vec![0; to.all.len()],
        };
        for i in 0..n {
            for &t in &to.all[to.of(i)] {
                let end = &mut into[t as usize];
                from.all[*end as usize] = i as u32;
                *end += 1;
            }
        }
        let (outs, mut ins) = (to.lengths(), from.lengths());
        ins[0] += 1;
        Ways {
            to,
            from,
            outs,
            ins,
            closed: vec![false; n],
        }
    }

    /// The blocks `work` never run: marks them and what follows from it (`never_run`). A block comes
    /// into the list 1 time at most, so the time is linear in the ways. With `doubt` a block with a
    /// record ends it: false, if no way to that block was closed before (`doubt`).
    fn close(
        &mut self,
        blocks: &mut [Block],
        mut work: Vec<usize>,
        doubt: Option<&[bool]>,
    ) -> bool {
        for &i in &work {
            blocks[i].never = true;
        }
        while let Some(i) = work.pop() {
            for &t in &self.to.all[self.to.of(i)] {
                let t = t as usize;
                self.ins[t] -= 1;
                self.closed[t] = true;
                if self.ins[t] == 0 && !blocks[t].never {
                    if blocks[t].ran && doubt.is_some_and(|closed| !closed[t]) {
                        return false;
                    }
                    blocks[t].never = true;
                    work.push(t);
                }
            }
            for &f in &self.from.all[self.from.of(i)] {
                let f = f as usize;
                self.outs[f] -= 1;
                if self.outs[f] == 0 && !blocks[f].ran && !blocks[f].never {
                    blocks[f].never = true;
                    work.push(f);
                }
            }
        }
        true
    }
}

/// What the table call of the class S or F opcode `op` loses.
fn step(op: Opcode) -> i64 {
    use Opcode as O;
    match op {
        // `op!(..) { Flow::Cold }` (`ep9_vm`, `interp/ops.rs`), or a fast body that seldom answers.
        O::CreateArrayFromIterable
        | O::CreateCatchContext
        | O::CreateRestParameter
        | O::CreateUnmappedArguments
        | O::DeletePropertySloppy
        | O::DeletePropertyStrict
        | O::GetTemplateObject
        | O::TestIn => LEAN_COLD,
        // (`t1_step`)
        O::CreateBlockContext
        | O::CreateClosure
        | O::CreateEmptyArrayLiteral
        | O::CreateEmptyObjectLiteral
        | O::CreateFunctionContext
        | O::CreateRegExpLiteral
        | O::ForInEnumerate
        | O::GetIterator => QUICK,
        _ if is_lean_step(op) => LEAN,
        _ => STEP,
    }
}

/// The call of the class field initializer, for which form T pushes a frame.
fn runs_initializer(insn: &Instruction<'_>) -> bool {
    insn.opcode == Opcode::CallRuntime
        && insn.operand(0) == RuntimeId::RunClassFieldsInitializer as i64
}

/// One of the 3 steps of a `yield` or an `await`, which have templates of their own (`ep9_baseline`
/// `templates/generator.rs`).
fn generator_step(insn: &Instruction<'_>) -> bool {
    match insn.opcode {
        Opcode::SuspendGenerator | Opcode::ResumeGenerator => true,
        Opcode::CallRuntime => insn.operand(0) == RuntimeId::GeneratorGetResumeMode as i64,
        _ => false,
    }
}

/// The weight of a [`generator_step`]. The way out and the way back in come in pairs, so the suspend has the
/// weight of both.
fn generator_gain(insn: &Instruction<'_>, control: Control) -> i64 {
    match (insn.opcode, control) {
        (_, Control::Nested) => -step(insn.opcode),
        (Opcode::CallRuntime, _) => INLINE,
        // The text runs the T0 step for a longer list.
        _ if insn.operand(2) > GENERATOR_LIST_MAX => -step(insn.opcode),
        (Opcode::SuspendGenerator, _) => SUSPEND + SAVED * insn.operand(2),
        _ => 0,
    }
}

/// A basic block: its gain, what its sites say about its runs, and where it goes.
#[derive(Default)]
struct Block {
    /// The offset of its first instruction.
    at: u32,
    /// The loops around it.
    loops: u32,
    /// The weights of its instructions.
    sum: i64,
    /// A site has a record.
    ran: bool,
    /// A site that keeps a record of its runs has none.
    unused: bool,
    /// One of these is no named load, so no receiver explains it.
    sure: bool,
    /// Another site would have a record of its runs under the feedback mode `full` ([`never_run`]).
    quiet: bool,
    /// It counts nothing ([`never_run`]).
    never: bool,
    /// The targets of its last instruction.
    to: Targets,
    /// It does not go on to the next block.
    ends: bool,
    /// It ends in a return.
    returns: bool,
    /// It ends in the suspend of a generator.
    suspends: bool,
    /// The samples at the end of a pass of the loop that it ends.
    polls: u32,
}

/// Where a block goes: to 1 place at most, but for a switch.
#[derive(Clone, Default)]
struct Targets {
    first: Option<u32>,
    more: Vec<u32>,
}

impl Targets {
    fn push(&mut self, to: u32) {
        if self.first.is_none() {
            self.first = Some(to);
        } else {
            self.more.push(to);
        }
    }

    fn iter(&self) -> impl Iterator<Item = u32> {
        self.first.into_iter().chain(self.more.iter().copied())
    }
}

impl Block {
    /// What it adds to the gain of the function, if it ran.
    fn gain(&self) -> i64 {
        self.sum.saturating_mul(passes(self.loops))
    }

    /// In a block that ran, a site with no record has a case that no IC keeps, which is a table call.
    fn add(&mut self, weight: i64, used: SiteUse) {
        self.sum = self.sum.saturating_add(weight);
        self.unused |= used == SiteUse::Unused;
        self.ran |= !matches!(used, SiteUse::Unused | SiteUse::Plain);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use ep9_baseline::{Control, GENERATOR_LIST_MAX};
    use ep9_vm::tier::{
        FunctionRef, HOTNESS_MAX, HotReason, TierCx, TierHooks, TierStart, TierState, TierWord,
    };
    use ep9_vm::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, Local};

    use super::{
        Ask, Block, Code, DISPATCH, DISPATCH_N, EARLY, FIRST_CALLS, GENERATOR, HOST, INLINE, LEAN,
        LEAN_COLD, MOVE, QUICK, RUNS, STEP, Targets, Ways, Weights, X64, asks, gain, gain_from,
        leave_loops, loops_run, never_run,
    };

    /// One sample: the name of the function, the reason, its gain, its state after the hook, and its tier
    /// word before it.
    type Sample = (String, HotReason, i64, TierState, TierWord);

    thread_local! {
        /// `FIRST_CALLS`. The other tests ask from the hotness 2 on: a test cannot run 80,000 calls of
        /// each function in a debug build.
        pub(super) static FIRST: Cell<u32> = const { Cell::new(2) };
        /// The feedback mode of the programs of this test: each record, or as the library (`window`).
        static MODE: Cell<Feedback> = const { Cell::new(Feedback::FULL) };
        static SAMPLES: RefCell<Vec<Sample>> = const { RefCell::new(Vec::new()) };
        /// The samples of the script and of each part of `Turns` that ended.
        static PARTS: RefCell<Vec<Vec<Sample>>> = const { RefCell::new(Vec::new()) };
        /// How often `gain_from` ended at each of its ends ([`ends`]).
        static ENDS: Cell<[u32; 4]> = const { Cell::new([0; 4]) };
    }

    /// `gain_from` says the same as the whole gain, for bounds on both sides of it. Counts its ends:
    /// after the opcodes, after the feedback, a gain below the bound, a gain that reaches it.
    fn ends(f: FunctionRef<'_>, control: Control, gain: i64) {
        let mut ends = ENDS.get();
        for bound in [0, DISPATCH, EARLY, gain, gain.saturating_add(1)] {
            let early = gain_from(f, control, bound, &Weights::CALL);
            assert_eq!(
                early.is_some_and(|g| g >= bound),
                gain >= bound,
                "{f:?}: {gain}, {bound}"
            );
            assert!(early.is_none_or(|g| g == gain), "{f:?}: {early:?}, {gain}");
            let end = match early {
                None if Code::of(f).most() < bound => 0,
                None => 1,
                Some(g) if g < bound => 2,
                Some(_) => 3,
            };
            ends[end] += 1;
        }
        ENDS.set(ends);
    }

    /// The library hook of the sampled tier, then the record of the sample.
    fn sampled(cx: &mut TierCx<'_>, f: FunctionRef<'_>, reason: HotReason, control: Control) {
        let (gain, word) = (if f.has_vector() { gain(f, control) } else { 0 }, f.tier());
        if f.has_vector() {
            ends(f, control, gain);
        }
        (crate::t1::hooks(false, control).on_hot)(cx, f, reason);
        let text = format!("{f:?}");
        let name = text.split('"').nth(1).unwrap_or_default().to_owned();
        SAMPLES.with(|s| {
            s.borrow_mut()
                .push((name, reason, gain, f.tier().state(), word))
        });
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

    /// What the host does after the script: so many calls of the global `turn` with this argument, each
    /// with a microtask checkpoint, and with the end of a request after it if the last part is true.
    type Turns = &'static [(usize, i32, bool)];

    /// The completion value of `src` as an int32 with `exec` under `dispatch`, plus the results of
    /// `turns`. The samples of the script and of each part of `turns` go to `PARTS`.
    fn run(dispatch: Dispatch, exec: ExecOptions, src: &str, turns: Turns) -> i32 {
        let config = IsolateConfig {
            dispatch,
            // Only the test of the typed arrays needs a builtin.
            builtins: src.contains("Uint8Array").then_some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        };
        let mut iso = Isolate::new_with(config, exec).expect("an isolate");
        iso.register_host_function("host", 1, |_, _, _, new_target| Ok(new_target));
        iso.register_host_function("first", 1, |_, _, args, _| {
            FIRST.set(args.get(0).as_int32().expect("an int32") as u32);
            Ok(args.get(0))
        });
        iso.register_host_function("symbol", 0, |cx, _, _, undefined| {
            Ok(cx.new_symbol(undefined)?.into())
        });
        iso.register_host_function("library", 1, |cx, _, args, _| {
            let n = args.get(0).as_int32().expect("an int32");
            (0..n).try_for_each(|_| cx.poll_interrupt())?;
            Ok(args.get(0))
        });
        iso.register_host_function("each", 2, |cx, _, args, _| {
            let n = args.get(0).as_int32().expect("an int32");
            let mut s = Local::int32(0);
            for i in 0..n {
                cx.poll_interrupt()?;
                s = cx.call(args.get(1), Local::undefined(), &[s, Local::int32(i)])?;
            }
            Ok(s)
        });
        iso.register_host_function("later", 2, |cx, _, args, _| {
            cx.enqueue_job(args.get(0), args.get(1))?;
            Ok(Local::undefined())
        });
        let unit =
            ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
                .expect("the script compiles");
        let mut sum = iso
            .with_cx(|cx| cx.run_script(unit, "t.js").map(|v| v.as_int32()))
            .expect("no throw")
            .expect("an int32");
        for &(n, arg, request) in turns {
            end_part();
            for _ in 0..n {
                let r = iso.with_cx_checkpoint(|cx| {
                    let f = cx.global_binding("turn")?.expect("the script has it");
                    Ok(cx
                        .call(f, Local::undefined(), &[Local::int32(arg)])?
                        .as_int32())
                });
                sum = sum.wrapping_add(r.expect("no throw").expect("an int32"));
                if request {
                    iso.request_ended();
                }
            }
        }
        end_part();
        sum
    }

    fn end_part() {
        let mut part = SAMPLES.with(RefCell::take);
        part.retain(|s| s.1 != HotReason::VectorMade);
        PARTS.with(|p| p.borrow_mut().push(part));
    }

    const FORMS: [Control; 2] = [Control::Threaded, Control::Nested];

    /// 8 objects with 8 shapes.
    const MANY: &str = "const M = [{ v: 1 }, { a: 1, v: 1 }, { b: 1, v: 1 }, { c: 1, v: 1 },
                                   { d: 1, v: 1 }, { e: 1, v: 1 }, { f: 1, v: 1 }, { g: 1, v: 1 }];";

    /// The samples of `src` under the sampled tier with code of the form `control`, but the
    /// vector samples. Its result is the one of T0. Always `Some`: each host has both forms.
    fn samples(control: Control, src: &str) -> Option<Vec<Sample>> {
        samples_of_turns(control, src, &[])?.pop()
    }

    /// [`samples`] of `src`, and then of each part of `turns`.
    fn samples_of_turns(control: Control, src: &str, turns: Turns) -> Option<Vec<Vec<Sample>>> {
        // The default of a debug build is the match loop too. Form T code never runs under it
        // (`the_library_form_follows_the_dispatch`), but the choice is the same; a release build
        // also runs the code.
        let (dispatch, table) = match control {
            Control::Nested => (Dispatch::Match, &NESTED),
            Control::Threaded => (Dispatch::DEFAULT, &THREADED),
        };
        crate::permit::grant_for_tests();
        let src = src.to_owned();
        let feedback = MODE.get();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let want = run(dispatch, ExecOptions::jit(), &src, turns);
                PARTS.with(RefCell::take);
                let exec = ExecOptions::jit().tier_hooks(table, TierStart::Sampled);
                let exec = exec.feedback(feedback);
                let got = run(dispatch, exec, &src, turns);
                assert_eq!(got, want, "the sampled tier against T0");
                let _ = tx.send((PARTS.with(RefCell::take), ENDS.get()));
            })
            .unwrap();
        let s = rx.recv_timeout(std::time::Duration::from_secs(60));
        let (parts, ends) = s.expect("the time guard, or a failure in the thread");
        ENDS.set(ends);
        Some(parts)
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

    /// Each sample of `name` finds a loss, and the function stays Idle: a later one may ask again. (Under
    /// `window` the first one can come before the first record, and it decides nothing.)
    fn loses(s: &[Sample], name: &str) -> bool {
        let window = MODE.get() == Feedback::WINDOW;
        of(s, name)
            .iter()
            .all(|s| s.3 == TierState::Idle && (s.2 < 0 || window && s.4.hotness() == 1))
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

    /// A ToBoolean has no table call in its text, as a move, but it does the work of an operator.
    #[test]
    fn a_truth_test_counts_as_an_operator() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "function pick(x) { return x ? 1 : 2; }
                 function not(x) { return !x; }
                 function loop(n) { let s = 0; for (let i = 0; i < n; i++) { s += pick(i & 1); if (not(i & 3)) s++; } return s | 0; }
                 let r = 0; for (let k = 0; k < 20; k++) r = (r + loop(5000)) | 0; r;",
            ) else {
                continue;
            };
            for (name, moves) in [("pick", 3), ("not", 1)] {
                let of = of(&s, name);
                assert!(
                    of.iter().all(|s| s.2 == INLINE + moves * MOVE),
                    "{control:?}: {of:?}"
                );
            }
        }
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
    /// dispatch, which costs more in form N. The small one gets code where the text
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
        let (large, middle) = (rounds(30), rounds(6));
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
            let bound = match control {
                Control::Threaded => DISPATCH,
                Control::Nested => DISPATCH_N,
            };
            // The gains lie on the 2 sides of the bound, so the choice below shows the rule.
            let gain = |name| of(&s, name)[0].2;
            assert!(gain("get hash") >= bound, "{s:?}");
            assert!((0..bound).contains(&gain("get small")), "{s:?}");
            assert!((500..1000).contains(&gain("get middle")), "{s:?}");
            for name in ["get hash", "get middle", "get small"] {
                let of = of(&s, name);
                assert!(name == "get hash" || of.iter().all(|s| s.1 == HotReason::DispatchCall));
                assert_eq!(
                    has_code(&s, name),
                    gain(name) >= bound,
                    "{control:?}: {of:?}"
                );
            }
        }
    }

    /// The same small leaf: T1 text that calls it gives it code, and a caller that stays in T0 (a small
    /// callback of Rust) does not. A small getter that polls at a call of its own gets none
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
                 r = (r + each(60000, (s, k) => (s + alone(k, s)) | 0)) | 0;
                 r = (r + each(60000, (s) => (s + o.back) | 0)) | 0;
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

    /// T1 text calls the leaf after T0 did for a while: 1 such sample gives it no code, as its other
    /// callers would pay the entry. It gets code when the calls come from the text only.
    #[test]
    fn a_leaf_needs_calls_in_a_row_from_t1_code() {
        let Some(s) = samples(
            Control::Threaded,
            "function warm(a, b) { return a ^ b; }
             function leaf(a, b) { return (a ^ b) & 1023; }
             function loop(f, n) { let s = 1; for (let i = 0; i < n; i++) s = f(s, i); return s; }
             let r = loop(warm, 60000);
             for (let k = 0; k < 6; k++) {
                 for (let i = 0; i < 17000; i++) r = leaf(r, i);
                 r = r + loop(leaf, 1500);
             }
             r + loop(leaf, 200000);",
        ) else {
            return;
        };
        let leaf = of(&s, "leaf");
        let calls = leaf.iter().filter(|s| s.1 == HotReason::CallPoll);
        let calls: Vec<(u32, TierState)> = calls.map(|s| (s.4.direct(), s.3)).collect();
        let (last, before) = calls.split_last().expect("a sample from T1 code");
        // The list has the samples up to the compile, and those after it.
        let code = calls.iter().position(|c| c.1 == TierState::Installed);
        let code = code.expect("the leaf gets code");
        assert_eq!(last.1, TierState::Installed, "{leaf:?}");
        assert!(before[..code].iter().any(|c| c.0 == 1), "{leaf:?}");
        assert!((2..8).contains(&calls[code].0), "{leaf:?}");
    }

    /// The question at a sample: the hotness, the direct calls in a row, the reason, the answer.
    #[test]
    fn a_sample_asks_at_a_power_of_2_or_when_the_calls_become_direct() {
        use HotReason::{CallPoll as T1, DispatchCall as T0, LoopPoll as Loop};
        FIRST.set(FIRST_CALLS);
        for (hotness, direct, reason, want) in [
            (1, 1, T1, None),
            (2, 2, T1, Some(Ask::Direct)),
            (2, 1, T1, Some(Ask::Early)),
            (3, 2, T1, Some(Ask::Direct)),
            // Each later one waits for a power of 2 again.
            (4, 3, T1, Some(Ask::Direct)),
            (5, 4, T1, None),
            // Not in a row: as a call from T0.
            (4, 1, T1, Some(Ask::Early)),
            (8, 1, T1, Some(Ask::Dispatch)),
            (1, 0, T0, None),
            (2, 0, T0, Some(Ask::Early)),
            (3, 0, T0, None),
            (4, 0, T0, Some(Ask::Early)),
            (8, 0, T0, Some(Ask::Dispatch)),
            (9, 0, T0, None),
            // A hot function needs more of them.
            (9, 2, T1, None),
            (10, 3, T1, Some(Ask::Direct)),
            (30, 4, T1, None),
            (31, 5, T1, Some(Ask::Direct)),
            (64, 9, T1, Some(Ask::Dispatch)),
            (64, 10, T1, Some(Ask::Direct)),
            (60_000, 63, T1, None),
            (60_001, 64, T1, Some(Ask::Direct)),
            (1, 0, Loop, None),
            (2, 0, Loop, Some(Ask::Dispatch)),
            (3, 2, Loop, None),
            (4, 9, Loop, Some(Ask::Dispatch)),
        ] {
            let got = asks(hotness, direct, reason, false);
            assert_eq!(got, want, "{hotness} {direct} {reason:?}");
        }
        // After a question that waited for records, each direct call asks, and nothing else does.
        for (hotness, direct, reason, want) in [
            (10, 4, T1, Some(Ask::Direct)),
            (17, 4, T1, Some(Ask::Direct)),
            (17, 3, T1, None),
            (10, 0, T0, None),
            (10, 4, Loop, None),
        ] {
            let got = asks(hotness, direct, reason, true);
            assert_eq!(got, want, "{hotness} {direct} {reason:?}, again");
        }
    }

    /// The feedback counts: the same body gains with one kind of operand and loses with another.
    #[test]
    fn a_function_of_steps_stays_in_t0() {
        let six = |text: &str| (0..6).map(|_| text).collect::<Vec<_>>().join(" ");
        let body = |text: &str| format!("(x, y) {{ let r = 0; {} return r; }}", six(text));
        // The body, the arguments of a call that gains, the ones of a call that loses.
        let rows = [
            // An index of an Array, of another object.
            ("r = x[y];", "[1, 2], 1", "{ a: 1 }, 1"),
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
        ];
        for (k, (text, gains, loses_with)) in rows.into_iter().enumerate() {
            // (`window` keeps no record of a double: `a_counter_that_is_a_double_gets_code_under_window`.)
            if MODE.get() == Feedback::WINDOW && matches!(k, 1 | 2) {
                continue;
            }
            let Some(s) = samples(
                Control::Threaded,
                &format!(
                    "{MANY}
                     const A = {{ v: 1 }}, O = [A, {{ w: 1, v: 2 }}];
                     const G = [A, {{ get v() {{ return 3; }} }}], S = ['a', 'bc'];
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
            assert!(loses(&s, "steps"), "{text}: {s:?}");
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
            // A table call that runs the T0 body, and the call of a host function, cost less than the
            // operators around them gain.
            ("r = typeof x; r = x ^ y; r = x & y; r = x | y;", "i, 3"),
            (
                "r = x(y); r = y ^ 1; r = y & 3; r = y | 2; r = y >> 1; r = y << 1;",
                "host, i",
            ),
            (
                "r = []; r = x % 7; r = () => r; r = x | y; r = x ^ y; r = x & y; r = x << y; r = x >> y;",
                "i, 3",
            ),
            ("B = x; r = x ^ y; B = y; r = x | y;", "i, 3"),
            ("r = { v: x }; r = x ^ y; r = x & y; r = { v: y };", "i, i"),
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

    /// The loss of each kind of table call: the gain of a function with 1 of them, against the one
    /// without it. The moves around it gain up to 40.
    #[test]
    fn each_table_call_has_its_cost() {
        for (text, cost) in [
            ("r = () => 1;", QUICK),
            ("r = [];", QUICK),
            ("r = x % 7;", LEAN),
            ("r = y in x;", LEAN_COLD),
            ("r = [...x];", LEAN_COLD),
            ("r = x ** 1;", STEP),
            ("h(...x);", LEAN_COLD + STEP),
            ("h(1);", HOST),
            ("h(1, 2, 3);", HOST),
        ] {
            let Some(s) = samples(
                Control::Threaded,
                &format!(
                    "function f(a) {{ return a; }}
                     function without(x, y, h) {{ let r = 0; f(y); return r; }}
                     function with(x, y, h) {{ let r = 0; f(y); {text} return r; }}
                     const A = [3, 4];
                     for (let i = 0; i < 60000; i++) {{ without(A, 1, host); with(A, 1, host); }}
                     1;"
                )
                .replace("with(", "within("),
            ) else {
                return;
            };
            // An early sample may not know the target of a call: a site names it near a poll only.
            let gain = |name| of(&s, name).iter().map(|s| s.2).min().expect("a sample");
            let loss = gain("without") - gain("within");
            assert!((cost - 40..=cost).contains(&loss), "{text}: {loss}, {cost}");
        }
    }

    /// A keyed load by a name counts nothing, one of a character gains, and one with other keys or receivers
    /// is a step.
    #[test]
    fn a_keyed_load_has_the_cost_of_its_key() {
        for (access, cost) in [
            ("o[k]", 0),
            ("t[i]", -INLINE),
            ("t[k]", STEP),
            ("o[i]", STEP),
            ("r[k]", STEP),
            ("a[k]", STEP),
        ] {
            let Some(s) = samples(
                Control::Threaded,
                &format!(
                    "function f(a) {{ return a; }}
                     function without(o, k, t, a, i) {{ let r = i ? o : t; f(i); return r; }}
                     function within(o, k, t, a, i) {{ let r = i ? o : t; f(i); r = {access}; return r; }}
                     const O = {{ v: 1 }}, A = [3, 4];
                     for (let i = 0; i < 60000; i++) {{ without(O, 'v', 'text', A, i & 1); within(O, 'v', 'text', A, i & 1); }}
                     1;"
                ),
            ) else {
                return;
            };
            let gain = |name| of(&s, name).iter().map(|s| s.2).min().expect("a sample");
            let loss = gain("without") - gain("within");
            assert!(
                (cost - 40..=cost).contains(&loss),
                "{access}: {loss}, {cost}"
            );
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
                     if (i === bad) c = (LL + 1) ** 2 ** (c & 1) ** 2 ** (c & 3) ** 2;
                     c = (c + i) & 1023;
                     c = (c ^ (c >> 3)) & 511;
                     c = (c ^ (c >> 2)) & 255;
                     c = (c ^ (c >> 1) ^ (c >> 4)) & 127;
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

    /// A way out of a loop counts once if a call runs many passes: `find` makes objects, table calls, in the
    /// way out of its search, and `make` makes them in each pass. `next` makes them in the way out too, but
    /// its loop goes back once at most in a call, so its samples keep the count of the text.
    #[test]
    fn a_way_out_of_a_loop_counts_once() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "class Node { constructor(k) { this.k = k; this.l = this.r = null; } }
                 let root = new Node(512);
                 function find(k) {
                     let n = root;
                     for (;;) {
                         if (k === n.k) return n.k & 7;
                         if (k < n.k) { if (!n.l) { n.l = new Node(k); new Node(k); new Node(k); return 1; } n = n.l; }
                         else { if (!n.r) { n.r = new Node(k); new Node(k); new Node(k); return 2; } n = n.r; }
                     }
                 }
                 function make(k) {
                     let n = root;
                     for (let i = 0; i < 12; i++) { n = new Node(k); n = new Node(i); }
                     return n.k & 7;
                 }
                 const dead = [0, 1, 0, 0, 1, 0, 1, 0];
                 let at = 0;
                 function next() {
                     for (;;) {
                         const i = at;
                         at = (i + 1) & 7;
                         if (dead[i] === 1) continue;
                         new Node(i); new Node(i);
                         return new Node(i);
                     }
                 }
                 function trees(n) {
                     let s = 0, x = 7;
                     for (let i = 0; i < n; i++) {
                         if ((i & 255) === 0) root = new Node(512);
                         x = (x * 5 + 3) & 1023; s = (s + find(x)) & 1023;
                     }
                     return s;
                 }
                 let r = 0;
                 for (let k = 0; k < 12; k++) r = (r + trees(6000)) & 65535;
                 for (let k = 0; k < 9000; k++) r = (r + make(k)) & 65535;
                 for (let k = 0; k < 120000; k++) r = (r + next().k) & 65535;
                 r;",
            ) else {
                continue;
            };
            for name in ["make", "next"] {
                // (The vector of its first sample is new.)
                let gains: Vec<_> = of(&s, name)[1..].iter().map(|s| s.2).collect();
                assert!(
                    gains.len() > 2 && gains.iter().all(|&g| g < 0),
                    "{name}: {s:?}"
                );
                assert!(!has_code(&s, name), "{control:?} {name}: {s:?}");
            }
            // In form N the constructs cost more than the search gains.
            if control == Control::Threaded {
                let find = of(&s, "find");
                assert!(find[1].2 < 0 && find.last().unwrap().2 > 0, "{s:?}");
                assert!(has_code(&s, "find"), "{s:?}");
            }
        }
    }

    /// Form N keeps the count of the text: a cursor whose loop goes back once in each call, and a loop with a
    /// short loop in it, stay in T0. (Without that both get code here: a loop that goes back once is at the
    /// limit of `loops_run`.)
    #[test]
    fn form_n_keeps_the_count_of_the_text() {
        let Some(s) = samples(
            Control::Nested,
            "let at = 0;
             function next() {
                 for (;;) { const i = at; at = i + 1; if ((i & 1) === 0) continue; return [(i ** 1) & 7, i & 3]; }
             }
             function scan(n) {
                 let p = 0; const out = [];
                 while (p < n) {
                     for (;;) {
                         const c = p++;
                         if ((c & 3) === 1) continue;
                         const loc = { c, p }; out.push({ c, loc }); out.push([c, p]);
                         break;
                     }
                 }
                 return out.length;
             }
             let r = 0;
             for (let k = 0; k < 200000; k++) r = (r + next()[0]) & 65535;
             for (let k = 0; k < 100; k++) r = (r + scan(3000)) & 65535;
             r;",
        ) else {
            return;
        };
        assert!(!has_code(&s, "next") && !has_code(&s, "scan"), "{s:?}");
    }

    /// An instruction in 2 loops counts more than one in 1 loop: `sum` has its table calls in the outer loop
    /// and its operators in the inner one, and `powers` has them the other way round.
    #[test]
    fn a_loop_in_a_loop_counts_more() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "function sum(n) {
                     let s = 1;
                     for (let i = 0; i < 4; i++) {
                         s = s ** 1; s = s ** 1; s = s ** 1;
                         for (let j = 0; j < n; j++) s = (s * 5 + j) & 1023;
                     }
                     return s;
                 }
                 function powers(n) {
                     let s = 1;
                     for (let i = 0; i < 4; i++) {
                         s = (s * 5 + i) & 1023; s = (s * 3 + i) & 1023; s = (s * 7 + i) & 1023;
                         for (let j = 0; j < n; j++) s = (s ** 1) ** 1;
                     }
                     return s;
                 }
                 let r = 0;
                 for (let k = 0; k < 6000; k++) r = (r + sum(9) + powers(9)) & 65535;
                 r;",
            ) else {
                continue;
            };
            assert!(has_code(&s, "sum"), "{control:?}: {s:?}");
            assert!(!has_code(&s, "powers"), "{control:?}: {s:?}");
            let last = of(&s, "powers").last().unwrap().2;
            assert!(last < 0, "{control:?}: {s:?}");
        }
    }

    /// The text before a suspend in a loop is in the loop: `walk` gains there, a pass of its loop gains nothing
    /// without it, and its table calls are in the way out.
    #[test]
    fn the_text_before_a_suspend_counts_as_a_pass() {
        let work = "s = ((s << 3) - s + i) & 1023; s = ((s ^ i) + (s >> 2) - (i & 7)) & 1023;
                    s = ((s << 1) ^ (s >> 3) + (i | 1)) & 1023; s = (s + (s & 15) - (i ^ 3) + (s >> 4)) & 1023;";
        let steps = "s = s ** 1; ".repeat(40);
        let Some(s) = samples(
            Control::Threaded,
            &format!(
                "function* walk(n) {{
                     let s = 1;
                     for (let i = 0; ; i++) {{
                         s = (s ** 1) ** 1;
                         if ((i & 7) === 7) {{ {work} {work} yield s; }}
                         if (i === n) {{ {steps} return s; }}
                     }}
                 }}
                 let r = 0;
                 for (let k = 0; k < 6000; k++) for (const v of walk(40)) r = (r + v) & 65535;
                 r;"
            ),
        ) else {
            return;
        };
        let walk = of(&s, "walk");
        let first = walk.iter().find(|s| s.2 > 0);
        assert!(
            walk[1].2 < 0 && first.is_some_and(|s| s.4.hotness() >= 4),
            "{walk:?}"
        );
    }

    /// The count of the ways out only adds code: `search` has its gain in the way out, and it stays when the
    /// samples say that a call runs many passes.
    #[test]
    fn a_gain_in_a_way_out_stays() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "function search(n) {
                     let s = 1;
                     for (let i = 0; ; i++) {
                         s = (s ** 1) ** 1;
                         if (i === n) return (s * 5 + i) & 1023;
                     }
                 }
                 let r = 0;
                 for (let k = 0; k < 6000; k++) r = (r + search(30)) & 65535;
                 r;",
            ) else {
                continue;
            };
            let search = of(&s, "search");
            let gains: Vec<_> = search.iter().map(|s| s.2).collect();
            assert!(
                gains.len() > 8 && gains[8] == gains[1],
                "{control:?}: {search:?}"
            );
        }
    }

    /// The samples that say that a call runs many passes.
    #[test]
    fn many_passes_are_2_for_each_other_sample_and_4() {
        for (polls, others, many) in [
            (0, 0, false),
            (3, 0, false),
            (4, 0, true),
            (5, 1, false),
            (6, 1, true),
            (11, 4, false),
            (12, 4, true),
            (20_000, 10_000, false),
            (20_004, 10_000, true),
        ] {
            assert_eq!(loops_run(polls, polls + others), many, "{polls} {others}");
        }
        // More polls than samples.
        assert!(!loops_run(100, 99) && !loops_run(u32::MAX, 0));
        // No number is too large.
        assert!(!loops_run(u32::MAX, u32::MAX) && !loops_run(0, u32::MAX));
        // The hotness goes on at its half: 98,304 samples, 22,112 of them at the end of a pass.
        assert!(!loops_run(22_112, HOTNESS_MAX / 2 + 1) && loops_run(22_112, 32_767));
    }

    /// Each end of `gain_from` comes for some function here, and none changes an answer ([`ends`],
    /// which each sample of each test asks). The generator has a suspend in its loop.
    #[test]
    fn the_early_answer_is_the_one_of_the_whole_gain() {
        for control in FORMS {
            ENDS.set([0; 4]);
            let Some(_) = samples(
                control,
                "const o = { v: 1, get g() { return this.v; } }, K = { v: 2 };
                 function small(a) { return a + 1; }
                 function steps(a) { let r = a; for (let i = 0; i < 3; i++) { r = r ** 1; o.v = delete o.w; } return r; }
                 function sum(n) { let s = 0; for (let i = 0; i < n; i++) { s = (s + K.v + i) & 1023; if (s > 5000) s = o.g ** 2; } return s; }
                 function* walk(n) { for (let i = 0; i < n; i++) { yield (i ^ K.v) & 7; } }
                 let r = 0;
                 for (let k = 0; k < 20000; k++) r = (r + small(k) + steps(k & 3) + sum(9)) & 65535;
                 for (let k = 0; k < 4000; k++) for (const v of walk(9)) r = (r + v) & 65535;
                 r;",
            ) else {
                continue;
            };
            let ends = ENDS.get();
            assert!(ends.iter().all(|&n| n > 0), "{control:?}: {ends:?}");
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
                         r = (i & 3) ** 2 ** (i & 1);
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
    /// frame a direct path pushes. Form T text enters a constructor directly.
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
                let direct = control == Control::Threaded && !call.contains("...");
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

    /// T1 text constructs directly, so a small constructor gets code where the text calls it, that of a
    /// class and a plain function. `new F(...a)` goes through the dispatch: the same body gets none.
    #[test]
    fn a_small_constructor_gets_code_below_t1_code() {
        let Some(s) = samples(
            Control::Threaded,
            "const o = { v: 0 }, A = [o, 1];
             function Made(p, x) { p.v = x; }
             class Klass { constructor(p, x) { p.v = x; } }
             class Fields { f = 1; constructor(p, x) { p.v = x; } }
             function Far(p, x) { p.v = x; }
             function makes(n) {
                 // Enough inline work for the loop to get code.
                 let r = 0;
                 for (let i = 0; i < n; i++) {
                     new Made(o, i); new Klass(o, i); new Fields(o, i); new Far(...A);
                     r = (r ^ i ^ (i >> 1) ^ (i >> 2) ^ (i >> 3) ^ (i >> 4) ^ (i >> 5) ^ (i >> 6)) & 1023;
                     r = (r ^ i ^ (i >> 1) ^ (i >> 2) ^ (i >> 3) ^ (i >> 4) ^ (i >> 5) ^ (i >> 6)) & 1023;
                     r = (r ^ i ^ (i >> 1) ^ (i >> 2) ^ (i >> 3) ^ (i >> 4) ^ (i >> 5) ^ (i >> 6)) & 1023;
                 }
                 return r;
             }
             for (let k = 0; k < 60; k++) makes(2500);
             1;",
        ) else {
            return;
        };
        for name in ["makes", "Made", "Klass", "Fields"] {
            assert!(has_code(&s, name), "{name}: {s:?}");
        }
        let far = of(&s, "Far");
        assert!(!has_code(&s, "Far"), "{far:?}");
        // The gain is enough for a direct construct.
        assert!(far.iter().all(|s| s.2 >= 0), "{far:?}");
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

    /// The same choice with the feedback mode of the library, where T0 records only in its cold bodies, in the
    /// period before each question: these tests again.
    #[test]
    fn the_choice_is_the_same_with_the_records_of_a_window() {
        MODE.set(Feedback::WINDOW);
        a_leaf_of_a_loop_gets_code();
        a_function_of_calls_stays_in_t0_in_form_n();
        a_call_from_rust_needs_a_larger_gain();
        a_function_of_steps_stays_in_t0();
    }

    /// Under `window` a double at an int32 operator (`x + 1`, `x++`) leaves no record, as the fast body runs it.
    /// So a function of such counters gets its code at the second sample, and under `full` none: there the site
    /// counts as a table call. (Code is right for a loop of them: such a program took 22% to 37% less time with
    /// it, on a Neoverse N2, an EPYC 7763 and a Xeon 8370C.)
    #[test]
    fn a_counter_that_is_a_double_gets_code_under_window() {
        for (mode, code) in [(Feedback::FULL, false), (Feedback::WINDOW, true)] {
            MODE.set(mode);
            for control in FORMS {
                let Some(s) = samples(
                    control,
                    "function doubles(n) { let s = 0; for (let i = 0.5; i < n; i++) s = s + 1; return s; }
                     let r = 0; for (let k = 0; k < 4; k++) r = (r + doubles(30000)) | 0; r;",
                ) else {
                    continue;
                };
                assert_eq!(has_code(&s, "doubles"), code, "{control:?} {mode:?}: {s:?}");
            }
        }
    }

    /// Under `window` a store into a typed array leaves no record, as the fast body does it whole. So the site
    /// counts as one in line, though T1 text takes a step there, and a loop that fills bytes shows a gain: enough
    /// for code in form T, too little in form N. Under `full` it shows a loss.
    #[test]
    fn a_loop_that_fills_a_typed_array_gets_code_under_window() {
        for (mode, gains) in [(Feedback::FULL, false), (Feedback::WINDOW, true)] {
            MODE.set(mode);
            for control in FORMS {
                let Some(s) = samples(
                    control,
                    "function fill(a, n, v) { for (let i = 0; i < n; i++) a[i] = v; }
                     const a = new Uint8Array(256); let r = 0;
                     for (let k = 0; k < 2000; k++) { fill(a, 256, k & 255); r = (r + a[k & 255]) | 0; } r;",
                ) else {
                    continue;
                };
                let fill = of(&s, "fill");
                assert!(fill.len() > 1, "{control:?} {mode:?}: {s:?}");
                // The first sample can come before the first record.
                assert!(
                    fill[1..].iter().all(|s| (s.2 > 0) == gains),
                    "{control:?} {mode:?}: {s:?}"
                );
                let code = gains && control == Control::Threaded;
                assert_eq!(has_code(&s, "fill"), code, "{control:?} {mode:?}: {s:?}");
            }
        }
    }

    /// The first direct question of a helper can come after a period with no mark. If a cold body had a case in
    /// that period (the elements of an object, where the helper had arrays before), the question waits for 1
    /// period with records, and they say no. With no such case it answers at once, and says yes.
    #[test]
    fn a_direct_question_waits_for_the_records_of_a_new_case() {
        MODE.set(Feedback::WINDOW);
        for (then, waits) in [("T", true), ("A", false)] {
            let Some(s) = samples(
                Control::Threaded,
                &format!(
                    "function same(o, i) {{ return (o[i] === o[i + 1] ? 1 : 0) + (o[i + 1] === o[i + 2] ? 1 : 0); }}
                     function scan(s, n) {{ let c = 0; for (let i = 0; i < n; i++) c = (c + same(s, i & 15)) | 0; return c; }}
                     const A = [0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2], T = {{ ...A }};
                     let r = 0;
                     r = each(55000, (s, k) => (s + same(A, k & 15)) | 0);
                     for (let k = 0; k < 60; k++) r = (r + scan({then}, 2500)) | 0;
                     r;"
                ),
            ) else {
                return;
            };
            assert!(has_code(&s, "scan"), "{s:?}");
            let same = of(&s, "same");
            // The first sample whose calls are enough direct ones, which is no power of 2 and comes after none.
            let first = same
                .iter()
                .position(|s| asks(s.4.hotness(), s.4.direct(), s.1, false) == Some(Ask::Direct));
            let first = first.expect("a direct question");
            let hotness = same[first].4.hotness();
            assert!(
                hotness > 8 && !hotness.is_power_of_two() && !(hotness - 1).is_power_of_two(),
                "{hotness}: {same:?}"
            );
            assert!(same[first].2 >= 0, "the old records gain: {same:?}");
            if waits {
                assert!(!has_code(&s, "same"), "{same:?}");
                assert!(same[first + 1].2 < 0, "the new ones lose: {same:?}");
            } else {
                assert_eq!(same[first].3, TierState::Installed, "{same:?}");
            }
        }
    }

    /// A self-recursive helper warmed on arrays and then called recursively on an object reaches a real recursive
    /// call poll with `MISSED` set. That poll must open the wait and let the helper run under the recording
    /// mark rather than consuming `AGAIN` in the callee half of the same poll and compiling on stale feedback.
    #[test]
    fn a_recursive_direct_question_waits_for_the_records_of_a_new_case() {
        MODE.set(Feedback::WINDOW);
        for (then, waits) in [("T", true), ("A", false)] {
            let Some(s) = samples(
                Control::Threaded,
                &format!(
                    "function same(n, o, i) {{
                         let r = (o[i] === o[i + 1] ? 1 : 0) + (o[i + 1] === o[i + 2] ? 1 : 0);
                         if (n > 0) r = (r + same(n - 1, o, (i + 1) & 15)) | 0;
                         return r;
                     }}
                     const A = [0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2], T = {{ ...A }};
                     let r = 0;
                     r = each(55000, (s, k) => (s + same(0, A, k & 15)) | 0);
                     for (let k = 0; k < 3000; k++) r = (r + same(30, {then}, k & 15)) | 0;
                     r;"
                ),
            ) else {
                return;
            };
            let same = of(&s, "same");
            let first = same
                .iter()
                .position(|s| asks(s.4.hotness(), s.4.direct(), s.1, false) == Some(Ask::Direct));
            let first = first.expect("a direct question");
            let hotness = same[first].4.hotness();
            assert!(
                hotness > 8 && !hotness.is_power_of_two() && !(hotness - 1).is_power_of_two(),
                "{hotness}: {same:?}"
            );
            assert!(same[first].2 >= 0, "the old records gain: {same:?}");
            if waits {
                assert!(!has_code(&s, "same"), "{same:?}");
                assert!(same[first + 1].2 < 0, "the new ones lose: {same:?}");
            } else {
                assert_eq!(same[first].3, TierState::Installed, "{same:?}");
            }
        }
    }

    /// Form N: a block whose named loads have numbers as receivers has no record under `window`, as its calls
    /// have callees with bytecode. It counts as one that runs, with the cost of the calls, as under `full`. A
    /// block with a global load and no record did not run.
    #[test]
    fn a_block_with_calls_and_no_record_is_no_block_that_never_ran() {
        for mode in [Feedback::FULL, Feedback::WINDOW] {
            MODE.set(mode);
            let work = "s = (s ^ i ^ (i >> 1)) & 1023; s = (s + (i & 7) + (s >> 3)) & 1023; s = (s ^ (s >> 2) ^ (i << 1)) & 1023;";
            let Some(s) = samples(
                Control::Nested,
                &format!(
                    "function f(a) {{ return a; }}
                     function numbers(f, n) {{
                         let s = 0, d = .5;
                         for (let i = 0; i < n; i++) {{ if (i > 0) {{ d = d * .5; f(i.v); f(d.v); }} {work} }}
                         return s;
                     }}
                     function never(f, n) {{
                         let s = 0;
                         for (let i = 0; i < n; i++) {{ if (i < 0) {{ f(LL); f(i.v); }} {work} }}
                         return s;
                     }}
                     const LL = 1;
                     let r = 0;
                     for (let k = 0; k < 60; k++) r = (r + numbers(f, 1700) + never(f, 3100)) | 0;
                     r;"
                ),
            ) else {
                return;
            };
            assert!(has_code(&s, "never"), "{mode:?}: {s:?}");
            // (The vector of its first sample is new.)
            let numbers = &of(&s, "numbers")[1..];
            assert!(
                numbers.len() > 2 && numbers.iter().all(|s| s.3 == TierState::Idle && s.2 < 0),
                "{mode:?}: {numbers:?}"
            );
        }
    }

    /// The records begin with the first sample, so that one can see none yet (and it decides nothing). Each
    /// later one does. A private name leaves no step, and a symbol does.
    #[test]
    fn a_window_shows_the_steps_from_the_second_sample_on() {
        MODE.set(Feedback::WINDOW);
        for control in FORMS {
            let Some(s) = samples(
                control,
                "const K = symbol();
                 class P { #a = 1; #b = 2; static hidden(o) { return o.#a + o.#b + o.#a + o.#b; } }
                 class Q { [K] = 1; static open(o) { return o[K] + o[K] + o[K] + o[K]; } }
                 const p = new P, q = new Q;
                 function loop(n) {
                     let r = 0;
                     for (let i = 0; i < n; i++) r = (r + P.hidden(p) + Q.open(q)) & 1023;
                     return r;
                 }
                 let r = 0; for (let k = 0; k < 60; k++) r = (r + loop(2500)) | 0; r;",
            ) else {
                continue;
            };
            let (hidden, open) = (of(&s, "hidden"), of(&s, "open"));
            assert!(hidden.iter().all(|s| s.2 > 0), "{control:?}: {hidden:?}");
            assert!(open.len() > 2, "{open:?}");
            assert!(open[1..].iter().all(|s| s.2 < 0), "{control:?}: {open:?}");
            assert!(!has_code(&s, "open"), "{control:?}: {open:?}");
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

    /// Runs `turns` in both forms and gives the samples of each part of them to `test`.
    fn parts(src: &str, turns: Turns, test: impl Fn(&[Vec<Sample>])) {
        for control in FORMS {
            if let Some(s) = samples_of_turns(control, src, turns) {
                assert_eq!(s.len(), turns.len() + 1);
                test(&s[1..]);
            }
        }
    }

    /// A function with a gain, whose loop runs `n` times.
    const WORK: &str = "function work(n) {
             let s = 0;
             for (let i = 0; i < n; i++) s = (((s ^ i) + (s >> 1)) ^ (i << 2)) & 1023;
             return s;
         }";
    const FEW: i32 = RUNS as i32 / 2;
    const MANY_RUNS: i32 = RUNS as i32 * 4;

    /// A function that pays gets no code while it runs a few times in each request of a server. It gets
    /// its code when it runs often in a request. A host that names no end of a request gives it the
    /// code in both parts, and no function ever waits.
    #[test]
    fn a_function_that_runs_seldom_in_a_request_waits() {
        let src = format!("{WORK} function turn(n) {{ return work(n); }} 0;");
        parts(&src, &[(6_000, FEW, true), (3_000, MANY_RUNS, true)], |p| {
            let paid = of(&p[0], "work");
            assert!(paid.iter().filter(|s| s.2 >= DISPATCH_N).count() > 3);
            assert_eq!(paid.last().map(|s| s.3), Some(TierState::Waiting));
            assert!(!has_code(&p[0], "work") && has_code(&p[1], "work"), "{p:?}");
        });
        parts(&src, &[(6_000, FEW, false)], |p| {
            assert!(has_code(&p[0], "work"), "{p:?}");
            assert!(p[0].iter().all(|s| s.3 != TierState::Waiting), "{p:?}");
        });
    }

    /// The number of samples of `work` up to its code.
    fn samples_to_code(s: &[Sample]) -> Option<usize> {
        let mut of = s.iter().filter(|s| s.0 == "work");
        of.position(|s| s.3 == TierState::Installed)
    }

    /// The past of the server does not count. After much other work a loop in the requests gets its code
    /// after some samples, and after many short requests so does long work with no request.
    #[test]
    fn a_change_of_the_load_changes_the_choice_soon() {
        let src = format!(
            "{WORK}
             function other(n) {{ let s = 0; for (let i = 0; i < n; i++) s = (s ^ i) & 1023; return s; }}
             function turn(n) {{ return n > 100000 ? other(n) : work(n); }} 0;"
        );
        parts(
            &src,
            &[
                (1, FEW, true),
                (2, 1_000_000, false),
                (6_000, MANY_RUNS, true),
            ],
            |p| {
                assert!(has_code(&p[1], "other"), "{p:?}");
                let n = samples_to_code(&p[2]).expect("code");
                assert!(n < 40, "{n}: {p:?}");
            },
        );
        parts(&src, &[(8_000, FEW, true), (1, 100_000, false)], |p| {
            assert!(!has_code(&p[0], "work"), "{p:?}");
            let n = samples_to_code(&p[1]).expect("code");
            assert!(n < 15, "{n}: {p:?}");
        });
    }

    /// 1 large request and 60 small ones in turn: the units count, not the requests.
    #[test]
    fn a_large_request_between_small_ones_gets_code() {
        let src = format!(
            "{WORK} let k = 0; function small(n) {{ return n & 1; }}
             function turn(n) {{ return k++ % 61 === 0 ? work(n) : small(n); }} 0;"
        );
        parts(&src, &[(12_200, 1_000, true)], |p| {
            assert!(has_code(&p[0], "work"), "{p:?}");
            assert!(
                !has_code(&p[0], "small") && !has_code(&p[0], "turn"),
                "{p:?}"
            );
        });
    }

    /// The passes of a loop with code are units of a look too, so a function that it calls in 1 of 60
    /// passes gets its code.
    #[test]
    fn a_rare_call_in_long_work_gets_code() {
        let src = format!(
            "{WORK}
             function long(n) {{
                 let s = 0, k = 0;
                 for (let i = 0; i < n; i++) {{
                     s = (((s ^ i) + (s >> 1)) ^ (i << 2)) & 1023;
                     if (++k === 60) {{ k = 0; s = s ^ work(1); }}
                 }}
                 return s;
             }}
             function turn(n) {{ return n > 1000 ? long(n) : work(n); }} 0;"
        );
        parts(&src, &[(50, FEW, true), (1, 3_000_000, false)], |p| {
            assert!(has_code(&p[1], "long") && has_code(&p[1], "work"), "{p:?}");
        });
    }

    /// The library polls some tens of times for 1 run of a function (`includes`, a callback for each element).
    /// Long work, large requests and requests with 100 runs give the function its code all the same,
    /// requests with 3 runs do not.
    #[test]
    fn long_work_with_library_calls_gets_code() {
        // After short requests: a timer job, large requests, requests of a middle size.
        const JOB: Turns = &[(50, 3, true), (1, 30_000, false)];
        const LARGE: Turns = &[(1_000, 3, true), (20, 3_000, true)];
        const MIDDLE: Turns = &[(1_000, 3, true), (1_500, 100, true)];
        let body = "s = (((s ^ i) + (s >> 1)) ^ (i << 2)) & 1023; ".repeat(24);
        for lib in ["library(40)", "each(20, cb)"] {
            let src = format!(
                "function hot(s, i) {{ {body} return s; }}
                 function cb(s, i) {{ return (s + i) & 1023; }}
                 function turn(n) {{
                     let s = 0;
                     for (let i = 0; i < n; i++) s = (hot(s, i) + {lib}) & 1023;
                     return s;
                 }} 0;"
            );
            for turns in [JOB, LARGE, MIDDLE] {
                parts(&src, turns, |p| {
                    let mut small = p[0].iter().filter(|s| s.0 == "hot");
                    assert!(small.all(|s| s.3 != TierState::Installed), "{lib}: {p:?}");
                    assert!(has_code(&p[1], "hot"), "{lib}: {:?}", of(&p[1], "hot"));
                });
            }
        }
    }

    /// The jobs of a request belong to it: a microtask checkpoint ends nothing.
    #[test]
    fn a_request_goes_on_after_a_checkpoint() {
        let src = format!(
            "{WORK} function turn(n) {{ later(work, n); later(work, n); return work(n); }} 0;"
        );
        const HALF: i32 = RUNS as i32 * 3 / 4;
        const THIRD: i32 = RUNS as i32 / 4;
        parts(&src, &[(3_000, THIRD, true), (3_000, HALF, true)], |p| {
            assert!(!has_code(&p[0], "work") && has_code(&p[1], "work"), "{p:?}");
        });
    }

    /// Work of the library makes no request long: its polls give no sample.
    #[test]
    fn library_work_makes_no_function_warm() {
        let src = format!(
            "{WORK} function turn(n) {{ let s = work(n); library(200); return s + work(n - 4); }} 0;"
        );
        parts(&src, &[(20_000, FEW, true)], |p| {
            assert!(of(&p[0], "work").len() > 20, "{p:?}");
            assert!(!has_code(&p[0], "work"), "{p:?}");
        });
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

    /// A small generator gets code in form T: the bound of the other functions is far above its gain. One that
    /// suspends once and makes table calls gets none. In form N a suspend is a loss, and no generator gets code,
    /// whatever its gain.
    #[test]
    fn a_small_generator_gets_code_in_form_t() {
        for control in FORMS {
            let Some(s) = samples(
                control,
                "function* two(a) { yield a; yield a + 1; }
                 function* steps(o) {
                     delete o.a; delete o.b; delete o.c; delete o.d;
                     delete o.e; delete o.f; delete o.g; delete o.h; yield o;
                 }
                 function* loop(n) {
                     let s = 0;
                     for (let i = 0; i < n; i++) {
                         s = (((s ^ i) + (s >> 1)) ^ (i << 2)) & 1023;
                         s = (((s ^ i) + (s >> 1)) ^ (i << 2)) & 1023;
                     }
                     yield s;
                 }
                 let r = 0;
                 for (const v of loop(50000)) r += v;
                 for (let k = 0; k < 20000; k++) {
                     for (const v of two(4)) r += v;
                     for (const v of steps({})) r += 1;
                 }
                 r & 1023;",
            ) else {
                continue;
            };
            let form_t = control == Control::Threaded;
            for name in ["two", "loop"] {
                assert_eq!(has_code(&s, name), form_t, "{control:?} {name}: {s:?}");
            }
            assert!(!has_code(&s, "steps"), "{control:?}: {s:?}");
            let most = |name| of(&s, name).iter().map(|s| s.2).max().expect("a gain");
            if form_t {
                assert!((GENERATOR..DISPATCH).contains(&most("two")), "{s:?}");
            } else {
                assert!(most("two") < 0, "{s:?}");
                assert!(most("loop") >= DISPATCH_N, "{s:?}");
            }
        }
    }

    /// Most of the gain of a wide generator is in the registers that it saves, and the first bound of the
    /// question knows them (`Code::most`; [`ends`] compares it with the whole gain at each sample).
    #[test]
    fn the_first_bound_knows_the_saved_registers() {
        let vars: Vec<_> = (0..60).map(|i| format!("v{i}")).collect();
        let Some(s) = samples(
            Control::Threaded,
            &format!(
                "function* wide(o) {{ var {}; yield o; yield o; yield o; }}
                 function next(k) {{ return k + 1; }}
                 let r = 0;
                 for (let k = 0; k < 20000; k = next(k)) for (const v of wide(k)) r = (r + v) & 1023;
                 r;",
                vars.join(", ")
            ),
        ) else {
            return;
        };
        assert!(has_code(&s, "wide"), "{s:?}");
    }

    /// A suspend that saves more registers than the text copies is a T0 step, and no gain.
    #[test]
    fn a_long_register_list_is_no_gain() {
        let names = |n: usize| (0..n).map(|i| format!("v{i}")).collect::<Vec<_>>();
        let steps = "delete o.a; ".repeat(12);
        let Some(s) = samples(
            Control::Threaded,
            &format!(
                "function* short(o) {{ var {}; {steps} yield o; }}
                 function* long(o) {{ var {}; {steps} yield o; }}
                 let r = 0;
                 for (let k = 0; k < 20000; k++) {{
                     for (const v of short({{}})) r += 1;
                     for (const v of long({{}})) r += 1;
                 }}
                 r & 1023;",
                names(50).join(", "),
                names(GENERATOR_LIST_MAX as usize + 1).join(", "),
            ),
        ) else {
            return;
        };
        assert!(has_code(&s, "short"), "{s:?}");
        assert!(loses(&s, "long"), "{s:?}");
    }

    /// A resume is no run of its own in a look of a server. A generator that goes on often in 1 call does so
    /// in a loop, also in a `yield*`, and the passes count.
    #[test]
    fn the_passes_of_a_generator_count_in_a_request() {
        const TURNS: Turns = &[(4_000, FEW, true), (3_000, MANY_RUNS, true)];
        let Some(p) = samples_of_turns(
            Control::Threaded,
            "function* inner(n) { for (let i = 0; i < n; i++) yield (i ^ (i >> 1)) & 1023; }
             function* outer(n) { yield* inner(n); }
             function turn(n) { let s = 0; for (const v of outer(n)) s = (s ^ v) & 1023; return s; } 0;",
            TURNS,
        ) else {
            return;
        };
        for name in ["inner", "outer"] {
            assert!(!has_code(&p[1], name), "{name}: {:?}", of(&p[1], name));
            assert!(has_code(&p[2], name), "{name}: {:?}", of(&p[2], name));
        }
    }

    /// The entry code of a unit runs once. In form T its loop goes on in the code, so it gets some at the 2nd
    /// poll. In form N it stays in T0.
    #[test]
    fn the_entry_code_gets_code_for_its_loop() {
        let src = "var r = 0; for (var i = 0; i < 50000; i++) r = (r + i) | 0; r;";
        let states = |control| -> Vec<TierState> {
            let s = samples(control, src).expect("each host has both forms");
            s.iter().map(|s| s.3).collect()
        };
        assert_eq!(
            states(Control::Threaded)[..2],
            [TierState::Idle, TierState::Installed]
        );
        let nested = states(Control::Nested);
        assert!(nested.len() >= 4 && nested.iter().all(|&s| s == TierState::Idle));
    }

    /// The first calls of a function are judged by the loop that runs, not by the text around it: a loop of
    /// steps stays in T0, whatever comes before and after it. (`gain` is the gain of the whole function.)
    #[test]
    fn a_loop_that_runs_is_judged_alone() {
        let work = "x = (x ^ (x >> 3) ^ (x << 2)) & 65535; ".repeat(40);
        let src = format!(
            "function steps(n) {{
                 let x = n & 255; {work}
                 for (let i = 0; i < n; i++) x = (((x ** 1) ** 1) ** 1) ** 1;
                 {work}
                 return x;
             }}
             function ints(n) {{
                 let x = host(host(host(host(n)))) === undefined ? 1 : 2;
                 for (let i = 0; i < n; i++) x = (x ^ i) & 1023;
                 return x;
             }}
             steps(60000) + ints(60000);"
        );
        let s = samples(Control::Threaded, &src).expect("form T");
        assert!(!has_code(&s, "steps") && has_code(&s, "ints"), "{s:?}");
        let last = of(&s, "steps").last().expect("a sample").2;
        assert!(last > 0, "the whole function gains: {last}");
    }

    /// A loop of constructs of a class goes over: its text pushes the 2 frames with no Rust. In the gain of the
    /// whole function such a construct counts as a step.
    #[test]
    fn a_loop_of_constructs_goes_over() {
        let src = "class C { constructor(a) { this.a = a; } }
                   function make(n) {
                       let r;
                       for (let i = 0; i < n; i++) { r = new C(i); r = new C(i); r = new C(i); r = new C(i); }
                       return r;
                   }
                   make(60000).a;";
        let s = samples(Control::Threaded, src).expect("form T");
        assert!(has_code(&s, "make"), "{s:?}");
        let last = of(&s, "make").last().expect("a sample").2;
        assert!(last < 0, "the whole function loses: {last}");
    }

    /// On aarch64 the table call of a `**` costs more than a small loop around it gains, and a larger loop pays for
    /// it. On x86-64 both loops gain.
    #[test]
    fn a_loop_with_a_power_goes_over_where_it_pays() {
        let src = "function one(n) {
                       let s = 0;
                       for (let i = 0; i < n; i++) s = (s + (i & 7) ** 2) | 0;
                       return s;
                   }
                   function more(n) {
                       let s = 0, t = 1;
                       for (let i = 0; i < n; i++) {
                           s = (s + (i & 7) ** 2) | 0;
                           t = (t ^ (s >> 3) ^ (i << 2)) & 65535;
                           s = (s ^ (t << 1) ^ (i >> 4)) & 65535;
                       }
                       return s + t;
                   }
                   one(60000) + more(60000);";
        let s = samples(Control::Threaded, src).expect("form T");
        assert_eq!((has_code(&s, "one"), has_code(&s, "more")), (X64, true));
    }

    /// The text has no path for an element of a typed array or of an object with index keys, so a small loop with
    /// 1 such load stays, and one with more work around it goes over.
    #[test]
    fn a_loop_with_a_keyed_step_goes_over_where_it_pays() {
        let src = "const o = { 0: 1, 1: 2, 2: 3, 3: 4 };
                   function one(n) {
                       let s = 0;
                       for (let i = 0; i < n; i++) s = o[i & 3];
                       return s;
                   }
                   function more(n) {
                       let s = 0, t = 1;
                       for (let i = 0; i < n; i++) {
                           s = (s + o[i & 3]) | 0;
                           t = (t ^ (s >> 3) ^ (i << 2)) & 65535;
                           s = (s ^ (t << 1) ^ (i >> 4)) & 65535;
                       }
                       return s + t;
                   }
                   one(60000) + more(60000);";
        let s = samples(Control::Threaded, src).expect("form T");
        assert_eq!((has_code(&s, "one"), has_code(&s, "more")), (false, true));
    }

    /// A function that is called often, with a loop of small gain: code if each call runs many passes, none if it
    /// runs few.
    #[test]
    fn a_long_loop_in_each_call_pays_for_the_entries() {
        let states = |passes: u32| {
            let src = format!(
                "function small(n) {{ let i = 0; while (i < n) i++; return i; }}
                 const o = {{ get small() {{ return small({passes}); }} }};
                 each({}, (s) => (s + o['small']) | 0);",
                1_500_000 / passes
            );
            let s = samples(Control::Threaded, &src).expect("form T");
            let small = of(&s, "small");
            assert!(small[0].2 < DISPATCH, "{small:?}");
            has_code(&s, "small")
        };
        assert!(states(3000));
        assert!(!states(4));
    }

    /// A small loop in a large function: its passes pay for the compile later, at a power of 2.
    #[test]
    fn a_loop_waits_until_its_passes_pay_for_the_compile() {
        let at = |lines: usize| {
            let other = "if (n === 0) y = (y * 3 + o.a) | 0; ".repeat(lines);
            let src = format!(
                "function f(n, o) {{
                     let x = 0, y = 1; {other}
                     for (let i = 0; i < n; i++) x = (x + i) | 0;
                     return x + y;
                 }}
                 f(400000, {{ a: 1 }});"
            );
            let s = samples(Control::Threaded, &src).expect("form T");
            let f = of(&s, "f");
            let code = f.iter().find(|s| s.3 == TierState::Installed);
            code.expect("the loop pays at last").4.hotness()
        };
        let (small, large) = (at(1), at(300));
        assert_eq!(small, 2);
        assert!(large > small && large.is_power_of_two(), "{large}");
    }

    /// The flow shows more paths that never ran than their sites do: a handler, a path that ends in a
    /// throw, and what lies before or behind a block with a site that has no record.
    #[test]
    fn the_flow_shows_the_paths_that_never_ran() {
        for control in FORMS {
            for rare in [
                "try { c = c ^ 1; } catch (e) { c = c ** 2; c = c ** 2; c = c ** 2; c = c ** 2; }",
                "if (i === bad) { throw c ** 2 ** 2 ** 2 ** 2; }",
                "if (i === bad) { c = c ** 2 ** 2 ** 2 ** 2; if (c & 1) c = LL; else c = MM; }",
                "if (i === bad) { c = LL; if (c & 1) c = c ** 2 ** 2; else c = c ** 2 ** 2 ** 2; }",
            ] {
                let Some(s) = samples(
                    control,
                    &format!(
                        "const LL = 1, MM = 2;
                         function f(n, bad) {{
                             let c = 0;
                             for (let i = 0; i < n; i++) {{
                                 {rare}
                                 c = (c + i) & 1023;
                                 c = (c ^ (c >> 3)) & 511;
                                 c = (c ^ (c >> 2)) & 255;
                             }}
                             return c;
                         }}
                         let r = 0;
                         for (let k = 0; k < 30; k++) r = (r + f(2300, -1)) | 0;
                         r;"
                    ),
                ) else {
                    continue;
                };
                assert!(has_code(&s, "f"), "{control:?} {rare}: {s:?}");
            }
        }
    }

    /// At a sample of a call from T0 a function gets its code from the hotness `FIRST_CALLS` on, and one
    /// that gains `EARLY` from 2 on, as at a loop poll and at direct calls.
    #[test]
    fn a_sample_of_a_call_waits_for_a_hot_function() {
        for first in [2, 4] {
            // The thread of `samples` has its own cell, which the source sets through the host.
            let src = format!(
                "first({first});
                 function leaf(a, b) {{ return (((a ^ b) + (a & 7)) | 0) - ((b >> 3) + (a << 1)) | 0; }}
                 function loop(n) {{ let s = 1; for (let i = 0; i < n; i++) s = leaf(s, i); return s; }}
                 function large(a, b) {{ {} return a; }}
                 function larger(a, b) {{ {} return a; }}
                 let r = 0; for (let k = 0; k < 24; k++) r = (r + loop(5000)) | 0;
                 for (let i = 0; i < 120000; i++) r = large(r, i);
                 for (let i = 0; i < 60000; i++) r = larger(r, i); r;",
                "a = (a ^ b) + (b & 7) | 0; ".repeat(20),
                "a = (a ^ b) + (b & 7) | 0; ".repeat(80)
            );
            let Some(s) = samples(Control::Threaded, &src) else {
                return;
            };
            // The hotness at the compile. The first sample of a function made its vector and is not in the
            // list.
            let at = |name| {
                let s = of(&s, name);
                let code = s.iter().find(|s| s.3 == TierState::Installed);
                code.map(|s| s.4.hotness())
            };
            let gain = |name| of(&s, name).iter().map(|s| s.2).max();
            assert!(gain("large").is_some_and(|g| (DISPATCH..EARLY).contains(&g)));
            assert!(gain("larger").is_some_and(|g| g >= EARLY));
            assert_eq!(at("large"), Some(first), "{first}: {s:?}");
            assert_eq!(at("larger"), Some(2), "{first}: {s:?}");
            assert!(at("leaf").is_some_and(|n| n <= 3), "{first}: {s:?}");
            assert!(at("loop").is_some_and(|n| n <= 3), "{first}: {s:?}");
        }
        assert_eq!(FIRST_CALLS, 8);
    }

    /// No IC keeps a load from a number. As the only record of a block it does not hide the function: at
    /// the entry, in a loop with a poll, and before a block with a record.
    #[test]
    fn a_property_of_a_number_hides_no_function() {
        let work = "c = (c ^ (c >> 3)) & 511; c = (c + 7) & 1023; c = (c ^ (c << 1)) & 511;
                    if (c & 1) c = (c ^ (c >> 2) ^ (c << 2)) & 255; else c = (c + 3 ^ (c >> 1)) & 127;"
            .repeat(4);
        for control in FORMS {
            for (name, calls, body) in [
                (
                    "the entry",
                    45_000,
                    format!("let c = x & 7; if (x.unit === undefined) {{ {work} }} {work} return c;"),
                ),
                (
                    "a loop",
                    600,
                    format!(
                        "let c = 0; for (let i = 0; i < 100; i++) {{ if (i < 0) return 0;
                         if (x.unit === undefined) {{ {work} }} {work} }} return c;"
                    ),
                ),
                (
                    "a record behind it",
                    45_000,
                    format!(
                        "let c = 0; if (x < 0) return 0; if (x.unit === undefined) {{ {work} }}
                         if (c < 5000) c = O.v; {work} return c;"
                    ),
                ),
                (
                    "each way to the return",
                    45_000,
                    format!(
                        "let c = 0; if (x & 1) {{ c = 1; }} else {{ c = 2; }} if (x.unit === undefined) {{ {work} }}
                         {work} return c;"
                    ),
                ),
            ] {
                let Some(s) = samples(
                    control,
                    &format!(
                        "const O = {{ v: 1 }};
                         function f(x) {{ {body} }}
                         let r = 0; for (let k = 0; k < {calls}; k++) r = (r + f(k & 15)) | 0; r;"
                    ),
                ) else {
                    continue;
                };
                assert!(has_code(&s, "f"), "{control:?} {name}: {s:?}");
            }
        }
    }

    /// The blocks of a function by their ways, as (the targets, the block goes on to the next one), and
    /// what each one is: `t`hrows, has a `r`ecord, has a site with no record (`u`) or a `n`amed load with none,
    /// has a `q`uiet site, `e`nds in a return or in a `s`uspend.
    fn graph(blocks: &[(&[u32], bool, &str)]) -> Vec<Block> {
        let blocks = blocks.iter().enumerate();
        blocks
            .map(|(i, &(to, next, is))| Block {
                at: i as u32,
                loops: 0,
                sum: 1,
                ran: is.contains('r'),
                unused: is.contains('u') || is.contains('n'),
                sure: is.contains('u'),
                quiet: is.contains('q'),
                never: is.contains('t'),
                to: targets(to),
                ends: !next,
                returns: is.contains('e'),
                suspends: is.contains('s'),
                polls: 0,
            })
            .collect()
    }

    fn targets(all: &[u32]) -> Targets {
        let mut to = Targets::default();
        all.iter().for_each(|&t| to.push(t));
        to
    }

    /// The blocks that `never_run` leaves out.
    fn never(blocks: &[(&[u32], bool, &str)], returned: bool, flow: bool) -> Vec<usize> {
        let mut b = graph(blocks);
        let mut ways = Ways::of(&b);
        never_run(&mut b, &mut ways, returned, flow);
        (0..b.len()).filter(|&i| b[i].never).collect()
    }

    /// The loops of each block after `leave_loops`, from the ones of the text: 1 for each way back over
    /// the block.
    fn loops(b: &mut [Block]) -> Vec<u32> {
        for i in 0..b.len() {
            for head in b[i].to.iter().collect::<Vec<_>>() {
                (head as usize..=i).for_each(|j| b[j].loops += 1);
            }
        }
        let ways = Ways::of(b);
        leave_loops(b, &ways);
        b.iter().map(|b| b.loops).collect()
    }

    /// The blocks on a way out of a loop.
    #[test]
    fn a_way_out_is_in_no_loop() {
        let of = |blocks: &[(&[u32], bool, &str)]| loops(&mut graph(blocks));
        // 1 is the header, 2 returns, 3 goes back to 1 or on to 4.
        let search: &[(&[u32], bool, &str)] = &[
            (&[], true, ""),
            (&[3], true, ""),
            (&[], false, "e"),
            (&[1], true, ""),
            (&[], false, "e"),
        ];
        assert_eq!(of(search), [0, 1, 0, 1, 0]);
        // The same in a loop from 0 to 5: a `break` of the inner loop (2, to 5) stays in the outer one.
        let inner: &[(&[u32], bool, &str)] = &[
            (&[], true, ""),
            (&[3], true, ""),
            (&[5], false, ""),
            (&[1], true, ""),
            (&[], false, "e"),
            (&[0], true, ""),
            (&[], false, "e"),
        ];
        assert_eq!(of(inner), [1, 2, 1, 2, 0, 1, 0]);
        // 2 ways back to one header (a `continue`): each one has the blocks that come to it.
        let two: &[(&[u32], bool, &str)] = &[
            (&[2], true, ""),
            (&[0], false, ""),
            (&[4], true, ""),
            (&[], false, "e"),
            (&[0], true, ""),
        ];
        assert_eq!(of(two), [2, 1, 1, 0, 1]);
        // 1 block, and a suspend (1) in a loop with the resume behind it (2). A return there is a way out.
        assert_eq!(of(&[(&[0], true, "")]), [1]);
        let mut suspend: Vec<(&[u32], bool, &str)> =
            vec![(&[], true, ""), (&[], false, "s"), (&[0], true, "")];
        assert_eq!(of(&suspend), [1, 1, 1]);
        suspend[1].2 = "e";
        assert_eq!(of(&suspend), [1, 0, 1]);
    }

    /// `leave_loops` against its rule on 20,000 random functions: a block is in the loop if some way
    /// goes from it to the end of the loop, all of it in the text of the loop.
    #[test]
    fn the_loops_are_the_ones_of_the_rule() {
        let mut seed = 11u32;
        let mut below = |n: u32| {
            seed = seed.wrapping_mul(0x915F_77F5).wrapping_add(0x9E37_79B9);
            (seed >> 16) % n
        };
        let (mut taken, mut kept) = (0, 0);
        for _ in 0..20_000 {
            let n = 2 + below(8);
            // 2 ways back at most: more of them can end the work.
            let mut back = 2;
            let mut b: Vec<Block> = (0..n)
                .map(|at| {
                    let ends = at + 1 == n || below(4) == 0;
                    let to: Vec<u32> = (0..below(3))
                        .filter_map(|_| {
                            let to = below(n);
                            let goes = to > at || back > 0;
                            back -= u32::from(goes && to <= at);
                            goes.then_some(to)
                        })
                        .collect();
                    Block {
                        at,
                        to: targets(&to),
                        ends,
                        suspends: ends && below(3) == 0,
                        ..Block::default()
                    }
                })
                .collect();
            let n = b.len();
            let ways = |i: usize| {
                let next = (i + 1 < n && (!b[i].ends || b[i].suspends)).then_some(i + 1);
                b[i].to.iter().map(|t| t as usize).chain(next)
            };
            let mut want = vec![0u32; n];
            for last in 0..n {
                for head in b[last].to.iter().map(|t| t as usize).filter(|&t| t <= last) {
                    let mut within = vec![false; n];
                    (within[last], within[head]) = (true, true);
                    for _ in 0..n {
                        for i in head..=last {
                            // The header is the start of a pass: a way through it is the next pass.
                            within[i] |= ways(i).any(|t| t > head && t <= last && within[t]);
                        }
                    }
                    (head..=last).for_each(|i| want[i] += u32::from(within[i]));
                    taken += within[head..=last].iter().filter(|&&w| !w).count();
                    kept += within[head..=last].iter().filter(|&&w| w).count();
                }
            }
            let text: Vec<_> = b
                .iter()
                .map(|b| (b.to.iter().collect::<Vec<_>>(), b.ends, b.suspends))
                .collect();
            assert_eq!(loops(&mut b), want, "{text:?}");
        }
        assert!(taken > 1000 && kept > 1000, "{taken} {kept}");
    }

    /// When the flow around a block with no record counts, and when that block counts alone.
    #[test]
    fn the_flow_is_not_believed_against_the_records() {
        // 0 -> 1 | 4; 1 (no record) -> 2 -> 3 -> 4 (returns)
        let path: &[(&[u32], bool, &str)] = &[
            (&[4], true, ""),
            (&[], true, "u"),
            (&[], true, ""),
            (&[], true, ""),
            (&[], false, "e"),
        ];
        assert_eq!(never(path, true, true), [1, 2, 3]);
        assert_eq!(never(path, true, false), [1], "a very hot function");
        // A record on that path: it ran.
        let mut seen = path.to_vec();
        seen[3].2 = "r";
        assert_eq!(never(&seen, true, true), [1]);
        // A named load with no record says the same as another site, but not with a quiet site in its block.
        for (is, want) in [("n", &[1, 2, 3][..]), ("nq", &[]), ("nuq", &[1, 2, 3])] {
            let mut quiet = path.to_vec();
            quiet[1].2 = is;
            assert_eq!(never(&quiet, true, true), want, "{is}");
        }
        // The entry ran, whatever its sites say. In a block that ran each site counts.
        let mut entry = path.to_vec();
        entry[0].2 = "u";
        entry[1].2 = "";
        assert_eq!(never(&entry, true, true), [0; 0]);
        // Each way to the return goes through a block with no record. A function that never returned
        // (1 long loop) says nothing about its last block.
        let all: &[(&[u32], bool, &str)] = &[
            (&[], true, ""),
            (&[0], true, ""),
            (&[], true, "u"),
            (&[], false, "e"),
        ];
        assert_eq!(never(all, true, true), [2]);
        assert_eq!(never(all, false, true), [2, 3]);
        // A handler (4) and what only it and a block with no record reach: a record there says only that
        // the handler ran. A throw (2), and the block before it.
        let rare: &[(&[u32], bool, &str)] = &[
            (&[3], true, ""),
            (&[], true, ""),
            (&[], false, "rt"),
            (&[6], false, ""),
            (&[], true, "r"),
            (&[], true, "r"),
            (&[], false, "e"),
        ];
        assert_eq!(never(rare, true, true), [1, 2, 4, 5]);
        assert_eq!(never(rare, true, false), [1, 2, 4, 5]);
    }

    /// `never_run` against the rule as it reads, pass by pass, on 20,000 random functions.
    #[test]
    fn the_flow_is_the_one_of_the_rule() {
        /// The rule: `true` for the blocks that never ran, from the ones in `out`.
        fn rule(b: &[Block], mut out: Vec<bool>) -> Vec<bool> {
            let ways = |i: usize| {
                let next = (!b[i].ends && i + 1 < b.len()).then_some(i + 1);
                b[i].to.iter().map(|t| t as usize).chain(next)
            };
            loop {
                let was = out.clone();
                for i in 0..b.len() {
                    let from = |j: &usize| ways(*j).any(|t| t == i);
                    let into = i == 0 || (0..b.len()).filter(from).any(|j| !out[j]);
                    let on = b[i].ran || ways(i).next().is_none() || ways(i).any(|t| !out[t]);
                    out[i] |= !into || !on;
                }
                if out == was {
                    return out;
                }
            }
        }
        let mut seed = 7u32;
        let mut below = |n: u32| {
            seed = seed.wrapping_mul(0x915F_77F5).wrapping_add(0x9E37_79B9);
            (seed >> 16) % n
        };
        let mut counts = [0; 3];
        for round in 0..20_000 {
            let n = 2 + below(9);
            let mut b: Vec<Block> = (0..n)
                .map(|at| {
                    let ends = at + 1 == n || below(4) == 0;
                    let to: Vec<u32> = (0..below(3)).map(|_| below(n)).collect();
                    let kind = below(8);
                    Block {
                        at,
                        ran: kind < 2,
                        unused: kind == 1 || kind == 2 || kind == 3,
                        never: kind == 4,
                        to: targets(&to),
                        ends,
                        returns: ends && below(2) == 0,
                        ..Block::default()
                    }
                })
                .collect();
            b[0].ran = true;
            let throws: Vec<bool> = b.iter().map(|b| b.never).collect();
            let rare = rule(&b, throws);
            let alone: Vec<bool> = b
                .iter()
                .zip(&rare)
                .map(|(b, &never)| never || b.unused && !b.ran)
                .collect();
            let all = rule(&b, alone.clone());
            let ways = |j: usize| {
                let next = (!b[j].ends && j + 1 < b.len()).then_some(j + 1);
                b[j].to.iter().map(|t| t as usize).chain(next)
            };
            // A block with a record that only the flow of the records takes out.
            let wrong = (0..b.len()).any(|i| {
                let by_rare = (0..b.len()).any(|j| rare[j] && ways(j).any(|t| t == i));
                b[i].ran && all[i] && !rare[i] && !by_rare
            });
            let returns =
                |never: &[bool]| b.iter().zip(never).any(|(b, never)| b.returns && !never);
            let returned = round % 2 == 0;
            let lost = returned && returns(&rare) && !returns(&all);
            let want = if wrong || lost { &alone } else { &all };
            counts[usize::from(wrong) + usize::from(!wrong && lost) * 2] += 1;
            let text: Vec<_> = b
                .iter()
                .map(|b| {
                    (
                        b.to.iter().collect::<Vec<_>>(),
                        b.ends,
                        b.ran,
                        b.unused,
                        b.never,
                        b.returns,
                    )
                })
                .collect();
            let mut ways = Ways::of(&b);
            never_run(&mut b, &mut ways, returned, true);
            let got: Vec<bool> = b.iter().map(|b| b.never).collect();
            assert_eq!(&got, want, "{text:?} returned {returned}");
        }
        assert!(counts.iter().all(|&n| n > 200), "{counts:?}");
    }

    /// The time of `leave_loops` has a bound: 100,000 loops, one in another, and 100,000 ways back to 1
    /// header. (With all of them this takes hours.)
    #[test]
    fn many_loops_take_no_long_time() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            const N: u32 = 200_000;
            for nested in [true, false] {
                let mut b: Vec<Block> = (0..N)
                    .map(|at| Block {
                        at,
                        loops: 1,
                        ..Block::default()
                    })
                    .collect();
                for i in N / 2..N {
                    b[i as usize].to = targets(&[if nested { N - 1 - i } else { 0 }]);
                }
                let ways = Ways::of(&b);
                leave_loops(&mut b, &ways);
                let _ = tx.send(b.iter().all(|b| b.loops == 1));
            }
        });
        for _ in 0..2 {
            assert_eq!(
                rx.recv_timeout(std::time::Duration::from_secs(60)),
                Ok(true)
            );
        }
    }

    /// The time of the choice is linear in the blocks: a chain where each block follows from the one
    /// behind it or before it. (With a pass over all blocks for each step this takes hours.)
    #[test]
    fn a_long_chain_takes_no_long_time() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            const N: u32 = 200_000;
            for first in [false, true] {
                // 0 -> 1 -> ... with a side way to the end from the entry; the last one before it throws.
                let mut b: Vec<Block> = (0..N)
                    .map(|at| Block {
                        at,
                        ..Block::default()
                    })
                    .collect();
                b[0].to = targets(&[N - 1]);
                b[if first { 1 } else { N as usize - 2 }].unused = true;
                b[N as usize - 2].ends = true;
                (b[N as usize - 1].ends, b[N as usize - 1].returns) = (true, true);
                if !first {
                    b[N as usize - 2].to = targets(&[N - 1]);
                }
                let mut ways = Ways::of(&b);
                never_run(&mut b, &mut ways, true, true);
                let _ = tx.send(b.iter().filter(|b| b.never).count());
            }
        });
        for _ in 0..2 {
            let n = rx.recv_timeout(std::time::Duration::from_secs(60));
            assert_eq!(n, Ok(200_000 - 2));
        }
    }
}
