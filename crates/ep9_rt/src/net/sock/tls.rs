//! A TLS connection in the place of a socket of `node:net`. Rust only: no JS, no `ep9_vm` type.
//!
//! ```text
//!  the system ─► input: [ rest of the last read | new bytes ] ─► TlsEngine::feed ─► plain ─► SockEvent::Read(n)
//!                                                                          └──► events ─► SockEvent::Tls(..)
//!  a write ─► TlsEngine::seal ─► wire ─► the system in the same call; what it does not take waits in `wire`
//!                 └─ before the end of the handshake the plain bytes wait in `Sock::out`
//!  the end ─► `out` ─► close_notify ─► `wire` ─► FIN
//! ```
//!
//! | Rule | |
//! |---|---|
//! | Order | `plain` and `events` are one queue: an event has the count of the plain bytes before it |
//! | What is opened is told | Also after the program stopped the reads (as `TLSWrap::ClearOut` of node) |
//! | Buffers | The connections of a loop share them ([`Pool`]): one that waits has none |
//! | No descriptor | [`Net::sock_program`]: the program moves the records ([`SockEvent::Wire`], [`Net::sock_feed`]) |

use std::cell::Cell;
use std::collections::VecDeque;
use std::io::{self, IoSlice};
use std::ops::ControlFlow;
use std::rc::Rc;
use std::task::{Context, Poll};

use ep9_tls::{ClientOpts, Event, Sealed, Sink, TlsEngine};

use super::{
    More, Net, OutBytes, Pass, SCRATCH, Slot, Sock, SockEvent, SockKind, State, index, invalid,
    no_socket,
};

/// The most plain bytes that are packed before the system gets them: 8 records.
const BATCH: usize = 8 << 14;
/// Records of a write with more parts wait for the next one up to this size.
const CORK: usize = 1 << 14;
/// The largest [`SockEvent::Read`].
const CHUNK: usize = 1 << 16;
/// The most bytes behind a ClientHello that are read before the program has answered it. A good client sends none.
const WAITING: usize = 1 << 16;
/// The largest buffer that a [`Pool`] keeps.
const KEEP: usize = 1 << 19;

/// The buffers of the connections of one loop.
#[derive(Default)]
pub(in crate::net) struct Pool {
    input: Cell<Vec<u8>>,
    plain: Cell<Vec<u8>>,
    sealed: Cell<Sealed>,
}

/// What the program sets for a connection, before its handshake or in the middle of it.
pub(crate) struct Setup {
    pub(crate) context: Rc<ep9_tls::Context>,
    /// The context for the name of the client, and the one of `setKeyCert`.
    pub(crate) chosen: Option<Rc<ep9_tls::Context>>,
    pub(crate) asks_cert: bool,
    pub(crate) needs_cert: bool,
    /// The name that a client sends.
    pub(crate) name: String,
    /// The protocols of ALPN.
    pub(crate) protocols: Option<Vec<Vec<u8>>>,
    /// The token of a session of a client.
    pub(crate) session: Option<Vec<u8>>,
    pub(crate) wants_ocsp: bool,
    pub(crate) wants_keylog: bool,
    pub(crate) wants_sessions: bool,
    /// `SNICallback`, or a listener of 'OCSPRequest'.
    pub(crate) has_cert_step: bool,
    /// The answers of the program of a server: the OCSP answer, and the session of 'resumeSession'.
    pub(crate) ocsp: Option<Vec<u8>>,
    pub(crate) loaded: Option<Vec<u8>>,
    /// The check of the certificates of the peer, and the chain that it found.
    pub(crate) checked: Option<(ep9_tls::pki::Verdict, Vec<ep9_tls::pki::Cert>)>,
}

impl Setup {
    pub(crate) fn new(context: Rc<ep9_tls::Context>) -> Setup {
        Setup {
            context,
            chosen: None,
            asks_cert: false,
            needs_cert: false,
            name: String::new(),
            protocols: None,
            session: None,
            wants_ocsp: false,
            wants_keylog: false,
            wants_sessions: false,
            has_cert_step: false,
            ocsp: None,
            loaded: None,
            checked: None,
        }
    }
}

