//! ep9_aot: the step of the AOT build that looks at the whole program (H30: the producer of HINTED facts).
//!
//! ```text
//!  units of the program (bytecode) ──> [`link`] ──> facts of each unit ──> ep9_opt
//!      1. tables        `program.rs`  numbers for functions, names, scopes, module bindings
//!      2. rounds        `walk.rs`     values flow from the lines to the cells of `heap.rs`, until nothing changes
//!      3. records       `record.rs`   one more pass writes what T0 would have recorded
//!      2 and 3 again for the code that no line reaches (rule A4)
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | A1 | Each fact is a guess. The code of `ep9_opt` tests it, or has a second path. A wrong or a missing fact changes no result, only speed (the tests in `tests/chaos.rs`) |
//! | A2 | The step reads units only: no source text, no types of TypeScript, no file. The same units give the same bytes, but for a program that the budget stops ([`LinkReport::late`]) |
//! | A3 | The work is linear in the bytecode: at most [`ROUNDS`] and [`REST`] passes, and [`LinkOptions::budget`] ends the rounds of a large program. The facts of an early end are guesses as the others |
//! | A4 | A function that no line reaches may run all the same: the step does not follow each value (a table of functions with a key that it does not know, as in a bundle). Such functions get rounds of their own after the records of the others, with parameters that may be anything. They read what the others gave, and change none of it (`Heap::keep`): code that never runs takes no fact away from code that does |
//! | A5 | A round goes over the functions forward, the next one backward, and a function that a line reaches for the first time goes at once. So a value goes through a long chain of calls in few rounds |

mod builtins;
#[doc(hidden)]
pub mod chaos;
pub mod compare;
mod heap;
mod layout;
mod map;
pub mod merge;
mod number;
mod program;
mod record;
mod value;
mod walk;

use std::time::{Duration, Instant};

use ep9_bytecode::VerifiedUnit;
use ep9_facts::FactSnapshot;

use heap::{Heap, Thing};
use program::{Fun, Program};
use record::Recorder;

/// Rule A3: for the code that some line reaches.
pub const ROUNDS: u32 = 12;

/// Rule A3: for the rest of the code.
pub const REST: u32 = 6;

/// One unit of the program, as the resolver of the build found it.
#[derive(Clone, Debug)]
pub struct LinkUnit<'a> {
    /// The unit.
    pub unit: &'a VerifiedUnit,
    /// By module request of the unit: the index of the unit that it names, or `None` for a module
    /// outside of the program (`node:fs`).
    pub imports: Vec<Option<usize>>,
}

/// How far the step may go.
#[derive(Clone, Copy, Debug)]
pub struct LinkOptions {
    /// Rule A3: no new round starts after this time.
    pub budget: Duration,
}

impl Default for LinkOptions {
    fn default() -> LinkOptions {
        LinkOptions {
            budget: Duration::from_secs(5),
        }
    }
}

/// What the step did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkReport {
    /// The functions of the program.
    pub functions: u32,
    /// Those that some line can reach.
    pub reached: u32,
    /// The rounds, without the passes that write the records.
    pub rounds: u32,
    /// True if the last round changed nothing.
    pub complete: bool,
    /// True if the budget ended the rounds. The bytes depend on the speed of the machine then (rule A2).
    pub late: bool,
    /// The records of all units.
    pub records: usize,
    /// The objects of `heap.rs`.
    pub objects: usize,
    /// Its cells.
    pub cells: usize,
}

/// The facts of a program: one snapshot for each unit, in the order of the units.
#[derive(Clone, Debug)]
pub struct LinkFacts {
    /// By unit.
    pub snapshots: Vec<FactSnapshot>,
    /// What the step did.
    pub report: LinkReport,
}

