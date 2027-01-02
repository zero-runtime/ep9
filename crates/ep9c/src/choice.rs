//! Which functions of a unit get native code: the ones whose text costs less than their bytecode in
//! the interpreter. The counterpart of `ep9_tier::choose`, for a compiler that has no feedback: it
//! knows the instructions and the loops, not the cases that a site will have.
//!
//! ```text
//! gain of 1 call = sum over the instructions of saved(op), x 8 per loop around them, - entry
//! native code:     gain >= 0; in a unit where more than TEXT_CACHED bytes of bytecode have that gain,
//!                  gain - TEXT_BY_10 / 10 for each byte of bytecode >= 0;
//!                  and the best ones by gain per byte, up to BYTECODE_MAX bytes of bytecode in one unit;
//!                  none in a unit where more than CANDIDATES_MAX bytes of bytecode have that gain
//! ```
//!
//! `saved` and `entry` are times, in tenths of a nanosecond, that native code of a unit saves (less than 0:
//! costs) against the bytecode of the same unit. How they were measured: about 60 functions, each a
//! loop around 8 copies of 1 statement, as bytecode, as native code, and with only the caller or only the
//! callee native; a least squares fit over the instructions of the loops gives the time of each kind. The
//! number here is near the middle of 4 x86-64 processors and 1 aarch64 processor (form N: also Windows).
//! Where the operands decide, the compiler cannot see them: 0 if the usual case gains and another one loses.
//!
//! | Instructions | form T | form N | what was measured, in ns |
//! |---|---|---|---|
//! | a move, a constant | + 7 | + 7 | 0.4 to 0.9 |
//! | a jump | 0 | 0 | -0.8 to 0.5 |
//! | an operator, a compare | + 3 | + 3 | 0.1 to 0.5 |
//! | `Add` | 0 | 0 | integers 0.3, doubles 0, strings -2 to -5 |
//! | a named access, a global, a context slot | + 10 | + 10 | 0.7 to 1.9, a method of the prototype 0.3 |
//! | a keyed read | 0 | 0 | an array -0.5 to 2.7, a name or a string index -4 to -6 |
//! | a table call | - 70 | - 70 | -13 to -2 |
//! | a step of `for-in`, an element of an array literal | - 110 | - 110 | -22 to -6 |
//! | `typeof` as a value, the message of a `catch` | - 40 | - 40 | -6 to -1.4 |
//! | an object literal, a store to a global | - 15 | - 15 | -3 to 0 (the store: as in the JIT) |
//! | a call of a method | - 10 | - 330 | T: 0 to 2, a host function -8 to -3; N: -31 to -19, a host function -45 to -27 (see below) |
//! | a call with no receiver | 0 | - 300 | the same, most are JS functions |
//! | a construct | - 25 | - 800 | T: -8 to 0; N: -102 to -44 |
//! | a call or a construct with a spread | - 10 | - 550 | T: -3 to 0; N: -69 to -37 |
//! | the entry | + 7 | - 300 | T: the caller is native: 0 to 5, it is bytecode: -3 to 0 (see `ENTRY`); N: bytecode: -42 to -23 |
//!
//! The compiler does not see if a method is a host function, so its number lies between the two. In form T the
//! place was chosen with programs: with 25, delta-blue loses the code of its small methods (1.21 to 1.07 times
//! the bytecode), with 0 a loop of `Map` calls gets code that is slower (0.85). In form N 250 to 350 give the
//! same speed. So form T code is slower where most of the work of a loop is calls of a host method: a hash with
//! `s.charCodeAt(i)` in its loop runs at 0.72 to 0.81 times the speed of its bytecode (3 x86-64 processors
//! and 1 aarch64 processor). Only the feedback of a run tells such a site from a call of a JS method.
//!
//! These are times of loops whose text is in the cache; `TEXT_CACHED` says what else text costs.
//!
//! The JIT has other numbers for the same question (`ep9_tier::choose`), because it also knows the feedback,
//! and pays for a translation.
//!
//! # With the facts of a run
//!
//! `ep9 run --facts-out app.facts app.js`, then `ep9c build --baseline --facts app.facts`: a function with a record
//! in the facts got a feedback vector in that run, so it ran often or had a loop that ran long ([`Run`]).
//!
//! ```text
//! candidates = the functions of the run with a gain; the others get no code and cost no bound
//! the best ones = by gain per byte x how often each one ran, up to RUN_MAX bytes of bytecode
//! a call site that called only functions of Rust there       HOST, not the number of a call
//! an element of an object that is no array (a typed array)   ELEMENT, not 0 or the number of an access
//! an operator with BigInts                                   STEP, not the number of an operator
//! no CANDIDATES_MAX: it stands for "nobody knows which of them run"
//! ```
//!
//! The facts choose only. The code is the same with and without them, so a run that goes another way is as
//! right, and its functions with no code run their bytecode.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use ep9_aot::merge::{MAYBE, PROFILED};
use ep9_baseline::{Class, Family, Miss, Seam, class_of};
use ep9_bytecode::{Function, Instruction, Instructions, Opcode, OperandKind};
use ep9_facts::{
    BinaryHint, CompareHint, FactSnapshot, FactSource, FunctionRef, KeyedFacts, KeyedHint,
    SlotFacts,
};
use ep9_unit::CodegenOptions;

