//! What a machine-code backend (RX2, the crate `ep9_rx2`) needs from this one. It turns the steps
//! of the interpreter into machine code, one by one, so both run the same program: the same
//! fused loops, the same stack entries, the same registers.
//!
//! ```text
//! Regex::exec_registers_with(seat), Made::exec_each(seat)   (T0 has no seat)
//!   text search | build of the form | quick check          as with no seat
//!   seat.exec(steps, subject, start, ..) -> Some(outcome)   the machine code ran
//!                                        -> None            the interpreter runs this exec
//!
//! machine code  --calls-->  scan, scan_masked, skip, skip_back, back_ref   (here, safe code)
//! ```
//!
//! The functions here do the part of a step that is not worth machine code of its own: the vector
//! scans and the compares of a back reference. Each one takes the position and gives the new one,
//! with the rules of the step in `run_ops`.

use super::{
    BIT_TABLE_BYTES, BacktrackStack, Char, Limits, Outcome, SCAN_POLL_UNITS, ScanOutcome,
    back_ref_matches, back_ref_matches_no_case, fast_scan_range, find, run_ops, scan_chunked,
    skip::Sets, skip_turns,
};
use crate::regex::Subject;

pub use super::decode::{Case, Masked, Masked3, Op, Ops, Scan, Step, To, Until};
pub use super::fused::Hot;

/// Another way to run the steps of a program: `None` when the interpreter must run this exec
/// from the start.
pub trait Seat {
    /// Runs `ops` on `subject` from `start`, which is in the subject. As the interpreter: the caller
    /// polled just now, `poll` is for the loops, and on a match `registers` holds the capture registers first.
    /// `stack` is memory that the seat may use, kept from one exec to the next.
    ///
    /// After a match `each` gets `registers`, and says where the next exec of the same subject
    /// starts, or `None` to stop with the match (`Made::exec_each`). It can put another buffer in
    /// `registers`. So a `None` of this function is about the last exec only: the one at the start,
    /// or the one that `each` asked for last.
    #[allow(clippy::too_many_arguments)]
    fn exec(
        &self,
        ops: &Ops,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        stack: &mut Vec<i32>,
        poll: &mut dyn FnMut() -> bool,
        each: &mut impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Option<Outcome>;

    /// Whether this seat may still compile machine code for this subject form. When `false`,
    /// the interpreter is free to build its fused form (`Hot`).
    #[inline(always)]
    fn will_compile(&self, _one_byte: bool) -> bool {
        true
    }
}

/// No seat: the interpreter runs each exec.
#[derive(Clone, Copy, Debug)]
pub enum NoSeat {}

impl Seat for NoSeat {
    #[inline(always)]
    fn exec(
        &self,
        _: &Ops,
        _: Subject<'_>,
        _: usize,
        _: &mut Vec<i32>,
        _: &mut Vec<i32>,
        _: &mut dyn FnMut() -> bool,
        _: &mut impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Option<Outcome> {
        match *self {}
    }
}

impl Ops {
    /// The load at the head of the loop [`Op::SkipLoad`] `(i)`.
    #[must_use]
    pub fn skip_load(&self, i: u32) -> Op {
        self.skips[i as usize].op
    }

