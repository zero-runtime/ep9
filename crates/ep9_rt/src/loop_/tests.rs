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
    /// The last task was an immediate that threw (its name ends with `!`), so its drain is left.
    owes: bool,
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
            owes: false,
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
        let immediate = matches!(task, Task::Immediate(_));
        self.owes = false;
        let id = match task {
            Task::Timer(id)
            | Task::Immediate(id)
            | Task::Wake(id)
            | Task::First(id)
            | Task::Close(id)
            | Task::Signal(id)
            | Task::Net(id)
            | Task::Udp(id)
            | Task::NetClosed(id)
            | Task::End(id) => id,
            Task::Completion { op, result } => {
                self.log.push(format!("completion {op} {result:?}"));
                if let Some(f) = self.actions.get_mut(&op) {
                    f(&self.lp);
                }
                return Turn::Continue;
            }
            Task::Drain => {
                self.log.push(format!("drain@{now}"));
                return Turn::Continue;
            }
            Task::Stream => {
                self.log.push(format!("stream@{now}"));
                return Turn::Continue;
            }
            #[cfg(unix)]
            Task::Files => {
                self.log.push(format!("files@{now}"));
                return Turn::Continue;
            }
            Task::Io { handle, token } => {
                self.log.push(format!("io {handle} {token}@{now}"));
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
        self.owes = immediate && name.ends_with('!');
        if self.owes {
            self.lp.add_immediate(self.lp.next_id());
        }
        Turn::Continue
    }

    fn waiters(&mut self) -> usize {
        usize::from(self.waiters > 0)
    }

    fn owes_drain(&self) -> bool {
        self.owes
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
    // The run ends when the last ref'd timer ran: it does not wait for the other one.
    assert_eq!(r.clock.now_ms(), 1);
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

/// [`Loop::start_in_poll`]: the caller was in POLL, so the run goes on with CHECK and CLOSE, then the
/// timers, and only the first run does.
#[test]
fn a_run_that_starts_in_poll_goes_on_with_check() {
    let mut r = Rec::new();
    r.lp.start_in_poll();
    // (handles have ids of their own, 1 and 2 here: the tasks take others, so each has its own action)
    while r.lp.next_id() < 10 {}
    r.timer("timer", 0);
    let (closes, _) = r.lp.open_handle().expect("a handle");
    r.names.insert(closes, "close".into());
    r.lp.close_handle(closes);
    let (woken, signal) = r.lp.open_handle().expect("a handle");
    r.names.insert(woken, "wake".into());
    signal.send();
    r.on(woken, move |lp| lp.close_handle(woken));
    let outer = r.immediate("immediate");
    r.names.insert(1_000, "inner".into());
    r.on(outer, |lp| lp.add_immediate(1_000));
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "immediate@0 close@0 timer@0 wake@0 inner@0 wake@0");
    // The next run is a common one.
    r.log.clear();
    r.immediate("immediate");
    r.timer("timer", 0);
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "timer@0 immediate@0");
}

/// With nothing alive, such a run ends after the timers that are due, also those with no reference.
#[test]
fn a_run_that_starts_in_poll_with_nothing_alive() {
    let mut r = Rec::new();
    r.lp.start_in_poll();
    let id = r.timer("timer", 0);
    r.lp.set_timer_ref(id, false);
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "timer@0");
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

/// An immediate that threw leaves its drain to the next one, and an empty immediate (`?`) waits after each
/// throw. If the last one of the phase threw, those that wait by then run in the same phase.
#[test]
fn a_throw_leaves_its_drain_to_the_next_immediate() {
    // The rest of the phase runs; the new one waits for the next phase, behind the timer.
    let mut r = Rec::new();
    r.timer("t", 5);
    let first = r.immediate("i1!");
    r.immediate("i2");
    let new = r.lp.next_id();
    r.names.insert(new, "new".into());
    let clock = r.clock.clone();
    r.on(first, move |lp| {
        clock.advance(10);
        lp.add_immediate(new);
    });
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "i1!@0 i2@10 t@10 new@10 ?@10");

    // The last one of the phase: the new ones run before the timer. One of them is never the last one, as
    // the empty one is behind it: the new one that it makes waits for the next phase.
    let mut r = Rec::new();
    r.timer("t", 5);
    let first = r.immediate("i1!");
    let new = ["new", "new!", "newer"].map(|name| {
        let id = r.lp.next_id();
        r.names.insert(id, name.into());
        id
    });
    let clock = r.clock.clone();
    r.on(first, move |lp| {
        clock.advance(10);
        lp.add_immediate(new[0]);
        lp.add_immediate(new[1]);
    });
    r.on(new[1], move |lp| lp.add_immediate(new[2]));
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "i1!@0 new@10 new!@10 ?@10 t@10 newer@10 ?@10");
}

