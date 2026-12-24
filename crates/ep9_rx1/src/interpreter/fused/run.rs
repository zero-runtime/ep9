//! Runs the fused form.
//!
//! ```text
//! run: loop { step.run(machine, step, subject, position, unit) }
//!                 |
//!                 +-> a small step: does its work and jumps to the next step itself
//!                 |        go() -> step.run(..) -> go() -> ..          (a tail call)
//!                 +-> a poll, a new stack, the end: gives back a Flow, and the loop does it
//! ```
//!
//! A tail call needs no stack, but the language does not promise one. So:
//!
//! | | |
//! |---|---|
//! | the arguments of a step fit in registers on each target | x86-64: the System V ABI, on Windows too (six words) |
//! | no step keeps a value that needs a drop, and no step takes the address of a local value | nothing is left to do after the call |
//! | a debug build and a target that is not in [`THREADED`] | each step goes back to the loop |
//! | every [`POLL_INTERVAL`] ticks the loop gets the control back | so even plain calls would end after some thousand steps |
//! | a test in `ep9_rx2` (the tests that run in release) | runs loops of many million steps on a small stack |

use super::super::decode::{Case, Op, Ops};
use super::super::native::{run_scan, turns_to_skip};
use super::super::skip::{Sets, Skip};
use super::super::{
    Char, Limits, Outcome, POLL_INTERVAL, at, back_ref_matches, back_ref_matches_no_case, bit_of,
    check_special_class_ranges, masked_step, masked3_step, passes, scan_step, unset,
};
use super::{Effect, Fused, MAX_PUSHES, NO_NAME, Name, STAY, Source, Test};

/// Whether a step calls the next one.
const THREADED: bool =
    cfg!(not(debug_assertions)) && cfg!(any(target_arch = "x86_64", target_arch = "aarch64"));

/// The turns of a class loop that look at one unit each, before the vector scan takes over.
const CLASS_TURNS: usize = 16;

/// The turns of a scan after a unit that the tests refuse, and those of a skip (with one place, and with
/// two), that look at one unit each, before the vector scan takes over; and how many of them there are at
/// most where they look at all that is left.
const SCAN_TURNS: usize = 4;
const SCAN_ALL: usize = 16;
const SKIP_TURNS: i32 = 8;
const SKIP_TURNS_2: i32 = 8;
const SKIP_ALL: i32 = 12;

/// The turns of a [`Kind::BackOff`] between two ticks.
const BACK_TURNS: usize = 64;

/// The turns of a scan with a stride between two ticks.
const STRIDES: usize = 64;

/// What a step gives back to the loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Flow {
    /// Go on at the step of the machine.
    Next,
    /// The same after a poll.
    Poll,
    /// The step of the machine needs more room on the stack.
    Grow,
    /// A poll ends the run.
    Interrupted,
    Match,
    NoMatch,
    /// An index that no code has.
    Broken,
}

/// Defines functions of the type [`Run`].
macro_rules! steps {
    ($(
        $(#[$doc:meta])*
        fn $name:ident $([$(const $p:ident: $t:ty),+])?
            ($m:ident, $step:ident, $s:ident, $current:ident, $pc:ident) $body:block
    )*) => { $(
        #[cfg(not(target_arch = "x86_64"))]
        $(#[$doc])*
        fn $name<'a, C: Char $($(, const $p: $t)+)?>(
            $m: &mut Machine<'a, C>, $step: &'a Step<C>, $s: &'a [C], $current: i32, $pc: u32,
        ) -> Flow $body

        #[cfg(all(target_arch = "x86_64", panic = "unwind"))]
        #[allow(improper_ctypes_definitions, reason = "both sides are this file")]
        $(#[$doc])*
        extern "sysv64-unwind" fn $name<'a, C: Char $($(, const $p: $t)+)?>(
            $m: &mut Machine<'a, C>, $step: &'a Step<C>, $s: &'a [C], $current: i32, $pc: u32,
        ) -> Flow $body

        #[cfg(all(target_arch = "x86_64", not(panic = "unwind")))]
        #[allow(improper_ctypes_definitions, reason = "both sides are this file")]
        $(#[$doc])*
        extern "sysv64" fn $name<'a, C: Char $($(, const $p: $t)+)?>(
            $m: &mut Machine<'a, C>, $step: &'a Step<C>, $s: &'a [C], $current: i32, $pc: u32,
        ) -> Flow $body
    )* };
}

/// The code of a step. As the handlers of the bytecode interpreter: with `panic = "abort"` the ABI
/// is not the one that unwinds, or each call of a step gets a landing pad.
#[cfg(not(target_arch = "x86_64"))]
type Run<C> = for<'m, 'a> fn(&'m mut Machine<'a, C>, &'a Step<C>, &'a [C], i32, u32) -> Flow;
#[cfg(all(target_arch = "x86_64", panic = "unwind"))]
#[allow(improper_ctypes_definitions, reason = "both sides are this file")]
type Run<C> = for<'m, 'a> extern "sysv64-unwind" fn(
    &'m mut Machine<'a, C>,
    &'a Step<C>,
    &'a [C],
    i32,
    u32,
) -> Flow;
#[cfg(all(target_arch = "x86_64", not(panic = "unwind")))]
#[allow(improper_ctypes_definitions, reason = "both sides are this file")]
type Run<C> =
    for<'m, 'a> extern "sysv64" fn(&'m mut Machine<'a, C>, &'a Step<C>, &'a [C], i32, u32) -> Flow;

/// What a step does.
///
/// `cp` is `a`, `bounds` is `b`; `to` is the way out of the subject or of a test, `next` the way on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Not made yet.
    Broken,
    /// Loads the unit at `cp`: the table `x` gives its class, and [`Fused::ways`] from `y` on has the
    /// way of each class. `z` is their number, and in the made form the first two of them, the first in
    /// the low half. A unit above ff goes to `next`.
    Switch,
    /// The same with a bounds check of another place.
    SwitchChecked,
    /// Turns of one unit each at the position, while the table says [`STAY`]; `other` is the loop in
    /// [`Ops::skips`]. A unit above ff goes to `next` if it is `b` after an AND with `a`; else it stays.
    ClassLoop,
    /// The scan `other` of [`Ops::scans`]: a hit goes on as in a [`Kind::Switch`], the end to `to`. After
    /// a hit where the table says [`STAY`] (above ff: `next` is [`NO_NAME`]) the scan goes on by one unit.
    ScanLoop,
    /// The same for a scan that goes on by `other` units.
    StrideLoop,
    /// A [`Kind::StrideLoop`] that goes on by `z` units, with the check [`Fused::checks`] `[y]` of
    /// each hit: only a hit that passes it ends the scan, and goes to `next`.
    Seek1,
    Seek2,
    Seek4,
    /// Loads units and tests them: `other` if `(unit & x) - y <= z`, else `next`.
    LoadTest1,
    LoadTest2,
    LoadTest4,
    /// Loads units, then as [`Kind::Tests`].
    LoadTests1,
    LoadTests2,
    LoadTests4,
    /// The `z` tests from `x` on; `next` if none jumps.
    Tests,
    InTable,
    /// The test of the step `x` of [`Ops::steps`].
    OtherTest,
    /// Moves the position by `y`.
    Advance,
    /// Pushes `(position & z) + x`, then as [`Kind::Advance`].
    Push,
    /// Writes it into the register `other`, then as [`Kind::Advance`].
    Write,
    /// The effects from `x` on: the low half of `z` is the number of pushes, the high half that of
    /// the writes after them.
    Block,
    /// The same, and an effect may read a register or the height of the stack.
    BlockAny,
    /// A block of writes, then [`Kind::Succeed`].
    WriteAndSucceed,
    Backtrack,
    Succeed,
    Fail,
    /// If the position is on top of the stack: pops it, and `to`.
    FixedLengthLoop,
    /// The turns of [`Kind::FixedLengthLoop`], a move by `y` (back) and the look `other`, as long as the
    /// look comes back. The look is a [`Kind::Switch`]: `z` has the class of the units that come back in
    /// its low byte, and in bit 8 whether those above ff do.
    BackOff,
    /// The same with a look at 1, 2 or 4 units ([`Kind::LoadTest1`]): they come back if the test says `z`.
    BackOff1,
    BackOff2,
    BackOff4,
    PopPosition,
    PopRegister,
    RegisterToPosition,
    RegisterToStack,
    RegisterLess,
    RegisterNotLess,
    /// Adds `a` to the register `x` and moves the position by `z`; `to` if the register is now less
    /// than `y`.
    CountLess,
    /// The same with `to` if it is not less.
    CountNotLess,
    RegisterIsPosition,
    AtStart,
    NotAtStart,
    Outside,
    /// The turns of the loop `x` that change nothing ([`Op::SkipLoad`] without its load).
    Skip,
    /// The step back of a loop with a skip ([`Op::SkipBack`]).
    SkipBack,
    PositionFromEnd,
    ToEnd,
    /// The back reference of the step `x` of [`Ops::steps`].
    NotBackRef,
    /// The scan `x`: a hit goes to `next`, the end to `to`.
    Scan,
    /// The scan `x` for one of some words: a hit goes to its entry of [`Fused::ways`] from `y` on.
    Masked,
    Masked3,
}