/// A move, a constant: the interpreter needs a dispatch, native code often nothing.
const MOVE: i64 = 7;
/// An operator or a compare.
const NUMBER: i64 = 3;
/// A named access that hits.
const ACCESS: i64 = 10;
/// A table call.
const STEP: i64 = -70;
/// A table call that costs more: the interpreter has a short way for it, or runs it with the next one.
const LONG_STEP: i64 = -110;
/// A table call that costs less.
const SHORT_STEP: i64 = -40;
/// A table call that runs the fast body of the interpreter.
const LEAN: i64 = -15;
/// A call of a function of Rust, where the facts of a run say that it is one.
const HOST: i64 = -50;
/// An element that the text has no path for, where the facts of a run say so (the number of the JIT,
/// `ep9_tier::choose`, for a loop that runs).
const ELEMENT: i64 = -90;
/// What the forms differ in: a call, a construct, a call with a spread, the entry of the function.
struct Calls {
    method: i64,
    call: i64,
    construct: i64,
    spread: i64,
    entry: i64,
}
/// Form T: a JS call is a jump.
const THREADED: Calls = Calls {
    method: 10,
    call: 0,
    construct: 25,
    spread: 10,
    entry: ENTRY,
};
/// Form N: a JS call goes through Rust.
const NESTED: Calls = Calls {
    method: 330,
    call: 300,
    construct: 800,
    spread: 550,
    entry: 300,
};
/// The entry of a form T function: the middle of a native caller (+ 27) and one in the interpreter (- 12).
///
/// **On x86-64 the second number is not true in this tree.** It needs a short way from the call handler of the
/// interpreter into native code, which `ep9_vm` does not have yet. Without it, it is about - 250: a small
/// function that bytecode calls gets native code and is slower (a cache of `Map` and a linked list 0.78 to
/// 0.84, an event emitter 0.82 to 0.87; with the short way 0.91 to 1.00 and 0.91 to 0.96). So native units on
/// x86-64 need that way first. A bound of that size is no way out: it takes the code from callees of native
/// callers too, and the mean of the kernels of the plan is then 1.19 to 1.25, not 1.34.
const ENTRY: i64 = -7;
/// The most bytecode of the functions that gain for which the text costs nothing more. Measured with copies of one
/// small function (85 or 109 bytes of bytecode), called in turn from a loop, in ns that native code saves per
/// call (medians, 2 bodies, 1 x86-64 and 1 aarch64 processor):
///
/// | Copies | Bytecode | Saved |
/// |---|---|---|
/// | 1 | | 28 to 38 |
/// | 64 | 5 to 7 KiB | 13 to 28 |
/// | 256 | 21 to 27 KiB | 5 to 23 |
/// | 512 | 42 to 54 KiB | -30 to 11 |
/// | 2,048 | 169 to 217 KiB | -116 to -5 |
///
/// The interpreter takes about the same time for each of them: its text is the handlers. The text of a unit is
/// about 26 to 37 times as large as the bytecode it is made from, so 16 KiB of bytecode are 410 to 590 KiB of
/// text, about the second cache of a processor (512 KiB to 1 MiB). A small program runs all its text
/// from the caches, and there a cost per byte takes the code from small functions that run often: with it
/// in each unit, richards went from 1.55 to 1.23 times the bytecode.
///
/// **The limit counts all functions that gain, also the ones that never run**: the bytecode does not say which
/// ones do. A library in the same file takes a small program over it. With lodash in front of each kernel of the
/// plan, of which only the start code runs, their mean is 1.15 to 1.31, not 1.24 to 1.43 (5 x86-64 processors
/// and 1 aarch64 processor), and richards is at 0.95 to 1.07, not at 1.29 to 1.67. The facts of a run say which
/// functions ran ([`Run`]); without them a number of a kernel holds for a file with nothing else in it.
const TEXT_CACHED: usize = 16 << 10;
/// The cost of the text of 1 byte of bytecode in a larger unit, x 10. In the table above a call loses 0.31 to
/// 0.53 ns for each byte from 1 copy to 512. This is the low end: a function that runs in a loop pays for its
/// text less often than one that is called in turn with 511 others.
const TEXT_BY_10: i64 = 30;
/// The most bytecode of one unit that gets native code: each start of a program reads, hashes and copies all its
/// text. Half of this limit made programs with many functions that gain slower (earley-boyer 1.25 to 1.18,
/// pdfjs 1.10 to 1.02).
pub const BYTECODE_MAX: usize = 32 << 10;
/// The most bytecode of one unit that may gain. In a larger unit `BYTECODE_MAX` is a small part of it, and
/// this choice does not know which functions are hot: it would take ones that hardly run, and pay for
/// them at each start. Measured on 2 compilers (units of 7 and 16 MB, where 1.2 and 1.9 MB of bytecode may
/// gain), in times of the bytecode unit: with no limit a load takes 2 to 2.5 and a long run 0.97 to 1.34;
/// with `BYTECODE_MAX` alone a short run takes up to 1.04.
pub const CANDIDATES_MAX: usize = 256 << 10;
/// Each loop around an instruction counts as this many passes.
const LOOP: i64 = 8;
/// The loops that count: more change no choice.
const DEPTH_MAX: u32 = 4;

