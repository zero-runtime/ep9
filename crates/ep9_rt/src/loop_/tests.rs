//! T1.1: the loop core with no VM (lane L5 design 12.1). A recording [`TurnHost`] and the
//! virtual [`TestClock`]: POLL moves the clock to the next due time, so no test sleeps (but (i),
//! which waits for another thread).

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use super::*;

type Action = Box<dyn FnMut(&Loop)>;

/// Records `name@now` for each task and runs the action of its id, if any.
struct Rec {
    lp: Rc<Loop>,
    clock: TestClock,
    names: HashMap<u32, String>,
    actions: HashMap<u32, Action>,
    log: Vec<String>,
    /// `waiters()` answers 1 this many times.
    waiters: usize,
}

impl Rec {
    fn new() -> Rec {
        let clock = TestClock::new();
        let lp = Rc::new(Loop::new(
            Box::new(clock.clone()),
            Box::new(ParkReactor::new()),
        ));
        Rec {
            lp,
            clock,
            names: HashMap::new(),
            actions: HashMap::new(),
            log: Vec::new(),
            waiters: 0,
        }
    }

    /// A timer named `name`, `delay` ms from now.
    fn timer(&mut self, name: &str, delay: u64) -> u32 {
        let id = self.lp.next_id();
        self.lp.add_timer(id, delay, false);
        self.names.insert(id, name.to_string());
        id
    }

    fn interval(&mut self, name: &str, delay: u64) -> u32 {
        let id = self.lp.next_id();
        self.lp.add_timer(id, delay, true);
        self.names.insert(id, name.to_string());
        id
    }

    fn immediate(&mut self, name: &str) -> u32 {
        let id = self.lp.next_id();
        self.lp.add_immediate(id);
        self.names.insert(id, name.to_string());
        id
    }

    fn on(&mut self, id: u32, f: impl FnMut(&Loop) + 'static) {
        self.actions.insert(id, Box::new(f));
    }

    fn run(&mut self, mode: RunMode) -> Stop {
        let lp = Rc::clone(&self.lp);
        lp.run(self, mode)
    }
}

impl TurnHost for Rec {
    fn run_task(&mut self, task: Task) -> Turn {
        let now = self.clock.now_ms();
        let id = match task {
            Task::Timer(id) | Task::Immediate(id) | Task::Close(id) => id,
            Task::Completion { op, result } => {
                self.log.push(format!("completion {op} {result:?}"));
                return Turn::Continue;
            }
            Task::Drain => {
                self.log.push(format!("drain@{now}"));
                return Turn::Continue;
            }
        };
        let name = self.names.get(&id).cloned().unwrap_or_else(|| "?".into());
        self.log.push(format!("{name}@{now}"));
        if let Some(f) = self.actions.get_mut(&id) {
            f(&self.lp);
        }
        if name == "exit" {
            return Turn::Exit(3);
        }
        Turn::Continue
    }

    fn waiters(&mut self) -> usize {
        usize::from(self.waiters > 0)
    }
}

fn log(r: &Rec) -> String {
    r.log.join(" ")
}

#[test]
fn a_timers_run_by_due_time_then_by_start_order() {
    let mut r = Rec::new();
    r.timer("d5", 5);
    r.timer("d1a", 1);
    r.timer("d3", 3);
    r.timer("d1b", 1);
    r.timer("d0", 0);
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "d0@0 d1a@1 d1b@1 d3@3 d5@5");
}

#[test]
fn b_equal_due_times_keep_the_start_order() {
    let mut r = Rec::new();
    for name in ["a", "b", "c", "d"] {
        r.timer(name, 2);
    }
    r.run(RunMode::Default);
    assert_eq!(log(&r), "a@2 b@2 c@2 d@2");
}

#[test]
fn c_a_timer_set_in_a_callback_runs_in_a_later_iteration() {
    let mut r = Rec::new();
    let a = r.timer("a", 1);
    r.timer("d", 1);
    r.timer("b", 2);
    // `a` sets `c` with delay 1: due at 2, after `b` (set earlier for the same time), and not
    // in the phase that runs `a` and `d`.
    let c = r.lp.next_id();
    r.names.insert(c, "c".into());
    r.on(a, move |lp| lp.add_timer(c, 1, false));
    r.run(RunMode::Default);
    assert_eq!(log(&r), "a@1 d@1 b@2 c@2");
}

