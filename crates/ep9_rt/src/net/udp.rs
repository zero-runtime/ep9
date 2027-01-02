//! The sockets of `node:dgram`. Rust only: the JS side (`node/dgram/`) knows a socket by its id, and gives and
//! gets datagrams.
//!
//! ```text
//!  fresh ─► bind (or the first connect, send, read, join: to any address) ─► made ─► at the reactor
//!                                                                                    (the first read or wait)
//!  a send       goes to the system in the call; only what the system has no room for waits here
//!  POLL pass    a socket that tokio woke: is it ready for what it waits for? ─► Task::Udp(id)
//!  the turn     `Net::udp_next`: one datagram at a time, at most READS; then the sends that waited
//!  close        the descriptor closes in the call; the sends that wait fail, and the id is free, after
//!               Task::NetClosed, in the CLOSE phase
//! ```
//!
//! What keeps the loop alive: a socket that reads, if it has a reference, and each send that waits (libuv).
//! The order of the steps and the errors are those of libuv 1.52.1 (`src/unix/udp.c`, `src/uv-common.c`).

use std::collections::VecDeque;
use std::io::{self, IoSlice};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket as StdUdp};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::Context;

use ep9_os::socket::Borrowed;
use ep9_os::socket::udp::{self as os, BindFlags, Hops};
use tokio::io::Interest;
use tokio::net::UdpSocket;

use super::room::Room;
use super::sock::{invalid, no_socket};
use super::{Net, SCRATCH, Slot, Source, index};
use crate::loop_::{Rt, Task};

/// The most datagrams of one socket in one turn of POLL (libuv: 32).
const READS: u32 = 32;

/// Something that happened to a socket: [`Net::udp_next`].
#[derive(Debug)]
pub(crate) enum UdpEvent {
    /// A datagram with so many bytes: [`Net::udp_bytes`] has them until the next call of this table.
    Message(usize, SocketAddr),
    /// The read failed.
    Failed(io::Error),
    /// The oldest send that waited is out, or it failed.
    Sent(io::Result<()>),
}

/// The share of one [`Task::Udp`].
#[derive(Default)]
pub(crate) struct UdpPass {
    reads: u32,
    /// Nothing is there to read any more, or a read failed.
    read_all: bool,
}

/// A group to join or to leave.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Group {
    V4 {
        group: Ipv4Addr,
        via: Ipv4Addr,
        source: Option<Ipv4Addr>,
    },
    V6 {
        group: Ipv6Addr,
        /// The number of the interface.
        via: u32,
        source: Option<Ipv6Addr>,
    },
}

enum State {
    /// No descriptor yet.
    Fresh,
    /// It is not at the reactor.
    Made(StdUdp),
    Open(Inbox),
    /// It is closed; the callback of the close did not run yet.
    Closed,
}

/// A socket at the reactor, and its wait for an error.
///
/// Nobody listens at the peer of a connected socket: Linux says so with EPOLLERR and no EPOLLIN, and tokio wakes
/// who waits for a datagram only for the second one. (libuv reads after the first one, too.)
pub(super) struct Inbox {
    /// It goes before the socket: it holds it.
    error: Option<Pin<Box<dyn Future<Output = ()>>>>,
    pub(super) sock: Rc<UdpSocket>,
}

impl Inbox {
    /// `s` at the reactor that the caller is in.
    pub(super) fn new(s: StdUdp) -> io::Result<Inbox> {
        Ok(Inbox {
            error: None,
            sock: Rc::new(UdpSocket::from_std(s)?),
        })
    }

    /// Is there something for [`Inbox::receive`]? Else the waker of `cx` is woken when there is. Only a `connected`
    /// socket can have an error.
    pub(super) fn poll_ready(&mut self, cx: &mut Context<'_>, connected: bool) -> bool {
        let reads = self.sock.poll_recv_ready(cx).is_ready();
        if !cfg!(target_os = "linux") || !connected {
            return reads;
        }
        let sock = &self.sock;
        let error = self.error.get_or_insert_with(|| {
            let sock = Rc::clone(sock);
            Box::pin(async move { drop(sock.ready(Interest::ERROR).await) })
        });
        let fails = error.as_mut().poll(cx).is_ready();
        if fails {
            self.error = None;
        }
        reads || fails
    }