/// The end of a run is that of libuv's `uv_run`: after the last CHECK the timers run once more, also one
/// that keeps nothing alive, and after the last timer that did no CHECK comes.
#[test]
fn a_run_ends_after_its_timers() {
    let mut r = Rec::new();
    let t = r.timer("unref", 5);
    assert!(r.lp.set_timer_ref(t, false));
    let i = r.immediate("i");
    let clock = r.clock.clone();
    r.on(i, move |_| _ = clock.advance(10));
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "i@0 unref@10");

    let mut r = Rec::new();
    let t = r.timer("t", 20);
    let i = r.lp.next_id();
    r.names.insert(i, "never".into());
    r.on(t, move |lp| {
        lp.add_immediate(i);
        lp.set_immediate_ref(i, false);
    });
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "t@20");
}

/// A JS interval whose host function threw before it started the interval again is over: the run ends.
#[test]
fn an_interval_of_a_place_that_did_not_start_again_ends() {
    let mut r = Rec::new();
    r.lp.add_timer(SLOT | 7, 5, true);
    r.names.insert(SLOT | 7, "iv".into());
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "iv@5");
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

/// A step of a file operation runs in POLL, in the order of the calls. What it sets with
/// `setImmediate` runs before what it sets with `setTimeout`, and the next step in the next POLL.
#[test]
fn h2_an_op_runs_in_poll_and_the_op_that_it_starts_in_the_next_one() {
    let mut r = Rec::new();
    let [a, b, c, j, t] = [(); 5].map(|()| r.lp.next_id());
    r.names.insert(j, "j".into());
    r.names.insert(t, "t".into());
    r.lp.start_op(a);
    r.lp.start_op(b);
    r.immediate("i");
    r.on(a, move |lp| {
        lp.start_op(c);
        lp.add_timer(t, 1, false);
        lp.add_immediate(j);
        lp.core.borrow_mut().last_id = c - 1;
        assert!(lp.next_id() > t, "no id of an op that waits");
    });
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    let steps = [a, b].map(|n| format!("completion {n} Ok(0)")).join(" ");
    assert_eq!(log(&r), format!("{steps} i@0 j@0 completion {c} Ok(0) t@1"));
    assert!(!r.lp.alive());
}

/// A read of stdin or a write to a full pipe holds the loop; its task ends the wait of POLL.
#[test]
fn a_hold_keeps_the_loop_alive_and_its_task_ends_the_wait() {
    let mut r = Rec::new();
    assert!(!r.lp.alive());
    r.lp.hold();
    r.lp.hold();
    for text in ["stream@0", "stream@0 stream@0"] {
        let waker = r.lp.waker();
        let poster = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            waker.post(Task::Stream);
        });
        assert_eq!(r.run(RunMode::Once), Stop::Alive);
        poster.join().unwrap();
        assert_eq!(log(&r), text);
    }
    r.lp.release();
    assert!(r.lp.alive());
    r.lp.release();
    assert!(!r.lp.alive());
    // One release too many changes nothing.
    r.lp.release();
    r.lp.hold();
    assert!(r.lp.alive());
    r.lp.release();
    // A task that waits is no reason to run on.
    r.lp.waker().post(Task::Stream);
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "stream@0 stream@0");
}

#[test]
fn i_a_completion_posted_from_another_thread_wakes_poll() {
    let mut r = Rec::new();
    r.lp.begin_op(7);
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
    reactor.wait(None, &mut (), &mut out);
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

// ---- W4-2: the IO wait (tests K1-K5 of the plan) ----------------------------------------------

/// The in-test time guard of the IO wait tests: a wait that a lost wake keeps parked cannot be
/// ended by another wake, so after `secs` the guard aborts the test binary (a hang becomes a
/// failure). Dropping the guard ends its thread.
fn abort_guard(what: &'static str, secs: u64) -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if rx.recv_timeout(Duration::from_secs(secs))
            == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        {
            eprintln!("time guard {secs} s: {what} still waits; abort");
            std::process::abort();
        }
    });
    tx
}

/// A reactor with its IO runtime made (as after the first listen).
fn io_reactor() -> ParkReactor {
    let mut r = ParkReactor::new();
    r.io_handle().expect("an IO runtime");
    r
}

/// K1: in the IO wait (tokio parks), a post from another thread ends a wait with no limit.
#[test]
fn io_wait_ends_on_a_post_from_another_thread() {
    let _guard = abort_guard("io_wait_ends_on_a_post_from_another_thread", 30);
    let mut reactor = io_reactor();
    let w = reactor.waker();
    let start = std::time::Instant::now();
    let poster = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        w.post(Task::Completion {
            op: 9,
            result: Ok(1),
        });
    });
    let mut out = Vec::new();
    reactor.wait(None, &mut (), &mut out);
    poster.join().unwrap();
    assert!(
        matches!(out.as_slice(), [Task::Completion { op: 9, .. }]),
        "{out:?}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
}

