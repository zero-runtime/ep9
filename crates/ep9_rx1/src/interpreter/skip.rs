//! The fused loops of the interpreter (ep9 only). A loop that moves on by one unit per turn runs
//! 3 to 8 steps per unit; a [`Skip`] at its load jumps over the turns that change nothing.
//!
//! ```text
//! /\w+/                        /foo|bar/  (the search loop)
//! at: load unit, end -> out    at: load 2 units, end -> fail
//!     not \w -> out                `fo`, `ba` -> found (more steps)
//!     advance 1, -> at             advance 1, -> at
//!
//! stop units   not \w              at 0: f b    at 1: o a
//! skip         to the first unit that is a stop unit (at both places): the turns before it load,
//!              test and go round, and nothing else sees them
//! ```
//!
//! | Rule | Why |
//! |------|-----|
//! | A unit is a stop unit unless every way of the turn with it ends in the step back. | The set comes from the steps ([`stops`]), so it holds for any loop. |
//! | The skip ends on a turn that runs as before: the load and the tests are still there. | Jumps into the loop, the exits and the loaded unit stay as they were. |
//! | It never skips the last turn before the end. | The unit that this turn loads stays loaded after the loop. |
//! | The sets are made at visit [`WARM`] of the loop. | A pattern that runs once does not pay. |
//! | `[^]*` has no load: its two steps are one ([`Op::ToEnd`]). | It takes every unit there is. |
//! | A search loop with a Boyer-Moore scan in front of its load stays as it is. | The compiler puts the scan there only for a text where it seldom stops. |
//!
//! Some search loops have no load at their head, as the pattern starts with a loop or a choice of
//! its own. A turn then goes over the stack, 10 to 15 steps for a unit that fits nothing:
//!
//! ```text
//! /\s*$/   at: push position, r0 = position, push `again`, push position
//!              load unit, not \s -> loop done, not at the end, pop position, backtrack
//!          again: pop position, advance 1, -> at          <- the skip is here (Op::SkipBack)
//! ```
//!
//! | Rule | Why |
//! |------|-----|
//! | [`turn_stops`] runs one turn on sets of units, with the values that the turn itself puts on the stack. A plain turn ends in the step back with its part of the stack empty. | Then it changes the position, the loaded unit and some registers, no more. |
//! | The last plain turn runs as before. | It writes these registers and loads its unit, as after all the turns. |
//! | All plain ways write the same registers. | So the last turn writes each one that a skipped turn wrote. |
//! | A read of a register that the turn did not write, or of the unit of the turn before, makes a stop unit. | A turn must not depend on the ones before it. (A push and pop of the old value is not a read.) |

use std::cell::{Cell, OnceCell};

use super::decode::{Op, Ops, Step};
use super::{StandardCharacterSet, last_place};
use crate::simd::scan::UnitSet;

/// The visit of a loop that makes its sets. (The tests of this crate take the first one, so that
/// short subjects run the skip too.)
const WARM: u8 = if cfg!(test) { 1 } else { 6 };

/// The steps of a loop that [`stops`] looks at.
const WINDOW: usize = 40;

/// The steps that [`turn_stops`] runs, for all ways of a turn together.
const TURN_STEPS: usize = 96;

/// The places after the position that can hold a stop unit.
const PLACES: i32 = 6;

/// The load at the head of a loop with the skip in front of it, or the step back of a loop with
/// the skip after it.
#[derive(Clone, Debug)]
pub(crate) struct Skip {
    /// The op that was here: a `Load*` op ([`Op::SkipLoad`]), or the step back by one unit
    /// ([`Op::SkipBack`]).
    pub(crate) op: Op,
    /// The step it is at.
    at: u32,
    visits: Cell<u8>,
    sets: OnceCell<Option<Box<Sets>>>,
}

/// What a [`Skip`] looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sets {
    /// The last place in the subject that a turn needs, from the position.
    pub(crate) bounds: i32,
    /// The place of the unit, and the stop units there.
    pub(crate) first: (i32, UnitSet),
    pub(crate) second: Option<(i32, UnitSet)>,
}

/// The units, the place and the bounds check of a load op.
fn load_parts(op: Op) -> Option<(i32, i32, i32)> {
    Some(match op {
        Op::Load1(cp) => (1, i32::from(cp), last_place(cp, 1)),
        Op::Load2(cp) => (2, i32::from(cp), last_place(cp, 2)),
        Op::Load4(cp) => (4, i32::from(cp), last_place(cp, 4)),
        Op::LoadChecked { units, cp, bounds } => (i32::from(units), i32::from(cp), bounds),
        _ => return None,
    })
}

