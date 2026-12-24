//! The fused form of a hot program (ep9 only): what the interpreter runs once a program has run
//! some times ([`hot_after`]). The steps of [`Ops`] are small, and most of the time of a run goes
//! into the way from one step to the next. Here one step does the work of many, and each step jumps
//! to the next one itself ([`run`]):
//!
//! ```text
//! steps (decode.rs)                          fused
//! load unit, end -> A                        Switch: load unit, end -> A
//!   above 7f -> B | is '$' -> C                      ways[table[unit]] is the next step
//!   in table -> C | go to A | B: ..
//! push position | r0 = position              Block: two pushes, one register, position + 1
//!   | advance 1 | push D | go to E                  then E
//! load 4 units, end -> A                     Tests: load 4 units, end -> A
//!   after an AND is x -> B | is y -> C               the tests in one tight loop, else D
//! \w* : load unit | test | advance, back     ClassLoop: all turns in one step
//! .*x : at the start? | back 1 | load 1, test  BackOff: all turns back in one step
//! scan | load 2, test | advance, back        Seek: the whole search in one step
//! ```
//!
//! | Rule | Why it is the same |
//! |------|-----|
//! | A chain of tests of one unit has one end for each unit. [`Build::chain`] walks the chain with sets of units, so the table is what the tests say. | A test changes nothing, and a second load of the same place loads the same unit. |
//! | In two-byte code a table is for the units up to ff. The others go to the first test that does not say the same for all of them ([`jumps_above`]). | |
//! | A block runs its steps on symbols (the position + k, a number, a register + k) and keeps the last value of each register. | No step in a block jumps on a value or reads the subject. |
//! | The pushes stay, in their order. | The stack overflows at the same place, and a backtrack finds the same entries. |
//! | Each ring of steps has a way with a tick ([`Build::ticks`]), and so has a backtrack. | So each loop polls. |
//! | Any other step is taken over as it is. | |
//!
//! The last thing is the order: a step stands in front of the one that it goes on to
//! ([`Build::order`]), so that most of the ways are "the next step", which needs no load.
//!
//! A program that is too large for the 16-bit names stays in the steps of [`Ops`].

mod run;
#[cfg(test)]
mod tests;

use super::decode::{Op, Ops, Scan, Until};
use super::{Char, Limits, Outcome, StandardCharacterSet};
use crate::regex::Subject;
use run::{Kind, List, Step, Way};

/// The execs after which a program of `steps` steps is worth the fused form: then about as much time
/// went into the execs as the form takes to make.
pub(crate) const fn hot_after(steps: usize) -> u32 {
    if cfg!(test) {
        return 2;
    }
    32 + (steps / 3) as u32
}

/// The units that a search went over that count as one exec.
pub(crate) const UNITS_PER_EXEC: usize = 256;

/// The execs that a poll counts as: there are [`super::POLL_INTERVAL`] steps back before it.
pub(crate) const EXECS_PER_POLL: u32 = 16;

/// Whether a hot program is better with the fused form. One with so few steps and no loop over units has
/// nothing to join, and the start of a run of the other form takes some nanoseconds more.
pub(crate) fn pays(ops: &Ops) -> bool {
    const FEW: usize = 12;
    ops.steps.len() > FEW || !ops.scans.is_empty() || !ops.skips.is_empty()
}

/// The most tables of a program (256 bytes each).
const MAX_TABLES: usize = 48;

/// The most steps that one chain of tests may look at.
const MAX_CHAIN: usize = 200;

/// The most tests in a row of one step.
const MAX_TESTS: usize = 32;

/// The most pushes of a block.
const MAX_PUSHES: usize = 24;

/// The name of a fused step: its index.
type Name = u16;

/// In the table of a loop: this unit is one more turn.
const STAY: u8 = u8::MAX;

/// No step.
const NO_NAME: Name = Name::MAX;

/// A value that a block makes: the source + `k`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Number,
    /// The position at the start of the block.
    Position,
    /// A register at the start of the block.
    Register(u16),
    /// The height of the stack at the start of the block.
    Height,
    /// A number that names a step.
    Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Value {
    from: Source,
    k: i32,
}

/// One push or one write of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Effect {
    k: i32,
    /// All bits set for [`Source::Position`], none for a number.
    mask: i32,
    /// The register to write.
    r: u16,
    from: Source,
}

/// Jumps if `(unit & mask) - minus <= limit`: the word is in a range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Test {
    mask: u32,
    minus: u32,
    limit: u32,
    to: Name,
}

impl Effect {
    /// The value, if it is a number or a position.
    #[inline(always)]
    fn simple(&self, current: i32) -> i32 {
        (current & self.mask).wrapping_add(self.k)
    }
}

impl Test {
    /// The test that jumps for all other words: what is not in a range is in the range from its end
    /// up to its start. The range is not all words.
    fn inverse(self) -> Test {
        let past = self.limit + 1;
        Test {
            minus: self.minus.wrapping_add(past),
            limit: u32::MAX - past,
            ..self
        }
    }

    #[inline(always)]
    fn passes(&self, unit: u32) -> bool {
        (unit & self.mask).wrapping_sub(self.minus) <= self.limit
    }
}

/// The second look at a hit of a scan with a stride: `N` units at the position + `a`, which the
/// place `b` says are there. If they are in the range `fails`, the scan goes on `by` units later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Check {
    fails: Test,
    a: i16,
    b: i16,
    by: i32,
}

/// The fused form of a program for one form of subjects.
#[derive(Debug)]
struct Fused<C: Char> {
    steps: Vec<Step<C>>,
    /// The class of each unit: a number from 0 on, or [`STAY`]. The steps share them.
    tables: Vec<[u8; 256]>,
    /// The way of each class of a step, and of each word that a scan looks for.
    ways: Vec<Name>,
    tests: Vec<Test>,
    effects: Vec<Effect>,
    checks: Vec<Check>,
}

/// A set of Latin-1 units.
type Set = [u64; 4];

const NO_UNIT: Set = [0; 4];

fn and(a: Set, b: Set) -> Set {
    std::array::from_fn(|i| a[i] & b[i])
}

fn without(a: Set, b: Set) -> Set {
    std::array::from_fn(|i| a[i] & !b[i])
}

const fn set_of(set: StandardCharacterSet) -> Set {
    let mut out = NO_UNIT;
    let mut c = 0;
    while c < 256 {
        if in_class(c as u32, set) {
            out[c / 64] |= 1 << (c % 64);
        }
        c += 1;
    }
    out
}

