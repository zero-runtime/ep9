//! The wake-up handles (`handles.rs`): the order of POLL and CLOSE in the two forms of libuv, what
//! keeps the loop alive, and a signal from another thread. The orders are what node 24.22.1 shows with
//! message ports on Linux and macOS ([`Order::Listed`]) and on Windows ([`Order::Sent`]).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use super::*;

/// The limit of [`Loop::set_worker_busy`] for a loop that was busy when a worker ended, or was not.
fn limit(busy: bool) -> Duration {
    if busy { Duration::ZERO } else { Duration::MAX }
}

type Action = Box<dyn FnMut(&Kit)>;

/// Records the name of each task and runs the actions of it.
struct Kit {
    lp: Loop,
    clock: TestClock,
    signals: RefCell<HashMap<&'static str, (u32, Signal)>>,
    names: RefCell<HashMap<u32, String>>,
    log: RefCell<Vec<String>>,
}

struct Host {
    kit: Rc<Kit>,
    /// By the text of the log.
    actions: HashMap<&'static str, Action>,
}

impl Host {
    fn new(order: Order) -> Host {
        let clock = TestClock::new();
        let lp = Loop::new(Box::new(clock.clone()), Box::new(ParkReactor::new()));
        lp.core.borrow_mut().handles = Handles::new(order);
        Host {
            kit: Rc::new(Kit {
                lp,
                clock,
                signals: RefCell::default(),
                names: RefCell::default(),
                log: RefCell::default(),
            }),
            actions: HashMap::new(),
        }
    }

    fn on(&mut self, what: &'static str, f: impl FnMut(&Kit) + 'static) {
        self.actions.insert(what, Box::new(f));
    }

    fn run(&mut self) -> String {
        let kit = Rc::clone(&self.kit);
        assert_eq!(kit.lp.run(self, RunMode::Default), Stop::Done);
        kit.log.borrow().join(" ")
    }
}

impl Kit {
    fn open(&self, names: &[&'static str]) {
        for &name in names {
            let handle = self.lp.open_handle().expect("a handle");
            self.signals.borrow_mut().insert(name, handle);
        }
    }

    fn id(&self, name: &str) -> u32 {
        self.signals.borrow()[name].0
    }

    fn send(&self, names: &[&str]) {
        for name in names {
            self.signals.borrow()[name].1.send();
        }
    }

    fn send_from(&self, name: &str, source: Source) {
        self.signals.borrow()[name].1.send_from(source);
    }

    fn close(&self, names: &[&str]) {
        for name in names {
            self.lp.close_handle(self.id(name));
        }
    }

    fn immediate(&self, name: &str) {
        let id = self.lp.next_id();
        self.lp.add_immediate(id);
        self.names.borrow_mut().insert(id, name.to_string());
    }

    /// A completion of the thread pool, for the next POLL.
    fn op(&self, name: &str) {
        let id = self.lp.next_id();
        self.names.borrow_mut().insert(id, name.to_string());
        self.lp.start_op(id);
    }

    fn timer(&self, name: &str, delay: u64) {
        let id = self.lp.next_id();
        self.lp.add_timer(id, delay, false);
        self.names.borrow_mut().insert(id, name.to_string());
    }

    fn name(&self, id: u32) -> &'static str {
        let signals = self.signals.borrow();
        let mut found = signals.iter().filter(|(_, h)| h.0 == id);
        found.next().expect("a known handle").0
    }
}

impl TurnHost for Host {
    fn run_task(&mut self, task: Task) -> Turn {
        let text = match task {
            Task::Wake(id) | Task::First(id) => self.kit.name(id).to_string(),
            Task::Close(id) => format!("close-{}", self.kit.name(id)),
            Task::End(id) => format!("end-{}", self.kit.name(id)),
            Task::Signal(id) => format!("signal-{}", self.kit.name(id)),
            Task::Timer(id) | Task::Immediate(id) | Task::Completion { op: id, .. } => {
                self.kit.names.borrow()[&id].clone()
            }
            other => panic!("no such task here: {other:?}"),
        };
        self.kit.log.borrow_mut().push(text.clone());
        if let Some(f) = self.actions.get_mut(text.as_str()) {
            f(&self.kit);
        }
        Turn::Continue
    }
}

