//! The steps of a program as machine code, one step at a time, for any [`Masm`].
//!
//! ```text
//! steps (ep9_rx1::interpreter::native::Ops)
//!   | facts: which places around the position are in the subject, for each step
//!   v
//! entry | step 0 | step 1 | ... | cold pieces | host call | epilogue | tables
//!
//! a jump forward           a branch to the step
//! a jump back              a tick first: every 1,024 ticks a poll, as the interpreter
//! a jump back to the head
//!   of a loop with a skip  every 16 ticks the host looks for the next unit that matters
//! a jump to `Backtrack`    a branch to one shared piece: tick, pop a place, go there
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | A read of the subject is proven or checked. A load with no bounds check of its own gets one, unless each way to it has checked places on both sides ([`Hull`]). A failed check ends the run with RETRY, and the interpreter runs the exec. | The code generator leaves out the checks that it knows to hold. The interpreter then reads with a check of the slice; machine code has none. |
//! | The same for each new position: it is in `0..=length`. | The facts need it, and so does the loop of a scan. |
//! | A debug build checks what is proven too, and panics if it does not hold. | A read next to the subject seldom changes a result, so a test would not see it. |
//! | A register number is below the count of the program, else there is no machine code. | The interpreter indexes a slice. |
//! | One check of the backtrack stack is good for the next [`ROOM_ENTRIES`] pushes of straight code. | A step has 2 or 3 pushes. |
//!
//! What stays trusted, as in V8: the pops fit the pushes, and a stack height that goes back into use
//! is not above the top. (A place in the code is on that stack, so any fault there is fatal
//! anyway.) A debug build checks for an empty stack at each pop, and the height.

use ep9_masm::Label;
use ep9_rx1::bytecode::StandardCharacterSet as Set;
use ep9_rx1::interpreter::native::{Op, Ops, Until, can_scan, table_bytes};

use crate::frame::{FALSE_FACT, MATCH, NO_MATCH, RETRY, ROOM_ENTRIES, TICKS};
use crate::masm::{Ask, Cond, EntryInfo, Masm, SimdUntil, Text};

/// Bit mask lookup table for NEON `Until::InTable` SIMD scan.
#[cfg(target_arch = "aarch64")]
const BIT_MASK_LUT: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];

/// Maximum number of 256-byte tables emitted per program (bounds table footprint).
const MAX_BYTE_TABLES: usize = 48;

/// Maximum number of unit-test steps walked when folding a `ClassLoop` or `Switch`.
const MAX_CHAIN_STEPS: usize = 128;

/// 256-bit set of Latin-1 code units (`0..256`).
type UnitBits = [u64; 4];

const NO_UNITS: UnitBits = [0; 4];
const ALL_UNITS: UnitBits = [u64::MAX; 4];

fn bits_and(a: UnitBits, b: UnitBits) -> UnitBits {
    std::array::from_fn(|i| a[i] & b[i])
}

fn bits_without(a: UnitBits, b: UnitBits) -> UnitBits {
    std::array::from_fn(|i| a[i] & !b[i])
}

fn bits_where(f: impl Fn(u32) -> bool) -> UnitBits {
    let mut out = NO_UNITS;
    for (i, word) in out.iter_mut().enumerate() {
        for b in 0..64 {
            *word |= u64::from(f(i as u32 * 64 + b)) << b;
        }
    }
    out
}

/// O(1) check whether `op` is a pure single-unit test eligible for [`op_jumps_latin1`].
#[inline(always)]
fn is_unit_test(ops: &Ops, op: Op) -> bool {
    match op {
        Op::Is(_)
        | Op::IsNot(_)
        | Op::IsAfterAnd { .. }
        | Op::IsNotAfterAnd { .. }
        | Op::IsNotAfterMinusAnd { .. }
        | Op::InRange { .. }
        | Op::NotInRange { .. }
        | Op::Less(_)
        | Op::Greater(_) => true,
        Op::InTable(t) => (t as usize) < ops.tables.len(),
        Op::NotInClass(set) => match set {
            Set::Whitespace => ops.one_byte,
            Set::NotWhitespace => false,
            _ => true,
        },
        _ => false,
    }
}

/// Latin-1 units `0..256` for which the single-unit test `op` jumps; `None` if not a pure
/// single-unit test.
fn op_jumps_latin1(ops: &Ops, op: Op) -> Option<UnitBits> {
    let is_word = |c: u32| matches!(c, 0x30..=0x39 | 0x41..=0x5a | 0x5f | 0x61..=0x7a);
    Some(match op {
        Op::Is(c) => bits_where(|x| x == c),
        Op::IsNot(c) => bits_where(|x| x != c),
        Op::IsAfterAnd { chars, mask } => bits_where(|x| (x & mask) == chars),
        Op::IsNotAfterAnd { chars, mask } => bits_where(|x| (x & mask) != chars),
        Op::IsNotAfterMinusAnd { c, minus, mask } => {
            bits_where(|x| x.wrapping_sub(u32::from(minus)) & u32::from(mask) != u32::from(c))
        }
        Op::InRange { from, last } => {
            if from > last {
                NO_UNITS
            } else {
                bits_where(|x| (u32::from(from)..=u32::from(last)).contains(&x))
            }
        }
        Op::NotInRange { from, last } => {
            if from > last {
                ALL_UNITS
            } else {
                bits_where(|x| !(u32::from(from)..=u32::from(last)).contains(&x))
            }
        }
        Op::Less(limit) => bits_where(|x| x < u32::from(limit)),
        Op::Greater(limit) => bits_where(|x| x > u32::from(limit)),
        Op::InTable(t) => {
            let &(lo, hi) = ops.tables.get(t as usize)?;
            [lo, hi, lo, hi]
        }
        Op::NotInClass(set) => match set {
            Set::Whitespace if ops.one_byte => {
                bits_where(|c| !matches!(c, 0x20 | 0x09..=0x0d | 0xa0))
            }
            Set::Whitespace | Set::NotWhitespace => return None,
            Set::Word => bits_where(|c| !is_word(c)),
            Set::NotWord => bits_where(is_word),
            Set::Digit => bits_where(|c| !(0x30..=0x39).contains(&c)),
            Set::NotDigit => bits_where(|c| (0x30..=0x39).contains(&c)),
            Set::LineTerminator => bits_where(|c| !matches!(c, 0x0a | 0x0d)),
            Set::NotLineTerminator => bits_where(|c| matches!(c, 0x0a | 0x0d)),
            Set::Everything => NO_UNITS,
        },
        _ => return None,
    })
}

/// What the single-unit test `op` says for all code units `> 0xff`, if uniform.
fn op_jumps_above(op: Op) -> Option<bool> {
    let high = |chars: u32, mask: u32| chars < 256 && (mask & 0xff00) == 0xff00;
    match op {
        Op::Is(c) if c < 256 => Some(false),
        Op::IsNot(c) if c < 256 => Some(true),
        Op::IsAfterAnd { chars, mask } if high(chars, mask) => Some(false),
        Op::IsNotAfterAnd { chars, mask } if high(chars, mask) => Some(true),
        Op::InRange { from, last } if from > last || last < 256 => Some(false),
        Op::NotInRange { from, last } if from > last || last < 256 => Some(true),
        Op::Less(limit) if limit <= 256 => Some(false),
        Op::Greater(limit) if limit < 256 => Some(true),
        Op::NotInClass(Set::Digit | Set::Word) => Some(true),
        Op::NotInClass(Set::NotDigit | Set::NotWord | Set::Everything) => Some(false),
        _ => None,
    }
}

/// Result of walking a chain of pure single-unit tests.
struct UnitChain {
    /// Distinct exit steps and the Latin-1 units reaching each.
    ends: Vec<(u32, UnitBits)>,
    /// Number of unit-test ops walked.
    tests: usize,
    /// For two-byte code: the step reached by units `> 0xff` (may still be a test).
    above: u32,
}

/// Walks pure single-unit tests starting at `start` (optionally skipping redundant loads at
/// `loaded_cp` and already-proven `Outside` checks).
fn walk_unit_chain(ops: &Ops, start: u32, loaded_cp: Option<i16>, hull: Hull) -> Option<UnitChain> {
    let mut walk: Vec<(u32, UnitBits)> = Vec::with_capacity(16);
    let mut ends: Vec<(u32, UnitBits)> = Vec::new();
    walk.push((start, ALL_UNITS));
    let mut left = MAX_CHAIN_STEPS;
    let mut tests = 0usize;
    while let Some((at, units)) = walk.pop() {
        if units == NO_UNITS {
            continue;
        }
        if left == 0 {
            return None;
        }
        left -= 1;
        let step = *ops.steps.get(at as usize)?;
        if let Some(yes) = op_jumps_latin1(ops, step.op) {
            tests += 1;
            let fall = at + 1;
            let next_no = bits_without(units, yes);
            let next_yes = bits_and(units, yes);
            if fall > start {
                walk.push((fall, next_no));
            } else if next_no != NO_UNITS {
                match ends.iter_mut().find(|e| e.0 == fall) {
                    Some(end) => end.1 = std::array::from_fn(|i| end.1[i] | next_no[i]),
                    None => ends.push((fall, next_no)),
                }
            }
            if step.to > start {
                walk.push((step.to, next_yes));
            } else if next_yes != NO_UNITS {
                match ends.iter_mut().find(|e| e.0 == step.to) {
                    Some(end) => end.1 = std::array::from_fn(|i| end.1[i] | next_yes[i]),
                    None => ends.push((step.to, next_yes)),
                }
            }
            continue;
        }
        match step.op {
            Op::GoTo if step.to > start => walk.push((step.to, units)),
            Op::Load1(p) | Op::LoadUnchecked { units: 1, cp: p }
                if loaded_cp == Some(p) && at + 1 > start =>
            {
                walk.push((at + 1, units));
            }
            Op::Outside(p) if hull.has(i32::from(p)) && at + 1 > start => {
                walk.push((at + 1, units));
            }
            _ => match ends.iter_mut().find(|e| e.0 == at) {
                Some(end) => end.1 = std::array::from_fn(|i| end.1[i] | units[i]),
                None => ends.push((at, units)),
            },
        }
    }
    let mut above = start;
    if !ops.one_byte {
        for _ in 0..MAX_CHAIN_STEPS {
            let &step = ops.steps.get(above as usize)?;
            let next = match step.op {
                Op::GoTo => step.to,
                Op::Load1(p) | Op::LoadUnchecked { units: 1, cp: p } if loaded_cp == Some(p) => {
                    above + 1
                }
                Op::Outside(p) if hull.has(i32::from(p)) => above + 1,
                op => match op_jumps_above(op) {
                    Some(true) => step.to,
                    Some(false) => above + 1,
                    None => break,
                },
            };
            above = next;
            if above <= start {
                break;
            }
        }
    }
    Some(UnitChain { ends, tests, above })
}