/// `check_special_class_ranges::<u8>`, for a table that is made at compile time (a test compares).
const fn in_class(c: u32, set: StandardCharacterSet) -> bool {
    use StandardCharacterSet as S;
    let word = matches!(c, 0x30..=0x39 | 0x41..=0x5a | 0x5f | 0x61..=0x7a);
    let digit = matches!(c, 0x30..=0x39);
    let line = matches!(c, 0x0a | 0x0d);
    match set {
        S::Whitespace => matches!(c, 0x20 | 0x09..=0x0d | 0xa0),
        S::NotWhitespace => !matches!(c, 0x20 | 0x09..=0x0d | 0xa0),
        S::Word => word,
        S::NotWord => !word,
        S::Digit => digit,
        S::NotDigit => !digit,
        S::LineTerminator => line,
        S::NotLineTerminator => !line,
        S::Everything => true,
    }
}

fn class(set: StandardCharacterSet) -> Set {
    use StandardCharacterSet as S;
    macro_rules! table {
        ($($s:ident)*) => { match set { $(S::$s => { const T: Set = set_of(S::$s); T })* } };
    }
    table!(Whitespace NotWhitespace Word NotWord Digit NotDigit LineTerminator NotLineTerminator Everything)
}

/// The units `from..=last` below 256.
fn range(from: u32, last: u32) -> Set {
    let mut out = NO_UNIT;
    if from > last {
        return out;
    }
    for (i, word) in out.iter_mut().enumerate() {
        let low = i as u32 * 64;
        if from <= low + 63 && low <= last {
            let a = from.max(low) - low;
            let b = last.min(low + 63) - low;
            *word = (u64::MAX >> (63 - (b - a))) << a;
        }
    }
    out
}

fn where_(has: impl Fn(u32) -> bool) -> Set {
    let mut out = NO_UNIT;
    for (i, word) in out.iter_mut().enumerate() {
        for b in 0..64 {
            *word |= u64::from(has(i as u32 * 64 + b)) << b;
        }
    }
    out
}

/// The units with which the test `op` of a loaded Latin-1 unit jumps; `None`: not such a test.
fn jumps(ops: &Ops, op: Op) -> Option<Set> {
    let all = [u64::MAX; 4];
    let is = |c: u32| range(c, c.min(255));
    // The units that the mask makes `chars`: any of the bits that it takes away can be set.
    let masked = |chars: u32, mask: u32| {
        let (free, mut more) = (!mask & 0xff, 0);
        let mut out = NO_UNIT;
        if chars & !mask != 0 || chars > 0xff {
            return out;
        }
        loop {
            let c = (chars | more) as usize;
            out[c / 64] |= 1 << (c % 64);
            // The next set of free bits.
            more = more.wrapping_sub(free) & free;
            if more == 0 {
                return out;
            }
        }
    };
    Some(match op {
        Op::Is(c) => is(c),
        Op::IsNot(c) => without(all, is(c)),
        Op::IsAfterAnd { chars, mask } => masked(chars, mask),
        Op::IsNotAfterAnd { chars, mask } => without(all, masked(chars, mask)),
        Op::IsNotAfterMinusAnd { c, minus, mask } => {
            where_(|x| x.wrapping_sub(u32::from(minus)) & u32::from(mask) != u32::from(c))
        }
        Op::InRange { from, last } => range(from.into(), last.into()),
        Op::NotInRange { from, last } => without(all, range(from.into(), last.into())),
        Op::Less(limit) => match limit.checked_sub(1) {
            Some(last) => range(0, last.into()),
            None => NO_UNIT,
        },
        Op::Greater(limit) => range(u32::from(limit) + 1, 255),
        Op::InTable(t) => {
            let (lo, hi) = ops.tables[t as usize];
            [lo, hi, lo, hi]
        }
        Op::NotInClass(set) => without(all, class(set)),
        _ => return None,
    })
}

/// What the test `op` says for a unit above ff, if it says the same for all of them.
fn jumps_above(op: Op) -> Option<bool> {
    use StandardCharacterSet as S;
    // The high byte of such a unit is not 0, and it stays in the word.
    let high = |chars: u32, mask: u32| chars < 256 && mask & 0xff00 == 0xff00;
    match op {
        Op::Is(c) if c < 256 => Some(false),
        Op::IsNot(c) if c < 256 => Some(true),
        Op::IsAfterAnd { chars, mask } if high(chars, mask) => Some(false),
        Op::IsNotAfterAnd { chars, mask } if high(chars, mask) => Some(true),
        Op::InRange { last, .. } if last < 256 => Some(false),
        Op::NotInRange { last, .. } if last < 256 => Some(true),
        Op::Less(limit) if limit <= 256 => Some(false),
        Op::Greater(limit) if limit < 256 => Some(true),
        Op::NotInClass(S::Digit | S::Word) => Some(true),
        Op::NotInClass(S::NotDigit | S::NotWord) => Some(false),
        _ => None,
    }
}

/// The test `op` in the one form that [`Kind::Tests`] has.
fn test_of(op: Op) -> Option<Test> {
    let all = u32::MAX;
    let test = |mask, minus, limit, yes| {
        let test = Test {
            mask,
            minus,
            limit,
            to: 0,
        };
        if yes { test } else { test.inverse() }
    };
    Some(match op {
        Op::Is(c) => test(all, c, 0, true),
        Op::IsNot(c) => test(all, c, 0, false),
        Op::IsAfterAnd { chars, mask } => test(mask, chars, 0, true),
        Op::IsNotAfterAnd { chars, mask } => test(mask, chars, 0, false),
        Op::InRange { from, last } if from <= last => {
            test(all, from.into(), u32::from(last - from), true)
        }
        Op::NotInRange { from, last } if from <= last => {
            test(all, from.into(), u32::from(last - from), false)
        }
        Op::Less(limit) if limit > 0 => test(all, 0, u32::from(limit) - 1, true),
        Op::Greater(limit) => test(all, 0, limit.into(), false),
        Op::NotInClass(StandardCharacterSet::Digit) => test(all, 0x30, 9, false),
        Op::NotInClass(StandardCharacterSet::NotDigit) => test(all, 0x30, 9, true),
        _ => return None,
    })
}

/// The units, the place and the bounds check of a load; `None` for the bounds of one that is known
/// to fit.
fn load_of(op: Op) -> Option<(u8, i16, Option<i32>)> {
    let last = |cp: i16, units: i32| Some(i32::from(cp) + units - 1);
    Some(match op {
        Op::Load1(cp) => (1, cp, last(cp, 1)),
        Op::Load2(cp) => (2, cp, last(cp, 2)),
        Op::Load4(cp) => (4, cp, last(cp, 4)),
        Op::LoadChecked { units, cp, bounds } => (units, cp, Some(bounds)),
        Op::LoadUnchecked { units, cp } => (units, cp, None),
        _ => return None,
    })
}