#[test]
fn d_a_clear_in_a_callback_stops_a_timer_and_an_immediate() {
    let mut r = Rec::new();
    let a = r.timer("a", 1);
    let same = r.timer("same-phase", 1);
    let later = r.timer("later", 5);
    r.on(a, move |lp| {
        assert!(lp.clear_timer(same));
        assert!(lp.clear_timer(later));
        assert!(!lp.clear_timer(later), "a second clear finds nothing");
    });
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "a@1");
    // An immediate cleared by a timer of the same iteration (TIMERS runs before CHECK).
    let mut r = Rec::new();
    let a = r.timer("a", 0);
    let imm = r.immediate("imm");
    r.on(a, move |lp| assert!(lp.clear_immediate(imm)));
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "a@0");
}

#[test]
fn e_an_interval_runs_again_from_the_start_of_its_run_until_cleared() {
    let mut r = Rec::new();
    let i = r.interval("i", 5);
    r.timer("t12", 12);
    let mut n = 0;
    r.on(i, move |lp| {
        n += 1;
        if n == 3 {
            assert!(lp.clear_timer(i));
        }
    });
    r.run(RunMode::Default);
    assert_eq!(log(&r), "i@5 i@10 t12@12 i@15");
    assert!(!r.lp.timer_live(i));
}

/// JS work before an add (here the virtual clock moves by hand) does not make the timer due
/// early: the delay starts at the add, not at the start of the iteration. The 2 programs are
/// the e2e twins `timers/delay_starts_at_the_call.js` and `timers/work_between_two_timers.js`.
#[test]
fn the_delay_starts_at_the_add_not_at_the_iteration() {
    // Node: `spin(30); setTimeout(t, 10); setImmediate(i)` runs i, then t.
    let mut r = Rec::new();
    r.clock.advance(30);
    r.timer("t10", 10);
    r.immediate("i");
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "i@30 t10@40");
    // Node: `setTimeout(a, 10); spin(30); setTimeout(b, 1)` runs a, then b.
    let mut r = Rec::new();
    r.timer("a", 10);
    r.clock.advance(30);
    r.timer("b", 1);
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "a@30 b@31");
}

/// `work` runs first in the phase at 5 and takes 3 ms, so the interval `i` of the same phase
/// starts at 8 and is due again at 13, after `t11` (node reads the clock just before an
/// interval's callback). A rearm from the phase time (5) would give `i@13 t11@13`.
#[test]
fn an_interval_runs_again_from_the_clock_read_before_its_callback() {
    let mut r = Rec::new();
    let work = r.timer("work", 5);
    let i = r.interval("i", 5);
    r.timer("t11", 11);
    let clock = r.clock.clone();
    r.on(work, move |_| {
        clock.advance(3);
    });
    let mut n = 0;
    r.on(i, move |lp| {
        n += 1;
        if n == 2 {
            assert!(lp.clear_timer(i));
        }
    });
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "work@5 i@8 t11@11 i@13");
}

/// A one-shot callback that runs 15 s and sets no timer (codex r1 F2): `b` (due at 10 s) is
/// late when POLL begins, so POLL does not wait and `b` runs at 15 s. A POLL timeout from the
/// phase time (0) would wait 10 s more: `b@25000`. Node does not wait either.
#[test]
fn poll_counts_its_timeout_from_a_fresh_clock_read() {
    let mut r = Rec::new();
    let a = r.timer("a", 0);
    r.timer("b", 10_000);
    let clock = r.clock.clone();
    r.on(a, move |_| {
        clock.advance(15_000);
    });
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "a@0 b@15000");
}

