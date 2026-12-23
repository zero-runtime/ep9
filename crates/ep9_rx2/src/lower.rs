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

use crate::frame::{FALSE_FACT, MATCH, NO_MATCH, RETRY, ROOM_ENTRIES};
use crate::masm::{Ask, Cond, Masm, Text};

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

/// A piece after the code, for a way that is seldom taken.
enum Cold {
    /// A jump back with a condition: (the piece, the step).
    Back(Label, Label),
    /// No room on the stack: (the piece, where the code goes on).
    Grow(Label, Label),
}

struct Lower<'a, M> {
    m: M,
    ops: &'a Ops,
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
    checks: usize,
}

/// The machine code of `ops` with the new backend `m`, and the number of checks that it has for
/// reads that the facts do not prove.
pub(crate) fn lower<M: Masm>(mut m: M, ops: &Ops) -> Result<(Text, usize), Refusal> {
    let facts = facts(ops)?;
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
    let words = ops
        .steps
        .iter()
        .any(|s| matches!(s.op, Op::NotInClass(Set::Word | Set::NotWord)));
    m.prologue(words);
    let mut l = Lower {
        m,
        ops,
        labels,
        i: 0,
        now: Fact::NONE,
        room: 0,
        backtrack,
        backtrack_poll,
        retry,
        false_fact,
        cold: Vec::new(),
        tables: Vec::new(),
        checks: 0,
    };
    for (i, fact) in facts.iter().enumerate() {
        let Some(fact) = *fact else { continue };
        if let Some(label) = l.labels[i] {
            l.m.bind(label);
            l.room = 0;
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
            }
        }
        self.m.bind(self.backtrack);
        self.pop_code();
        self.m.bind(self.backtrack_poll);
        self.poll();
        self.m.pop_code();
        self.m.bind(self.retry);
        self.m.exit(RETRY);
        if let Some(false_fact) = self.false_fact {
            self.m.bind(false_fact);
            self.m.exit(FALSE_FACT);
        }
        let (m, epilogue) = self.m.finish().ok_or(Refusal::Program)?;
        if m.offset() > MAX_CODE || self.tables.len() * 128 > MAX_CODE {
            return Err(Refusal::TooLarge);
        }
        let text = m.into_text(epilogue, &self.tables);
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
        self.m.tick();
        self.m.jump_if(Cond::Eq, self.backtrack_poll);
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
                self.room = 0;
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
            Op::Load1(_) | Op::Load2(_) | Op::Load4(_) | Op::LoadChecked { .. } => {
                self.load_or(step.op, to)?;
            }
            Op::SkipLoad(k) => self.load_or(self.ops.skip_load(k), to)?,
            Op::LoadUnchecked { units, cp } => self.load(units, cp.into())?,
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
                self.ask(Ask::BackRef { r, case, backward })?;
                self.branch(Cond::Eq, to);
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

    fn scan(&mut self, k: u32) -> Option<()> {
        let s = *self.ops.scans.get(k as usize)?;
        if !Self::covered(1, s.cp, s.by, s.bounds) {
            return None;
        }
        let head = self.m.new_label();
        self.m.bind(head);
        self.m.compare_place(s.bounds);
        self.branch(Cond::Hs, s.miss);
        self.m.load(1, s.cp);
        self.jump_until(&s.until, s.hit);
        self.m.advance(s.by);
        if can_scan(s.cp, s.by, s.bounds) {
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
        self.m.bind(head);
        self.m.compare_place(m.table_cp);
        self.m.jump_if(Cond::Hs, found);
        self.m.load(1, m.table_cp);
        self.m.jump_table(table, true, found);
        self.m.advance(m.table_by);
        if can_scan(m.table_cp, m.table_by, m.table_cp) {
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
        self.back(head);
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
