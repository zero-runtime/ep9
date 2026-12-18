//! HTTP/1.1 on the sockets of `net/` (R40 W4-4, sections 3.1 and 3.4): one `ep9_http::Conn` per
//! connection, the request slot of each connection, and the limits and timers of each server.
//! Rust only: no `ep9_vm` type (rt-guards.mjs NET); `src/serve.rs` is the JS side.
//!
//! ```text
//!  POLL (HttpHandler)                                a turn (serve.rs)
//!  on_accept   a slot with a new Conn
//!  on_data     Http::feed ─► Conn::feed, Conn::next
//!    More      wait for more bytes
//!    Ready     head and whole body are in the buffer
//!              ─► pause, push Task::Io(id, seq) ────► begin(id, seq): the request runs (once)
//!    Refused   the refusal bytes, a FIN; what comes   view, header: read the request
//!              then is dropped                        answered(id): the answer is written
//!  on_sent     the out buffer is empty again: the     after_answer(id): release the request
//!              timer starts; push Task::Io for a        Ready(seq)  a pipelined request is complete
//!              request that waited for it               Resume      read again
//!  on_close    the slot is free, its seq goes up        Refused     as in POLL, also behind the
//!                                                                   last answer
//!                                                     sending(id): the socket did not take all bytes
//!                                                     sweep(now, age): the timers
//! ```
//!
//! - A connection has at most 1 request in flight, so the request slot is a part of the
//!   connection slot (F2): a request allocates nothing. An accept allocates (the `Conn`).
//! - The next pipelined request runs only when the bytes before it left (R40 3.4): a client that
//!   does not read gets no more handlers. No timer runs while bytes are on their way.
//! - A connection is not closed at once behind a refusal or its last answer: a close with bytes
//!   that nobody read is a reset, which can take the end of them from the client (RFC 9112 9.6).
//! - `seq` goes up at each answer and at each close. A request is named by (connection id,
//!   `seq`): a late answer, or a read of a request that is gone, finds another `seq` (the net
//!   ids are given again).
//! - `Http` is shared by the handlers (POLL) and `serve.rs` (turns). POLL and turns never
//!   overlap, so the 2 borrows never meet.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use ep9_http::{Conn, Event, Head, Limits, Method, Phase, Span, reject_bytes, timeout_bytes};

use super::{ByteHandler, ConnCx};

/// Both parts of a request name (the connection id and `seq`) are below this: the JS token holds
/// them in one Number with no loss (2 x 26 bits).
pub(crate) const FIELD: u32 = 1 << 26;

/// The interim answer to `Expect: 100-continue` (`ep9_http::write_continue`).
const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

/// A refused connection, and one behind its last answer, closes when no byte came for this long, or
/// when the header timeout passed since then.
const DROP_IDLE: Duration = Duration::from_secs(2);
/// The most bytes that are read and dropped then.
const DROP_MAX: usize = 16 << 20;

/// The settings of one server.
#[derive(Clone, Debug)]
pub(crate) struct ServerOptions {
    /// The host of the URL of a request with no `Host` (HTTP/1.0); an IPv6 address has its
    /// brackets.
    pub(crate) host: String,
    pub(crate) limits: Limits,
    /// From the first byte of a head to the complete request.
    pub(crate) header_timeout: Duration,
    /// A connection with no byte of a next request.
    pub(crate) idle_timeout: Duration,
}

struct Server {
    opts: ServerOptions,
    /// The net id of its listener (0 until [`Http::listening`]).
    listener: u32,
    /// Its open connections.
    conns: usize,
    /// `stop()` was called: no new connection, and each answer closes its connection.
    stopping: bool,
}

/// Where the request of a connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Its bytes are not complete.
    Reading,
    /// Complete: its task is on the way.
    Ready,
    /// The fetch handler has it.
    Running,
    /// Its answer is written; its bytes are still here.
    Answered,
    /// A refusal or the last answer is written, at `at`: the input is dropped, `left` more bytes of
    /// it.
    Refused { at: Instant, left: usize },
}