const BOTH: [Order; 2] = [Order::Listed, Order::Sent];

fn pick(order: Order, listed: &'static str, sent: &'static str) -> &'static str {
    match order {
        Order::Listed => listed,
        Order::Sent => sent,
    }
}

#[test]
fn marks_go_in_the_order_of_the_system() {
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["a", "b", "c", "d"]);
        kit.immediate("imm");
        // (a second send before the look is no second mark)
        kit.send(&["d", "c", "d", "b", "c"]);
        let mut first = true;
        h.on("c", move |k| {
            if std::mem::take(&mut first) {
                k.send(&["a", "b", "c", "d"]);
            }
        });
        h.on("imm", |k| {
            for name in ["a", "b", "c", "d"] {
                k.lp.set_handle_ref(k.id(name), false);
            }
            k.timer("t", 5);
        });
        // When `c` sends, `d` (the order of the list) or `b` (the order of the sends) still has its mark.
        let want = pick(order, "b c d imm a b c t", "d c b imm a c d t");
        assert_eq!(h.run(), want, "{order:?}");
        assert!(!kit.lp.alive());
    }
}

/// The marks of children (`c`, `d`) and of the end of a worker (`w`) beside those of two ports, in a loop that
/// was busy: all of them come before the immediate, as in node.
#[test]
fn each_kind_of_mark_has_its_place() {
    use Source::{Async, End, First};
    let marks = [
        (
            &[("p", Async), ("c", End), ("q", Async), ("w", First)][..],
            ["w p q end-c imm", "p end-c q w imm"],
        ),
        (
            &[("d", End), ("q", Async), ("c", End), ("p", Async)],
            ["p q end-c end-d imm", "end-d q end-c p imm"],
        ),
        // (the word of a worker that waits comes with its end)
        (
            &[("w", Async), ("q", Async), ("w", First), ("p", Async)],
            ["w p q imm close-w", "w q p imm close-w"],
        ),
        (
            &[("w", First), ("w", Async), ("d", End), ("p", Async)],
            ["w p end-d imm close-w", "w end-d p imm close-w"],
        ),
    ];
    for order in BOTH {
        for (sends, [listed, sent]) in marks {
            let mut h = Host::new(order);
            let kit = Rc::clone(&h.kit);
            kit.open(&["c", "p", "d", "w", "q"]);
            let closes = sends[0].0 == "w";
            h.on("w", move |k| {
                if closes {
                    k.close(&["w"])
                }
            });
            for (name, source) in sends {
                kit.send_from(name, *source);
            }
            for name in ["c", "p", "d", "w", "q"] {
                kit.lp.set_handle_ref(kit.id(name), false);
            }
            kit.lp.set_worker_busy(limit(true));
            std::thread::sleep(Duration::from_millis(12));
            kit.immediate("imm");
            assert_eq!(h.run(), pick(order, listed, sent), "{order:?} {sends:?}");
        }
    }
}

/// The signals of the system: each one is an event, behind the ports. One that waits when its
/// handle closes is gone, and a handle with no reference keeps no loop alive.
#[test]
fn signals_come_behind_the_ports() {
    use Source::{Async, End, Signal};
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["s", "t", "p", "d", "gone"]);
        for (name, source) in [
            ("s", Signal),
            ("d", End),
            ("t", Signal),
            ("s", Signal),
            ("gone", Signal),
            ("p", Async),
        ] {
            kit.send_from(name, source);
        }
        for name in ["s", "t", "p", "d", "gone"] {
            kit.lp.set_handle_ref(kit.id(name), false);
        }
        std::thread::sleep(Duration::from_millis(12));
        kit.immediate("imm");
        kit.immediate("more");
        // (one that a turn sends has the next POLL)
        let mut first = true;
        h.on("signal-t", move |k| {
            if std::mem::take(&mut first) {
                k.send_from("t", Signal);
                k.close(&["gone"]);
            }
        });
        h.on("more", |k| k.immediate("last"));
        let listed = match cfg!(target_os = "macos") {
            true => "p end-d signal-s signal-t signal-s imm more close-gone signal-t last",
            false => "p signal-s end-d signal-t signal-s imm more close-gone signal-t last",
        };
        let want = pick(
            order,
            listed,
            "signal-s end-d signal-t signal-s p imm more close-gone signal-t last",
        );
        assert_eq!(h.run(), want, "{order:?}");

        // Nothing but a signal: the loop ends, and does not wait for one.
        kit.log.borrow_mut().clear();
        kit.send_from("s", Signal);
        assert!(!kit.lp.alive(), "{order:?}");
        assert_eq!((h.run(), kit.clock.now_ms()), (String::new(), 0));
    }
}

