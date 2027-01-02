//! The sockets of [`super::sock`] that lead to a child process or to the parent of this one: the streams of a child,
//! and the channel of `child_process.fork`.
//!
//! ```text
//!  ends() ─► our end ─► Net::sock_adopt(end, child)        Linux, macOS: two local sockets
//!        └─► a File for the child                          Windows: a named pipe (`given.rs`)
//!  Net::sock_join(id)        the channel: descriptors come and go with the bytes (Linux, macOS)
//!  Net::sock_give(id, bytes, socket)   the socket goes with the first byte     Net::sock_got(id) ─► what came
//!  Net::sock_gift(id, pid)   a socket of the program for the process `pid`: both have it then
//!  Net::sock_take_text(id)   the bytes of the messages that are not whole yet, with those that came now
//! ```
//!
//! On Windows the channel has frames (`frame.rs`), and a socket is a text in them.

use std::fs::File;
use std::io;
#[cfg(unix)]
use std::task::{Context, Poll};

use ep9_os::socket::Owned;
#[cfg(unix)]
use ep9_os::socket::give;

#[cfg(windows)]
use super::sock::SharedDoor;
use super::sock::{Door, Sock, SockKind, State, Stream, Wrote, no_socket};
#[cfg(unix)]
use super::sock::{Out, OutBytes};
use super::{Net, Slot, index};
use crate::loop_::Rt;

/// Our end of a connection with a child.
#[cfg(unix)]
pub(crate) type Near = Owned;
/// Our end of a connection with a child.
#[cfg(windows)]
pub(crate) type Near = super::given::GivenPipe;

/// A new connection: our end, and the one of the child. `channel`: the child is a program that reads and writes it with
/// overlapped calls (Windows).
pub(crate) fn ends(channel: bool) -> io::Result<(Near, File)> {
    #[cfg(unix)]
    {
        let _ = channel;
        let (near, far) = give::pair()?;
        Ok((near, far.into()))
    }
    #[cfg(windows)]
    {
        let (near, far) = ep9_platform::child::connection(channel)?;
        Ok((Near::new(near)?, far))
    }
}

/// What a channel has besides its stream.
#[derive(Default)]
pub(super) struct Channel {
    /// The descriptors that came, in their order.
    got: std::collections::VecDeque<Came>,
    /// The part of a message that came.
    text: Vec<u8>,
    /// True when `text` may already contain a newline after an earlier parse error.
    rescan: bool,
    #[cfg(windows)]
    frames: super::frame::Frames,
}

/// A socket on its way to another process.
#[cfg(unix)]
pub(crate) type Gift = Owned;
/// A socket on its way to another process: its text, and true for a connection.
#[cfg(windows)]
pub(crate) type Gift = (Vec<u8>, bool);

/// A socket that came over a channel.
#[cfg(unix)]
pub(crate) type Came = Owned;
#[cfg(windows)]
pub(crate) struct Came {
    fd: Owned,
    is_connection: bool,
    /// What the other process got from its bind or its listen: the listen of this one says it (libuv's
    /// `delayed_error`).
    error: i32,
}

/// What came over a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CameAs {
    Sock(SockKind),
    /// A socket of `node:dgram`.
    Udp,
}

/// What kind of socket it is that came over a channel: `None` for one that no module has.
pub(crate) fn kind_of(came: &Came) -> Option<CameAs> {
    use ep9_os::socket::give::Kind;
    #[cfg(unix)]
    let kind = give::kind_of(std::os::fd::AsFd::as_fd(came));
    #[cfg(windows)]
    let kind = ep9_os::socket::give::kind_of(std::os::windows::io::AsSocket::as_socket(&came.fd));
    match kind {
        Kind::Tcp => Some(CameAs::Sock(SockKind::Tcp)),
        Kind::Local => Some(CameAs::Sock(SockKind::Pipe)),
        Kind::Udp => Some(CameAs::Udp),
        Kind::Other => None,
    }
}

#[cfg(unix)]
impl Stream {
    /// As [`Stream::poll_read`] for a channel.
    pub(super) fn poll_receive(
        &mut self,
        cx: &mut Context<'_>,
        to: &mut [u8],
        channel: &mut Channel,
    ) -> Poll<io::Result<usize>> {
        use std::os::fd::AsFd as _;
        let Stream::Unix(s) = self else {
            return self.poll_read(cx, to);
        };
        let mut got = Vec::new();
        loop {
            std::task::ready!(s.poll_read_ready(cx))?;
            let r = s.try_io(tokio::io::Interest::READABLE, || {
                give::receive(s.as_fd(), to, &mut got)
            });
            match r {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                r => {
                    channel.got.extend(got);
                    return Poll::Ready(r);
                }
            }
        }
    }