/// What the instructions of a function say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// The time that one call saves against the interpreter, in tenths of a nanosecond (less than 0:
    /// that it costs).
    pub gain: i64,
    /// The function has a loop.
    pub loops: bool,
}

/// A loop counts the back edge that uses up the interrupt budget: 1 of so many (`ep9_vm`, `interp::BUDGET`).
const POLL: u64 = 10_000;
/// A call site counts the first 64 calls of a budget: 1 of so many (`ep9_vm`, `profile::CALL_WINDOW`).
const CALL_SAMPLE: u64 = POLL / 64;
/// The most bytecode of one unit that gets native code by the facts of a run: each one is a function that ran.
/// (The TypeScript compiler on x86-64: 1.11 times the speed of its bytecode with 32 KiB, 1.15 with 128 KiB, 1.14
/// with 512 KiB.)
pub const RUN_MAX: usize = 128 << 10;

/// What the facts of a run say for the choice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    /// The functions that got a feedback vector (8 calls, or a loop that ran long), and about how often each
    /// one ran: its calls from JS, and the passes of its loops.
    functions: BTreeMap<u32, u64>,
    /// The sites, by function and slot, of which the run says what they cost: a call whose callees were all
    /// functions of Rust, and the ones of [`known_weight`].
    weights: BTreeMap<(u32, u32), i64>,
}

impl Run {
    /// The parts of `facts` that the choice reads. `facts` are of the unit that it chooses for
    /// (`FactSnapshot::validate`). `None` for the facts of an isolate that records properties only (feedback
    /// `ics_only`, an `ep9` that is built without a JIT): a hot function of numbers and arrays is not in them. `None`
    /// too for facts that no run made; of the ones that the link step joined with a run (`ep9_aot::merge`) it takes
    /// the records of the run.
    pub fn new(facts: &FactSnapshot) -> Option<Run> {
        if facts.header().source == FactSource::Hinted {
            return None;
        }
        let mut run = Run::default();
        let mut full = false;
        // The callees with their part of the calls. A callee with no record of its own has no vector.
        let mut calls = Vec::new();
        let unit = facts.header().unit_hash;
        for (key, slot, meta) in facts.records_with_meta() {
            if !matches!(meta.confidence, 0 | MAYBE | PROFILED) {
                continue;
            }
            let runs = run.functions.entry(key.function).or_default();
            if let SlotFacts::JumpLoop(l) = slot {
                *runs += u64::from(l.back_edges) * POLL;
            }
            // Such an isolate writes none of these (`ep9_vm`, `facts_export::keep`).
            full |= matches!(
                slot,
                SlotFacts::CreateClosure(_)
                    | SlotFacts::JumpLoop(_)
                    | SlotFacts::BinaryOp(_)
                    | SlotFacts::CompareOp(_)
                    | SlotFacts::LoadKeyed(_)
                    | SlotFacts::StoreKeyed(_)
            );
            if let Some(weight) = site_weight(slot) {
                run.weights.insert((key.function, key.slot), weight);
            }
            let SlotFacts::Call(call) = slot else {
                continue;
            };
            let targets = &call.callees.targets;
            // Of a site with 2 callees nobody knows which one ran more often.
            for f in targets {
                if let FunctionRef::Js { unit: u, function } = f
                    && *u == unit
                {
                    let share = u64::from(call.count) * CALL_SAMPLE / targets.len() as u64;
                    calls.push((*function, share));
                }
            }
        }
        for (function, n) in calls {
            if let Some(runs) = run.functions.get_mut(&function) {
                *runs += n;
            }
        }
        full.then_some(run)
    }