impl Kind {
    /// A [`Kind::BackOff`] of some kind.
    pub(super) fn backs_off(self) -> bool {
        matches!(
            self,
            Kind::BackOff | Kind::BackOff1 | Kind::BackOff2 | Kind::BackOff4
        )
    }

    /// Which of `to`, `next` and `other` are ways out.
    pub(super) fn ways(self) -> (bool, bool, bool) {
        match self {
            Kind::Broken | Kind::Backtrack | Kind::Succeed | Kind::WriteAndSucceed | Kind::Fail => {
                (false, false, false)
            }
            Kind::SkipBack | Kind::ToEnd => (true, false, false),
            Kind::BackOff | Kind::BackOff1 | Kind::BackOff2 | Kind::BackOff4 => (true, false, true),
            Kind::LoadTest1
            | Kind::LoadTest2
            | Kind::LoadTest4
            | Kind::Seek1
            | Kind::Seek2
            | Kind::Seek4 => (true, true, true),
            Kind::LoadTests1
            | Kind::LoadTests2
            | Kind::LoadTests4
            | Kind::Switch
            | Kind::SwitchChecked
            | Kind::ClassLoop
            | Kind::ScanLoop
            | Kind::StrideLoop
            | Kind::InTable
            | Kind::OtherTest
            | Kind::FixedLengthLoop
            | Kind::RegisterLess
            | Kind::RegisterNotLess
            | Kind::CountLess
            | Kind::CountNotLess
            | Kind::RegisterIsPosition
            | Kind::AtStart
            | Kind::NotAtStart
            | Kind::Outside
            | Kind::NotBackRef
            | Kind::Scan => (true, true, false),
            Kind::Tests
            | Kind::Advance
            | Kind::Push
            | Kind::Write
            | Kind::Block
            | Kind::BlockAny
            | Kind::PopPosition
            | Kind::PopRegister
            | Kind::RegisterToPosition
            | Kind::RegisterToStack
            | Kind::Skip
            | Kind::PositionFromEnd
            | Kind::Masked
            | Kind::Masked3 => (false, true, false),
        }
    }
}

/// The list that has more ways of a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum List {
    None,
    /// `z` entries of [`Fused::ways`] from `y` on.
    Ways,
    /// `z` entries of [`Fused::tests`] from `x` on.
    Tests,
}

impl Kind {
    pub(super) fn list(self) -> List {
        match self {
            Kind::Masked | Kind::Masked3 => List::Ways,
            Kind::Tests | Kind::LoadTests1 | Kind::LoadTests2 | Kind::LoadTests4 => List::Tests,
            kind if kind.has_table() => List::Ways,
            _ => List::None,
        }
    }

    /// Whether such a step has a [`Way`]. Of the others, those with a `next` go on to the step after
    /// them, but for a table.
    pub(super) fn has_way(self) -> bool {
        matches!(
            self,
            Kind::Advance | Kind::Push | Kind::Write | Kind::Block | Kind::BlockAny
        )
    }

    /// Whether the way on is in a table, which gives the class of a unit.
    pub(super) fn has_table(self) -> bool {
        matches!(
            self,
            Kind::Switch
                | Kind::SwitchChecked
                | Kind::ClassLoop
                | Kind::ScanLoop
                | Kind::StrideLoop
        )
    }
}