/// The most bytes of code of one object: each branch and each table is in reach
/// (`ep9_masm::Form::A64Branch19`, `A64Adr21`: 1 MiB, for the code and as many bytes of tables).
/// Twice as much in a debug build, which has the checks of [`Lower::check_proven`] in its code.
pub(crate) const MAX_CODE: usize = (256 << 10) << cfg!(debug_assertions) as u32;

/// A loop with a skip asks the host when these bits of the ticks are 0. A short run of plain units
/// ends before that; a long one is worth the call. (A call costs about 240 instructions, a turn 8 or
/// 9. With 7 a run of 8 to 15 units costs up to twice as much; with 31 one of 32 or more costs 130
/// more.)
const SKIP_MASK: u32 = 15;

/// Why there is no machine code for a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// More than [`MAX_CODE`] bytes.
    TooLarge,
    /// A step with an operand that machine code does not take. No pattern is known whose steps have
    /// one.
    Program,
}

/// The places around the position that are in the subject: the position + `k` for each `k` of
/// `lo..=hi`. The position itself is always in `0..=length`. So if the place `k >= 0` is in the
/// subject, then so are `0..=k`, and if the place `k < 0` is, then so are `k..=-1`. (Two small
/// numbers: a program has these for each step. A place that does not fit makes the range smaller
/// than what is known.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hull {
    /// At most 0.
    lo: i16,
    /// At least -1.
    hi: i16,
}

impl Hull {
    const EMPTY: Hull = Hull { lo: 0, hi: -1 };

    fn has(self, place: i32) -> bool {
        i32::from(self.lo) <= place && place <= i32::from(self.hi)
    }

    fn with(self, place: i32) -> Hull {
        let place = place.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        Hull {
            lo: self.lo.min(place),
            hi: self.hi.max(place),
        }
    }

    /// The places that both know.
    fn meet(self, other: Hull) -> Hull {
        Hull {
            lo: self.lo.max(other.lo),
            hi: self.hi.min(other.hi),
        }
    }

    /// The same places after the position moved by `by`, to a position: that is proven or checked
    /// before the move ([`Lower::need_position`]), so the places in between are in the subject too.
    fn moved(self, by: i32) -> Hull {
        let known = match by {
            0 => return self,
            1.. => self.with(by - 1),
            _ => self.with(by),
        };
        // Both ends of `known` are places in the subject; those of an empty range are not.
        Hull::EMPTY
            .with(i32::from(known.lo).saturating_sub(by))
            .with(i32::from(known.hi).saturating_sub(by))
    }
}

/// The entries at the top of the backtrack stack that the facts follow.
const KNOWN_ENTRIES: usize = 6;

/// What is known when a step starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fact {
    hull: Hull,
    /// The loaded word is one unit.
    single: bool,
    /// For the entries of the backtrack stack from the top on: what was known when the position
    /// was pushed; nothing for another entry.
    stack: [Hull; KNOWN_ENTRIES],
}

impl Fact {
    const NONE: Fact = Fact {
        hull: Hull::EMPTY,
        single: false,
        stack: [Hull::EMPTY; KNOWN_ENTRIES],
    };

    fn meet(self, other: Fact) -> Fact {
        Fact {
            hull: self.hull.meet(other.hull),
            single: self.single && other.single,
            stack: std::array::from_fn(|i| self.stack[i].meet(other.stack[i])),
        }
    }

    /// After the push of an entry.
    fn pushed(self, entry: Hull) -> Fact {
        let mut stack = self.stack;
        stack.rotate_right(1);
        stack[0] = entry;
        Fact { stack, ..self }
    }

    /// After a pop.
    fn popped(self) -> Fact {
        let mut stack = self.stack;
        stack.rotate_left(1);
        stack[KNOWN_ENTRIES - 1] = Hull::EMPTY;
        Fact { stack, ..self }
    }

    fn with(self, place: i32) -> Fact {
        Fact {
            hull: self.hull.with(place),
            ..self
        }
    }

    /// After a load of `units` units at `cp`.
    fn loaded(self, units: u8, cp: i32) -> Fact {
        Fact {
            hull: self.hull.with(cp).with(last(units, cp)),
            single: units == 1,
            ..self
        }
    }

    fn moved(self, by: i32) -> Fact {
        Fact {
            hull: self.hull.moved(by),
            ..self
        }
    }

    /// The loaded word may be more than one unit.
    fn many(self) -> Fact {
        Fact {
            single: false,
            ..self
        }
    }

    /// At a place with no fact about the position.
    fn lost(self) -> Fact {
        Fact {
            hull: Hull::EMPTY,
            ..self
        }
    }
}

/// The last place that a load reads.
fn last(units: u8, cp: i32) -> i32 {
    cp + i32::from(units) - 1
}

/// The units, the place and the bounds check of a load that has one.
fn checked_load(op: Op) -> Option<(u8, i32, i32)> {
    Some(match op {
        Op::Load1(cp) => (1, cp.into(), last(1, cp.into())),
        Op::Load2(cp) => (2, cp.into(), last(2, cp.into())),
        Op::Load4(cp) => (4, cp.into(), last(4, cp.into())),
        Op::LoadChecked { units, cp, bounds } => (units, cp.into(), bounds),
        _ => return None,
    })
}

/// The steps that can run after step `i`, each with what is known then. A step whose place is
/// pushed counts as one that runs next: when a backtrack goes there, the stack is that of before
/// the push, and nothing else is known.
fn after(ops: &Ops, i: usize, now: Fact, to: &mut impl FnMut(u32, Fact)) {
    let step = ops.steps[i];
    let next = i as u32 + 1;
    let op = match step.op {
        Op::SkipLoad(k) => ops.skip_load(k),
        op => op,
    };
    if let Some((units, cp, bounds)) = checked_load(op) {
        to(step.to, now);
        return to(next, now.with(bounds).loaded(units, cp));
    }
    match op {
        Op::PushBacktrack => {
            let stack = now.stack;
            to(
                step.to,
                Fact {
                    stack,
                    ..Fact::NONE
                },
            );
            to(next, now.pushed(Hull::EMPTY));
        }
        Op::PushPosition => to(next, now.pushed(now.hull)),
        Op::PushRegister(_) => to(next, now.pushed(Hull::EMPTY)),
        Op::PopRegister(_) => to(next, now.popped()),
        Op::SetRegister { .. }
        | Op::ClearRegisters { .. }
        | Op::AdvanceRegister { .. }
        | Op::PositionToRegister { .. }
        | Op::StackToRegister(_) => to(next, now),
        Op::RegisterToStack(_) => {
            let stack = Fact::NONE.stack;
            to(next, Fact { stack, ..now });
        }
        Op::PopPosition => {
            let hull = now.stack[0];
            to(next, Fact { hull, ..now }.popped());
        }
        Op::FixedLengthLoop => {
            to(step.to, now.popped());
            to(next, now);
        }
        Op::RegisterToPosition(_) => to(next, now.lost()),
        // The same position, or a new one with a loaded unit.
        Op::PositionFromEnd(_) => to(next, now.lost()),
        Op::Backtrack | Op::Fail | Op::Succeed => {}
        Op::Advance(by) => to(next, now.moved(by.into())),
        Op::GoTo => to(step.to, now),
        Op::AdvanceGoTo(by) => to(step.to, now.moved(by.into())),
        Op::SkipBack(_) | Op::ToEnd(_) => to(step.to, now.lost()),
        Op::LoadUnchecked { units, cp } => to(next, now.loaded(units, cp.into())),
        // At a position that is not 0 there is a unit before it.
        Op::AtStart(0) => {
            to(step.to, now);
            to(next, now.with(-1));
        }
        Op::NotAtStart(0) => {
            to(step.to, now.with(-1));
            to(next, now);
        }
        Op::Outside(cp) => {
            to(step.to, now);
            to(next, now.with(cp.into()));
        }
        Op::NotBackRef { .. } => {
            to(step.to, now);
            to(next, now.lost());
        }
        Op::Scan(k) => {
            let s = &ops.scans[k as usize];
            to(s.hit, now.lost().loaded(1, s.cp).with(s.bounds));
            to(s.miss, now.lost());
        }
        Op::Masked(k) => {
            let m = &ops.masked[k as usize];
            for hit in m.hits {
                to(hit.2, now.lost().with(m.bounds).loaded(4, m.cp));
            }
            to(m.miss, now.lost().many());
        }
        Op::Masked3(k) => {
            let m = &ops.masked3[k as usize];
            for hit in m.hits {
                to(hit.2, now.lost().with(m.then_bounds).loaded(4, m.then_cp));
            }
            to(m.miss, now.lost().many());
        }
        // Tests that jump or go on, and change nothing.
        _ => {
            to(step.to, now);
            to(next, now);
        }
    }
}

