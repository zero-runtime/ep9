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
//!          inline, no miss in the feedback                        + INLINE    + INLINE
//!          table call (step, family, miss)                        - STEP      - STEP
//!          table call that runs the T0 body and nothing more      - LEAN      - LEAN
//!            a body that is always a call                         - LEAN_COLD - LEAN_COLD
//!          a megamorphic site                                     - MEGA      - MEGA
//!          a private name in the stub cache                       + INLINE    + INLINE
//!          a keyed load of an object by a name                    0           0
//!          a keyed load of a character                            - CHAR      - CHAR
//!          a getter or a setter with bytecode                     - ACCESSOR  - STEP
//!            before the hotness ACCESSOR_HOT                      - STEP      - STEP
//!          the class field initializer                            + FIELDS    - STEP
//!          construct                                              - STEP      - CALL_N
//!          call of a host function                                - HOST      - CALL_N
//!          another call                                           - CALL      - CALL_N
//!        0 for a basic block that never ran, as far as the feedback and the flow say (`never_run`)
//! pays = no function of more than SIZE_MAX bytes
//!        gain >= 0          T1 code makes the call or the construct directly (form T), and made the
//!                           last ones too (DIRECT)
//!                           a loop poll before the 8th call: 1 call runs thousands of passes
//!        gain >= DISPATCH   each other sample (form N: DISPATCH_N); at a loop poll DISPATCH_LOOP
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

use ep9_baseline::{Class, Control, Miss, Seam, class_of};
use ep9_bytecode::{Constant, Instruction, Opcode, OpcodeFlags as F, RuntimeId};
use ep9_vm::IsolateConfig;
use ep9_vm::tier::{FunctionRef, HotReason, SiteUse, is_lean_step};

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
/// The call of a host function in form T: entry 23 runs it with no frame of its own.
const HOST: i64 = if X64 { 90 } else { 20 };
/// A construct in form T.
const CONSTRUCT: i64 = STEP;
/// A megamorphic site. T1 text asks the stub cache itself, so a hit is a gain, but such a site misses
/// often. As a gain it gave code to functions whose programs then lost time (up to 4%), and no program
/// won.
const MEGA: i64 = 40;
/// A keyed load of a character: a step whose body in T0 makes no call.
const CHAR: i64 = if X64 { STEP } else { 150 };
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
/// The most bytecode of a function with code.
const SIZE_MAX: usize = 16 << 10;
/// The flags operand of a `DefineKeyedOwnProperty` that adds a private name.
const PRIVATE_FLAGS: i64 = ep9_vm::layout::DEFINE_PRIVATE_FLAGS as i64;
/// Each loop around an instruction counts as this many passes.
const LOOP: i64 = 8;
/// The loops that count: more change no choice.
const DEPTH_MAX: u32 = 4;