/// libuv reads its pipe of signals behind all other events, 32 at a time: if one waited at the start of the pass, a
/// signal that a callback of the pass sends is read too, and also one that a signal sends if 32 were read at once.
#[test]
fn a_pass_reads_the_signals_last() {
    use Source::{Async, Signal};
    for order in BOTH {
        for (n, first, listed, sent) in [
            (1, "p", "p s t imm", "s p imm t"),
            (0, "p", "p imm t", "p imm t"),
            (31, "signal-s", "s*31 imm t", "s*31 imm t"),
            (32, "signal-s", "s*32 t imm", "s*32 imm t"),
        ] {
            let mut h = Host::new(order);
            let kit = Rc::clone(&h.kit);
            kit.open(&["s", "t", "p"]);
            (0..n).for_each(|_| kit.send_from("s", Signal));
            if first == "p" {
                kit.send_from("p", Async);
            }
            kit.immediate("imm");
            let mut once = true;
            h.on(first, move |k| {
                if std::mem::take(&mut once) {
                    k.send_from("t", Signal);
                }
            });
            h.on("signal-t", |k| k.close(&["s", "t", "p"]));
            let log = h.run().replace("signal-", "");
            let log = log.split(" close-").next().unwrap_or_default();
            let want = pick(order, listed, sent).replace(&format!("s*{n}"), "s ".repeat(n).trim());
            assert_eq!(log, want, "{order:?} {n}");
        }
    }
}

/// The handle of a listener that goes while its signal waits closes behind the next POLL, so the signals of the others
/// have their turn, also if nothing else keeps the loop alive.
#[test]
fn a_listener_with_a_signal_closes_after_the_next_poll() {
    use Source::Signal;
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["s", "t"]);
        for name in ["s", "t"] {
            kit.lp.set_handle_ref(kit.id(name), false);
        }
        kit.immediate("imm");
        h.on("imm", |k| {
            k.send_from("s", Signal);
            k.send_from("t", Signal);
            k.send_from("s", Signal);
            k.close(&["s"]);
        });
        assert_eq!(h.run(), "imm signal-t close-s", "{order:?}");
        assert!(!kit.lp.alive(), "{order:?}");
        // With no signal that waits it closes at once.
        kit.log.borrow_mut().clear();
        kit.send_from("t", Signal);
        kit.immediate("imm");
        h.on("imm", |k| k.close(&["t"]));
        assert_eq!(h.run(), "signal-t imm close-t", "{order:?}");
        assert!(!kit.lp.alive(), "{order:?}");
    }
}

