//! TCP on the POLL reactor (MVP item W4-2; R40 sections 3.1 and 3.4; DL RT-NET-DEPS): listeners
//! and connections, a ready list, an in-buffer and an out-buffer per connection, and the
//! [`ByteHandler`] seam. Rust only: no JS binding, and no `ep9_vm` type (rt-guards.mjs NET).
//! `http.rs` (W4-4, `Ep9.serve`) is the HTTP/1.1 [`ByteHandler`]; its [`Task::Io`] runs the
//! request turn.
//!
//! ```text
//!  Loop::listen ─► Net::listen: bind and listen in the IO runtime; the id goes on the ready list
//!  POLL pass (Net::poll_io, inside the block_on of the reactor):
//!    each id that tokio woke (the ready list; no scan of all sockets) ─► one service:
//!      listener    accept (at most 64) ─► on_accept, then the first read of the connection
//!      connection  write the out buffer (try_write until WouldBlock, then the write waker);
//!                  it is empty again ─► on_sent
//!                  open, not paused, out buffer empty ─► read (at most 4) ─► on_data
//!                  paused but watched, out buffer empty ─► read into the in-buffer (64 KiB)
//!                  EOF ─► on_eof (default: close)
//!                  finished and out buffer empty ─► the write side ends (a FIN), reads go on
//!                  closing and out buffer empty, or an IO error ─► close (its tasks of this
//!                  POLL are dropped), on_close
//!  a turn (outside POLL): Loop::net_write, net_resume, net_watch, net_finish, net_close ─► the
//!                  id on the ready list
//! ```
//!
//! The sockets of `node:net` and of `node:dgram` have places in the same table ([`sock`], [`udp`]): POLL only asks
//! if they are ready, and a turn does the rest. So have the resolvers of `node:dns` ([`dns`]), which do all their
//! work in POLL.
//!
//! A byte handler runs inside POLL on the JS thread. It reaches its connection only through its
//! [`ConnCx`]: it must not call a `Loop` method (the loop is borrowed during POLL).

pub(crate) mod child;
pub(crate) mod dns;
#[cfg(unix)]
mod eye;
#[cfg(any(windows, test))]
mod frame;
#[cfg(any(windows, all(test, unix)))]
mod given;
pub(crate) mod http;
pub(crate) mod room;
pub(crate) mod sock;
#[cfg(test)]
mod tests;
pub(crate) mod udp;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Wake};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};

use self::room::Room;
use crate::loop_::{IoSources, Task};

/// The most accepts of one listener in one pass.
const ACCEPT_CAP: usize = 64;
/// The most reads of one connection in one pass.
const READ_CAP: usize = 4;
/// The size of the read buffer of a [`Net`]. A watched connection ([`Net::watch`]) stops its reads
/// at this many bytes in its in-buffer.
const SCRATCH: usize = 64 * 1024;
/// The room that an empty out buffer keeps at most: a large answer does not stay in the memory of
/// its connection (test N20).
const KEEP: usize = 256 * 1024;

/// How to listen.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ListenOptions {
    /// An IP address and a port (no name: a name lookup needs a thread). Port 0: the OS picks
    /// one ([`Net::local_addr`] gives it).
    pub(crate) addr: SocketAddr,
    /// The length of the queue of connections not accepted yet (node's default: 511).
    pub(crate) backlog: u32,
    /// TCP_NODELAY on each accepted connection (node's http server sets it; the raw net default
    /// is false).
    pub(crate) nodelay: bool,
}

impl ListenOptions {
    /// node's defaults of a raw net server on `addr`: backlog 511, no TCP_NODELAY.
    pub(crate) fn new(addr: SocketAddr) -> ListenOptions {
        ListenOptions {
            addr,
            backlog: 511,
            nodelay: false,
        }
    }
}

/// The code behind one listener and its connections (W4-4: the HTTP serve code). Not `Send`:
/// it runs inside POLL on the JS thread. Rust only: no JS runs in it.
pub(crate) trait ByteHandler {
    /// A new connection (before its first read).
    fn on_accept(&mut self, cx: &mut ConnCx<'_>) {
        let _ = cx;
    }