/// Puts a [`Skip`] at the head of each loop of `code` that steps back at one of the steps
/// `backs`.
pub(crate) fn mark(code: &mut Ops, backs: &[u32]) {
    for &back in backs {
        let at = code.steps[back as usize].to;
        let step = &mut code.steps[at as usize];
        if let Op::Outside(cp) = step.op
            && cp >= 0
            && at + 1 == back
        {
            step.op = Op::ToEnd(cp);
        }
        let i = code.skips.len() as u32;
        let (op, at) = match step.op {
            Op::ToEnd(_) | Op::SkipLoad(_) | Op::Scan(_) | Op::Masked(_) | Op::Masked3(_) => {
                continue;
            }
            op => match load_parts(op) {
                Some((_, cp, bounds)) if cp >= 0 && bounds >= 0 => {
                    step.op = Op::SkipLoad(i);
                    (op, at)
                }
                Some(_) => continue,
                None => {
                    let step = &mut code.steps[back as usize];
                    (std::mem::replace(&mut step.op, Op::SkipBack(i)), back)
                }
            },
        };
        if code.skips.is_empty() {
            // One block for most programs: they have few loops, and most of them get here.
            code.skips.reserve_exact(backs.len());
        }
        code.skips.push(Skip {
            op,
            at,
            visits: Cell::new(0),
            sets: OnceCell::new(),
        });
    }
    // It stays with the program, as the other lists.
    code.skips.shrink_to_fit();
}

impl Skip {
    /// The sets of the loop, from its visit [`WARM`] on; `None` before, and for a loop where a
    /// skip gains nothing.
    #[inline(always)]
    pub(crate) fn sets(&self, code: &Ops) -> Option<&Sets> {
        match self.sets.get() {
            Some(sets) => sets.as_deref(),
            None => self.warm_up(code),
        }
    }

    /// The sets, made now if need be (for machine code, which has no visits to count).
    pub(crate) fn now(&self, code: &Ops) -> Option<&Sets> {
        self.sets.get_or_init(|| self.make(code)).as_deref()
    }

    /// The sets, if they are made and of use.
    #[inline(always)]
    pub(crate) fn made(&self) -> Option<&Sets> {
        self.sets.get()?.as_deref()
    }

    #[cold]
    #[inline(never)]
    fn warm_up(&self, code: &Ops) -> Option<&Sets> {
        self.visits.set(self.visits.get() + 1);
        if self.visits.get() < WARM {
            return None;
        }
        self.sets.get_or_init(|| self.make(code)).as_deref()
    }

    fn make(&self, code: &Ops) -> Option<Box<Sets>> {
        let Some((units, cp, bounds)) = load_parts(self.op) else {
            let (bounds, stop) = turn_stops(code, self.at);
            return (stop.count() < 200).then(|| {
                Box::new(Sets {
                    bounds,
                    first: (0, stop.to_set()),
                    second: None,
                })
            });
        };
        // The two places with the fewest stop units (in UTF-16, prefer places that do not
        // treat every non-Latin-1 code unit as a stop).
        let mut best: Vec<(u8, u32, i32, Units)> = (0..=bounds.min(PLACES))
            .map(|place| {
                let stop = stops(code, self.at, (units, cp), place);
                let above_penalty = u8::from(!code.one_byte && stop.above == Above::All);
                (above_penalty, stop.count(), place, stop)
            })
            .filter(|&(penalty, count, ..)| count < 256 || penalty == 0 && !code.one_byte)
            .collect();
        best.sort_by_key(|&(penalty, count, place, _)| (penalty, count, place));
        let set = |&(_, _, place, stop): &(u8, u32, i32, Units)| (place, stop.to_set());
        let sets = Sets {
            bounds,
            first: set(best.first()?),
            second: best
                .get(1)
                .filter(|&&(penalty, count, ..)| count < 200 || (penalty == 0 && !code.one_byte))
                .map(set),
        };
        Some(Box::new(sets))
    }
}

/// Which units from `0x100` up are in a [`Units`] set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Above {
    /// No unit `>= 0x100`.
    None,
    /// Units `c >= 0x100` satisfying `(c & mask) == val` (invariant: `val == val & mask`).
    Masked { mask: u16, val: u16 },
    /// All units `>= 0x100`.
    All,
}