/// K2: a wake with no task ends an IO wait once; the next wait waits again.
#[test]
fn io_wait_ends_on_a_wake_with_no_task() {
    let _guard = abort_guard("io_wait_ends_on_a_wake_with_no_task", 30);
    let mut reactor = io_reactor();
    let w = reactor.waker();
    let start = std::time::Instant::now();
    let waker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(10));
        w.wake();
    });
    let mut out = Vec::new();
    reactor.wait(None, &mut (), &mut out);
    waker.join().unwrap();
    assert!(out.is_empty(), "{out:?}");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    // The wake was used: a wait with a limit now runs to its limit.
    let start = std::time::Instant::now();
    reactor.wait(Some(Duration::from_millis(20)), &mut (), &mut out);
    assert!(start.elapsed() >= Duration::from_millis(20));
    // A wake before the wait makes it return at once.
    reactor.waker().wake();
    let start = std::time::Instant::now();
    reactor.wait(None, &mut (), &mut out);
    assert!(start.elapsed() < Duration::from_secs(5));
}

/// K3: an IO wait with a limit returns at its limit, not before.
#[test]
fn io_wait_ends_at_its_timeout() {
    let _guard = abort_guard("io_wait_ends_at_its_timeout", 30);
    let mut reactor = io_reactor();
    let mut out = Vec::new();
    let start = std::time::Instant::now();
    reactor.wait(Some(Duration::from_millis(30)), &mut (), &mut out);
    let t = start.elapsed();
    assert!(out.is_empty());
    assert!(
        t >= Duration::from_millis(30) && t < Duration::from_secs(5),
        "{t:?}"
    );
}

/// K4: an IO wait with a 0 limit does not block.
#[test]
fn io_wait_with_a_zero_timeout_does_not_block() {
    let _guard = abort_guard("io_wait_with_a_zero_timeout_does_not_block", 30);
    let mut reactor = io_reactor();
    let mut out = Vec::new();
    let start = std::time::Instant::now();
    for _ in 0..100 {
        reactor.wait(Some(Duration::ZERO), &mut (), &mut out);
    }
    assert!(out.is_empty());
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
}

/// K5: a run with timers, immediates and a posted completion makes no IO runtime; the first
/// `io_handle` makes one, and a second call gives the same runtime.
#[test]
fn no_io_runtime_before_the_first_io_handle() {
    let _guard = abort_guard("no_io_runtime_before_the_first_io_handle", 30);
    let mut r = Rec::new();
    r.timer("t", 5);
    r.immediate("i");
    r.lp.begin_op(3);
    r.lp.waker().post(Task::Completion {
        op: 3,
        result: Ok(0),
    });
    assert_eq!(r.run(RunMode::Default), Stop::Done);
    assert_eq!(log(&r), "completion 3 Ok(0) i@0 t@5");
    assert!(!r.lp.io_started());
    let a =
        r.lp.reactor
            .borrow_mut()
            .io_handle()
            .expect("an IO runtime");
    assert!(r.lp.io_started());
    let b =
        r.lp.reactor
            .borrow_mut()
            .io_handle()
            .expect("the same runtime");
    assert_eq!(a.id(), b.id());
}

/// K6 (review A1): an IO wait of `t` lasts about `t`, as the condvar wait, and never less. A
/// plain tokio timeout of `t` lasts up to `t` + 1 ms: tokio rounds a deadline up to the next ms
/// tick, and epoll rounds the time to that tick up to whole ms. The waits of the two reactors
/// alternate, so a load on the host slows both. The OS timer of Windows (about 15.6 ms) hides a
/// 1 ms step, so the medians are compared on Linux only.
#[test]
fn io_wait_lasts_its_timeout_as_the_condvar_wait() {
    const N: usize = 60;
    let _guard = abort_guard("io_wait_lasts_its_timeout_as_the_condvar_wait", 30);
    let mut io = io_reactor();
    let mut cv = ParkReactor::new();
    let t = Duration::from_millis(1);
    let mut out = Vec::new();
    let (mut a, mut b) = (Vec::with_capacity(N), Vec::with_capacity(N));
    for _ in 0..N {
        let s = std::time::Instant::now();
        io.wait(Some(t), &mut (), &mut out);
        a.push(s.elapsed());
        let s = std::time::Instant::now();
        cv.wait(Some(t), &mut (), &mut out);
        b.push(s.elapsed());
    }
    assert!(out.is_empty(), "{out:?}");
    a.sort_unstable();
    b.sort_unstable();
    assert!(a[0] >= t, "an IO wait ended before its timeout: {:?}", a[0]);
    let (ma, mb) = (a[N / 2], b[N / 2]);
    eprintln!("K6: median IO wait {ma:?}, median condvar wait {mb:?}");
    #[cfg(target_os = "linux")]
    assert!(
        ma < mb + Duration::from_micros(500),
        "the median IO wait {ma:?} is not near the median condvar wait {mb:?}"
    );
}