    /// The bytes not used yet: the unused tail of the last call and the new bytes, in one slice.
    /// Gives how many it used; the rest waits for the next call. It is called only while the
    /// connection is open, not paused, and its out buffer is empty: again while it uses bytes
    /// and bytes are left, when new bytes come, and when a pause ends or the out buffer
    /// empties. After a call that used none and left the connection taking data, the same bytes
    /// come again only with new bytes or after `Loop::net_resume` (test N14).
    fn on_data(&mut self, cx: &mut ConnCx<'_>, input: &[u8]) -> usize;

    /// The socket took the last byte of a write that it did not take at once: the out buffer is
    /// empty again ([`Net::sending`] was true).
    fn on_sent(&mut self, cx: &mut ConnCx<'_>) {
        let _ = cx;
    }

    /// The peer closed its side. The default closes the connection after its out buffer is
    /// empty. A paused connection sees it only while it is watched ([`Net::watch`]).
    fn on_eof(&mut self, cx: &mut ConnCx<'_>) {
        cx.close();
    }

    /// The connection `id` closed: its id is free now. Called once per connection that closes
    /// before the loop drops (a loop that drops with open connections calls no `on_close`).
    fn on_close(&mut self, id: u32) {
        let _ = id;
    }
}

/// The view of one connection that a [`ByteHandler`] gets.
pub(crate) struct ConnCx<'a> {
    id: u32,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the net tests use it; Ep9.serve closes its listener by id"
        )
    )]
    listener: u32,
    stream: &'a TcpStream,
    st: &'a mut ConnState,
    out: &'a mut Vec<Task>,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the net tests use it; Ep9.serve closes its listener by id"
        )
    )]
    close_listener: &'a mut bool,
}

impl ConnCx<'_> {
    /// The id of the connection.
    pub(crate) fn id(&self) -> u32 {
        self.id
    }

    /// The id of the listener that accepted the connection. That listener can be closed now,
    /// and its id can belong to a new socket.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the net tests use it; Ep9.serve closes its listener by id"
        )
    )]
    pub(crate) fn listener(&self) -> u32 {
        self.listener
    }

    /// Writes `bytes` after the bytes not written yet: what the socket takes now goes at once
    /// (`try_write`), the rest when the socket is writable again.
    pub(crate) fn write(&mut self, bytes: &[u8]) {
        self.st.write(self.stream, bytes);
    }

    /// Closes the connection after its out buffer is empty; no `on_data` after this call.
    pub(crate) fn close(&mut self) {
        self.st.closing = true;
    }

    /// Ends the write side after the out buffer is empty (the peer reads an EOF); reads and
    /// `on_data` go on, so a close later is no reset by bytes that nobody read (RFC 9112 9.6).
    pub(crate) fn finish(&mut self) {
        self.st.finish = true;
    }

    /// No `on_data` until `Loop::net_resume`, and no read unless `Loop::net_watch` asks for it.
    pub(crate) fn pause(&mut self) {
        self.st.paused = true;
    }

    /// Closes the listener of this connection if it is still open (no more accepts); its open
    /// connections stay.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the net tests use it; Ep9.serve closes its listener by id"
        )
    )]
    pub(crate) fn close_listener(&mut self) {
        *self.close_listener = true;
    }

    /// Asks for one turn after this POLL: a [`Task::Io`] with this connection's id and `token`.
    /// The task is dropped if the connection closes before this POLL ends (its `on_close` tells
    /// the handler), so a turn never gets the id of a closed connection, which a new connection
    /// can have by then (ids are given again; test N15).
    pub(crate) fn push(&mut self, token: u32) {
        self.out.push(Task::Io {
            handle: self.id,
            token,
        });
    }
}