#[test]
fn f_an_unrefd_timer_does_not_keep_the_loop_alive() {
    let mut r = Rec::new();
    let u = r.timer("unref", 10);
    r.timer("ref", 1);
    assert!(r.lp.set_timer_ref(u, false));
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "ref@1");
    // It runs while another timer keeps the loop alive.
    let mut r = Rec::new();
    let u = r.timer("unref", 10);
    r.timer("ref", 20);
    assert!(r.lp.set_timer_ref(u, false));
    r.run(RunMode::Default);
    assert_eq!(log(&r), "unref@10 ref@20");
    // A ref again keeps it alive.
    let mut r = Rec::new();
    let u = r.timer("unref", 10);
    assert!(r.lp.set_timer_ref(u, false));
    assert!(r.lp.set_timer_ref(u, true));
    r.run(RunMode::Default);
    assert_eq!(log(&r), "unref@10");
    assert!(!r.lp.set_timer_ref(u, false), "the timer ran: not live");
}

#[test]
fn g_immediates_run_in_check_and_one_queued_there_runs_next_iteration() {
    let mut r = Rec::new();
    let x = r.immediate("x");
    r.immediate("y");
    let z = r.lp.next_id();
    r.names.insert(z, "z".into());
    let t = r.lp.next_id();
    r.names.insert(t, "t".into());
    // `x` queues `z` (CHECK of the next iteration) and a timer `t` with delay 0, which the
    // TIMERS phase of the next iteration runs before `z`.
    r.on(x, move |lp| {
        lp.add_immediate(z);
        lp.add_timer(t, 0, false);
    });
    r.run(RunMode::Default);
    assert_eq!(log(&r), "x@0 y@0 t@0 z@0");
}

#[test]
fn h_once_and_nowait_run_one_iteration() {
    let mut r = Rec::new();
    r.timer("t", 10);
    // NoWait: POLL does not wait, so the timer is not due yet.
    assert_eq!(r.run(RunMode::NoWait), Stop::Alive);
    assert_eq!(log(&r), "");
    // Once: POLL waits (the virtual clock moves to 10) and the timer runs in the same call.
    assert_eq!(r.run(RunMode::Once), Stop::Done);
    assert_eq!(log(&r), "t@10");
    // Once with two timers: one per call.
    let mut r = Rec::new();
    r.timer("a", 1);
    r.timer("b", 2);
    assert_eq!(r.run(RunMode::Once), Stop::Alive);
    assert_eq!(log(&r), "a@1");
    assert_eq!(r.run(RunMode::Once), Stop::Done);
    assert_eq!(log(&r), "a@1 b@2");
    // A turn that ends the run stops the loop with its status.
    let mut r = Rec::new();
    r.timer("exit", 1);
    r.timer("never", 2);
    assert_eq!(r.run(RunMode::Default), Stop::Exit(3));
    assert_eq!(log(&r), "exit@1");
}

#[test]
fn i_a_completion_posted_from_another_thread_wakes_poll() {
    let mut r = Rec::new();
    r.lp.begin_op();
    let waker = r.lp.waker();
    let poster = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        waker.post(Task::Completion {
            op: 7,
            result: Ok(42),
        });
    });
    // POLL waits with no limit (only the op keeps the loop alive) until the post.
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    poster.join().unwrap();
    assert_eq!(log(&r), "completion 7 Ok(42)");
    // A wake with no task makes POLL return once.
    let mut reactor = ParkReactor::new();
    let w = reactor.waker();
    let waker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(10));
        w.wake();
    });
    let mut out = Vec::new();
    reactor.wait(None, &mut out);
    waker.join().unwrap();
    assert!(out.is_empty());
}

#[test]
fn the_waker_is_send_and_sync() {
    fn check(w: &(impl Send + Sync + Clone)) -> bool {
        let _ = w.clone();
        true
    }
    assert!(check(&Rec::new().lp.waker()));
}

/// RT call R3 (node's rule): an `Atomics.waitAsync` waiter does not keep the loop alive. With
/// only a waiter the loop ends at once, with no turn.
#[test]
fn a_waiter_alone_does_not_keep_the_loop_alive() {
    let mut r = Rec::new();
    r.waiters = 3;
    for mode in [RunMode::Default, RunMode::Once, RunMode::NoWait] {
        assert_eq!(r.run(mode), Stop::Done, "{mode:?}");
    }
    assert_eq!(log(&r), "");
}