impl Above {
    fn and(self, o: Above) -> Above {
        match (self, o) {
            (Above::None, _) | (_, Above::None) => Above::None,
            (Above::All, x) | (x, Above::All) => x,
            (Above::Masked { mask: m1, val: v1 }, Above::Masked { mask: m2, val: v2 }) => {
                let common = m1 & m2;
                if (v1 & common) != (v2 & common) {
                    Above::None
                } else {
                    Above::Masked {
                        mask: m1 | m2,
                        val: v1 | v2,
                    }
                }
            }
        }
    }

    fn or(self, o: Above) -> Above {
        match (self, o) {
            (Above::None, x) | (x, Above::None) => x,
            (Above::All, _) | (_, Above::All) => Above::All,
            (Above::Masked { mask: m1, val: v1 }, Above::Masked { mask: m2, val: v2 }) => {
                let mask = m1 & m2 & !(v1 ^ v2);
                if mask == 0 {
                    Above::All
                } else {
                    Above::Masked {
                        mask,
                        val: v1 & mask,
                    }
                }
            }
        }
    }
}

/// A set of units while [`stops`] works: the units below 256, and an over-approximation
/// (`Above`) of those from 256 on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Units {
    low: [u64; 4],
    above: Above,
}

impl Units {
    const NONE: Units = Units {
        low: [0; 4],
        above: Above::None,
    };
    const ALL: Units = Units {
        low: [u64::MAX; 4],
        above: Above::All,
    };

    fn and(self, o: Units) -> Units {
        Units {
            low: std::array::from_fn(|i| self.low[i] & o.low[i]),
            above: self.above.and(o.above),
        }
    }

    fn or(self, o: Units) -> Units {
        Units {
            low: std::array::from_fn(|i| self.low[i] | o.low[i]),
            above: self.above.or(o.above),
        }
    }

    /// The units below 256 that are in the set.
    fn count(self) -> u32 {
        self.low.iter().map(|w| w.count_ones()).sum()
    }

    fn low_of(has: impl Fn(u32) -> bool) -> [u64; 4] {
        std::array::from_fn(|w| {
            (0..64).fold(0, |bits, b| bits | u64::from(has(w as u32 * 64 + b)) << b)
        })
    }

    fn to_set(self) -> UnitSet {
        let mut low = [0; 32];
        for (bytes, word) in low.as_chunks_mut::<8>().0.iter_mut().zip(self.low) {
            *bytes = word.to_le_bytes();
        }
        let (above_mask, above) = match self.above {
            Above::None => (0, 1),
            Above::Masked { mask, val } => (mask, val),
            Above::All => (0, 0),
        };
        UnitSet {
            low,
            above_mask,
            above,
        }
    }
}

/// The units for which a test can hold, and those for which it can fail.
#[derive(Clone, Copy)]
struct Split {
    yes: Units,
    no: Units,
}

impl Split {
    const UNKNOWN: Split = Split {
        yes: Units::ALL,
        no: Units::ALL,
    };

    /// The test holds for the units `from..=last`, and only for them.
    fn range(from: u32, last: u32) -> Split {
        let low = Units::low_of(|c| (from..=last).contains(&c));
        let yes_above = if last < 0x100 || from > last {
            Above::None
        } else if from == last {
            Above::Masked {
                mask: 0xFFFF,
                val: from as u16,
            }
        } else if from >= 0x100 && (from & 0xFF00) == (last & 0xFF00) {
            let spread = (from ^ last) as u16;
            let mask = !0u16 << (16 - spread.leading_zeros());
            Above::Masked {
                mask,
                val: (from as u16) & mask,
            }
        } else {
            Above::All
        };
        let no_above = if from <= 0x100 && last >= 0xFFFF {
            Above::None
        } else {
            Above::All
        };
        Split {
            yes: Units {
                low,
                above: yes_above,
            },
            no: Units {
                low: low.map(|w| !w),
                above: no_above,
            },
        }
    }

