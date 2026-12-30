//! The queue of a message port: node's `MessagePortData` and `SiblingGroup`
//! (src/node_messaging.cc). No `ep9_vm` value and no loop state is in here, so the two ends of a
//! channel can live on two threads: `End` is `Send + Sync`, and an owner is told of a letter by the
//! [`Signal`] of its loop.
//!
//! ```text
//!  End::pair()                 End a ◄── Group (no name) ──► End b          MessageChannel
//!  End::named(names, "x")      End ─┬─ Group "x" ─┬─ End ...                BroadcastChannel
//!
//!  a.dispatch(message) ─► a Letter in the queue of each other end of the group ─► its Signal
//!  an End ends (dropped) ─► it leaves the group; the other end of a pair gets Letter::Close
//!  a transferred port = its End in the `ends` of a message: letters wait in it, with no owner
//! ```
//!
//! An `End` has one owner at a time: the port of a runtime, or a message. Lock order: the ends of a
//! group, then the queue of an end, then the inbox of a loop.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use crate::clone::Wire;
use crate::loop_::Signal;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic on another thread leaves each of these values whole.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The bytes of a transferred ArrayBuffer. They belong to no isolate, so the port that reads them can
/// be on another thread.
pub(crate) struct Store {
    pub(crate) bytes: Vec<u8>,
    /// The maximum byte length of a resizable one.
    pub(crate) max: Option<u64>,
}

/// What a message moves, in the order of its transfer list.
#[derive(Default)]
pub(crate) struct Cargo {
    /// The ends of the transferred ports.
    pub(crate) ends: Vec<Arc<End>>,
    /// The transferred ArrayBuffers.
    pub(crate) stores: Vec<Store>,
}

/// One serialized value (node's `Message`). A named group gives one message to several ends.
pub(crate) struct Message {
    pub(crate) wire: Wire,
    /// The first read takes it.
    cargo: Mutex<Cargo>,
}

impl Message {
    pub(crate) fn new(wire: Wire, cargo: Cargo) -> Message {
        Message {
            wire,
            cargo: Mutex::new(cargo),
        }
    }

    pub(crate) fn take_cargo(&self) -> Cargo {
        std::mem::take(&mut *lock(&self.cargo))
    }

    /// node's `has_transferables`: the message can have one reader only.
    fn one_reader(&self) -> bool {
        let cargo = lock(&self.cargo);
        self.wire.hosts || !cargo.stores.is_empty() || !cargo.ends.is_empty()
    }
}

/// An entry of the queue of an [`End`].
pub(crate) enum Letter {
    Message(Arc<Message>),
    /// The other end has ended.
    Close,
}

struct Queue {
    letters: VecDeque<Letter>,
    owner: Option<Signal>,
}

/// One end of a channel (node's `MessagePortData`).
pub(crate) struct End {
    queue: Mutex<Queue>,
    group: Mutex<Option<Arc<Group>>>,
}

/// The ends that get the messages of each other.
struct Group {
    ends: Mutex<Vec<Weak<End>>>,
    /// The name and the table that has it (a BroadcastChannel).
    name: Option<(String, GroupNames)>,
}

/// The named groups that a set of runtimes shares.
#[derive(Clone, Default)]
pub(crate) struct GroupNames(Arc<Mutex<BTreeMap<String, Weak<Group>>>>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some((name, names)) = &self.name {
            let mut names = lock(&names.0);
            // (a new group can have the name already)
            if names.get(name).is_some_and(|g| g.strong_count() == 0) {
                names.remove(name);
            }
        }
    }
}

/// What became of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sent {
    Yes,
    /// No other end is there.
    Nobody,
    /// The other end was in the transfer list of its own message: the channel is lost.
    ToItself,
    /// More than one reader for a value that has one.
    TooMany,
}

impl End {
    fn new() -> Arc<End> {
        Arc::new(End {
            queue: Mutex::new(Queue {
                letters: VecDeque::new(),
                owner: None,
            }),
            group: Mutex::new(None),
        })
    }

    /// The two ends of a channel.
    pub(crate) fn pair() -> [Arc<End>; 2] {
        let ends = [End::new(), End::new()];
        let group = Arc::new(Group {
            ends: Mutex::new(ends.iter().map(Arc::downgrade).collect::<Vec<Weak<End>>>()),
            name: None,
        });
        for e in &ends {
            *lock(&e.group) = Some(Arc::clone(&group));
        }
        ends
    }

