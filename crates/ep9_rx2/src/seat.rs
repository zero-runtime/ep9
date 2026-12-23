//! When a program gets machine code, and which exec runs it.
//!
//! ```text
//! exec of a program, for one form (Latin-1 or UTF-16)
//!   has code            -> run it
//!   heat < the limit    -> heat += 1, and 1 for each 256 units that a search may read
//!                          -> the interpreter
//!   the memory is full  -> the program waits: the interpreter, and now and then the isolate asks
//!                          for a GC ([`Isolate::take_gc_request`]), which frees the code of dead programs
//!   else                -> make the code
//!      made             -> run it
//!      it never will    -> the interpreter, for ever
//!      no room          -> the memory is full now
//!      the system: no   -> the interpreter, until the heat is twice as high
//! ```

use std::cell::{Cell, OnceCell, RefCell};
use std::fmt;
use std::rc::Rc;

use ep9_rx1::interpreter::Outcome;
use ep9_rx1::interpreter::native::{Ops, Seat};
use ep9_rx1::{Limits, Subject};

use crate::arena::Arena;
use crate::enter::{Code, NoCode};

/// The heat at which a program gets code. Many programs run a few times only, and to make the code of
/// a small pattern takes about 35 microseconds on linux-x64 (15 on linux-arm64). On texts of 10 to 38
/// units that is what 20 to 500 execs save, by pattern. So this heat is in the middle: the most that a
/// program was seen to lose is 60% of its time, at 200 execs.
pub(crate) const HEAT: u32 = 128;

/// The units that count as one exec. (The interpreter searches with 4 to 12 instructions a unit, so
/// one search of a text of [`HEAT`] times as many units costs what the code costs, or more.)
pub(crate) const UNITS_PER_HEAT: usize = 256;

/// The first exec that waits for room asks for a GC. The next one that asks is this one, then each
/// one with twice the number: so a GC that frees nothing (all programs are alive) comes a few times
/// only, and programs that die later get noticed.
pub(crate) const WAITS_AGAIN: u32 = 1 << 14;

/// What an isolate has for machine code: its memory, and when to make it.
pub struct Isolate {
    arena: Rc<RefCell<Arena>>,
    heat: u32,
    limits: Limits,
    /// The execs that waited for room since code was made.
    waits: Cell<u32>,
    /// Not yet taken ([`Isolate::take_gc_request`]).
    wants_gc: Cell<bool>,
    made: Cell<u32>,
    refused: Cell<u32>,
    retries: Cell<u32>,
    checks: Cell<usize>,
}

/// The counts of an [`Isolate`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Programs (for one form) that got code.
    pub made: u32,
    /// The tries that gave no code (not those that saw a full memory first).
    pub refused: u32,
    /// Execs that the machine code gave back to the interpreter.
    pub retries: u32,
    /// Reads in all the code made with a check that the program has not itself.
    pub checks: usize,
    /// The code bytes in use now.
    pub used: usize,
    /// The chunks of code memory held now.
    pub chunks: usize,
}

impl Isolate {
    /// `forced`: each program gets its code at the first exec (`--force-tier=baseline`).
    #[must_use]
    pub fn new(forced: bool) -> Isolate {
        Isolate::with_limits(forced, Limits::default())
    }

    /// [`Isolate::new`] with a cap for the backtrack stack (tests).
    #[must_use]
    pub fn with_limits(forced: bool, limits: Limits) -> Isolate {
        Isolate {
            arena: Rc::default(),
            heat: if forced { 0 } else { HEAT },
            limits,
            waits: Cell::new(0),
            wants_gc: Cell::new(false),
            made: Cell::new(0),
            refused: Cell::new(0),
            retries: Cell::new(0),
            checks: Cell::new(0),
        }
    }

    /// Whether a hot program found no room and a GC could make some; yes once for each request. While
    /// a request waits, each exec of a program with no room ends with [`Outcome::Interrupted`], though
    /// its poll said no. So the caller must take the request after such an outcome, and run the exec
    /// again.
    #[must_use]
    pub fn take_gc_request(&self) -> bool {
        self.wants_gc.take()
    }