    /// The loaded word is `chars` after an AND with `mask`; the unit is number `unit` of the
    /// `units` units of `bits` bits.
    fn masked(chars: u32, mask: u32, unit: i32, units: i32, bits: u32) -> Split {
        let part = |w: u32| (w >> (unit as u32 * bits)) & (u32::MAX >> (32 - bits));
        let (c, m) = (part(chars), part(mask));
        let whole = if units as u32 * bits >= 32 {
            u32::MAX
        } else {
            (1 << (units as u32 * bits)) - 1
        };
        // The bits over the load are 0, and those that the mask drops.
        if chars & !(whole & mask) != 0 {
            return Split {
                yes: Units::NONE,
                no: Units::ALL,
            };
        }
        let low = Units::low_of(|x| x & m == c);
        // The test looks at no other unit.
        let alone = (mask & whole) >> (unit as u32 * bits) << (unit as u32 * bits) == mask & whole
            && (mask & whole) >> (unit as u32 * bits) <= u32::MAX >> (32 - bits);
        // A unit from 256 on has a bit that `c` has not.
        let yes_above = if m & 0xFF00 == 0xFF00 && c < 256 {
            Above::None
        } else if bits == 16 && (m & 0xFFFF) != 0 {
            Above::Masked {
                mask: m as u16,
                val: (c & m) as u16,
            }
        } else {
            Above::All
        };
        Split {
            yes: Units {
                low,
                above: yes_above,
            },
            no: if alone {
                Units {
                    low: low.map(|w| !w),
                    above: Above::All,
                }
            } else {
                Units::ALL
            },
        }
    }

    fn not(self) -> Split {
        Split {
            yes: self.no,
            no: self.yes,
        }
    }

    /// The unit is in the standard class `set` (as `check_special_class_ranges`).
    fn class(set: StandardCharacterSet, one_byte: bool) -> Split {
        let has = |c| {
            if one_byte {
                super::check_special_class_ranges::<u8>(c, set)
            } else {
                super::check_special_class_ranges::<u16>(c, set)
            }
        };
        let low = Units::low_of(has);
        let (yes_above, no_above) = match set {
            StandardCharacterSet::LineTerminator => (
                Above::Masked {
                    mask: 0xFFFE,
                    val: 0x2028,
                },
                Above::All,
            ),
            StandardCharacterSet::NotLineTerminator => (
                Above::All,
                Above::Masked {
                    mask: 0xFFFE,
                    val: 0x2028,
                },
            ),
            _ => {
                if has(0x100) {
                    (Above::All, Above::None)
                } else {
                    (Above::None, Above::All)
                }
            }
        };
        Split {
            yes: Units {
                low,
                above: yes_above,
            },
            no: Units {
                low: low.map(|w| !w),
                above: no_above,
            },
        }
    }
}

/// The loaded units on a way through the loop.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Loaded {
    /// No way came here yet.
    No,
    /// (units, place)
    At(i32, i32),
    /// Two ways with two loads.
    Unknown,
}

/// What the test `op` of the loaded units says about the unit at `place`; `None`: not such a test.
fn unit_test(code: &Ops, op: Op, loaded: Loaded, place: i32) -> Option<Split> {
    let bits = if code.one_byte { 8 } else { 16 };
    // The number of the unit in the load, if the load has it.
    let unit = match loaded {
        Loaded::At(n, cp) if (cp..cp + n).contains(&place) => Some((place - cp, n)),
        _ => None,
    };
    // A test of a loaded word, and a test of a loaded single unit.
    let word = |chars, mask| {
        unit.map_or(Split::UNKNOWN, |(i, n)| {
            Split::masked(chars, mask, i, n, bits)
        })
    };
    let single = |split: Split| match unit {
        Some((0, 1)) => split,
        _ => Split::UNKNOWN,
    };
    let range = |from: u16, last: u16| single(Split::range(from.into(), last.into()));
    Some(match op {
        Op::Is(chars) => word(chars, u32::MAX),
        Op::IsNot(chars) => word(chars, u32::MAX).not(),
        Op::IsAfterAnd { chars, mask } => word(chars, mask),
        Op::IsNotAfterAnd { chars, mask } => word(chars, mask).not(),
        Op::IsNotAfterMinusAnd { .. } => Split::UNKNOWN,
        Op::InRange { from, last } => range(from, last),
        Op::NotInRange { from, last } => range(from, last).not(),
        Op::Less(limit) => match limit.checked_sub(1) {
            Some(last) => range(0, last),
            None => Split::UNKNOWN,
        },
        Op::Greater(limit) => match limit.checked_add(1) {
            Some(from) => range(from, u16::MAX),
            None => Split::UNKNOWN,
        },
        Op::InTable(i) => {
            let (lo, hi) = code.tables[i as usize];
            // The bit of the unit modulo 128: from 256 on both.
            let part = |w: fn(u64) -> u64| Units {
                low: [w(lo), w(hi), w(lo), w(hi)],
                ..Units::ALL
            };
            single(Split {
                yes: part(|w| w),
                no: part(|w| !w),
            })
        }
        Op::NotInClass(set) => single(Split::class(set, code.one_byte).not()),
        _ => return None,
    })
}