/// What is known at each step; `None` for a step that nothing reaches.
fn facts(ops: &Ops) -> Result<Vec<Option<Fact>>, Refusal> {
    let mut known: Vec<Option<Fact>> = vec![None; ops.steps.len()];
    let mut changes = vec![0u8; ops.steps.len()];
    // The unit before the start is loaded.
    let start = Fact {
        single: true,
        ..Fact::NONE
    };
    let mut work = vec![0u32];
    *known.first_mut().ok_or(Refusal::Program)? = Some(start);
    let mut open_end = false;
    while let Some(i) = work.pop() {
        let now = known[i as usize].expect("a step in the work list has facts");
        after(ops, i as usize, now, &mut |to, mut fact| {
            let Some(at) = known.get_mut(to as usize) else {
                open_end = true;
                return;
            };
            // The host moves the position in front of such a load.
            if let Op::SkipLoad(_) = ops.steps[to as usize].op {
                fact = fact.lost();
            }
            let mut new = at.map_or(fact, |old| old.meet(fact));
            if *at != Some(new) {
                let n = &mut changes[to as usize];
                *n += 1;
                // A loop that moves the position can take a place away at each turn.
                if *n > 8 {
                    new = Fact::NONE;
                }
                *at = Some(new);
                work.push(to);
            }
        });
    }
    if open_end {
        return Err(Refusal::Program);
    }
    Ok(known)
}

/// Static analysis of entry needs, register initialization, and direct-leaf eligibility.
fn analyze_entry(ops: &Ops, known: &[Option<Fact>]) -> (EntryInfo, usize, usize) {
    let n = ops.steps.len();
    let reg_count = ops.registers as usize;

    // 1. Forward must-write analysis over registers 0..64 to skip redundant `-1` clears.
    let mut must: Vec<Option<u64>> = vec![None; n];
    must[0] = Some(0);
    let mut work = vec![0usize];
    let mut read_before_write = 0u64;
    let mut written_at_succeed = u64::MAX;
    let mut has_succeed = false;

    let read_reg = |r: u16, m: u64, rbw: &mut u64| {
        if r < 64 && (m & (1u64 << r)) == 0 {
            *rbw |= 1u64 << r;
        }
    };

    while let Some(i) = work.pop() {
        let Some(fact) = known[i] else { continue };
        let Some(m) = must[i] else { continue };
        let op = ops.steps[i].op;
        let mut m_out = m;
        match op {
            Op::PushRegister(r)
            | Op::AdvanceRegister { r, .. }
            | Op::RegisterToPosition(r)
            | Op::RegisterToStack(r)
            | Op::RegisterLess { r, .. }
            | Op::RegisterNotLess { r, .. }
            | Op::RegisterIsPosition(r) => read_reg(r, m, &mut read_before_write),
            Op::NotBackRef { r, .. } => {
                read_reg(r, m, &mut read_before_write);
                if let Some(r1) = r.checked_add(1) {
                    read_reg(r1, m, &mut read_before_write);
                }
            }
            Op::SetRegister { r, .. }
            | Op::PositionToRegister { r, .. }
            | Op::StackToRegister(r) => {
                if r < 64 {
                    m_out |= 1u64 << r;
                }
            }
            Op::ClearRegisters { from, to } => {
                if from <= to && from < 64 {
                    let hi = to.min(63);
                    for r in from..=hi {
                        m_out |= 1u64 << r;
                    }
                }
            }
            Op::Succeed => {
                has_succeed = true;
                written_at_succeed &= m;
            }
            _ => {}
        }
        after(ops, i, fact, &mut |to, _| {
            let to = to as usize;
            if known.get(to).is_none_or(Option::is_none) {
                return;
            }
            let next_m = if op == Op::PushBacktrack && to == ops.steps[i].to as usize {
                m
            } else {
                m_out
            };
            let changed = match must[to] {
                None => {
                    must[to] = Some(next_m);
                    true
                }
                Some(old) => {
                    let inter = old & next_m;
                    if inter != old {
                        must[to] = Some(inter);
                        true
                    } else {
                        false
                    }
                }
            };
            if changed {
                work.push(to);
            }
        });
    }

    let skip_clear = if has_succeed {
        written_at_succeed & !read_before_write
    } else {
        0
    };
    let mut clear_from = 0usize;
    while clear_from < reg_count && clear_from < 64 && (skip_clear & (1u64 << clear_from)) != 0 {
        clear_from += 1;
    }
    let mut clear_to = reg_count;
    while clear_to > clear_from && clear_to <= 64 && (skip_clear & (1u64 << (clear_to - 1))) != 0 {
        clear_to -= 1;
    }

    // 2. Check whether `UNIT` can be read before any load on entry.
    let mut seen_no_load = vec![false; n];
    seen_no_load[0] = true;
    let mut uwork = vec![0usize];
    let mut entry_unit = false;
    while let Some(i) = uwork.pop() {
        let Some(fact) = known[i] else { continue };
        let op = ops.steps[i].op;
        match op {
            Op::Is(_)
            | Op::IsNot(_)
            | Op::IsAfterAnd { .. }
            | Op::IsNotAfterAnd { .. }
            | Op::IsNotAfterMinusAnd { .. }
            | Op::InRange { .. }
            | Op::NotInRange { .. }
            | Op::Less(_)
            | Op::Greater(_)
            | Op::InTable(_)
            | Op::NotInClass(_) => {
                entry_unit = true;
                break;
            }
            Op::Load1(_)
            | Op::Load2(_)
            | Op::Load4(_)
            | Op::LoadChecked { .. }
            | Op::LoadUnchecked { .. }
            | Op::SkipLoad(_) => {
                // `Load*` can jump to `step.to` WITHOUT loading when out of bounds.
                if checked_load(match op {
                    Op::SkipLoad(k) => ops.skip_load(k),
                    o => o,
                })
                .is_some()
                {
                    let to = ops.steps[i].to as usize;
                    if to < n && known[to].is_some() && !seen_no_load[to] {
                        seen_no_load[to] = true;
                        uwork.push(to);
                    }
                }
                continue;
            }
            Op::Scan(k) => {
                // `Scan` jumps to `s.miss` before loading when `s.bounds` is out of bounds.
                if let Some(s) = ops.scans.get(k as usize) {
                    let to = s.miss as usize;
                    if to < n && known[to].is_some() && !seen_no_load[to] {
                        seen_no_load[to] = true;
                        uwork.push(to);
                    }
                }
                continue;
            }
            Op::Masked(k) => {
                // `Masked` jumps to `m.miss` before loading when `m.bounds` is out of bounds.
                if let Some(m) = ops.masked.get(k as usize) {
                    let to = m.miss as usize;
                    if to < n && known[to].is_some() && !seen_no_load[to] {
                        seen_no_load[to] = true;
                        uwork.push(to);
                    }
                }
                continue;
            }
            Op::Masked3(k) => {
                // `Masked3` jumps to `m.miss` before its `load(4)` when `first_bounds` fails.
                if let Some(m) = ops.masked3.get(k as usize) {
                    let to = m.miss as usize;
                    if to < n && known[to].is_some() && !seen_no_load[to] {
                        seen_no_load[to] = true;
                        uwork.push(to);
                    }
                }
                continue;
            }
            _ => {}
        }
        after(ops, i, fact, &mut |to, _| {
            let to = to as usize;
            if to < n && known[to].is_some() && !seen_no_load[to] {
                seen_no_load[to] = true;
                uwork.push(to);
            }
        });
    }

    // 3. Scan reachable features & check direct-leaf eligibility (bounded acyclic DAG).
    let mut words = false;
    let mut stack = false;
    let mut pop_code = false;
    let mut can_leaf = !entry_unit;
    for (i, fact) in known.iter().enumerate() {
        let Some(fact) = *fact else { continue };
        let op = ops.steps[i].op;
        match op {
            Op::NotInClass(Set::Word | Set::NotWord) => {
                words = true;
                can_leaf = false;
            }
            Op::PushPosition
            | Op::PushRegister(_)
            | Op::PopPosition
            | Op::PopRegister(_)
            | Op::FixedLengthLoop => {
                stack = true;
            }
            Op::PushBacktrack => {
                stack = true;
            }
            Op::Backtrack => {
                stack = true;
                pop_code = true;
            }
            Op::StackToRegister(_) | Op::RegisterToStack(_) => {
                stack = true;
                can_leaf = false;
            }
            Op::Scan(_)
            | Op::Masked(_)
            | Op::Masked3(_)
            | Op::SkipBack(_)
            | Op::NotBackRef { .. } => {
                can_leaf = false;
            }
            _ => {}
        }
        if can_leaf {
            after(ops, i, fact, &mut |to, _| {
                if (to as usize) <= i {
                    can_leaf = false;
                }
            });
        }
    }

    if can_leaf {
        let mut max_pushes = vec![0usize; n];
        let mut max_work = vec![1u32; n];
        for i in (0..n).rev() {
            let Some(fact) = known[i] else { continue };
            let op = ops.steps[i].op;
            if op == Op::PushBacktrack {
                let alt = ops.steps[i].to as usize;
                let next = i + 1;
                let p_next = max_pushes.get(next).copied().unwrap_or(0);
                let p_alt = max_pushes.get(alt).copied().unwrap_or(0);
                max_pushes[i] = (1 + p_next).max(p_alt);
                let w_next = max_work.get(next).copied().unwrap_or(0);
                let w_alt = max_work.get(alt).copied().unwrap_or(0);
                max_work[i] = 1u32.saturating_add(w_next).saturating_add(w_alt);
            } else {
                let add_push = usize::from(matches!(op, Op::PushPosition | Op::PushRegister(_)));
                let mut mp = 0usize;
                let mut mw = 0u32;
                after(ops, i, fact, &mut |to, _| {
                    let to = to as usize;
                    if to < n {
                        mp = mp.max(max_pushes[to]);
                        mw = mw.max(max_work[to]);
                    }
                });
                max_pushes[i] = add_push.saturating_add(mp);
                max_work[i] = 1u32.saturating_add(mw);
            }
        }
        if max_pushes[0] > ROOM_ENTRIES || max_work[0] >= TICKS {
            can_leaf = false;
        }
    }

    let info = EntryInfo {
        leaf: can_leaf,
        stack,
        pop_code,
        words,
        entry_unit,
    };
    (info, clear_from, clear_to)
}

/// A piece after the code, for a way that is seldom taken.
enum Cold {
    /// A jump back with a condition: (the piece, the step).
    Back(Label, Label),
    /// No room on the stack: (the piece, where the code goes on).
    Grow(Label, Label),
    /// Slow host fallback for exact backreference: (piece, resume, ask, mismatch target).
    BackRef(Label, Label, Ask, Label),
}