/// The units that end a scan.
fn until_set(until: &Until) -> Set {
    match until {
        Until::Char(c) => range(*c, *c),
        Until::CharAnd(c, mask) => where_(|x| x & mask == *c),
        Until::Chars(a, b) => where_(|x| x == *a || x == *b),
        Until::InTable(table) => where_(|x| super::check_bit_in_table(x, table)),
        Until::GreaterOrNotInTable(limit, table) => {
            where_(|x| x > *limit || !super::check_bit_in_table(x, table))
        }
    }
}

/// The fused form of a program, for the form of subjects that the program is for.
#[derive(Debug)]
pub struct Hot(Form);

#[derive(Debug)]
enum Form {
    One(Fused<u8>),
    Two(Fused<u16>),
}

impl Hot {
    /// The fused form of `ops`; `None` for a program that does not get it.
    #[cold]
    #[inline(never)]
    #[must_use]
    pub fn of(ops: &Ops) -> Option<Hot> {
        let form = if ops.one_byte {
            Form::One(Fused::of(ops)?)
        } else {
            Form::Two(Fused::of(ops)?)
        };
        Some(Hot(form))
    }

    /// Runs it in place of the interpreter on `ops`, the steps that it is made of: the same outcome
    /// and the same registers. `stack` is memory for the run, kept from one exec to the next.
    ///
    /// # Panics
    ///
    /// If `subject` has the other form, or `start` is not in it.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub fn run(
        &self,
        ops: &Ops,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        stack: &mut Vec<i32>,
        limits: Limits,
        poll: &mut dyn FnMut() -> bool,
    ) -> Outcome {
        match (&self.0, subject) {
            (Form::One(code), Subject::Latin1(units)) => {
                run::run(code, ops, units, start, registers, stack, limits, poll)
            }
            (Form::Two(code), Subject::Utf16(units)) => {
                run::run(code, ops, units, start, registers, stack, limits, poll)
            }
            _ => panic!("the code is for the other form of subjects"),
        }
    }
}

/// The program does not get this form.
struct TooLarge;

struct Build<'a, C: Char> {
    ops: &'a Ops,
    out: Fused<C>,
    /// The fused step that starts at a step of `ops`, if there is one.
    made: Vec<Name>,
    /// Those that are still to make.
    open: Vec<(u32, Name)>,
    /// The steps that end the run or go back, after a block.
    ends: Vec<Name>,
    memory: Memory,
}

/// Lists that are used again and again.
#[derive(Default)]
struct Memory {
    pushes: Vec<Value>,
    writes: Vec<(u16, Value)>,
    /// The ways of [`Build::chain`] that are still to walk, and the ends.
    walk: Vec<(u32, Set)>,
    ends: Vec<(u32, Set)>,
}

/// What [`Build::chain`] finds.
struct Chain {
    /// The number of the table.
    table: u32,
    /// The ways of its classes: where they start, and how many they are.
    from: u32,
    count: u32,
    /// Whether a unit stays in the loop.
    stays: bool,
    /// The step for the units above ff (two-byte code only); [`NO_NAME`]: they stay too.
    above: Name,
    /// The step `above` is a test that does not say the same for all of them.
    mixed: bool,
}

impl Chain {
    /// The step `one` with this table.
    fn put<C: Char>(&self, one: Step<C>) -> Step<C> {
        Step {
            x: self.table,
            y: self.from,
            z: self.count,
            next: self.above,
            ..one
        }
    }
}

impl<C: Char> Fused<C> {
    fn of(ops: &Ops) -> Option<Fused<C>> {
        debug_assert_eq!(ops.one_byte, C::ONE_BYTE);
        let count = ops.steps.len();
        let mut b = Build {
            ops,
            out: Fused {
                steps: Vec::with_capacity(count / 2 + 8),
                tables: Vec::new(),
                ways: Vec::new(),
                tests: Vec::with_capacity(count / 8),
                effects: Vec::with_capacity(count / 4),
                checks: Vec::new(),
            },
            made: vec![NO_NAME; count],
            open: Vec::with_capacity(32),
            ends: Vec::new(),
            memory: Memory::default(),
        };
        let first = b.name(0).ok()?;
        debug_assert_eq!(first, 0, "a run starts at the step 0");
        while let Some((at, name)) = b.open.pop() {
            let step = b.make(at).ok()?;
            b.out.steps[usize::from(name)] = step;
        }
        b.seeks();
        b.back_offs();
        b.ticks().ok()?;
        b.order().ok()?;
        let mut out = b.out;
        for step in &mut out.steps {
            step.run = run::of(step);
            if step.kind.has_table() {
                // Most tables have two ways: a step has them at hand, with no load that waits for the unit.
                let ways = &out.ways[step.y as usize..][..step.z as usize];
                let way = |i| ways.get(i).map_or(0, |&way| u32::from(way));
                step.z = way(0) | way(1) << 16;
            }
        }
        // They stay as long as the pattern.
        out.steps.shrink_to_fit();
        out.tables.shrink_to_fit();
        out.ways.shrink_to_fit();
        out.tests.shrink_to_fit();
        out.effects.shrink_to_fit();
        out.checks.shrink_to_fit();
        Some(out)
    }
}