/// The stop units at `place` for the loop with its load `(units, cp)` at step `at`: the units with a way through the turn that does not end in the step
/// back. A way ends at a step that does more than test and load, or that is out of the window.
fn stops(code: &Ops, at: u32, load: (i32, i32), place: i32) -> Units {
    let steps = &code.steps[..];
    let at = at as usize;
    let turns = |i: usize| matches!(steps.get(i), Some(Step { op: Op::AdvanceGoTo(1), to }) if *to as usize == at);
    let mut reach = [(Units::NONE, Loaded::No); WINDOW];
    reach[1] = (Units::ALL, Loaded::At(load.0, load.1));
    let mut stop = Units::NONE;
    for i in 1..WINDOW {
        let (units, loaded) = reach[i];
        if units == Units::NONE {
            continue;
        }
        let here = at + i;
        let Some(&Step { op, to }) = steps.get(here) else {
            return Units::ALL;
        };
        let mut go = |target: usize, units: Units, loaded: Loaded| {
            if units == Units::NONE || turns(target) {
                return;
            }
            if target <= here || target >= at + WINDOW {
                stop = stop.or(units);
                return;
            }
            let (u, l) = &mut reach[target - at];
            *u = u.or(units);
            *l = match *l {
                Loaded::No => loaded,
                l if l == loaded => l,
                _ => Loaded::Unknown,
            };
        };
        let (to, next) = (to as usize, here + 1);
        let split = match op {
            Op::GoTo => {
                go(to, units, loaded);
                continue;
            }
            Op::Load1(_) | Op::Load2(_) | Op::Load4(_) | Op::LoadChecked { .. } => {
                let (n, cp, _) = load_parts(op).expect("a load");
                go(to, units, loaded);
                go(next, units, Loaded::At(n, cp));
                continue;
            }
            Op::LoadUnchecked { units: n, cp } => {
                go(next, units, Loaded::At(n.into(), cp.into()));
                continue;
            }
            // Tests that change nothing and do not look at the unit.
            Op::AtStart(_)
            | Op::NotAtStart(_)
            | Op::Outside(_)
            | Op::RegisterLess { .. }
            | Op::RegisterNotLess { .. }
            | Op::RegisterIsPosition(_) => Split::UNKNOWN,
            op => match unit_test(code, op, loaded, place) {
                Some(split) => split,
                None => {
                    stop = stop.or(units);
                    continue;
                }
            },
        };
        go(to, units.and(split.yes), loaded);
        go(next, units.and(split.no), loaded);
    }
    stop
}

/// A value that a turn puts on the stack or in a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// This far from the position at the start of the turn.
    Position(i32),
    Step(u32),
    Number(i32),
    /// What the register had when the turn began.
    Before(u16),
}

/// One way through a turn, for the units that take it.
#[derive(Clone)]
struct Way {
    step: u32,
    units: Units,
    loaded: Loaded,
    /// The position, from the start of the turn.
    at: i32,
    stack: Vec<Held>,
    /// The registers that the way wrote.
    registers: Vec<(u16, Held)>,
}

/// The stop units of the loop with its step back at `back`, at the position, and the last place
/// that a turn needs. A turn starts at a position from 1 on, as it comes after the step back.
fn turn_stops(code: &Ops, back: u32) -> (i32, Units) {
    let mut bounds = 0;
    let mut stop = Units::NONE;
    let mut writes: Option<Vec<u16>> = None;
    let mut ways = vec![Way {
        step: code.steps[back as usize].to,
        units: Units::ALL,
        loaded: Loaded::No,
        at: 0,
        stack: Vec::new(),
        registers: Vec::new(),
    }];
    let mut left = TURN_STEPS;
    while let Some(mut way) = ways.pop() {
        let plain = loop {
            if way.units == Units::NONE {
                break true;
            }
            if way.step == back {
                let own = way.writes();
                break way.at == 0
                    && way.stack.is_empty()
                    && *writes.get_or_insert_with(|| own.clone()) == own;
            }
            if left == 0 {
                break false;
            }
            left -= 1;
            match way.run(code, &mut bounds) {
                Some(None) => {}
                Some(Some(other)) => ways.push(other),
                None => break false,
            }
        };
        if !plain {
            stop = stop.or(way.units);
        }
    }
    (bounds, stop)
}