struct Open {
    conn: Conn,
    server: u32,
    /// The start of the timer that runs: the idle timer (`Phase::Idle`), the header timer, or
    /// [`DROP_IDLE`] of a refused connection.
    since: Instant,
    /// Bytes of an answer are still in the out buffer of `net/`: no timer runs, and a complete
    /// request waits for `on_sent`.
    sending: bool,
    head: Option<Head>,
    body: Span,
    stage: Stage,
    /// The answer said `Connection: close`.
    last: bool,
    /// `net/` was told to close this connection.
    closing: bool,
}

/// What the bytes of a connection give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    More,
    Ready,
    Refused,
    Close,
}

impl Open {
    /// Reads the events of the `Conn` from `ev` on, until it waits or a request is complete.
    /// `write` gets the interim answer and the refusal bytes.
    fn step(&mut self, mut ev: Event, write: &mut dyn FnMut(&[u8])) -> Step {
        loop {
            match ev {
                Event::NeedMore => return Step::More,
                Event::Head(h) => {
                    self.head = Some(h);
                    self.body = Span::default();
                    if h.expect_continue {
                        write(CONTINUE);
                    }
                }
                Event::Body(span) => self.body = span,
                Event::Busy => {
                    self.stage = Stage::Ready;
                    return Step::Ready;
                }
                Event::Reject(r) => {
                    write(reject_bytes(r));
                    return Step::Refused;
                }
                Event::Close => return Step::Close,
            }
            ev = self.conn.next();
        }
    }

    /// Its refusal or its last answer is written: from now on its input is dropped.
    fn refuse(&mut self, now: Instant) {
        self.since = now;
        self.stage = Stage::Refused {
            at: now,
            left: DROP_MAX,
        };
    }
}

#[derive(Default)]
struct Slot {
    /// The number of the request of this slot (below [`FIELD`]). It is kept when the connection
    /// closes: the next connection with this id goes on from it.
    seq: u32,
    open: Option<Open>,
}

impl Slot {
    fn bump(&mut self) {
        self.seq = (self.seq + 1) % FIELD;
    }
}

/// The result of [`Http::feed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fed {
    More,
    /// The request `seq` is complete: no more reads until its answer.
    Ready(u32),
    /// The refusal is written: end the write side and read on ([`Http::feed`] drops the bytes).
    Refused,
    Close,
}

/// What a connection does after an answer ([`Http::after_answer`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// The next pipelined request (`seq`) is complete. If the bytes before it did not leave yet
    /// ([`Http::sending`]), `on_sent` pushes its task.
    Ready(u32),
    /// Read again.
    Resume,
    /// The last bytes of the connection: the answer said `Connection: close` or the server stops, or
    /// the next request is refused and the refusal is in the bytes. End the write side and read on.
    Refused,
}

/// A request that runs, for the dispatch.
pub(crate) struct View<'a> {
    pub(crate) server: u32,
    pub(crate) method: Method,
    /// The method token (for [`Method::Other`]).
    pub(crate) method_text: &'a [u8],
    pub(crate) target: &'a [u8],
    /// The `Host` value; the host of the server if the request has none (HTTP/1.0) or an empty
    /// one.
    pub(crate) host: &'a [u8],
    pub(crate) body: &'a [u8],
}

/// What the writer of an answer must know of its request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Asked {
    /// A HEAD request: no body bytes.
    pub(crate) head_only: bool,
    /// The connection can stay open after the answer.
    pub(crate) keep_alive: bool,
}

fn index(id: u32) -> usize {
    usize::try_from(id).map_or(usize::MAX, |i| i.wrapping_sub(1))
}

