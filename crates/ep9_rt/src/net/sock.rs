//! The sockets of `node:net`: TCP, local sockets, named pipes, and the listeners of each. Rust only: the JS
//! side (`node/net/`) knows a socket by its id, and gives and gets bytes.
//!
//! ```text
//!  fresh ─► bind ─► listen ─► Accepted(id) ..                        a turn asks for one event at a time:
//!    │        └─► connect ─► Connected ─► Read, Eof ..               `Net::sock_next`, in the order of libuv
//!    └─► open (a descriptor of the program)    Written ..  Shut      (uv__stream_io: connect, read, write, end)
//!
//!  POLL pass    a socket that tokio woke: is it ready for what it waits for? ─► Task::Net(id)
//!  the turn     reads and writes at the system itself, until nothing is left or its share is used up
//!  a write      goes to the system in the call; only what the system does not take waits here
//!  close        the descriptor closes in the call; the id is free after Task::NetClosed, in the CLOSE phase
//! ```
//!
//! | Rule | |
//! |---|---|
//! | What keeps the loop alive | A socket that reads or a listener, if it has a reference; and each request (a connect, a write, an end) with or without one, as in libuv |
//! | A socket that does not read | Asks for nothing: it does not hear that its peer has gone (libuv) |
//! | An id | Belongs to one socket until its close callback has run |
//!
//! **The way to an HTTP parser in Rust** (`plans`: `NODE-HTTP-SEAM`): a [`Sock`] and a connection of
//! `Ep9.serve` ([`super::Conn`]) have the same kind of place, source and stream, so one can become the other in
//! its place, with its id.

#[cfg(test)]
mod tests;
mod tls;

use std::collections::VecDeque;
use std::io::{self, IoSlice};
use std::net::SocketAddr;
use std::ops::ControlFlow;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use ep9_os::socket::{self as os, BindFlags, Borrowed, KeepAlive, Owned};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
#[cfg(unix)]
use tokio::{
    io::{Interest, unix::AsyncFd},
    net::UnixStream,
};

use super::room::{self, Room};
use super::{Net, ReadyList, SCRATCH, Slot, Source, index};
use crate::loop_::{Rt, Task};
pub(super) use tls::Pool;
use tls::Tls;
pub(crate) use tls::{Setup, start_client};

/// The most reads of one socket in one turn of POLL (libuv: 32).
const READS: u32 = 32;
/// The most connections of one listener in one turn of POLL: as libuv, so the other sockets and the immediates come
/// between two of them.
const ACCEPTS: u32 = if cfg!(windows) { 32 } else { 1 };

/// What a socket is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SockKind {
    Tcp,
    /// A local socket; on Windows a named pipe.
    Pipe,
}

/// Something that happened to a socket: `Net::sock_next`.
#[derive(Debug)]
pub(crate) enum SockEvent {
    /// The connect is over.
    Connected(io::Result<()>),
    /// A listener has a new connection: its id. An error ends nothing.
    Accepted(io::Result<u32>),
    /// So many bytes came: `Net::sock_bytes` has them until the next call of this table.
    Read(usize),
    /// OutBytes are there, and the program has a buffer of its own for them ([`Net::sock_read_into`]).
    Readable,
    /// The peer has ended its side.
    Eof,
    /// The read failed.
    ReadFailed(io::Error),
    /// The system takes bytes again, and the next ones are in the buffer with this number of the oldest write that
    /// waits ([`Net::sock_send_held`]).
    Writable(u32),
    /// The oldest write that waited is out, or it failed.
    Written(io::Result<()>),
    /// The write side has ended ([`Net::sock_shutdown`]).
    Shut(io::Result<()>),
    /// An event of the TLS engine of the socket ([`tls`]).
    Tls(Box<Option<ep9_tls::Event>>),
    /// Records of a socket whose bytes the program moves ([`Net::sock_program`]): they are for its stream.
    Wire(Vec<u8>),
    /// A [`SockEvent::Written`] or [`SockEvent::Writable`] of the socket below a TLS connection.
    Raw(Box<SockEvent>),
}

/// The share of one [`Task::Net`].
#[derive(Default)]
pub(crate) struct Pass {
    reads: u32,
    accepts: u32,
    /// The last read did not fill its buffer: the rest waits for the next POLL (libuv).
    read_all: bool,
}

/// What a write did.
#[derive(Debug)]
pub(crate) enum Wrote {
    /// The system has all bytes.
    All,
    /// The rest waits: a [`SockEvent::Written`] comes.
    Waits,
    Failed(io::Error),
}

/// A connected socket at the reactor.
pub(super) enum Stream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
    /// A pipe of the system (a FIFO) that the program gave by its number.
    #[cfg(unix)]
    File(AsyncFd<std::fs::File>),
    #[cfg(windows)]
    Client(tokio::net::windows::named_pipe::NamedPipeClient),
    #[cfg(windows)]
    Server(tokio::net::windows::named_pipe::NamedPipeServer),
    /// The end of a pipe to the parent of this process, or to a child.
    #[cfg(windows)]
    Given(super::given::GivenPipe),
}

/// `$f` of the stream in each kind of a socket; `$file` for a FIFO.
macro_rules! each {
    ($s:expr, $v:ident => $f:expr, $file:ident => $g:expr) => {
        match $s {
            Stream::Tcp($v) => $f,
            #[cfg(unix)]
            Stream::Unix($v) => $f,
            #[cfg(unix)]
            Stream::File($file) => $g,
            #[cfg(windows)]
            Stream::Client($v) => $f,
            #[cfg(windows)]
            Stream::Server($v) => $f,
            #[cfg(windows)]
            Stream::Given($file) => $g,
        }
    };
}

impl Stream {
    /// The socket for the calls of `ep9_os`; none for a named pipe.
    #[cfg(unix)]
    fn os(&self) -> Option<Borrowed<'_>> {
        use std::os::fd::AsFd as _;
        Some(each!(self, s => s.as_fd(), f => f.get_ref().as_fd()))
    }

    #[cfg(windows)]
    fn os(&self) -> Option<Borrowed<'_>> {
        use std::os::windows::io::AsSocket as _;
        match self {
            Stream::Tcp(s) => Some(s.as_socket()),
            _ => None,
        }
    }

    fn poll_readable(&self, cx: &mut Context<'_>) -> bool {
        each!(self, s => s.poll_read_ready(cx).is_ready(), f => f.poll_read_ready(cx).is_ready())
    }

    fn poll_writable(&self, cx: &mut Context<'_>) -> bool {
        each!(self, s => s.poll_write_ready(cx).is_ready(), f => f.poll_write_ready(cx).is_ready())
    }

    /// One read of the system. Pending: nothing is there, and the source of `cx` is woken when there is.
    pub(super) fn poll_read(
        &mut self,
        cx: &mut Context<'_>,
        to: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            let mut buf = ReadBuf::new(to);
            let r = each!(self, s => Pin::new(s).poll_read(cx, &mut buf), f => {
                read_other(f, cx, buf.initialize_unfilled()).map_ok(|n| buf.advance(n))
            });
            match r {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Ok(())) => return Poll::Ready(Ok(buf.filled().len())),
                Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                // (Windows: the other end of a pipe has gone)
                Poll::Ready(Err(e)) if cfg!(windows) && e.kind() == io::ErrorKind::BrokenPipe => {
                    return Poll::Ready(Ok(0));
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
            }
        }
    }

    /// Writes what the system takes now, without a look at the reactor: a socket that is new there does not
    /// know yet that it can write.
    fn write_now(&self, parts: &[IoSlice<'_>]) -> io::Result<usize> {
        match self.os() {
            Some(s) => os::write_now(s, parts),
            None => {
                #[cfg(windows)]
                if let Stream::Given(g) = self {
                    return g.write_now(parts.iter().flat_map(|p| p.iter().copied()).collect());
                }
                each!(self, s => s.try_write_vectored(parts), _f => Err(io::ErrorKind::WouldBlock.into()))
            }
        }
    }

    /// The system took less than all of a [`Stream::write_now`], so it is full, and it says when there is room again.
    /// The reactor must know that: else it calls the socket ready, and the next write asks the system for nothing.
    #[cfg(unix)]
    fn is_full(&self) {
        let full = || Err::<(), _>(io::ErrorKind::WouldBlock.into());
        let _ = each!(self, s => s.try_io(Interest::WRITABLE, full), f => f.try_io(Interest::WRITABLE, |_| full()));
    }

    /// Writes when the reactor says so. Pending: the source of `cx` is woken when the system takes more.
    fn poll_write(&mut self, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        loop {
            let r =
                each!(self, s => Pin::new(s).poll_write(cx, bytes), f => write_other(f, cx, bytes));
            match r {
                Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                r => return r,
            }
        }
    }
}

#[cfg(unix)]
fn read_other(
    file: &AsyncFd<std::fs::File>,
    cx: &mut Context<'_>,
    to: &mut [u8],
) -> Poll<io::Result<usize>> {
    loop {
        let mut guard = std::task::ready!(file.poll_read_ready(cx))?;
        if let Ok(r) = guard.try_io(|f| io::Read::read(&mut f.get_ref(), to)) {
            return Poll::Ready(r);
        }
    }
}

#[cfg(unix)]
fn write_other(
    file: &AsyncFd<std::fs::File>,
    cx: &mut Context<'_>,
    bytes: &[u8],
) -> Poll<io::Result<usize>> {
    loop {
        let mut guard = std::task::ready!(file.poll_write_ready(cx))?;
        if let Ok(r) = guard.try_io(|f| io::Write::write(&mut f.get_ref(), bytes)) {
            return Poll::Ready(r);
        }
    }
}