/// The ClientHello of a client that has none yet.
pub(crate) fn start_client(engine: &mut TlsEngine, s: &mut Setup, sink: &mut Sink<'_>) {
    if engine.is_started() || engine.is_server() {
        return;
    }
    let opts = ClientOpts {
        name: &s.name,
        protocols: s.protocols.clone().unwrap_or_default(),
        session: s.session.as_deref(),
        wants_ocsp: s.wants_ocsp,
        wants_keylog: s.wants_keylog,
    };
    engine.start(&s.context, opts, sink);
}

/// The engine of a socket, and what waits on its way.
pub(super) struct Tls {
    engine: TlsEngine,
    setup: Setup,
    pool: Rc<Pool>,
    /// Opened bytes; the program had the first `at` of them, and the last [`SockEvent::Read`] is `last`.
    plain: Vec<u8>,
    at: usize,
    last: usize,
    events: VecDeque<(usize, Event)>,
    /// Records for the peer; the first `wire_at` bytes are out.
    wire: Sealed,
    wire_at: usize,
    /// The program moves the records of the last [`SockEvent::Wire`].
    is_moving: bool,
    /// The write of now comes from the socket below (STARTTLS): it goes out as it is.
    pub(super) is_raw_call: bool,
    /// The records wait: for the writes of the socket below, for the program that keeps a new session, or for the
    /// program that checks the server.
    is_held: bool,
    /// A write went out since the last event of the connection.
    is_quick: bool,
    /// `close_notify` is packed.
    is_ended: bool,
    /// The program let the engine go (`destroySSL`).
    pub(super) is_off: bool,
    /// The program knows of the end of the peer.
    is_over: bool,
    /// The stream of the program has ended, or failed with this error.
    end: Option<io::Result<()>>,
    /// The plain bytes that the program got and gave.
    read: u64,
    written: u64,
}

fn broken() -> io::Error {
    // (EPROTO: node's answer to a write on a connection that failed)
    io::Error::from_raw_os_error(if cfg!(target_os = "macos") {
        100
    } else if cfg!(windows) {
        10043
    } else {
        71
    })
}

impl Tls {
    fn new(engine: TlsEngine, setup: Setup, pool: Rc<Pool>, is_held: bool) -> Tls {
        Tls {
            engine,
            setup,
            pool,
            plain: Vec::new(),
            at: 0,
            last: 0,
            events: VecDeque::new(),
            wire: Sealed::default(),
            wire_at: 0,
            is_moving: false,
            is_raw_call: false,
            is_held,
            is_quick: false,
            is_ended: false,
            is_off: false,
            is_over: false,
            end: None,
            read: 0,
            written: 0,
        }
    }

    /// Do records wait for the system (or for the program that moves them)?
    pub(super) fn has_wire(&self) -> bool {
        self.wire_at < self.wire.filled().len() || self.is_moving
    }

    /// Are there records that can go now?
    pub(super) fn has_records(&self) -> bool {
        self.has_wire() && !self.is_moving && !self.is_held
    }

    /// Can plain bytes be packed? (On a dead connection each write fails.)
    pub(super) fn takes(&self) -> bool {
        self.engine.is_open() || self.engine.is_dead()
    }

    /// Is it in the middle of its handshake?
    pub(super) fn is_shaking(&self) -> bool {
        self.engine.is_started() && !self.engine.is_open() && !self.engine.is_dead()
    }

    /// The end of a server waits for its handshake (the program said it in a callback of it). That of a client does
    /// not: its FIN comes behind the ClientHello, as in node.
    pub(super) fn holds_end(&self) -> bool {
        self.engine.is_server() && self.is_shaking() && !self.is_over
    }

    /// Does the system keep the bytes of the peer for now? A server that waits for its program (`SNICallback`) takes
    /// only [`WAITING`] of them.
    fn is_full(&self) -> bool {
        self.engine.holds() && self.engine.rest().len() >= WAITING
    }

    /// Is something opened that the program did not get?
    pub(super) fn has_news(&self) -> bool {
        !self.events.is_empty() || self.at < self.plain.len() || self.end.is_some()
    }

    /// The bytes of the last [`SockEvent::Read`].
    pub(super) fn last(&self, n: usize) -> &[u8] {
        let from = self.last;
        self.plain.get(from..from + n).unwrap_or_default()
    }

    /// The opened bytes that come before the next event.
    fn ready(&self) -> usize {
        let end = self.events.front().map_or(self.plain.len(), |e| e.0);
        end.saturating_sub(self.at)
    }