/// The servers of a runtime and their connections.
#[derive(Default)]
pub(crate) struct Http {
    /// By server id. A server leaves when it is stopped and its last connection closed; then
    /// its id is given again.
    servers: Vec<Option<Server>>,
    /// By connection id - 1 (the net ids: `net/mod.rs`).
    conns: Vec<Slot>,
    /// The ids of the servers that left since the last [`Http::take_gone`].
    gone: Vec<u32>,
}

impl Http {
    // ---- servers ------------------------------------------------------------------------------

    /// Adds a server; gives its id.
    pub(crate) fn add_server(&mut self, opts: ServerOptions) -> u32 {
        let server = Some(Server {
            opts,
            listener: 0,
            conns: 0,
            stopping: false,
        });
        let at = match self.servers.iter().position(Option::is_none) {
            Some(at) => at,
            None => {
                self.servers.push(None);
                self.servers.len() - 1
            }
        };
        if let Some(s) = self.servers.get_mut(at) {
            *s = server;
        }
        u32::try_from(at).unwrap_or(u32::MAX)
    }

    /// The server `sid` listens: its listener has the net id `listener`.
    pub(crate) fn listening(&mut self, sid: u32, listener: u32) {
        if let Some(Some(server)) = self.servers.get_mut(sid as usize) {
            server.listener = listener;
        }
    }

    /// Stops the server `sid`: no new connection. `close` gets its listener and each connection
    /// with no request. The request that runs, or the one that is half read, gets its answer with
    /// `Connection: close` (the header timer ends one that does not come); a request behind it gets
    /// no answer. An answer that was made before this call does not have that line, and its
    /// connection closes too. A second call does nothing.
    pub(crate) fn stop_server(&mut self, sid: u32, close: &mut dyn FnMut(u32)) {
        let Some(Some(server)) = self.servers.get_mut(sid as usize) else {
            return;
        };
        if server.stopping {
            return;
        }
        server.stopping = true;
        if server.listener != 0 {
            close(server.listener);
        }
        for (i, slot) in self.conns.iter_mut().enumerate() {
            if let Some(open) = &mut slot.open
                && open.server == sid
                && open.stage == Stage::Reading
                && open.conn.phase() == Phase::Idle
                && !open.closing
            {
                open.closing = true;
                close(u32::try_from(i + 1).unwrap_or(u32::MAX));
            }
        }
        self.drop_if_done(sid);
    }

    fn drop_if_done(&mut self, sid: u32) {
        if let Some(s) = self.servers.get_mut(sid as usize)
            && s.as_ref().is_some_and(|s| s.stopping && s.conns == 0)
        {
            *s = None;
            if !self.gone.contains(&sid) {
                self.gone.push(sid);
            }
        }
    }

    /// The ids of the servers that left since the last call and that no new server has.
    pub(crate) fn take_gone(&mut self) -> Vec<u32> {
        let mut gone = std::mem::take(&mut self.gone);
        gone.retain(|&sid| matches!(self.servers.get(sid as usize), Some(None)));
        gone
    }

    /// The smaller timeout of all servers; `None` when there is no server.
    pub(crate) fn least_timeout(&self) -> Option<Duration> {
        self.servers
            .iter()
            .flatten()
            .map(|s| s.opts.header_timeout.min(s.opts.idle_timeout))
            .min()
    }

    // ---- connections (POLL) -------------------------------------------------------------------

    fn open_mut(&mut self, id: u32) -> Option<&mut Open> {
        self.conns.get_mut(index(id))?.open.as_mut()
    }

    /// A new connection `id` of the server `sid`. False: close it (the server stops, or the id
    /// does not fit a token).
    pub(crate) fn accept(&mut self, id: u32, sid: u32, now: Instant) -> bool {
        if id == 0 || id >= FIELD {
            return false;
        }
        let Some(Some(server)) = self.servers.get_mut(sid as usize) else {
            return false;
        };
        if server.stopping {
            return false;
        }
        server.conns += 1;
        let conn = Conn::new(server.opts.limits);
        if self.conns.len() <= index(id) {
            self.conns.resize_with(index(id) + 1, Slot::default);
        }
        if let Some(slot) = self.conns.get_mut(index(id)) {
            slot.open = Some(Open {
                conn,
                server: sid,
                since: now,
                sending: false,
                head: None,
                body: Span::default(),
                stage: Stage::Reading,
                last: false,
                closing: false,
            });
        }
        true
    }