/// K8: with no IO runtime, a post or a wake from another thread ends a wait with a limit, each time, and a
/// post that comes as the wait ends does not make the next one end before its limit.
#[test]
fn timed_wait_ends_on_a_post_and_never_early() {
    const N: u32 = 100;
    let _guard = abort_guard("timed_wait_ends_on_a_post_and_never_early", 60);
    let mut reactor = ParkReactor::new();
    let mut out = Vec::new();
    // Each round: the other thread posts at about the end of a wait of 1 ms. Then a wait of 1 ms with
    // no post, and a wait of 30 s that the next post ends.
    let (go, went) = std::sync::mpsc::channel::<u32>();
    let w = reactor.waker();
    let poster = std::thread::spawn(move || {
        for i in went {
            std::thread::sleep(Duration::from_micros(u64::from(i * 14 % 1_400)));
            if i % 3 == 0 {
                w.wake();
            } else {
                w.post(Task::Completion {
                    op: i,
                    result: Ok(1),
                });
            }
        }
    });
    let start = std::time::Instant::now();
    for i in 0..N {
        go.send(i).unwrap();
        let ended = reactor.wait_with_idle(
            Some(Duration::from_millis(1)),
            &mut (),
            &mut out,
            &mut || {},
        );
        if !ended {
            // The post is still to come: it ends this wait.
            assert!(reactor.wait_with_idle(
                Some(Duration::from_secs(30)),
                &mut (),
                &mut out,
                &mut || {},
            ));
        }
        let s = std::time::Instant::now();
        let t = Duration::from_micros(500);
        assert!(!reactor.wait_with_idle(Some(t), &mut (), &mut out, &mut || {}));
        assert!(s.elapsed() >= t, "round {i}: {:?}", s.elapsed());
    }
    drop(go);
    poster.join().unwrap();
    assert_eq!(out.len(), (N - N.div_ceil(3)) as usize);
    assert!(
        start.elapsed() < Duration::from_secs(25),
        "{:?}",
        start.elapsed()
    );
}

/// K9: macOS ends a condition variable up to 150 ms late, so a timed wait is on a kqueue there, and it
/// does not end early. (How late it ends is no test: a busy host decides it. DL RT-TIMED-WAIT has times.)
#[test]
#[cfg(target_os = "macos")]
fn timed_wait_is_on_a_kqueue() {
    let _guard = abort_guard("timed_wait_is_on_a_kqueue", 30);
    let mut reactor = ParkReactor::new();
    let mut out = Vec::new();
    assert!(
        !reactor.waits_on_kqueue(),
        "no kqueue before the first wait"
    );
    for t in [Duration::from_micros(200), Duration::from_millis(20)] {
        let s = std::time::Instant::now();
        reactor.wait(Some(t), &mut (), &mut out);
        assert!(s.elapsed() >= t, "{:?}", s.elapsed());
        assert!(reactor.waits_on_kqueue());
    }
}

/// K10: a thread that took the bell of a timed wait can ring it after the reactor is gone.
#[test]
#[cfg(target_os = "macos")]
fn a_late_ring_after_the_reactor_is_harmless() {
    let _guard = abort_guard("a_late_ring_after_the_reactor_is_harmless", 60);
    let mut reactor = ParkReactor::new();
    let w = reactor.waker();
    // Takes the bell out of the slot while the wait lasts, as a post does. Its first ring ends the wait.
    let taker = std::thread::spawn(move || {
        loop {
            if let Some(bell) = w.take_bell() {
                bell.wake_by_ref();
                break bell;
            }
            std::thread::sleep(Duration::from_micros(100));
        }
    });
    let mut out = Vec::new();
    // A ring with no task and no wake ends no wait of the loop, so the reactor is in its second wait on
    // the kqueue (with a new bell) until the wake.
    let waker = reactor.waker();
    let bell = std::thread::scope(|s| {
        let ender = s.spawn(move || {
            let bell = taker.join().unwrap();
            waker.wake();
            bell
        });
        // Longer than the guard: a ring that got lost does not pass.
        reactor.wait(Some(Duration::from_secs(120)), &mut (), &mut out);
        ender.join().unwrap()
    });
    assert!(out.is_empty());
    drop(reactor);
    bell.wake();
}