/// The write and close state of a connection.
#[derive(Default)]
struct ConnState {
    /// The bytes not written yet are `outbuf[out_at..]`; `flush` frees the sent part.
    outbuf: Vec<u8>,
    out_at: usize,
    paused: bool,
    /// Paused, but read on into the in-buffer, so that the end of the peer is seen.
    watched: bool,
    /// The handler asked for the end of the write side: once the out buffer is empty.
    finish: bool,
    /// The handler asked to close: close once the out buffer is empty.
    closing: bool,
    /// The peer closed its side (a read gave 0).
    eof: bool,
    /// A read or write error: close at once.
    failed: bool,
    /// Test only (N17): the most bytes that one write call of `flush` offers; 0: no limit.
    #[cfg(test)]
    flush_cap: usize,
}

impl ConnState {
    fn has_out(&self) -> bool {
        self.out_at < self.outbuf.len()
    }

    /// The bytes not written yet, for one write call of `flush`. A test can cap them (N17:
    /// Windows takes a whole send while the socket is within its send quota, so there a flush
    /// never stops with a part sent unless each call offers less).
    fn unsent(&self) -> &[u8] {
        let rest = &self.outbuf[self.out_at..];
        #[cfg(test)]
        if self.flush_cap > 0 && rest.len() > self.flush_cap {
            return &rest[..self.flush_cap];
        }
        rest
    }

    /// `on_data` may run: open, not paused, and nothing left to write.
    fn takes_data(&self) -> bool {
        !self.paused && !self.closing && !self.failed && !self.has_out()
    }

    /// Appends `bytes`; what the socket takes now goes at once. With an empty out buffer the
    /// bytes go straight from `bytes` and only the rest is copied.
    fn write(&mut self, stream: &TcpStream, bytes: &[u8]) {
        if self.failed || bytes.is_empty() {
            return;
        }
        let mut at = 0;
        if !self.has_out() {
            self.outbuf.clear();
            self.out_at = 0;
            match try_write_all(stream, bytes) {
                Ok(n) => at = n,
                Err(_) => {
                    self.failed = true;
                    return;
                }
            }
        }
        self.outbuf.extend_from_slice(&bytes[at..]);
    }

    /// Writes the out buffer until it is empty or the socket is full; then the write waker of
    /// `cx` is registered. True if bytes went.
    fn flush(&mut self, stream: &TcpStream, cx: &mut Context<'_>) -> bool {
        let mut did = false;
        while self.has_out() && !self.failed {
            match stream.poll_write_ready(cx) {
                Poll::Pending => break,
                Poll::Ready(Err(_)) => self.failed = true,
                Poll::Ready(Ok(())) => match try_write_all(stream, self.unsent()) {
                    Ok(n) => {
                        self.out_at += n;
                        did |= n > 0;
                    }
                    Err(_) => self.failed = true,
                },
            }
        }
        if !self.has_out() {
            self.outbuf.clear();
            self.outbuf.shrink_to(KEEP);
            self.out_at = 0;
        } else if self.out_at > 0 && self.out_at >= self.outbuf.len() / 2 {
            // The sent bytes go once they are at least half of the buffer, also while it never
            // empties (a steady backlog). So it holds at most about twice the bytes waiting, and
            // the bytes moved are never more than the bytes sent (test N17).
            self.outbuf.drain(..self.out_at);
            self.out_at = 0;
        }
        did
    }
}

/// `try_write` until WouldBlock or all of `bytes` went: how many bytes went. Not in a runtime
/// context is fine (the registration keeps its handle).
fn try_write_all(stream: &TcpStream, bytes: &[u8]) -> io::Result<usize> {
    let mut at = 0;
    while at < bytes.len() {
        match stream.try_write(&bytes[at..]) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => at += n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(at)
}

/// The ids that tokio woke since the last pass, and the waker of that pass.
#[derive(Default)]
struct ReadyList {
    inner: Mutex<ReadyInner>,
}

#[derive(Default)]
struct ReadyInner {
    ids: Vec<u32>,
    /// The waker of the last pass (the `block_on` of the reactor).
    parent: Option<std::task::Waker>,
}

impl ReadyList {
    fn lock(&self) -> MutexGuard<'_, ReadyInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The waker of one source: it puts the id on the ready list (once until a pass takes it) and
/// wakes the pass. Made once per source, at listen or accept.
struct SourceWake {
    id: u32,
    queued: AtomicBool,
    list: Arc<ReadyList>,
}

impl Wake for SourceWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let parent = {
            let mut l = self.list.lock();
            if !self.queued.swap(true, Ordering::AcqRel) {
                l.ids.push(self.id);
            }
            l.parent.clone()
        };
        if let Some(p) = parent {
            p.wake();
        }
    }
}