/// The function of a step.
pub(super) fn of<C: Char>(step: &Step<C>) -> Run<C> {
    macro_rules! way {
        ($f:ident $($g:tt)*) => {
            match step.way {
                Way::Near => $f::<C $($g)*, NEAR>,
                Way::Far => $f::<C $($g)*, FAR>,
                Way::Tick => $f::<C $($g)*, TICK>,
            }
        };
    }
    macro_rules! table {
        ($f:ident) => {
            match step.way {
                Way::Near => $f::<C, true>,
                _ => $f::<C, false>,
            }
        };
    }
    macro_rules! block {
        ($any:literal: $($p:literal $w:literal)*) => {
            match (step.pushes(), step.writes()) {
                $(($p, $w) => way!(small_block, $p, $w, $any),)*
                _ => way!(block),
            }
        };
    }
    match step.kind {
        Kind::Broken => broken::<C>,
        Kind::Switch => table!(switch),
        Kind::SwitchChecked => table!(switch_checked),
        Kind::ClassLoop => table!(class_loop),
        Kind::ScanLoop => table!(scan_loop),
        Kind::StrideLoop => table!(stride_loop),
        Kind::Seek1 => seek::<C, 1>,
        Kind::Seek2 => seek::<C, 2>,
        Kind::Seek4 => seek::<C, 4>,
        Kind::LoadTest1 => load_test::<C, 1>,
        Kind::LoadTest2 => load_test::<C, 2>,
        Kind::LoadTest4 => load_test::<C, 4>,
        Kind::LoadTests1 => load_tests::<C, 1>,
        Kind::LoadTests2 => load_tests::<C, 2>,
        Kind::LoadTests4 => load_tests::<C, 4>,
        Kind::Tests => tests::<C>,
        Kind::InTable => in_table::<C>,
        Kind::OtherTest => other_test::<C>,
        Kind::Advance => way!(advance),
        Kind::Push => way!(push),
        Kind::Write => way!(write),
        // The usual ones: a choice in a loop, the start and the end of a group.
        Kind::Block => block!(false: 0 2 2 0 2 1 2 2 3 0 3 1 3 3),
        Kind::BlockAny => block!(true: 2 1 2 2 3 1 3 3 4 2),
        Kind::WriteAndSucceed => write_and_succeed::<C>,
        Kind::Backtrack => backtrack::<C>,
        Kind::Succeed => succeed::<C>,
        Kind::Fail => fail::<C>,
        Kind::FixedLengthLoop => fixed_length_loop::<C>,
        Kind::BackOff => back_off::<C, 0>,
        Kind::BackOff1 => back_off::<C, 1>,
        Kind::BackOff2 => back_off::<C, 2>,
        Kind::BackOff4 => back_off::<C, 4>,
        Kind::PopPosition => pop_position::<C>,
        Kind::PopRegister => pop_register::<C>,
        Kind::RegisterToPosition => register_to_position::<C>,
        Kind::RegisterToStack => register_to_stack::<C>,
        Kind::RegisterLess => register_less::<C, true>,
        Kind::RegisterNotLess => register_less::<C, false>,
        Kind::CountLess if step.way == Way::Tick => count::<C, true, true>,
        Kind::CountLess => count::<C, true, false>,
        Kind::CountNotLess if step.way == Way::Tick => count::<C, false, true>,
        Kind::CountNotLess => count::<C, false, false>,
        Kind::RegisterIsPosition => register_is_position::<C>,
        Kind::AtStart => at_start::<C, true>,
        Kind::NotAtStart => at_start::<C, false>,
        Kind::Outside => outside::<C>,
        Kind::Skip => skip::<C>,
        Kind::SkipBack => skip_back::<C>,
        Kind::PositionFromEnd => position_from_end::<C>,
        Kind::ToEnd => to_end::<C>,
        Kind::NotBackRef => not_back_ref::<C>,
        Kind::Scan => scan::<C>,
        Kind::Masked => masked::<C, false>,
        Kind::Masked3 => masked::<C, true>,
    }
}

/// How a step goes on (for a counted loop: how it goes to `to`; with a table: how the likely class
/// goes on, and it has no tick).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Way {
    /// To the step after it.
    Near,
    /// To `next`.
    Far,
    /// To `next`, with a tick.
    Tick,
}

const NEAR: u8 = Way::Near as u8;
const FAR: u8 = Way::Far as u8;
const TICK: u8 = Way::Tick as u8;

/// One step (32 bytes).
#[derive(Clone, Copy, Debug)]
pub(super) struct Step<C: Char> {
    pub(super) run: Run<C>,
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) z: u32,
    pub(super) a: i16,
    pub(super) b: i16,
    pub(super) to: Name,
    pub(super) next: Name,
    pub(super) other: Name,
    pub(super) kind: Kind,
    pub(super) way: Way,
}

const _: () = assert!(size_of::<Step<u8>>() <= 32);

impl<C: Char> Step<C> {
    pub(super) fn new(kind: Kind) -> Step<C> {
        Step {
            run: broken::<C>,
            x: 0,
            y: 0,
            z: 0,
            a: 0,
            b: 0,
            to: 0,
            next: 0,
            other: 0,
            kind,
            way: Way::Near,
        }
    }

    /// The pushes of a block.
    #[inline(always)]
    pub(super) fn pushes(&self) -> usize {
        (self.z & 0xffff) as usize
    }

    /// The writes of a block.
    #[inline(always)]
    pub(super) fn writes(&self) -> usize {
        (self.z >> 16) as usize
    }
}

/// The state of a run that is not in the arguments of a step.
pub(super) struct Machine<'a, C: Char> {
    /// The parts of [`Fused`] that the way on needs.
    steps: &'a [Step<C>],
    tables: &'a [[u8; 256]],
    ways: &'a [Name],
    /// The units that were loaded last.
    unit: u32,
    /// The ticks up to the next poll.
    left: u32,
    registers: &'a mut [i32],
    /// The memory of the backtrack stack: never longer than the limit.
    stack: &'a mut [i32],
    height: usize,
    code: &'a Fused<C>,
    ops: &'a Ops,
    poll: &'a mut (dyn FnMut() -> bool + 'a),
    // Where the loop goes on.
    at: u32,
    current: i32,
}

impl<'a, C: Char> Machine<'a, C> {
    /// Gives the control back to the loop, which goes on at the step `at`.
    #[inline(always)]
    fn leave(&mut self, at: u32, current: i32, flow: Flow) -> Flow {
        (self.at, self.current) = (at, current);
        flow
    }

    /// The way on to the step `to`.
    ///
    /// A step that goes to the one after it says `pc + 1`: then the CPU knows the next step before
    /// the loads of this one are done. So a step takes a branch to its likely way, and does not
    /// compute the name of the next step.
    #[inline(always)]
    fn go(&mut self, to: u32, s: &'a [C], current: i32) -> Flow {
        if THREADED {
            match self.steps.get(to as usize) {
                Some(step) => (step.run)(self, step, s, current, to),
                None => Flow::Broken,
            }
        } else {
            self.leave(to, current, Flow::Next)
        }
    }

