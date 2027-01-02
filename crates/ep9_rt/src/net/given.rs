//! The end of a pipe between this process and its parent or a child, as a stream of [`super::sock`] (Windows). tokio
//! takes the end that came from the parent only with unsafe code, which this crate does not have, and its own ends say
//! that they can write only after a turn of the reactor: a program that ends right after a write would lose the bytes.
//! So two threads stand for the reactor; each starts when it is needed.
//!
//! ```text
//!  a thread that reads   ─► parts, at most AHEAD of them ─► poll_read
//!  write_now  ─► what the pipe takes at once goes out in the call; else a thread waits for it, and the same bytes
//!                go to poll_write, which says when they are out
//!  the drop   ─► the bell ends both threads
//! ```

use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

#[cfg(windows)]
use ep9_os::pipe::ReadProbe;
use ep9_os::pipe::{Bell, End, PipeReader, PipeWriter};

/// The bytes of one read.
const READ: usize = 1 << 16;
/// The most parts that wait for the program.
const AHEAD: usize = 4;
/// The stack of a thread that only copies bytes.
const STACK: usize = 128 << 10;

#[derive(Default)]
struct Inner {
    /// Until the first read.
    pipe: Option<PipeReader>,
    parts: VecDeque<Vec<u8>>,
    /// So many bytes of the first part are read.
    at: usize,
    /// No part comes behind the last one.
    end: Option<io::Result<()>>,
    reader: Option<Waker>,
    /// The writer, and how its last write ended.
    back: Option<(PipeWriter, io::Result<()>)>,
    writer: Option<Waker>,
    /// The bytes of a write that the pipe did not take at once, until `poll_write` has told how it ended.
    flight: usize,
    /// The thread that writes what the pipe did not take at once.
    to: Option<Sender<PipeWriter>>,
    closed: bool,
}

struct GivenState {
    all: Mutex<Inner>,
    changed: Condvar,
    bell: Bell,
}

impl GivenState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct GivenPipe {
    shared: Arc<GivenState>,
    #[cfg(windows)]
    probe: ReadProbe,
}

fn thread(f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let t = std::thread::Builder::new().stack_size(STACK);
    t.spawn(f).map(drop)
}

fn read(mut pipe: PipeReader, shared: &GivenState) {
    loop {
        {
            let mut all = shared.lock();
            while !all.closed && all.parts.len() >= AHEAD {
                let woke = shared.changed.wait(all);
                all = woke.unwrap_or_else(PoisonError::into_inner);
            }
            if all.closed {
                return;
            }
        }
        let mut bytes = vec![0; READ];
        let end = match pipe.read(&mut bytes, &shared.bell) {
            Ok(None) => continue,
            Ok(Some(0)) => Some(Ok(())),
            Ok(Some(n)) => {
                bytes.truncate(n);
                bytes.shrink_to_fit();
                None
            }
            Err(e) => Some(Err(e)),
        };
        let is_over = end.is_some();
        let waker = {
            let mut all = shared.lock();
            match end {
                None => all.parts.push_back(bytes),
                end => all.end = end,
            }
            all.reader.take()
        };
        shared.changed.notify_all();
        if let Some(w) = waker {
            w.wake();
        }
        if is_over {
            return;
        }
    }
}