/// The waker of a source and the flag it sets.
struct Source {
    wake: Arc<SourceWake>,
    waker: std::task::Waker,
}

impl Source {
    fn new(id: u32, list: &Arc<ReadyList>) -> Source {
        let wake = Arc::new(SourceWake {
            id,
            queued: AtomicBool::new(false),
            list: Arc::clone(list),
        });
        let waker = std::task::Waker::from(Arc::clone(&wake));
        Source { wake, waker }
    }

    /// Puts the id on the ready list: the next pass serves it. Does not wake `l.parent`: `Net`
    /// calls this only on the JS thread (outside `block_on`, where the next `block_on` always
    /// polls before parking, or inside `poll_io` on a pass that already returns `did = true`).
    /// Skipping `parent.wake()` avoids calling tokio's `driver.unpark()` (`mio::Waker::wake`
    /// syscall) on every `net_resume`, `net_write`, `net_watch`, and `net_close`.
    fn requeue(&self) {
        let mut l = self.wake.list.lock();
        if !self.wake.queued.swap(true, Ordering::AcqRel) {
            l.ids.push(self.wake.id);
        }
    }
}

type Handler = Rc<RefCell<Box<dyn ByteHandler>>>;

/// A handler call with no input ([`Net::call`]).
#[derive(Clone, Copy)]
enum Event {
    Accept,
    Sent,
    Eof,
}

struct Listener {
    sock: TcpListener,
    handler: Handler,
    nodelay: bool,
    src: Source,
}

struct Conn {
    stream: TcpStream,
    listener: u32,
    /// Shared with the listener and its other connections: it lives until the last of them
    /// closes.
    handler: Handler,
    st: ConnState,
    /// The bytes that `on_data` did not use yet.
    inbuf: Vec<u8>,
    /// `on_data` used none of `inbuf` and the connection still takes data: no call until new
    /// bytes come or a resume.
    stale: bool,
    src: Source,
}

impl Conn {
    /// The socket may be read: `on_data` may run, or the connection is watched and its in-buffer
    /// has room (bytes past it stay in the socket, with no wake for them).
    fn reads(&self) -> bool {
        let st = &self.st;
        st.takes_data()
            || (st.watched
                && !st.closing
                && !st.failed
                && !st.has_out()
                && self.inbuf.len() < SCRATCH)
    }
}

enum Slot {
    Free,
    Listener(Listener),
    Conn(Conn),
    /// A socket or a listener of `node:net`.
    Sock(Box<sock::Sock>),
    /// A socket of `node:dgram`.
    Udp(Box<udp::Udp>),
    /// The questions of a resolver of `node:dns`.
    Dns(Box<dns::Channel>),
    /// The descriptor of the watched files (`crate::watch`).
    #[cfg(unix)]
    Eye(Box<eye::Eye>),
}

impl Slot {
    fn src(&self) -> Option<&Source> {
        match self {
            Slot::Free => None,
            Slot::Listener(l) => Some(&l.src),
            Slot::Conn(c) => Some(&c.src),
            Slot::Sock(s) => Some(&s.src),
            Slot::Udp(s) => Some(&s.src),
            Slot::Dns(c) => Some(&c.src),
            #[cfg(unix)]
            Slot::Eye(e) => Some(&e.src),
        }
    }
}