    /// As [`Stream::poll_write`]; the descriptor `fd` goes with the first byte.
    pub(super) fn poll_give(
        &mut self,
        cx: &mut Context<'_>,
        bytes: &[u8],
        fd: &Owned,
    ) -> Poll<io::Result<usize>> {
        use std::os::fd::AsFd as _;
        let Stream::Unix(s) = self else {
            return Poll::Ready(Err(io::ErrorKind::Unsupported.into()));
        };
        loop {
            std::task::ready!(s.poll_write_ready(cx))?;
            let r = s.try_io(tokio::io::Interest::WRITABLE, || {
                give::send(s.as_fd(), bytes, Some(fd.as_fd()))
            });
            match r {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                r => return Poll::Ready(r),
            }
        }
    }
}

impl Net {
    /// A new socket that has `end`. `child`: the handle of the child whose stream it is (0: none).
    pub(crate) fn sock_adopt(&mut self, end: Near, child: u32) -> u32 {
        #[cfg(unix)]
        let state = State::Made(end);
        #[cfg(windows)]
        let state = State::Stream(Stream::Given(end));
        let id = self.put_sock(SockKind::Pipe, state);
        if let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) {
            s.child = child;
        }
        id
    }

    /// The handle of the child whose stream the socket `id` is.
    pub(crate) fn sock_child(&self, id: u32) -> Option<u32> {
        self.sock_ref(id)
            .map(|s| s.child)
            .filter(|child| *child != 0)
    }

    /// Has the child one stream or more that is open here?
    pub(crate) fn has_streams_of(&self, child: u32) -> bool {
        let is_open = |s: &Sock| s.child == child && !matches!(s.state, State::Closed);
        self.slots
            .iter()
            .any(|slot| matches!(slot, Slot::Sock(s) if is_open(s)))
    }

    /// Windows: waits briefly for reading pipes of an ended child that already have bytes or EOF ready in
    /// the OS pipe, and pushes `Task::Net` ahead of `Task::End`.
    #[cfg(windows)]
    pub(crate) fn catch_up_child(&self, child: u32, out: &mut Vec<crate::loop_::Task>) {
        for (i, slot) in self.slots.iter().enumerate() {
            let Slot::Sock(s) = slot else { continue };
            if s.child != child || !s.reading {
                continue;
            }
            let State::Stream(Stream::Given(g)) = &s.state else {
                continue;
            };
            if g.catch_up() {
                let id = (i + 1) as u32;
                if !out
                    .iter()
                    .any(|t| matches!(t, crate::loop_::Task::Net(n) if *n == id))
                {
                    out.push(crate::loop_::Task::Net(id));
                }
            }
        }
    }

    /// A child gets the socket `id` as one of its streams, and then it can block. So it is at the reactor before.
    #[cfg(unix)]
    pub(crate) fn sock_lend(&mut self, id: u32, rt: &Rt) -> io::Result<()> {
        Net::as_stream(self.sock(id)?, rt)
    }

    /// The socket `id` is a channel: descriptors come over it.
    pub(crate) fn sock_join(&mut self, id: u32) {
        if let Ok(s) = self.sock(id) {
            s.channel = Some(Box::default());
        }
    }

    /// The bytes of the channel `id` that are no whole message yet, and behind them the `count` bytes of the last
    /// read. The number: where those begin.
    pub(crate) fn sock_take_text(&mut self, id: u32, count: usize) -> (Vec<u8>, usize) {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return Default::default();
        };
        let Some(channel) = &mut s.channel else {
            return Default::default();
        };
        let new = self.scratch.get().get(..count).unwrap_or_default();
        let mut text = std::mem::take(&mut channel.text);
        let from = if std::mem::take(&mut channel.rescan) {
            0
        } else {
            text.len()
        };
        #[cfg(unix)]
        text.extend_from_slice(new);
        #[cfg(windows)]
        {
            let got = &mut channel.got;
            let open = |text: &[u8], error, is_connection| {
                let fd = ep9_os::socket::give::open(text);
                got.extend(fd.map(|fd| Came {
                    fd,
                    is_connection,
                    error,
                }));
            };
            // (bytes that are no frames: nobody can read on, and the other side hears of it at its next write)
            if channel.frames.take(new, &mut text, open).is_err() {
                s.reading = false;
            }
        }
        (text, from)
    }

    /// The rest of the bytes of [`Net::sock_take_text`]. `rescan`: true when parsing stopped on an error
    /// and unparsed bytes remain (the next read must scan from offset 0).
    pub(crate) fn sock_keep_text(&mut self, id: u32, text: Vec<u8>, rescan: bool) {
        if let Ok(s) = self.sock(id)
            && let Some(channel) = &mut s.channel
        {
            channel.rescan = rescan && !text.is_empty();
            channel.text = text;
        }
    }

    /// The oldest descriptor that came over the channel `id`, and nobody took yet.
    pub(crate) fn sock_got(&mut self, id: u32) -> Option<Came> {
        self.sock(id).ok()?.channel.as_mut()?.got.pop_front()
    }

    /// As [`Net::sock_write`] for the message `bytes` on a channel: the socket `give` goes with it.
    #[cfg(windows)]
    pub(crate) fn sock_give(
        &mut self,
        id: u32,
        bytes: Vec<u8>,
        give: Option<Gift>,
        rt: Option<&Rt>,
    ) -> Wrote {
        let socket = give.as_ref().map(|(text, is)| (text.as_slice(), *is));
        let bytes = super::frame::of(&bytes, socket);
        self.sock_send(id, bytes.into(), super::sock::More::No, rt)
    }

    /// As [`Net::sock_write`] for the message `bytes` on a channel: the socket `give` goes with its first byte.
    #[cfg(unix)]
    pub(crate) fn sock_give(
        &mut self,
        id: u32,
        bytes: Vec<u8>,
        give: Option<Gift>,
        rt: Option<&Rt>,
    ) -> Wrote {
        use std::os::fd::AsFd as _;
        let Some(fd) = give else {
            return self.sock_send(id, bytes.into(), super::sock::More::No, rt);
        };
        let first = self.sock(id).and_then(|s| {
            if let Some(rt) = rt {
                Net::as_stream(s, rt)?;
            }
            let State::Stream(Stream::Unix(stream)) = &s.state else {
                return Err(no_socket());
            };
            s.written += bytes.len() as u64;
            if !s.out.is_empty() {
                return Ok(0);
            }
            match give::send(stream.as_fd(), &bytes, Some(fd.as_fd())) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
                r => r,
            }
        });
        let n = match first {
            Ok(n) if n == bytes.len() => return Wrote::All,
            Ok(n) => n,
            Err(e) => return Wrote::Failed(e),
        };
        self.push_out(
            id,
            Out {
                bytes: OutBytes::Own(bytes),
                at: n,
                more: super::sock::More::No,
                is_raw: false,
                give: (n == 0).then_some(fd),
            },
        )
    }

    /// The socket `id` for another process: a copy of its descriptor.
    #[cfg(unix)]
    pub(crate) fn sock_gift(&mut self, id: u32, _pid: u32) -> io::Result<Gift> {
        use std::os::fd::AsFd as _;
        let s = self.sock_ref(id).ok_or_else(no_socket)?;
        let fd = match &s.state {
            State::Door(Door::Tcp(l)) => l.as_fd(),
            State::Door(Door::Unix(l)) => l.as_fd(),
            _ => s.os().ok_or_else(no_socket)?,
        };
        fd.try_clone_to_owned()
    }

    /// The TCP socket `id` for the process `pid`: the text with which that process opens it too. Windows lets only the
    /// process that made a socket listen, so a server listens here before it goes (libuv: `uv__tcp_xfer_export`).
    #[cfg(windows)]
    pub(crate) fn sock_gift(&mut self, id: u32, pid: u32) -> io::Result<Gift> {
        use std::os::windows::io::AsSocket as _;
        let needs_shared = matches!(
            self.sock_ref(id).map(|s| &s.state),
            Some(State::Door(Door::Tcp(_)))
        );
        if needs_shared {
            let s = self.sock(id)?;
            if let State::Door(Door::Tcp(l)) = std::mem::replace(&mut s.state, State::Fresh) {
                let fd = Owned::from(l.into_std()?);
                s.state = State::Door(Door::SharedTcp(SharedDoor::new(fd)?));
                self.look_at(id);
            }
        }
        let s = self.sock_ref(id).ok_or_else(no_socket)?;
        let socket = match &s.state {
            State::Door(Door::SharedTcp(l)) => l.socket(),
            State::Door(Door::Tcp(l)) => l.as_socket(),
            _ => s.os().ok_or_else(no_socket)?,
        };
        let is_connection = matches!(s.state, State::Stream(_)) || s.came == Some(false);
        let error = match (&s.late_error, &s.state) {
            (Some(e), _) => e.raw_os_error(),
            (None, State::Made(_)) if !is_connection && s.came.is_none() => {
                let listens = ep9_os::socket::listen(socket, i32::MAX);
                listens.err().and_then(|e| e.raw_os_error())
            }
            _ => None,
        };
        let mut text = ep9_os::socket::give::describe(socket, pid)?;
        text.extend(error.unwrap_or(0).to_le_bytes());
        Ok((text, is_connection))
    }

    /// A new socket of the kind `kind` that came from another process.
    #[cfg(unix)]
    pub(crate) fn sock_taken(&mut self, kind: SockKind, came: Came) -> u32 {
        self.put_sock(kind, State::Made(came))
    }

    /// A new socket of the kind `kind` that came from another process.
    #[cfg(windows)]
    pub(crate) fn sock_taken(&mut self, kind: SockKind, came: Came) -> u32 {
        let id = self.put_sock(kind, State::Made(came.fd));
        if let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) {
            s.came = Some(!came.is_connection);
            s.late_error = (came.error != 0).then(|| io::Error::from_raw_os_error(came.error));
        }
        id
    }

    /// Windows: the channel to the parent, whose end came as the handle `end`. The reactor must have its runtime.
    #[cfg(windows)]
    pub(crate) fn sock_parent(
        &mut self,
        id: u32,
        end: std::os::windows::io::OwnedHandle,
    ) -> io::Result<()> {
        let s = self.sock(id)?;
        s.state = State::Stream(Stream::Given(super::given::GivenPipe::new(end)?));
        Ok(())
    }
}