    /// The next datagram or error: [`os::receive`]. `WouldBlock`: [`Inbox::poll_ready`] says when to come back.
    pub(super) fn receive(&self, to: &mut [u8]) -> io::Result<(usize, Option<SocketAddr>)> {
        let mut take = || os::receive(as_os(&*self.sock), to);
        match self.sock.try_io(Interest::READABLE, &mut take) {
            Err(e) if cfg!(target_os = "linux") && e.kind() == io::ErrorKind::WouldBlock => {
                self.sock.try_io(Interest::ERROR, take)
            }
            r => r,
        }
    }
}

/// A send that waits.
struct Out {
    bytes: Vec<u8>,
    to: Option<SocketAddr>,
}

/// A socket of `node:dgram`.
pub(super) struct Udp {
    state: State,
    pub(super) src: Source,
    v6: bool,
    connected: bool,
    reading: bool,
    /// The program sees it as a reason to go on.
    pub(super) refed: bool,
    /// It counts in [`Net::holding`].
    counted: bool,
    out: VecDeque<Out>,
    /// The sends that are over, with their sizes, and the program did not hear of it yet.
    done: VecDeque<(usize, io::Result<()>)>,
    /// The bytes in `out` and `done`.
    waiting: usize,
}

/// The socket `s` for a call of `ep9_os`.
#[cfg(unix)]
pub(super) fn as_os(s: &impl std::os::fd::AsFd) -> Borrowed<'_> {
    s.as_fd()
}

/// The socket `s` for a call of `ep9_os`.
#[cfg(windows)]
pub(super) fn as_os(s: &impl std::os::windows::io::AsSocket) -> Borrowed<'_> {
    s.as_socket()
}

/// The error of the system with the number that this system has for it.
fn number(linux: i32, macos: i32, windows: i32) -> io::Error {
    io::Error::from_raw_os_error(match () {
        () if cfg!(windows) => windows,
        () if cfg!(target_os = "macos") => macos,
        () => linux,
    })
}

/// The system has no room for a datagram now.
fn is_full(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::WouldBlock || os::no_room(e)
}