    /// A new end of the group `name`.
    pub(crate) fn named(names: &GroupNames, name: &str) -> Arc<End> {
        let end = End::new();
        let group = {
            let mut table = lock(&names.0);
            table.get(name).and_then(Weak::upgrade).unwrap_or_else(|| {
                let group = Arc::new(Group {
                    ends: Mutex::new(Vec::new()),
                    name: Some((name.to_string(), names.clone())),
                });
                table.insert(name.to_string(), Arc::downgrade(&group));
                group
            })
        };
        lock(&group.ends).push(Arc::downgrade(&end));
        *lock(&end.group) = Some(group);
        end
    }

    /// The port with the signal `owner` has this end now. Letters that wait in it need a look. The
    /// port of a `moved` end looks in any case (`MessagePort::New`): on Windows the first signal is its
    /// place among the other ports.
    pub(crate) fn attach(&self, owner: Signal, moved: bool) {
        let mut q = lock(&self.queue);
        if moved || !q.letters.is_empty() {
            owner.send();
        }
        q.owner = Some(owner);
    }

    /// No port has this end now.
    pub(crate) fn detach(&self) {
        lock(&self.queue).owner = None;
    }

    /// The number of letters that wait.
    pub(crate) fn waiting(&self) -> usize {
        lock(&self.queue).letters.len()
    }

    /// The next letter; with `closes_only` (the port does not receive) only a [`Letter::Close`].
    pub(crate) fn take(&self, closes_only: bool) -> Option<Letter> {
        let mut q = lock(&self.queue);
        if closes_only && !matches!(q.letters.front(), Some(Letter::Close)) {
            return None;
        }
        q.letters.pop_front()
    }

    fn push(&self, letter: Letter) {
        let mut q = lock(&self.queue);
        q.letters.push_back(letter);
        if let Some(owner) = &q.owner {
            owner.send();
        }
    }

    /// Gives `message` to every other end of the group (`SiblingGroup::Dispatch`).
    pub(crate) fn dispatch(&self, message: Message) -> Sent {
        let Some(group) = lock(&self.group).clone() else {
            return Sent::Nobody;
        };
        let ends = lock(&group.ends);
        if ends.len() <= 1 {
            return Sent::Nobody;
        }
        if ends.len() > 2 && message.one_reader() {
            return Sent::TooMany;
        }
        // The message and these ends drop after the lock: the end of an `End` takes it.
        let others = ends
            .iter()
            .filter(|e| !std::ptr::eq(e.as_ptr(), self))
            .filter_map(Weak::upgrade)
            .collect::<Vec<Arc<End>>>();
        let own = lock(&message.cargo)
            .ends
            .iter()
            .any(|e| others.iter().any(|o| Arc::ptr_eq(e, o)));
        if own {
            drop(ends);
            return Sent::ToItself;
        }
        let message = Arc::new(message);
        for other in &others {
            other.push(Letter::Message(Arc::clone(&message)));
        }
        drop(ends);
        Sent::Yes
    }

    /// Leaves the group; the end that is alone in a pair then gets [`Letter::Close`]
    /// (`SiblingGroup::Disentangle`).
    fn leave(&self) {
        let Some(group) = lock(&self.group).take() else {
            return;
        };
        let alone = {
            let mut ends = lock(&group.ends);
            ends.retain(|e| !std::ptr::eq(e.as_ptr(), self));
            match ends.as_slice() {
                [other] if group.name.is_none() => other.upgrade(),
                _ => None,
            }
        };
        if let Some(other) = alone {
            other.push(Letter::Close);
        }
    }
}

impl Drop for End {
    /// Leaves the group. The ends in the letters that nobody read end too, one after the other: a
    /// port in a message to a port in a message ... can be any number deep.
    fn drop(&mut self) {
        self.leave();
        let mut unread: Vec<Arc<End>> = Vec::new();
        self.empty(&mut unread);
        while let Some(end) = unread.pop() {
            // (the message was its one owner; it stays in its place, because the group knows an end by
            // its address)
            end.leave();
            end.empty(&mut unread);
        }
    }
}