/// The sockets of one loop. `Net::default()` allocates nothing; the first listen makes the
/// ready list and the read buffer.
#[derive(Default)]
pub(crate) struct Net {
    /// Listeners and connections share one id space: the id is the index + 1 (never 0).
    slots: Vec<Slot>,
    /// Free ids. An id is not given again while its socket is open.
    free: Vec<u32>,
    /// Open listeners and connections.
    live: usize,
    /// How many sockets of `node:net` keep the loop alive.
    holding: usize,
    /// The buffer of the last bytes that a socket sent or kept, for the next ones.
    room: Vec<u8>,
    /// A descriptor to give back when the process has no other one left (`sock.rs`).
    spare: Option<std::fs::File>,
    ready: Option<Arc<ReadyList>>,
    /// Sockets of `node:net` with something to tell that no event brings (`sock.rs`).
    fed: Vec<u32>,
    /// The ends of questions to name servers that no turn took yet, by the id of their operation.
    answers: BTreeMap<u32, dns::Outcome>,
    /// The ids of one pass (kept to reuse its memory).
    batch: Vec<u32>,
    /// The read buffer.
    scratch: Room,
    /// The TLS connection whose bytes [`Net::sock_bytes`] gives: that of the last event, if it is one.
    of_tls: Option<u32>,
    /// The buffers of the TLS connections.
    pool: Option<Rc<sock::Pool>>,
}

fn index(id: u32) -> usize {
    usize::try_from(id).map_or(usize::MAX, |i| i.wrapping_sub(1))
}

impl Net {
    /// Binds `opts.addr` and listens, in the IO runtime of `handle`; gives the id of the
    /// listener. An error keeps nothing.
    pub(crate) fn listen(
        &mut self,
        handle: &tokio::runtime::Handle,
        opts: ListenOptions,
        handler: Box<dyn ByteHandler>,
    ) -> io::Result<u32> {
        let sock = {
            // The listener registers with the IO driver of the current runtime. The guard ends
            // here, before any block_on.
            let _rt = handle.enter();
            let s = if opts.addr.is_ipv4() {
                TcpSocket::new_v4()?
            } else {
                TcpSocket::new_v6()?
            };
            // As libuv: SO_REUSEADDR on unix only (on Windows it lets another process take the
            // port).
            #[cfg(unix)]
            s.set_reuseaddr(true)?;
            s.bind(opts.addr)?;
            s.listen(opts.backlog)?
        };
        let list = Arc::clone(self.ready.get_or_insert_with(Arc::default));
        if self.scratch.is_empty() {
            self.scratch = Room::zeroed(SCRATCH);
        }
        let id = self.alloc();
        let src = Source::new(id, &list);
        // The first pass polls the listener, which registers its waker.
        src.requeue();
        self.slots[index(id)] = Slot::Listener(Listener {
            sock,
            handler: Rc::new(RefCell::new(handler)),
            nodelay: opts.nodelay,
            src,
        });
        self.live += 1;
        Ok(id)
    }

    /// The local address of the listener or connection `id`.
    pub(crate) fn local_addr(&self, id: u32) -> Option<SocketAddr> {
        match self.slots.get(index(id))? {
            Slot::Listener(l) => l.sock.local_addr().ok(),
            Slot::Conn(c) => c.stream.local_addr().ok(),
            _ => None,
        }
    }

    /// The bytes not written yet and the capacity of the out buffer of the connection `id`
    /// (test N17).
    #[cfg(test)]
    pub(crate) fn out_room(&self, id: u32) -> Option<(usize, usize)> {
        match self.slots.get(index(id))? {
            Slot::Conn(c) => Some((c.st.outbuf.len() - c.st.out_at, c.st.outbuf.capacity())),
            _ => None,
        }
    }