impl Udp {
    fn os(&self) -> Option<Borrowed<'_>> {
        match &self.state {
            State::Made(s) => Some(as_os(s)),
            State::Open(s) => Some(as_os(&*s.sock)),
            _ => None,
        }
    }

    fn fd(&self) -> io::Result<Borrowed<'_>> {
        self.os().ok_or_else(no_socket)
    }

    fn holds(&self) -> bool {
        match self.state {
            State::Closed => false,
            _ => self.reading && self.refed || !self.out.is_empty() || !self.done.is_empty(),
        }
    }

    /// Binds it to any address, if it is not bound yet.
    fn bind_any(&mut self, v6: bool, reuse_addr: bool) -> io::Result<()> {
        if !matches!(self.state, State::Fresh) {
            return Ok(());
        }
        let any: IpAddr = match v6 {
            true => Ipv6Addr::UNSPECIFIED.into(),
            false => Ipv4Addr::UNSPECIFIED.into(),
        };
        let flags = BindFlags {
            reuse_addr,
            ..BindFlags::default()
        };
        self.bind(&(any, 0).into(), flags)
    }

    fn bind(&mut self, addr: &SocketAddr, flags: BindFlags) -> io::Result<()> {
        if matches!(self.state, State::Fresh) {
            self.state = State::Made(os::udp(addr.is_ipv6())?.into());
        }
        os::bind(self.fd()?, addr, flags)?;
        self.v6 = addr.is_ipv6();
        Ok(())
    }

    /// Puts it at the reactor `rt`.
    fn open(&mut self, rt: &Rt) -> io::Result<()> {
        if !matches!(self.state, State::Made(_)) {
            return Ok(());
        }
        if let State::Made(s) = std::mem::replace(&mut self.state, State::Fresh) {
            let _in = rt.enter();
            self.state = State::Open(Inbox::new(s)?);
        }
        Ok(())
    }

    /// Is it ready for something that it waits for? Else its source is woken when it is.
    fn poll_ready(&mut self) -> bool {
        let State::Open(s) = &mut self.state else {
            return false;
        };
        let mut cx = Context::from_waker(&self.src.waker);
        // (both: each one that is not ready has its source set)
        let reads = self.reading && s.poll_ready(&mut cx, self.connected);
        let writes = !self.out.is_empty() && s.sock.poll_send_ready(&mut cx).is_ready();
        reads || writes || !self.done.is_empty()
    }

    /// Sends what waits, as far as the system has room for it.
    fn flush(&mut self) {
        let State::Open(s) = &self.state else {
            return;
        };
        while let Some(o) = self.out.front() {
            let parts = [IoSlice::new(&o.bytes)];
            let r = s.sock.try_io(Interest::WRITABLE, || {
                os::send(as_os(&*s.sock), &parts, o.to.as_ref())
            });
            if let Err(e) = &r {
                if os::no_room(e) {
                    self.src.requeue();
                    return;
                }
                if is_full(e) {
                    let mut cx = Context::from_waker(&self.src.waker);
                    if s.sock.poll_send_ready(&mut cx).is_ready() {
                        self.src.requeue();
                    }
                    return;
                }
            }
            self.done.push_back((o.bytes.len(), r));
            self.out.pop_front();
        }
    }

    /// The next datagram. `None`: there is none, and its source is woken when one comes.
    fn read(&mut self, scratch: &mut [u8], pass: &mut UdpPass) -> Option<UdpEvent> {
        let State::Open(s) = &mut self.state else {
            return None;
        };
        loop {
            match s.receive(scratch) {
                Ok((n, Some(from))) => {
                    pass.reads += 1;
                    return Some(UdpEvent::Message(n, from));
                }
                // (an address of no family that we know)
                Ok((_, None)) => {}
                Err(e) if os::is_echo(&e) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    pass.read_all = true;
                    let mut cx = Context::from_waker(&self.src.waker);
                    if s.poll_ready(&mut cx, self.connected) {
                        self.src.requeue();
                    }
                    return None;
                }
                Err(e) => {
                    // (the next POLL reads on)
                    pass.read_all = true;
                    self.src.requeue();
                    return Some(UdpEvent::Failed(e));
                }
            }
        }
    }
}

impl Net {
    fn udp(&mut self, id: u32) -> io::Result<&mut Udp> {
        match self.slots.get_mut(index(id)) {
            Some(Slot::Udp(s)) if !matches!(s.state, State::Closed) => Ok(s),
            _ => Err(no_socket()),
        }
    }

    fn udp_ref(&self, id: u32) -> Option<&Udp> {
        match self.slots.get(index(id)) {
            Some(Slot::Udp(s)) => Some(s),
            _ => None,
        }
    }

    fn udp_recount(&mut self, id: u32) {
        let Some(Slot::Udp(s)) = self.slots.get_mut(index(id)) else {
            return;
        };
        let holds = s.holds();
        if holds != s.counted {
            s.counted = holds;
            match holds {
                true => self.holding += 1,
                false => self.holding -= 1,
            }
        }
    }

    /// A new socket with no descriptor: its id.
    pub(crate) fn udp_new(&mut self) -> u32 {
        let list = Arc::clone(self.ready.get_or_insert_with(Arc::default));
        let id = self.alloc();
        if let Some(slot) = self.slots.get_mut(index(id)) {
            *slot = Slot::Udp(Box::new(Udp {
                state: State::Fresh,
                src: Source::new(id, &list),
                v6: false,
                connected: false,
                reading: false,
                refed: true,
                counted: false,
                out: VecDeque::new(),
                done: VecDeque::new(),
                waiting: 0,
            }));
        }
        id
    }