/// The end of a child that came just now waits for the next look at its streams, and then for the pass behind their
/// CLOSE; with no stream it does not wait.
#[test]
fn the_end_of_a_child_comes_behind_its_streams() {
    for order in BOTH {
        // (the marks are young, or the loop has waited for them: no clock decides)
        for old in [false, true] {
            let mut handles = Handles::new(order);
            handles.child_busy = limit(old);
            let waker = || Reactor::waker(&ParkReactor::new());
            let (c, end_c) = handles.open(waker).expect("a handle");
            let (d, end_d) = handles.open(waker).expect("a handle");
            end_c.send_from(Source::End);
            end_d.send_from(Source::End);
            // What each pass serves of the streams of `c`, and the ends that come in it. A process that writes on puts
            // the end off for 2 passes only.
            let passes: [(u32, &[u32]); 3] = match old {
                false => [(0, &[d]), (1, &[]), (1, &[c])],
                true => [(1, &[c, d]), (0, &[]), (0, &[])],
            };
            for (i, (streams, want)) in passes.into_iter().enumerate() {
                let Some(mut sweep) = handles.start_sweep(false) else {
                    assert!(want.is_empty(), "{order:?} {old} {i}");
                    continue;
                };
                sweep.look_again(|child| child == c);
                (0..streams).for_each(|_| sweep.stream(c));
                let mut got = Vec::new();
                while let Some((id, source)) = handles.next(&mut sweep) {
                    assert_eq!(source, Source::End);
                    got.push(id);
                }
                handles.end_sweep();
                assert_eq!(got, want, "{order:?} {old} {i}");
            }
            assert!(!handles.ready());
        }
    }
}

#[test]
fn handles_close_last_first() {
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["a", "b", "c", "d"]);
        kit.immediate("imm");
        kit.close(&["a", "b", "a", "c"]);
        // A send to a handle that closes does nothing.
        kit.send(&["a", "b"]);
        assert!(!kit.lp.handle_open(kit.id("a")) && kit.lp.handle_open(kit.id("d")));
        assert_eq!(kit.lp.handle_ref(kit.id("a")), Some(true));
        kit.lp.set_handle_ref(kit.id("a"), false);
        assert_eq!(kit.lp.handle_ref(kit.id("a")), Some(false));
        kit.lp.set_handle_ref(kit.id("a"), true);
        h.on("close-b", |k| {
            k.close(&["d"]);
            k.immediate("late");
        });
        let want = pick(
            order,
            "imm close-c close-b close-a late close-d",
            "imm close-c close-b close-d close-a late",
        );
        assert_eq!(h.run(), want, "{order:?}");
        assert_eq!(kit.lp.handle_ref(kit.id("a")), None);
        assert!(!kit.lp.alive());
        assert_eq!(kit.clock.now_ms(), 0, "no wait");
    }
}

#[test]
fn a_mark_puts_a_close_off_on_windows() {
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["a", "b", "c"]);
        kit.send(&["b"]);
        kit.close(&["b", "a"]);
        // The immediate runs after the POLL that takes the mark, before CLOSE; closed in it: the
        // mark is there until the next POLL.
        kit.immediate("imm");
        h.on("imm", |k| {
            k.send(&["c"]);
            k.close(&["c"]);
            k.immediate("next");
        });
        let want = pick(
            order,
            "imm close-c close-a close-b next",
            "imm close-b close-a next close-c",
        );
        assert_eq!(h.run(), want, "{order:?}");
        assert!(!kit.lp.alive());
    }
}

#[test]
fn a_reference_keeps_the_loop_alive() {
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["a", "b"]);
        assert!(kit.lp.alive());
        kit.lp.set_handle_ref(kit.id("a"), false);
        kit.lp.set_handle_ref(kit.id("a"), false);
        assert!(kit.lp.alive());
        kit.lp.set_handle_ref(kit.id("b"), false);
        assert!(!kit.lp.alive());
        // Nothing keeps the loop alive: a mark is not served.
        kit.send(&["a"]);
        assert_eq!(h.run(), "");
        // A handle without a reference that closes keeps it alive until its callback.
        kit.close(&["b"]);
        assert!(kit.lp.alive());
        kit.lp.set_handle_ref(kit.id("b"), true);
        assert_eq!(h.run(), "a close-b");
        assert!(!kit.lp.alive());
        // A timer still ends a wait of a loop with a handle.
        kit.open(&["c"]);
        kit.timer("t", 7);
        h.on("t", |k| k.close(&["c"]));
        kit.log.borrow_mut().clear();
        assert_eq!(h.run(), "t close-c");
        assert_eq!(kit.clock.now_ms(), 7);
    }
}