    /// Whether the code memory is full: programs wait for room.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.arena.borrow().is_full()
    }

    /// An exec of a hot program finds no room.
    fn wait(&self) {
        let waits = self.waits.get().saturating_add(1);
        self.waits.set(waits);
        if waits == 1 || waits >= WAITS_AGAIN && waits.is_power_of_two() {
            self.wants_gc.set(true);
        }
    }

    /// The counts now.
    #[must_use]
    pub fn stats(&self) -> Stats {
        let arena = self.arena.borrow();
        Stats {
            made: self.made.get(),
            refused: self.refused.get(),
            retries: self.retries.get(),
            checks: self.checks.get(),
            used: arena.used(),
            chunks: arena.chunks(),
        }
    }
}

impl fmt::Debug for Isolate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.stats().fmt(f)
    }
}

/// The code of one form of a program.
#[derive(Default)]
struct Form {
    code: OnceCell<Box<Code>>,
    heat: Cell<u32>,
    /// The heat of the next try, if there was one; [`u32::MAX`]: none.
    next: Cell<u32>,
}

/// The machine code of one program: the owner of the program keeps it next to it. When it drops,
/// its code memory is free for others.
#[derive(Default)]
pub struct Native {
    forms: [Form; 2],
}

impl Native {
    /// Whether there is code for subjects of this form.
    #[must_use]
    pub fn has_code(&self, one_byte: bool) -> bool {
        self.forms[usize::from(one_byte)].code.get().is_some()
    }
}

impl fmt::Debug for Native {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let has = [self.has_code(true), self.has_code(false)];
        write!(f, "Native {{ one_byte: {}, two_byte: {} }}", has[0], has[1])
    }
}

/// The seat of a program in its isolate. `native` must be of the program that asks: only its owner
/// makes this pair.
#[derive(Clone, Copy, Debug)]
pub struct Exec<'a> {
    /// The isolate.
    pub isolate: &'a Isolate,
    /// The code of the program.
    pub native: &'a Native,
}

impl Exec<'_> {
    /// The code, if this exec makes it; else what [`Seat::exec`] answers.
    #[cold]
    #[inline(never)]
    fn make<'a>(
        &self,
        form: &'a Form,
        ops: &Ops,
        units: usize,
    ) -> Result<&'a Code, Option<Outcome>> {
        // A program with one start (a sticky one) reads a few units of a long subject only.
        let units = if ops.searches { units } else { 0 };
        let more = u32::try_from(units / UNITS_PER_HEAT).unwrap_or(u32::MAX);
        let heat = form.heat.get().saturating_add(more).saturating_add(1);
        form.heat.set(heat);
        let isolate = self.isolate;
        if heat < isolate.heat.max(form.next.get()) || form.next.get() == u32::MAX {
            return Err(None);
        }
        let count = |c: &Cell<u32>| c.set(c.get() + 1);
        // Asked first: to make the code is most of the price.
        let made = match isolate.is_full() {
            true => Err(NoCode::Full),
            false => Code::make(ops, &isolate.arena).inspect_err(|_| count(&isolate.refused)),
        };
        match made {
            Ok((code, checks)) => {
                count(&isolate.made);
                isolate.checks.set(isolate.checks.get() + checks);
                isolate.waits.set(0);
                return Ok(form.code.get_or_init(|| Box::new(code)));
            }
            Err(NoCode::Never) => form.next.set(u32::MAX),
            Err(NoCode::Now) => form.next.set(heat.saturating_mul(2)),
            Err(NoCode::Full) => {
                isolate.wait();
                if isolate.wants_gc.get() {
                    return Err(Some(Outcome::Interrupted));
                }
            }
        }
        Err(None)
    }
}

impl Seat for Exec<'_> {
    #[inline(always)]
    fn exec(
        &self,
        ops: &Ops,
        subject: Subject<'_>,
        start: usize,
        registers: &mut Vec<i32>,
        stack: &mut Vec<i32>,
        poll: &mut dyn FnMut() -> bool,
        each: &mut impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Option<Outcome> {
        let form = &self.native.forms[usize::from(matches!(subject, Subject::Latin1(_)))];
        let code = match form.code.get() {
            Some(code) => code,
            None => match self.make(form, ops, subject.len() - start) {
                Ok(code) => code,
                Err(end) => return end,
            },
        };
        let limits = self.isolate.limits;
        let outcome = code.run(ops, subject, start, registers, stack, limits, poll, each);
        if outcome.is_none() {
            let retries = &self.isolate.retries;
            retries.set(retries.get() + 1);
        }
        outcome
    }
}