    /// `uv_udp_bind`.
    pub(crate) fn udp_bind(
        &mut self,
        id: u32,
        addr: &SocketAddr,
        flags: BindFlags,
    ) -> io::Result<()> {
        self.udp(id)?.bind(addr, flags)
    }

    /// `uv_udp_open`: the socket `id` gets the descriptor `fd` of the program.
    #[cfg(unix)]
    pub(crate) fn udp_open(&mut self, id: u32, fd: i32) -> io::Result<()> {
        if !matches!(self.udp(id)?.state, State::Fresh) {
            // (EBUSY)
            return Err(io::Error::from_raw_os_error(16));
        }
        // (`uv__fd_exists`: two sockets with one descriptor would both close it)
        if fd >= 0 {
            let ids = 1..=u32::try_from(self.slots.len()).unwrap_or(u32::MAX);
            for other_id in ids {
                if self.sock_fd(other_id) == fd {
                    // (EEXIST)
                    return Err(io::Error::from_raw_os_error(17));
                }
                if self.udp_fd(other_id) == fd {
                    // libuv knows only the descriptors that its loop watches, and a bound socket is none of them.
                    // The descriptor moves, so it is closed one time.
                    let other = self.udp(other_id)?;
                    if !matches!(other.state, State::Made(_))
                        || other.reading
                        || !other.out.is_empty()
                        || !other.done.is_empty()
                    {
                        // (EEXIST)
                        return Err(io::Error::from_raw_os_error(17));
                    }
                    let State::Made(s) = std::mem::replace(&mut other.state, State::Fresh) else {
                        return Err(io::Error::from_raw_os_error(17));
                    };
                    let (v6, connected) = (other.v6, other.connected);
                    other.connected = false;
                    let s_new = self.udp(id)?;
                    s_new.state = State::Made(s);
                    (s_new.v6, s_new.connected) = (v6, connected);
                    return Ok(());
                }
            }
        }
        let made: StdUdp = os::adopt(fd)?.into();
        let s = self.udp(id)?;
        s.v6 = made.local_addr().is_ok_and(|a| a.is_ipv6());
        s.connected = made.peer_addr().is_ok();
        s.state = State::Made(made);
        Ok(())
    }

    /// The socket `id` for another process: a copy of its descriptor.
    #[cfg(unix)]
    pub(crate) fn udp_gift(&self, id: u32, _pid: u32) -> io::Result<super::child::Gift> {
        let fd = self.udp_ref(id).ok_or_else(no_socket)?.fd()?;
        fd.try_clone_to_owned()
    }

    /// libuv sends only TCP over a pipe of Windows.
    #[cfg(windows)]
    pub(crate) fn udp_gift(&self, _id: u32, _pid: u32) -> io::Result<super::child::Gift> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// The new socket `id` gets the descriptor that came from another process.
    #[cfg(unix)]
    pub(crate) fn udp_take(&mut self, id: u32, came: super::child::Came) {
        if let Ok(s) = self.udp(id) {
            let made: StdUdp = came.into();
            s.v6 = made.local_addr().is_ok_and(|a| a.is_ipv6());
            s.connected = made.peer_addr().is_ok();
            s.state = State::Made(made);
        }
    }

    /// (none comes: see [`Net::udp_gift`])
    #[cfg(windows)]
    pub(crate) fn udp_take(&mut self, _id: u32, _came: super::child::Came) {}

    /// `uv_udp_connect`.
    pub(crate) fn udp_connect(&mut self, id: u32, addr: &SocketAddr) -> io::Result<()> {
        let s = self.udp(id)?;
        if s.connected {
            // (EISCONN)
            return Err(number(106, 56, 10056));
        }
        s.bind_any(addr.is_ipv6(), false)?;
        os::connect(s.fd()?, addr)?;
        s.connected = true;
        // (one that reads waits for errors from now on)
        s.src.requeue();
        Ok(())
    }

    /// `uv_udp_connect` with no address.
    pub(crate) fn udp_disconnect(&mut self, id: u32) -> io::Result<()> {
        let s = self.udp(id)?;
        if !s.connected {
            return Err(io::ErrorKind::NotConnected.into());
        }
        os::disconnect(s.fd()?)?;
        s.connected = false;
        Ok(())
    }