/// K7 (W4-4, review R2-1): `io_age` counts from the last POLL that looked for OS events. A POLL that
/// ends on a posted task before that is no look: here each turn posts the next one and takes 20 ms, so
/// every second POLL is none, and the turn behind it sees an age of 20 ms or more. The turn behind a
/// look sees less (3 looks, so one slow turn of a busy host does not fail the test).
#[test]
fn io_age_counts_from_the_last_look_for_events() {
    const TURN: Duration = Duration::from_millis(20);
    struct Posts {
        lp: Rc<Loop>,
        ages: Vec<Duration>,
    }
    impl TurnHost for Posts {
        fn run_task(&mut self, _: Task) -> Turn {
            self.ages.push(self.lp.io_age());
            if self.ages.len() == 7 {
                return Turn::Exit(0);
            }
            std::thread::sleep(TURN);
            self.lp.waker().post(Task::Drain);
            Turn::Continue
        }
    }
    let _guard = abort_guard("io_age_counts_from_the_last_look_for_events", 30);
    let lp = Rc::new(Loop::new(
        Box::new(MonotonicClock::new()),
        Box::new(io_reactor()),
    ));
    lp.begin_op(1);
    lp.waker().post(Task::Drain);
    let mut h = Posts {
        lp: Rc::clone(&lp),
        ages: Vec::new(),
    };
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Exit(0));
    // POLL 1 ends on the first post; POLL 2, 4 and 6 look first.
    let (looks, none): (Vec<usize>, Vec<usize>) = (1..7).partition(|i| i % 2 == 1);
    assert!(looks.iter().any(|&i| h.ages[i] < TURN), "{:?}", h.ages);
    assert!(none.iter().all(|&i| h.ages[i] >= TURN), "{:?}", h.ages);
}

/// `TurnHost::on_idle` runs right before POLL blocks (`timeout != Some(Duration::ZERO)`), and not
/// on non-blocking polls (`RunMode::NoWait`, pending immediates, or already-due timers).
#[test]
fn on_idle_runs_before_blocking_poll_only() {
    struct IdleRec {
        rec: Rec,
        idle_calls: usize,
    }
    impl TurnHost for IdleRec {
        fn run_task(&mut self, task: Task) -> Turn {
            self.rec.run_task(task)
        }
        fn waiters(&mut self) -> usize {
            self.rec.waiters()
        }
        fn on_idle(&mut self) {
            self.idle_calls += 1;
            self.rec
                .log
                .push(format!("idle@{}", self.rec.clock.now_ms()));
        }
    }

    // Non-blocking cases: NoWait, pending immediate, and delay-0 timer never call on_idle.
    let mut h = IdleRec {
        rec: Rec::new(),
        idle_calls: 0,
    };
    h.rec.timer("future", 10);
    let lp = Rc::clone(&h.rec.lp);
    assert_eq!(lp.run(&mut h, RunMode::NoWait), Stop::Alive);
    assert_eq!(h.idle_calls, 0);

    let mut h = IdleRec {
        rec: Rec::new(),
        idle_calls: 0,
    };
    h.rec.immediate("imm");
    h.rec.timer("t0", 0);
    let lp = Rc::clone(&h.rec.lp);
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    assert_eq!(h.idle_calls, 0);
    assert_eq!(log(&h.rec), "t0@0 imm@0");

    // Blocking timer wait: on_idle runs right before POLL waits (at t=0, before t@10).
    let mut h = IdleRec {
        rec: Rec::new(),
        idle_calls: 0,
    };
    h.rec.timer("t10", 10);
    let lp = Rc::clone(&h.rec.lp);
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    assert_eq!(h.idle_calls, 1);
    assert_eq!(log(&h.rec), "idle@0 t10@10");

    // Blocking wait with no timeout (pending op): on_idle runs before POLL blocks.
    let mut h = IdleRec {
        rec: Rec::new(),
        idle_calls: 0,
    };
    h.rec.lp.begin_op(1);
    let waker = h.rec.lp.waker();
    let poster = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(10));
        waker.post(Task::Completion {
            op: 1,
            result: Ok(7),
        });
    });
    let lp = Rc::clone(&h.rec.lp);
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    poster.join().unwrap();
    assert_eq!(h.idle_calls, 1);
    assert_eq!(log(&h.rec), "idle@0 completion 1 Ok(7)");

    // Pre-queued Task::Io (e.g. next pipelined HTTP batch from `serve.rs`) with a blocking-capable
    // timeout (both TestClock future timer and real IO reactor with timeout = None) must NOT fire
    // `on_idle` because POLL never blocks.
    let mut h = IdleRec {
        rec: Rec::new(),
        idle_calls: 0,
    };
    h.rec.timer("t10", 10);
    h.rec.lp.waker().post(Task::Io {
        handle: 1,
        token: 2,
    });
    let lp = Rc::clone(&h.rec.lp);
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    // Poll 1 drains the pre-queued Io task without going idle and still advances virtual time
    // to 10 so t10 fires on the next iteration without ever going idle.
    assert_eq!(h.idle_calls, 0);
    assert_eq!(log(&h.rec), "io 1 2@10 t10@10");

    // Sustained ready Task::Io reposts under TestClock must not starve a virtual timer.
    struct RepostIo {
        rec: Rec,
        idle_calls: usize,
        stop: bool,
    }
    impl TurnHost for RepostIo {
        fn run_task(&mut self, task: Task) -> Turn {
            let is_io = matches!(task, Task::Io { .. });
            if matches!(task, Task::Timer(_)) {
                self.stop = true;
            }
            let t = self.rec.run_task(task);
            if is_io && !self.stop {
                self.rec.lp.waker().post(Task::Io {
                    handle: 1,
                    token: 9,
                });
            }
            t
        }
        fn on_idle(&mut self) {
            self.idle_calls += 1;
        }
    }
    let mut h = RepostIo {
        rec: Rec::new(),
        idle_calls: 0,
        stop: false,
    };
    h.rec.timer("done", 10);
    h.rec.lp.waker().post(Task::Io {
        handle: 1,
        token: 9,
    });
    let lp = Rc::clone(&h.rec.lp);
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    assert_eq!(h.idle_calls, 0);
    // (nothing is alive after the timer: the run ends with it)
    assert_eq!(log(&h.rec), "io 1 9@10 done@10");

    // Same on the real tokio IO reactor and condvar reactor with `timeout = None` (unlimited):
    // pre-queued Task::Io or wake signal returns immediately without calling `on_idle`.
    let _guard = abort_guard("on_idle_prequeued_io_reactor", 30);
    for mut reactor in [ParkReactor::new(), io_reactor()] {
        let mut out = Vec::new();
        let mut idled = 0usize;
        reactor.waker().post(Task::Io {
            handle: 3,
            token: 4,
        });
        assert!(reactor.wait_with_idle(None, &mut (), &mut out, &mut || idled += 1));
        assert_eq!(idled, 0, "pre-queued Task::Io must not trigger on_idle");
        assert!(matches!(
            out.as_slice(),
            [Task::Io {
                handle: 3,
                token: 4
            }]
        ));
        out.clear();

        reactor.waker().wake();
        assert!(reactor.wait_with_idle(None, &mut (), &mut out, &mut || idled += 1));
        assert_eq!(idled, 0, "pre-queued wake must not trigger on_idle");

        // Now truly idle (positive timeout, nothing queued): `on_idle` fires exactly once.
        assert!(!reactor.wait_with_idle(
            Some(Duration::from_millis(5)),
            &mut (),
            &mut out,
            &mut || idled += 1
        ));
        assert_eq!(idled, 1, "blocking wait must trigger on_idle once");
    }
}