#[test]
fn a_handle_made_in_a_pass_waits_for_the_next_one() {
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["a", "b"]);
        kit.send(&["a", "b"]);
        kit.immediate("imm");
        h.on("a", |k| {
            k.open(&["new"]);
            k.send(&["new"]);
            k.close(&["b"]);
        });
        h.on("new", |k| k.close(&["new", "a"]));
        assert_eq!(h.run(), "a imm close-b new close-a close-new", "{order:?}");
    }
}

/// The place in the list of a handle that is opened in a pass, or by a completion.
#[test]
fn a_new_handle_comes_behind_the_running_one() {
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["a", "b", "c"]);
        kit.send(&["a", "b"]);
        kit.op("fs");
        h.on("fs", |k| {
            k.open(&["f1", "f2"]);
            // (not in this pass)
            k.send(&["f2"]);
        });
        let mut first = true;
        h.on("a", move |k| {
            if std::mem::take(&mut first) {
                k.open(&["a1", "a2"]);
                k.immediate("imm");
            }
        });
        let mut first = true;
        h.on("b", move |k| {
            if std::mem::take(&mut first) {
                k.open(&["b1"]);
            }
        });
        h.on("imm", |k| {
            // (at the end of the list)
            k.open(&["last"]);
            k.send(&["last", "c", "b1", "b", "a2", "a1", "a", "f1", "f2"]);
            k.immediate("end");
        });
        h.on("end", |k| {
            let names: Vec<&str> = k.signals.borrow().keys().copied().collect::<Vec<&str>>();
            names
                .iter()
                .for_each(|n| k.lp.set_handle_ref(k.id(n), false));
        });
        let want = pick(
            order,
            "fs a b imm f1 f2 a a1 a2 b b1 c last end",
            "fs a b imm f2 last c b1 b a2 a1 a f1 end",
        );
        assert_eq!(h.run(), want, "{order:?}");
    }
}

/// A mark that a completion makes: libuv's list has the thread pool first, so an older handle is still
/// to come in the pass; on Windows it is a new packet, for the next POLL.
#[test]
fn a_mark_of_a_completion() {
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["a", "b"]);
        kit.op("fs");
        h.on("fs", |k| {
            k.send(&["b", "a"]);
            k.immediate("imm");
        });
        h.on("a", |k| k.close(&["a", "b"]));
        let want = pick(
            order,
            "fs a imm close-b close-a",
            "fs imm b a close-b close-a",
        );
        assert_eq!(h.run(), want, "{order:?}");
    }
}

/// A worker ends while the callback of a completion runs for long: its end comes in that pass, before the ports.
/// While the callback of a port runs, it comes in the next one (libuv's list has it behind the thread pool), and
/// so does the end of a worker that has just ended.
#[test]
fn a_worker_that_ends_in_a_completion() {
    for (from, order, busy, want) in [
        ("fs", Order::Listed, true, "fs w p imm end-c"),
        ("fs", Order::Listed, false, "fs p imm w end-c"),
        ("fs", Order::Sent, true, "fs imm p w end-c"),
        ("q", Order::Listed, true, "q p imm w end-c"),
        ("q", Order::Listed, false, "q p imm w end-c"),
        ("q", Order::Sent, true, "q imm p w end-c"),
    ] {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["q", "p", "w", "c"]);
        for name in ["q", "p", "w", "c"] {
            kit.lp.set_handle_ref(kit.id(name), false);
        }
        kit.lp.set_worker_busy(limit(busy));
        h.on(from, move |k| {
            k.send(&["p"]);
            k.send_from("w", Source::First);
            k.send_from("c", Source::End);
            k.immediate("imm");
            k.timer("keep", 5);
        });
        if from == "fs" {
            kit.op("fs");
        } else {
            kit.send(&["q"]);
            kit.immediate("first");
        }
        let got = h.run().replace("first ", "").replace(" keep", "");
        assert_eq!(got, want, "{from} {order:?} {busy}");
    }
}