    /// Whether [`skip`] (or [`skip_back`]) can jump over turns of the loop `i`. This makes the
    /// sets of the loop, which the interpreter makes after some visits.
    #[must_use]
    pub fn can_skip(&self, i: u32) -> bool {
        self.skips[i as usize].now(self).is_some()
    }
}

/// Where a scan ended. The position is after the turns, `unit` is the last one that it read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scanned {
    /// The scan stopped at a unit that passes the test; else the subject ended.
    pub hit: bool,
    /// The new position.
    pub position: i32,
    /// The loaded unit.
    pub unit: u32,
}

/// Runs `$body` with the units of `$subject` as `$units`.
macro_rules! on_units {
    ($subject:expr, |$units:ident| $body:expr) => {
        match $subject {
            Subject::Latin1($units) => $body,
            Subject::Utf16($units) => $body,
        }
    };
}

/// The interpreter on these steps, for a test that compares (no poll at the entry): `registers` has all registers of the
/// program after a match, not only those of the captures.
///
/// # Panics
///
/// If `ops` is for the other form of subjects, or `start` is not in the subject.
pub fn interpret(
    ops: &Ops,
    subject: Subject<'_>,
    start: usize,
    registers: &mut Vec<i32>,
    stack: &mut BacktrackStack,
    limits: Limits,
    poll: &mut dyn FnMut() -> bool,
) -> Outcome {
    on_units!(subject, |units| run_ops(
        ops, units, start, registers, stack, limits, poll
    ))
}

/// Whether [`scan`] takes a scan with these operands ([`Scan::cp`], [`Scan::by`],
/// [`Scan::bounds`]): one unit at a time, and no read outside the part that the bounds check
/// covers.
#[must_use]
pub const fn can_scan(cp: i32, by: i32, bounds: i32) -> bool {
    by == 1 && 0 <= cp && cp <= bounds
}

/// The rest of the scan [`Op::Scan`] `(i)` from the position `current`; `None`: `poll` ends the
/// run.
///
/// # Panics
///
/// If [`can_scan`] is false for it, or `current` is not in the subject.
#[inline]
pub fn scan(
    ops: &Ops,
    i: u32,
    subject: Subject<'_>,
    current: i32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<Scanned> {
    let s = &ops.scans[i as usize];
    on_units!(subject, |units| run_scan::<false, _>(
        units,
        &s.until,
        (s.cp, s.bounds),
        current,
        poll
    ))
}

/// The rest of the first scan (the bit table) of [`Op::Masked3`] `(i)`, as [`scan`].
///
/// # Panics
///
/// As [`scan`].
#[inline]
pub fn scan_masked(
    ops: &Ops,
    i: u32,
    subject: Subject<'_>,
    current: i32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<Scanned> {
    let m = &ops.masked3[i as usize];
    let until = Until::InTable(m.table);
    on_units!(subject, |units| run_scan::<false, _>(
        units,
        &until,
        (m.table_cp, m.table_cp),
        current,
        poll
    ))
}

/// The most turns with no poll among them.
const NEAR: usize = SCAN_POLL_UNITS as usize - 1;

/// The units from `current + place` on that the next turns look at, at most [`NEAR`], for a loop that
/// needs the place `bounds` too and leaves the last `keep` turns alone. `None`: not one turn.
#[inline(always)]
fn near<C: Char>(subject: &[C], current: i32, place: i32, bounds: i32, keep: i64) -> Option<&[C]> {
    let turns = subject.len() as i64 - i64::from(bounds) - i64::from(current) - keep;
    if turns < 1 {
        return None;
    }
    let from = usize::try_from(current.wrapping_add(place)).ok()?;
    subject.get(from..)?.get(..NEAR.min(turns as usize))
}

/// `POLL`: with a poll after [`NEAR`] units, not only in the part after them.
#[inline(always)]
pub(super) fn run_scan<const POLL: bool, C: Char>(
    subject: &[C],
    until: &Until,
    (cp, bounds): (i32, i32),
    current: i32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<Scanned> {
    let Some(units) = near(subject, current, cp, bounds, 0) else {
        return run_scan_far(subject, until, (cp, bounds), current, poll);
    };
    let (hit, at) = match find(until, units) {
        Some(at) => (true, at),
        None if units.len() == NEAR => {
            if POLL && poll() {
                return None;
            }
            return run_scan_far(subject, until, (cp, bounds), current + NEAR as i32, poll);
        }
        None => (false, units.len() - 1),
    };
    Some(Scanned {
        hit,
        position: current + at as i32 + i32::from(!hit),
        unit: units[at].value(),
    })
}

/// [`run_scan`] with a poll in it, or with nothing to scan.
#[cold]
#[inline(never)]
fn run_scan_far<C: Char>(
    subject: &[C],
    until: &Until,
    (cp, bounds): (i32, i32),
    current: i32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<Scanned> {
    let length = subject.len() as i32;
    let Some((from, turns)) = fast_scan_range(current, cp, 1, bounds, length) else {
        // Past the end: the scan reads nothing more, so the last unit stays.
        let last = current + cp - 1;
        assert!(can_scan(cp, 1, bounds) && (0..=length).contains(&current));
        return Some(Scanned {
            hit: false,
            position: current,
            unit: usize::try_from(last).map_or(u32::from(b'\n'), |i| subject[i].value()),
        });
    };
    let (hit, by, unit) = match scan_chunked(subject, from, turns, poll, |c| find(until, c)) {
        ScanOutcome::Match(by, unit) => (true, by, unit),
        ScanOutcome::NoMatch(by, unit) => (false, by, unit),
        ScanOutcome::Interrupted => return None,
    };
    Some(Scanned {
        hit,
        position: current + by,
        unit,
    })
}

/// The position `current` at the head of the loop [`Op::SkipLoad`] `(i)`, moved over the turns
/// that change nothing; `None`: `poll` ends the run.
#[inline]
pub fn skip(
    ops: &Ops,
    i: u32,
    subject: Subject<'_>,
    current: i32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<i32> {
    let turns = turns_of(ops, i, subject, current, poll)?;
    Some(current + turns.unwrap_or(0))
}

/// The position after the step back of the loop [`Op::SkipBack`] `(i)` and the turns after it that
/// change nothing. `current` is the position with the step back done. The last such turn still has
/// to run: it writes the registers.
#[inline]
pub fn skip_back(
    ops: &Ops,
    i: u32,
    subject: Subject<'_>,
    current: i32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<i32> {
    let turns = turns_of(ops, i, subject, current, poll)?;
    Some(current + turns.map_or(0, |turns| turns.max(1) - 1))
}

/// The turns from `current` on that change nothing, but not the last one before the end;
/// `Some(None)` when there is nothing to skip.
#[inline(always)]
fn turns_of(
    ops: &Ops,
    i: u32,
    subject: Subject<'_>,
    current: i32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<Option<i32>> {
    let Some(sets) = ops.skips[i as usize].now(ops) else {
        return Some(None);
    };
    on_units!(subject, |units| turns_to_skip::<false, _>(
        units, sets, current, poll
    ))
}

/// [`turns_of`] with the sets of the loop, and `POLL` as in [`run_scan`].
#[inline(always)]
pub(super) fn turns_to_skip<const POLL: bool, C: Char>(
    subject: &[C],
    sets: &Sets,
    current: i32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<Option<i32>> {
    match turns_near(subject, sets, current) {
        None => Some(None),
        Some(turns) if turns < NEAR as i32 => Some(Some(turns)),
        Some(turns) => {
            if POLL && poll() {
                return None;
            }
            let more = turns_far(sets, subject, current + turns, poll)?;
            Some(Some(turns + more.unwrap_or(0)))
        }
    }
}

/// The turns to skip, as far as [`NEAR`]; `None`: nothing to skip.
#[inline(always)]
fn turns_near<C: Char>(subject: &[C], sets: &Sets, current: i32) -> Option<i32> {
    let first = near(subject, current, sets.first.0, sets.bounds, 1)?;
    let found = match &sets.second {
        None => C::find_in_set(first, &sets.first.1),
        Some((place, set)) => {
            let second = near(subject, current, *place, sets.bounds, 1)?;
            C::find_in_sets(first, second, &sets.first.1, set)
        }
    };
    Some(found.unwrap_or(first.len()) as i32)
}

/// [`turns_of`] with a poll in it, or with nothing to skip.
#[cold]
#[inline(never)]
fn turns_far<C: Char>(
    sets: &Sets,
    subject: &[C],
    current: i32,
    poll: &mut dyn FnMut() -> bool,
) -> Option<Option<i32>> {
    let turns = subject.len() as i32 - sets.bounds - current - 1;
    if turns <= 0 {
        return Some(None);
    }
    Some(Some(
        skip_turns(subject, current, turns as usize, sets, poll)? as i32,
    ))
}

/// The position after the back reference to the span `from..end` of the registers, or `None` when
/// the text here is not the same. A group that is not set, or empty, matches and moves nothing.
#[must_use]
pub fn back_ref(
    subject: Subject<'_>,
    (from, end): (i32, i32),
    case: Case,
    backward: bool,
    current: i32,
) -> Option<i32> {
    let len = end.wrapping_sub(from);
    if from < 0 || len <= 0 {
        return Some(current);
    }
    let here = i64::from(current) - if backward { i64::from(len) } else { 0 };
    if here < 0 || here + i64::from(len) > subject.len() as i64 {
        return None;
    }
    let (from, at, n) = (from as usize, here as usize, len as usize);
    let equal = on_units!(subject, |units| match case {
        Case::Exact => back_ref_matches(units, from, at, n),
        Case::Ignore => back_ref_matches_no_case(units, from, at, n, false),
        Case::IgnoreUnicode => back_ref_matches_no_case(units, from, at, n, true),
    });
    equal.then_some(here as i32 + if backward { 0 } else { len })
}

/// The 128 bytes of a bit table: byte `c` is 1 if the bit of `c` is set.
#[must_use]
pub fn table_bytes(table: &[u8; BIT_TABLE_BYTES]) -> [u8; 128] {
    std::array::from_fn(|c| (table[c >> 3] >> (c & 7)) & 1)
}