    /// Opened bytes for a buffer of the program.
    pub(super) fn take_into(&mut self, to: &mut [u8]) -> usize {
        let n = self.ready().min(to.len());
        if let (Some(to), Some(from)) = (to.get_mut(..n), self.plain.get(self.at..self.at + n)) {
            to.copy_from_slice(from);
        }
        self.at += n;
        self.read += n as u64;
        n
    }

    /// The next of what is opened. `direct`: the program has a buffer of its own.
    fn next(&mut self, direct: bool, reading: &mut bool) -> Option<SockEvent> {
        loop {
            let n = self.ready().min(CHUNK);
            if n > 0 {
                if direct {
                    return Some(SockEvent::Readable);
                }
                self.last = self.at;
                self.at += n;
                self.read += n as u64;
                return Some(SockEvent::Read(n));
            }
            match self.events.pop_front() {
                Some((_, Event::Closed)) if self.is_over => {}
                Some((_, Event::Cut)) => {}
                Some((_, Event::Closed)) => {
                    self.is_over = true;
                    *reading = false;
                    return Some(SockEvent::Eof);
                }
                Some((_, event)) => return Some(SockEvent::Tls(Box::new(Some(event)))),
                None => break,
            }
        }
        if self.plain.capacity() > 0 {
            let mut plain = std::mem::take(&mut self.plain);
            (self.at, self.last) = (0, 0);
            if plain.capacity() <= KEEP {
                plain.clear();
                self.pool.plain.set(plain);
            }
        }
        match self.end.take()? {
            _ if self.is_over => None,
            Ok(()) => {
                (self.is_over, *reading) = (true, false);
                Some(SockEvent::Eof)
            }
            Err(e) => {
                (self.is_over, *reading) = (true, false);
                Some(SockEvent::ReadFailed(e))
            }
        }
    }

    /// Does `event` require holding outbound records until the program handles it?
    fn holds_for(&self, event: &Event) -> bool {
        match event {
            Event::Store(..) => true,
            Event::Secure => !self.engine.is_server() || self.setup.asks_cert,
            _ => false,
        }
    }