struct Lower<'a, M> {
    m: M,
    ops: &'a Ops,
    info: EntryInfo,
    clear: (usize, usize),
    /// The labels of the steps: those that a jump back goes to are made first, the others at the
    /// first jump.
    labels: Vec<Option<Label>>,
    /// The step that is being made, and what is known there.
    i: usize,
    now: Fact,
    /// Pushes that need no check of the stack.
    room: usize,
    /// The shared pieces: a backtrack, the poll of a backtrack, and the end with RETRY.
    backtrack: Label,
    backtrack_poll: Label,
    retry: Label,
    /// The end with FALSE_FACT, in a debug build.
    false_fact: Option<Label>,
    cold: Vec<Cold>,
    tables: Vec<(Label, [u8; 128])>,
    raw_tables: Vec<(Label, [u8; 16])>,
    byte_tables: Vec<(Label, [u8; 256])>,
    jump_tables: Vec<(Label, Vec<Label>)>,
    checks: usize,
}

/// The machine code of `ops` with the new backend `m`, and the number of checks that it has for
/// reads that the facts do not prove.
pub(crate) fn lower<M: Masm>(mut m: M, ops: &Ops) -> Result<(Text, usize), Refusal> {
    let facts = facts(ops)?;
    let (info, clear_from, clear_to) = analyze_entry(ops, &facts);
    let mut labels = vec![None; ops.steps.len()];
    for (i, fact) in facts.iter().enumerate() {
        if let Some(fact) = fact {
            // A plain jump too: another jump can go through it, to a step before that one.
            let plain = ops.steps[i].op == Op::GoTo;
            after(ops, i, *fact, &mut |to, _| {
                if plain || to as usize <= i {
                    labels[to as usize].get_or_insert_with(|| m.new_label());
                }
            });
        }
    }
    let [backtrack, backtrack_poll, retry] = [(); 3].map(|()| m.new_label());
    let false_fact = cfg!(debug_assertions).then(|| m.new_label());
    m.prologue(info);
    let mut l = Lower {
        m,
        ops,
        info,
        clear: (clear_from, clear_to),
        labels,
        i: 0,
        now: Fact::NONE,
        room: if info.leaf { usize::MAX } else { ROOM_ENTRIES },
        backtrack,
        backtrack_poll,
        retry,
        false_fact,
        cold: Vec::new(),
        tables: Vec::new(),
        raw_tables: Vec::new(),
        byte_tables: Vec::new(),
        jump_tables: Vec::new(),
        checks: 0,
    };
    for (i, fact) in facts.iter().enumerate() {
        let Some(fact) = *fact else { continue };
        if let Some(label) = l.labels[i] {
            l.m.bind(label);
            if !l.info.leaf {
                l.room = 0;
            }
        }
        (l.i, l.now) = (i, fact);
        l.step().ok_or(Refusal::Program)?;
        if l.m.offset() > MAX_CODE {
            return Err(Refusal::TooLarge);
        }
    }
    l.end()
}