    /// The way on of a step with a [`Way`].
    #[inline(always)]
    fn on<const WAY: u8>(&mut self, step: &'a Step<C>, s: &'a [C], current: i32, pc: u32) -> Flow {
        if WAY == NEAR {
            return self.go(pc + 1, s, current);
        }
        if WAY == TICK && self.tick() {
            return self.leave(step.next.into(), current, Flow::Poll);
        }
        self.go(step.next.into(), s, current)
    }

    /// The way that the table of `step` has for a unit. `NEAR`: the way 0, the likely one, is the
    /// step after this one.
    #[inline(always)]
    fn by_table<const NEAR: bool>(
        &mut self,
        step: &'a Step<C>,
        class: u8,
        s: &'a [C],
        current: i32,
        pc: u32,
    ) -> Flow {
        // A branch, and not a load of the way that needs the class: the CPU guesses it.
        match class {
            0 if NEAR => return self.go(pc + 1, s, current),
            0 => return self.go(step.z & 0xffff, s, current),
            1 => return self.go(step.z >> 16, s, current),
            _ => {}
        }
        match self.ways.get(step.y as usize + usize::from(class)) {
            Some(&to) => self.go(to.into(), s, current),
            None => Flow::Broken,
        }
    }

    /// `to` if `yes`, else the step after this one.
    #[inline(always)]
    fn branch(&mut self, yes: bool, to: Name, s: &'a [C], current: i32, pc: u32) -> Flow {
        if yes {
            return self.go(to.into(), s, current);
        }
        self.go(pc + 1, s, current)
    }

    /// [`near_turns`] of the loop `k` of [`Ops::skips`], if its sets are made.
    #[inline(always)]
    fn skip_near(&self, k: u32, s: &[C], current: i32) -> (i32, bool) {
        match self.ops.skips.get(k as usize).and_then(Skip::made) {
            Some(sets) => near_turns(sets, s, current),
            None => (0, false),
        }
    }

    /// The turns of the loop `k` of [`Ops::skips`] from the position on that change nothing, up to
    /// the last one before the end; `None`: a poll ends the run.
    #[inline(always)]
    fn skip(&mut self, k: u32, s: &[C], current: i32) -> Option<i32> {
        let ops = self.ops;
        let Some(sets) = ops.skips[k as usize].now(ops) else {
            return Some(0);
        };
        Some(turns_to_skip::<true, C>(s, sets, current, self.poll)?.unwrap_or(0))
    }

    /// Whether the ticks are at a poll.
    #[inline(always)]
    fn tick(&mut self) -> bool {
        self.left = self.left.wrapping_sub(1);
        self.left == 0
    }

    #[inline(always)]
    fn pop(&mut self) -> Option<i32> {
        self.height = self.height.wrapping_sub(1);
        self.stack.get(self.height).copied()
    }

    /// Writes the registers of `effects`; false if there is no such register.
    #[inline(always)]
    fn write<const ANY: bool>(&mut self, effects: &[Effect], current: i32, height: i32) -> bool {
        for e in effects {
            let v = value::<ANY>(e, current, self.registers, height);
            match self.registers.get_mut(usize::from(e.r)) {
                Some(r) => *r = v,
                None => return false,
            }
        }
        true
    }
}

/// The index of the place `cp` from the position on: past the end for a place that is not in the
/// subject (a subject has less than `i32::MAX` units).
#[inline(always)]
fn place(current: i32, cp: i16) -> usize {
    current.wrapping_add(i32::from(cp)) as u32 as usize
}

/// The `N` units at the index `at` as one word.
#[inline(always)]
fn word<C: Char, const N: usize>(s: &[C], at: usize) -> Option<u32> {
    let units = s.get(at..)?;
    match N {
        1 => units.first().map(|c| c.value()),
        2 => units.first_chunk::<2>().map(C::word2),
        _ => units.first_chunk::<4>().map(C::word4),
    }
}

