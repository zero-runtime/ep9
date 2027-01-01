//! The watched files and folders of a runtime (`node/fs/watcher.rs`): what the system says of them, one event at a
//! time. Rust data only (rule G-1); the JS object of a watcher is a root of the VM, by its id.
//!
//! ```text
//!  Watches::open(root) ─► a handle of the loop: its id is that of the watcher
//!  Watches::add(id, node, path)
//!     Linux    one inotify queue (net/eye.rs) ─► POLL: Task::Files ─► next() ─► an event for each target of the path
//!     macOS    a file: one kqueue, the same way; it is armed again behind the callback
//!              a folder: FSEvents ─► its thread fills a box, and Signal::send ─► Task::Wake(id) ─► next_of(id)
//!     Windows  ReadDirectoryChangesW: as a folder of macOS
//!  the turn (turn.rs) ─► node::watched(event), in the async context of the watcher
//! ```
//!
//! `node`: 0 for the path of `fs.watch`; the folder or the link in the tree of a recursive watch on Linux
//! (`node/fs/watcher/tree.rs`), which has one watcher for many paths.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{ErrorKind, Result};
use std::path::Path;

use ep9_os::watch::Kind;
use ep9_vm::GlobalId;

use self::sys::System;
use crate::loop_::{Loop, Signal};

#[cfg(target_os = "linux")]
#[path = "watch/linux.rs"]
mod sys;
#[cfg(target_os = "macos")]
#[path = "watch/macos.rs"]
mod sys;
#[cfg(windows)]
#[path = "watch/windows.rs"]
mod sys;

/// The most events that one POLL gives to the program. The rest waits for the next one, so that a program that
/// writes to what it watches still has its timers.
pub(crate) const PASS: usize = 4096;

/// One event for one watcher.
#[derive(Debug)]
pub(crate) struct Event {
    pub(crate) id: u32,
    #[cfg_attr(
        not(target_os = "linux"),
        expect(dead_code, reason = "only the tree of Linux watches many paths")
    )]
    pub(crate) node: u32,
    /// The name in the folder, or that of the watched path itself. An error ends the watch.
    pub(crate) what: Result<(Kind, Option<OsString>)>,
}

struct Watcher {
    root: GlobalId,
    /// How many paths it watches.
    paths: usize,
    /// What the program asks for ([`Watches::set_ref`]).
    refed: bool,
    /// Wakes the loop for this watcher from another thread.
    signal: Signal,
}

#[derive(Default)]
struct State {
    open: HashMap<u32, Watcher>,
    /// Closed, and [`crate::loop_::Task::Close`] comes: how many paths each watched with a reference.
    closing: HashMap<u32, usize>,
    system: System,
}

/// The watchers of a runtime (`Shared::watches`).
#[derive(Default)]
pub(crate) struct Watches(RefCell<State>);

impl Watches {
    /// A new watcher whose JS object is `root`: its id. It keeps the loop alive while it watches a path, if `refed`.
    /// `None`: the loop is over.
    pub(crate) fn open(&self, lp: &Loop, root: GlobalId, refed: bool) -> Option<u32> {
        let (id, signal) = lp.open_handle()?;
        lp.set_handle_ref(id, false);
        let watcher = Watcher {
            root,
            paths: 0,
            refed,
            signal,
        };
        self.0.borrow_mut().open.insert(id, watcher);
        Some(id)
    }

    /// Watches `path` for the watcher `id`. Its events have the number `node`.
    pub(crate) fn add(
        &self,
        lp: &Loop,
        id: u32,
        node: u32,
        path: &Path,
        recursive: bool,
    ) -> Result<()> {
        let mut state = self.0.borrow_mut();
        let State { open, system, .. } = &mut *state;
        let Some(watcher) = open.get_mut(&id) else {
            return Err(ErrorKind::NotFound.into());
        };
        system.add(lp, (id, node), path, recursive, &watcher.signal)?;
        watcher.paths += 1;
        lp.set_handle_ref(id, watcher.refed);
        Ok(())
    }

    /// The watcher `id` watches the path `node` no more.
    #[cfg(target_os = "linux")]
    pub(crate) fn remove(&self, lp: &Loop, id: u32, node: u32) {
        let mut state = self.0.borrow_mut();
        let State { open, system, .. } = &mut *state;
        system.remove(id, node);
        if let Some(watcher) = open.get_mut(&id) {
            watcher.paths = watcher.paths.saturating_sub(1);
            lp.set_handle_ref(id, watcher.refed && watcher.paths > 0);
        }
    }

    /// Ends the watcher `id`: no event of it comes any more. Its root, for the caller to drop; `None` if it is over.
    pub(crate) fn close(&self, lp: &Loop, id: u32) -> Option<GlobalId> {
        let mut state = self.0.borrow_mut();
        let watcher = state.open.remove(&id)?;
        state.system.close(id);
        let paths = if watcher.refed { watcher.paths } else { 0 };
        state.closing.insert(id, paths);
        lp.close_handle(id);
        Some(watcher.root)
    }