#[cfg(windows)]
fn read_other(
    end: &mut super::given::GivenPipe,
    cx: &mut Context<'_>,
    to: &mut [u8],
) -> Poll<io::Result<usize>> {
    end.poll_read(cx, to)
}

#[cfg(windows)]
fn write_other(
    end: &mut super::given::GivenPipe,
    cx: &mut Context<'_>,
    bytes: &[u8],
) -> Poll<io::Result<usize>> {
    end.poll_write(cx, bytes)
}

/// A listener at the reactor.
pub(super) enum Door {
    Tcp(TcpListener),
    #[cfg(windows)]
    SharedTcp(SharedDoor),
    #[cfg(unix)]
    Unix(LocalDoor),
    #[cfg(windows)]
    Pipe(PipeDoor),
}

/// macOS gives the address of a client that has a path of its own with zeros behind it (libuv binds with the
/// size of the whole struct). The accept of mio takes that for an error, and the connection would be lost.
#[cfg(target_os = "macos")]
type LocalDoor = AsyncFd<std::os::unix::net::UnixListener>;
#[cfg(all(unix, not(target_os = "macos")))]
type LocalDoor = tokio::net::UnixListener;

#[cfg(target_os = "macos")]
fn local_door(fd: Owned) -> io::Result<LocalDoor> {
    // (as in `watch`)
    #[allow(deprecated)]
    AsyncFd::new(fd.into())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn local_door(fd: Owned) -> io::Result<LocalDoor> {
    LocalDoor::from_std(fd.into())
}

/// The next connection of a local listener.
#[cfg(target_os = "macos")]
fn accept_local(door: &LocalDoor, cx: &mut Context<'_>) -> Poll<io::Result<UnixStream>> {
    loop {
        let mut guard = std::task::ready!(door.poll_read_ready(cx))?;
        // (the new socket never blocks: it has the flags of the listener)
        if let Ok(r) = guard.try_io(|door| door.get_ref().accept()) {
            return Poll::Ready(r.and_then(|(s, _)| UnixStream::from_std(s)));
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn accept_local(door: &LocalDoor, cx: &mut Context<'_>) -> Poll<io::Result<UnixStream>> {
    door.poll_accept(cx).map_ok(|(s, _)| s)
}

/// The listener of a named pipe: it always has one end more than it has connections.
#[cfg(windows)]
pub(super) struct PipeDoor {
    path: std::ffi::OsString,
    /// The end that waits for the next client.
    next: Option<tokio::net::windows::named_pipe::NamedPipeServer>,
}

#[cfg(windows)]
impl PipeDoor {
    fn poll_accept(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Stream>> {
        use tokio::net::windows::named_pipe::ServerOptions;
        loop {
            let next = match self.next.take() {
                Some(n) => n,
                None => ServerOptions::new().create(&self.path)?,
            };
            let now = {
                let step = std::pin::pin!(next.connect());
                step.poll(&mut Context::from_waker(std::task::Waker::noop()))
            };
            match now {
                Poll::Ready(r) => {
                    // (the next client finds an end at once)
                    self.next = ServerOptions::new().create(&self.path).ok();
                    return Poll::Ready(r.map(|()| Stream::Server(next)));
                }
                Poll::Pending => {
                    let ready = next.poll_write_ready(cx).is_ready();
                    self.next = Some(next);
                    if !ready {
                        return Poll::Pending;
                    }
                }
            }
        }
    }
}

/// Windows: overlapped `AcceptEx` listener for TCP sockets shared across processes.
///
/// WinSock `accept()` can block inside the kernel even with `FIONBIO = 1` when two processes
/// sharing a `WSADuplicateSocketW` listening socket race on a single connection. Overlapped
/// `AcceptEx` on a tiny thread cancels cleanly via `Bell` on close.
#[cfg(windows)]
#[derive(Default)]
struct SharedDoorInner {
    ready: VecDeque<io::Result<Owned>>,
    waker: Option<std::task::Waker>,
    closed: bool,
}

#[cfg(windows)]
struct SharedDoorState {
    inner: std::sync::Mutex<SharedDoorInner>,
    changed: std::sync::Condvar,
    bell: ep9_os::pipe::Bell,
}

#[cfg(windows)]
impl SharedDoorState {
    fn lock(&self) -> std::sync::MutexGuard<'_, SharedDoorInner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(windows)]
pub(super) struct SharedDoor {
    listen: Arc<Owned>,
    local: SocketAddr,
    shared: Arc<SharedDoorState>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl SharedDoor {
    pub(super) fn new(fd: Owned) -> io::Result<SharedDoor> {
        let std_l = std::net::TcpListener::from(fd);
        let local = std_l.local_addr()?;
        let listen = Arc::new(Owned::from(std_l));
        let mut acceptor = os::give::Acceptor::new(Arc::clone(&listen))?;
        let shared = Arc::new(SharedDoorState {
            inner: std::sync::Mutex::new(SharedDoorInner::default()),
            changed: std::sync::Condvar::new(),
            bell: ep9_os::pipe::Bell::new()?,
        });
        let bg = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .stack_size(128 << 10)
            .spawn(move || {
                loop {
                    {
                        let mut st = bg.lock();
                        while !st.closed && !st.ready.is_empty() {
                            st = bg
                                .changed
                                .wait(st)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                        if st.closed {
                            return;
                        }
                    }
                    let got = match acceptor.accept(&bg.bell) {
                        Ok(None) => return,
                        Ok(Some(sock)) => Ok(sock),
                        Err(e) => Err(e),
                    };
                    let waker = {
                        let mut st = bg.lock();
                        if st.closed {
                            if let Ok(sock) = got {
                                let _ = os::reset_on_close(borrow(&sock));
                            }
                            return;
                        }
                        st.ready.push_back(got);
                        st.waker.take()
                    };
                    if let Some(w) = waker {
                        w.wake();
                    }
                }
            })?;
        Ok(SharedDoor {
            listen,
            local,
            shared,
            thread: Some(thread),
        })
    }

    pub(super) fn socket(&self) -> Borrowed<'_> {
        borrow(&self.listen)
    }

    fn local_addr(&self) -> SocketAddr {
        self.local
    }

    fn poll_accept(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Stream>> {
        let mut st = self.shared.lock();
        if let Some(r) = st.ready.pop_front() {
            self.shared.changed.notify_all();
            drop(st);
            return Poll::Ready(r.and_then(|s| {
                Ok(Stream::Tcp(TcpStream::from_std(
                    std::net::TcpStream::from(s),
                )?))
            }));
        }
        st.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg(windows)]
impl Drop for SharedDoor {
    fn drop(&mut self) {
        {
            let mut st = self.shared.lock();
            st.closed = true;
            while let Some(r) = st.ready.pop_front() {
                if let Ok(sock) = r {
                    let _ = os::reset_on_close(borrow(&sock));
                }
            }
        }
        self.shared.changed.notify_all();
        self.shared.bell.ring();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Door {
    fn poll_accept(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Stream>> {
        match self {
            Door::Tcp(l) => l.poll_accept(cx).map_ok(|(s, _)| Stream::Tcp(s)),
            #[cfg(windows)]
            Door::SharedTcp(d) => d.poll_accept(cx),
            #[cfg(unix)]
            Door::Unix(l) => accept_local(l, cx).map_ok(Stream::Unix),
            #[cfg(windows)]
            Door::Pipe(p) => p.poll_accept(cx),
        }
    }
}

pub(super) enum State {
    /// No descriptor yet (libuv makes it with the first bind or connect).
    Fresh,
    /// It has a descriptor, and is not at the reactor.
    Made(Owned),
    /// Windows: the name that a named pipe is to have.
    #[cfg(windows)]
    Named(std::ffi::OsString),
    /// Windows: it waits until the named pipe has a free end.
    #[cfg(windows)]
    Dialing(Dial),
    Door(Door),
    Stream(Stream),
    /// It has no descriptor: a TLS connection over a stream of the program, which moves its records.
    Program,
    /// It is closed; the callback of the close did not run yet.
    Closed,
}

/// Windows: a client of a named pipe whose ends are all in use tries again and again.
#[cfg(windows)]
pub(super) struct Dial {
    path: std::ffi::OsString,
    until: std::time::Instant,
    next: Pin<Box<tokio::time::Sleep>>,
}

/// A connect that runs.
enum Connect {
    /// The socket becomes writable at its end.
    Runs,
    /// It is over, and the program did not hear of it yet.
    Done(io::Result<()>),
}

/// A write that waits.
pub(super) struct Out {
    pub(super) bytes: OutBytes,
    /// So many of them are out.
    pub(super) at: usize,
    pub(super) more: More,
    /// A write of the socket below a TLS connection: it goes out as it is ([`Net::sock_raw`]).
    pub(super) is_raw: bool,
    /// The descriptor that goes with the first byte ([`Net::sock_give`]).
    #[cfg(unix)]
    pub(super) give: Option<Owned>,
}

/// Does the next [`Out`] belong to the same write? Only the last one tells the program that the write is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum More {
    No,
    Yes,
    /// Yes, but in the next turn. (libuv gives the system 1024 parts of a write at a time, and goes back to its loop
    /// between them: so the other sockets go on while a program writes many small parts.)
    NextTurn,
}

/// The bytes of an [`Out`].
pub(super) enum OutBytes {
    Own(Vec<u8>),
    /// So many bytes in a buffer that the caller keeps: number `view` of its write.
    Held {
        len: usize,
        view: u32,
    },
}

/// The rest of a write from this size on stays in its buffer ([`Net::sock_send_part`]): a copy of it takes longer
/// than one more turn.
pub(crate) const HOLD: usize = 1 << 16;

/// A socket of `node:net`.
pub(super) struct Sock {
    kind: SockKind,
    pub(super) state: State,
    pub(super) src: Source,
    connect: Option<Connect>,
    /// A connection that the pass took from the listener.
    waiting: Option<io::Result<Stream>>,
    pub(super) out: VecDeque<Out>,
    /// The bytes in `out` that wait.
    out_len: usize,
    /// The writes and ends that are over, and the program did not hear of it yet.
    done: VecDeque<SockEvent>,
    /// The program wants the end of the write side, behind `out`.
    ending: bool,
    /// The write side has ended, or ends.
    ended: bool,
    /// What no event of the system tells: [`Net::take_fed`].
    fed: Fed,
    /// It is or was a listener.
    door: bool,
    pub(super) reading: bool,
    /// The program reads into a buffer of its own.
    direct: bool,
    /// The program sees it as a reason to go on.
    refed: bool,
    /// It counts in [`Net::holding`].
    counted: bool,
    /// The bind found the address in use: the listen or the connect says so.
    pub(super) late_error: Option<io::Error>,
    /// Windows: it came from another process, a listener (true) or a connection.
    #[cfg(windows)]
    pub(super) came: Option<bool>,
    no_delay: bool,
    keep_alive: Option<KeepAlive>,
    read: u64,
    pub(super) written: u64,
    /// The engine of a TLS connection: then `out` has plain bytes, and what the system gets are records.
    tls: Option<Box<Tls>>,
    /// The handle of the child whose stream it is, or 0 (`net/child.rs`).
    pub(super) child: u32,
    /// It is the channel between a child and its parent: descriptors come over it.
    pub(super) channel: Option<Box<super::child::Channel>>,
    /// The file of the local socket that this listener made: its close removes it.
    #[cfg(unix)]
    path: Option<Vec<u8>>,
    /// Windows: a named pipe has no half: its end of the write side also ends the read side, soon.
    #[cfg(windows)]
    eof_at: Option<Pin<Box<tokio::time::Sleep>>>,
}

/// The way of a socket through the list of [`Net::take_fed`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fed {
    No,
    Waits,
    /// Its turn is the next one.
    Due,
}

fn not_connected() -> io::Error {
    io::ErrorKind::NotConnected.into()
}

/// The error of the system with the number that this system has for it.
fn number(unix: i32, windows: i32) -> io::Error {
    io::Error::from_raw_os_error(if cfg!(windows) { windows } else { unix })
}

/// EBADF: the socket has no descriptor (yet, or any more).
pub(crate) fn no_socket() -> io::Error {
    number(9, 6)
}

/// EINVAL.
pub(crate) fn invalid() -> io::Error {
    number(22, 87)
}

fn borrow(s: &Owned) -> Borrowed<'_> {
    #[cfg(unix)]
    return std::os::fd::AsFd::as_fd(s);
    #[cfg(windows)]
    return std::os::windows::io::AsSocket::as_socket(s);
}

/// `event`, for the socket below a TLS connection if `is_raw`.
fn raw(is_raw: bool, event: SockEvent) -> SockEvent {
    match is_raw {
        true => SockEvent::Raw(Box::new(event)),
        false => event,
    }
}

impl OutBytes {
    fn len(&self) -> usize {
        match self {
            OutBytes::Own(bytes) => bytes.len(),
            OutBytes::Held { len, .. } => *len,
        }
    }
}

impl Sock {
    fn new(kind: SockKind, id: u32, list: &Arc<ReadyList>, state: State) -> Sock {
        Sock {
            kind,
            state,
            src: Source::new(id, list),
            connect: None,
            waiting: None,
            out: VecDeque::new(),
            out_len: 0,
            done: VecDeque::new(),
            ending: false,
            ended: false,
            fed: Fed::No,
            door: false,
            reading: false,
            direct: false,
            refed: true,
            counted: false,
            late_error: None,
            #[cfg(windows)]
            came: None,
            no_delay: false,
            keep_alive: None,
            read: 0,
            written: 0,
            tls: None,
            child: 0,
            channel: None,
            #[cfg(unix)]
            path: None,
            #[cfg(windows)]
            eof_at: None,
        }
    }

    /// The writes of the socket below a TLS connection that wait: they are the first ones.
    fn raw_count(&self) -> usize {
        self.out.iter().take_while(|o| o.is_raw).count()
    }

    /// Does a write of now have to wait for another one?
    #[inline]
    fn has_out_before(&self) -> bool {
        match &self.tls {
            Some(tls) if tls.is_raw_call => self.raw_count() > 0,
            _ => !self.out.is_empty(),
        }
    }

    #[cfg(unix)]
    fn remove_file(&mut self) {
        if let Some(path) = self.path.take() {
            use std::os::unix::ffi::OsStrExt as _;
            let _ = std::fs::remove_file(std::ffi::OsStr::from_bytes(&path));
        }
    }

    /// Has a connection whose records the program moves something to do now?
    fn has_step(&self) -> bool {
        self.tls.as_ref().is_some_and(|tls| {
            let goes = match self.out.is_empty() {
                true => self.ending && !tls.holds_end(),
                false => tls.takes(),
            };
            tls.has_news() || tls.has_records() || goes && !tls.has_wire()
        })
    }

    /// Does it keep the loop alive?
    fn holds(&self) -> bool {
        if matches!(self.state, State::Closed) {
            return false;
        }
        // (while the stream of the program has the next step, it keeps the loop alive or does not)
        if matches!(self.state, State::Program) {
            return !self.done.is_empty() || self.has_step();
        }
        let asks = self.reading || matches!(self.state, State::Door(_));
        // (a write or an end that waits for the peer's part of the handshake is no request of the system, as in node)
        let tls = self.tls.as_ref();
        let requests = self.connect.is_some()
            || !self.out.is_empty()
                && (tls.is_none_or(|t| t.takes()) || self.out.front().is_some_and(|o| o.is_raw))
            || !self.done.is_empty()
            || self.ending && tls.is_none_or(|t| !t.holds_end())
            || tls.is_some_and(|t| t.has_wire());
        asks && self.refed || requests
    }

    pub(super) fn os(&self) -> Option<Borrowed<'_>> {
        match &self.state {
            State::Made(s) => Some(borrow(s)),
            State::Stream(s) => s.os(),
            _ => None,
        }
    }

    /// Is it ready for something that it waits for? Else its source is woken when it is.
    fn poll_ready(&mut self) -> bool {
        let mut cx = Context::from_waker(&self.src.waker);
        let cx = &mut cx;
        if matches!(self.state, State::Closed) {
            return false;
        }
        if !self.done.is_empty() {
            return true;
        }
        match (&mut self.state, &self.connect) {
            (State::Fresh, None) => false,
            (_, Some(Connect::Done(_))) => self.fed != Fed::Waits,
            #[cfg(windows)]
            (State::Dialing(d), _) => d.next.as_mut().poll(cx).is_ready(),
            (State::Stream(s), Some(Connect::Runs)) => s.poll_writable(cx),
            (State::Door(d), _) => {
                if self.waiting.is_none()
                    && let Poll::Ready(r) = d.poll_accept(cx)
                {
                    self.waiting = Some(r);
                }
                self.waiting.is_some()
            }
            (State::Stream(s), None) => {
                #[cfg(windows)]
                if self.reading
                    && let Some(at) = &mut self.eof_at
                    && at.as_mut().poll(cx).is_ready()
                {
                    return true;
                }
                // (both: each one that is not ready has its source set)
                let reads = self.reading && s.poll_readable(cx);
                let (has_writes, has_news) = match &self.tls {
                    None => (!self.out.is_empty(), false),
                    Some(tls) => {
                        let front = self.out.front();
                        let goes = front.is_some_and(|o| o.is_raw || tls.takes());
                        (tls.has_records() || goes, tls.has_news())
                    }
                };
                let writes = has_writes && s.poll_writable(cx);
                let waits = self.tls.as_ref().is_some_and(|t| t.holds_end());
                let ends = self.ending && self.out.is_empty() && self.fed != Fed::Waits && !waits;
                reads || writes || ends || has_news
            }
            (State::Program, None) => self.has_step(),
            _ => false,
        }
    }

    /// Sends what waits, as far as the system takes it now: the end of a write, if there is one. `spare` gets the
    /// buffer of bytes that are out.
    fn flush(&mut self, spare: &mut Vec<u8>) -> Option<SockEvent> {
        loop {
            if self.tls.is_some() && !self.out.front().is_some_and(|o| o.is_raw) {
                return self.flush_tls(spare);
            }
            let State::Stream(s) = &mut self.state else {
                return None;
            };
            let o = self.out.front_mut()?;
            let mut cx = Context::from_waker(&self.src.waker);
            let r = match &o.bytes {
                OutBytes::Held { view, .. } => {
                    let view = *view;
                    let is_raw = o.is_raw;
                    return s
                        .poll_writable(&mut cx)
                        .then(|| raw(is_raw, SockEvent::Writable(view)));
                }
                OutBytes::Own(bytes) => match bytes.get(o.at..).filter(|rest| !rest.is_empty()) {
                    None => Ok(()),
                    #[cfg(unix)]
                    Some(rest) if let Some(fd) = &o.give => match s.poll_give(&mut cx, rest, fd) {
                        Poll::Pending => return None,
                        Poll::Ready(Ok(n)) => {
                            o.give = None;
                            o.at += n;
                            self.out_len = self.out_len.saturating_sub(n);
                            continue;
                        }
                        Poll::Ready(Err(e)) => Err(e),
                    },
                    Some(rest) => match s.poll_write(&mut cx, rest) {
                        Poll::Pending => return None,
                        Poll::Ready(Ok(n)) => {
                            o.at += n;
                            self.out_len = self.out_len.saturating_sub(n);
                            continue;
                        }
                        Poll::Ready(Err(e)) => Err(e),
                    },
                },
            };
            let more = o.more;
            if let Some(event) = self.end_front(r, spare) {
                return Some(event);
            }
            if more == More::NextTurn {
                self.src.requeue();
                return None;
            }
        }
    }

    /// The first part of `out` is out, or it failed: then the rest of its write fails with it.
    fn end_front(&mut self, r: io::Result<()>, spare: &mut Vec<u8>) -> Option<SockEvent> {
        while let Some(o) = self.out.pop_front() {
            let len = o.bytes.len();
            if let OutBytes::Own(bytes) = o.bytes {
                room::keep(spare, bytes);
            }
            self.out_len = self.out_len.saturating_sub(len.saturating_sub(o.at));
            if o.more == More::No {
                return Some(raw(o.is_raw, SockEvent::Written(r)));
            }
            if r.is_ok() {
                return None;
            }
        }
        None
    }

    /// The connect has an answer: the error of the socket, if there is one.
    fn connected(&mut self) -> io::Result<()> {
        if let State::Stream(s) = &self.state
            && let Some(s) = s.os()
            && let Some(e) = os::take_error(s)?
        {
            return Err(e);
        }
        Ok(())
    }

    /// The options that came before the socket had a descriptor.
    fn options(&self) {
        if let (SockKind::Tcp, Some(s)) = (self.kind, self.os()) {
            if self.no_delay {
                let _ = os::set_no_delay(s, true);
            }
            if self.keep_alive.is_some() {
                let _ = os::set_keep_alive(s, self.keep_alive);
            }
        }
    }
}

#[cfg(windows)]
impl Dial {
    /// Tries to open the pipe. `None`: all its ends are in use, and there is time left.
    fn step(&mut self) -> Option<io::Result<Stream>> {
        use tokio::net::windows::named_pipe::ClientOptions;
        /// ERROR_PIPE_BUSY.
        const BUSY: i32 = 231;
        match ClientOptions::new().open(&self.path) {
            Err(e) if e.raw_os_error() == Some(BUSY) && std::time::Instant::now() < self.until => {
                self.next = Box::pin(tokio::time::sleep(std::time::Duration::from_millis(5)));
                None
            }
            r => Some(r.and_then(|client| {
                use std::os::windows::io::AsHandle as _;
                os::check_pipe(client.as_handle())?;
                Ok(Stream::Client(client))
            })),
        }
    }
}

/// The path that a named pipe has for the system: `name` is UTF-8.
#[cfg(windows)]
fn pipe_path(name: &[u8]) -> io::Result<std::ffi::OsString> {
    match std::str::from_utf8(name) {
        Ok(s) if !s.is_empty() && !s.contains('\0') => Ok(s.into()),
        _ => Err(invalid()),
    }
}

/// `file`, a pipe that is no socket, at the reactor.
#[cfg(unix)]
fn watch(file: std::fs::File) -> io::Result<AsyncFd<std::fs::File>> {
    // (`new` is deprecated for the types that can give another descriptor later. A `File` cannot, and the
    // new functions are `unsafe`, which this crate does not have.)
    #[allow(deprecated)]
    AsyncFd::new(file)
}

impl Net {
    pub(super) fn sock(&mut self, id: u32) -> io::Result<&mut Sock> {
        match self.slots.get_mut(index(id)) {
            Some(Slot::Sock(s)) if !matches!(s.state, State::Closed) => Ok(s),
            _ => Err(no_socket()),
        }
    }

    pub(super) fn sock_ref(&self, id: u32) -> Option<&Sock> {
        match self.slots.get(index(id)) {
            Some(Slot::Sock(s)) => Some(s),
            _ => None,
        }
    }

    /// Counts the socket `id` again after a change.
    fn recount(&mut self, id: u32) {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return;
        };
        let holds = s.holds();
        if holds != s.counted {
            s.counted = holds;
            if holds {
                self.holding += 1;
            } else {
                self.holding -= 1;
            }
        }
    }

    /// The next pass looks at the socket `id`.
    pub(super) fn look_at(&mut self, id: u32) {
        if let Some(s) = self.sock_ref(id) {
            s.src.requeue();
        }
        self.recount(id);
    }

    pub(super) fn put_sock(&mut self, kind: SockKind, state: State) -> u32 {
        let list = Arc::clone(self.ready.get_or_insert_with(Arc::default));
        let id = self.alloc();
        if let Some(slot) = self.slots.get_mut(index(id)) {
            *slot = Slot::Sock(Box::new(Sock::new(kind, id, &list, state)));
        }
        id
    }

    /// A new socket with no descriptor.
    pub(crate) fn sock_new(&mut self, kind: SockKind) -> u32 {
        self.put_sock(kind, State::Fresh)
    }

    /// The socket `id` gets the descriptor `fd` of the program.
    #[cfg(unix)]
    /// `had`: the descriptor itself, from a part of the runtime that had it.
    pub(crate) fn sock_open(&mut self, id: u32, fd: i32, had: Option<Owned>) -> io::Result<()> {
        let s = self.sock(id)?;
        if !matches!(s.state, State::Fresh) {
            return Err(invalid());
        }
        // (`uv__fd_exists`: two sockets with one descriptor would both close it)
        let is_fd = |i: &u32| fd >= 0 && self.sock_fd(*i) == fd;
        let ids = 1..=u32::try_from(self.slots.len()).unwrap_or(u32::MAX);
        let fd = match ids.into_iter().find(is_fd) {
            None if let Some(had) = had => os::adopt(std::os::fd::IntoRawFd::into_raw_fd(had))?,
            // libuv knows only the descriptors that its loop watches, and a bound socket is none of them
            // (`listen({ fd: bound.fd() })`). The descriptor moves, so it is closed one time.
            Some(i) if self.sock_made(i) => self.sock_take(i)?,
            // (EEXIST)
            Some(_) => return Err(io::Error::from_raw_os_error(17)),
            None => os::adopt(fd)?,
        };
        let s = self.sock(id)?;
        s.state = State::Made(fd);
        s.options();
        Ok(())
    }

    /// Takes the descriptor out of the socket `id`, which is [`State::Made`].
    #[cfg(unix)]
    fn sock_take(&mut self, id: u32) -> io::Result<Owned> {
        let s = self.sock(id)?;
        match std::mem::replace(&mut s.state, State::Fresh) {
            State::Made(fd) => Ok(fd),
            other => {
                s.state = other;
                Err(invalid())
            }
        }
    }

    /// Windows has no descriptors that a program could give.
    #[cfg(windows)]
    pub(crate) fn sock_open(&mut self, id: u32, _fd: i32, _had: Option<Owned>) -> io::Result<()> {
        self.sock(id)?;
        Err(io::ErrorKind::Unsupported.into())
    }

    /// The descriptor of the TCP socket `id` for the family of `addr`; a new one if it has none.
    fn made(s: &mut Sock, addr: &SocketAddr) -> io::Result<()> {
        if matches!(s.state, State::Fresh) {
            s.state = State::Made(os::tcp(addr.is_ipv6())?);
            s.options();
        }
        Ok(())
    }

    /// `uv_tcp_bind`.
    pub(crate) fn sock_bind(
        &mut self,
        id: u32,
        addr: &SocketAddr,
        flags: BindFlags,
    ) -> io::Result<()> {
        let s = self.sock(id)?;
        if flags.v6_only && !addr.is_ipv6() {
            return Err(invalid());
        }
        Net::made(s, addr)?;
        let State::Made(fd) = &s.state else {
            return Err(invalid());
        };
        match os::bind(borrow(fd), addr, flags) {
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => s.late_error = Some(e),
            r => r?,
        }
        Ok(())
    }

    /// The error that [`Net::sock_bind`] kept.
    pub(crate) fn sock_late_error(&mut self, id: u32) -> Option<io::Error> {
        self.sock(id).ok()?.late_error.take()
    }

    /// `uv_pipe_bind2`.
    pub(crate) fn sock_bind_path(&mut self, id: u32, name: &[u8]) -> io::Result<()> {
        let s = self.sock(id)?;
        if !matches!(s.state, State::Fresh) {
            return Err(invalid());
        }
        #[cfg(unix)]
        {
            let fd = os::unix()?;
            os::bind_path(borrow(&fd), name)?;
            s.state = State::Made(fd);
            if name.first() != Some(&0) {
                s.path = Some(name.to_vec());
            }
        }
        #[cfg(windows)]
        {
            s.state = State::Named(pipe_path(name)?);
        }
        Ok(())
    }

    /// `uv_listen`. `rt`: the runtime of the reactor.
    pub(crate) fn sock_listen(&mut self, id: u32, backlog: i32, rt: &Rt) -> io::Result<()> {
        let _in = rt.enter();
        let s = self.sock(id)?;
        if let Some(e) = s.late_error.take() {
            return Err(e);
        }
        if s.kind == SockKind::Tcp {
            // (a listen with no bind: any port of any IPv4 address, as libuv)
            Net::made(s, &SocketAddr::from(([0, 0, 0, 0], 0)))?;
        }
        let door = match std::mem::replace(&mut s.state, State::Fresh) {
            State::Made(fd) => {
                // (Windows: the process that made the socket listens already)
                #[cfg(windows)]
                let listens = s.came == Some(true);
                #[cfg(unix)]
                let listens = false;
                if !listens && let Err(e) = os::listen(borrow(&fd), backlog) {
                    s.state = State::Made(fd);
                    return Err(e);
                }
                match s.kind {
                    #[cfg(windows)]
                    SockKind::Tcp if listens => Door::SharedTcp(SharedDoor::new(fd)?),
                    SockKind::Tcp => Door::Tcp(TcpListener::from_std(fd.into())?),
                    #[cfg(unix)]
                    SockKind::Pipe => Door::Unix(local_door(fd)?),
                    #[cfg(windows)]
                    SockKind::Pipe => return Err(invalid()),
                }
            }
            #[cfg(windows)]
            State::Named(path) => {
                use tokio::net::windows::named_pipe::ServerOptions;
                let first = ServerOptions::new().first_pipe_instance(true).create(&path);
                match first {
                    Ok(p) => Door::Pipe(PipeDoor {
                        path,
                        next: Some(p),
                    }),
                    Err(e) => {
                        s.state = State::Named(path);
                        return Err(match e.raw_os_error() {
                            // (ERROR_ACCESS_DENIED: another listener has the name)
                            Some(5) => io::ErrorKind::AddrInUse.into(),
                            // (ERROR_PATH_NOT_FOUND, ERROR_INVALID_NAME: no name of a pipe. WSAEACCES)
                            Some(3 | 123) => io::Error::from_raw_os_error(10013),
                            _ => e,
                        });
                    }
                }
            }
            // (a second listen changes nothing but the backlog)
            old @ State::Door(_) => {
                s.state = old;
                return Ok(());
            }
            old => {
                s.state = old;
                return Err(invalid());
            }
        };
        s.state = State::Door(door);
        s.door = true;
        self.spare_file();
        self.look_at(id);
        Ok(())
    }

    /// `uv_tcp_connect`: an error of the call, or a [`SockEvent::Connected`] in a later POLL.
    pub(crate) fn sock_connect(&mut self, id: u32, addr: &SocketAddr, rt: &Rt) -> io::Result<()> {
        let _in = rt.enter();
        let s = self.sock(id)?;
        if s.connect.is_some() {
            return Err(number(
                if cfg!(target_os = "macos") { 37 } else { 114 },
                10037,
            ));
        }
        let connect = match s.late_error.take() {
            Some(e) => Connect::Done(Err(e)),
            None => {
                Net::made(s, addr)?;
                let fd = match &s.state {
                    State::Made(fd) => borrow(fd),
                    // (the system answers: Linux says yes to the second connect of a socket whose first one had to wait)
                    #[cfg(unix)]
                    State::Stream(Stream::Tcp(t)) => std::os::fd::AsFd::as_fd(t),
                    _ => {
                        return Err(number(
                            if cfg!(target_os = "macos") { 56 } else { 106 },
                            10056,
                        ));
                    }
                };
                match os::connect(fd, addr) {
                    Ok(_) => {
                        s.state = match std::mem::replace(&mut s.state, State::Fresh) {
                            State::Made(fd) => {
                                State::Stream(Stream::Tcp(TcpStream::from_std(fd.into())?))
                            }
                            old => old,
                        };
                        Connect::Runs
                    }
                    // (the program hears of it in a later POLL, as of one that comes over the network)
                    Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => Connect::Done(Err(e)),
                    Err(e) => return Err(e),
                }
            }
        };
        s.connect = Some(connect);
        self.await_connect(id);
        Ok(())
    }

    /// The socket `id` waits for its connect. The system tells of it in the order of its events: a listener of the
    /// same program has its new client before that hears of its connect, as with libuv.
    fn await_connect(&mut self, id: u32) {
        match self.sock_ref(id).map(|s| &s.connect) {
            Some(Some(Connect::Done(_))) => self.feed(id),
            _ => self.await_write(id),
        }
    }

    /// The socket `id` has something to tell that no event of the system brings (`uv__io_feed`).
    fn feed(&mut self, id: u32) {
        if let Some(Slot::Sock(s)) = self.slots.get_mut(index(id))
            && s.fed != Fed::Waits
        {
            s.fed = Fed::Waits;
            self.fed.push(id);
        }
        self.recount(id);
    }

    /// The sockets that [`Net::feed`] kept, for a turn each: before POLL waits, and behind the events of a POLL,
    /// before the immediates (libuv's pending queue).
    pub(crate) fn take_fed(&mut self) -> Vec<u32> {
        let mut ids = std::mem::take(&mut self.fed);
        ids.retain(|id| match self.slots.get_mut(index(*id)) {
            Some(Slot::Sock(s)) if s.fed == Fed::Waits => {
                s.fed = Fed::Due;
                !matches!(s.state, State::Closed)
            }
            _ => false,
        });
        ids
    }

    pub(crate) fn has_fed(&self) -> bool {
        !self.fed.is_empty()
    }

    /// Removes the files of the local sockets that are still open: for an end of the runtime in which node closes
    /// its handles.
    pub(crate) fn remove_files(&mut self) {
        #[cfg(unix)]
        for slot in &mut self.slots {
            if let Slot::Sock(s) = slot {
                s.remove_file();
            }
        }
    }

    /// `uv_pipe_connect2`: as [`Net::sock_connect`], but each error of the system comes later.
    pub(crate) fn sock_connect_path(&mut self, id: u32, name: &[u8], rt: &Rt) -> io::Result<()> {
        let _in = rt.enter();
        let s = self.sock(id)?;
        #[cfg(unix)]
        {
            let nul = name.iter().skip(1).any(|b| *b == 0);
            if name.is_empty() || nul || !cfg!(target_os = "linux") && name.first() == Some(&0) {
                return Err(invalid());
            }
            let fd = match std::mem::replace(&mut s.state, State::Fresh) {
                State::Made(fd) => fd,
                State::Fresh => os::unix()?,
                old => {
                    s.state = old;
                    return Err(invalid());
                }
            };
            s.connect = Some(match os::connect_path(borrow(&fd), name) {
                Ok(_) => {
                    s.state = State::Stream(Stream::Unix(UnixStream::from_std(fd.into())?));
                    Connect::Runs
                }
                Err(e) if e.raw_os_error() == invalid().raw_os_error() => return Err(e),
                Err(e) => Connect::Done(Err(e)),
            });
        }
        #[cfg(windows)]
        {
            let mut dial = Dial {
                path: pipe_path(name)?,
                until: std::time::Instant::now() + std::time::Duration::from_secs(30),
                next: Box::pin(tokio::time::sleep(std::time::Duration::ZERO)),
            };
            s.connect = Some(match dial.step() {
                None => {
                    s.state = State::Dialing(dial);
                    Connect::Runs
                }
                Some(Ok(stream)) => {
                    s.state = State::Stream(stream);
                    Connect::Done(Ok(()))
                }
                Some(Err(e)) => Connect::Done(Err(e)),
            });
        }
        self.await_connect(id);
        Ok(())
    }

    /// Makes a stream of a descriptor of the program, for its first read or write.
    pub(super) fn as_stream(s: &mut Sock, rt: &Rt) -> io::Result<()> {
        if !matches!(s.state, State::Made(_)) {
            return Ok(());
        }
        let _in = rt.enter();
        let State::Made(fd) = std::mem::replace(&mut s.state, State::Fresh) else {
            return Ok(());
        };
        // (a child that has the same socket as its stdin or stdout can have changed that)
        #[cfg(unix)]
        os::stop_blocking(borrow(&fd))?;
        s.state = State::Stream(match s.kind {
            SockKind::Tcp => Stream::Tcp(TcpStream::from_std(fd.into())?),
            #[cfg(unix)]
            SockKind::Pipe => {
                let std = std::os::unix::net::UnixStream::from(fd);
                if std.local_addr().is_ok() {
                    Stream::Unix(UnixStream::from_std(std)?)
                } else {
                    let fd = std::os::fd::OwnedFd::from(std);
                    Stream::File(watch(fd.into())?)
                }
            }
            #[cfg(windows)]
            SockKind::Pipe => return Err(invalid()),
        });
        Ok(())
    }

    /// `uv_read_start`. `direct`: the program has a buffer of its own ([`SockEvent::Readable`]).
    pub(crate) fn sock_read_start(
        &mut self,
        id: u32,
        direct: bool,
        rt: Option<&Rt>,
    ) -> io::Result<()> {
        if self.scratch.is_empty() {
            self.scratch = Room::zeroed(SCRATCH);
        }
        let s = self.sock(id)?;
        if s.tls.as_ref().is_some_and(|t| t.is_off) {
            return Err(invalid());
        }
        if let Some(rt) = rt {
            Net::as_stream(s, rt)?;
        }
        if matches!(s.state, State::Program) {
            (s.direct, s.reading) = (direct, true);
            return Ok(());
        }
        if !matches!(s.state, State::Stream(_)) || matches!(s.connect, Some(Connect::Runs)) {
            return Err(not_connected());
        }
        s.direct = direct;
        if !s.reading {
            s.reading = true;
            #[cfg(windows)]
            if let State::Stream(Stream::Given(g)) = &s.state {
                g.start_read();
            }
            self.look_at(id);
        }
        Ok(())
    }

    /// `uv_read_stop`.
    pub(crate) fn sock_read_stop(&mut self, id: u32) {
        if let Ok(s) = self.sock(id) {
            s.reading = false;
            self.recount(id);
        }
    }

    /// The socket needs the runtime of the reactor before it can read or write.
    pub(crate) fn sock_made(&self, id: u32) -> bool {
        self.sock_ref(id)
            .is_some_and(|s| matches!(s.state, State::Made(_)))
    }

    /// Gives the system what it takes now of `parts`, unless other bytes wait already: the number of those bytes.
    fn write_first(
        s: &mut Sock,
        parts: &[IoSlice<'_>],
        (total, more): (usize, More),
        rt: Option<&Rt>,
    ) -> io::Result<usize> {
        if let Some(rt) = rt {
            Net::as_stream(s, rt)?;
        }
        if s.tls.as_ref().is_some_and(|t| !t.is_raw_call) {
            return s.write_tls(parts, total, more);
        }
        let State::Stream(stream) = &s.state else {
            return Err(no_socket());
        };
        if s.ended {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        s.written += total as u64;
        if s.has_out_before() || s.connect.is_some() || total == 0 {
            return Ok(0);
        }
        let n = match stream.write_now(parts) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => 0,
            r => r?,
        };
        // (one call has at most 1,024 parts and 2 GiB, so more of them can be left with a system that is not full)
        #[cfg(unix)]
        if n < total && parts.len() <= 1024 && n < 1 << 30 {
            stream.is_full();
        }
        Ok(n)
    }

    /// Writes `parts` to the socket `id`: what the system takes now goes out in the call; the rest is copied.
    pub(crate) fn sock_write(&mut self, id: u32, parts: &[IoSlice<'_>], rt: Option<&Rt>) -> Wrote {
        let total = parts.iter().map(|p| p.len()).sum::<usize>();
        let first = self
            .sock(id)
            .and_then(|s| Net::write_first(s, parts, (total, More::No), rt));
        let mut n = match first {
            Ok(n) if n == total => return self.all_written(id, total, More::No),
            Ok(n) => n,
            Err(e) => return Wrote::Failed(e),
        };
        let mut rest = self.spare_bytes(total - n);
        for p in parts {
            let skip = n.min(p.len());
            n -= skip;
            rest.end()
                .extend_from_slice(p.get(skip..).unwrap_or_default());
        }
        let (rest, from) = rest.into_parts();
        self.wait_out(id, OutBytes::Own(rest), from, More::No)
    }

    /// As [`Net::sock_write`] for bytes that belong to nobody else: no copy. `more`: the next call has more bytes of
    /// the same write.
    pub(crate) fn sock_send(&mut self, id: u32, room: Room, more: More, rt: Option<&Rt>) -> Wrote {
        let total = room.len();
        let first = self
            .sock(id)
            .and_then(|s| Net::write_first(s, &[IoSlice::new(room.get())], (total, more), rt));
        match first {
            Ok(n) if n == total => {
                let wrote = self.all_written(id, total, more);
                if matches!(wrote, Wrote::All) {
                    room::keep(&mut self.room, room.into_parts().0);
                }
                wrote
            }
            Ok(n) => {
                let (bytes, from) = room.into_parts();
                self.wait_out(id, OutBytes::Own(bytes), from + n, more)
            }
            Err(e) => Wrote::Failed(e),
        }
    }

    /// As [`Net::sock_send`] for bytes in a buffer. What has to wait is copied, or it stays there if it is much and
    /// the caller has a number `view` for the buffer: then the caller keeps it until the write is over, and no
    /// program can take its bytes away.
    pub(crate) fn sock_send_part(
        &mut self,
        id: u32,
        bytes: &[u8],
        (view, more): (Option<u32>, More),
        rt: Option<&Rt>,
    ) -> Wrote {
        let total = bytes.len();
        let first = self
            .sock(id)
            .and_then(|s| Net::write_first(s, &[IoSlice::new(bytes)], (total, more), rt));
        match (first, view) {
            (Ok(n), _) if n == total => self.all_written(id, total, more),
            (Ok(n), Some(view)) if total - n >= HOLD => {
                self.wait_out(id, OutBytes::Held { len: total, view }, n, more)
            }
            (Ok(n), _) => {
                let mut rest = self.spare_bytes(total - n);
                rest.end()
                    .extend_from_slice(bytes.get(n..).unwrap_or_default());
                let (rest, from) = rest.into_parts();
                self.wait_out(id, OutBytes::Own(rest), from, more)
            }
            (Err(e), _) => Wrote::Failed(e),
        }
    }

    /// The answer to [`SockEvent::Writable`]: `bytes` are those of the buffer, from the start of the part on. The
    /// end of the write is the next event.
    pub(crate) fn sock_send_held(&mut self, id: u32, bytes: &[u8]) {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return;
        };
        if s.tls.is_some() && !s.out.front().is_some_and(|o| o.is_raw) {
            if let Some(r) = s.seal_held(bytes)
                && let Some(event) = s.end_front(r, &mut self.room)
            {
                s.done.push_back(event);
            }
            return;
        }
        let State::Stream(stream) = &mut s.state else {
            return;
        };
        let Some(Out {
            bytes: OutBytes::Held { len, .. },
            at,
            ..
        }) = s.out.front_mut()
        else {
            return;
        };
        let mut cx = Context::from_waker(&s.src.waker);
        let r = loop {
            let Some(rest) = bytes.get(*at..*len) else {
                break Err(invalid());
            };
            if rest.is_empty() {
                break Ok(());
            }
            match stream.poll_write(&mut cx, rest) {
                Poll::Pending => return,
                Poll::Ready(Ok(n)) => {
                    *at += n;
                    s.out_len = s.out_len.saturating_sub(n);
                }
                Poll::Ready(Err(e)) => break Err(e),
            }
        };
        if let Some(event) = s.end_front(r, &mut self.room) {
            s.done.push_back(event);
        }
    }

    /// An empty buffer for `need` bytes that go to [`Net::sock_send`], or wait.
    pub(crate) fn spare_bytes(&mut self, need: usize) -> Room {
        Room::new(std::mem::take(&mut self.room), need)
    }

    /// The system took all of a write, or of a part of it. One of no bytes waits for those before it. After a part
    /// with [`More::NextTurn`] an empty one waits, so the next parts of the write are for the next turn.
    fn all_written(&mut self, id: u32, total: usize, more: More) -> Wrote {
        let waits = self.sock_ref(id).is_some_and(|s| {
            // (an empty write waits for the handshake too)
            let shakes = |t: &tls::Tls| t.is_shaking() && !t.is_raw_call;
            s.has_out_before() || s.connect.is_some() || s.tls.as_deref().is_some_and(shakes)
        });
        if more == More::NextTurn && !waits {
            return self.wait_out(id, OutBytes::Own(Vec::new()), 0, More::NextTurn);
        }
        // (the system did not take all records: the write is over when it has them)
        let has_wire = self
            .sock_ref(id)
            .and_then(|s| s.tls.as_ref())
            .is_some_and(|t| t.has_wire() && !t.is_raw_call);
        if has_wire && more == More::No {
            return self.wait_out(id, OutBytes::Own(Vec::new()), 0, More::No);
        }
        match total == 0 && waits {
            true => self.wait_out(id, OutBytes::Own(Vec::new()), 0, more),
            false => Wrote::All,
        }
    }

    fn wait_out(&mut self, id: u32, bytes: OutBytes, at: usize, more: More) -> Wrote {
        let tls = self.sock_ref(id).and_then(|s| s.tls.as_ref());
        let is_raw = tls.is_some_and(|t| t.is_raw_call);
        self.push_out(
            id,
            Out {
                bytes,
                at,
                more,
                is_raw,
                #[cfg(unix)]
                give: None,
            },
        )
    }

    /// The write `out` waits for the system.
    pub(super) fn push_out(&mut self, id: u32, out: Out) -> Wrote {
        if let Ok(s) = self.sock(id) {
            s.out_len += out.bytes.len().saturating_sub(out.at);
            match out.is_raw {
                // (in front of what the TLS connection has to say)
                true => s.out.insert(s.raw_count(), out),
                false => s.out.push_back(out),
            }
            self.await_write(id);
        }
        Wrote::Waits
    }

    /// The socket `id` waits until the system takes bytes: its source is set, and no pass looks at it before.
    fn await_write(&mut self, id: u32) {
        let is_ready = match self.slots.get_mut(index(id)) {
            Some(Slot::Sock(s)) => s.poll_ready(),
            _ => false,
        };
        match is_ready {
            true => self.wake(id),
            false => self.recount(id),
        }
    }

    /// The socket `id` has something to do: its turn comes soon. No event of the system wakes one with no descriptor.
    fn wake(&mut self, id: u32) {
        let is_program = self
            .sock_ref(id)
            .is_some_and(|s| matches!(s.state, State::Program));
        match is_program {
            true => self.feed(id),
            false => self.look_at(id),
        }
    }

    /// `uv_shutdown`: a [`SockEvent::Shut`] comes behind the writes.
    pub(crate) fn sock_shutdown(&mut self, id: u32) -> io::Result<()> {
        let s = self.sock(id)?;
        if !matches!(s.state, State::Stream(_) | State::Program) || s.ended {
            return Err(not_connected());
        }
        s.ending = true;
        s.ended = true;
        match s.out.is_empty() && s.connect.is_none() {
            true => self.feed(id),
            false => self.wake(id),
        }
        Ok(())
    }

    /// Closes the descriptor of the socket `id` now. Its id is in use until [`Net::sock_forget`].
    pub(crate) fn sock_close(&mut self, id: u32) {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return;
        };
        // (as `uv__pipe_close`: behind the close, another process could have its own file at the path already)
        #[cfg(unix)]
        s.remove_file();
        s.state = State::Closed;
        s.reading = false;
        // (the system resets the connections that nobody took from a listener)
        if let Some(Ok(stream)) = s.waiting.take()
            && let Some(fd) = stream.os()
        {
            let _ = os::reset_on_close(fd);
        }
        s.out = VecDeque::new();
        s.done = VecDeque::new();
        s.tls = None;
        s.channel = None;
        self.recount(id);
    }

    /// The callback of the close of the socket `id` runs now: the program sees no handle and no request of it any more.
    pub(crate) fn sock_gone(&mut self, id: u32) {
        if let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) {
            s.refed = false;
            s.ending = false;
            s.connect = None;
        }
    }

    /// The end of a closed socket: its id is free.
    pub(crate) fn sock_forget(&mut self, id: u32) {
        if self
            .sock_ref(id)
            .is_some_and(|s| matches!(s.state, State::Closed))
        {
            if let Some(slot) = self.slots.get_mut(index(id)) {
                *slot = Slot::Free;
            }
            self.free.push(id);
        }
    }

    /// Does the next event of the socket `id` need the runtime of the reactor? A new client is a new source.
    pub(crate) fn sock_needs_runtime(&self, id: u32) -> bool {
        self.sock_ref(id)
            .is_some_and(|s| cfg!(windows) || matches!(s.state, State::Door(_)))
    }

    /// `uv_tcp_close_reset` without the close: what waits is lost, and the peer reads an error.
    pub(crate) fn sock_reset(&mut self, id: u32) -> io::Result<()> {
        let s = self.sock(id)?;
        if s.ending {
            return Err(invalid());
        }
        match s.os() {
            Some(fd) => os::reset_on_close(fd),
            None => Err(no_socket()),
        }
    }

    /// What `process.getActiveResourcesInfo` shows: the requests that run, and the sockets with a reference.
    pub(crate) fn sock_names(&self) -> [Vec<&'static str>; 2] {
        let [mut requests, mut handles] = [Vec::new(), Vec::new()];
        for slot in &self.slots {
            if let Slot::Udp(s) = slot {
                Net::udp_names(s, &mut requests, &mut handles);
            }
            let Slot::Sock(s) = slot else {
                continue;
            };
            if s.connect.is_some() {
                requests.push("ConnectWrap");
            }
            let writes = s.out.iter().filter(|o| o.more == More::No).count()
                + s.done
                    .iter()
                    .filter(|e| matches!(e, SockEvent::Written(_)))
                    .count();
            requests.extend(std::iter::repeat_n("SimpleWriteWrap", writes));
            if s.ending {
                requests.push("SimpleShutdownWrap");
            }
            if s.refed {
                handles.push(match (s.kind, s.door) {
                    (SockKind::Tcp, true) => "TCPServerWrap",
                    (SockKind::Tcp, _) => "TCPSocketWrap",
                    (SockKind::Pipe, _) => "PipeWrap",
                });
            }
        }
        [requests, handles]
    }

    /// The open sockets with a reference.
    pub(crate) fn sock_refed(&self) -> Vec<u32> {
        let refed = |slot: &Slot| match slot {
            Slot::Sock(s) => s.refed,
            _ => false,
        };
        // (an id is its place + 1)
        (1..)
            .zip(&self.slots)
            .filter(|(_, slot)| refed(slot))
            .map(|(i, _)| i)
            .collect()
    }

    /// `uv_ref` and `uv_unref`.
    pub(crate) fn sock_set_ref(&mut self, id: u32, refed: bool) {
        if let Ok(s) = self.sock(id) {
            s.refed = refed;
            self.recount(id);
        }
    }

    /// `uv_has_ref`: false for a closed one.
    pub(crate) fn sock_has_ref(&self, id: u32) -> bool {
        self.sock_ref(id)
            .is_some_and(|s| s.refed && !matches!(s.state, State::Closed))
    }

    /// Would a read of the connection `id` give something now? The system knows of bytes that no event of the loop told
    /// yet. Nothing is read.
    pub(crate) fn sock_has_pending(&mut self, id: u32) -> bool {
        if self.sock_ref(id).is_some_and(|s| s.tls.is_some()) {
            return self.has_tls_news(id);
        }
        self.sock_ref(id).is_some_and(|s| match &s.state {
            State::Stream(stream) if s.connect.is_none() => {
                stream.os().is_some_and(ep9_os::socket::has_pending)
            }
            _ => false,
        })
    }

    /// The address of the TCP socket `id` on this machine.
    pub(crate) fn sock_local(&self, id: u32) -> io::Result<SocketAddr> {
        let s = self.sock_ref(id).ok_or_else(no_socket)?;
        if let Some(e) = &s.late_error {
            // (libuv: the bind failed, and this is the first call that can say so)
            return Err(match e.raw_os_error() {
                Some(n) => io::Error::from_raw_os_error(n),
                None => e.kind().into(),
            });
        }
        match &s.state {
            State::Stream(Stream::Tcp(s)) => s.local_addr(),
            State::Door(Door::Tcp(l)) => l.local_addr(),
            #[cfg(windows)]
            State::Door(Door::SharedTcp(l)) => Ok(l.local_addr()),
            #[cfg(unix)]
            State::Made(fd) => {
                use std::os::fd::AsFd as _;
                // (std has the call for its own types only)
                std::net::TcpListener::from(fd.as_fd().try_clone_to_owned()?).local_addr()
            }
            #[cfg(windows)]
            State::Made(fd) => {
                use std::os::windows::io::AsSocket as _;
                std::net::TcpListener::from(fd.as_socket().try_clone_to_owned()?).local_addr()
            }
            _ => Err(no_socket()),
        }
    }

    /// The address of the peer of the TCP socket `id`.
    pub(crate) fn sock_peer(&self, id: u32) -> io::Result<SocketAddr> {
        match &self.sock_ref(id).ok_or_else(no_socket)?.state {
            State::Stream(Stream::Tcp(s)) => s.peer_addr(),
            // (one of another process, or that of a descriptor: it can have a peer)
            State::Made(fd) => {
                #[cfg(unix)]
                let fd = std::os::fd::AsFd::as_fd(fd);
                #[cfg(windows)]
                let fd = std::os::windows::io::AsSocket::as_socket(fd);
                std::net::TcpStream::from(fd.try_clone_to_owned()?).peer_addr()
            }
            State::Door(_) => Err(not_connected()),
            _ => Err(no_socket()),
        }
    }

    /// `uv_tcp_nodelay`.
    pub(crate) fn sock_no_delay(&mut self, id: u32, on: bool) -> io::Result<()> {
        let s = self.sock(id)?;
        s.no_delay = on;
        s.os().map_or(Ok(()), |fd| os::set_no_delay(fd, on))
    }

    /// `uv_tcp_keepalive_ex`.
    pub(crate) fn sock_keep_alive(&mut self, id: u32, how: Option<KeepAlive>) -> io::Result<()> {
        let s = self.sock(id)?;
        s.keep_alive = how;
        s.os().map_or(Ok(()), |fd| os::set_keep_alive(fd, how))
    }

    /// The type of service of the socket `id`.
    pub(crate) fn sock_service(&mut self, id: u32) -> io::Result<i32> {
        let v6 = self.sock_local(id)?.is_ipv6();
        os::type_of_service(self.sock(id)?.os().ok_or_else(no_socket)?, v6)
    }

    pub(crate) fn sock_set_service(&mut self, id: u32, value: i32) -> io::Result<()> {
        let v6 = self.sock_local(id)?.is_ipv6();
        os::set_type_of_service(self.sock(id)?.os().ok_or_else(no_socket)?, v6, value)
    }

    /// The bytes that the socket `id` read, those that the program gave it to write, and those of them that
    /// wait.
    pub(crate) fn sock_counts(&self, id: u32) -> (u64, u64, usize) {
        self.sock_ref(id)
            .map_or((0, 0, 0), |s| (s.read, s.written, s.out_len))
    }

    /// The path of the local socket that `id` made.
    #[cfg(unix)]
    pub(crate) fn sock_path(&self, id: u32) -> Option<Vec<u8>> {
        self.sock_ref(id)?.path.clone()
    }

    /// The descriptor of the socket `id`: -1 for none, and on Windows.
    pub(crate) fn sock_fd(&self, id: u32) -> i32 {
        #[cfg(unix)]
        if let Some(s) = self.sock_ref(id) {
            use std::os::fd::AsRawFd as _;
            return match &s.state {
                State::Door(Door::Tcp(l)) => l.as_raw_fd(),
                State::Door(Door::Unix(l)) => l.as_raw_fd(),
                _ => s.os().map_or(-1, |fd| fd.as_raw_fd()),
            };
        }
        let _ = id;
        -1
    }

    /// The bytes of the last [`SockEvent::Read`].
    pub(crate) fn sock_bytes(&self, n: usize) -> &[u8] {
        if let Some(id) = self.of_tls {
            let tls = self.sock_ref(id).and_then(|s| s.tls.as_ref());
            return tls.map_or(&[], |t| t.last(n));
        }
        self.scratch.get().get(..n).unwrap_or_default()
    }

    /// Reads into the buffer of the program ([`SockEvent::Readable`]). `None`: nothing is there.
    pub(crate) fn sock_read_into(&mut self, id: u32, to: &mut [u8]) -> Option<SockEvent> {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return None;
        };
        if let Some(tls) = &mut s.tls {
            return Some(SockEvent::Read(tls.take_into(to)));
        }
        let State::Stream(stream) = &mut s.state else {
            return None;
        };
        let mut cx = Context::from_waker(&s.src.waker);
        let r = match stream.poll_read(&mut cx, to) {
            Poll::Pending => return None,
            Poll::Ready(r) => r,
        };
        let event = Net::after_read(&mut s.reading, &mut s.read, r);
        self.recount(id);
        Some(event)
    }

    /// What a read gave; the end and an error stop the reads (libuv).
    fn after_read(reading: &mut bool, count: &mut u64, r: io::Result<usize>) -> SockEvent {
        match r {
            Ok(0) => {
                *reading = false;
                SockEvent::Eof
            }
            Ok(n) => {
                *count += n as u64;
                SockEvent::Read(n)
            }
            Err(e) => {
                *reading = false;
                // (WSAECONNABORTED: node says ECONNRESET for it, as on the other systems)
                SockEvent::ReadFailed(match e.raw_os_error() {
                    Some(10053) if cfg!(windows) => io::Error::from_raw_os_error(10054),
                    _ => e,
                })
            }
        }
    }

    /// The pass came to the socket `id`: does it have something for a turn?
    pub(super) fn serve_sock(&mut self, id: u32, out: &mut Vec<Task>) -> bool {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return false;
        };
        let ready = s.poll_ready();
        if ready {
            out.push(Task::Net(id));
        }
        ready
    }

    /// The next event of the socket `id` in the turn of POLL with the share `pass`. After `None` its source is
    /// woken when there is more.
    pub(crate) fn sock_next(&mut self, id: u32, pass: &mut Pass) -> Option<SockEvent> {
        let is_tls = self.sock_ref(id).is_some_and(|s| s.tls.is_some());
        self.of_tls = is_tls.then_some(id);
        let event = match is_tls {
            true => self.tls_step(id, pass),
            false => self.sock_step(id, pass),
        };
        // (a program that hears of the end of its last request can be the last thing that runs)
        self.recount(id);
        event
    }

    fn sock_step(&mut self, id: u32, pass: &mut Pass) -> Option<SockEvent> {
        if let ControlFlow::Break(event) = self.sock_begin(id, pass) {
            return event;
        }
        if let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) {
            let direct = s.direct;
            let event = Net::read_stream(s, pass, self.scratch.get_mut(), direct);
            if event.is_some() {
                return event;
            }
        }
        self.sock_end(id)
    }

    /// The connect and the new clients. `Break`: that is the answer.
    #[inline]
    fn sock_begin(&mut self, id: u32, pass: &mut Pass) -> ControlFlow<Option<SockEvent>> {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return ControlFlow::Break(None);
        };
        if matches!(s.state, State::Closed) {
            return ControlFlow::Break(None);
        }
        match s.fed {
            Fed::No => {}
            // (libuv's pending callbacks: no read)
            Fed::Due => {
                s.fed = Fed::No;
                pass.read_all = true;
            }
            Fed::Waits if s.connect.is_some() => return ControlFlow::Break(None),
            Fed::Waits => {}
        }
        if let Some(c) = &s.connect {
            let r = match c {
                Connect::Done(_) => match s.connect.take() {
                    Some(Connect::Done(r)) => r,
                    _ => return ControlFlow::Break(None),
                },
                Connect::Runs => {
                    #[cfg(windows)]
                    if let State::Dialing(d) = &mut s.state {
                        let r = d.step();
                        match r {
                            None => {
                                s.src.requeue();
                                return ControlFlow::Break(None);
                            }
                            Some(Ok(stream)) => s.state = State::Stream(stream),
                            Some(Err(e)) => {
                                s.state = State::Fresh;
                                s.connect = None;
                                return ControlFlow::Break(Some(SockEvent::Connected(Err(e))));
                            }
                        }
                    }
                    let mut cx = Context::from_waker(&s.src.waker);
                    match &s.state {
                        State::Stream(t) if t.poll_writable(&mut cx) => {}
                        _ => return ControlFlow::Break(None),
                    }
                    s.connect = None;
                    s.connected()
                }
            };
            return ControlFlow::Break(Some(SockEvent::Connected(r)));
        }
        if matches!(s.state, State::Door(_)) {
            return ControlFlow::Break(self.next_client(id, pass));
        }
        ControlFlow::Continue(())
    }

    /// One read of the system into `to`, if the socket reads and its share is not used up. `direct`: only asks.
    #[inline]
    fn read_stream(
        s: &mut Sock,
        pass: &mut Pass,
        to: &mut [u8],
        direct: bool,
    ) -> Option<SockEvent> {
        if s.reading && !pass.read_all {
            if pass.reads >= READS {
                s.src.requeue();
            } else if let State::Stream(t) = &mut s.state {
                let mut cx = Context::from_waker(&s.src.waker);
                pass.reads += 1;
                if direct {
                    if t.poll_readable(&mut cx) {
                        return Some(SockEvent::Readable);
                    }
                } else if let Poll::Ready(r) = match &mut s.channel {
                    #[cfg(unix)]
                    Some(channel) => t.poll_receive(&mut cx, to, channel),
                    _ => t.poll_read(&mut cx, to),
                } {
                    let event = Net::after_read(&mut s.reading, &mut s.read, r);
                    if let SockEvent::Read(n) = &event
                        && *n < SCRATCH
                    {
                        // The next read finds nothing: this asks the reactor only, and sets the source.
                        if t.poll_readable(&mut cx) {
                            s.src.requeue();
                        }
                        pass.read_all = true;
                    }
                    return Some(event);
                }
                #[cfg(windows)]
                if s.reading
                    && let Some(at) = &mut s.eof_at
                    && at.as_mut().poll(&mut cx).is_ready()
                {
                    s.eof_at = None;
                    s.reading = false;
                    return Some(SockEvent::Eof);
                }
            }
        }
        None
    }

    /// The writes that are over, those that wait, and the end of the write side.
    #[inline]
    fn sock_end(&mut self, id: u32) -> Option<SockEvent> {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return None;
        };
        if let Some(e) = s.done.pop_front() {
            return Some(e);
        }
        if let Some(e) = s.flush(&mut self.room) {
            return Some(e);
        }
        if s.ending && s.out.is_empty() && s.fed == Fed::No {
            if !s.end_tls() {
                // (its last records wait)
                return s.flush(&mut self.room);
            }
            s.ending = false;
            return Some(SockEvent::Shut(s.end_writes()));
        }
        None
    }

    fn next_client(&mut self, id: u32, pass: &mut Pass) -> Option<SockEvent> {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return None;
        };
        let kind = s.kind;
        if pass.accepts >= ACCEPTS {
            // (its accept says now if there is a next one, so a POLL for nothing is saved)
            if s.poll_ready() {
                s.src.requeue();
            }
            return None;
        }
        pass.accepts += 1;
        let got = match s.waiting.take() {
            Some(r) => r,
            None => {
                let State::Door(d) = &mut s.state else {
                    return None;
                };
                match d.poll_accept(&mut Context::from_waker(&s.src.waker)) {
                    Poll::Pending => return None,
                    Poll::Ready(r) => r,
                }
            }
        };
        match got {
            Ok(stream) => {
                let new = self.put_sock(kind, State::Stream(stream));
                Some(SockEvent::Accepted(Ok(new)))
            }
            // (a client that has gone before the accept)
            Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => self.next_client(id, pass),
            Err(e) if is_full(&e) => {
                self.shed(id);
                self.next_client(id, pass)
            }
            // (libuv says nothing about it)
            Err(_) => {
                if let Some(s) = self.sock_ref(id) {
                    s.src.requeue();
                }
                None
            }
        }
    }

    /// Opens the file that [`Net::shed`] needs.
    fn spare_file(&mut self) {
        if cfg!(unix) && self.spare.is_none() {
            self.spare = std::fs::File::open("/").ok();
        }
    }

    /// The process has no descriptor left: the connections that wait are closed, with the descriptor of the
    /// spare file (`uv__emfile_trick`). Else they would wait without end, and each POLL would come back at once.
    fn shed(&mut self, id: u32) {
        if self.spare.take().is_none() {
            return;
        }
        if let Some(Slot::Sock(s)) = self.slots.get_mut(index(id))
            && let State::Door(d) = &mut s.state
        {
            let mut cx = Context::from_waker(&s.src.waker);
            while let Poll::Ready(Ok(stream)) = d.poll_accept(&mut cx) {
                drop(stream);
            }
        }
        self.spare_file();
    }
}

/// EMFILE or ENFILE.
fn is_full(e: &io::Error) -> bool {
    cfg!(unix) && matches!(e.raw_os_error(), Some(23 | 24))
}

impl Sock {
    /// Ends the write side of the stream.
    fn end_writes(&mut self) -> io::Result<()> {
        let s = match &self.state {
            State::Stream(s) => s,
            State::Program => return Ok(()),
            _ => return Err(not_connected()),
        };
        #[cfg(windows)]
        if s.os().is_none() {
            // libuv: the peer cannot see the end of one half, so this side closes soon if it does not.
            self.eof_at = Some(Box::pin(tokio::time::sleep(
                std::time::Duration::from_millis(50),
            )));
            self.src.requeue();
            return Ok(());
        }
        match s.os() {
            Some(fd) => os::shutdown_write(fd),
            None => Ok(()),
        }
    }
}