impl Way {
    /// The registers with another value than before the turn, in order.
    fn writes(&self) -> Vec<u16> {
        let changed = |&&(r, v): &&(u16, Held)| v != Held::Before(r);
        let mut all: Vec<u16> = self.registers.iter().filter(changed).map(|w| w.0).collect();
        all.sort_unstable();
        all
    }

    fn register(&self, r: u16) -> Held {
        let own = self.registers.iter().find(|w| w.0 == r);
        own.map_or(Held::Before(r), |w| w.1)
    }

    fn set_register(&mut self, r: u16, v: Held) {
        match self.registers.iter_mut().find(|w| w.0 == r) {
            Some(w) => w.1 = v,
            None => self.registers.push((r, v)),
        }
    }

    /// The place `cp` from the position is in the subject: `bounds` takes it in. `None`: it can
    /// be in front of the subject.
    fn inside(&self, cp: i32, bounds: &mut i32) -> Option<()> {
        let place = self.at + cp;
        *bounds = place.max(*bounds);
        (place >= -1).then_some(())
    }

    /// Runs one step. `Some(Some(way))`: the units of `way` go another way from here. `None`: a
    /// step that a plain turn does not have.
    fn run(&mut self, code: &Ops, bounds: &mut i32) -> Option<Option<Way>> {
        let Step { op, to } = code.steps[self.step as usize];
        self.step += 1;
        let op = match op {
            Op::SkipLoad(i) => code.skips[i as usize].op,
            op => op,
        };
        match op {
            Op::PushPosition => self.stack.push(Held::Position(self.at)),
            Op::PushBacktrack => self.stack.push(Held::Step(to)),
            Op::PushRegister(r) => self.stack.push(self.register(r)),
            Op::PopPosition => match self.stack.pop()? {
                Held::Position(at) => self.at = at,
                _ => return None,
            },
            Op::PopRegister(r) => match self.stack.pop()? {
                Held::Before(other) if other != r => return None,
                v => self.set_register(r, v),
            },
            Op::Backtrack => match self.stack.pop()? {
                Held::Step(to) => self.step = to,
                _ => return None,
            },
            Op::FixedLengthLoop => match *self.stack.last()? {
                Held::Position(at) if at == self.at => {
                    self.stack.pop();
                    self.step = to;
                }
                Held::Position(_) => {}
                _ => return None,
            },
            Op::SetRegister { r, v } => self.set_register(r, Held::Number(v)),
            Op::ClearRegisters { from, to } => {
                (from..=to).for_each(|r| self.set_register(r, Held::Number(-1)));
            }
            Op::PositionToRegister { r, cp } => {
                self.set_register(r, Held::Position(self.at + i32::from(cp)));
            }
            Op::RegisterToPosition(r) => match self.register(r) {
                Held::Position(at) => self.at = at,
                _ => return None,
            },
            Op::Advance(by) => self.at += i32::from(by),
            Op::GoTo => self.step = to,
            Op::Outside(cp) => self.inside(cp.into(), bounds)?,
            // The position is not 0, so neither is a place at or after it.
            Op::AtStart(cp) if self.at + i32::from(cp) >= 0 => {}
            Op::NotAtStart(cp) if self.at + i32::from(cp) >= 0 => self.step = to,
            Op::LoadUnchecked { units, cp } => {
                self.loaded = Loaded::At(units.into(), self.at + i32::from(cp));
            }
            op => {
                if let Some((units, cp, last)) = load_parts(op) {
                    self.inside(last, bounds)?;
                    self.loaded = Loaded::At(units, self.at + cp);
                    return Some(None);
                }
                if self.loaded == Loaded::No {
                    return None;
                }
                let split = unit_test(code, op, self.loaded, 0)?;
                let mut other = self.clone();
                other.step = to;
                other.units = self.units.and(split.yes);
                self.units = self.units.and(split.no);
                return Some(Some(other));
            }
        }
        Some(None)
    }
}

#[cfg(test)]
mod tests {
    use super::super::stack::BacktrackStack;
    use super::super::{Limits, Outcome, run_ops};
    use super::*;

    /// Makes loops from random steps. Each turn leaves the stack as it was and moves on by one
    /// unit at least, so every loop ends.
    struct Maker {
        random: u64,
        steps: Vec<Step>,
        /// The jumps to the exit, which get their target last.
        exits: Vec<usize>,
        backs: Vec<u32>,
    }