/// True if a sample with the reason `reason` compiles `f` to code of the form `control` (the
/// module docs). `f` has a vector.
pub(crate) fn pays(f: FunctionRef<'_>, reason: HotReason, control: Control) -> bool {
    // The entry code of a unit runs once, and T1 code starts at the next call.
    if f.function_id() == 0 || f.bytecode().len() > SIZE_MAX {
        return false;
    }
    let Some(ask) = asks(f.tier().hotness(), f.tier().direct(), reason) else {
        return false;
    };
    let few_calls = f.calls() < IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD;
    let bound = match control {
        _ if ask == Ask::Direct => 0,
        _ if reason == HotReason::LoopPoll && few_calls => 0,
        _ if ask == Ask::Early => EARLY,
        Control::Threaded if reason == HotReason::LoopPoll => DISPATCH_LOOP,
        Control::Threaded => DISPATCH,
        Control::Nested => DISPATCH_N,
    };
    ep9_vm::tier::STRESS || gain(f, control) >= bound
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
fn asks(hotness: u32, direct: u32, reason: HotReason) -> Option<Ask> {
    #[cfg(test)]
    let first = tests::FIRST.get();
    #[cfg(not(test))]
    let first = FIRST_CALLS;
    let need = (DIRECT + hotness / DIRECT_PART).min(DIRECT_MAX);
    // The first sample with enough direct calls asks too: a callee gets its code right after its caller.
    let turn = hotness.is_power_of_two() && hotness > 1;
    if reason == HotReason::CallPoll && direct >= need && (turn || direct == need) {
        return Some(Ask::Direct);
    }
    let early = reason != HotReason::LoopPoll && hotness < first;
    turn.then_some(if early { Ask::Early } else { Ask::Dispatch })
}

/// The gain of one run of `f` in the form `control` (the module docs).
fn gain(f: FunctionRef<'_>, control: Control) -> i64 {
    let mut blocks = blocks(f, control);
    let returned = f.calls() >= IsolateConfig::DEFAULT_FEEDBACK_THRESHOLD;
    never_run(&mut blocks, returned, f.tier().hotness() < FLOW_MAX);
    let ran = blocks.iter().filter(|b| !b.never);
    ran.fold(0, |sum, b| sum.saturating_add(b.sum))
}

/// The basic blocks of `f` in bytecode order, with their gains.
fn blocks(f: FunctionRef<'_>, control: Control) -> Vec<Block> {
    let hot = f.tier().hotness() >= ACCESSOR_HOT;
    let accessor = if hot { ACCESSOR } else { STEP };
    let (construct, host, call, accessor, fields) = match control {
        Control::Threaded => (CONSTRUCT, HOST, CALL, -accessor, FIELDS),
        Control::Nested => (CALL_N, CALL_N, CALL_N, -STEP, -STEP),
    };
    // The starts of blocks in order, and whether a jump goes back there. The bytecode of a loop is one
    // range from its header, the target of the one jump that goes back, to that `JumpLoop`.
    let mut targets: Vec<(u32, bool)> = f.handlers().iter().map(|h| (h.target, false)).collect();
    for i in f.instructions() {
        each_target(f, &i, |to| targets.push((to, to <= i.offset)));
    }
    targets.sort_unstable();
    let mut targets = targets.into_iter().peekable();

    let mut blocks = vec![Block::default()];
    let mut depth = 0u32;
    for insn in f.instructions() {
        while let Some((_, back)) = targets.next_if(|t| t.0 <= insn.offset) {
            start(&mut blocks, insn.offset);
            depth += u32::from(back);
        }
        let Some(block) = blocks.last_mut() else {
            break;
        };
        let used = f.site_use(&insn);
        let weight = match (class_of(insn.opcode), used) {
            // The text has the add of a private name only (the flags are part of the opcode's class).
            (Class::Inline(_), _) if insn.opcode == Opcode::DefineKeyedOwnProperty => {
                if insn.operand(2) == PRIVATE_FLAGS && f.private_site(&insn) {
                    INLINE
                } else {
                    -LEAN
                }
            }
            (Class::Inline(_), SiteUse::Megamorphic) => -MEGA,
            // As a step it kept a program that fills a cache made from an object, and one with defaults
            // for options, at 1.2 to 1.35 times their time. Loops over a large dictionary lose 6% to 10%.
            (Class::Inline(_), SiteUse::Name) => 0,
            (Class::Inline(_), SiteUse::Char) => -CHAR,
            (Class::Inline(_), SiteUse::Step) if f.accessor_site(&insn) => accessor,
            (Class::Inline(_), SiteUse::Step) if f.private_site(&insn) => INLINE,
            (Class::Inline(_), SiteUse::Step | SiteUse::Unused) => -STEP,
            (Class::Inline(Miss::None), _) => MOVE,
            (Class::Inline(_), _) => INLINE,
            (Class::Step, _) if runs_initializer(&insn) => fields,
            (Class::Family(_) | Class::Step, _) => -step(insn.opcode),
            (Class::Seam(Seam::Construct), _) => -construct,
            (Class::Seam(Seam::Call { .. }), SiteUse::Step) => -host,
            (Class::Seam(Seam::Call { .. }), _) => -call,
            (Class::Seam(_) | Class::Prefix, _) => 0,
        };
        block.add(weight * LOOP.pow(depth.min(DEPTH_MAX)), used);
        each_target(f, &insn, |to| {
            depth -= u32::from(to <= insn.offset);
            block.to.push(to);
        });
        let flags = insn.opcode.info().flags;
        if [F::JUMP, F::SWITCH, F::TERMINATOR]
            .iter()
            .any(|&f| flags.contains(f))
        {
            block.never |= matches!(insn.opcode, Opcode::Throw | Opcode::ReThrow);
            block.ends = flags.contains(F::TERMINATOR);
            block.returns = insn.opcode == Opcode::Return;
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
fn never_run(blocks: &mut [Block], returned: bool, flow: bool) {
    let Some(entry) = blocks.first_mut() else {
        return;
    };
    entry.ran = true;
    let mut ways = Ways::of(blocks);
    // The throws and the handlers. A record there says only that they ran once.
    let rare = |i: &usize| blocks[*i].never || ways.ins[*i] == 0;
    let rare: Vec<usize> = (0..blocks.len()).filter(rare).collect();
    ways.close(blocks, rare, None);
    let unused = |i: &usize| !blocks[*i].never && blocks[*i].unused && !blocks[*i].ran;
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
    /// Where each block goes, and from where it is reached.
    to: Vec<Vec<usize>>,
    from: Vec<Vec<usize>>,
    /// The ways out of and into each block that may run. The entry has one from outside.
    outs: Vec<usize>,
    ins: Vec<usize>,
    /// A way into the block does not run.
    closed: Vec<bool>,
}

impl Ways {
    fn of(blocks: &[Block]) -> Ways {
        let n = blocks.len();
        let at = |to: &u32| blocks.binary_search_by_key(to, |b| b.at).ok();
        let to = blocks.iter().enumerate().map(|(i, b)| {
            let next = (!b.ends && i + 1 < n).then_some(i + 1);
            b.to.iter().filter_map(at).chain(next).collect()
        });
        let to: Vec<Vec<usize>> = to.collect();
        let mut from = vec![Vec::new(); n];
        for (i, to) in to.iter().enumerate() {
            to.iter().for_each(|&t| from[t].push(i));
        }
        let outs = to.iter().map(Vec::len).collect();
        let mut ins: Vec<usize> = from.iter().map(Vec::len).collect();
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
            for &t in &self.to[i] {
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
            for &f in &self.from[i] {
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
        | O::CreateRegExpLiteral
        | O::CreateRestParameter
        | O::CreateUnmappedArguments
        | O::DeletePropertySloppy
        | O::DeletePropertyStrict
        | O::ForInEnumerate
        | O::GetIterator
        | O::GetTemplateObject
        | O::StaInArrayLiteral
        | O::TestIn
        | O::ToString => LEAN_COLD,
        _ if is_lean_step(op) => LEAN,
        _ => STEP,
    }
}

/// The call of the class field initializer, for which form T pushes a frame.
fn runs_initializer(insn: &Instruction<'_>) -> bool {
    insn.opcode == Opcode::CallRuntime
        && insn.operand(0) == RuntimeId::RunClassFieldsInitializer as i64
}

/// A basic block: its gain, what its sites say about its runs, and where it goes.
#[derive(Default)]
struct Block {
    /// The offset of its first instruction.
    at: u32,
    sum: i64,
    /// A site has a record.
    ran: bool,
    /// A site that keeps a record of its runs has none.
    unused: bool,
    /// It counts nothing ([`never_run`]).
    never: bool,
    /// The targets of its last instruction.
    to: Vec<u32>,
    /// It does not go on to the next block.
    ends: bool,
    /// It ends in a return.
    returns: bool,
}

impl Block {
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

    use ep9_baseline::Control;
    use ep9_vm::tier::{FunctionRef, HotReason, TierCx, TierHooks, TierStart, TierState, TierWord};
    use ep9_vm::{Dispatch, ExecOptions, Isolate, IsolateConfig, Local};

    use super::{
        Ask, Block, CHAR, DISPATCH, DISPATCH_N, EARLY, FIRST_CALLS, HOST, LEAN, LEAN_COLD, RUNS,
        STEP, asks, gain, never_run,
    };

    /// One sample: the name of the function, the reason, its gain, its state after the hook, and its tier
    /// word before it.
    type Sample = (String, HotReason, i64, TierState, TierWord);

    thread_local! {
        /// `FIRST_CALLS`. The other tests ask from the hotness 2 on: a test cannot run 80,000 calls of
        /// each function in a debug build.
        pub(super) static FIRST: Cell<u32> = const { Cell::new(2) };
        static SAMPLES: RefCell<Vec<Sample>> = const { RefCell::new(Vec::new()) };
        /// The samples of the script and of each part of `Turns` that ended.
        static PARTS: RefCell<Vec<Vec<Sample>>> = const { RefCell::new(Vec::new()) };
    }

    /// The library hook of the sampled tier, then the record of the sample.
    fn sampled(cx: &mut TierCx<'_>, f: FunctionRef<'_>, reason: HotReason, control: Control) {
        let (gain, word) = (if f.has_vector() { gain(f, control) } else { 0 }, f.tier());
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
    /// vector samples. Its result is the one of T0. `None`: this host has no form T.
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
        if cfg!(windows) && control == Control::Threaded {
            return None;
        }
        crate::permit::grant_for_tests();
        let src = src.to_owned();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                let want = run(dispatch, ExecOptions::jit(), &src, turns);
                PARTS.with(RefCell::take);
                let exec = ExecOptions::jit().tier_hooks(table, TierStart::Sampled);
                let got = run(dispatch, exec, &src, turns);
                assert_eq!(got, want, "the sampled tier against T0");
                let _ = tx.send(PARTS.with(RefCell::take));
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
            let got = asks(hotness, direct, reason);
            assert_eq!(got, want, "{hotness} {direct} {reason:?}");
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
        for (text, gains, loses_with) in rows {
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
            ("r = () => 1;", LEAN),
            ("r = [];", LEAN),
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

    /// A keyed load by a name counts nothing, one of a character more than another step, and one with other
    /// keys or receivers as a step.
    #[test]
    fn a_keyed_load_has_the_cost_of_its_key() {
        for (access, cost) in [
            ("o[k]", 0),
            ("t[i]", CHAR),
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
    /// what each one is: `t`hrows, has a `r`ecord, has a site with no record (`u`), `e`nds in a return.
    fn graph(blocks: &[(&[u32], bool, &str)]) -> Vec<Block> {
        let blocks = blocks.iter().enumerate();
        blocks
            .map(|(i, &(to, next, is))| Block {
                at: i as u32,
                sum: 1,
                ran: is.contains('r'),
                unused: is.contains('u'),
                never: is.contains('t'),
                to: to.to_vec(),
                ends: !next,
                returns: is.contains('e'),
            })
            .collect()
    }

    /// The blocks that `never_run` leaves out.
    fn never(blocks: &[(&[u32], bool, &str)], returned: bool, flow: bool) -> Vec<usize> {
        let mut b = graph(blocks);
        never_run(&mut b, returned, flow);
        (0..b.len()).filter(|&i| b[i].never).collect()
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
                b[i].to.iter().map(|&t| t as usize).chain(next)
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
                    let to = (0..below(3)).map(|_| below(n)).collect();
                    let kind = below(8);
                    Block {
                        at,
                        ran: kind < 2,
                        unused: kind == 1 || kind == 2 || kind == 3,
                        never: kind == 4,
                        to,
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
                b[j].to.iter().map(|&t| t as usize).chain(next)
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
                .map(|b| (b.to.clone(), b.ends, b.ran, b.unused, b.never, b.returns))
                .collect();
            never_run(&mut b, returned, true);
            let got: Vec<bool> = b.iter().map(|b| b.never).collect();
            assert_eq!(&got, want, "{text:?} returned {returned}");
        }
        assert!(counts.iter().all(|&n| n > 200), "{counts:?}");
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
                b[0].to = vec![N - 1];
                b[if first { 1 } else { N as usize - 2 }].unused = true;
                b[N as usize - 2].ends = true;
                (b[N as usize - 1].ends, b[N as usize - 1].returns) = (true, true);
                if !first {
                    b[N as usize - 2].to = vec![N - 1];
                }
                never_run(&mut b, true, true);
                let _ = tx.send(b.iter().filter(|b| b.never).count());
            }
        });
        for _ in 0..2 {
            let n = rx.recv_timeout(std::time::Duration::from_secs(60));
            assert_eq!(n, Ok(200_000 - 2));
        }
    }
}
