//! The wake-up handles (`handles.rs`): the order of POLL and CLOSE in the two forms of libuv, what
//! keeps the loop alive, and a signal from another thread. The orders are what node 24.22.1 shows with
//! message ports on Linux and macOS ([`Order::Created`]) and on Windows ([`Order::Sent`]).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use super::*;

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
            Task::Wake(id) => self.kit.name(id).to_string(),
            Task::Close(id) => format!("close-{}", self.kit.name(id)),
            Task::Timer(id) | Task::Immediate(id) => self.kit.names.borrow()[&id].clone(),
            other => panic!("no such task here: {other:?}"),
        };
        self.kit.log.borrow_mut().push(text.clone());
        if let Some(f) = self.actions.get_mut(text.as_str()) {
            f(&self.kit);
        }
        Turn::Continue
    }
}

const BOTH: [Order; 2] = [Order::Created, Order::Sent];

fn pick(order: Order, created: &'static str, sent: &'static str) -> &'static str {
    match order {
        Order::Created => created,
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
        // When `c` sends, `d` (created order) or `b` (sent order) still has its mark.
        let want = pick(order, "b c d imm a b c t", "d c b imm a c d t");
        assert_eq!(h.run(), want, "{order:?}");
        assert!(!kit.lp.alive());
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
