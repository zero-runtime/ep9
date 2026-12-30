//! Linux and macOS.

use std::fs::File;
use std::io::{Error, ErrorKind, Read as _, Result, Write as _};
use std::os::fd::{AsFd, AsRawFd as _, OwnedFd};
use std::sync::{Arc, Weak};

#[derive(Debug)]
pub(super) struct Bell {
    /// There is something to read once it has rung, and nobody reads it.
    heard: File,
    /// Where [`Bell::ring`] writes (`None`: to the same one, an eventfd).
    rope: Option<File>,
}

impl Bell {
    #[cfg(target_os = "linux")]
    pub(super) fn new() -> Result<Bell> {
        use std::os::fd::FromRawFd as _;
        // SAFETY: the call reads no memory.
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC) };
        if fd == -1 {
            return Err(Error::last_os_error());
        }
        // SAFETY: the call gave this number to nobody else.
        let heard = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        Ok(Bell { heard, rope: None })
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn new() -> Result<Bell> {
        let (heard, rope) = std::io::pipe()?;
        Ok(Bell {
            heard: OwnedFd::from(heard).into(),
            rope: Some(OwnedFd::from(rope).into()),
        })
    }

    pub(super) fn ring(&self) {
        // (8 bytes: the form of an eventfd. There is room for them: a bell rings a few times at most)
        let _ = self
            .rope
            .as_ref()
            .unwrap_or(&self.heard)
            .write(&1u64.to_ne_bytes());
    }
}

/// Waits until `end` can do `what`. False: the bell; `rang`: it is not asked any more.
fn wait(end: impl AsFd, what: libc::c_short, bell: &Bell, rang: &mut bool) -> Result<bool> {
    let entry = |fd, events| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let mut both = [
        entry(end.as_fd().as_raw_fd(), what),
        entry(bell.heard.as_raw_fd(), libc::POLLIN),
    ];
    let (count, ms) = match *rang {
        true => (1, super::AFTER_THE_BELL.cast_signed()),
        false => (2, -1),
    };
    loop {
        // SAFETY: `both` lives for the call and has at least `count` entries, whose files are open.
        if unsafe { libc::poll(both.as_mut_ptr(), count, ms) } != -1 {
            break;
        }
        let e = Error::last_os_error();
        if e.kind() != ErrorKind::Interrupted {
            return Err(e);
        }
    }
    let [end, bell] = both;
    if bell.revents != 0 {
        *rang = true;
        return Ok(false);
    }
    Ok(end.revents != 0)
}

#[derive(Debug)]
pub(super) struct Reader {
    end: File,
    rang: bool,
}

impl Reader {
    #[expect(clippy::unnecessary_wraps, reason = "Windows needs an event")]
    pub(super) fn new(end: OwnedFd) -> Result<Reader> {
        Ok(Reader {
            end: end.into(),
            rang: false,
        })
    }

    pub(super) fn read(&mut self, buf: &mut [u8], bell: &Bell) -> Result<Option<usize>> {
        loop {
            if !wait(&self.end, libc::POLLIN, bell, &mut self.rang)? {
                return Ok(None);
            }
            match self.end.read(buf) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                r => return r.map(Some),
            }
        }
    }
}

/// What a pipe holds. A start writes no more: a reader that is as fast as this thread would keep it in the
/// call until the last byte.
const FULL: usize = 64 * 1024;

#[derive(Debug)]
pub(super) struct Probe(Weak<File>);

impl Probe {
    pub(super) fn ends(&self) -> bool {
        let Some(end) = self.0.upgrade() else {
            return false;
        };
        let mut entry = libc::pollfd {
            fd: end.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        let count = loop {
            // SAFETY: `entry` lives for the call, and its file is open. No wait.
            let count = unsafe { libc::poll(&raw mut entry, 1, 0) };
            if count != -1 || Error::last_os_error().kind() != ErrorKind::Interrupted {
                break count;
            }
        };
        count == 1 && entry.revents & (libc::POLLERR | libc::POLLHUP) != 0
    }
}

#[derive(Debug)]
pub(super) struct Writer {
    end: Arc<File>,
    rang: bool,
    bytes: Vec<u8>,
    /// How many of them are out.
    done: usize,
}

impl Writer {
    pub(super) fn new(end: OwnedFd) -> Result<Writer> {
        let fd = end.as_raw_fd();
        // SAFETY: the calls read no memory. This end of the pipe has flags of its own: the child does not
        // see them.
        let r = unsafe {
            match libc::fcntl(fd, libc::F_GETFL) {
                -1 => -1,
                flags => libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK),
            }
        };
        if r == -1 {
            return Err(Error::last_os_error());
        }
        Ok(Writer {
            end: Arc::new(end.into()),
            rang: false,
            bytes: Vec::new(),
            done: 0,
        })
    }

    pub(super) fn probe(&self) -> Probe {
        Probe(Arc::downgrade(&self.end))
    }

    pub(super) fn start(&mut self, bytes: Vec<u8>) -> Result<bool> {
        (self.bytes, self.done) = (bytes, 0);
        self.push(FULL)
    }

    /// Writes until all is out (true), or the pipe is full or `most` bytes are out (false).
    fn push(&mut self, most: usize) -> Result<bool> {
        let most = most.min(self.bytes.len());
        while let Some(rest) = self.bytes.get(self.done..most).filter(|r| !r.is_empty()) {
            match (&*self.end).write(rest) {
                Ok(n) => self.done += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        if most < self.bytes.len() {
            return Ok(false);
        }
        self.bytes = Vec::new();
        Ok(true)
    }

    pub(super) fn finish(&mut self, bell: &Bell) -> Result<Option<()>> {
        while !self.push(usize::MAX)? {
            if !wait(&*self.end, libc::POLLOUT, bell, &mut self.rang)? {
                return Ok(None);
            }
        }
        Ok(Some(()))
    }
}