steps! {
    fn broken(_m, _step, _s, _current, _pc) {
        Flow::Broken
    }

    fn switch[const NEAR: bool](m, step, s, current, pc) {
        let Some(c) = s.get(place(current, step.a)) else {
            return m.go(step.to.into(), s, current);
        };
        let Some(table) = m.tables.get(step.x as usize) else {
            return Flow::Broken;
        };
        m.unit = c.value();
        if is_above(*c) {
            return m.go(step.next.into(), s, current);
        }
        m.by_table::<NEAR>(step, table[low(*c)], s, current, pc)
    }

    fn switch_checked[const NEAR: bool](m, step, s, current, pc) {
        if place(current, step.b) >= s.len() {
            return m.go(step.to.into(), s, current);
        }
        let (Some(c), Some(table)) = (
            s.get(place(current, step.a)),
            m.tables.get(step.x as usize),
        ) else {
            return Flow::Broken;
        };
        m.unit = c.value();
        if is_above(*c) {
            return m.go(step.next.into(), s, current);
        }
        m.by_table::<NEAR>(step, table[low(*c)], s, current, pc)
    }

    /// Up to [`CLASS_TURNS`] turns, then the vector scan.
    fn class_loop[const NEAR: bool](m, step, s, current, pc) {
        // A turn looks at the unit at the position, and needs no other (`Build::chain_with`).
        let (mask, above) = (u32::from(step.a as u16), u32::from(step.b as u16));
        let (Some(table), Some(units)) = (
            m.tables.get(step.x as usize),
            s.get(current as u32 as usize..),
        ) else {
            return Flow::Broken;
        };
        let turns = units.len();
        let mut current = current;
        for c in units.iter().take(turns.min(CLASS_TURNS)) {
            if is_above(*c) {
                if c.value() & mask == above {
                    m.unit = c.value();
                    return m.go(step.next.into(), s, current);
                }
            } else {
                let class = table[low(*c)];
                if class != STAY {
                    m.unit = c.value();
                    return m.by_table::<NEAR>(step, class, s, current, pc);
                }
            }
            current += 1;
        }
        // The last unit that a turn read.
        let last = turns.min(CLASS_TURNS).checked_sub(1);
        if let Some(c) = last.and_then(|last| units.get(last)) {
            m.unit = c.value();
        }
        if turns <= CLASS_TURNS {
            return m.go(step.to.into(), s, current);
        }
        class_loop_far(m, step, s, current, pc)
    }

    /// The rest of a class loop: the vector scan up to the last turn before the end.
    #[inline(never)]
    fn class_loop_far(m, step, s, current, pc) {
        let Some(turns) = m.skip(step.other.into(), s, current) else {
            return Flow::Interrupted;
        };
        if m.tick() {
            return m.leave(pc, current + turns, Flow::Poll);
        }
        m.go(pc, s, current + turns)
    }

    /// A look at each unit if few are left, else the vector scan.
    fn scan_loop[const NEAR: bool](m, step, s, current, pc) {
        let units = turns_of_scan(step, s, current);
        if units.len() > SCAN_ALL {
            return scan_loop_far(m, step, s, current, pc);
        }
        let (Some(scan), Some(table)) = (
            m.ops.scans.get(usize::from(step.other)),
            m.tables.get(step.x as usize),
        ) else {
            return Flow::Broken;
        };
        let mut current = current;
        for c in units {
            if is_above(*c) {
                if step.next != NO_NAME && passes(&scan.until, c.value()) {
                    m.unit = c.value();
                    return m.go(step.next.into(), s, current);
                }
            } else {
                let class = table[low(*c)];
                if class != STAY {
                    m.unit = c.value();
                    return m.by_table::<NEAR>(step, class, s, current, pc);
                }
            }
            current += 1;
        }
        if let Some(last) = units.last() {
            m.unit = last.value();
        }
        m.go(step.to.into(), s, current)
    }

    /// The vector scan, and then the table for the unit that it found.
    #[inline(never)]
    fn scan_loop_far(m, step, s, current, pc) {
        let (Some(scan), Some(table)) = (
            m.ops.scans.get(usize::from(step.other)),
            m.tables.get(step.x as usize),
        ) else {
            return Flow::Broken;
        };
        let mut current = current;
        loop {
            let places = (step.a.into(), step.b.into());
            let Some(end) = run_scan::<true, C>(s, &scan.until, places, current, m.poll) else {
                return Flow::Interrupted;
            };
            m.unit = end.unit;
            current = end.position;
            if !end.hit {
                return m.go(step.to.into(), s, current);
            }
            if !C::ONE_BYTE && end.unit > 0xff {
                if step.next != NO_NAME {
                    return m.go(step.next.into(), s, current);
                }
            } else {
                let class = table[usize::from(end.unit as u8)];
                if class != STAY {
                    return m.by_table::<false>(step, class, s, current, pc);
                }
            }
            // The tests say no. In some texts the next units are like this one.
            current += 1;
            for c in turns_of_scan(step, s, current).iter().take(SCAN_TURNS) {
                if is_above(*c) {
                    if step.next != NO_NAME && passes(&scan.until, c.value()) {
                        break;
                    }
                } else if table[low(*c)] != STAY {
                    break;
                }
                current += 1;
            }
            if m.tick() {
                // The unit that the last turn read, if this is the end.
                m.unit = s.get(place(current, step.a).wrapping_sub(1)).map_or(m.unit, |c| c.value());
                return m.leave(pc, current, Flow::Poll);
            }
        }
    }

    /// A scan that goes on by `other` units. The table has the right entry for each unit, also in
    /// two-byte code: there it is a bit table, which looks at the low 7 bits.
    fn stride_loop[const NEAR: bool](m, step, s, current, pc) {
        let Some(table) = m.tables.get(step.x as usize) else {
            return Flow::Broken;
        };
        let stride = usize::from(step.other);
        let (mut at, end, part) = strides(step, stride, s, current);
        let mut unit = m.unit;
        while let Some(c) = part.get(at) {
            unit = c.value();
            let class = table[low(*c)];
            if class != STAY {
                m.unit = unit;
                return m.by_table::<NEAR>(step, class, s, position(at, step.a), pc);
            }
            at += stride;
        }
        m.unit = unit;
        let current = position(at, step.a);
        if at >= end {
            return m.go(step.to.into(), s, current);
        }
        if m.tick() {
            return m.leave(pc, current, Flow::Poll);
        }
        m.go(pc, s, current)
    }

    fn seek[const N: usize](m, step, s, current, pc) {
        let (Some(table), Some(check)) = (
            m.tables.get(step.x as usize),
            m.code.checks.get(step.y as usize),
        ) else {
            return Flow::Broken;
        };
        let stride = step.z as usize;
        let (mut at, end, part) = strides(step, stride, s, current);
        let mut unit = m.unit;
        while let Some(c) = part.get(at) {
            unit = c.value();
            if table[low(*c)] == STAY {
                at += stride;
                continue;
            }
            let current = position(at, step.a);
            if place(current, check.b) >= s.len() {
                m.unit = unit;
                return m.go(step.other.into(), s, current);
            }
            let Some(word) = word::<C, N>(s, place(current, check.a)) else {
                return Flow::Broken;
            };
            unit = word;
            if !check.fails.passes(word) {
                m.unit = word;
                return m.go(pc + 1, s, current);
            }
            at += check.by as usize;
        }
        m.unit = unit;
        let current = position(at, step.a);
        if at >= end {
            return m.go(step.to.into(), s, current);
        }
        if m.tick() {
            return m.leave(pc, current, Flow::Poll);
        }
        m.go(pc, s, current)
    }

    fn load_test[const N: usize](m, step, s, current, pc) {
        if place(current, step.b) >= s.len() {
            return m.go(step.to.into(), s, current);
        }
        let Some(unit) = word::<C, N>(s, place(current, step.a)) else {
            return Flow::Broken;
        };
        m.unit = unit;
        let yes = (unit & step.x).wrapping_sub(step.y) <= step.z;
        m.branch(yes, step.other, s, current, pc)
    }

    fn load_tests[const N: usize](m, step, s, current, pc) {
        if place(current, step.b) >= s.len() {
            return m.go(step.to.into(), s, current);
        }
        let Some(unit) = word::<C, N>(s, place(current, step.a)) else {
            return Flow::Broken;
        };
        m.unit = unit;
        for test in m.code.tests_of(step) {
            if test.passes(unit) {
                return m.go(test.to.into(), s, current);
            }
        }
        m.go(pc + 1, s, current)
    }

    fn tests(m, step, s, current, pc) {
        for test in m.code.tests_of(step) {
            if test.passes(m.unit) {
                return m.go(test.to.into(), s, current);
            }
        }
        m.go(pc + 1, s, current)
    }

    fn in_table(m, step, s, current, pc) {
        let Some(&table) = m.ops.tables.get(step.x as usize) else {
            return Flow::Broken;
        };
        m.branch(bit_of(m.unit, table), step.to, s, current, pc)
    }

    fn other_test(m, step, s, current, pc) {
        let yes = match m.ops.steps.get(step.x as usize).map(|step| step.op) {
            Some(Op::NotInClass(set)) => !check_special_class_ranges::<C>(m.unit, set),
            Some(Op::IsNotAfterMinusAnd { c, minus, mask }) => {
                m.unit.wrapping_sub(minus.into()) & u32::from(mask) != u32::from(c)
            }
            _ => return Flow::Broken,
        };
        m.branch(yes, step.to, s, current, pc)
    }

    fn advance[const WAY: u8](m, step, s, current, pc) {
        m.on::<WAY>(step, s, current.wrapping_add(step.y as i32), pc)
    }

    fn push[const WAY: u8](m, step, s, current, pc) {
        let Some(top) = m.stack.get_mut(m.height) else {
            return m.leave(pc, current, Flow::Grow);
        };
        *top = (current & step.z as i32).wrapping_add(step.x as i32);
        m.height += 1;
        m.on::<WAY>(step, s, current.wrapping_add(step.y as i32), pc)
    }

    fn write[const WAY: u8](m, step, s, current, pc) {
        let Some(r) = m.registers.get_mut(usize::from(step.other)) else {
            return Flow::Broken;
        };
        *r = (current & step.z as i32).wrapping_add(step.x as i32);
        m.on::<WAY>(step, s, current.wrapping_add(step.y as i32), pc)
    }

    /// A block of `P` pushes and `W` writes.
    fn small_block[const P: usize, const W: usize, const ANY: bool, const WAY: u8](m, step, s, current, pc) {
        let effects = m.code.effects.get(step.x as usize..);
        let Some((push, rest)) = effects.and_then(|e| e.split_first_chunk::<P>()) else {
            return Flow::Broken;
        };
        let Some(write) = rest.first_chunk::<W>() else {
            return Flow::Broken;
        };
        let height = m.height as i32;
        let room = m.stack.get_mut(m.height..);
        let Some(room) = room.and_then(|room| room.first_chunk_mut::<P>()) else {
            return m.leave(pc, current, Flow::Grow);
        };
        for i in 0..P {
            room[i] = value::<ANY>(&push[i], current, m.registers, height);
        }
        m.height += P;
        if !m.write::<ANY>(write, current, height) {
            return Flow::Broken;
        }
        m.on::<WAY>(step, s, current.wrapping_add(step.y as i32), pc)
    }

    /// Any other block.
    fn block[const WAY: u8](m, step, s, current, pc) {
        let (from, pushes) = (step.x as usize, step.pushes());
        let Some(effects) = m.code.effects.get(from..from + pushes + step.writes()) else {
            return Flow::Broken;
        };
        let Some(room) = m.stack.get_mut(m.height..m.height + pushes) else {
            return m.leave(pc, current, Flow::Grow);
        };
        let height = m.height as i32;
        let (push, write) = effects.split_at(pushes);
        for (e, to) in push.iter().zip(room) {
            *to = value::<true>(e, current, m.registers, height);
        }
        m.height += pushes;
        if !m.write::<true>(write, current, height) {
            return Flow::Broken;
        }
        m.on::<WAY>(step, s, current.wrapping_add(step.y as i32), pc)
    }

    /// The writes from `x` on, and the end.
    fn write_and_succeed(m, step, _s, current, _pc) {
        let from = step.x as usize;
        let effects = m.code.effects.get(from..from + step.writes());
        if m.write::<false>(effects.unwrap_or(&[]), current, 0) {
            Flow::Match
        } else {
            Flow::Broken
        }
    }

    fn backtrack(m, _step, s, current, _pc) {
        let Some(to) = m.pop() else {
            return Flow::Broken;
        };
        if m.tick() {
            return m.leave(to as u32, current, Flow::Poll);
        }
        m.go(to as u32, s, current)
    }

    fn succeed(_m, _step, _s, _current, _pc) {
        Flow::Match
    }

    fn fail(_m, _step, _s, _current, _pc) {
        Flow::NoMatch
    }

    fn fixed_length_loop(m, step, s, current, pc) {
        let Some(top) = m.pop() else {
            return Flow::Broken;
        };
        if current == top {
            return m.go(step.to.into(), s, current);
        }
        m.height += 1;
        m.go(pc + 1, s, current)
    }

    /// `N`: the units that the look loads, or 0 for one unit and a table.
    fn back_off[const N: usize](m, step, s, current, pc) {
        let (Some(look), Some(&top)) = (
            m.steps.get(usize::from(step.other)),
            m.stack.get(m.height.wrapping_sub(1)),
        ) else {
            return Flow::Broken;
        };
        let (mut current, mut unit) = (current, m.unit);
        for _ in 0..BACK_TURNS {
            if current == top {
                m.height -= 1;
                m.unit = unit;
                return m.go(step.to.into(), s, current);
            }
            current = current.wrapping_add(step.y as i32);
            let Some(next) = comes_back::<C, N>(m.tables, look, step.z, s, current) else {
                // The look runs as it is.
                m.unit = unit;
                if m.tick() {
                    return m.leave(step.other.into(), current, Flow::Poll);
                }
                return m.go(step.other.into(), s, current);
            };
            unit = next;
        }
        m.unit = unit;
        if m.tick() {
            return m.leave(pc, current, Flow::Poll);
        }
        m.go(pc, s, current)
    }

    fn pop_position(m, _step, s, _current, pc) {
        let Some(current) = m.pop() else {
            return Flow::Broken;
        };
        m.go(pc + 1, s, current)
    }

    fn pop_register(m, step, s, current, pc) {
        let (Some(v), Some(r)) = (m.pop(), m.registers.get_mut(step.x as usize)) else {
            return Flow::Broken;
        };
        *r = v;
        m.go(pc + 1, s, current)
    }

    fn register_to_position(m, step, s, _current, pc) {
        let Some(&current) = m.registers.get(step.x as usize) else {
            return Flow::Broken;
        };
        m.go(pc + 1, s, current)
    }

    fn register_to_stack(m, step, s, current, pc) {
        let Some(&height) = m.registers.get(step.x as usize) else {
            return Flow::Broken;
        };
        // The stack only gets lower.
        if height as u32 as usize > m.height {
            return Flow::Broken;
        }
        m.height = height as usize;
        m.go(pc + 1, s, current)
    }

    /// `to` if the register is less than `y` (`LESS`), or if it is not.
    fn register_less[const LESS: bool](m, step, s, current, pc) {
        let Some(&v) = m.registers.get(step.x as usize) else {
            return Flow::Broken;
        };
        m.branch((v < step.y as i32) == LESS, step.to, s, current, pc)
    }

    /// Adds `a` to the register, moves the position by `z`, then as [`register_less`].
    /// With `TICK` the way `to` is a tick.
    fn count[const LESS: bool, const TICK: bool](m, step, s, current, pc) {
        let Some(r) = m.registers.get_mut(step.x as usize) else {
            return Flow::Broken;
        };
        let v = r.wrapping_add(step.a.into());
        *r = v;
        let current = current.wrapping_add(step.z as i32);
        let yes = (v < step.y as i32) == LESS;
        if TICK && yes && m.tick() {
            return m.leave(step.to.into(), current, Flow::Poll);
        }
        m.branch(yes, step.to, s, current, pc)
    }

    fn register_is_position(m, step, s, current, pc) {
        let Some(&v) = m.registers.get(step.x as usize) else {
            return Flow::Broken;
        };
        m.branch(v == current, step.to, s, current, pc)
    }

    /// `to` if the place `a` is the start (`YES`), or if it is not.
    fn at_start[const YES: bool](m, step, s, current, pc) {
        m.branch((place(current, step.a) == 0) == YES, step.to, s, current, pc)
    }

    fn outside(m, step, s, current, pc) {
        m.branch(place(current, step.a) >= s.len(), step.to, s, current, pc)
    }

    fn skip(m, step, s, current, pc) {
        let (turns, done) = m.skip_near(step.x, s, current);
        if done {
            return m.go(pc + 1, s, current + turns);
        }
        skip_more(m, step, s, current + turns, pc)
    }

    /// The same with the vector scan.
    #[inline(never)]
    fn skip_more(m, step, s, current, pc) {
        let Some(turns) = m.skip(step.x, s, current) else {
            return Flow::Interrupted;
        };
        m.go(pc + 1, s, current + turns)
    }

    fn skip_back(m, step, s, current, _pc) {
        let Some(turns) = m.skip(step.x, s, current + 1) else {
            return Flow::Interrupted;
        };
        // The last one runs: it writes the registers.
        m.go(step.to.into(), s, current + turns.max(1))
    }

    fn scan(m, step, s, current, pc) {
        let Some(scan) = m.ops.scans.get(step.x as usize) else {
            return Flow::Broken;
        };
        let Some((hit, current, unit)) = scan_step(scan, s, current, m.unit, m.poll) else {
            return Flow::Interrupted;
        };
        m.unit = unit;
        m.branch(!hit, step.to, s, current, pc)
    }

    fn masked[const THREE: bool](m, step, s, current, pc) {
        let k = step.x as usize;
        let end = if THREE {
            masked3_step(&m.ops.masked3[k], s, current, m.unit, m.poll)
        } else {
            masked_step(&m.ops.masked[k], s, current, m.unit, m.poll)
        };
        let Some((hit, current, unit)) = end else {
            return Flow::Interrupted;
        };
        m.unit = unit;
        match hit {
            Some(hit) => m.go(m.ways[step.y as usize + hit].into(), s, current),
            None => m.go(pc + 1, s, current),
        }
    }

    fn position_from_end(m, step, s, current, pc) {
        let (by, length) = (i32::from(step.a), s.len() as i32);
        let mut current = current;
        if length - current > by {
            current = length.wrapping_sub(by);
            m.unit = at(s, current.wrapping_sub(1));
        }
        m.go(pc + 1, s, current)
    }

    fn to_end(m, step, s, current, _pc) {
        let current = if place(current, step.a) < s.len() {
            s.len() as i32 - i32::from(step.a)
        } else {
            current
        };
        m.go(step.to.into(), s, current)
    }

    fn not_back_ref(m, step, s, current, pc) {
        let Op::NotBackRef { r, case, backward } = m.ops.steps[step.x as usize].op else {
            return Flow::Broken;
        };
        let r = usize::from(r);
        let from = m.registers[r];
        let len = m.registers[r + 1].wrapping_sub(from);
        // A group that is not set, or empty, matches nothing.
        if from < 0 || len <= 0 {
            return m.go(pc + 1, s, current);
        }
        let here = i64::from(current) - if backward { i64::from(len) } else { 0 };
        let fits = here >= 0 && here + i64::from(len) <= s.len() as i64;
        let equal = fits && {
            let (from, here, len) = (from as usize, here as usize, len as usize);
            match case {
                // A quote, most of the time.
                Case::Exact if len == 1 => s[from] == s[here],
                Case::Exact => back_ref_matches(s, from, here, len),
                Case::Ignore => back_ref_matches_no_case(s, from, here, len, false),
                Case::IgnoreUnicode => back_ref_matches_no_case(s, from, here, len, true),
            }
        };
        if !equal {
            return m.go(step.to.into(), s, current);
        }
        m.go(pc + 1, s, here as i32 + if backward { 0 } else { len })
    }
}