    /// True if the function has a feedback vector in this run.
    pub fn ran(&self, function: u32) -> bool {
        self.functions.contains_key(&function)
    }
}

/// The weight of a site whose facts name a case that the text has no path for (BigInts, typed arrays, or calls
/// of built-in functions).
fn site_weight(facts: &SlotFacts) -> Option<i64> {
    if let Some(weight) = known_weight(facts) {
        return Some(weight);
    }
    if let SlotFacts::Call(call) = facts {
        let targets = &call.callees.targets;
        if !targets.is_empty() && targets.iter().all(|f| matches!(f, FunctionRef::Builtin(_))) {
            return Some(HOST);
        }
    }
    None
}

/// The site weights from `facts`, also when no training run made them (whole-program link facts).
pub fn weights(facts: &FactSnapshot) -> BTreeMap<(u32, u32), i64> {
    let mut out = BTreeMap::new();
    for (key, slot) in facts.records() {
        if let Some(weight) = site_weight(slot) {
            out.insert((key.function, key.slot), weight);
        }
    }
    out
}

/// The weight of a site whose facts name a case that the text has no path for.
fn known_weight(facts: &SlotFacts) -> Option<i64> {
    // (A load has the bit of an array also if it saw none.)
    let element = |f: &KeyedFacts| f.hint.contains(KeyedHint::OBJECT).then_some(ELEMENT);
    match facts {
        SlotFacts::LoadKeyed(f) | SlotFacts::StoreKeyed(f) => element(f),
        SlotFacts::BinaryOp(h) if h.contains(BinaryHint::BIGINT) => Some(STEP),
        SlotFacts::CompareOp(h) if h.contains(CompareHint::BIGINT) => Some(STEP),
        _ => None,
    }
}

/// Which functions get native code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    /// The ones that gain. The entry code of a unit runs once, so it needs a loop too.
    #[default]
    Gain,
    /// Every one that the translator takes: for a test that compares native code with bytecode.
    All,
}

impl Choice {
    /// True if a function with the facts `f`, the entry code of the unit or not, gets native code.
    pub fn takes(self, f: Facts, entry: bool) -> bool {
        self == Choice::All || (f.gain >= 0 && (f.loops || !entry))
    }

    /// The functions of a unit that get native code: the facts of each one that does, by index. `run`: what a
    /// run of this unit said.
    pub fn pick(
        self,
        functions: &[Function],
        options: &CodegenOptions,
        run: Option<&Run>,
    ) -> Vec<Option<Facts>> {
        self.pick_with(functions, options, run, None)
    }

    /// [`Choice::pick`] with extra per-site weights (from link facts when there is no training run).
    pub fn pick_with(
        self,
        functions: &[Function],
        options: &CodegenOptions,
        run: Option<&Run>,
        extra: Option<&BTreeMap<(u32, u32), i64>>,
    ) -> Vec<Option<Facts>> {
        let takes = |(i, f): (usize, &Function)| {
            let id = i as u32;
            if self == Choice::Gain && run.is_some_and(|r| !r.ran(id)) {
                return None;
            }
            let known = |slot| {
                run.and_then(|r| r.weights.get(&(id, slot)).copied())
                    .or_else(|| extra.and_then(|w| w.get(&(id, slot)).copied()))
            };
            let facts = facts_with(f, options, known);
            self.takes(facts, i == 0).then_some(facts)
        };
        let mut out: Vec<Option<Facts>> = functions.iter().enumerate().map(takes).collect();
        if self == Choice::Gain {
            let len = |i: usize| functions[i].bytecode.len();
            let gains = |out: &[Option<Facts>]| -> usize {
                (out.iter().enumerate().filter(|(_, f)| f.is_some()))
                    .map(|(i, _)| len(i))
                    .sum()
            };
            let candidates = gains(&out);
            if candidates > TEXT_CACHED {
                for (i, f) in out.iter_mut().enumerate() {
                    *f = f.and_then(|mut f| {
                        f.gain -= len(i) as i64 * TEXT_BY_10 / 10;
                        (f.gain >= 0).then_some(f)
                    });
                }
            }
            // How often it ran, and 1 more: for a function that only Rust calls.
            let runs = |i: usize| {
                let n = run.and_then(|r| r.functions.get(&(i as u32)));
                1 + n.map_or(0, |&n| n.min(1 << 32) as i64)
            };
            let per_byte = |i: usize, f: Facts| f.gain.saturating_mul(256) / len(i) as i64;
            let mut best: Vec<(usize, i64)> = (out.iter().enumerate())
                .filter_map(|(i, f)| f.map(|f| (i, per_byte(i, f).saturating_mul(runs(i)))))
                .collect();
            // Stable: equal ones stay in the order of the unit.
            best.sort_by_key(|&(_, gain)| Reverse(gain));
            let mut left = if run.is_some() { RUN_MAX } else { BYTECODE_MAX };
            if candidates > CANDIDATES_MAX && run.is_none() {
                left = 0;
            }
            for (i, _) in best {
                match left.checked_sub(len(i)) {
                    Some(rest) => left = rest,
                    None => out[i] = None,
                }
            }
        }
        out
    }
}