/// While a timer keeps the loop alive, POLL waits at most WAITER_SLICE when a waiter is
/// pending and runs a drain turn after each wait (a waiter that a notify from another thread
/// ended resolves there).
#[test]
fn waiters_get_a_drain_turn_per_slice_while_a_timer_keeps_the_loop_alive() {
    let mut r = Rec::new();
    r.waiters = 3;
    r.timer("t", 12);
    let lp = Rc::clone(&r.lp);
    // The host counts the drains down (its waiters end).
    struct Down<'a>(&'a mut Rec);
    impl TurnHost for Down<'_> {
        fn run_task(&mut self, task: Task) -> Turn {
            if matches!(task, Task::Drain) {
                self.0.waiters -= 1;
            }
            self.0.run_task(task)
        }
        fn waiters(&mut self) -> usize {
            self.0.waiters()
        }
    }
    assert_eq!(lp.run(&mut Down(&mut r), RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "drain@5 drain@10 drain@12 t@12");
}

/// Codex r1 F1: a termination stops the loop before its next task (design 5.3: no more
/// turns). Two timers keep the loop alive and a waiter is pending, so the first POLL runs a
/// drain turn; the host terminates after that first task. A loop with no check would run `a`,
/// `b` and more drains, then end Done.
#[test]
fn a_termination_stops_the_loop_before_the_next_task() {
    let mut r = Rec::new();
    r.timer("a", 1);
    r.timer("b", 2);
    let lp = Rc::clone(&r.lp);
    struct Term<'a> {
        rec: &'a mut Rec,
        tasks: usize,
    }
    impl TurnHost for Term<'_> {
        fn run_task(&mut self, task: Task) -> Turn {
            self.tasks += 1;
            self.rec.run_task(task)
        }
        fn waiters(&mut self) -> usize {
            usize::from(self.tasks < 5)
        }
        fn terminated(&mut self) -> bool {
            self.tasks >= 1
        }
    }
    let mut h = Term {
        rec: &mut r,
        tasks: 0,
    };
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Terminated);
    assert_eq!(h.tasks, 1);
    assert_eq!(log(&r), "drain@1");
    // A termination before the run: no task at all, in every mode.
    for mode in [RunMode::Default, RunMode::Once, RunMode::NoWait] {
        let mut r = Rec::new();
        r.timer("a", 0);
        r.immediate("i");
        let lp = Rc::clone(&r.lp);
        let mut h = Term {
            rec: &mut r,
            tasks: 1,
        };
        assert_eq!(lp.run(&mut h, mode), Stop::Terminated);
        assert_eq!(log(&r), "");
    }
}

#[test]
fn ids_are_positive_int32_values_and_skip_live_ones() {
    let r = Rec::new();
    let a = r.lp.next_id();
    let b = r.lp.next_id();
    assert_eq!((a, b), (1, 2));
    r.lp.add_timer(a, 5, false);
    // Wrap around: the next id after i32::MAX is 1, but 1 is live, so 2.
    r.lp.core.borrow_mut().last_id = i32::MAX as u32;
    assert_eq!(r.lp.next_id(), 2);
}

/// A small xorshift generator: the same numbers on every run.
fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn j_ten_thousand_random_timers_run_as_a_sorted_model() {
    let mut r = Rec::new();
    let mut s = 0x9e37_79b9_7f4a_7c15;
    let mut model = Vec::new();
    for i in 0..10_000u32 {
        let delay = xorshift(&mut s) % 1_000;
        let name = format!("t{i}");
        r.timer(&name, delay);
        model.push((delay, i, name));
    }
    // Clear every 7th one.
    let ids: Vec<u32> = r.names.keys().copied().collect();
    let mut cleared = std::collections::HashSet::new();
    for id in ids {
        if id.is_multiple_of(7) {
            assert!(r.lp.clear_timer(id));
            cleared.insert(format!("t{}", id - 1));
        }
    }
    r.run(RunMode::Default);
    model.sort();
    let want: Vec<String> = model
        .into_iter()
        .filter(|(_, _, n)| !cleared.contains(n))
        .map(|(d, _, n)| format!("{n}@{d}"))
        .collect();
    assert_eq!(r.log.len(), want.len());
    assert_eq!(r.log, want);
}