/// The end of a worker (`w`: `online`, then its error, which queues an immediate `e`, then its end) that comes with
/// the messages of its port (`p`): each in a pass of its own behind them, however often a listener throws (the port
/// has a new mark then). Another port (`u`) holds them up for two passes at most. Not if the loop was busy for long.
#[test]
fn the_end_of_a_worker_comes_behind_its_messages() {
    for order in BOTH {
        for (own, other, busy, listed, sent) in [
            (0, 0, false, "w p u imm w e w", "w u p imm w e w"),
            (1, 0, false, "w p u imm p w e w", "w u p imm p w e w"),
            (
                5,
                0,
                false,
                "w p u imm p p p p p w e w",
                "w u p imm p p p p p w e w",
            ),
            (
                0,
                5,
                false,
                "w p u imm u w w u e u u u",
                "w u p imm u w w u e u u u",
            ),
            (0, 0, true, "w w w p u imm e", "w u p w w imm e"),
        ] {
            let mut h = Host::new(order);
            let kit = Rc::clone(&h.kit);
            kit.open(&["w", "p", "u"]);
            for name in ["w", "p", "u"] {
                kit.lp.set_handle_ref(kit.id(name), false);
            }
            kit.lp.set_worker_port(kit.id("w"), kit.id("p"));
            kit.lp.set_worker_busy(limit(busy));
            kit.send(&["w", "u", "p"]);
            kit.send_from("w", Source::First);
            kit.send_from("w", Source::First);
            kit.immediate("imm");
            for (name, mut left) in [("p", own), ("u", other)] {
                h.on(name, move |k| {
                    if left > 0 {
                        left -= 1;
                        k.send(&[name]);
                    }
                });
            }
            let mut words = 0;
            h.on("w", move |k| {
                words += 1;
                if words == 2 {
                    k.immediate("e");
                }
            });
            // (it keeps the loop alive)
            kit.timer("t", 5);
            let got = h.run().replace(" t", "");
            let want = pick(order, listed, sent);
            assert_eq!(got, want, "{order:?} {own} {other} {busy}");
        }
    }
}

/// The end of a worker with no reference that a pass had and put off comes, although nothing else keeps the loop
/// alive. One that comes behind the last pass does not, and a worker that runs on ends no wait.
#[test]
fn the_end_of_a_worker_with_no_reference() {
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        kit.open(&["w", "p"]);
        for name in ["w", "p"] {
            kit.lp.set_handle_ref(kit.id(name), false);
        }
        kit.lp.set_worker_port(kit.id("w"), kit.id("p"));
        kit.lp.set_worker_busy(limit(false));
        kit.send(&["p"]);
        kit.send_from("w", Source::First);
        assert!(!kit.lp.alive());
        kit.immediate("imm");
        h.on("w", |k| k.close(&["w"]));
        assert_eq!(h.run(), "p imm w close-w", "{order:?}");
        assert!(!kit.lp.alive());

        kit.open(&["w"]);
        kit.lp.set_handle_ref(kit.id("w"), false);
        kit.log.borrow_mut().clear();
        kit.immediate("last");
        h.on("last", |k| k.send_from("w", Source::First));
        assert_eq!(h.run(), "last", "{order:?}");
    }
}