/// The facts of `f` for the code that `options` asks for.
pub fn facts(f: &Function, options: &CodegenOptions) -> Facts {
    facts_with(f, options, |_| None)
}

/// [`facts`]; `known`: the weight of the instruction with a feedback slot, if a run says it.
fn facts_with(f: &Function, options: &CodegenOptions, known: impl Fn(u32) -> Option<i64>) -> Facts {
    let calls = if options.threaded { &THREADED } else { &NESTED };
    let list = || Instructions::new(&f.bytecode).filter_map(Result::ok);
    // The headers of the loops, in order: the bytecode of a loop is one range from its header, the
    // target of the one jump that goes back, to that jump.
    let mut headers: Vec<u32> = list()
        .filter_map(|i| i.jump_target().filter(|&to| to <= i.offset))
        .collect();
    headers.sort_unstable();
    let loops = !headers.is_empty();
    let mut headers = headers.into_iter().peekable();
    let (mut gain, mut depth) = (-calls.entry, 0u32);
    for i in list() {
        while headers.next_if(|&h| h <= i.offset).is_some() {
            depth += 1;
        }
        // (A construct has a slot of the kind of a call, and a number of its own.)
        let construct = matches!(class_of(i.opcode), Class::Seam(Seam::Construct));
        let weight = (slot_of(&i).filter(|_| !construct))
            .and_then(&known)
            .unwrap_or_else(|| saved(&i, calls));
        gain = gain.saturating_add(weight * LOOP.pow(depth.min(DEPTH_MAX)));
        depth -= u32::from(i.jump_target().is_some_and(|to| to <= i.offset));
    }
    Facts { gain, loops }
}

/// The feedback slot that `insn` names.
fn slot_of(insn: &Instruction<'_>) -> Option<u32> {
    let slot = (0..insn.operand_count()).find(|&j| insn.operand_kind(j) == OperandKind::Slot)?;
    u32::try_from(insn.operand(slot)).ok()
}

/// The time that native code saves on `insn` ([`Facts::gain`]).
fn saved(insn: &Instruction<'_>, calls: &Calls) -> i64 {
    use Opcode as O;
    match (class_of(insn.opcode), insn.opcode) {
        (Class::Inline(_), O::Add | O::GetKeyedProperty) => 0,
        (Class::Inline(_), _) if insn.jump_target().is_some() => 0,
        (Class::Inline(_), O::SetKeyedProperty) => ACCESS,
        (Class::Inline(Miss::None), _) => MOVE,
        (Class::Inline(Miss::Family(Family::Access)), _) => ACCESS,
        (Class::Inline(_), _) => NUMBER,
        (_, O::CallWithSpread | O::ConstructWithSpread) => -calls.spread,
        (_, O::CreateObjectLiteral | O::StaGlobal) => LEAN,
        (_, O::TypeOf | O::SetPendingMessage) => SHORT_STEP,
        (
            _,
            O::ForInEnumerate
            | O::ForInPrepare
            | O::ForInNext
            | O::ForInStep
            | O::JumpIfForInDone
            | O::StaInArrayLiteral,
        ) => LONG_STEP,
        (Class::Family(_) | Class::Step, _) => STEP,
        (Class::Seam(Seam::Construct), _) => -calls.construct,
        (
            Class::Seam(Seam::Call { .. }),
            O::CallUndefinedReceiver
            | O::CallUndefinedReceiver0
            | O::CallUndefinedReceiver1
            | O::CallUndefinedReceiver2,
        ) => -calls.call,
        (Class::Seam(Seam::Call { .. }), _) => -calls.method,
        (Class::Seam(_) | Class::Prefix, _) => 0,
    }
}