    const REGISTERS: u16 = 4;

    impl Maker {
        // splitmix64
        fn below(&mut self, n: usize) -> usize {
            self.random = self.random.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.random;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((z ^ (z >> 31)) % n as u64) as usize
        }

        fn register(&mut self) -> u16 {
            self.below(usize::from(REGISTERS)) as u16
        }

        fn emit(&mut self, op: Op) -> usize {
            self.steps.push(Step { op, to: 0 });
            self.steps.len() - 1
        }

        fn exit(&mut self, op: Op) {
            let i = self.emit(op);
            self.exits.push(i);
        }

        fn land(&mut self, from: usize) {
            self.steps[from].to = self.steps.len() as u32;
        }

        fn test(&mut self) -> Op {
            let c = [0x61, 0x62, 0x20, 0x39][self.below(4)];
            match self.below(8) {
                0 => Op::Is(c.into()),
                1 => Op::IsNot(c.into()),
                2 => Op::InRange {
                    from: 0x61,
                    last: c.max(0x61),
                },
                3 => Op::NotInRange {
                    from: 0x30,
                    last: c.max(0x30),
                },
                4 => Op::Less(c),
                5 => Op::Greater(c),
                6 => Op::NotInClass(StandardCharacterSet::Digit),
                _ => Op::IsAfterAnd {
                    chars: 0x20,
                    mask: 0x5F,
                },
            }
        }

        /// One unit forward, if there is one.
        fn forward(&mut self) {
            self.exit(Op::Outside(0));
            self.emit(Op::Advance(1));
        }

        fn part(&mut self, deep: usize) {
            let (r, kind) = (self.register(), self.below(if deep == 0 { 9 } else { 14 }));
            let cp = self.below(3) as i16;
            match kind {
                0 => drop(self.emit(Op::SetRegister { r, v: cp.into() })),
                1 | 2 => drop(self.emit(Op::PositionToRegister { r, cp: cp - 1 })),
                3 => {
                    let at = [-2, -1, 0, 0, 1, 2][self.below(6)];
                    let load = [
                        Op::Load1(at),
                        Op::Load1(0),
                        Op::LoadChecked {
                            units: 1,
                            cp: 0,
                            bounds: cp.into(),
                        },
                        Op::Outside(at),
                    ][self.below(4)];
                    self.exit(load);
                }
                // A test that leaves, or that goes over some parts.
                4 | 5 => {
                    let test = self.test();
                    self.exit(test);
                }
                6 => {
                    let test = self.test();
                    let i = self.emit(test);
                    self.part(0);
                    self.land(i);
                }
                7 => match self.below(6) {
                    0 => drop(self.emit(Op::AdvanceRegister { r, by: 1 })),
                    1 => self.exit(Op::AtStart(cp - 1)),
                    2 => self.exit(Op::RegisterLess { r, v: 0 }),
                    3 => self.exit(Op::RegisterIsPosition(r)),
                    4 => drop(self.emit(Op::ClearRegisters { from: 1, to: 2 })),
                    _ => {
                        let i = self.emit(Op::NotAtStart(cp - 1));
                        self.part(0);
                        self.land(i);
                    }
                },
                8 => {
                    self.emit(Op::PositionToRegister { r, cp: 0 });
                    self.part(0);
                    if self.steps[self.steps.len() - 1].op == (Op::PositionToRegister { r, cp: 0 })
                    {
                        self.emit(Op::RegisterToPosition(r));
                    }
                }
                9 | 10 => {
                    self.emit(Op::PushRegister(r));
                    self.part(deep - 1);
                    let to = if self.below(3) == 0 {
                        self.register()
                    } else {
                        r
                    };
                    self.emit(Op::PopRegister(to));
                }
                11 => {
                    self.emit(Op::PushPosition);
                    if self.below(2) == 0 {
                        self.forward();
                    }
                    self.part(deep - 1);
                    self.emit(Op::PopPosition);
                }
                12 => {
                    self.emit(Op::PushPosition);
                    if self.below(2) == 0 {
                        self.forward();
                    }
                    let i = self.emit(Op::FixedLengthLoop);
                    self.emit(Op::PopPosition);
                    self.land(i);
                }
                // A loop in the turn.
                _ => {
                    let load = self.emit(Op::Load1(0));
                    let test = self.test();
                    let out = self.emit(test);
                    let back = self.emit(Op::AdvanceGoTo(1));
                    self.steps[back].to = load as u32;
                    self.backs.push(back as u32);
                    self.land(load);
                    self.land(out);
                }
            }
        }