/// The facts of the program `units`, which starts at the unit `entry`.
#[must_use]
pub fn link(units: &[LinkUnit<'_>], entry: usize, options: &LinkOptions) -> LinkFacts {
    let start = Instant::now();
    let fixed = program::fixed_texts();
    let mut h = Heap::new();
    let p = Program::new(units, entry, &fixed, &mut |n| h.cells(n));
    h.start(&p);
    let mut step = Step {
        heads: vec![None; p.functions() as usize],
        done: vec![false; p.functions() as usize],
        p: &p,
        h,
        loops: walk::Loops::default(),
        room: walk::Room::default(),
        end: start.checked_add(options.budget),
        rounds: 0,
        late: false,
    };
    let hashes = units.iter().map(|u| u.unit.content_hash()).collect();
    let sure = if p.dynamic() {
        record::NAMED_ONLY
    } else {
        record::SURE
    };
    let mut recorder = Recorder::new(hashes, sure);
    for part in &p.parts {
        step.h.reach(part.base);
    }
    let mut complete = step.rounds(ROUNDS, false);
    let reached = step.record(&mut recorder, false);
    // Rule A4.
    step.h.keep();
    complete &= step.rounds(REST, true);
    step.record(&mut recorder, true);
    let report = LinkReport {
        functions: p.functions(),
        reached,
        rounds: step.rounds,
        complete,
        late: step.late,
        records: recorder.units.iter().map(FactSnapshot::len).sum(),
        objects: step.h.things.len(),
        cells: step.h.size(),
    };
    LinkFacts {
        snapshots: recorder.units,
        report,
    }
}

/// The rounds and the records of one program.
struct Step<'p, 'a> {
    p: &'p Program<'a>,
    h: Heap,
    loops: walk::Loops,
    room: walk::Room,
    /// By function: its loops ([`walk::loop_heads`]), computed lazily on first walk.
    heads: Vec<Option<Vec<walk::LoopInfo>>>,
    /// By function: it has its records.
    done: Vec<bool>,
    /// Rule A3.
    end: Option<Instant>,
    rounds: u32,
    late: bool,
}

impl Step<'_, '_> {
    fn walk(&mut self, f: Fun, record: Option<&mut Recorder>) {
        let (loops, room) = (&mut self.loops, &mut self.room);
        let heads =
            self.heads[f as usize].get_or_insert_with(|| walk::loop_heads(self.p.function(f)));
        walk::walk(self.p, &mut self.h, loops, room, heads, f, record);
    }

    /// Goes over the functions with no records until nothing changes, at most `most` times. True: nothing
    /// changes any more. `rest`: also over those that no line reaches (rule A4).
    fn rounds(&mut self, most: u32, rest: bool) -> bool {
        (self.h.frozen, self.h.settled) = (false, false);
        let count = self.p.functions();
        for round in 0..most {
            if self.late || rest && self.done.iter().all(|&d| d) {
                return !self.late;
            }
            self.h.round = self.h.round.wrapping_add(1);
            self.h.changed = false;
            for i in 0..count {
                // Rule A5.
                let f = if round % 2 == 1 { count - 1 - i } else { i };
                if self.done[f as usize] {
                    continue;
                }
                if self.h.info(f).reached {
                    self.walk(f, None);
                } else if rest && self.h.known(Thing::Func(f)).is_some() {
                    walk::escape(&mut self.h, f);
                }
                // In the order in which the lines reach them, as `layout.rs` wants it.
                let mut next = 0;
                while let Some(&f) = self.h.fresh.get(next) {
                    self.walk(f, None);
                    next += 1;
                }
                self.h.fresh.clear();
            }
            exports(self.p, &mut self.h);
            self.rounds += 1;
            if !self.h.changed && self.h.settled {
                return true;
            }
            // Rule O6 of `heap.rs`: what has no value now comes from outside.
            self.h.settled |= !self.h.changed;
            self.late = self.end.is_some_and(|end| Instant::now() > end);
        }
        false
    }

    /// Writes the records of each function that some line reaches and that has none yet, and gives their number.
    /// `rest`: of each function.
    fn record(&mut self, recorder: &mut Recorder, rest: bool) -> u32 {
        (self.h.frozen, self.h.settled) = (true, true);
        let mut count = 0;
        for f in 0..self.p.functions() {
            if self.done[f as usize] || !(rest || self.h.info(f).reached) {
                continue;
            }
            self.done[f as usize] = true;
            count += 1;
            recorder.start(self.p, f);
            self.walk(f, Some(recorder));
        }
        count
    }
}

/// The host can call what the entry exports.
fn exports(p: &Program<'_>, h: &mut Heap) {
    let part = &p.parts[p.entry];
    for c in 0..part.export_count {
        for &o in h.read(part.exports + c).objs() {
            if let Thing::Func(f) = h.thing(o) {
                walk::escape(h, f);
            }
        }
    }
}
