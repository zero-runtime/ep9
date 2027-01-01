//! The descriptor of the watched files at the reactor (`crate::watch`): an inotify queue, or a kqueue on macOS.
//! POLL only asks if it has something to read ([`Task::Files`]); a turn reads it.

use std::io;
use std::sync::Arc;
use std::task::{Context, Poll};

use ep9_os::watch::Queue;
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

use super::{Net, Slot, Source, index};
use crate::loop_::{Rt, Task};

pub(super) struct Eye {
    fd: AsyncFd<Arc<Queue>>,
    pub(super) src: Source,
}

impl Net {
    /// Puts `queue` at the reactor `rt`, for as long as the loop lives: its id. It never keeps the loop alive.
    pub(crate) fn eye_open(&mut self, queue: Arc<Queue>, rt: &Rt) -> io::Result<u32> {
        let fd = {
            let _rt = rt.enter();
            // (`new` is deprecated for the types that can give another descriptor later; this one cannot)
            #[allow(deprecated)]
            AsyncFd::with_interest(queue, Interest::READABLE)?
        };
        let list = Arc::clone(self.ready.get_or_insert_with(Arc::default));
        let id = self.alloc();
        let src = Source::new(id, &list);
        src.requeue();
        if let Some(slot) = self.slots.get_mut(index(id)) {
            *slot = Slot::Eye(Box::new(Eye { fd, src }));
        }
        Ok(id)
    }

    pub(super) fn serve_eye(&mut self, id: u32, out: &mut Vec<Task>) -> bool {
        let Some(Slot::Eye(e)) = self.slots.get(index(id)) else {
            return false;
        };
        let mut cx = Context::from_waker(&e.src.waker);
        match e.fd.poll_read_ready(&mut cx) {
            Poll::Ready(Ok(mut ready)) => {
                ready.retain_ready();
                out.push(Task::Files);
                true
            }
            // (an error: the reactor goes away)
            _ => false,
        }
    }

    /// Reads with `read`. After `WouldBlock` the reactor tells of the next events.
    pub(crate) fn eye_read<R>(
        &self,
        id: u32,
        read: impl FnOnce(&Queue) -> io::Result<R>,
    ) -> io::Result<R> {
        let Some(Slot::Eye(e)) = self.slots.get(index(id)) else {
            return Err(io::ErrorKind::NotConnected.into());
        };
        let r = e.fd.try_io(Interest::READABLE, |queue| read(queue));
        if matches!(&r, Err(e) if e.kind() == io::ErrorKind::WouldBlock) {
            e.src.requeue();
        }
        r
    }

    /// The next pass comes back to the descriptor: the turn has not read all of it.
    pub(crate) fn eye_again(&self, id: u32) {
        if let Some(Slot::Eye(e)) = self.slots.get(index(id)) {
            e.src.requeue();
        }
    }
}