    /// Sends one datagram, the bytes of `parts`, to `to` or to the peer. False: it waits, and a
    /// [`UdpEvent::Sent`] comes ([`Net::udp_wait`]).
    pub(crate) fn udp_send(
        &mut self,
        id: u32,
        parts: &[IoSlice<'_>],
        to: Option<&SocketAddr>,
    ) -> io::Result<bool> {
        let s = self.udp(id)?;
        match to {
            // (EISCONN, EDESTADDRREQ)
            Some(_) if s.connected => return Err(number(106, 56, 10056)),
            None if !s.connected => return Err(number(89, 39, 10039)),
            Some(to) => s.bind_any(to.is_ipv6(), false)?,
            None => {}
        }
        if s.out.is_empty() && s.done.is_empty() {
            match os::send(s.fd()?, parts, to) {
                Ok(()) => return Ok(true),
                Err(e) if is_full(&e) => {}
                Err(e) => return Err(e),
            }
        }
        let bytes: Vec<u8> = parts.iter().flat_map(|part| part.iter()).copied().collect();
        s.waiting += bytes.len();
        s.out.push_back(Out {
            bytes,
            to: to.copied(),
        });
        self.udp_recount(id);
        Ok(false)
    }

    /// The reactor `rt` tells when the system has room for what waits at the socket `id`.
    pub(crate) fn udp_wait(&mut self, id: u32, rt: &Rt) -> io::Result<()> {
        let s = self.udp(id)?;
        s.open(rt)?;
        s.src.requeue();
        Ok(())
    }

    /// `uv_udp_recv_start`; a socket that reads already goes on.
    pub(crate) fn udp_read_start(&mut self, id: u32, rt: &Rt) -> io::Result<()> {
        if self.scratch.is_empty() {
            self.scratch = Room::zeroed(SCRATCH);
        }
        let s = self.udp(id)?;
        s.bind_any(false, false)?;
        s.open(rt)?;
        s.reading = true;
        s.src.requeue();
        self.udp_recount(id);
        Ok(())
    }

    /// `uv_udp_recv_stop`.
    pub(crate) fn udp_read_stop(&mut self, id: u32) {
        if let Ok(s) = self.udp(id) {
            s.reading = false;
            self.udp_recount(id);
        }
    }

    /// The address of the socket `id` on this machine.
    pub(crate) fn udp_local(&self, id: u32) -> io::Result<SocketAddr> {
        match self.udp_ref(id).map(|s| &s.state) {
            Some(State::Made(s)) => s.local_addr(),
            Some(State::Open(s)) => s.sock.local_addr(),
            _ => Err(no_socket()),
        }
    }

    /// The address that the socket `id` is connected to.
    pub(crate) fn udp_peer(&self, id: u32) -> io::Result<SocketAddr> {
        match self.udp_ref(id).map(|s| &s.state) {
            Some(State::Made(s)) => s.peer_addr(),
            Some(State::Open(s)) => s.sock.peer_addr(),
            _ => Err(no_socket()),
        }
    }

    /// `uv_udp_set_membership`, `uv_udp_set_source_membership`.
    pub(crate) fn udp_group(&mut self, id: u32, how: Group, join: bool) -> io::Result<()> {
        let s = self.udp(id)?;
        let v6 = matches!(how, Group::V6 { .. });
        // (libuv looks only there before the system says it)
        if cfg!(windows) && s.v6 != v6 && !matches!(s.state, State::Fresh) {
            return Err(invalid());
        }
        s.bind_any(v6, true)?;
        let fd = s.fd()?;
        match how {
            Group::V4 { group, via, source } => os::join4(fd, group, via, source, join),
            Group::V6 { group, via, source } => os::join6(fd, group, via, source, join),
        }
    }

    /// `uv_udp_set_multicast_interface`; of an IPv6 address only the number of the interface counts.
    pub(crate) fn udp_interface(&mut self, id: u32, via: (IpAddr, u32)) -> io::Result<()> {
        let fd = self.udp(id)?.fd()?;
        match via {
            (IpAddr::V4(a), _) => os::set_interface4(fd, a),
            (IpAddr::V6(_), scope) => os::set_interface6(fd, scope),
        }
    }

    /// `uv_udp_set_ttl`, `uv_udp_set_multicast_ttl`, `uv_udp_set_multicast_loop`.
    pub(crate) fn udp_hops(&mut self, id: u32, what: Hops, value: i32) -> io::Result<()> {
        let s = self.udp(id)?;
        match s.os() {
            Some(fd) => os::set_hops(fd, s.v6, what, value),
            // (a wrong number comes before the missing socket)
            None if what == Hops::Ttl && !(1..=255).contains(&value) => Err(invalid()),
            None => Err(no_socket()),
        }
    }

    /// `uv_udp_set_broadcast`.
    pub(crate) fn udp_broadcast(&mut self, id: u32, on: bool) -> io::Result<()> {
        os::set_broadcast(self.udp(id)?.fd()?, on)
    }

    /// `uv_recv_buffer_size`, `uv_send_buffer_size`: 0 asks for the size, another number sets it.
    pub(crate) fn udp_buffer(&mut self, id: u32, receives: bool, size: i32) -> io::Result<i32> {
        let s = self.udp(id)?;
        // (libuv tests nothing here, so the system names the error: ENOTSOCK on Windows)
        let fd = s.os().ok_or_else(|| number(9, 9, 10038))?;
        match size {
            0 => os::buffer_size(fd, receives),
            _ => os::set_buffer_size(fd, receives, size).map(|()| 0),
        }
    }

    /// The bytes and the number of the sends that wait.
    pub(crate) fn udp_queue(&self, id: u32) -> (usize, usize) {
        self.udp_ref(id)
            .map_or((0, 0), |s| (s.waiting, s.out.len() + s.done.len()))
    }

    /// The descriptor of the socket `id`: -1 for none, and on Windows.
    pub(crate) fn udp_fd(&self, id: u32) -> i32 {
        #[cfg(unix)]
        if let Some(s) = self.udp_ref(id) {
            use std::os::fd::AsRawFd as _;
            return s.os().map_or(-1, |fd| fd.as_raw_fd());
        }
        let _ = id;
        -1
    }

    /// `uv_ref` and `uv_unref`.
    pub(crate) fn udp_set_ref(&mut self, id: u32, refed: bool) {
        if let Ok(s) = self.udp(id) {
            s.refed = refed;
            self.udp_recount(id);
        }
    }

    /// `uv_has_ref`: false for a closed one.
    pub(crate) fn udp_has_ref(&self, id: u32) -> bool {
        self.udp_ref(id)
            .is_some_and(|s| s.refed && !matches!(s.state, State::Closed))
    }

    /// The open sockets with a reference.
    pub(crate) fn udp_refed(&self) -> Vec<u32> {
        // (an id is its place + 1)
        let slots = (1..).zip(&self.slots);
        let refed = slots.filter(|(_, slot)| matches!(slot, Slot::Udp(s) if s.refed));
        refed.map(|(id, _)| id).collect()
    }

    /// The bytes of the last [`UdpEvent::Message`].
    pub(crate) fn udp_bytes(&self, n: usize) -> &[u8] {
        self.scratch.get().get(..n).unwrap_or_default()
    }

    /// The sends of each open socket that wait, for `process.getActiveResourcesInfo`, and if it has a reference.
    pub(super) fn udp_names(s: &Udp, requests: &mut Vec<&str>, handles: &mut Vec<&str>) {
        let sends = s.out.len() + s.done.len();
        requests.extend(std::iter::repeat_n("SendWrap", sends));
        if s.refed {
            handles.push("UDPWrap");
        }
    }

    /// The pass came to the socket `id`: does it have something for a turn?
    pub(super) fn serve_udp(&mut self, id: u32, out: &mut Vec<Task>) -> bool {
        let ready = match self.slots.get_mut(index(id)) {
            Some(Slot::Udp(s)) => s.poll_ready(),
            _ => false,
        };
        if ready {
            out.push(Task::Udp(id));
        }
        ready
    }

    /// The next event of the socket `id` in the turn of POLL with the share `pass`. After `None` its source is
    /// woken when there is more.
    pub(crate) fn udp_next(&mut self, id: u32, pass: &mut UdpPass) -> Option<UdpEvent> {
        let Some(Slot::Udp(s)) = self.slots.get_mut(index(id)) else {
            return None;
        };
        if matches!(s.state, State::Closed) {
            return None;
        }
        if s.reading && !pass.read_all {
            if pass.reads < READS {
                if let Some(event) = s.read(self.scratch.get_mut(), pass) {
                    return Some(event);
                }
            } else {
                pass.read_all = true;
                s.src.requeue();
            }
        }
        if s.done.is_empty() {
            s.flush();
        }
        let sent = s.take_sent();
        self.udp_recount(id);
        sent.map(UdpEvent::Sent)
    }

    /// Closes the descriptor of the socket `id` now. Its id is in use until [`Net::udp_forget`].
    pub(crate) fn udp_close(&mut self, id: u32) {
        if let Ok(s) = self.udp(id) {
            s.state = State::Closed;
            s.reading = false;
            for o in std::mem::take(&mut s.out) {
                // (ECANCELED)
                let gone = number(125, 89, 995);
                s.done.push_back((o.bytes.len(), Err(gone)));
            }
            self.udp_recount(id);
        }
    }

    /// The end of the next send of the closed socket `id`.
    pub(crate) fn udp_cancelled(&mut self, id: u32) -> Option<io::Result<()>> {
        match self.slots.get_mut(index(id)) {
            Some(Slot::Udp(s)) => s.take_sent(),
            _ => None,
        }
    }

    /// Is `id` a socket of `node:dgram`?
    pub(crate) fn is_udp(&self, id: u32) -> bool {
        self.udp_ref(id).is_some()
    }

    /// The end of a closed socket: its id is free.
    pub(crate) fn udp_forget(&mut self, id: u32) {
        if self
            .udp_ref(id)
            .is_some_and(|s| matches!(s.state, State::Closed))
        {
            if let Some(slot) = self.slots.get_mut(index(id)) {
                *slot = Slot::Free;
            }
            self.free.push(id);
        }
    }
}

impl Udp {
    fn take_sent(&mut self) -> Option<io::Result<()>> {
        let (len, r) = self.done.pop_front()?;
        self.waiting = self.waiting.saturating_sub(len);
        Some(r)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::IoSlice;
    use std::rc::Rc;

    use super::*;
    use crate::loop_::{Loop, RunMode, Stop, Turn, TurnHost};
    use crate::net::sock::SockKind;
    use crate::net::tests::{Guard, guard, lo, new_loop};

    struct UdpHost {
        lp: Rc<Loop>,
        guard: Guard,
        got: Vec<Vec<u8>>,
        close_on_msg: Vec<u32>,
    }

    impl TurnHost for UdpHost {
        fn run_task(&mut self, task: Task) -> Turn {
            match task {
                Task::Udp(id) => {
                    let mut pass = UdpPass::default();
                    while let Some(ev) = self.lp.socks(|n| n.udp_next(id, &mut pass)) {
                        if let UdpEvent::Message(size, _) = ev {
                            let bytes = self.lp.socks(|n| n.udp_bytes(size).to_vec());
                            self.got.push(bytes);
                            for cid in self.close_on_msg.drain(..) {
                                self.lp.udp_close(cid);
                            }
                        }
                    }
                }
                Task::NetClosed(id) => {
                    self.lp.socks(|n| {
                        if n.is_udp(id) {
                            n.udp_forget(id);
                        } else {
                            n.sock_forget(id);
                        }
                    });
                }
                other => panic!("unexpected task {other:?}"),
            }
            Turn::Continue
        }

        fn terminated(&mut self) -> bool {
            self.guard.fired()
        }
    }

    #[test]
    fn udp_open_eexist_preserves_open_socket() {
        let lp = new_loop();
        let s1 = lp.socks(|n| n.udp_new());
        lp.socks(|n| n.udp_bind(s1, &lo(), BindFlags::default()))
            .unwrap();
        lp.socks_at(|n, rt| n.udp_read_start(s1, rt)).unwrap();

        let fd1 = lp.socks(|n| n.udp_fd(s1));
        assert!(fd1 >= 0);
        let addr1 = lp.socks(|n| n.udp_local(s1)).unwrap();
        assert_eq!(lp.socks(|n| n.holding()), 1);

        let s2 = lp.socks(|n| n.udp_new());
        let err = lp.socks(|n| n.udp_open(s2, fd1)).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(17));

        // The live socket's OS fd, bound address, and loop hold must stay intact.
        assert_eq!(lp.socks(|n| n.udp_fd(s1)), fd1);
        assert_eq!(lp.socks(|n| n.udp_local(s1)).unwrap(), addr1);
        assert_eq!(lp.socks(|n| n.holding()), 1);

        // Sending a datagram to s1 must still be received, and closing all handles must exit cleanly.
        let s3 = lp.socks(|n| n.udp_new());
        assert!(
            lp.udp_send(s3, &[IoSlice::new(b"ping")], Some(&addr1))
                .unwrap()
        );
        let mut h = UdpHost {
            lp: Rc::clone(&lp),
            guard: guard(&lp, "udp_open_eexist_preserves_open_socket"),
            got: Vec::new(),
            close_on_msg: vec![s1, s2, s3],
        };
        let stop = lp.run(&mut h, RunMode::Default);
        assert!(matches!(stop, Stop::Done), "{stop:?}");
        assert_eq!(h.got, vec![b"ping".to_vec()]);
    }