/// Contiguous `Task::Io` entries from a single POLL pass are handed to `TurnHost::run_io_batch`
/// as one slice; non-Io tasks split batches cleanly; `Stop::Exit` and `terminated()` stop
/// dispatch before later batches run.
#[test]
fn io_tasks_from_one_poll_are_grouped_into_contiguous_batches() {
    struct BatchRec {
        events: Vec<String>,
        exit_on_batch: Option<usize>,
        terminate_after_completion: bool,
        saw_completion: bool,
        batches: usize,
    }
    impl TurnHost for BatchRec {
        fn run_task(&mut self, task: Task) -> Turn {
            match task {
                Task::Completion { op, .. } => {
                    self.saw_completion = true;
                    self.events.push(format!("completion:{op}"));
                }
                other => self.events.push(format!("task:{other:?}")),
            }
            Turn::Continue
        }

        fn run_io_batch(&mut self, tasks: &[Task]) -> Option<Stop> {
            self.batches += 1;
            let items: Vec<String> = tasks
                .iter()
                .map(|t| match *t {
                    Task::Io { handle, token } => format!("{handle}:{token}"),
                    _ => "?".to_string(),
                })
                .collect();
            self.events.push(format!("batch:[{}]", items.join(",")));
            if self.exit_on_batch == Some(self.batches) {
                return Some(Stop::Exit(9));
            }
            None
        }

        fn terminated(&mut self) -> bool {
            self.terminate_after_completion && self.saw_completion
        }
    }

    // 1. Two contiguous Io batches split by a Completion.
    let lp = Loop::new(Box::new(TestClock::new()), Box::new(ParkReactor::new()));
    lp.begin_op(7);
    let w = lp.waker();
    w.post(Task::Io {
        handle: 1,
        token: 10,
    });
    w.post(Task::Io {
        handle: 2,
        token: 20,
    });
    w.post(Task::Io {
        handle: 3,
        token: 30,
    });
    w.post(Task::Completion {
        op: 7,
        result: Ok(0),
    });
    w.post(Task::Io {
        handle: 4,
        token: 40,
    });
    w.post(Task::Io {
        handle: 5,
        token: 50,
    });
    let mut h = BatchRec {
        events: Vec::new(),
        exit_on_batch: None,
        terminate_after_completion: false,
        saw_completion: false,
        batches: 0,
    };
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    assert_eq!(
        h.events,
        [
            "batch:[1:10,2:20,3:30]",
            "completion:7",
            "batch:[4:40,5:50]"
        ]
    );

    // 2. Exit from the first Io batch stops before the completion and second batch.
    let lp = Loop::new(Box::new(TestClock::new()), Box::new(ParkReactor::new()));
    lp.begin_op(8);
    let w = lp.waker();
    w.post(Task::Io {
        handle: 1,
        token: 1,
    });
    w.post(Task::Completion {
        op: 8,
        result: Ok(0),
    });
    w.post(Task::Io {
        handle: 2,
        token: 2,
    });
    let mut h = BatchRec {
        events: Vec::new(),
        exit_on_batch: Some(1),
        terminate_after_completion: false,
        saw_completion: false,
        batches: 0,
    };
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Exit(9));
    assert_eq!(h.events, ["batch:[1:1]"]);

    // 3. Termination set during the completion prevents the trailing Io batch from running.
    let lp = Loop::new(Box::new(TestClock::new()), Box::new(ParkReactor::new()));
    lp.begin_op(9);
    let w = lp.waker();
    w.post(Task::Io {
        handle: 1,
        token: 1,
    });
    w.post(Task::Completion {
        op: 9,
        result: Ok(0),
    });
    w.post(Task::Io {
        handle: 2,
        token: 2,
    });
    let mut h = BatchRec {
        events: Vec::new(),
        exit_on_batch: None,
        terminate_after_completion: true,
        saw_completion: false,
        batches: 0,
    };
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Terminated);
    assert_eq!(h.events, ["batch:[1:1]", "completion:9"]);
}

