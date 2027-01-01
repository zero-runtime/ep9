//! One inotify queue for all paths of the loop. Two watchers of one file have the same number at the kernel, so each
//! number has a list of targets.

use std::collections::{HashMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io::Result;
use std::path::Path;
use std::sync::Arc;

use ep9_os::watch::{Kind, Queue, name_of};

use super::Event;
use crate::loop_::{Loop, Signal};

/// The bytes of one read (libuv has the same number).
const READ: usize = 4096;

struct List {
    /// The last part of the first path that asked for this number: the name of its own events.
    name: OsString,
    /// The oldest first, which mostly closes first too.
    targets: VecDeque<(u32, u32)>,
}

#[derive(Default)]
pub(super) struct System {
    /// The queue, and its place at the reactor.
    queue: Option<(Arc<Queue>, u32)>,
    lists: HashMap<i32, List>,
    /// The number of each target.
    numbers: HashMap<u32, HashMap<u32, i32>>,
    /// What was read: `buf[at..end]` waits.
    buf: Vec<u8>,
    at: usize,
    end: usize,
    /// The other targets of the event that runs.
    more: VecDeque<(u32, u32)>,
    event: Option<(Kind, OsString)>,
    /// The number of that event. The kernel keeps its watch until the last callback of the event is over (libuv: a
    /// callback that closes its watcher and watches the path again gets the events that wait in the queue).
    now: Option<i32>,
}

impl System {
    pub(super) fn add(
        &mut self,
        lp: &Loop,
        target: (u32, u32),
        path: &Path,
        _recursive: bool,
        _signal: &Signal,
    ) -> Result<()> {
        let queue = match &self.queue {
            Some((queue, _)) => queue,
            None => {
                let queue = Arc::new(Queue::new()?);
                let place = lp.socks_at(|net, rt| net.eye_open(Arc::clone(&queue), rt))?;
                &self.queue.insert((queue, place)).0
            }
        };
        let number = queue.add(path)?;
        let list = self.lists.entry(number).or_insert_with(|| List {
            name: name_of(path),
            targets: VecDeque::new(),
        });
        // (libuv: before the targets that the event that runs has not reached)
        let behind = match self.now == Some(number) {
            true => self.more.len(),
            false => 0,
        };
        let at = list.targets.len().saturating_sub(behind);
        list.targets.insert(at, target);
        self.numbers
            .entry(target.0)
            .or_default()
            .insert(target.1, number);
        Ok(())
    }

    /// The path `node` of the watcher `id` has no watch any more.
    pub(super) fn remove(&mut self, id: u32, node: u32) {
        if let Some(number) = self
            .numbers
            .get_mut(&id)
            .and_then(|nodes| nodes.remove(&node))
        {
            self.drop_target(number, (id, node));
        }
    }

    pub(super) fn close(&mut self, id: u32) {
        for (node, number) in self.numbers.remove(&id).unwrap_or_default() {
            self.drop_target(number, (id, node));
        }
    }

    fn drop_target(&mut self, number: i32, target: (u32, u32)) {
        self.more.retain(|t| *t != target);
        let Some(list) = self.lists.get_mut(&number) else {
            return;
        };
        if let Some(at) = list.targets.iter().position(|t| *t == target) {
            list.targets.remove(at);
        }
        if self.now != Some(number) {
            self.drop_empty(number);
        }
    }

    /// Ends the watch `number` if it has no target.
    fn drop_empty(&mut self, number: i32) {
        if self
            .lists
            .get(&number)
            .is_some_and(|list| list.targets.is_empty())
        {
            self.lists.remove(&number);
            if let Some((queue, _)) = &self.queue {
                queue.remove(number);
            }
        }
    }

    pub(super) fn next(&mut self, lp: &Loop) -> Option<Event> {
        loop {
            if let (Some((id, node)), Some((kind, name))) = (self.more.pop_front(), &self.event) {
                return Some(Event {
                    id,
                    node,
                    what: Ok((*kind, Some(name.clone()))),
                });
            }
            if let Some(number) = self.now.take() {
                self.drop_empty(number);
            }
            if self.at == self.end && !self.read(lp) {
                return None;
            }
            let Some((raw, size)) = self.buf.get(self.at..self.end).and_then(Queue::first) else {
                // (the kernel gives whole events only)
                self.at = self.end;
                continue;
            };
            self.at += size;
            // (no list: the program has closed the watcher)
            if let Some(list) = self.lists.get(&raw.watch) {
                self.more.extend(&list.targets);
                self.now = Some(raw.watch);
                let name = raw.name.map(OsStr::to_owned);
                self.event = Some((raw.kind, name.unwrap_or_else(|| list.name.clone())));
            }
        }
    }

    /// Fills the buffer; false: nothing is there now.
    fn read(&mut self, lp: &Loop) -> bool {
        let Some((_, place)) = &self.queue else {
            return false;
        };
        self.buf.resize(READ, 0);
        let buf = &mut self.buf;
        let n = lp.socks(|net| net.eye_read(*place, |queue| queue.read(buf)));
        (self.at, self.end) = (0, n.unwrap_or(0));
        self.end > 0
    }

    pub(super) fn again(&self, lp: &Loop) {
        if let Some((_, place)) = &self.queue {
            lp.socks(|net| net.eye_again(*place));
        }
    }

    pub(super) fn next_of(&mut self, _id: u32) -> Option<Event> {
        None
    }
}