    /// New bytes of the connection `id`: the `Conn` takes all of them; a refused connection drops
    /// them. `now` is read only when a request starts and is not complete, or is refused.
    pub(crate) fn feed(
        &mut self,
        id: u32,
        input: &[u8],
        now: impl FnOnce() -> Instant,
        write: &mut dyn FnMut(&[u8]),
    ) -> Fed {
        let Some(slot) = self.conns.get_mut(index(id)) else {
            return Fed::Close;
        };
        let seq = slot.seq;
        let Some(open) = &mut slot.open else {
            return Fed::Close;
        };
        if let Stage::Refused { left, .. } = &mut open.stage {
            *left = left.saturating_sub(input.len());
            open.since = now();
            open.closing = *left == 0;
            return if open.closing { Fed::Close } else { Fed::More };
        }
        let idle = open.conn.phase() == Phase::Idle;
        let ev = open.conn.feed(input);
        match open.step(ev, write) {
            Step::More => {
                if idle && open.conn.phase() != Phase::Idle {
                    open.since = now();
                }
                Fed::More
            }
            Step::Ready => Fed::Ready(seq),
            Step::Refused => {
                open.refuse(now());
                Fed::Refused
            }
            Step::Close => {
                open.closing = true;
                Fed::Close
            }
        }
    }

    /// The socket of the connection `id` did not take all bytes of its answers: until
    /// [`Http::sent`] no timer runs and no request starts.
    pub(crate) fn sending(&mut self, id: u32) {
        if let Some(open) = self.open_mut(id) {
            open.sending = true;
        }
    }

    /// All bytes of the connection `id` left: its timer starts now. Gives the complete request
    /// that waited for this.
    pub(crate) fn sent(&mut self, id: u32, now: Instant) -> Option<u32> {
        let slot = self.conns.get_mut(index(id))?;
        let open = slot.open.as_mut()?;
        if !std::mem::take(&mut open.sending) {
            return None;
        }
        open.since = now;
        match open.stage {
            Stage::Ready => Some(slot.seq),
            Stage::Refused { .. } => {
                open.refuse(now);
                None
            }
            _ => None,
        }
    }

    /// The connection `id` closed.
    pub(crate) fn closed(&mut self, id: u32) {
        let Some(slot) = self.conns.get_mut(index(id)) else {
            return;
        };
        let Some(open) = slot.open.take() else {
            return;
        };
        slot.bump();
        if let Some(Some(s)) = self.servers.get_mut(open.server as usize) {
            s.conns = s.conns.saturating_sub(1);
        }
        self.drop_if_done(open.server);
    }

    // ---- requests (turns) ---------------------------------------------------------------------

    /// The connection of the request (`id`, `seq`), if it is still that request.
    fn request(&self, id: u32, seq: u32) -> Option<&Open> {
        let slot = self.conns.get(index(id))?;
        if slot.seq != seq {
            return None;
        }
        slot.open.as_ref()
    }

    /// True if the request (`id`, `seq`) is complete and has not started yet.
    pub(crate) fn is_ready(&self, id: u32, seq: u32) -> bool {
        self.request(id, seq)
            .is_some_and(|o| o.stage == Stage::Ready)
    }

    /// Starts the request (`id`, `seq`): true once, when it is complete and did not run yet.
    pub(crate) fn begin(&mut self, id: u32, seq: u32) -> bool {
        let ready = self
            .request(id, seq)
            .is_some_and(|o| o.stage == Stage::Ready);
        if ready && let Some(open) = self.open_mut(id) {
            open.stage = Stage::Running;
        }
        ready
    }