    /// Runs `f` with the engine and the place for what comes out of it.
    fn with<R>(&mut self, f: impl FnOnce(&mut TlsEngine, &mut Setup, &mut Sink<'_>) -> R) -> R {
        if self.plain.capacity() == 0 {
            self.plain = self.pool.plain.take();
        }
        self.take_sealed();
        let mut sink = Sink {
            plain: &mut self.plain,
            out: &mut self.wire,
            events: &mut self.events,
        };
        let r = f(&mut self.engine, &mut self.setup, &mut sink);
        // (the peer can use a session at once: the program of the server has it before. And the last records of a
        // client — or of a server that checks client certificates — wait for the program too: an untrusted peer
        // gets no certificate, no session ticket and no end of the handshake)
        let holds_secure = !self.engine.is_server() || self.setup.asks_cert;
        self.is_held |= self.events.iter().any(|e| match e.1 {
            Event::Store(..) => true,
            Event::Secure => holds_secure,
            _ => false,
        });
        r
    }

    fn take_sealed(&mut self) {
        if self.wire.is_empty() {
            self.wire = self.pool.sealed.take();
        }
    }

    /// `n` more bytes of `wire` are out.
    fn sent(&mut self, n: usize) {
        self.wire_at += n;
        if self.wire_at >= self.wire.filled().len() {
            self.drop_wire();
        }
    }

    fn drop_wire(&mut self) {
        self.wire_at = 0;
        let mut wire = std::mem::take(&mut self.wire);
        wire.clear();
        if wire.room() <= KEEP {
            self.pool.sealed.set(wire);
        }
    }

    /// Bytes of the peer, which are in `input` from `rest` on, behind the ones that were not used.
    fn open(&mut self, input: &mut [u8]) {
        if !self.engine.hold(input) {
            self.with(|engine, _, sink| engine.feed(input, sink));
        }
    }

    /// The buffer for the next read: first the bytes that the engine did not use, then room for `n` more. Gives the
    /// place of the new ones too. (An engine that waits for the program does not look at its bytes again.)
    fn input(&self, n: usize) -> (Vec<u8>, usize) {
        let mut input = self.pool.input.take();
        let rest = match self.engine.holds() {
            true => &[],
            false => self.engine.rest(),
        };
        if input.len() < rest.len() + n {
            input.resize(rest.len() + n, 0);
        }
        if let Some(to) = input.get_mut(..rest.len()) {
            to.copy_from_slice(rest);
        }
        (input, rest.len())
    }

    fn keep_input(&self, input: Vec<u8>) {
        if input.len() <= KEEP {
            self.pool.input.set(input);
        }
    }

    /// Packs the bytes of `parts` from `from` on, at most [`BATCH`]: how many.
    fn seal(&mut self, parts: &[IoSlice<'_>], from: usize) -> io::Result<usize> {
        self.take_sealed();
        let (mut skip, mut left) = (from, BATCH);
        let mut batch: Vec<&[u8]> = Vec::with_capacity(parts.len().min(64));
        for part in parts {
            let all: &[u8] = part;
            let Some(part) = all.get(skip..).filter(|p| !p.is_empty()) else {
                skip -= all.len();
                continue;
            };
            skip = 0;
            let part = part.get(..left).unwrap_or(part);
            left -= part.len();
            batch.push(part);
            if left == 0 {
                break;
            }
        }
        match self.engine.seal(&batch, &mut self.wire) {
            true => Ok(BATCH - left),
            false => Err(broken()),
        }
    }
}

impl Sock {
    /// Gives the system the records that wait, as far as it takes them now. An error: the peer has gone.
    fn push_wire(&mut self) -> io::Result<()> {
        let (Some(tls), State::Stream(stream)) = (&mut self.tls, &self.state) else {
            return Ok(());
        };
        let has_raw = self.out.front().is_some_and(|o| o.is_raw);
        if tls.is_held || has_raw || self.connect.is_some() {
            return Ok(());
        }
        while let Some(rest) = tls
            .wire
            .filled()
            .get(tls.wire_at..)
            .filter(|r| !r.is_empty())
        {
            match stream.write_now(&[IoSlice::new(rest)]) {
                Ok(n) => {
                    self.written += n as u64;
                    let is_full = n < rest.len();
                    tls.sent(n);
                    #[cfg(unix)]
                    if is_full {
                        stream.is_full();
                    }
                    if is_full {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    tls.drop_wire();
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// [`Net::write_first`] of a TLS connection: how many plain bytes are packed. What is left waits as it is.
    pub(super) fn write_tls(
        &mut self,
        parts: &[IoSlice<'_>],
        total: usize,
        more: More,
    ) -> io::Result<usize> {
        if !matches!(self.state, State::Stream(_) | State::Program) {
            return Err(no_socket());
        }
        if self.ended {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let has_out = !self.out.is_empty();
        let Some(tls) = &mut self.tls else {
            return Ok(0);
        };
        // (while the program has not heard of the error, the write waits: the error of the connection says more)
        if tls.engine.is_dead() && !has_out && !tls.has_news() {
            return Err(broken());
        }
        tls.written += total as u64;
        // (the first write starts the handshake, if the program did not: `new TLSSocket().connect(..)`)
        if total > 0 && self.connect.is_none() && !tls.engine.is_started() {
            tls.with(start_client);
            self.push_wire()?;
            return Ok(0);
        }
        if has_out || total == 0 || self.connect.is_some() || !tls.engine.is_open() {
            return Ok(0);
        }
        // (a stream of the program: the write is over when that stream took its records)
        if matches!(self.state, State::Program) {
            return Ok(0);
        }
        // (node ends a write over TLS in a later turn. So the small ones that a program makes at once go out together there,
        // and not with a record and a call of the system for each: the first goes at once here, the next ones wait)
        if more == More::No && std::mem::replace(&mut tls.is_quick, true) && total < CORK {
            return Ok(0);
        }
        let mut done = 0;
        while done < total {
            let Some(tls) = &mut self.tls else {
                break;
            };
            done += tls.seal(parts, done)?;
            let waits = tls.wire.filled().len() - tls.wire_at;
            // (the next part of the write comes in this call of the program: one call of the system for both)
            if done == total && more == More::Yes && waits < CORK {
                break;
            }
            self.push_wire()?;
            if self.tls.as_ref().is_some_and(|t| t.has_wire()) {
                break;
            }
        }
        Ok(done)
    }

    /// [`Sock::flush`] of a TLS connection: first the records, then the next plain bytes.
    pub(super) fn flush_tls(&mut self, spare: &mut Vec<u8>) -> Option<SockEvent> {
        loop {
            let tls = self.tls.as_mut()?;
            if tls.is_held {
                return None;
            }
            if tls.has_wire() {
                match &mut self.state {
                    State::Program if tls.is_moving => return None,
                    State::Program => {
                        let bytes = tls.wire.filled().to_vec();
                        tls.drop_wire();
                        tls.is_moving = true;
                        self.written += bytes.len() as u64;
                        return Some(SockEvent::Wire(bytes));
                    }
                    State::Stream(stream) => {
                        let rest = tls.wire.filled().get(tls.wire_at..).unwrap_or_default();
                        let mut cx = Context::from_waker(&self.src.waker);
                        match stream.poll_write(&mut cx, rest) {
                            Poll::Pending => return None,
                            Poll::Ready(Ok(n)) => {
                                self.written += n as u64;
                                tls.sent(n);
                            }
                            // (records of the handshake belong to no write: the read hears of the error too)
                            Poll::Ready(Err(e)) => {
                                tls.drop_wire();
                                if let Some(event) = self.end_front(Err(e), spare) {
                                    return Some(event);
                                }
                            }
                        }
                        continue;
                    }
                    _ => return None,
                }
            }
            let is_dead = tls.engine.is_dead();
            let o = self.out.front_mut()?;
            if !tls.takes() {
                return None;
            }
            let r = match &o.bytes {
                _ if is_dead => Err(broken()),
                OutBytes::Held { view, .. } => {
                    let view = *view;
                    let is_ready = match &mut self.state {
                        State::Stream(s) => {
                            s.poll_writable(&mut Context::from_waker(&self.src.waker))
                        }
                        _ => true,
                    };
                    return is_ready.then_some(SockEvent::Writable(view));
                }
                OutBytes::Own(bytes) if o.at < bytes.len() => {
                    match tls.seal(&[IoSlice::new(bytes)], o.at) {
                        Ok(n) => {
                            o.at += n;
                            self.out_len = self.out_len.saturating_sub(n);
                            continue;
                        }
                        Err(e) => Err(e),
                    }
                }
                OutBytes::Own(_) => Ok(()),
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

    /// [`Net::sock_send_held`] of a TLS connection: packs and sends the bytes of the oldest write until the system is
    /// full.
    pub(super) fn seal_held(&mut self, bytes: &[u8]) -> Option<io::Result<()>> {
        loop {
            let (Some(tls), Some(o)) = (&mut self.tls, self.out.front_mut()) else {
                return None;
            };
            let OutBytes::Held { len, .. } = o.bytes else {
                return None;
            };
            if tls.has_wire() {
                return None;
            }
            let Some(rest) = bytes.get(..len) else {
                return Some(Err(invalid()));
            };
            if o.at >= len {
                return Some(Ok(()));
            }
            match tls.seal(&[IoSlice::new(rest)], o.at) {
                Ok(n) => {
                    o.at += n;
                    self.out_len = self.out_len.saturating_sub(n);
                }
                Err(e) => return Some(Err(e)),
            }
            if let Err(e) = self.push_wire() {
                return Some(Err(e));
            }
        }
    }

    /// The writes are out and the program wants the end of its side: `false` while the last record waits.
    #[inline]
    pub(super) fn end_tls(&mut self) -> bool {
        if self.tls.as_ref().is_some_and(|t| t.holds_end()) {
            return false;
        }
        if let Some(tls) = &mut self.tls
            && !tls.is_ended
        {
            tls.is_ended = true;
            tls.take_sealed();
            tls.engine.close(&mut tls.wire);
            // (an error: the peer has gone, and the end of the write side says so)
            let _ = self.push_wire();
        }
        !self.tls.as_ref().is_some_and(|t| t.has_wire())
    }
}

impl Net {
    fn pool(&mut self) -> Rc<Pool> {
        Rc::clone(self.pool.get_or_insert_with(Rc::default))
    }

    /// The socket `id` is a TLS connection from now on. The writes that wait go out as they are. `is_held`: the one
    /// below has more of them, until [`Net::sock_go`].
    pub(crate) fn sock_secure(
        &mut self,
        id: u32,
        (engine, setup): (TlsEngine, Setup),
        is_held: bool,
    ) -> io::Result<()> {
        let pool = self.pool();
        let s = self.sock(id)?;
        for o in &mut s.out {
            o.is_raw = true;
        }
        s.tls = Some(Box::new(Tls::new(engine, setup, pool, is_held)));
        Ok(())
    }

    /// The records of the socket `id` can go, unless another queued event still requires holding them.
    pub(crate) fn sock_go(&mut self, id: u32) {
        if let Ok(s) = self.sock(id)
            && let Some(tls) = &mut s.tls
        {
            if !tls.events.iter().any(|(_, e)| tls.holds_for(e)) {
                tls.is_held = false;
                let _ = s.push_wire();
            }
            self.stir(id);
        }
    }

    /// Does the write of now come from the socket below the TLS connection `id`?
    pub(crate) fn sock_raw(&mut self, id: u32, on: bool) {
        if let Ok(s) = self.sock(id)
            && let Some(tls) = &mut s.tls
        {
            tls.is_raw_call = on;
        }
    }

    /// Is the socket `id` a TLS connection?
    pub(crate) fn sock_is_tls(&self, id: u32) -> bool {
        self.sock_ref(id).is_some_and(|s| s.tls.is_some())
    }

    /// A socket with no descriptor, for a TLS connection over a stream of the program.
    pub(crate) fn sock_program(&mut self) -> u32 {
        let id = self.put_sock(SockKind::Pipe, State::Program);
        if let Ok(s) = self.sock(id) {
            s.refed = false;
        }
        id
    }

    /// Is it one of [`Net::sock_program`]?
    pub(crate) fn sock_is_program(&self, id: u32) -> bool {
        self.sock_ref(id)
            .is_some_and(|s| matches!(s.state, State::Program))
    }

    /// Runs `f` with the engine of the socket `id`; what comes out of it goes to the peer, and its events come in a
    /// turn.
    pub(crate) fn sock_engine<R>(
        &mut self,
        id: u32,
        f: impl FnOnce(&mut TlsEngine, &mut Setup, &mut Sink<'_>) -> R,
    ) -> Option<R> {
        let s = self.sock(id).ok()?;
        let tls = s.tls.as_mut()?;
        let was_full = tls.is_full();
        let r = tls.with(f);
        let goes_on = was_full && !tls.is_full();
        let _ = s.push_wire();
        self.stir(id);
        if goes_on {
            self.wake(id);
        }
        Some(r)
    }

    /// `destroySSL()`: the program let the TLS connection of the socket `id` go. Nothing of it is read or written any more, and
    /// each read fails, the one that runs too: so the program closes the socket.
    pub(crate) fn sock_end_tls(&mut self, id: u32) {
        if let Ok(s) = self.sock(id)
            && let Some(tls) = &mut s.tls
        {
            tls.engine.stop();
            tls.events.clear();
            tls.drop_wire();
            (tls.plain, tls.at, tls.last) = (Vec::new(), 0, 0);
            (tls.is_off, tls.is_held) = (true, false);
            tls.end = s.reading.then(|| Err(super::invalid()));
            self.stir(id);
        }
    }

    /// The engine of the socket `id`, to look at.
    pub(crate) fn sock_look<R>(
        &self,
        id: u32,
        f: impl FnOnce(&TlsEngine, &Setup) -> R,
    ) -> Option<R> {
        let tls = self.sock_ref(id)?.tls.as_ref()?;
        Some(f(&tls.engine, &tls.setup))
    }

    /// What the program set for the socket `id`, to change it.
    pub(crate) fn sock_setup<R>(&mut self, id: u32, f: impl FnOnce(&mut Setup) -> R) -> Option<R> {
        let tls = self.sock(id).ok()?.tls.as_mut()?;
        Some(f(&mut tls.setup))
    }

    /// Bytes of the peer for a connection whose records the program moves.
    pub(crate) fn sock_feed(&mut self, id: u32, bytes: &[u8]) {
        let Ok(s) = self.sock(id) else {
            return;
        };
        let Some(tls) = &mut s.tls else {
            return;
        };
        s.read += bytes.len() as u64;
        let (mut input, rest) = tls.input(bytes.len());
        let end = rest + bytes.len();
        if let Some(to) = input.get_mut(rest..end) {
            to.copy_from_slice(bytes);
        }
        tls.open(input.get_mut(..end).unwrap_or_default());
        tls.keep_input(input);
        let _ = s.push_wire();
        self.stir(id);
    }

    /// The stream of the program has ended, or it failed.
    pub(crate) fn sock_feed_end(&mut self, id: u32, r: io::Result<()>) {
        if let Ok(s) = self.sock(id)
            && let Some(tls) = &mut s.tls
        {
            tls.end = Some(r);
            self.feed(id);
        }
    }

    /// The stream of the program took the records of the last [`SockEvent::Wire`].
    pub(crate) fn sock_moved(&mut self, id: u32) {
        if let Ok(s) = self.sock(id)
            && let Some(tls) = &mut s.tls
        {
            tls.is_moving = false;
            self.feed(id);
        }
    }

    /// A turn for the socket `id`, if it has something to tell or to send.
    fn stir(&mut self, id: u32) {
        let Some(s) = self.sock_ref(id) else {
            return;
        };
        let Some(tls) = &s.tls else {
            return;
        };
        let has_out = !s.out.is_empty() && tls.takes();
        if tls.has_news() || s.ending && s.out.is_empty() {
            self.feed(id);
        } else if tls.has_records() || has_out {
            self.wake(id);
        }
    }

    /// The bytes that the connection `id` opened and packed, and those that wait to be packed.
    pub(crate) fn sock_plain_counts(&self, id: u32) -> (u64, u64, usize) {
        match self.sock_ref(id).map(|s| (&s.tls, s.out_len)) {
            Some((Some(t), waits)) => (t.read, t.written, waits),
            _ => (0, 0, 0),
        }
    }

    /// Does the TLS connection `id` have plain bytes or its end for the program, that no event told yet? Reads what
    /// the system has: a session ticket is no news.
    pub(super) fn has_tls_news(&mut self, id: u32) -> bool {
        let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
            return false;
        };
        let was = std::mem::replace(&mut s.reading, true);
        let mut pass = Pass::default();
        let end = match Net::read_tls(s, &mut pass) {
            Poll::Ready(end) => end,
            Poll::Pending => None,
        };
        s.reading = was;
        let Some(tls) = &mut s.tls else {
            return false;
        };
        match end {
            Some(SockEvent::Eof) => tls.end = Some(Ok(())),
            Some(SockEvent::ReadFailed(e)) => tls.end = Some(Err(e)),
            _ => {}
        }
        let is_end = |e: &(usize, Event)| matches!(e.1, Event::Closed | Event::Failed(_));
        let has = tls.at < tls.plain.len() || tls.end.is_some() || tls.events.iter().any(is_end);
        self.stir(id);
        has
    }

    /// One read of the system: the end or an error of it, or `None` for bytes, which the engine has now.
    fn read_tls(s: &mut Sock, pass: &mut Pass) -> Poll<Option<SockEvent>> {
        let Some(tls) = s.tls.as_ref().filter(|t| !t.is_full()) else {
            return Poll::Pending;
        };
        let (mut input, rest) = tls.input(SCRATCH);
        let to = input.get_mut(rest..rest + SCRATCH).unwrap_or_default();
        let event = Net::read_stream(s, pass, to, false);
        let Some(tls) = &mut s.tls else {
            return Poll::Pending;
        };
        let end = match event {
            None => Poll::Pending,
            Some(SockEvent::Read(n)) => {
                tls.open(input.get_mut(..rest + n).unwrap_or_default());
                Poll::Ready(None)
            }
            other => Poll::Ready(other),
        };
        tls.keep_input(input);
        if end.is_ready() {
            let _ = s.push_wire();
        }
        end
    }

    /// [`Net::sock_step`] of a TLS connection.
    pub(super) fn tls_step(&mut self, id: u32, pass: &mut Pass) -> Option<SockEvent> {
        if let ControlFlow::Break(event) = self.sock_begin(id, pass) {
            return event;
        }
        loop {
            let Some(Slot::Sock(s)) = self.slots.get_mut(index(id)) else {
                return None;
            };
            let Some(tls) = &mut s.tls else {
                return None;
            };
            tls.is_quick = false;
            if let Some(event) = tls.next(s.direct, &mut s.reading) {
                return Some(event);
            }
            match Net::read_tls(s, pass) {
                Poll::Pending => break,
                Poll::Ready(None) => {}
                Poll::Ready(end) => {
                    let Some(tls) = &mut s.tls else {
                        return end;
                    };
                    if !std::mem::replace(&mut tls.is_over, true) {
                        return end;
                    }
                }
            }
        }
        self.sock_end(id)
    }
}