impl<C: Char> Build<'_, C> {
    /// The step that a jump to `to` ends at, over plain jumps.
    fn end_of(&self, mut to: u32) -> u32 {
        for _ in 0..16 {
            match self.ops.steps[to as usize].op {
                Op::GoTo => to = self.ops.steps[to as usize].to,
                _ => break,
            }
        }
        to
    }

    /// The name of the fused step that starts at the step `to`.
    fn name(&mut self, to: u32) -> Result<Name, TooLarge> {
        let to = self.end_of(to);
        if self.made[to as usize] == NO_NAME {
            // Filled in later.
            let name = self.push(Step::new(Kind::Broken))?;
            self.made[to as usize] = name;
            self.open.push((to, name));
        }
        Ok(self.made[to as usize])
    }

    /// A step that no step of `ops` stands for.
    fn push(&mut self, step: Step<C>) -> Result<Name, TooLarge> {
        let name = self.out.steps.len();
        if name >= usize::from(NO_NAME) {
            return Err(TooLarge);
        }
        self.out.steps.push(step);
        Ok(name as Name)
    }

    fn make(&mut self, i: u32) -> Result<Step<C>, TooLarge> {
        let step = self.ops.steps[i as usize];
        if let Some((units, cp, bounds)) = load_of(step.op) {
            return self.load(i, (units, cp, bounds), None);
        }
        // The steps with a jump and a next step.
        let both = |b: &mut Self, s: Step<C>| {
            Ok(Step {
                to: b.name(step.to)?,
                next: b.name(i + 1)?,
                ..s
            })
        };
        let register = |r: u16, v: i32, kind| Step {
            x: r.into(),
            y: v as u32,
            ..Step::new(kind)
        };
        let place = |cp: i16, kind| Step {
            a: cp,
            ..Step::new(kind)
        };
        let only_next = |b: &mut Self, s: Step<C>| {
            let next = b.name(i + 1)?;
            Ok(Step { next, ..s })
        };
        match step.op {
            Op::SkipLoad(k) => {
                let load = load_of(self.ops.skip_load(k)).expect("a load");
                self.load(i, load, Some(k))
            }
            Op::Backtrack => Ok(Step::new(Kind::Backtrack)),
            Op::FixedLengthLoop => both(self, Step::new(Kind::FixedLengthLoop)),
            Op::PopPosition => only_next(self, Step::new(Kind::PopPosition)),
            Op::PopRegister(r) => only_next(self, register(r, 0, Kind::PopRegister)),
            Op::RegisterToPosition(r) => only_next(self, register(r, 0, Kind::RegisterToPosition)),
            Op::RegisterToStack(r) => only_next(self, register(r, 0, Kind::RegisterToStack)),
            Op::RegisterLess { r, v } => both(self, register(r, v, Kind::RegisterLess)),
            Op::RegisterNotLess { r, v } => both(self, register(r, v, Kind::RegisterNotLess)),
            Op::RegisterIsPosition(r) => both(self, register(r, 0, Kind::RegisterIsPosition)),
            Op::NotBackRef { .. } => both(
                self,
                Step {
                    x: i,
                    ..Step::new(Kind::NotBackRef)
                },
            ),
            Op::AtStart(cp) => both(self, place(cp, Kind::AtStart)),
            Op::NotAtStart(cp) => both(self, place(cp, Kind::NotAtStart)),
            Op::Outside(cp) => both(self, place(cp, Kind::Outside)),
            Op::PositionFromEnd(by) => only_next(self, place(by, Kind::PositionFromEnd)),
            Op::ToEnd(cp) => {
                let to = self.name(step.to)?;
                Ok(Step {
                    to,
                    ..place(cp, Kind::ToEnd)
                })
            }
            Op::SkipBack(k) => {
                let to = self.name(step.to)?;
                Ok(Step {
                    x: k,
                    to,
                    ..Step::new(Kind::SkipBack)
                })
            }
            Op::Scan(k) => self.scan(i, k),
            Op::Masked(k) => {
                let m = self.ops.masked[k as usize];
                self.masked(k, m.hits.map(|h| h.2).as_slice(), m.miss, Kind::Masked)
            }
            Op::Masked3(k) => {
                let m = self.ops.masked3[k as usize];
                self.masked(k, m.hits.map(|h| h.2).as_slice(), m.miss, Kind::Masked3)
            }
            op if test_of(op).is_some() => {
                let (x, z, next) = self.tests(i, None)?;
                Ok(Step {
                    x,
                    z,
                    next,
                    ..Step::new(Kind::Tests)
                })
            }
            Op::InTable(t) => both(
                self,
                Step {
                    x: t,
                    ..Step::new(Kind::InTable)
                },
            ),
            Op::NotInClass(_) | Op::IsNotAfterMinusAnd { .. } => both(
                self,
                Step {
                    x: i,
                    ..Step::new(Kind::OtherTest)
                },
            ),
            // An empty range: no pattern is known that has one.
            Op::InRange { .. } | Op::NotInRange { .. } | Op::Less(_) => Err(TooLarge),
            _ => self.block(i),
        }
    }

    fn masked(&mut self, k: u32, hits: &[u32], miss: u32, kind: Kind) -> Result<Step<C>, TooLarge> {
        let hits = hits.iter().map(|&to| self.name(to));
        let hits = hits.collect::<Result<Vec<Name>, TooLarge>>()?;
        let (y, z) = (self.out.ways.len() as u32, hits.len() as u32);
        self.out.ways.extend(hits);
        Ok(Step {
            x: k,
            y,
            z,
            next: self.name(miss)?,
            ..Step::new(kind)
        })
    }

    /// The scan `k` of [`Ops::scans`], which is the step `at`.
    fn scan(&mut self, at: u32, k: u32) -> Result<Step<C>, TooLarge> {
        let scan = &self.ops.scans[k as usize];
        let &Scan {
            hit,
            miss,
            cp,
            by,
            bounds,
            ..
        } = scan;
        let scan_step = |b: &mut Self| {
            Ok(Step {
                x: k,
                to: b.name(miss)?,
                next: b.name(hit)?,
                ..Step::new(Kind::Scan)
            })
        };
        // In two-byte code a bit table looks at the low 7 bits of a unit, so 256 entries are enough
        // to find a hit, but not for the tests after it.
        let low_bits = !C::ONE_BYTE && matches!(scan.until, Until::InTable(_));
        let (Ok(a), Ok(b), Ok(stride), Ok(index)) = (
            i16::try_from(cp),
            i16::try_from(bounds),
            Name::try_from(by),
            Name::try_from(k),
        ) else {
            return scan_step(self);
        };
        if self.out.tables.len() >= MAX_TABLES
            || !(0 <= a && a <= b)
            || stride == 0
            || (stride > 1 && !C::ONE_BYTE && !low_bits)
        {
            return scan_step(self);
        }
        let hits = until_set(&scan.until);
        let chain = if stride > 1 && low_bits {
            let hit = self.name(hit)?;
            self.classes(&[(hit.into(), hits)])
        } else {
            // The tests after a hit are part of the scan, and so is the step back after some of them.
            match self.chain((hit, hits), a, bounds, (stride == 1).then_some(at))? {
                Some(chain) => chain,
                None => return scan_step(self),
            }
        };
        // The first load after the end does not find its unit.
        let miss = self.end_of(miss);
        let miss = match load_of(self.ops.steps[miss as usize].op) {
            Some((_, _, Some(b))) if b >= bounds => self.ops.steps[miss as usize].to,
            _ => miss,
        };
        let to = self.name(miss)?;
        let (kind, other) = match stride {
            1 => (Kind::ScanLoop, index),
            _ => (Kind::StrideLoop, stride),
        };
        Ok(chain.put(Step {
            a,
            b,
            to,
            other,
            ..Step::new(kind)
        }))
    }

    /// The load at the step `i` with the tests after it. `skip`: it is the head of a loop
    /// ([`Op::SkipLoad`]).
    fn load(
        &mut self,
        i: u32,
        (units, cp, bounds): (u8, i16, Option<i32>),
        skip: Option<u32>,
    ) -> Result<Step<C>, TooLarge> {
        let to = match bounds {
            Some(_) => self.name(self.ops.steps[i as usize].to)?,
            None => 0,
        };
        // The last place from the position on that is in the subject after the load.
        let known = bounds.unwrap_or(i32::from(cp) + i32::from(units) - 1);
        let b = i16::try_from(known).map_err(|_| TooLarge)?;
        let one = Step {
            a: cp,
            b,
            to,
            ..Step::new(Kind::Broken)
        };
        let first = (i + 1, [u64::MAX; 4]);
        let head = skip.map(|_| i);
        if units == 1
            && self.out.tables.len() < MAX_TABLES
            && let Some(chain) = self.chain(first, cp, known, head)?
        {
            if chain.stays
                && let Some(k) = skip
                && let Ok(other) = Name::try_from(k)
            {
                let (mask, above) = self.leaves(&chain, k);
                return Ok(chain.put(Step {
                    a: mask as i16,
                    b: above as i16,
                    other,
                    kind: Kind::ClassLoop,
                    ..one
                }));
            }
            if chain.stays {
                return Err(TooLarge);
            }
            let kind = if b == cp {
                Kind::Switch
            } else {
                Kind::SwitchChecked
            };
            return self.after_skip(skip, chain.put(Step { kind, ..one }));
        }
        let (from, n, next) = self.tests(i + 1, Some((units, cp)))?;
        let step = if n == 1 {
            // The step holds its only test.
            let test = self.out.tests.pop().expect("one test");
            Step {
                x: test.mask,
                y: test.minus,
                z: test.limit,
                next,
                other: test.to,
                kind: match units {
                    1 => Kind::LoadTest1,
                    2 => Kind::LoadTest2,
                    _ => Kind::LoadTest4,
                },
                ..one
            }
        } else {
            Step {
                x: from,
                z: n,
                next,
                kind: match units {
                    1 => Kind::LoadTests1,
                    2 => Kind::LoadTests2,
                    _ => Kind::LoadTests4,
                },
                ..one
            }
        };
        self.after_skip(skip, step)
    }

    /// The units above ff that leave the loop `k` with the table `chain`: those that are `.1` after an
    /// AND with `.0`, as in [`crate::simd::scan::UnitSet`].
    fn leaves(&self, chain: &Chain, k: u32) -> (u16, u16) {
        const ALL: (u16, u16) = (0, 0);
        const NONE: (u16, u16) = (0, 1);
        if chain.above == NO_NAME {
            return NONE;
        }
        // `.` stops at the two line separators only: the sets of the skip know that most of them stay.
        if chain.mixed
            && let Some(sets) = self.ops.skips[k as usize].now(self.ops)
        {
            debug_assert_eq!((sets.bounds, sets.first.0), (0, 0));
            return (sets.first.1.above_mask, sets.first.1.above);
        }
        ALL
    }

    /// The load `load` with a step of its own for the skip in front of it, if there is one.
    fn after_skip(&mut self, skip: Option<u32>, load: Step<C>) -> Result<Step<C>, TooLarge> {
        let Some(k) = skip else { return Ok(load) };
        let next = self.push(load)?;
        Ok(Step {
            x: k,
            next,
            ..Step::new(Kind::Skip)
        })
    }

    /// The table that gives the units of each set its class, and the ways of the classes: the class
    /// `i` goes to the step with the name `ends[i].0`. A unit in no set stays.
    fn classes(&mut self, ends: &[(u32, Set)]) -> Chain {
        let mut table = [STAY; 256];
        for (class, (_, units)) in ends.iter().enumerate() {
            for (word, low) in units.iter().zip([0, 64, 128, 192]) {
                let mut bits = *word;
                while bits != 0 {
                    table[low + bits.trailing_zeros() as usize] = class as u8;
                    bits &= bits - 1;
                }
            }
        }
        let from = self.out.ways.len() as u32;
        self.out.ways.extend(ends.iter().map(|end| end.0 as Name));
        let tables = &mut self.out.tables;
        let at = tables.iter().position(|t| *t == table);
        Chain {
            table: at.unwrap_or_else(|| {
                tables.push(table);
                tables.len() - 1
            }) as u32,
            from,
            count: ends.len() as u32,
            stays: false,
            above: NO_NAME,
            mixed: false,
        }
    }

    /// The table for the units of `first`, which are loaded from the position + `cp`, at the step
    /// `first.0`: the step that each unit leads to. `known`: the places up to it are in the subject.
    /// `head`: the load, or the scan, is the head of this loop, so that some units may stay in it.
    /// `None`: a table is of no use.
    fn chain(
        &mut self,
        first: (u32, Set),
        cp: i16,
        known: i32,
        head: Option<u32>,
    ) -> Result<Option<Chain>, TooLarge> {
        let mut memory = std::mem::take(&mut self.memory);
        let chain = self.chain_with(&mut memory, first, cp, known, head);
        self.memory = memory;
        chain
    }

    fn chain_with(
        &mut self,
        Memory { walk, ends, .. }: &mut Memory,
        first: (u32, Set),
        cp: i16,
        known: i32,
        head: Option<u32>,
    ) -> Result<Option<Chain>, TooLarge> {
        walk.clear();
        walk.push(first);
        ends.clear();
        let (mut left, mut tests, mut simple) = (MAX_CHAIN, 0, true);
        while let Some((at, units)) = walk.pop() {
            if units == NO_UNIT {
                continue;
            }
            if left == 0 {
                return Ok(None);
            }
            left -= 1;
            let step = self.ops.steps[at as usize];
            if let Some(yes) = jumps(self.ops, step.op) {
                tests += 1;
                simple &= test_of(step.op).is_some();
                walk.push((at + 1, without(units, yes)));
                walk.push((step.to, and(units, yes)));
                continue;
            }
            match step.op {
                Op::GoTo => walk.push((step.to, units)),
                // The same unit once more.
                Op::Load1(p) | Op::LoadUnchecked { units: 1, cp: p } if p == cp => {
                    walk.push((at + 1, units));
                }
                Op::Outside(p) if 0 <= p && i32::from(p) <= known => walk.push((at + 1, units)),
                _ => match ends.iter_mut().find(|e| e.0 == at) {
                    Some(end) => end.1 = std::array::from_fn(|i| end.1[i] | units[i]),
                    None => ends.push((at, units)),
                },
            }
        }
        // A scan has its own place and bounds, and a class loop looks at the unit at the position only.
        let of_load = first.1 == [u64::MAX; 4];
        let stay = |b: &Self, at: u32| {
            let step = b.ops.steps[at as usize];
            (!of_load || (cp, known) == (0, 0))
                && step.op == Op::AdvanceGoTo(1)
                && Some(step.to) == head
        };
        let count = ends.len();
        ends.retain(|&(at, _)| !stay(self, at));
        let stays = ends.len() < count;
        // One test needs no table, and neither do tests that are only for units above ff.
        if (of_load && !stays && ((tests < 2 && simple) || count < 2)) || ends.len() >= STAY.into()
        {
            return Ok(None);
        }
        // The way of most of the units from the blank on that ASCII has is the class 0: it gets the
        // place after this step. A way that gives up is never the likely one.
        let likely = |b: &Self, &(at, units): &(u32, Set)| {
            let printable = [0xffff_ffff_0000_0000, u64::MAX >> 1, 0, 0];
            let count: u32 = and(units, printable).map(u64::count_ones).iter().sum();
            let gives_up = matches!(b.ops.steps[at as usize].op, Op::Backtrack | Op::Fail);
            if gives_up { 0 } else { 1 + count }
        };
        if let Some(best) = (0..ends.len()).max_by_key(|&i| likely(self, &ends[i])) {
            ends.swap(0, best);
        }
        for end in ends.iter_mut() {
            end.0 = self.name(end.0)?.into();
        }
        let mut chain = self.classes(ends);
        chain.stays = stays;
        if !C::ONE_BYTE {
            let at = self.above(first.0, cp, known);
            // With no turn for the units up to ff there is no loop where a unit could stay.
            if !(stays && stay(self, at)) {
                chain.above = self.name(at)?;
                chain.mixed = jumps(self.ops, self.ops.steps[at as usize].op).is_some();
            }
        }
        Ok(Some(chain))
    }

    /// The step up to which the tests from `at` on say the same for all units above ff.
    fn above(&self, mut at: u32, cp: i16, known: i32) -> u32 {
        for _ in 0..MAX_CHAIN {
            let step = self.ops.steps[at as usize];
            at = match step.op {
                Op::GoTo => step.to,
                Op::Load1(p) | Op::LoadUnchecked { units: 1, cp: p } if p == cp => at + 1,
                Op::Outside(p) if 0 <= p && i32::from(p) <= known => at + 1,
                op => match jumps_above(op) {
                    Some(true) => step.to,
                    Some(false) => at + 1,
                    None => break,
                },
            };
        }
        at
    }

    /// The tests from the step `at` on, and where they go if no one jumps. `loaded`: the units and
    /// the place of the load before them.
    fn tests(
        &mut self,
        mut at: u32,
        loaded: Option<(u8, i16)>,
    ) -> Result<(u32, u32, Name), TooLarge> {
        let from = self.out.tests.len();
        for _ in 0..MAX_CHAIN {
            let step = self.ops.steps[at as usize];
            match step.op {
                Op::GoTo => at = step.to,
                Op::LoadUnchecked { units, cp } if loaded == Some((units, cp)) => at += 1,
                op => match test_of(op) {
                    Some(test) if self.out.tests.len() < from + MAX_TESTS => {
                        let to = self.name(step.to)?;
                        self.out.tests.push(Test { to, ..test });
                        at += 1;
                    }
                    _ => break,
                },
            }
        }
        let n = self.out.tests.len() - from;
        Ok((from as u32, n as u32, self.name(at)?))
    }

    /// The steps from `i` on that only push, write registers and move the position.
    fn block(&mut self, i: u32) -> Result<Step<C>, TooLarge> {
        let mut memory = std::mem::take(&mut self.memory);
        let block = self.block_with(&mut memory, i);
        self.memory = memory;
        block
    }

    fn block_with(
        &mut self,
        Memory { pushes, writes, .. }: &mut Memory,
        i: u32,
    ) -> Result<Step<C>, TooLarge> {
        pushes.clear();
        writes.clear();
        let mut at = i;
        let mut by = 0i32;
        let number = |k| Value {
            from: Source::Number,
            k,
        };
        let here = |k| Value {
            from: Source::Position,
            k,
        };
        fn write(writes: &mut Vec<(u16, Value)>, r: u16, v: Value) {
            match writes.iter_mut().find(|w| w.0 == r) {
                Some(w) => w.1 = v,
                None => writes.push((r, v)),
            }
        }
        fn read(writes: &[(u16, Value)], r: u16) -> Value {
            let own = writes.iter().find(|w| w.0 == r);
            own.map_or(
                Value {
                    from: Source::Register(r),
                    k: 0,
                },
                |w| w.1,
            )
        }
        let mut end = None;
        for turn in 0.. {
            let step = self.ops.steps[at as usize];
            if pushes.len() >= MAX_PUSHES || writes.len() >= 200 || turn >= 64 {
                break;
            }
            at += 1;
            match step.op {
                Op::PushPosition => pushes.push(here(by)),
                Op::PushBacktrack => pushes.push(Value {
                    from: Source::Step,
                    k: self.name(step.to)?.into(),
                }),
                Op::PushRegister(r) => pushes.push(read(writes, r)),
                Op::PositionToRegister { r, cp } => {
                    write(writes, r, here(by.wrapping_add(cp.into())));
                }
                Op::SetRegister { r, v } => write(writes, r, number(v)),
                Op::ClearRegisters { from, to } if to.saturating_sub(from) < 1000 => {
                    (from..=to).for_each(|r| write(writes, r, number(-1)));
                }
                Op::ClearRegisters { .. } => return Err(TooLarge),
                Op::AdvanceRegister { r, by } => {
                    let v = read(writes, r);
                    let k = v.k.wrapping_add(by.into());
                    write(writes, r, Value { k, ..v });
                }
                Op::StackToRegister(r) => {
                    let height = Value {
                        from: Source::Height,
                        k: pushes.len() as i32,
                    };
                    write(writes, r, height);
                }
                Op::Advance(n) => by += i32::from(n),
                Op::AdvanceGoTo(n) => {
                    by += i32::from(n);
                    at = step.to;
                }
                Op::GoTo => at = step.to,
                Op::Backtrack => {
                    end = Some(Kind::Backtrack);
                    break;
                }
                Op::Succeed => {
                    end = Some(Kind::Succeed);
                    break;
                }
                Op::Fail => {
                    end = Some(Kind::Fail);
                    break;
                }
                _ => {
                    at -= 1;
                    break;
                }
            }
        }
        // Nothing but the end.
        if let (Some(end), 0, 0) = (end, pushes.len(), writes.len()) {
            return Ok(Step::new(end));
        }
        let mask = |v: &Value| if v.from == Source::Position { -1 } else { 0 };
        let simple = |v: &Value| !matches!(v.from, Source::Register(_) | Source::Height);
        let done =
            end == Some(Kind::Succeed) && pushes.is_empty() && writes.iter().all(|w| simple(&w.1));
        // The end of a counted loop: one turn more, and is it the last one?
        let compare = match self.ops.steps.get(at as usize).map(|step| step.op) {
            Some(Op::RegisterLess { r, v }) => Some((r, v, Kind::CountLess)),
            Some(Op::RegisterNotLess { r, v }) => Some((r, v, Kind::CountNotLess)),
            _ => None,
        };
        if let (None, [], &[(r, turns)], Some((same, v, kind))) =
            (end, &pushes[..], &writes[..], compare)
            && r == same
            && turns.from == Source::Register(r)
            && let Ok(a) = i16::try_from(turns.k)
        {
            return Ok(Step {
                x: r.into(),
                y: v as u32,
                z: by as u32,
                a,
                to: self.name(self.ops.steps[at as usize].to)?,
                next: self.name(at + 1)?,
                ..Step::new(kind)
            });
        }
        let next = match end {
            _ if done => 0,
            None => self.name(at)?,
            Some(end) => self.end(end)?,
        };
        // One effect fits in the step.
        let one = |kind, r: u16, v: &Value| Step {
            x: v.k as u32,
            y: by as u32,
            z: mask(v) as u32,
            other: r,
            // The number is a name.
            b: i16::from(v.from == Source::Step),
            next,
            ..Step::new(kind)
        };
        match (&pushes[..], &writes[..]) {
            ([], []) => {
                return Ok(Step {
                    y: by as u32,
                    next,
                    ..Step::new(Kind::Advance)
                });
            }
            _ if done => {}
            ([v], []) if simple(v) => return Ok(one(Kind::Push, 0, v)),
            ([], [(r, v)]) if simple(v) => return Ok(one(Kind::Write, *r, v)),
            _ => {}
        }
        let x = self.out.effects.len() as u32;
        let effect = |r: u16, v: &Value| Effect {
            k: v.k,
            mask: mask(v),
            r,
            from: v.from,
        };
        let effects = &mut self.out.effects;
        effects.extend(pushes.iter().map(|v| effect(0, v)));
        effects.extend(writes.iter().map(|(r, v)| effect(*r, v)));
        let all = pushes.iter().chain(writes.iter().map(|w| &w.1));
        Ok(Step {
            x,
            y: by as u32,
            z: pushes.len() as u32 | (writes.len() as u32) << 16,
            next,
            ..Step::new(if done {
                Kind::WriteAndSucceed
            } else if all.clone().all(simple) {
                Kind::Block
            } else {
                Kind::BlockAny
            })
        })
    }

    /// The one step of the kind `end`, which ends the run or goes back.
    fn end(&mut self, end: Kind) -> Result<Name, TooLarge> {
        let steps = &self.out.steps;
        match self
            .ends
            .iter()
            .find(|&&at| steps[usize::from(at)].kind == end)
        {
            Some(&at) => Ok(at),
            None => {
                let at = self.push(Step::new(end))?;
                self.ends.push(at);
                Ok(at)
            }
        }
    }

    /// Joins a scan with a stride and the check of its hits, if a hit that fails goes back to the
    /// scan some units later. The steps that are now of no use stay: another step may go to them.
    fn seeks(&mut self) {
        for at in 0..self.out.steps.len() {
            let scan = self.out.steps[at];
            if scan.kind != Kind::StrideLoop {
                continue;
            }
            if scan.z != 1 {
                continue;
            }
            let check = self.out.steps[usize::from(self.out.ways[scan.y as usize])];
            let kind = match check.kind {
                Kind::LoadTest1 => Kind::Seek1,
                Kind::LoadTest2 => Kind::Seek2,
                Kind::LoadTest4 => Kind::Seek4,
                _ => continue,
            };
            // How far the way `to` goes on before it is back at the scan.
            let back = |to: Name| {
                let step = &self.out.steps[usize::from(to)];
                let is_back = step.kind == Kind::Advance && usize::from(step.next) == at;
                (is_back && step.y as i32 > 0).then_some(step.y as i32)
            };
            let test = Test {
                mask: check.x,
                minus: check.y,
                limit: check.z,
                to: 0,
            };
            let (fails, by, next) = if let Some(by) = back(check.other) {
                (test, by, check.next)
            } else if let Some(by) = back(check.next)
                && test.limit < u32::MAX
            {
                (test.inverse(), by, check.other)
            } else {
                continue;
            };
            self.out.checks.push(Check {
                fails,
                a: check.a,
                b: check.b,
                by,
            });
            self.out.steps[at] = Step {
                y: self.out.checks.len() as u32 - 1,
                z: scan.other.into(),
                other: check.to,
                next,
                kind,
                ..scan
            };
        }
    }

    /// Joins the steps of a greedy loop that gives back its last turn and looks again at what follows it:
    /// the look itself stays a step of its own, and the joined step goes there for the first turn where the
    /// look does not come back.
    fn back_offs(&mut self) {
        for at in 0..self.out.steps.len() {
            let steps = &self.out.steps;
            let head = steps[at];
            if head.kind != Kind::FixedLengthLoop {
                continue;
            }
            let back = steps[usize::from(head.next)];
            let look = steps[usize::from(back.next)];
            let name = at as Name;
            if back.kind != Kind::Advance || back.y as i32 >= 0 || head.to == back.next {
                continue;
            }
            // `z`: the class of the units that come back, or whether they are those that pass the test.
            let test = |kind| {
                let passes = look.other == name;
                (passes || look.next == name).then_some((kind, u32::from(passes)))
            };
            let joined = match look.kind {
                Kind::Switch | Kind::SwitchChecked => {
                    let ways = &self.out.ways[look.y as usize..][..look.z as usize];
                    let class = ways.iter().position(|&way| way == name);
                    let above = u32::from(look.next == name) << 8;
                    class.map(|class| (Kind::BackOff, class as u32 | above))
                }
                Kind::LoadTest1 => test(Kind::BackOff1),
                Kind::LoadTest2 => test(Kind::BackOff2),
                Kind::LoadTest4 => test(Kind::BackOff4),
                _ => None,
            };
            if let Some((kind, z)) = joined {
                self.out.steps[at] = Step {
                    y: back.y,
                    z,
                    other: back.next,
                    kind,
                    ..head
                };
            }
        }
    }

    /// Puts a tick on a way of each ring of steps: on the ways that go back to a step that the walk
    /// from the start is still at. A backtrack has its own tick, and a [`Kind::BackOff`] on its way to
    /// the look.
    fn ticks(&mut self) -> Result<(), TooLarge> {
        let count = self.out.steps.len();
        let mut state = vec![New; count];
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum State {
            New,
            Open,
            Done,
        }
        use State::{Done, New, Open};
        let mut back: Vec<(Name, Name)> = Vec::new();
        let mut path: Vec<(Name, usize)> = Vec::with_capacity(32);
        // A backtrack goes to a step that a push names, so each of them starts a walk too.
        for start in 0..count {
            if state[start] != New {
                continue;
            }
            state[start] = Open;
            path.push((start as Name, 0));
            while let Some((at, k)) = path.last_mut() {
                let (at, way) = (*at, self.way(usize::from(*at), *k));
                *k += 1;
                let step = &self.out.steps[usize::from(at)];
                match way {
                    Some(NO_NAME) => {}
                    Some(to) if step.kind.backs_off() && to == step.other => {}
                    Some(to) => match state[usize::from(to)] {
                        New => {
                            state[usize::from(to)] = Open;
                            path.push((to, 0));
                        }
                        Open => back.push((at, to)),
                        Done => {}
                    },
                    None => {
                        state[usize::from(at)] = Done;
                        path.pop();
                    }
                }
            }
        }
        // The step that ticks and then goes to a step.
        let mut over: Vec<(Name, Name)> = Vec::new();
        for (at, to) in back {
            let step = &mut self.out.steps[usize::from(at)];
            if step.kind.has_way() && step.next == to {
                step.way = Way::Tick;
                continue;
            }
            if matches!(step.kind, Kind::CountLess | Kind::CountNotLess)
                && step.to == to
                && step.next != to
            {
                step.way = Way::Tick;
                continue;
            }
            let tick = match over.iter().find(|o| o.0 == to) {
                Some(o) => o.1,
                None => {
                    let tick = self.push(Step {
                        next: to,
                        way: Way::Tick,
                        ..Step::new(Kind::Advance)
                    })?;
                    over.push((to, tick));
                    tick
                }
            };
            self.each_way(at.into(), |way| {
                if *way == to {
                    *way = tick;
                }
            });
        }
        Ok(())
    }

    /// Puts each step in front of the one that it goes on to, and gives the steps their last names.
    fn order(&mut self) -> Result<(), TooLarge> {
        let steps = &mut self.out.steps;
        let mut order: Vec<Step<C>> = Vec::with_capacity(steps.len() + 8);
        let mut names = vec![NO_NAME; steps.len()];
        for start in 0..steps.len() {
            let mut at = start;
            while names[at] == NO_NAME {
                names[at] = order.len() as Name;
                let step = steps[at];
                order.push(step);
                // The end of a row.
                let kind = step.kind;
                let to = usize::from(match kind.has_table() {
                    // A loop that only ends at a unit above ff, or at the end of the subject.
                    true if step.z == 0 => break,
                    true => self.out.ways[step.y as usize],
                    false => step.next,
                });
                if kind.has_way() || kind.has_table() {
                    if step.way == Way::Tick {
                        break;
                    }
                    if names[to] != NO_NAME {
                        order.last_mut().expect("the step").way = Way::Far;
                    }
                } else if !kind.ways().1 {
                    break;
                } else if names[to] != NO_NAME {
                    order.push(Step {
                        next: to as Name,
                        way: Way::Far,
                        ..Step::new(Kind::Advance)
                    });
                }
                at = to;
            }
        }
        if order.len() >= usize::from(NO_NAME) {
            return Err(TooLarge);
        }
        let new = |name: &mut Name| {
            if *name != NO_NAME {
                *name = names[usize::from(*name)];
            }
        };
        for step in &mut order {
            let (to, next, other) = step.kind.ways();
            if to {
                new(&mut step.to);
            }
            if next {
                new(&mut step.next);
            }
            if other {
                new(&mut step.other);
            }
            if (step.kind, step.b) == (Kind::Push, 1) {
                step.x = names[step.x as usize].into();
            }
        }
        self.out.ways.iter_mut().for_each(new);
        self.out.tests.iter_mut().for_each(|test| new(&mut test.to));
        for effect in &mut self.out.effects {
            if effect.from == Source::Step {
                effect.k = names[effect.k as usize].into();
            }
        }
        *steps = order;
        Ok(())
    }

    /// The way `k` out of the step `at`: [`NO_NAME`] if this number has none, `None` after the last.
    #[inline(always)]
    fn way(&self, at: usize, k: usize) -> Option<Name> {
        let step = &self.out.steps[at];
        let (to, next, other) = step.kind.ways();
        let one = |is: bool, way: Name| Some(if is { way } else { NO_NAME });
        match k {
            0 => return one(to, step.to),
            1 => return one(next, step.next),
            2 => return one(other, step.other),
            _ => {}
        }
        let (k, z) = (k - 3, step.z as usize);
        match step.kind.list() {
            List::Ways if k < z => Some(self.out.ways[step.y as usize + k]),
            List::Tests if k < z => Some(self.out.tests[step.x as usize + k].to),
            _ => None,
        }
    }

    /// Calls `f` with each way out of the step `at`.
    fn each_way(&mut self, at: usize, mut f: impl FnMut(&mut Name)) {
        let step = &mut self.out.steps[at];
        let (x, y, z) = (step.x as usize, step.y as usize, step.z as usize);
        let (to, next, other) = step.kind.ways();
        if to {
            f(&mut step.to);
        }
        if next && step.next != NO_NAME {
            f(&mut step.next);
        }
        if other {
            f(&mut step.other);
        }
        match step.kind.list() {
            List::Ways => self.out.ways[y..y + z].iter_mut().for_each(f),
            List::Tests => {
                let tests = &mut self.out.tests[x..x + z];
                tests.iter_mut().for_each(|test| f(&mut test.to));
            }
            List::None => {}
        }
    }
}