impl<C: Char> Fused<C> {
    /// The tests of the step.
    #[inline(always)]
    fn tests_of(&self, step: &Step<C>) -> &[Test] {
        let from = step.x as usize;
        let tests = self.tests.get(from..from + step.z as usize);
        tests.unwrap_or(&[])
    }
}

/// The units that the step `look` loads at the position `current`, if it goes back to the
/// [`Kind::BackOff`] step with this `z`.
#[inline(always)]
fn comes_back<C: Char, const N: usize>(
    tables: &[[u8; 256]],
    look: &Step<C>,
    z: u32,
    s: &[C],
    current: i32,
) -> Option<u32> {
    if place(current, look.b) >= s.len() {
        return None;
    }
    if N > 0 {
        let units = word::<C, N>(s, place(current, look.a))?;
        let passes = (units & look.x).wrapping_sub(look.y) <= look.z;
        return (u32::from(passes) == z).then_some(units);
    }
    let c = *s.get(place(current, look.a))?;
    let back = if is_above(c) {
        z >> 8 != 0
    } else {
        u32::from(tables.get(look.x as usize)?[low(c)]) == z & 0xff
    };
    back.then_some(c.value())
}

/// The turns of a loop with the stop units `sets` that change nothing, as far as a look at some units one
/// by one goes, and whether that is all of them: the next turn has a stop unit, or is the last one before
/// the end.
#[inline(always)]
fn near_turns<C: Char>(sets: &Sets, s: &[C], current: i32) -> (i32, bool) {
    let turns = s.len() as i32 - sets.bounds - current - 1;
    if turns <= 0 {
        return (0, true);
    }
    let look = match &sets.second {
        _ if turns <= SKIP_ALL => turns,
        None => SKIP_TURNS,
        Some(_) => SKIP_TURNS_2,
    };
    let view = |place: i32| s.get((current + place) as usize..)?.get(..look as usize);
    let (first, set) = (view(sets.first.0).unwrap_or(&[]), &sets.first.1);
    match &sets.second {
        None => {
            for (i, c) in first.iter().enumerate() {
                if set.has(c.value()) {
                    return (i as i32, true);
                }
            }
        }
        Some((place, b)) => {
            for (i, (c, d)) in first.iter().zip(view(*place).unwrap_or(&[])).enumerate() {
                if set.has(c.value()) && b.has(d.value()) {
                    return (i as i32, true);
                }
            }
        }
    }
    (look, look == turns)
}