        /// A search loop, then an exit that looks at the position, the loaded unit and the stack.
        fn make(&mut self, one_byte: bool) -> Ops {
            self.steps.clear();
            self.exits.clear();
            self.backs.clear();
            // Two entries under those of the loop, for the exit.
            self.emit(Op::PushPosition);
            self.emit(Op::PushBacktrack);
            let framed = self.below(3) != 0;
            let mut again = None;
            if framed {
                self.emit(Op::PushPosition);
                again = Some(self.emit(Op::PushBacktrack));
            } else if self.below(2) == 0 {
                self.emit(Op::GoTo);
                self.steps[2].to = 3;
            }
            for _ in 0..1 + self.below(5) {
                self.part(2);
                // With no frame a turn can move on by more, and leave something on the stack.
                match self.below(16) {
                    0 if !framed => self.forward(),
                    1 if !framed => drop(self.emit(Op::PushPosition)),
                    _ => {}
                }
            }
            if let Some(again) = again {
                self.emit(Op::Backtrack);
                self.land(again);
                self.emit(Op::PopPosition);
            }
            self.exit(Op::Outside(0));
            let back = self.emit(Op::AdvanceGoTo(1));
            self.steps[back].to = 2;
            self.backs.push(back as u32);
            for i in std::mem::take(&mut self.exits) {
                self.land(i);
            }
            self.emit(Op::PositionToRegister {
                r: REGISTERS,
                cp: 0,
            });
            let test = self.test();
            let i = self.emit(test);
            self.emit(Op::SetRegister {
                r: REGISTERS + 1,
                v: 7,
            });
            self.land(i);
            self.emit(Op::PopRegister(REGISTERS + 2));
            self.emit(Op::PopRegister(REGISTERS + 3));
            self.emit(Op::Succeed);
            Ops {
                steps: self.steps.clone(),
                registers: u32::from(REGISTERS) + 4,
                one_byte,
                ..Ops::default()
            }
        }
    }

    /// Loops of random steps give the same position, registers and loaded unit with the skips and
    /// without. (The loops of the compiler write each register again in the next turn, so a test
    /// on patterns does not see all the rules.)
    #[test]
    fn random_loops_match_the_plain_steps() {
        let mut m = Maker {
            random: 0x5E1F,
            steps: Vec::new(),
            exits: Vec::new(),
            backs: Vec::new(),
        };
        let (mut skipping, mut plain_stack) = (0, BacktrackStack::new());
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for turn in 0..40_000 {
            let one_byte = turn % 2 == 0;
            let plain = m.make(one_byte);
            let mut fused = plain.clone();
            mark(&mut fused, &m.backs);
            for _ in 0..4 {
                let n = m.below([8, 60][turn % 2]);
                let common = [0x61u16, 0x62, 0x20, 0x39, 0x41][m.below(5)];
                let units: Vec<u16> = (0..n)
                    .map(|_| match m.below(12) {
                        i @ 0..=4 => [0x61, 0x62, 0x20, 0x39, 0x5A][i],
                        5 if !one_byte => 0x2028,
                        _ => common,
                    })
                    .collect();
                let bytes: Vec<u8> = units.iter().map(|&u| u as u8).collect();
                let start = m.below(n + 1) / 3;
                let mut run = |ops: &Ops, registers: &mut Vec<i32>| {
                    // The bound of this test: each loop ends, so this never says yes.
                    let mut polls = 0;
                    let mut poll = || {
                        polls += 1;
                        polls > 100
                    };
                    let (stack, limits) = (&mut plain_stack, Limits::default());
                    if one_byte {
                        run_ops(ops, &bytes, start, registers, stack, limits, &mut poll)
                    } else {
                        run_ops(ops, &units, start, registers, stack, limits, &mut poll)
                    }
                };
                assert_eq!(run(&plain, &mut a), Outcome::Match, "{:?}", plain.steps);
                assert_eq!(run(&fused, &mut b), Outcome::Match, "{:?}", plain.steps);
                assert_eq!(b, a, "from {start} in {units:x?}: {:#?}", plain.steps);
            }
            let made = |s: &&Skip| s.op == Op::AdvanceGoTo(1) && s.made().is_some();
            skipping += fused.skips.iter().filter(made).count();
        }
        println!("{skipping} loops skip at the step back");
        assert!(skipping > 5_000, "{skipping}");
    }
}