/// A loop that waited was not busy, however late its thread gets a processor. But what comes in a callback behind the
/// wait comes to a busy loop. The order of the pass and the worker (`Loop::was_busy`) decide the same.
#[test]
fn a_loop_that_waited_was_not_busy() {
    let waker = Reactor::waker(&ParkReactor::new());
    for (waited, completion, busy) in [
        (true, false, false),
        (false, false, true),
        (true, true, true),
        (false, true, true),
    ] {
        let mut h = Handles::new(Order::Listed);
        h.worker_busy = limit(true);
        let (id, w) = h.open(|| waker.clone()).expect("a handle");
        let (port, p) = h.open(|| waker.clone()).expect("a handle");
        h.set_port(id, port);
        let send = || {
            // (later than the end of the wait, by the clock of the system)
            std::thread::sleep(Duration::from_millis(2));
            p.send();
            w.send_from(Source::First);
            Instant::now()
        };
        let (mut sweep, at) = if completion {
            let mut sweep = h.start_sweep(waited);
            assert!(sweep.is_none());
            h.completion(&mut sweep);
            (sweep, send())
        } else {
            let at = send();
            (h.start_sweep(waited), at)
        };
        let sweep = sweep.as_mut().expect("a pass");
        let first = match busy {
            true => (id, Source::First),
            false => (port, Source::Async),
        };
        let text = format!("{waited} {completion}");
        assert_eq!(h.next(sweep), Some(first), "{text}");
        assert_eq!(h.was_busy(at), busy, "{text}");
    }

    // An error that comes in the wait, and the end behind it in a completion: the end decides for both.
    let mut h = Handles::new(Order::Listed);
    h.worker_busy = limit(true);
    let (id, w) = h.open(|| waker.clone()).expect("a handle");
    let (port, p) = h.open(|| waker.clone()).expect("a handle");
    h.set_port(id, port);
    p.send();
    w.send_from(Source::First);
    let mut sweep = h.start_sweep(true);
    h.completion(&mut sweep);
    std::thread::sleep(Duration::from_millis(2));
    w.send_from(Source::First);
    let mut sweep = sweep.expect("a pass");
    let mut got = || h.next(&mut sweep);
    let want = [
        (id, Source::First),
        (id, Source::First),
        (port, Source::Async),
    ];
    assert_eq!([got(), got(), got()], want.map(Some));
}

/// uv_run runs the timers at the end of an iteration, and then it ends if nothing is alive. Only the
/// timers before the first iteration have a POLL behind them.
#[test]
fn a_run_ends_after_its_last_timer() {
    for order in BOTH {
        for (delay, want) in [(5, "t"), (0, "t a")] {
            let mut h = Host::new(order);
            let kit = Rc::clone(&h.kit);
            kit.open(&["a"]);
            kit.lp.set_handle_ref(kit.id("a"), false);
            kit.timer("t", delay);
            h.on("t", |k| k.send(&["a"]));
            assert_eq!(h.run(), want, "{order:?}");
        }
    }
}

/// libuv's list as it is (uv__async_io): the model of [`random_passes_have_the_order_of_libuv`].
#[derive(Default)]
struct Model {
    /// The handles, with their marks.
    list: VecDeque<(u32, bool)>,
    /// Those that the running pass has not reached.
    queue: VecDeque<(u32, bool)>,
}

impl Model {
    fn send(&mut self, id: u32) {
        let mut all = self.list.iter_mut().chain(&mut self.queue);
        all.find(|h| h.0 == id).expect("an open handle").1 = true;
    }

    fn close(&mut self, id: u32) {
        self.list.retain(|h| h.0 != id);
        self.queue.retain(|h| h.0 != id);
    }

    fn next(&mut self) -> Option<u32> {
        while let Some((id, marked)) = self.queue.pop_front() {
            self.list.push_back((id, false));
            if marked {
                return Some(id);
            }
        }
        None
    }
}

#[test]
fn random_passes_have_the_order_of_libuv() {
    let mut seed: u32 = 1;
    let mut below = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    for (few, most) in [(true, 40), (false, 400)] {
        let mut m = Model::default();
        let mut h = Handles::new(Order::Listed);
        let mut open: Vec<(u32, Signal)> = Vec::new();
        let waker = Reactor::waker(&ParkReactor::new());
        let mut served = 0;
        for _ in 0..if few { 1000 } else { 20 } {
            // The steps of one callback, here or in a pass.
            let mut steps = |m: &mut Model, h: &mut Handles| {
                for _ in 0..below(if few { 4 } else { 40 }) {
                    match below(8) {
                        0..=2 if open.len() < most => {
                            let (id, signal) = h.open(|| waker.clone()).expect("a handle");
                            open.push((id, signal));
                            m.list.push_back((id, false));
                        }
                        3 if few && !open.is_empty() => {
                            let (id, _) = open.swap_remove(below(open.len()));
                            h.close(id);
                            m.close(id);
                        }
                        _ if !open.is_empty() => {
                            let (id, signal) = &open[below(open.len())];
                            signal.send();
                            m.send(*id);
                        }
                        _ => {}
                    }
                }
            };
            steps(&mut m, &mut h);
            let marked = m.list.iter().any(|h| h.1);
            let mut sweep = h.start_sweep(false);
            // (also for the mark of a handle that closes)
            assert!(sweep.is_some() || !marked);
            std::mem::swap(&mut m.list, &mut m.queue);
            for _ in 0..served % 3 {
                h.completion(&mut sweep);
                steps(&mut m, &mut h);
            }
            if let Some(sweep) = &mut sweep {
                loop {
                    let id = h.next(sweep).map(|(id, _)| id);
                    assert_eq!(id, m.next());
                    if id.is_none() {
                        break;
                    }
                    served += 1;
                    steps(&mut m, &mut h);
                }
            } else {
                std::mem::swap(&mut m.list, &mut m.queue);
            }
            h.end_sweep();
            let mut pass = h.start_closes();
            while h.next_close(&mut pass).is_some() {}
            let list: Vec<u32> = m.list.iter().map(|h| h.0).collect::<Vec<u32>>();
            assert_eq!(h.listed().0, list);
        }
        assert!(served > 2000, "{served}");
    }
}