/// The units that the turns of the scan of `step` from the position `current` on look at.
#[inline(always)]
fn turns_of_scan<'a, C: Char>(step: &Step<C>, s: &'a [C], current: i32) -> &'a [C] {
    // The place `b` is not before the place `a`.
    let end = s
        .len()
        .saturating_sub((i32::from(step.b) - i32::from(step.a)) as usize);
    s[..end].get(place(current, step.a)..).unwrap_or(&[])
}

/// For a scan that goes on by `stride` units: the index of the first unit to look at, the end of
/// such indexes, and the subject up to there, or up to where the next tick is due. The place `b` of a
/// turn is in the subject if its place `a`, which is not after it, is before that end: one check for both.
#[inline(always)]
fn strides<'a, C: Char>(
    step: &Step<C>,
    stride: usize,
    s: &'a [C],
    current: i32,
) -> (usize, usize, &'a [C]) {
    let gap = i32::from(step.b).wrapping_sub(step.a.into()) as u32 as usize;
    let end = s.len().saturating_sub(gap);
    let at = place(current, step.a);
    (at, end, &s[..end.min(at + STRIDES * stride)])
}

/// The position of a turn that looks at the index `at`, which is its place `a`.
#[inline(always)]
fn position(at: usize, a: i16) -> i32 {
    (at as i32).wrapping_sub(a.into())
}