fn write(parts: &Receiver<PipeWriter>, shared: &GivenState) {
    while let Ok(mut pipe) = parts.recv() {
        let end = loop {
            match pipe.finish(&shared.bell) {
                Ok(Some(())) => break Ok(()),
                Ok(None) if shared.lock().closed => return,
                Ok(None) => {}
                Err(e) => break Err(e),
            }
        };
        let waker = {
            let mut all = shared.lock();
            all.back = Some((pipe, end));
            all.writer.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl GivenPipe {
    pub(super) fn new(end: End) -> io::Result<GivenPipe> {
        let pipe = PipeReader::new(end.try_clone()?)?;
        #[cfg(windows)]
        let probe = pipe.probe();
        let shared = Arc::new(GivenState {
            all: Mutex::new(Inner {
                pipe: Some(pipe),
                back: Some((PipeWriter::new(end)?, Ok(()))),
                ..Inner::default()
            }),
            changed: Condvar::new(),
            bell: Bell::new()?,
        });
        Ok(GivenPipe {
            shared,
            #[cfg(windows)]
            probe,
        })
    }

    fn ensure_reader(&self, all: &mut Inner) {
        if let Some(pipe) = all.pipe.take() {
            let shared = Arc::clone(&self.shared);
            if let Err(e) = thread(move || read(pipe, &shared)) {
                all.end = Some(Err(e));
            }
        }
    }

    /// Starts the reader thread eagerly when reads begin (Windows).
    #[cfg(windows)]
    pub(super) fn start_read(&self) {
        let mut all = self.shared.lock();
        self.ensure_reader(&mut all);
    }

    /// Waits briefly for the reader thread to publish bytes or EOF that are already ready in the pipe.
    /// Does not wait when another process still holds the pipe open with 0 bytes ready.
    #[cfg(windows)]
    pub(super) fn catch_up(&self) -> bool {
        let mut all = self.shared.lock();
        if all.closed {
            return false;
        }
        self.ensure_reader(&mut all);
        if !all.parts.is_empty() || all.end.is_some() {
            return true;
        }
        if !self.probe.has_ready() {
            return false;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while !all.closed && all.parts.is_empty() && all.end.is_none() {
            let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
                break;
            };
            if left.is_zero() {
                break;
            }
            let (guard, timeout) = self
                .shared
                .changed
                .wait_timeout(all, left)
                .unwrap_or_else(PoisonError::into_inner);
            all = guard;
            if timeout.timed_out() {
                break;
            }
        }
        !all.parts.is_empty() || all.end.is_some()
    }

    /// Something to read, or the end. Else the source of `cx` is woken when it comes.
    pub(super) fn poll_read_ready(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut all = self.shared.lock();
        self.ensure_reader(&mut all);
        if !all.parts.is_empty() || all.end.is_some() {
            return Poll::Ready(Ok(()));
        }
        all.reader = Some(cx.waker().clone());
        Poll::Pending
    }

    pub(super) fn poll_write_ready(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut all = self.shared.lock();
        if all.back.is_some() {
            return Poll::Ready(Ok(()));
        }
        all.writer = Some(cx.waker().clone());
        Poll::Pending
    }

    pub(super) fn poll_read(
        &mut self,
        cx: &mut Context<'_>,
        to: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        std::task::ready!(self.poll_read_ready(cx))?;
        let mut all = self.shared.lock();
        let at = all.at;
        let Some(part) = all.parts.front() else {
            // (an error comes once, then the end)
            return Poll::Ready(match all.end.replace(Ok(())) {
                Some(Err(e)) => Err(e),
                _ => Ok(0),
            });
        };
        let rest = part.get(at..).unwrap_or_default();
        let n = rest.len().min(to.len());
        if let (Some(to), Some(from)) = (to.get_mut(..n), rest.get(..n)) {
            to.copy_from_slice(from);
        }
        if n < rest.len() {
            all.at += n;
        } else {
            all.parts.pop_front();
            all.at = 0;
            self.shared.changed.notify_all();
        }
        Poll::Ready(Ok(n))
    }

    /// Writes `bytes`. `WouldBlock`: they are on their way, or another write is. Then [`GivenPipe::poll_write`] gets
    /// them too.
    pub(super) fn write_now(&self, bytes: Vec<u8>) -> io::Result<usize> {
        let count = bytes.len();
        let Some((mut pipe, end)) = self.shared.lock().back.take() else {
            return Err(io::ErrorKind::WouldBlock.into());
        };
        let sent = end.and_then(|()| pipe.start(bytes));
        let mut all = self.shared.lock();
        if !matches!(sent, Ok(false)) {
            all.back = Some((pipe, Ok(())));
            return sent.map(|_| count);
        }
        if all.to.is_none() {
            let (to, parts) = channel::<PipeWriter>();
            let shared = Arc::clone(&self.shared);
            thread(move || write(&parts, &shared))?;
            all.to = Some(to);
        }
        all.flight = count;
        match all.to.as_ref().map(|to| to.send(pipe)) {
            Some(Ok(())) => Err(io::ErrorKind::WouldBlock.into()),
            _ => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// Ready: all of `bytes` are out, those of a [`GivenPipe::write_now`] that did not end too.
    pub(super) fn poll_write(
        &mut self,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            std::task::ready!(self.poll_write_ready(cx))?;
            {
                let mut all = self.shared.lock();
                let count = std::mem::take(&mut all.flight);
                if count > 0 {
                    let end = all
                        .back
                        .as_mut()
                        .map(|(_, end)| std::mem::replace(end, Ok(())));
                    return Poll::Ready(end.unwrap_or(Ok(())).map(|()| count.min(bytes.len())));
                }
            }
            match self.write_now(bytes.to_vec()) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                r => return Poll::Ready(r),
            }
        }
    }
}

impl Drop for GivenPipe {
    fn drop(&mut self) {
        {
            let mut all = self.shared.lock();
            all.closed = true;
            // (the thread that writes ends with it)
            all.to = None;
        }
        self.shared.changed.notify_all();
        self.shared.bell.ring();
    }
}

#[cfg(all(test, unix, not(miri)))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::io::{Read as _, Write as _};
    use std::os::unix::net::UnixStream;

    use super::*;

    /// Runs `f` until it is ready. A waker of another thread ends each wait.
    fn wait<T>(mut f: impl FnMut(&mut Context<'_>) -> Poll<T>) -> T {
        struct Park(std::thread::Thread);
        impl std::task::Wake for Park {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Waker::from(Arc::new(Park(std::thread::current())));
        loop {
            match f(&mut Context::from_waker(&waker)) {
                Poll::Ready(v) => return v,
                Poll::Pending => std::thread::park(),
            }
        }
    }

    /// The bytes of both ways, many of them, and the end.
    #[test]
    fn bytes_go_both_ways() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut given = GivenPipe::new(ours.into()).unwrap();
        let large: Vec<u8> = (0..1 << 20).map(|i| (i % 251) as u8).collect::<Vec<u8>>();
        theirs.write_all(b"first").unwrap();
        let mut to = [0; 3];
        assert_eq!(wait(|cx| given.poll_read(cx, &mut to)).unwrap(), 3);
        assert_eq!(wait(|cx| given.poll_read(cx, &mut to)).unwrap(), 2);
        assert_eq!(&to, b"str");
        let expected = large.clone();
        let other = std::thread::spawn(move || {
            let mut all = vec![0; expected.len() + 4];
            theirs.read_exact(&mut all).unwrap();
            assert!(all.starts_with(&expected) && all.ends_with(b"more"));
            theirs
        });
        assert_eq!(
            wait(|cx| given.poll_write(cx, &large)).unwrap(),
            large.len()
        );
        assert_eq!(wait(|cx| given.poll_write(cx, b"more")).unwrap(), 4);
        drop(other.join().unwrap());
        assert_eq!(wait(|cx| given.poll_read(cx, &mut to)).unwrap(), 0);
    }
}
