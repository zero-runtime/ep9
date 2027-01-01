//! A kqueue for all files of the loop, a stream of FSEvents for all its folders.

use std::collections::{HashMap, VecDeque};
use std::io::Result;
use std::os::fd::RawFd;
use std::path::Path;
use std::sync::Arc;

use ep9_os::watch::{File, Fired, Folders, Queue};

use super::Event;
use super::mail::Mail;
use crate::loop_::{Loop, Signal};

#[derive(Default)]
pub(super) struct System {
    /// The queue of the files, and its place at the reactor.
    queue: Option<(Arc<Queue>, u32)>,
    files: HashMap<RawFd, (u32, File)>,
    fired: VecDeque<Fired>,
    /// The file whose callback runs, or has run: the kernel looks at it again from the next event on (libuv: a
    /// callback that writes to its file does not call itself).
    rest: Option<RawFd>,
    folders: Option<Folders>,
    /// The number of a watched folder, and its events.
    boxes: HashMap<u32, (u64, Mail)>,
}

impl System {
    pub(super) fn add(
        &mut self,
        lp: &Loop,
        (id, _): (u32, u32),
        path: &Path,
        recursive: bool,
        signal: &Signal,
    ) -> Result<()> {
        let Some(file) = File::open(path)? else {
            let folders = match &self.folders {
                Some(folders) => folders,
                None => self.folders.insert(Folders::new()?),
            };
            let mail = Mail::default();
            let number = folders.add(path, recursive, mail.tell(signal))?;
            self.boxes.insert(id, (number, mail));
            return Ok(());
        };
        let queue = match &self.queue {
            Some((queue, _)) => queue,
            None => {
                let queue = Arc::new(Queue::new()?);
                let place = lp.socks_at(|net, rt| net.eye_open(Arc::clone(&queue), rt))?;
                &self.queue.insert((queue, place)).0
            }
        };
        queue.add(&file)?;
        self.files.insert(file.fd(), (id, file));
        Ok(())
    }

    pub(super) fn close(&mut self, id: u32) {
        if let Some((number, _)) = self.boxes.remove(&id)
            && let Some(folders) = &self.folders
        {
            folders.remove(number);
        }
        let of_id = self.files.iter().find(|(_, (of, _))| *of == id);
        if let Some(fd) = of_id.map(|(fd, _)| *fd) {
            // (the number of the file can come again)
            self.fired.retain(|f| f.fd != fd);
            self.rest = self.rest.filter(|rest| *rest != fd);
            self.files.remove(&fd);
        }
    }

    pub(super) fn next(&mut self, lp: &Loop) -> Option<Event> {
        loop {
            let (queue, place) = self.queue.as_ref()?;
            if let Some((id, file)) = self.rest.take().and_then(|fd| self.files.get(&fd))
                && let Err(e) = queue.add(file)
            {
                return Some(Event {
                    id: *id,
                    node: 0,
                    what: Err(e),
                });
            }
            if let Some(fired) = self.fired.pop_front() {
                let Some((id, file)) = self.files.get(&fired.fd) else {
                    continue;
                };
                self.rest = Some(fired.fd);
                return Some(Event {
                    id: *id,
                    node: 0,
                    what: Ok((fired.kind, file.name())),
                });
            }
            let mut list = Vec::new();
            lp.socks(|net| net.eye_read(*place, |queue| queue.read(&mut list)))
                .ok()?;
            self.fired.extend(list);
        }
    }

    pub(super) fn again(&self, lp: &Loop) {
        if let Some((_, place)) = &self.queue {
            lp.socks(|net| net.eye_again(*place));
        }
    }

    pub(super) fn next_of(&mut self, id: u32) -> Option<Event> {
        let (_, mail) = self.boxes.get(&id)?;
        Some(Event {
            id,
            node: 0,
            what: mail.take()?.map(|e| (e.kind, e.name)),
        })
    }
}