impl End {
    /// Drops the letters; the ends in them go to `ends`.
    fn empty(&self, ends: &mut Vec<Arc<End>>) {
        let letters = std::mem::take(&mut lock(&self.queue).letters);
        for letter in letters {
            if let Letter::Message(m) = letter
                && let Some(m) = Arc::into_inner(m)
            {
                ends.append(&mut m.take_cargo().ends);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::loop_::{Loop, MonotonicClock, ParkReactor, RunMode, Stop, Task, Turn, TurnHost};

    fn message(ends: Vec<Arc<End>>) -> Message {
        let stores = Vec::new();
        Message::new(Wire::default(), Cargo { ends, stores })
    }

    fn bytes(bytes: Vec<u8>) -> Message {
        let stores = vec![Store { bytes, max: None }];
        let ends = Vec::new();
        Message::new(Wire::default(), Cargo { ends, stores })
    }

    fn count(end: &End) -> (usize, usize) {
        let q = lock(&end.queue);
        let closes = q
            .letters
            .iter()
            .filter(|l| matches!(l, Letter::Close))
            .count();
        (q.letters.len() - closes, closes)
    }

    #[test]
    fn ends_and_messages_can_go_to_another_thread() {
        fn both<T: Send + Sync>() {}
        both::<End>();
        both::<Message>();
        both::<Signal>();
        let [a, b] = End::pair();
        let t = std::thread::spawn(move || {
            assert_eq!(b.dispatch(message(Vec::new())), Sent::Yes);
            // `b` ends here.
        });
        t.join().expect("the other thread");
        assert_eq!(count(&a), (1, 1));
        assert_eq!(a.dispatch(message(Vec::new())), Sent::Nobody);
    }

    /// One thread of [`two_loops_on_two_threads_talk`]: a loop with one port. It sends the bytes of a
    /// message back with 1 more in the first byte, and `left` messages later it closes the port.
    struct Peer {
        lp: Rc<Loop>,
        end: Option<Arc<End>>,
        /// The first bytes of the messages that came, one after the other.
        got: Vec<u8>,
        left: usize,
        closed: usize,
    }

    impl TurnHost for Peer {
        fn run_task(&mut self, task: Task) -> Turn {
            match task {
                Task::Wake(id) => {
                    let end = self.end.clone().expect("an open port");
                    while self.lp.handle_open(id) {
                        match end.take(false) {
                            Some(Letter::Message(m)) => {
                                let store = m.take_cargo().stores.pop().expect("a store");
                                self.got.push(store.bytes[0]);
                                self.left -= 1;
                                if self.left == 0 {
                                    self.lp.close_handle(id);
                                }
                                let mut back = store.bytes;
                                back[0] = back[0].wrapping_add(1);
                                end.dispatch(bytes(back));
                            }
                            Some(Letter::Close) => self.lp.close_handle(id),
                            None => break,
                        }
                    }
                }
                Task::Close(_) => {
                    let end = self.end.take().expect("an open port");
                    end.detach();
                    self.closed += 1;
                }
                _ => panic!("no other task"),
            }
            Turn::Continue
        }
    }

    /// Runs a loop with the port `end` on this thread until nothing keeps it alive.
    fn peer(end: Arc<End>, left: usize, first: &[u8]) -> (Vec<u8>, usize) {
        let lp = Rc::new(Loop::new(
            Box::new(MonotonicClock::new()),
            Box::new(ParkReactor::new()),
        ));
        let (_, signal) = lp.open_handle().expect("a handle");
        end.attach(signal, false);
        for &b in first {
            end.dispatch(bytes(vec![b; 100]));
        }
        let mut p = Peer {
            lp: Rc::clone(&lp),
            end: Some(end),
            got: Vec::new(),
            left,
            closed: 0,
        };
        assert_eq!(lp.run(&mut p, RunMode::Default), Stop::Done);
        (p.got, p.closed)
    }

    /// The queue and the wake for two threads: each loop sleeps in POLL between two messages, a letter
    /// from the other thread wakes it, and the end of one port ends the other loop.
    #[test]
    fn two_loops_on_two_threads_talk() {
        for burst in [1usize, 7] {
            let [a, b] = End::pair();
            // (letters that come before the other thread has the port wait in it)
            assert_eq!(b.dispatch(bytes(vec![200; 100])), Sent::Yes);
            let other = std::thread::spawn(move || peer(b, usize::MAX, &[]));
            let first = vec![0; burst];
            let (got, closed) = peer(a, 3000, &first);
            assert_eq!((got.len(), got[0], closed), (3000, 200, 1));
            let (got, closed) = other.join().expect("the other thread");
            assert_eq!(closed, 1);
            assert_eq!(got.len(), 3000 + burst);
            assert_eq!(&got[..burst], &first[..]);
        }
    }

    /// The port of a moved end looks once also if no letter waits: on Windows that signal is its place among
    /// the other ports.
    #[test]
    fn the_port_of_a_moved_end_looks_once() {
        struct Wakes(usize);
        impl TurnHost for Wakes {
            fn run_task(&mut self, task: Task) -> Turn {
                self.0 += usize::from(matches!(task, Task::Wake(_)));
                Turn::Continue
            }
        }
        for (moved, letters, wakes) in [(false, 0, 0), (true, 0, 1), (false, 2, 1), (true, 2, 1)] {
            let lp = Loop::new(
                Box::new(MonotonicClock::new()),
                Box::new(ParkReactor::new()),
            );
            let [a, b] = End::pair();
            for _ in 0..letters {
                assert_eq!(b.dispatch(message(Vec::new())), Sent::Yes);
            }
            let (_, signal) = lp.open_handle().expect("a handle");
            a.attach(signal, moved);
            let mut host = Wakes(0);
            for _ in 0..3 {
                lp.run(&mut host, RunMode::NoWait);
            }
            assert_eq!(host.0, wakes, "moved {moved}, {letters} letters");
        }
    }

    #[test]
    fn a_transferred_end_keeps_its_letters() {
        let [a, b] = End::pair();
        let [c, d] = End::pair();
        assert_eq!(c.dispatch(message(Vec::new())), Sent::Yes);
        assert_eq!(a.dispatch(message(vec![d])), Sent::Yes);
        assert_eq!(c.dispatch(message(Vec::new())), Sent::Yes);
        assert!(b.take(true).is_none());
        let Some(Letter::Message(m)) = b.take(false) else {
            panic!("no message");
        };
        let mut ends = m.take_cargo().ends;
        let d = ends.pop().expect("the end d");
        assert_eq!((d.waiting(), count(&d)), (2, (2, 0)));
        assert!(m.take_cargo().ends.is_empty());
        drop(d);
        assert_eq!(count(&c), (0, 1));
        assert!(matches!(c.take(true), Some(Letter::Close)));
    }

    #[test]
    fn an_end_in_a_message_to_itself_is_lost() {
        let [a, b] = End::pair();
        assert_eq!(a.dispatch(message(vec![b])), Sent::ToItself);
        assert_eq!(count(&a), (0, 1));
    }

    #[test]
    fn a_port_in_an_unread_message_ends_with_it() {
        let [a, b] = End::pair();
        let [c, d] = End::pair();
        let [e, f] = End::pair();
        assert_eq!(d.dispatch(message(vec![f])), Sent::Yes);
        assert_eq!(a.dispatch(message(vec![c])), Sent::Yes);
        drop(b);
        assert_eq!([count(&a), count(&d), count(&e)], [(0, 1), (0, 1), (0, 1)]);
        for end in [&a, &d, &e] {
            assert_eq!(end.dispatch(message(Vec::new())), Sent::Nobody);
        }
    }

    #[test]
    fn named_groups() {
        let names = GroupNames::default();
        let ends = [1, 2, 3].map(|_| End::named(&names, "x"));
        let other = End::named(&names, "y");
        assert_eq!(ends[0].dispatch(message(Vec::new())), Sent::Yes);
        assert_eq!(ends[1].dispatch(message(Vec::new())), Sent::Yes);
        assert_eq!(other.dispatch(message(Vec::new())), Sent::Nobody);
        assert_eq!(
            [&ends[0], &ends[1], &ends[2], &other].map(|e| count(e)),
            [(1, 0), (1, 0), (2, 0), (0, 0)]
        );
        let one = Message::new(
            Wire {
                hosts: true,
                ..Wire::default()
            },
            Cargo::default(),
        );
        assert_eq!(ends[0].dispatch(one), Sent::TooMany);
        assert_eq!(ends[0].dispatch(bytes(vec![1])), Sent::TooMany);
        // No end of a named group hears of the end of another one; the last one takes the name away.
        let [a, b, c] = ends;
        drop((a, b));
        assert_eq!(count(&c), (2, 0));
        assert_eq!(lock(&names.0).len(), 2);
        drop((c, other));
        assert_eq!(lock(&names.0).len(), 0);
    }

    #[test]
    fn a_deep_chain_of_unread_ports_ends_with_little_stack() {
        let deep = move || {
            let [first, mut at] = End::pair();
            for _ in 0..100_000 {
                let [c, d] = End::pair();
                assert_eq!(at.dispatch(message(vec![d])), Sent::Yes);
                at = c;
            }
            let last = Arc::downgrade(&at);
            drop(at);
            // `first` holds the whole chain.
            drop(first);
            assert!(last.upgrade().is_none());
        };
        std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(deep)
            .expect("a thread")
            .join()
            .expect("the chain ends");
    }
}