    /// Writes `bytes` to the connection `id` (outside POLL: a turn). False if `id` is not an
    /// open connection.
    pub(crate) fn write(&mut self, id: u32, bytes: &[u8]) -> bool {
        let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) else {
            return false;
        };
        if c.st.closing || c.st.failed {
            return false;
        }
        c.st.write(&c.stream, bytes);
        if c.st.has_out() || c.st.failed {
            // The pass registers the write waker, or closes the connection.
            c.src.requeue();
        }
        true
    }

    /// Ends a `ConnCx::pause`: the next pass gives the bytes left to `on_data` and reads
    /// again. False if `id` is not a connection.
    pub(crate) fn resume(&mut self, id: u32) -> bool {
        let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) else {
            return false;
        };
        c.st.paused = false;
        c.st.watched = false;
        c.stale = false;
        c.src.requeue();
        true
    }

    /// The socket of the connection `id` did not take all bytes written to it yet: `on_sent`
    /// comes when it did.
    pub(crate) fn sending(&self, id: u32) -> bool {
        matches!(self.slots.get(index(id)), Some(Slot::Conn(c)) if c.st.has_out())
    }

    /// Watches the paused connection `id` for the end of its peer until a resume or
    /// [`Net::unwatch`]: the next passes read into its in-buffer (at most [`SCRATCH`] bytes and one
    /// read), and an EOF or an error closes it. Costs one more read call; a pause alone sees nothing
    /// of a peer that leaves.
    pub(crate) fn watch(&mut self, id: u32) {
        if let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) {
            c.st.watched = true;
            c.src.requeue();
        }
    }

    /// Ends a [`Net::watch`]; the connection stays paused.
    pub(crate) fn unwatch(&mut self, id: u32) {
        if let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) {
            c.st.watched = false;
        }
    }

    /// `ConnCx::finish` outside POLL; it ends a pause too.
    pub(crate) fn finish(&mut self, id: u32) {
        if let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) {
            c.st.finish = true;
            self.resume(id);
        }
    }

    /// Closes the listener `id` now, or the connection `id` after its out buffer is empty (in
    /// a pass, which calls `on_close`). False if `id` is not open.
    pub(crate) fn close(&mut self, id: u32) -> bool {
        match self.slots.get_mut(index(id)) {
            Some(Slot::Listener(_)) => {
                self.close_listener(id);
                true
            }
            Some(Slot::Conn(c)) => {
                c.st.closing = true;
                c.src.requeue();
                true
            }
            _ => false,
        }
    }

    /// The sockets that keep the loop alive.
    pub(crate) fn holding(&self) -> usize {
        self.live + self.holding
    }

    fn alloc(&mut self) -> u32 {
        if let Some(id) = self.free.pop() {
            return id;
        }
        self.slots.push(Slot::Free);
        u32::try_from(self.slots.len()).expect("fewer than 2^32 sockets")
    }

    fn release(&mut self, id: u32) -> Slot {
        let slot = std::mem::replace(&mut self.slots[index(id)], Slot::Free);
        self.free.push(id);
        self.live -= 1;
        slot
    }

    fn close_listener(&mut self, id: u32) {
        if matches!(self.slots.get(index(id)), Some(Slot::Listener(_))) {
            // Dropping the listener closes its socket and deregisters it.
            drop(self.release(id));
        }
    }

    /// Closes the listener of the connection `id` (`ConnCx::close_listener`) if it is still
    /// open. Its id can belong to a new listener now (ids are given again); the handler that a
    /// listener shares with its connections tells the two apart.
    fn close_listener_of(&mut self, id: u32) {
        let Some(Slot::Conn(c)) = self.slots.get(index(id)) else {
            return;
        };
        let l = c.listener;
        let own = matches!(
            self.slots.get(index(l)),
            Some(Slot::Listener(x)) if Rc::ptr_eq(&x.handler, &c.handler)
        );
        if own {
            drop(self.release(l));
        }
    }

    /// Closes the connection `id` now, drops the tasks it pushed in this POLL (`ConnCx::push`)
    /// and calls `on_close` once.
    fn close_conn(&mut self, id: u32, out: &mut Vec<Task>) {
        if !matches!(self.slots.get(index(id)), Some(Slot::Conn(_))) {
            return;
        }
        if let Slot::Conn(c) = self.release(id) {
            let Conn {
                stream, handler, ..
            } = c;
            // The socket closes (and deregisters) before the handler hears of it.
            drop(stream);
            // `out` holds the tasks of this POLL only, and a connection closes only in a pass:
            // so no task gives a turn this id after the close, when a new connection can have it.
            out.retain(|t| !matches!(t, Task::Io { handle, .. } if *handle == id));
            handler.borrow_mut().on_close(id);
        }
    }

    /// One service of the source `id` (it was on the ready list). True if it did work.
    fn serve(&mut self, id: u32, list: &Arc<ReadyList>, out: &mut Vec<Task>) -> bool {
        match self.slots.get(index(id)) {
            Some(Slot::Listener(_)) => self.accept(id, list, out),
            Some(Slot::Conn(_)) => self.serve_conn(id, out),
            Some(Slot::Sock(_)) => self.serve_sock(id, out),
            Some(Slot::Udp(_)) => self.serve_udp(id, out),
            Some(Slot::Dns(_)) => self.serve_dns(id, out),
            #[cfg(unix)]
            Some(Slot::Eye(_)) => self.serve_eye(id, out),
            _ => false,
        }
    }

    /// Accepts at most [`ACCEPT_CAP`] connections of the listener `id`.
    fn accept(&mut self, id: u32, list: &Arc<ReadyList>, out: &mut Vec<Task>) -> bool {
        let mut did = false;
        for _ in 0..ACCEPT_CAP {
            let (res, handler, nodelay) = {
                let Some(Slot::Listener(l)) = self.slots.get(index(id)) else {
                    return did;
                };
                let mut cx = Context::from_waker(&l.src.waker);
                match l.sock.poll_accept(&mut cx) {
                    // The waker is registered. (The pass has no coop budget, so the budget
                    // never makes a Pending here: reactor.rs io_wait.)
                    Poll::Pending => return did,
                    Poll::Ready(r) => (r, Rc::clone(&l.handler), l.nodelay),
                }
            };
            did = true;
            // An accept error (such as a connection reset before the accept) ends only that
            // accept. EMFILE back-off is open item O-6.
            let Ok((stream, _)) = res else { continue };
            // A failed TCP_NODELAY leaves a working connection.
            let _ = stream.set_nodelay(nodelay);
            let cid = self.alloc();
            self.slots[index(cid)] = Slot::Conn(Conn {
                stream,
                listener: id,
                handler,
                st: ConnState::default(),
                inbuf: Vec::new(),
                stale: false,
                src: Source::new(cid, list),
            });
            self.live += 1;
            self.call(cid, out, Event::Accept);
            // The first read registers the read waker of the connection.
            self.serve_conn(cid, out);
        }
        // At the cap: the next pass accepts more.
        if let Some(Slot::Listener(l)) = self.slots.get(index(id)) {
            l.src.requeue();
        }
        did
    }

    /// Calls the handler method of `event` with the [`ConnCx`] of the connection `id`; then
    /// closes the listener if the handler asked for it.
    fn call(&mut self, id: u32, out: &mut Vec<Task>, event: Event) {
        let mut close_listener = false;
        {
            let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) else {
                return;
            };
            let handler = Rc::clone(&c.handler);
            let mut h = handler.borrow_mut();
            let mut cx = ConnCx {
                id,
                listener: c.listener,
                stream: &c.stream,
                st: &mut c.st,
                out: &mut *out,
                close_listener: &mut close_listener,
            };
            match event {
                Event::Accept => h.on_accept(&mut cx),
                Event::Sent => h.on_sent(&mut cx),
                Event::Eof => h.on_eof(&mut cx),
            }
        }
        if close_listener {
            self.close_listener_of(id);
        }
    }

    /// Gives the in-buffer of the connection `id` to `on_data` while it uses bytes and the
    /// connection takes data; not the same bytes again after a call that used none (`stale`).
    /// True if it used any.
    fn deliver(&mut self, id: u32, out: &mut Vec<Task>) -> bool {
        let mut did = false;
        loop {
            let mut close_listener = false;
            let used = {
                let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) else {
                    return did;
                };
                if c.inbuf.is_empty() || c.stale || !c.st.takes_data() {
                    return did;
                }
                let handler = Rc::clone(&c.handler);
                let mut h = handler.borrow_mut();
                let mut cx = ConnCx {
                    id,
                    listener: c.listener,
                    stream: &c.stream,
                    st: &mut c.st,
                    out: &mut *out,
                    close_listener: &mut close_listener,
                };
                let used = h.on_data(&mut cx, &c.inbuf).min(c.inbuf.len());
                c.inbuf.drain(..used);
                // A pause, a write left or a close changes the state: a resume or an empty out
                // buffer gives the bytes again.
                c.stale = used == 0 && c.st.takes_data();
                used
            };
            if close_listener {
                self.close_listener_of(id);
            }
            if used == 0 {
                return did;
            }
            did = true;
        }
    }

    /// One service of the connection `id`: write, give data, read, write, end the write side,
    /// close.
    fn serve_conn(&mut self, id: u32, out: &mut Vec<Task>) -> bool {
        let mut did = self.flush(id, out);
        did |= self.deliver(id, out);
        let mut reads = 0;
        let mut eof = false;
        loop {
            let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) else {
                return did;
            };
            if c.st.eof || !c.reads() {
                break;
            }
            if reads == READ_CAP {
                // Not done: the readiness is still set, so the next pass reads on.
                c.src.requeue();
                break;
            }
            let mut cx = Context::from_waker(&c.src.waker);
            let mut buf = ReadBuf::new(self.scratch.get_mut());
            match Pin::new(&mut c.stream).poll_read(&mut cx, &mut buf) {
                // The waker is registered: no new bytes, so no on_data.
                Poll::Pending => break,
                Poll::Ready(Ok(())) if buf.filled().is_empty() => {
                    c.st.eof = true;
                    eof = true;
                    did = true;
                    break;
                }
                Poll::Ready(Ok(())) => {
                    c.inbuf.extend_from_slice(buf.filled());
                    c.stale = false;
                    reads += 1;
                    did = true;
                }
                // No new bytes: read again.
                Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::Interrupted => continue,
                Poll::Ready(Err(_)) => {
                    c.st.failed = true;
                    break;
                }
            }
            self.deliver(id, out);
        }
        if eof {
            self.call(id, out, Event::Eof);
        }
        // The writes of the handler that the socket did not take: register the write waker.
        // If that empties the out buffer, the next pass reads again.
        if self.flush(id, out) {
            did = true;
            if let Some(Slot::Conn(c)) = self.slots.get(index(id))
                && c.reads()
            {
                c.src.requeue();
            }
        }
        let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) else {
            return did;
        };
        if c.st.finish && !c.st.has_out() && !c.st.failed {
            c.st.finish = false;
            let mut cx = Context::from_waker(&c.src.waker);
            // One shutdown call in tokio: never Pending.
            if let Poll::Ready(Err(_)) = Pin::new(&mut c.stream).poll_shutdown(&mut cx) {
                c.st.failed = true;
            }
        }
        if c.st.failed || (c.st.closing && !c.st.has_out()) {
            self.close_conn(id, out);
            did = true;
        }
        did
    }

    /// Writes the out buffer of the connection `id` (see `ConnState::flush`); `on_sent` if that
    /// empties it.
    fn flush(&mut self, id: u32, out: &mut Vec<Task>) -> bool {
        let Some(Slot::Conn(c)) = self.slots.get_mut(index(id)) else {
            return false;
        };
        if !c.st.has_out() {
            return false;
        }
        let mut cx = Context::from_waker(&c.src.waker);
        let did = c.st.flush(&c.stream, &mut cx);
        if !c.st.has_out() {
            self.call(id, out, Event::Sent);
        }
        did
    }
}

impl IoSources for Net {
    fn poll_io(&mut self, cx: &mut Context<'_>, out: &mut Vec<Task>) -> bool {
        let Some(list) = self.ready.clone() else {
            return false;
        };
        let mut batch = std::mem::take(&mut self.batch);
        {
            let mut l = list.lock();
            if !l.parent.as_ref().is_some_and(|p| p.will_wake(cx.waker())) {
                l.parent = Some(cx.waker().clone());
            }
            std::mem::swap(&mut l.ids, &mut batch);
        }
        let mut did = false;
        for &id in &batch {
            // A wake from now on puts the id on the list again.
            if let Some(src) = self.slots.get(index(id)).and_then(Slot::src) {
                src.wake.queued.store(false, Ordering::Release);
            }
            did |= self.serve(id, &list, out);
        }
        batch.clear();
        self.batch = batch;
        did
    }

    fn live(&self) -> usize {
        // (a socket of `node:net` that waits for nothing has no source)
        self.holding()
    }
}