/// A host with memory to give back `due` times: it logs each trim.
struct Trims {
    rec: Rec,
    due: usize,
    /// A request waits before this time: no trim.
    held_until: u64,
}

impl TurnHost for Trims {
    fn run_task(&mut self, task: Task) -> Turn {
        if matches!(task, Task::Drain) {
            self.rec.waiters = self.rec.waiters.saturating_sub(1);
        }
        self.rec.run_task(task)
    }
    fn waiters(&mut self) -> usize {
        self.rec.waiters()
    }
    fn trim_due(&mut self) -> bool {
        self.due > 0
    }
    fn trim(&mut self) -> bool {
        if self.rec.clock.now_ms() < self.held_until {
            self.rec
                .log
                .push(format!("held@{}", self.rec.clock.now_ms()));
            return false;
        }
        self.due -= 1;
        self.rec
            .log
            .push(format!("trim@{}", self.rec.clock.now_ms()));
        true
    }
}

/// A wait longer than `IDLE_TRIM_MS` ends there for a trim, once if the host then has nothing left. The
/// timers keep their times.
#[test]
fn a_long_wait_trims_once() {
    let run = |due: usize, mode: RunMode| {
        let mut rec = Rec::new();
        rec.timer("a", 500);
        rec.timer("b", 1400);
        rec.timer("c", 5000);
        let lp = Rc::clone(&rec.lp);
        let mut h = Trims {
            rec,
            due,
            held_until: 0,
        };
        let stop = lp.run(&mut h, mode);
        (stop, log(&h.rec))
    };
    // 500 and 900 ms are no long waits; the third wait is.
    let (stop, log) = run(1, RunMode::Default);
    assert_eq!(
        (stop, log.as_str()),
        (Stop::Done, "a@500 b@1400 trim@2400 c@5000")
    );
    let (_, log) = run(0, RunMode::Default);
    assert_eq!(log, "a@500 b@1400 c@5000");
    // One iteration waits for the event, as before.
    let mut rec = Rec::new();
    rec.timer("c", 5000);
    let lp = Rc::clone(&rec.lp);
    let mut h = Trims {
        rec,
        due: 1,
        held_until: 0,
    };
    assert_eq!(lp.run(&mut h, RunMode::Once), Stop::Done);
    assert_eq!((h.rec.log.join(" ").as_str(), h.due), ("c@5000", 1));
}

/// An event in the first part of a long wait: no trim.
#[test]
fn an_event_in_the_wait_puts_the_trim_off() {
    let mut rec = Rec::new();
    rec.lp.begin_op(1);
    rec.lp.waker().post(Task::Completion {
        op: 1,
        result: Ok(0),
    });
    rec.timer("t", 1200);
    let lp = Rc::clone(&rec.lp);
    let mut h = Trims {
        rec,
        due: 1,
        held_until: 0,
    };
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    // The virtual clock goes on by the whole wait (1000 ms), so the timer waits only 200 ms more.
    assert_eq!(log(&h.rec), "completion 1 Ok(0) t@1200");
    assert_eq!(h.due, 1);
}

/// The servers have an interval that does not keep the loop alive: it is no work, so the loop is idle
/// although it never waits long. An interval that keeps the loop alive is work.
#[test]
fn an_unref_interval_does_not_put_the_trim_off() {
    for (refed, want) in [
        (false, "s@300 s@600 s@900 trim@1000 s@1200 s@1500 end@1600"),
        (true, "s@300 s@600 s@900 s@1200 s@1500 end@1600"),
    ] {
        let mut rec = Rec::new();
        let s = rec.interval("s", 300);
        rec.lp.set_timer_ref(s, refed);
        let end = rec.timer("end", 1600);
        rec.on(end, move |lp| {
            lp.clear_timer(s);
        });
        let lp = Rc::clone(&rec.lp);
        let mut h = Trims {
            rec,
            due: 1,
            held_until: 0,
        };
        assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
        assert_eq!(log(&h.rec), want);
    }
}