    #[test]
    fn udp_open_moves_made_socket_and_rejects_tcp_fd() {
        let lp = new_loop();
        let s1 = lp.socks(|n| n.udp_new());
        lp.socks(|n| n.udp_bind(s1, &lo(), BindFlags::default()))
            .unwrap();
        let fd1 = lp.socks(|n| n.udp_fd(s1));
        let addr1 = lp.socks(|n| n.udp_local(s1)).unwrap();

        let s2 = lp.socks(|n| n.udp_new());
        lp.socks(|n| n.udp_open(s2, fd1)).unwrap();
        assert_eq!(lp.socks(|n| n.udp_fd(s1)), -1);
        assert_eq!(lp.socks(|n| n.udp_fd(s2)), fd1);
        assert_eq!(lp.socks(|n| n.udp_local(s2)).unwrap(), addr1);

        let tcp = lp.sock_new(SockKind::Tcp);
        lp.socks(|n| n.sock_bind(tcp, &lo(), ep9_os::socket::BindFlags::default()))
            .unwrap();
        lp.socks_at(|n, rt| n.sock_listen(tcp, 16, rt)).unwrap();
        let tcp_fd = lp.socks(|n| n.sock_fd(tcp));
        let tcp_addr = lp.socks(|n| n.sock_local(tcp)).unwrap();

        let s3 = lp.socks(|n| n.udp_new());
        let err = lp.socks(|n| n.udp_open(s3, tcp_fd)).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(17));
        assert_eq!(lp.socks(|n| n.sock_fd(tcp)), tcp_fd);
        assert_eq!(lp.socks(|n| n.sock_local(tcp)).unwrap(), tcp_addr);

        lp.udp_close(s1);
        lp.udp_close(s2);
        lp.udp_close(s3);
        lp.sock_close(tcp);
        let mut h = UdpHost {
            lp: Rc::clone(&lp),
            guard: guard(&lp, "udp_open_moves_made_socket_and_rejects_tcp_fd"),
            got: Vec::new(),
            close_on_msg: Vec::new(),
        };
        let stop = lp.run(&mut h, RunMode::Default);
        assert!(matches!(stop, Stop::Done), "{stop:?}");
    }
}