/// Whether a table has no entry for the unit.
#[inline(always)]
fn is_above<C: Char>(c: C) -> bool {
    !C::ONE_BYTE && c.value() > 0xff
}

/// The place of the unit in a table: its low byte.
#[inline(always)]
fn low<C: Char>(c: C) -> usize {
    usize::from(c.value() as u8)
}

/// The value of an effect (`ANY`: it may read a register or the height of the stack). A block reads
/// each register before it writes it: the pushes come first, and the only register that a write
/// reads is its own.
#[inline(always)]
fn value<const ANY: bool>(e: &Effect, current: i32, registers: &[i32], height: i32) -> i32 {
    let from = match e.from {
        Source::Register(r) if ANY => registers.get(usize::from(r)).copied().unwrap_or(0),
        Source::Height if ANY => height,
        Source::Step if ANY => 0,
        _ => return e.simple(current),
    };
    from.wrapping_add(e.k)
}

/// The entries of a new stack.
const FIRST_ENTRIES: usize = 256;

/// More room for `need` entries; false at the limit.
#[cold]
#[inline(never)]
fn grow(stack: &mut Vec<i32>, need: usize, limit: usize) -> bool {
    if need > limit {
        return false;
    }
    let len = (stack.len() * 2).max(FIRST_ENTRIES).max(need);
    stack.resize(len.min(limit), 0);
    true
}

/// `run_ops` on the fused form `code` of `ops`: the same outcome and the same registers. `stack` is
/// memory that this function may use, kept from one exec to the next.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(super) fn run<C: Char>(
    code: &Fused<C>,
    ops: &Ops,
    subject: &[C],
    start: usize,
    registers: &mut Vec<i32>,
    stack: &mut Vec<i32>,
    limits: Limits,
    poll: &mut dyn FnMut() -> bool,
) -> Outcome {
    assert_eq!(ops.one_byte, C::ONE_BYTE, "the code is for this unit type");
    assert!(start <= subject.len(), "the start is in the subject");
    assert!(
        subject.len() < i32::MAX as usize,
        "a subject shorter than i32::MAX units"
    );
    unset(registers, ops.registers as usize);
    // V8 MatchInternal: the unit before the start, '\n' at 0.
    let mut unit = match start.checked_sub(1) {
        Some(before) => subject[before].value(),
        None => u32::from(b'\n'),
    };
    let limit = limits.stack_entries;
    let (mut at, mut current, mut height, mut left) = (0, start as i32, 0, POLL_INTERVAL);
    // One turn, and one more for each new stack.
    loop {
        let room = stack.len().min(limit);
        let mut m = Machine {
            steps: &code.steps,
            tables: &code.tables,
            ways: &code.ways,
            code,
            ops,
            registers: &mut registers[..],
            stack: &mut stack[..room],
            height,
            left,
            poll: &mut *poll,
            at,
            current,
            unit,
        };
        let pushes = loop {
            let pc = m.at;
            let step = &code.steps[pc as usize];
            debug_assert!(
                (0..=subject.len() as i32).contains(&m.current),
                "the position {} left the subject",
                m.current
            );
            let current = m.current;
            match (step.run)(&mut m, step, subject, current, pc) {
                Flow::Next => {}
                Flow::Poll => {
                    m.left = POLL_INTERVAL;
                    if (m.poll)() {
                        return Outcome::Interrupted;
                    }
                }
                Flow::Grow => {
                    let step = &code.steps[m.at as usize];
                    break if step.kind == Kind::Push {
                        1
                    } else {
                        step.pushes()
                    };
                }
                Flow::Interrupted => return Outcome::Interrupted,
                Flow::Match => return Outcome::Match,
                Flow::NoMatch => return Outcome::NoMatch,
                Flow::Broken => panic!("the fused form is broken at the step {}", m.at),
            }
        };
        debug_assert!(pushes <= MAX_PUSHES);
        (at, current, height, left, unit) = (m.at, m.current, m.height, m.left, m.unit);
        if !grow(stack, height + pushes, limit) {
            return Outcome::StackOverflow;
        }
    }
}