impl<M: Masm> Lower<'_, M> {
    fn end(mut self) -> Result<(Text, usize), Refusal> {
        for cold in std::mem::take(&mut self.cold) {
            match cold {
                Cold::Back(piece, step) => {
                    self.m.bind(piece);
                    self.back(step);
                }
                Cold::Grow(piece, on) => {
                    self.m.bind(piece);
                    self.ask(Ask::Grow).ok_or(Refusal::Program)?;
                    self.m.jump(on);
                }
                Cold::BackRef(piece, on, ask, to) => {
                    self.m.bind(piece);
                    self.ask(ask).ok_or(Refusal::Program)?;
                    self.m.jump_if(Cond::Eq, to);
                    self.m.jump(on);
                }
            }
        }
        if self.info.pop_code {
            self.m.bind(self.backtrack);
            self.pop_code();
            if !self.info.leaf {
                self.m.bind(self.backtrack_poll);
                self.poll();
                self.m.pop_code();
            }
        }
        self.m.bind(self.retry);
        self.m.exit(RETRY);
        if let Some(false_fact) = self.false_fact {
            self.m.bind(false_fact);
            self.m.exit(FALSE_FACT);
        }
        let (m, epilogue) = self.m.finish().ok_or(Refusal::Program)?;
        let table_bytes = self.tables.len() * 128
            + self.raw_tables.len() * 16
            + self.byte_tables.len() * 256
            + self
                .jump_tables
                .iter()
                .map(|(_, t)| t.len() * 4 + 4)
                .sum::<usize>();
        if m.offset() > MAX_CODE || table_bytes > MAX_CODE {
            return Err(Refusal::TooLarge);
        }
        let text = m.into_text(
            epilogue,
            &self.tables,
            &self.raw_tables,
            &self.byte_tables,
            &self.jump_tables,
            self.clear,
        );
        Ok((text.ok_or(Refusal::Program)?, self.checks))
    }

    fn ask(&mut self, ask: Ask) -> Option<()> {
        self.m.call_host(ask.to_word()?);
        Some(())
    }

    // ---- jumps ---------------------------------------------------------------------------

    /// The step that a jump to `to` ends at, over plain jumps.
    fn end_of(&self, to: u32) -> usize {
        let mut to = to as usize;
        for _ in 0..8 {
            match self.ops.steps[to].op {
                Op::GoTo => to = self.ops.steps[to].to as usize,
                _ => break,
            }
        }
        to
    }

    /// The label of the step `to`.
    fn label(&mut self, to: usize) -> Label {
        let label = &mut self.labels[to];
        debug_assert!(label.is_some() || to > self.i, "a jump back has a label");
        *label.get_or_insert_with(|| self.m.new_label())
    }

    /// The label for a branch with a condition to the step `to`.
    fn target(&mut self, to: u32) -> Label {
        let to = self.end_of(to);
        if self.ops.steps[to].op == Op::Backtrack {
            return self.backtrack;
        }
        let step = self.label(to);
        if to > self.i {
            return step;
        }
        let piece = self.m.new_label();
        self.cold.push(Cold::Back(piece, step));
        piece
    }

    fn branch(&mut self, cond: Cond, to: u32) {
        let to = self.target(to);
        self.m.jump_if(cond, to);
    }

    /// Goes to the step `to`, or falls into it.
    fn go(&mut self, to: u32) -> Option<()> {
        let to = self.end_of(to);
        let op = self.ops.steps[to].op;
        if op == Op::Backtrack {
            self.pop_code();
            return Some(());
        }
        if to == self.i + 1 {
            return Some(());
        }
        let step = self.label(to);
        if to > self.i {
            self.m.jump(step);
            return Some(());
        }
        match op {
            Op::SkipLoad(k) if self.ops.can_skip(k) => self.back_over(Ask::Skip(k), step)?,
            _ => self.back(step),
        }
        Some(())
    }

    /// A tick, and a poll at the last one; then to `step`.
    fn back(&mut self, step: Label) {
        self.m.tick();
        self.m.jump_if(Cond::Ne, step);
        self.poll();
        self.m.jump(step);
    }

    /// A tick, and now and then the host, which moves the position over plain turns; then to
    /// `step`.
    fn back_over(&mut self, ask: Ask, step: Label) -> Option<()> {
        self.m.tick_masked(SKIP_MASK);
        self.m.jump_if(Cond::Ne, step);
        self.ask(ask)?;
        self.m.jump(step);
        Some(())
    }

    fn poll(&mut self) {
        self.ask(Ask::Poll).expect("a poll has no operand");
    }

    /// `Backtrack`: a tick, then to the place on top of the stack.
    fn pop_code(&mut self) {
        self.m.assert_not_empty();
        if !self.info.leaf {
            self.m.tick();
            self.m.jump_if(Cond::Eq, self.backtrack_poll);
        }
        self.m.pop_code();
    }

    // ---- the subject ----------------------------------------------------------------------

    /// A debug build: ends the run with FALSE_FACT if the proven `place` is not in the subject.
    fn check_proven(&mut self, place: i32) {
        if let Some(false_fact) = self.false_fact {
            self.m.compare_place(place);
            self.m.jump_if(Cond::Hs, false_fact);
        }
    }

    /// The position + `place` is in the subject, or the interpreter runs this exec.
    fn need(&mut self, place: i32) {
        if self.now.hull.has(place) {
            self.check_proven(place);
        } else {
            self.checks += 1;
            self.m.compare_place(place);
            self.m.jump_if(Cond::Hs, self.retry);
            self.now = self.now.with(place);
        }
    }

    /// The position + `cp` is a position: in `0..=length`.
    fn need_position(&mut self, cp: i32) {
        match cp {
            0 => {}
            1.. => self.need(cp - 1),
            _ => self.need(cp),
        }
    }

    /// If the position + `place` is not in the subject, to `to`.
    fn inside_or(&mut self, place: i32, to: u32) {
        if self.now.hull.has(place) {
            self.check_proven(place);
        } else {
            self.m.compare_place(place);
            self.branch(Cond::Hs, to);
            self.now = self.now.with(place);
        }
    }

    fn load(&mut self, units: u8, cp: i32) -> Option<()> {
        if !matches!(units, 1 | 2) && !(units == 4 && self.ops.one_byte) {
            return None;
        }
        self.need(cp);
        self.need(last(units, cp));
        self.m.load(units, cp);
        self.now = self.now.loaded(units, cp);
        Some(())
    }

    fn load_or(&mut self, op: Op, to: u32) -> Option<()> {
        let (units, cp, bounds) = checked_load(op)?;
        self.inside_or(bounds, to);
        if !matches!(op, Op::LoadChecked { .. }) {
            self.inside_or(cp, to);
        }
        self.load(units, cp)
    }

    fn advance(&mut self, by: i32) {
        self.need_position(by);
        self.m.advance(by);
        self.now = self.now.moved(by);
    }

    fn table(&mut self, bytes: [u8; 128]) -> Label {
        if let Some((label, _)) = self.tables.iter().find(|t| t.1 == bytes) {
            return *label;
        }
        let label = self.m.new_label();
        self.tables.push((label, bytes));
        label
    }

    #[cfg(target_arch = "aarch64")]
    fn raw_table(&mut self, bytes: [u8; 16]) -> Label {
        if let Some((label, _)) = self.raw_tables.iter().find(|t| t.1 == bytes) {
            return *label;
        }
        let label = self.m.new_label();
        self.raw_tables.push((label, bytes));
        label
    }

    fn byte_table(&mut self, bytes: [u8; 256]) -> Label {
        if let Some((label, _)) = self.byte_tables.iter().find(|t| t.1 == bytes) {
            return *label;
        }
        let label = self.m.new_label();
        self.byte_tables.push((label, bytes));
        label
    }

    /// Tries to fold a character-class loop at `Load1(0)` / `SkipLoad(k)` (`skip_load == Load1(0)`)
    /// into a tight 256-byte table loop.
    fn try_class_loop(&mut self, eof_to: u32, skip: Option<u32>) -> Option<bool> {
        if self.info.leaf || self.byte_tables.len() >= MAX_BYTE_TABLES {
            return Some(false);
        }
        let head = self.i as u32;
        let Some(first) = self.ops.steps.get(head as usize + 1) else {
            return Some(false);
        };
        if !is_unit_test(self.ops, first.op) {
            return Some(false);
        }
        let chain = match walk_unit_chain(self.ops, head + 1, Some(0), self.now.hull.with(0)) {
            Some(c) => c,
            None => return Some(false),
        };
        if chain.tests < 2
            && !matches!(
                self.ops.steps.get(head as usize + 1).map(|s| s.op),
                Some(
                    Op::InTable(_)
                        | Op::NotInClass(
                            Set::Word
                                | Set::NotWord
                                | Set::Whitespace
                                | Set::LineTerminator
                                | Set::NotLineTerminator
                        )
                )
            )
        {
            return Some(false);
        }
        let is_stay = |at: u32| {
            self.ops
                .steps
                .get(at as usize)
                .is_some_and(|s| s.op == Op::AdvanceGoTo(1) && s.to == head)
        };
        let mut table = [1u8; 256];
        let mut stays_any = false;
        let mut leaves: Vec<u32> = Vec::new();
        for &(at, units) in &chain.ends {
            if is_stay(at) {
                stays_any = true;
                for (word, low) in units.iter().zip([0, 64, 128, 192]) {
                    let mut bits = *word;
                    while bits != 0 {
                        table[low + bits.trailing_zeros() as usize] = 0;
                        bits &= bits - 1;
                    }
                }
            } else {
                leaves.push(at);
            }
        }
        if !stays_any || leaves.is_empty() {
            return Some(false);
        }
        let above_stays = !self.ops.one_byte && is_stay(chain.above);
        // On UTF-16, skip folding mixed-above classes (like `.+` / `\s+`) where `op_jumps_above`
        // stopped on a unit test, to avoid exiting and re-entering the table loop per wide unit.
        if !self.ops.one_byte
            && !above_stays
            && self
                .ops
                .steps
                .get(chain.above as usize)
                .is_some_and(|s| is_unit_test(self.ops, s.op))
        {
            return Some(false);
        }
        let can_target = |at: u32| {
            let to = self.end_of(at);
            self.ops.steps[to].op == Op::Backtrack || to > self.i || self.labels[to].is_some()
        };
        let direct_exit = if leaves.len() == 1
            && (self.ops.one_byte || above_stays || chain.above == leaves[0])
            && can_target(leaves[0])
        {
            Some(leaves[0])
        } else {
            None
        };
        let skip_ask = match skip {
            Some(k) if self.ops.can_skip(k) => Some(Ask::Skip(k).to_word()?),
            _ => None,
        };
        let poll_ask = Ask::Poll.to_word()?;
        let table_lbl = self.byte_table(table);
        let eof = self.target(eof_to);
        if let Some(exit_step) = direct_exit {
            let leave = self.target(exit_step);
            self.m.class_loop(
                table_lbl,
                eof,
                leave,
                above_stays,
                skip_ask,
                SKIP_MASK,
                poll_ask,
            );
        } else {
            let leave = self.m.new_label();
            self.m.class_loop(
                table_lbl,
                eof,
                leave,
                above_stays,
                skip_ask,
                SKIP_MASK,
                poll_ask,
            );
            self.m.bind(leave);
        }
        self.now = self.now.with(0).loaded(1, 0);
        Some(true)
    }

    /// Tries to fold a chain of `>= 4` pure single-unit tests into a 256-byte class table +
    /// PC-relative jump table (`Switch`).
    fn try_switch(&mut self) -> bool {
        if !self.m.prefers_switch()
            || !self.now.single
            || self.byte_tables.len() >= MAX_BYTE_TABLES
            || self.jump_tables.len() >= MAX_BYTE_TABLES
        {
            return false;
        }
        let start = self.i as u32;
        // Fast O(1) pre-check: avoid allocating in `walk_unit_chain` unless at least one direct
        // successor continues into another unit test or GoTo.
        let step0 = self.ops.steps[start as usize];
        let next_may_continue = |idx: u32| {
            idx > start
                && self
                    .ops
                    .steps
                    .get(idx as usize)
                    .is_some_and(|s| s.op == Op::GoTo || is_unit_test(self.ops, s.op))
        };
        if !next_may_continue(start + 1) && !next_may_continue(step0.to) {
            return false;
        }
        let Some(chain) = walk_unit_chain(self.ops, start, None, self.now.hull) else {
            return false;
        };
        if chain.tests < 4 || chain.ends.len() < 2 || chain.ends.len() > 64 {
            return false;
        }
        if !self.ops.one_byte && chain.above == start {
            return false;
        }
        let can_target = |at: u32| {
            let to = self.end_of(at);
            self.ops.steps[to].op == Op::Backtrack || to > self.i || self.labels[to].is_some()
        };
        if !chain.ends.iter().all(|&(at, _)| can_target(at))
            || (!self.ops.one_byte && !can_target(chain.above))
        {
            return false;
        }
        if let Some(false_fact) = self.false_fact
            && self.ops.one_byte
        {
            self.m.compare_unit(0xff);
            self.m.jump_if(Cond::Hi, false_fact);
        }
        let mut class_table = [0u8; 256];
        let mut targets = Vec::with_capacity(chain.ends.len());
        for (idx, &(at, units)) in chain.ends.iter().enumerate() {
            targets.push(self.target(at));
            for (word, low) in units.iter().zip([0, 64, 128, 192]) {
                let mut bits = *word;
                while bits != 0 {
                    class_table[low + bits.trailing_zeros() as usize] = idx as u8;
                    bits &= bits - 1;
                }
            }
        }
        let above = if self.ops.one_byte {
            targets[0]
        } else {
            self.target(chain.above)
        };
        let class_lbl = self.byte_table(class_table);
        let jump_lbl = self.m.new_label();
        self.jump_tables.push((jump_lbl, targets));
        self.m.switch_unit(class_lbl, jump_lbl, above);
        true
    }

    /// Jumps to `to` if the unit passes `until`.
    fn jump_until(&mut self, until: &Until, to: u32) {
        match until {
            Until::Char(c) => {
                self.m.compare_unit(*c);
                self.branch(Cond::Eq, to);
            }
            Until::CharAnd(c, mask) => {
                self.m.compare_unit_and(*mask, *c);
                self.branch(Cond::Eq, to);
            }
            Until::Chars(a, b) => {
                self.m.compare_unit(*a);
                self.branch(Cond::Eq, to);
                self.m.compare_unit(*b);
                self.branch(Cond::Eq, to);
            }
            Until::InTable(table) => {
                let (table, to) = (self.table(table_bytes(table)), self.target(to));
                self.m.jump_table(table, true, to);
            }
            Until::GreaterOrNotInTable(limit, table) => {
                self.m.compare_unit(*limit);
                self.branch(Cond::Hi, to);
                let (table, to) = (self.table(table_bytes(table)), self.target(to));
                self.m.jump_table(table, false, to);
            }
        }
    }

    /// Jumps to `to` if the unit is not in the standard class (the ranges of the interpreter).
    fn not_in_class(&mut self, set: Set, to: u32) -> Option<()> {
        let one_byte = self.ops.one_byte;
        let ok = self.m.new_label();
        // The map has the units below 256.
        let above = !one_byte || !self.now.single;
        if let Some(false_fact) = self.false_fact
            && !above
        {
            self.m.compare_unit(0xff);
            self.m.jump_if(Cond::Hi, false_fact);
        }
        let has_ok = match set {
            Set::Whitespace | Set::LineTerminator => true,
            Set::NotWord => above,
            _ => false,
        };
        match set {
            Set::Whitespace => {
                self.m.compare_unit(0x20);
                self.m.jump_if(Cond::Eq, ok);
                self.m.compare_unit_range(0x09, 0x0d);
                self.m.jump_if(Cond::Ls, ok);
                self.m.compare_unit(0xa0);
                self.branch(Cond::Ne, to);
            }
            Set::Word => {
                if above {
                    self.m.compare_unit(0x7a);
                    self.branch(Cond::Hi, to);
                }
                let to = self.target(to);
                self.m.jump_word(false, to);
            }
            Set::NotWord => {
                if above {
                    self.m.compare_unit(0x7a);
                    self.m.jump_if(Cond::Hi, ok);
                }
                let to = self.target(to);
                self.m.jump_word(true, to);
            }
            Set::Digit => {
                self.m.compare_unit_range(0x30, 0x39);
                self.branch(Cond::Hi, to);
            }
            Set::NotDigit => {
                self.m.compare_unit_range(0x30, 0x39);
                self.branch(Cond::Ls, to);
            }
            Set::LineTerminator => {
                self.m.compare_unit(0x0a);
                self.m.jump_if(Cond::Eq, ok);
                self.m.compare_unit(0x0d);
                if one_byte {
                    self.branch(Cond::Ne, to);
                } else {
                    self.m.jump_if(Cond::Eq, ok);
                    self.m.compare_unit_range(0x2028, 0x2029);
                    self.branch(Cond::Hi, to);
                }
            }
            Set::NotLineTerminator => {
                self.m.compare_unit(0x0a);
                self.branch(Cond::Eq, to);
                self.m.compare_unit(0x0d);
                self.branch(Cond::Eq, to);
                if !one_byte {
                    self.m.compare_unit_range(0x2028, 0x2029);
                    self.branch(Cond::Ls, to);
                }
            }
            Set::Everything => {}
            Set::NotWhitespace => return None,
        }
        if has_ok {
            self.m.bind(ok);
        }
        Some(())
    }

    // ---- the registers and the stack ----------------------------------------------------------

    /// The register `r`, if the program has it.
    fn register(&self, r: u16) -> Option<u16> {
        (u32::from(r) < self.ops.registers).then_some(r)
    }

    /// Room for one push.
    fn push_room(&mut self) {
        if self.room == 0 {
            let (grow, on) = (self.m.new_label(), self.m.new_label());
            self.m.compare_room();
            self.m.jump_if(Cond::Hs, grow);
            self.m.bind(on);
            self.cold.push(Cold::Grow(grow, on));
            self.room = ROOM_ENTRIES;
        }
        self.room -= 1;
    }

    // ---- the steps ------------------------------------------------------------------------

    /// The code of the step `i`. `None`: an operand that machine code does not take.
    fn step(&mut self) -> Option<()> {
        let step = self.ops.steps[self.i];
        let to = step.to;
        match step.op {
            Op::PushPosition => {
                self.push_room();
                self.m.push_position();
            }
            Op::PushBacktrack => {
                self.push_room();
                let place = self.label(to as usize);
                self.m.push_code(place);
            }
            Op::PushRegister(r) => {
                let r = self.register(r)?;
                self.push_room();
                self.m.push_register(r);
            }
            Op::PopPosition => {
                self.m.assert_not_empty();
                self.m.pop_position();
            }
            Op::PopRegister(r) => {
                let r = self.register(r)?;
                self.m.assert_not_empty();
                self.m.pop_register(r);
            }
            Op::SetRegister { r, v } => {
                let r = self.register(r)?;
                self.m.set_register(r, v);
            }
            Op::ClearRegisters { from, to } => {
                self.register(to)?;
                self.m.clear_registers(from, to);
            }
            Op::AdvanceRegister { r, by } => {
                let r = self.register(r)?;
                self.m.advance_register(r, by.into());
            }
            Op::PositionToRegister { r, cp } => {
                let r = self.register(r)?;
                self.need_position(cp.into());
                self.m.position_to_register(r, cp.into());
            }
            Op::RegisterToPosition(r) => {
                let r = self.register(r)?;
                self.m.register_to_position(r);
                self.m.compare_position_length();
                self.m.jump_if(Cond::Hi, self.retry);
            }
            Op::StackToRegister(r) => {
                let r = self.register(r)?;
                self.m.stack_to_register(r);
            }
            Op::RegisterToStack(r) => {
                let r = self.register(r)?;
                self.m.register_to_stack(r);
            }
            Op::Backtrack => self.pop_code(),
            Op::Fail => self.m.exit(NO_MATCH),
            Op::Succeed => self.m.exit(MATCH),
            Op::Advance(by) => self.advance(by.into()),
            Op::GoTo => self.go(to)?,
            Op::AdvanceGoTo(by) => {
                self.advance(by.into());
                self.go(to)?;
            }
            Op::SkipBack(k) => {
                self.advance(1);
                let head = self.label(to as usize);
                if to as usize <= self.i && self.ops.can_skip(k) {
                    self.back_over(Ask::SkipBack(k), head)?;
                } else {
                    self.go(to)?;
                }
            }
            Op::FixedLengthLoop => {
                let on = self.m.new_label();
                self.m.assert_not_empty();
                self.m.compare_top_position();
                self.m.jump_if(Cond::Ne, on);
                self.m.drop_top();
                // Not `go`: the code after it is not the next step.
                let to = self.target(to);
                self.m.jump(to);
                self.m.bind(on);
            }
            Op::Load1(0) => {
                if !self.try_class_loop(to, None)? {
                    self.load_or(step.op, to)?;
                }
            }
            Op::Load1(_) | Op::Load2(_) | Op::Load4(_) | Op::LoadChecked { .. } => {
                self.load_or(step.op, to)?;
            }
            Op::SkipLoad(k) => {
                let load = self.ops.skip_load(k);
                if !(load == Op::Load1(0) && self.try_class_loop(to, Some(k))?) {
                    self.load_or(load, to)?;
                }
            }
            Op::LoadUnchecked { units, cp } => self.load(units, cp.into())?,
            op if self.m.prefers_switch()
                && self.now.single
                && is_unit_test(self.ops, op)
                && self.try_switch() => {}
            Op::Is(chars) => {
                self.m.compare_unit(chars);
                self.branch(Cond::Eq, to);
            }
            Op::IsNot(chars) => {
                self.m.compare_unit(chars);
                self.branch(Cond::Ne, to);
            }
            Op::IsAfterAnd { chars, mask } => {
                self.m.compare_unit_and(mask, chars);
                self.branch(Cond::Eq, to);
            }
            Op::IsNotAfterAnd { chars, mask } => {
                self.m.compare_unit_and(mask, chars);
                self.branch(Cond::Ne, to);
            }
            Op::IsNotAfterMinusAnd { c, minus, mask } => {
                self.m
                    .compare_unit_minus_and(minus.into(), mask.into(), c.into());
                self.branch(Cond::Ne, to);
            }
            Op::InRange { from, last } | Op::NotInRange { from, last } if from > last => {
                // No unit is in such a range.
                if let Op::NotInRange { .. } = step.op {
                    let to = self.target(to);
                    self.m.jump(to);
                }
            }
            Op::InRange { from, last } => {
                self.m.compare_unit_range(from.into(), last.into());
                self.branch(Cond::Ls, to);
            }
            Op::NotInRange { from, last } => {
                self.m.compare_unit_range(from.into(), last.into());
                self.branch(Cond::Hi, to);
            }
            Op::Less(limit) => {
                self.m.compare_unit(limit.into());
                self.branch(Cond::Lo, to);
            }
            Op::Greater(limit) => {
                self.m.compare_unit(limit.into());
                self.branch(Cond::Hi, to);
            }
            Op::InTable(k) => {
                let (lo, hi) = *self.ops.tables.get(k as usize)?;
                let bits = (u128::from(hi) << 64 | u128::from(lo)).to_le_bytes();
                let (table, to) = (self.table(table_bytes(&bits)), self.target(to));
                self.m.jump_table(table, true, to);
            }
            Op::NotInClass(set) => self.not_in_class(set, to)?,
            Op::RegisterLess { r, v } => {
                let r = self.register(r)?;
                self.m.compare_register(r, v);
                self.branch(Cond::Lt, to);
            }
            Op::RegisterNotLess { r, v } => {
                let r = self.register(r)?;
                self.m.compare_register(r, v);
                self.branch(Cond::Ge, to);
            }
            Op::RegisterIsPosition(r) => {
                let r = self.register(r)?;
                self.m.compare_register_position(r);
                self.branch(Cond::Eq, to);
            }
            Op::NotBackRef { r, case, backward } => {
                self.register(r.checked_add(1)?)?;
                let ask = Ask::BackRef { r, case, backward };
                if matches!(case, ep9_rx1::interpreter::native::Case::Exact) && !backward {
                    let to = self.target(to);
                    let slow = self.m.new_label();
                    let on = self.m.new_label();
                    self.m.not_back_ref_exact(r, to, slow);
                    self.m.bind(on);
                    self.cold.push(Cold::BackRef(slow, on, ask, to));
                } else {
                    self.ask(ask)?;
                    self.branch(Cond::Eq, to);
                }
            }
            Op::AtStart(cp) => {
                let to = self.target(to);
                self.m.jump_at_start(cp.into(), true, to);
            }
            Op::NotAtStart(cp) => {
                let to = self.target(to);
                self.m.jump_at_start(cp.into(), false, to);
            }
            Op::Outside(cp) => self.inside_or(cp.into(), to),
            Op::PositionFromEnd(by) => {
                if by < 0 {
                    return None;
                }
                let on = self.m.new_label();
                self.m.compare_left(i32::from(by) + 1);
                self.m.jump_if(Cond::Lt, on);
                // The new position is after the old one, so there is a unit before it.
                self.m.position_from_end(by.into());
                self.m.load(1, -1);
                self.m.bind(on);
            }
            Op::ToEnd(cp) => {
                if cp < 0 {
                    return None;
                }
                let on = self.m.new_label();
                self.m.compare_place(cp.into());
                self.m.jump_if(Cond::Hs, on);
                self.m.position_from_end(cp.into());
                self.m.bind(on);
                self.go(to)?;
            }
            Op::Scan(k) => self.scan(k)?,
            Op::Masked(k) => self.masked(k)?,
            Op::Masked3(k) => self.masked3(k)?,
        }
        Some(())
    }

    /// The operands of a scan that the loops here take: each read is in the part that the bounds
    /// check covers, and so is each new position.
    fn covered(units: u8, cp: i32, by: i32, bounds: i32) -> bool {
        if bounds < 0 {
            // A loop of a lookbehind goes back: the check covers `bounds..=-1`.
            return bounds <= cp && last(units, cp) <= -1 && bounds <= by && by <= -1;
        }
        0 <= cp && last(units, cp) <= bounds && 1 <= by && by <= bounds.saturating_add(1)
    }

    fn simd_until(&mut self, until: &Until) -> Option<SimdUntil> {
        let max_unit = if self.ops.one_byte { 0xff } else { 0xffff };
        match *until {
            Until::Char(c) if c <= max_unit => Some(SimdUntil::Char(c)),
            Until::CharAnd(c, mask) if c <= max_unit && (c & !mask) == 0 && mask != 0 => {
                let m = mask & max_unit;
                if m == max_unit {
                    Some(SimdUntil::Char(c))
                } else {
                    Some(SimdUntil::CharAnd(c, m))
                }
            }
            Until::Chars(a, b) => match (a <= max_unit, b <= max_unit) {
                (true, true) if a == b => Some(SimdUntil::Char(a)),
                (true, true) => Some(SimdUntil::Chars(a, b)),
                (true, false) => Some(SimdUntil::Char(a)),
                (false, true) => Some(SimdUntil::Char(b)),
                (false, false) => None,
            },
            #[cfg(target_arch = "aarch64")]
            Until::InTable(tbl) if self.ops.one_byte && tbl != [0; 16] && tbl != [0xff; 16] => {
                let t = self.raw_table(tbl);
                let lut = self.raw_table(BIT_MASK_LUT);
                Some(SimdUntil::InTable(t, lut))
            }
            _ => None,
        }
    }

    fn scan(&mut self, k: u32) -> Option<()> {
        let s = *self.ops.scans.get(k as usize)?;
        if !Self::covered(1, s.cp, s.by, s.bounds) {
            return None;
        }
        let poll_ask = Ask::Poll.to_word()?;
        let head = self.m.new_label();
        let mut did_simd = false;
        if can_scan(s.cp, s.by, s.bounds)
            && s.bounds <= 0x3fff_ffff
            && let Some(until) = self.simd_until(&s.until)
        {
            let hit = self.target(s.hit);
            did_simd = self.m.scan_simd(until, s.cp, s.bounds, hit, head, poll_ask);
        }
        if !did_simd
            && !can_scan(s.cp, s.by, s.bounds)
            && s.bounds >= 0
            && s.by >= 2
            && let Until::InTable(tbl) = s.until
        {
            let table = self.table(table_bytes(&tbl));
            let hit = self.target(s.hit);
            let miss = self.target(s.miss);
            if self
                .m
                .scan_strided_table(table, s.cp, s.by, s.bounds, hit, miss, poll_ask)
            {
                return Some(());
            }
        }
        self.m.bind(head);
        self.m.compare_place(s.bounds);
        self.branch(Cond::Hs, s.miss);
        self.m.load(1, s.cp);
        self.jump_until(&s.until, s.hit);
        self.m.advance(s.by);
        if can_scan(s.cp, s.by, s.bounds) && !did_simd {
            self.m.tick_masked(SKIP_MASK);
            self.m.jump_if(Cond::Ne, head);
            self.ask(Ask::Scan(k))?;
            self.branch(Cond::Ne, s.hit);
            self.go(s.miss)?;
        } else {
            self.back(head);
        }
        Some(())
    }

    fn masked(&mut self, k: u32) -> Option<()> {
        let m = *self.ops.masked.get(k as usize)?;
        if !self.ops.one_byte || !Self::covered(4, m.cp, m.by, m.bounds) {
            return None;
        }
        let (head, next) = (self.m.new_label(), self.m.new_label());
        self.m.bind(head);
        self.m.compare_place(m.bounds);
        self.branch(Cond::Hs, m.miss);
        self.m.load(4, m.cp);
        self.m.compare_unit_and(m.both.1, m.both.0);
        self.m.jump_if(Cond::Ne, next);
        for (chars, mask, to) in m.hits {
            self.m.compare_unit_and(mask, chars);
            self.branch(Cond::Eq, to);
        }
        self.m.bind(next);
        self.m.advance(m.by);
        self.back(head);
        Some(())
    }

    /// The names bc0 to bc7 are those of [`ep9_rx1::interpreter::native::Masked3`].
    fn masked3(&mut self, k: u32) -> Option<()> {
        let m = *self.ops.masked3.get(k as usize)?;
        if !self.ops.one_byte
            || !Self::covered(1, m.table_cp, m.table_by, m.table_cp)
            || !Self::covered(4, m.first_cp, m.by, m.first_bounds)
            || !(0 <= m.then_cp && last(4, m.then_cp) <= m.then_bounds)
        {
            return None;
        }
        let table = self.table(table_bytes(&m.table));
        let (head, found, next) = (self.m.new_label(), self.m.new_label(), self.m.new_label());
        // bc0: the scan; a hit and the end both go on.
        #[allow(unused_mut)]
        let mut loop_head = head;
        #[allow(unused_mut)]
        let mut did_simd = false;
        #[cfg(target_arch = "aarch64")]
        if can_scan(m.table_cp, m.table_by, m.table_cp)
            && m.table_cp <= 0x3fff_ffff
            && m.table != [0; 16]
            && m.table != [0xff; 16]
        {
            let poll_ask = Ask::Poll.to_word()?;
            let t = self.raw_table(m.table);
            let lut = self.raw_table(BIT_MASK_LUT);
            let simd_top = self.m.new_label();
            self.m.bind(simd_top);
            did_simd = self.m.scan_simd(
                SimdUntil::InTable(t, lut),
                m.table_cp,
                m.table_cp,
                found,
                head,
                poll_ask,
            );
            if did_simd {
                loop_head = simd_top;
            }
        }
        self.m.bind(head);
        self.m.compare_place(m.table_cp);
        self.m.jump_if(Cond::Hs, found);
        self.m.load(1, m.table_cp);
        self.m.jump_table(table, true, found);
        self.m.advance(m.table_by);
        if can_scan(m.table_cp, m.table_by, m.table_cp) && !did_simd {
            self.m.tick_masked(SKIP_MASK);
            self.m.jump_if(Cond::Ne, head);
            self.ask(Ask::ScanMasked(k))?;
        } else {
            self.back(head);
        }
        // bc1, bc2.
        self.m.bind(found);
        self.m.compare_place(m.first_bounds);
        self.branch(Cond::Hs, m.miss);
        self.m.load(4, m.first_cp);
        self.m.compare_unit_and(m.first.1, m.first.0);
        self.m.jump_if(Cond::Ne, next);
        // bc4 to bc7.
        self.m.compare_place(m.then_bounds);
        self.m.jump_if(Cond::Hs, next);
        self.m.load(4, m.then_cp);
        for (chars, mask, to) in m.hits {
            self.m.compare_unit_and(mask, chars);
            self.branch(Cond::Eq, to);
        }
        // bc3.
        self.m.bind(next);
        self.m.advance(m.by);
        self.back(loop_head);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ep9_rx1::interpreter::native::{Case, Masked, Masked3, Scan, Step};

    /// A range that is true at a position, moved to any other position, is true there.
    #[test]
    fn a_moved_range_has_no_place_outside_the_subject() {
        for length in 0..7_i16 {
            for (from, to) in (0..=length).flat_map(|from| (0..=length).map(move |to| (from, to))) {
                for (lo, hi) in
                    (-from..=0).flat_map(|lo| (-1..length - from).map(move |hi| (lo, hi)))
                {
                    let hull = Hull { lo, hi };
                    let moved = hull.moved(i32::from(to - from));
                    assert!(
                        -to <= moved.lo && moved.hi < length - to,
                        "{hull:?} at {from} of {length} is {moved:?} at {to}"
                    );
                }
            }
        }
    }

    // ---- the facts against a model of the machine ---------------------------------------------
    //
    //   a random state + a fact that is true of it --after(step)--> the facts of the next steps
    //        |                                                              |
    //        +-------- the model of the step: each state it can give ------> each must be true

    /// What a run has at the start of a step, as far as the facts speak of it.
    #[derive(Clone, Debug)]
    struct State {
        length: i32,
        position: i32,
        single: bool,
        /// The last entry is the top. `None`: a register or a place in the code.
        stack: Vec<Option<i32>>,
    }

    impl State {
        fn at(&self, position: i32) -> State {
            let mut to = self.clone();
            to.position = position;
            to
        }

        fn unit(mut self, single: bool) -> State {
            self.single = single;
            self
        }

        fn push(mut self, entry: Option<i32>) -> State {
            self.stack.push(entry);
            self
        }

        fn height(mut self, entries: usize) -> State {
            self.stack.truncate(entries);
            self
        }

        fn has(&self, place: i32) -> bool {
            (0..self.length).contains(&(self.position + place))
        }

        /// Whether the range is true for the position `at`.
        fn holds(&self, hull: Hull, at: i32) -> bool {
            0 <= at + i32::from(hull.lo) && at + i32::from(hull.hi) < self.length
        }

        /// What is wrong with the fact.
        fn against(&self, fact: Fact) -> Option<String> {
            if !self.holds(fact.hull, self.position) {
                return Some("the range".into());
            }
            if fact.single && !self.single {
                return Some("one unit".into());
            }
            for (i, hull) in fact.stack.into_iter().enumerate() {
                let entry = self.stack.iter().rev().nth(i).copied().flatten();
                if hull != Hull::EMPTY && !entry.is_some_and(|at| self.holds(hull, at)) {
                    return Some(format!("the entry {i} from the top"));
                }
            }
            None
        }
    }

    /// splitmix64.
    struct Random(u64);

    impl Random {
        /// One of `from..=last`.
        fn of(&mut self, from: i32, last: i32) -> i32 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            from + ((z >> 33) % (last - from + 1) as u64) as i32
        }

        /// A range that is true at the position `at` of `length`: often all that is true.
        fn hull(&mut self, at: i32, length: i32) -> Hull {
            let (lo, hi) = (-at, length - at - 1);
            match self.of(0, 2) {
                0 => Hull {
                    lo: self.of(lo, 0) as i16,
                    hi: self.of(-1, hi) as i16,
                },
                _ => Hull {
                    lo: lo as i16,
                    hi: hi as i16,
                },
            }
        }

        fn state(&mut self) -> (State, Fact) {
            let length = self.of(0, 9);
            let stack = (0..self.of(0, 10)).map(|_| match self.of(0, 3) {
                0 => None,
                _ => Some(self.of(0, length)),
            });
            let stack: Vec<_> = stack.collect();
            let state = State {
                length,
                position: self.of(0, length),
                single: self.of(0, 1) == 0,
                stack,
            };
            let mut fact = Fact {
                hull: self.hull(state.position, length),
                single: state.single && self.of(0, 3) > 0,
                ..Fact::NONE
            };
            for (known, entry) in fact.stack.iter_mut().zip(state.stack.iter().rev()) {
                *known = entry.map_or(Hull::EMPTY, |at| self.hull(at, length));
            }
            assert_eq!(state.against(fact), None, "{state:?} {fact:?}");
            (state, fact)
        }
    }

    /// The targets of the step 0: the next step, the jump, and those of the scans.
    const NEXT: u32 = 1;
    const TO: u32 = 2;
    const HITS: [u32; 3] = [3, 4, 5];
    const MISS: u32 = 6;

    /// Each state that the step can give, with where it goes on. (The code ends the run where a read
    /// or a new position that a step takes for granted is not in the subject: there is no state.)
    fn model(ops: &Ops, s: &State) -> Vec<(u32, State)> {
        let op = ops.steps[0].op;
        let mut out = Vec::new();
        let here = || s.clone();
        let anywhere = || (0..=s.length).map(|at| s.at(at));
        let jump_if = |jump: bool| vec![(if jump { TO } else { NEXT }, here())];
        if let Some((units, cp, bounds)) = checked_load(op) {
            if !s.has(bounds) {
                return vec![(TO, here())];
            }
            // A load that is one check has its other end checked too.
            let known = matches!(op, Op::LoadChecked { .. });
            return match (s.has(cp) && s.has(last(units, cp)), known) {
                (true, _) => vec![(NEXT, here().unit(units == 1))],
                (false, true) => out,
                (false, false) => vec![(TO, here())],
            };
        }
        match op {
            Op::PushBacktrack => {
                // The place runs after a backtrack: at any position, with any unit, and the stack
                // is that of before the push.
                for at in anywhere() {
                    out.push((TO, at.unit(false)));
                }
                out.push((NEXT, here().push(None)));
            }
            Op::PushPosition => out.push((NEXT, here().push(Some(s.position)))),
            Op::PushRegister(_) => out.push((NEXT, here().push(None))),
            Op::PopRegister(_) if !s.stack.is_empty() => {
                out.push((NEXT, here().height(s.stack.len() - 1)));
            }
            Op::PopPosition => {
                if let Some(Some(at)) = s.stack.last() {
                    out.push((NEXT, s.at(*at).height(s.stack.len() - 1)));
                }
            }
            Op::RegisterToStack(_) => {
                out.extend((0..=s.stack.len()).map(|n| (NEXT, here().height(n))));
            }
            Op::FixedLengthLoop => match s.stack.last() {
                Some(Some(at)) if *at == s.position => {
                    out.push((TO, here().height(s.stack.len() - 1)));
                }
                Some(_) => out.push((NEXT, here())),
                None => {}
            },
            Op::RegisterToPosition(_) => out.extend(anywhere().map(|at| (NEXT, at))),
            Op::PositionFromEnd(by) if s.length - s.position > by.into() => {
                out.push((NEXT, s.at(s.length - i32::from(by)).unit(true)));
            }
            Op::PositionFromEnd(_) => out.push((NEXT, here())),
            Op::ToEnd(cp) if s.has(cp.into()) => {
                out.push((TO, s.at(s.length - i32::from(cp))));
            }
            Op::ToEnd(_) => out.push((TO, here())),
            Op::SkipBack(_) => {
                out.extend(anywhere().skip(s.position as usize + 1).map(|at| (TO, at)));
            }
            Op::Advance(by) | Op::AdvanceGoTo(by) => {
                let at = s.position + i32::from(by);
                if (0..=s.length).contains(&at) {
                    let to = if op == Op::Advance(by) { NEXT } else { TO };
                    out.push((to, s.at(at)));
                }
            }
            Op::LoadUnchecked { units, cp } => {
                if s.has(cp.into()) && s.has(last(units, cp.into())) {
                    out.push((NEXT, here().unit(units == 1)));
                }
            }
            Op::AtStart(cp) => out = jump_if(s.position + i32::from(cp) == 0),
            Op::NotAtStart(cp) => out = jump_if(s.position + i32::from(cp) != 0),
            Op::Outside(cp) => out = jump_if(!s.has(cp.into())),
            Op::NotBackRef { .. } => {
                out.push((TO, here()));
                out.extend(anywhere().map(|at| (NEXT, at)));
            }
            // A scan that goes back or on: any position, if the reads there are in the subject.
            Op::Scan(k) => {
                let scan = &ops.scans[k as usize];
                for at in anywhere() {
                    let moved = at.position != s.position;
                    match at.has(scan.bounds) && at.has(scan.cp) {
                        true => out.push((HITS[0], at.unit(true))),
                        false => out.push((MISS, at.unit(s.single || moved))),
                    }
                }
            }
            Op::Masked(_) | Op::Masked3(_) => {
                let (bounds, cp, hits) = match op {
                    Op::Masked(k) => (ops.masked[k as usize].bounds, ops.masked[k as usize].cp, 2),
                    Op::Masked3(k) => {
                        let m = &ops.masked3[k as usize];
                        (m.then_bounds, m.then_cp, 3)
                    }
                    _ => unreachable!(),
                };
                for at in anywhere() {
                    if at.has(bounds) && at.has(cp) && at.has(last(4, cp)) {
                        out.extend(
                            HITS[..hits]
                                .iter()
                                .map(|&hit| (hit, at.clone().unit(false))),
                        );
                    }
                    out.push((MISS, at.unit(false)));
                }
            }
            Op::GoTo => out.push((TO, here())),
            Op::Is(_) | Op::RegisterIsPosition(_) => {
                out.extend([(TO, here()), (NEXT, here())]);
            }
            Op::SetRegister { .. } | Op::StackToRegister(_) => out.push((NEXT, here())),
            _ => {}
        }
        out
    }

    /// Each fact after a step is true, for each state that the step can give from a state of which
    /// the facts before it are true. So a fault in one line of [`after`] shows here, also one that
    /// no known pattern can show.
    #[test]
    fn each_step_keeps_the_facts_true() {
        let mut random = Random(9);
        let mut states = 0;
        for turn in 0..200_000 {
            let r = &mut random;
            let cp = r.of(-4, 4) as i16;
            let (units, bounds) = ([1, 2, 4][r.of(0, 2) as usize], r.of(-4, 6));
            let ahead = r.of(0, 3);
            let list = [
                Op::PushBacktrack,
                Op::PushPosition,
                Op::PushRegister(0),
                Op::PopRegister(0),
                Op::PopPosition,
                Op::RegisterToStack(0),
                Op::StackToRegister(0),
                Op::SetRegister { r: 0, v: 1 },
                Op::FixedLengthLoop,
                Op::RegisterToPosition(0),
                Op::RegisterIsPosition(0),
                Op::PositionFromEnd(ahead as i16),
                Op::ToEnd(ahead as i16),
                Op::SkipBack(0),
                Op::Advance(cp),
                Op::AdvanceGoTo(cp),
                Op::GoTo,
                Op::Load1(cp),
                Op::Load2(cp),
                Op::Load4(cp),
                Op::LoadChecked { units, cp, bounds },
                Op::LoadUnchecked { units, cp },
                Op::Is(97),
                Op::AtStart(cp),
                Op::NotAtStart(cp),
                Op::AtStart(0),
                Op::NotAtStart(0),
                Op::Outside(cp),
                Op::NotBackRef {
                    r: 0,
                    case: Case::Exact,
                    backward: cp < 0,
                },
                Op::Scan(0),
                Op::Masked(0),
                Op::Masked3(0),
            ];
            let op = list[turn % list.len()];
            let hit = |to| (0, 0, to);
            let mut ops = Ops::default();
            ops.steps = vec![Step { op, to: TO }; 1 + MISS as usize];
            ops.scans = vec![Scan {
                until: Until::Char(0),
                cp: ahead,
                by: 1,
                bounds: ahead + r.of(0, 2),
                hit: HITS[0],
                miss: MISS,
            }];
            ops.masked = vec![Masked {
                cp: 0,
                by: 1,
                bounds: 3 + ahead,
                both: (0, 0),
                hits: [hit(HITS[0]), hit(HITS[1])],
                miss: MISS,
            }];
            ops.masked3 = vec![Masked3 {
                table: [0; 16],
                table_cp: 0,
                table_by: 1,
                first_bounds: 3,
                first_cp: 0,
                first: (0, 0),
                by: 1,
                then_bounds: 3 + ahead,
                then_cp: ahead,
                hits: HITS.map(hit),
                miss: MISS,
            }];
            let (state, fact) = r.state();
            let mut known = Vec::new();
            after(&ops, 0, fact, &mut |to, fact| known.push((to, fact)));
            for (to, next) in model(&ops, &state) {
                let mut facts = known.iter().filter(|k| k.0 == to).peekable();
                assert!(
                    facts.peek().is_some(),
                    "{op:?} says nothing about step {to}"
                );
                for (_, fact) in facts {
                    let wrong = next.against(*fact);
                    assert_eq!(wrong, None, "{op:?}: {state:?} -> {to}: {next:?}, {fact:?}");
                }
                states += 1;
            }
        }
        assert!(states > 200_000, "{states} states");
    }

    /// The host moves the position in front of the load at the head of a loop, so nothing is known
    /// about the position there.
    #[test]
    fn nothing_is_known_at_the_head_of_a_loop_with_a_skip() {
        let mut heads = 0;
        for pattern in ["[a-z]*;", "x(?:ab|[^q])*?y", "(?:(a)|b)*c"] {
            let units: Vec<u16> = pattern.encode_utf16().collect();
            let flags = ep9_rx1::Flags::parse(&[]).expect("no flags");
            let regex = ep9_rx1::Regex::new(&units, flags).expect("a pattern");
            for one_byte in [true, false] {
                crate::tests::with_ops(&regex, one_byte, &mut |ops| {
                    let facts = facts(ops).expect("facts");
                    for (step, fact) in ops.steps.iter().zip(facts) {
                        if let (Op::SkipLoad(_), Some(fact)) = (step.op, fact) {
                            assert_eq!(fact.hull, Hull::EMPTY, "{pattern}");
                            heads += 1;
                        }
                    }
                });
            }
        }
        assert!(heads >= 4, "{heads} heads");
    }
}