    /// The request of the connection `id` that [`Http::begin`] started.
    pub(crate) fn view(&self, id: u32, seq: u32) -> Option<View<'_>> {
        let open = self.request(id, seq)?;
        let head = open.head.as_ref()?;
        if open.stage != Stage::Running {
            return None;
        }
        let named = (0..head.header_count)
            .filter_map(|i| open.conn.header(i))
            .find(|(name, _)| name.eq_ignore_ascii_case(b"host"))
            .map(|(_, value)| value)
            .filter(|value| !value.is_empty());
        let host = match named {
            Some(h) => h,
            None => {
                let server = self.servers.get(open.server as usize)?.as_ref()?;
                server.opts.host.as_bytes()
            }
        };
        Some(View {
            server: open.server,
            method: head.method,
            method_text: open.conn.bytes(head.method_span),
            target: open.conn.bytes(head.target),
            host,
            body: open.conn.bytes(open.body),
        })
    }

    /// Header line `i` of the request (`id`, `seq`): `Err` if that request is gone (its answer
    /// was sent, or its connection closed), `Ok(None)` past the last line.
    #[allow(
        clippy::type_complexity,
        reason = "the (name, value) pair of ep9_http::Conn::header"
    )]
    pub(crate) fn header(
        &self,
        id: u32,
        seq: u32,
        i: usize,
    ) -> Result<Option<(&[u8], &[u8])>, Gone> {
        match self.request(id, seq) {
            Some(o) if matches!(o.stage, Stage::Running | Stage::Answered) => Ok(o.conn.header(i)),
            _ => Err(Gone),
        }
    }

    /// The facts for the answer of the request (`id`, `seq`); `None` if it waits for no answer.
    pub(crate) fn asked(&self, id: u32, seq: u32) -> Option<Asked> {
        let open = self.request(id, seq)?;
        let head = open.head.as_ref()?;
        if open.stage != Stage::Running {
            return None;
        }
        let stopping = self
            .servers
            .get(open.server as usize)
            .and_then(Option::as_ref)
            .is_none_or(|s| s.stopping);
        Some(Asked {
            head_only: head.method == Method::Head,
            keep_alive: head.keep_alive && !stopping,
        })
    }

    /// The answer of the request that runs on the connection `id` is written; `last`: it said
    /// `Connection: close`.
    pub(crate) fn answered(&mut self, id: u32, last: bool) {
        if let Some(open) = self.open_mut(id)
            && open.stage == Stage::Running
        {
            open.stage = Stage::Answered;
            open.last = last;
        }
    }

    /// After [`Http::answered`]: drops the bytes of the request and reads on in the bytes that
    /// came with it. `out` gets an interim answer or the refusal of the next request. `None` if
    /// the request of `id` has no answer yet.
    pub(crate) fn after_answer(
        &mut self,
        id: u32,
        now: Instant,
        out: &mut Vec<u8>,
    ) -> Option<Next> {
        let slot = self.conns.get_mut(index(id))?;
        let open = slot.open.as_mut()?;
        if open.stage != Stage::Answered {
            return None;
        }
        open.conn.release();
        open.stage = Stage::Reading;
        open.head = None;
        let stopping = self
            .servers
            .get(open.server as usize)
            .and_then(Option::as_ref)
            .is_none_or(|s| s.stopping);
        let step = if open.last || stopping {
            Step::Close
        } else {
            let ev = open.conn.next();
            open.step(ev, &mut |b| out.extend_from_slice(b))
        };
        let next = match step {
            Step::More => {
                open.since = now;
                Next::Resume
            }
            Step::Ready => Next::Ready(0),
            Step::Refused | Step::Close => {
                open.refuse(now);
                Next::Refused
            }
        };
        slot.bump();
        Some(match next {
            Next::Ready(_) => Next::Ready(slot.seq),
            n => n,
        })
    }

    /// Advances any connection idle/refusal timer stamped at `from` up to `to`.
    ///
    /// Called after a synchronous request batch that took noticeably longer than `from` so
    /// connections answered in that batch still receive their full idle/drop timeout after
    /// answering.
    pub(crate) fn advance_since(&mut self, from: Instant, to: Instant) {
        if to <= from {
            return;
        }
        for slot in &mut self.conns {
            let Some(open) = &mut slot.open else {
                continue;
            };
            if open.since == from {
                open.since = to;
            }
            if let Stage::Refused { at, .. } = &mut open.stage
                && *at == from
            {
                *at = to;
            }
        }
    }

    /// The timers at the time `now`, `age` after the last look at the sockets (`Loop::io_age`): a
    /// time is over if it was over at that look, as bytes that came later are not read yet. `end`
    /// gets each connection whose time is over: with the 408 bytes for a request that did not come
    /// in time (a refusal: write them, end the write side, read on), with none for an idle or a
    /// refused connection (close it).
    pub(crate) fn sweep(
        &mut self,
        now: Instant,
        age: Duration,
        end: &mut dyn FnMut(u32, &'static [u8]),
    ) {
        let seen = now.checked_sub(age).unwrap_or(now);
        for (i, slot) in self.conns.iter_mut().enumerate() {
            let Some(open) = &mut slot.open else {
                continue;
            };
            if open.closing || open.sending {
                continue;
            }
            let Some(Some(server)) = self.servers.get(open.server as usize) else {
                continue;
            };
            let over = |since: Instant, limit| seen.saturating_duration_since(since) >= limit;
            let header = server.opts.header_timeout;
            let id = u32::try_from(i + 1).unwrap_or(u32::MAX);
            match open.stage {
                Stage::Reading if open.conn.phase() != Phase::Idle => {
                    if over(open.since, header) {
                        open.refuse(now);
                        end(id, timeout_bytes());
                    }
                }
                Stage::Reading => open.closing = over(open.since, server.opts.idle_timeout),
                Stage::Refused { at, .. } => {
                    open.closing = over(open.since, DROP_IDLE) || over(at, header);
                }
                Stage::Ready | Stage::Running | Stage::Answered => {}
            }
            if open.closing {
                end(id, b"");
            }
        }
    }
}