/// The host of the next test: a loop with one trim due and `end`, a timer at `ms`.
fn trims_with_end(ms: u64) -> Trims {
    let mut rec = Rec::new();
    rec.timer("end", ms);
    Trims {
        rec,
        due: 1,
        held_until: 0,
    }
}

/// The host says that a request waits: the loop asks again after another second, not at once.
#[test]
fn a_waiting_request_puts_the_trim_off() {
    let mut h = trims_with_end(5000);
    h.held_until = 2500;
    let lp = Rc::clone(&h.rec.lp);
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    assert_eq!(log(&h.rec), "held@1000 held@2000 trim@3000 end@5000");
}

/// The trim must not hold up what the loop has to do next: a timer that is due just after it runs first,
/// and so does an immediate that a background interval queued.
#[test]
fn a_trim_makes_no_timer_and_no_immediate_late() {
    let run = |mut h: Trims| {
        let lp = Rc::clone(&h.rec.lp);
        assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
        log(&h.rec)
    };
    let last = IDLE_TRIM_MS + TRIM_ROOM_MS;
    assert_eq!(run(trims_with_end(1002)), "end@1002");
    assert_eq!(run(trims_with_end(last - 1)), "end@1049");
    assert_eq!(run(trims_with_end(last)), "trim@1000 end@1050");
    // The background interval at 1020 ms puts the trim off too, but it is no work: with no immediate the trim
    // would follow it at once, as it does at 2040 ms.
    let mut h = trims_with_end(5000);
    let s = h.rec.interval("s", 1020);
    h.rec.lp.set_timer_ref(s, false);
    let i = h.rec.lp.next_id();
    h.rec.names.insert(i, "immediate".into());
    let mut first = true;
    h.rec.on(s, move |lp| {
        if std::mem::take(&mut first) {
            lp.add_immediate(i);
        } else {
            lp.clear_timer(s);
        }
    });
    assert_eq!(
        run(h),
        "s@1020 immediate@1020 s@2040 trim@2040 end@5000",
        "the second after the immediate ends at 2020 ms, too near to the interval at 2040"
    );
}

/// No trim while another thread can give the loop work at any moment: an op or a waiter of
/// `Atomics.waitAsync`. The second without work begins when it is over.
#[test]
fn no_trim_while_an_op_or_a_waiter_waits() {
    let mut h = trims_with_end(4000);
    h.rec.lp.begin_op(7);
    let lp = Rc::clone(&h.rec.lp);
    let done = h.rec.timer("done", 1500);
    h.rec.timer("next", 1600);
    h.rec.on(done, |lp| {
        lp.waker().post(Task::Completion {
            op: 7,
            result: Ok(0),
        });
    });
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    assert_eq!(
        log(&h.rec),
        "done@1500 completion 7 Ok(0) next@1600 trim@2600 end@4000"
    );
    // A waiter: POLL waits in slices of 5 ms. It waits for 1500 ms here, then it is gone.
    let mut h = trims_with_end(4000);
    h.rec.waiters = 300;
    let lp = Rc::clone(&h.rec.lp);
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    let log: Vec<_> = h
        .rec
        .log
        .iter()
        .filter(|l| !l.starts_with("drain"))
        .collect();
    assert_eq!(log, ["trim@2500", "end@4000"]);
}

/// A wait that ends with no task is no idle time: a wake, or bytes that are only a part of a request.
#[test]
fn a_wake_puts_the_trim_off() {
    let mut h = trims_with_end(3000);
    let lp = Rc::clone(&h.rec.lp);
    lp.waker().wake();
    assert_eq!(lp.run(&mut h, RunMode::Default), Stop::Done);
    // The virtual clock goes on by the whole wait, 1000 ms.
    assert_eq!(log(&h.rec), "trim@2000 end@3000");
}

/// The time that the loop waits: it grows in the middle of a wait, and stands still behind it.
#[test]
fn idle_time_is_read_in_the_middle_of_a_wait() {
    let idle = Idle::default();
    assert_eq!(idle.ms(), 0.0);
    let pause = || std::thread::sleep(Duration::from_millis(3));
    let mut before = 0.0;
    for _ in 0..3 {
        idle.begin();
        pause();
        let during = idle.ms();
        pause();
        idle.end();
        let after = idle.ms();
        pause();
        assert!(
            before + 3.0 <= during && during + 3.0 <= after,
            "{during} {after}"
        );
        assert_eq!(idle.ms(), after);
        before = after;
    }
}