/// A socket that a close callback closes waits for the next CLOSE, on Linux and macOS as all handles do.
#[test]
fn a_socket_that_a_close_callback_closes_is_late() {
    for order in BOTH {
        let mut h = Handles::new(order);
        h.close_sock(1);
        let mut pass = h.start_closes();
        assert_eq!(h.next_close(&mut pass), Some(Closed::Sock(1)), "{order:?}");
        h.close_sock(2);
        assert_eq!(h.next_close(&mut pass), None, "{order:?}");
        assert!(h.closes() && h.alive());
        let mut pass = h.start_closes();
        assert_eq!(h.next_close(&mut pass), Some(Closed::Sock(2)), "{order:?}");
        assert_eq!(h.next_close(&mut pass), None, "{order:?}");
        h.close_sock(3);
        let mut pass = h.start_closes();
        assert_eq!(h.next_close(&mut pass), Some(Closed::Sock(3)), "{order:?}");
        assert!(!h.closes());
    }
}

/// Many handles in one place of the list: each new one moves only a few others.
#[test]
fn a_new_handle_moves_few_others() {
    let waker = Reactor::waker(&ParkReactor::new());
    // Each pass opens one behind the first handle, or 100 one behind the other.
    for (passes, each) in [(20_000u32, 1u32), (200, 100)] {
        let mut h = Handles::new(Order::Listed);
        let (_, first) = h.open(|| waker.clone()).expect("a handle");
        for _ in 0..1000 {
            h.open(|| waker.clone()).expect("a handle");
        }
        let mut want: VecDeque<u32> = (2..=1001).collect::<VecDeque<u32>>();
        for _ in 0..passes {
            first.send();
            let mut sweep = h.start_sweep(false).expect("a mark");
            assert_eq!(h.next(&mut sweep), Some((1, Source::Async)));
            let new: Vec<u32> = (0..each)
                .map(|_| h.open(|| waker.clone()).expect("a handle").0)
                .collect::<Vec<u32>>();
            new.iter().rev().for_each(|&id| want.push_front(id));
            assert_eq!(h.next(&mut sweep), None);
            h.end_sweep();
        }
        want.push_front(1);
        let (list, moves) = h.listed();
        assert!(want == list);
        let per_handle = moves / u64::from(passes * each);
        assert!(per_handle < 40, "{per_handle} moves for each new handle");
    }
}

#[test]
fn a_signal_from_another_thread_ends_the_wait() {
    for order in BOTH {
        let mut h = Host::new(order);
        let kit = Rc::clone(&h.kit);
        // (a real clock: the wait has no limit)
        kit.open(&["a"]);
        let signal = kit.signals.borrow()["a"].1.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            signal.send();
            signal.send();
        });
        h.on("a", |k| k.close(&["a"]));
        let got = h.run();
        t.join().expect("the other thread");
        assert!(got == "a close-a", "{got}");
    }
}