/// The request is gone: its answer was sent, or its connection closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Gone;

/// The [`ByteHandler`] of one server: HTTP bytes to requests.
pub(crate) struct HttpHandler {
    http: Rc<RefCell<Http>>,
    server: u32,
}

impl HttpHandler {
    pub(crate) fn new(http: Rc<RefCell<Http>>, server: u32) -> HttpHandler {
        HttpHandler { http, server }
    }
}

impl ByteHandler for HttpHandler {
    fn on_accept(&mut self, cx: &mut ConnCx<'_>) {
        let ok = self
            .http
            .borrow_mut()
            .accept(cx.id(), self.server, Instant::now());
        if !ok {
            cx.close();
        }
    }

    fn on_data(&mut self, cx: &mut ConnCx<'_>, input: &[u8]) -> usize {
        let id = cx.id();
        let fed = self
            .http
            .borrow_mut()
            .feed(id, input, Instant::now, &mut |b| cx.write(b));
        match fed {
            Fed::More => {}
            Fed::Ready(seq) => {
                cx.pause();
                cx.push(seq);
            }
            Fed::Refused => cx.finish(),
            Fed::Close => cx.close(),
        }
        input.len()
    }

    fn on_sent(&mut self, cx: &mut ConnCx<'_>) {
        if let Some(seq) = self.http.borrow_mut().sent(cx.id(), Instant::now()) {
            cx.push(seq);
        }
    }

    fn on_close(&mut self, id: u32) {
        self.http.borrow_mut().closed(id);
    }
}