    /// True: `id` was a watcher, and its handle is closed now.
    pub(crate) fn closed(&self, id: u32) -> bool {
        self.0.borrow_mut().closing.remove(&id).is_some()
    }

    pub(crate) fn has(&self, id: u32) -> bool {
        self.0.borrow().open.contains_key(&id)
    }

    pub(crate) fn root(&self, id: u32) -> Option<GlobalId> {
        self.0.borrow().open.get(&id).map(|w| w.root)
    }

    /// With a reference the watcher keeps the loop alive.
    pub(crate) fn set_ref(&self, lp: &Loop, id: u32, refed: bool) {
        if let Some(watcher) = self.0.borrow_mut().open.get_mut(&id) {
            watcher.refed = refed;
            lp.set_handle_ref(id, refed && watcher.paths > 0);
        }
    }

    pub(crate) fn has_ref(&self, id: u32) -> bool {
        self.0.borrow().open.get(&id).is_some_and(|w| w.refed)
    }

    /// The JS objects of the watchers that keep the loop alive, the oldest first.
    pub(crate) fn active(&self) -> Vec<GlobalId> {
        let state = self.0.borrow();
        let is_active = |w: &Watcher| w.refed && w.paths > 0;
        let mut list: Vec<_> = state.open.iter().filter(|(_, w)| is_active(w)).collect();
        list.sort_unstable_by_key(|(id, _)| **id);
        list.into_iter().map(|(_, w)| w.root).collect()
    }

    /// How many paths are watched with a reference. (node: a handle counts until its close callback.)
    pub(crate) fn paths(&self) -> usize {
        let state = self.0.borrow();
        let open = state.open.values().filter(|w| w.refed).map(|w| w.paths);
        open.chain(state.closing.values().copied()).sum()
    }

    /// The next event of the descriptor ([`crate::loop_::Task::Files`]).
    #[cfg(unix)]
    pub(crate) fn next(&self, lp: &Loop) -> Option<Event> {
        self.0.borrow_mut().system.next(lp)
    }

    /// The turn stops before the end of the events: the next POLL goes on.
    #[cfg(unix)]
    pub(crate) fn again(&self, lp: &Loop) {
        self.0.borrow().system.again(lp);
    }

    /// The next event of the watcher `id` from its thread ([`crate::loop_::Task::Wake`]).
    pub(crate) fn next_of(&self, id: u32) -> Option<Event> {
        self.0.borrow_mut().system.next_of(id)
    }

    /// The next POLL goes on with the events of `id`.
    pub(crate) fn again_of(&self, id: u32) {
        if let Some(watcher) = self.0.borrow().open.get(&id) {
            watcher.signal.send();
        }
    }
}

/// The events of a watcher that another thread fills.
#[cfg(not(target_os = "linux"))]
mod mail {
    use std::collections::VecDeque;
    use std::io::Result;
    use std::sync::{Arc, Mutex, PoisonError};

    use ep9_os::watch::{Event, Kind, Tell};

    use crate::loop_::Signal;

    /// The most events that wait. Behind them comes one "something changed" with no name, as Windows says it when
    /// its own buffer is full.
    const ROOM: usize = 1 << 16;

    #[derive(Clone, Default)]
    pub(super) struct Mail(Arc<Mutex<VecDeque<Result<Event>>>>);

    impl Mail {
        /// Puts each event in the box, and wakes the loop.
        pub(super) fn tell(&self, signal: &Signal) -> Tell {
            let (mail, signal) = (self.clone(), signal.clone());
            Box::new(move |event| {
                let mut list = mail.0.lock().unwrap_or_else(PoisonError::into_inner);
                put(&mut list, event);
                drop(list);
                signal.send();
            })
        }

        pub(super) fn take(&self) -> Option<Result<Event>> {
            let mut list = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            list.pop_front()
        }
    }

    /// (an error always has a place: it is the last one, and the watcher closes with it)
    fn put(list: &mut VecDeque<Result<Event>>, event: Result<Event>) {
        match list.len() {
            n if n < ROOM || event.is_err() => list.push_back(event),
            ROOM => list.push_back(Ok(Event {
                kind: Kind::Change,
                name: None,
            })),
            _ => {}
        }
    }

    #[cfg(test)]
    #[test]
    fn a_full_list_takes_one_more_event_and_the_error() {
        let named = || {
            Ok(Event {
                kind: Kind::Rename,
                name: Some("a".into()),
            })
        };
        let mut list = VecDeque::new();
        for _ in 0..ROOM + 5 {
            put(&mut list, named());
        }
        assert_eq!(list.len(), ROOM + 1);
        assert!(matches!(list.back(), Some(Ok(Event { name: None, .. }))));
        for full in [ROOM, ROOM + 1] {
            list.resize_with(full, named);
            put(&mut list, Err(std::io::ErrorKind::Other.into()));
            assert_eq!(list.len(), full + 1);
            assert!(matches!(list.pop_back(), Some(Err(_))));
        }
    }
}
