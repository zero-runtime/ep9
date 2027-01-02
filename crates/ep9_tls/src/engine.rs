//! One connection: bytes of the peer go in, plain bytes, records and events come out. No socket and no JS.
//!
//! ```text
//!  server:  Waiting ─ClientHello─► Asking ─answer()─► Open        client:  Waiting ─start()─► Open
//!  Open: feed() opens every whole record of a read at once; seal() packs plain bytes; an error ends it (Dead)
//! ```
//!
//! Bytes that are no whole record (or no whole message of the handshake) stay in [`TlsEngine::rest`]. The host puts them in
//! front of the next bytes, in its own buffer, so a large read is opened where it is (rustls then copies each record
//! once). rustls wants to see them in each call, also in one that only sends: it has noted places in them.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, PoisonError};

use rustls::client::UnbufferedClientConnection;
use rustls::pki_types::ServerName;
use rustls::server::UnbufferedServerConnection;
use rustls::unbuffered::{
    ConnectionState, EncodeError, EncodeTlsData, EncryptError, UnbufferedStatus, WriteTraffic,
};
use rustls::{CommonState, HandshakeKind, NamedGroup, ProtocolVersion};

use crate::ciphers::{self, Suite};
use crate::config::{self, Auth, Context, version_name};
use crate::current::{self, Notes, Session};
use crate::errors::TlsError;
use crate::export::{self, ExportError};
use crate::hello::{self, Hello, Look};
use crate::pki::Wiped;
use crate::session::{self, Token};

/// What happens on a connection.
pub enum Event {
    /// A server has the ClientHello ([`TlsEngine::hello`]) and waits for [`TlsEngine::answer`].
    Hello,
    /// The handshake is over.
    Secure,
    /// A client got a session.
    Session(Token),
    /// A server made a session that the program can keep: its id and its bytes.
    Store(Vec<u8>, Vec<u8>),
    /// The OCSP answer of the server, if it gave one; only for a client that asked.
    Ocsp(Option<Vec<u8>>),
    /// A line of the key log.
    KeyLog(Vec<u8>),
    /// A record that was not full ends here, and more plain bytes follow. Node gives each record to the program as one
    /// chunk, and programs see that (`setMaxSendFragment`, a write that a second one follows); full records are parts of
    /// one large write, so they can come together.
    Cut,
    /// The peer ended its side (`close_notify`).
    Closed,
    /// The connection failed. Nothing comes after it.
    Failed(TlsError),
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Event::Hello => f.write_str("Hello"),
            Event::Secure => f.write_str("Secure"),
            Event::Session(_) => f.write_str("Session(<redacted>)"),
            Event::Store(id, data) => {
                write!(f, "Store(id={} bytes, data={} bytes)", id.len(), data.len())
            }
            Event::Ocsp(ans) => match ans {
                Some(a) => write!(f, "Ocsp(Some({} bytes))", a.len()),
                None => f.write_str("Ocsp(None)"),
            },
            Event::KeyLog(line) => write!(f, "KeyLog(<redacted {} bytes>)", line.len()),
            Event::Cut => f.write_str("Cut"),
            Event::Closed => f.write_str("Closed"),
            Event::Failed(e) => f.debug_tuple("Failed").field(e).finish(),
        }
    }
}

/// A buffer that grows and is not cleared with zeros again for each record.
#[derive(Default)]
pub struct Sealed {
    bytes: Vec<u8>,
    len: usize,
    /// Small parts of a write, joined for one record.
    joined: Vec<u8>,
}

impl Sealed {
    /// The bytes that wait.
    pub fn filled(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// The size of the buffer.
    pub fn room(&self) -> usize {
        self.bytes.len()
    }

    /// Room for `n` bytes behind those that wait.
    fn spare(&mut self, n: usize) -> &mut [u8] {
        let end = self.len + n;
        if self.bytes.len() < end {
            self.bytes.resize(end, 0);
        }
        self.bytes.get_mut(self.len..end).unwrap_or_default()
    }

    /// Adds bytes as they are.
    pub fn put(&mut self, b: &[u8]) {
        self.spare(b.len()).copy_from_slice(b);
        self.len += b.len();
    }
}

/// Where the engine puts what comes out.
pub struct Sink<'a> {
    /// Plain bytes of the peer.
    pub plain: &'a mut Vec<u8>,
    /// Records for the peer.
    pub out: &'a mut Sealed,
    /// Events, each with the count of the plain bytes that came before it.
    pub events: &'a mut VecDeque<(usize, Event)>,
}

impl Sink<'_> {
    fn tell(&mut self, e: Event) {
        self.events.push_back((self.plain.len(), e));
    }
}

/// How a client starts.
#[derive(Default)]
pub struct ClientOpts<'a> {
    /// The name for SNI; empty for none.
    pub name: &'a str,
    /// The protocols of ALPN.
    pub protocols: Vec<Vec<u8>>,
    /// The token of a session.
    pub session: Option<&'a [u8]>,
    pub wants_ocsp: bool,
    pub wants_keylog: bool,
}

/// What the program of a server says to a ClientHello.
pub struct Answer<'a> {
    /// The context that the connection started with, and the one that `SNICallback` or `addContext` chose.
    pub first: &'a Rc<Context>,
    pub context: &'a Rc<Context>,
    /// The protocol of ALPN. `Some(None)`: none of the client's is good, and the handshake fails.
    pub protocol: Option<Option<Vec<u8>>>,
    /// The bytes of a session that `resumeSession` found.
    pub session: Option<Vec<u8>>,
    /// Does the program listen for `newSession`?
    pub keeps_sessions: bool,
    pub ocsp: Option<Vec<u8>>,
    pub asks_cert: bool,
    /// `rejectUnauthorized`.
    pub needs_cert: bool,
    pub wants_keylog: bool,
}

impl<'a> Answer<'a> {
    /// The context whose certificates count, and its `ca` and `crl`.
    fn chosen(&self) -> &'a Rc<Context> {
        Context::of_name(self.first, Some(self.context))
    }
}

/// What is known of a connection.
#[derive(Clone, Debug, Default)]
pub struct Info {
    /// `TLSv1.3`; empty before the handshake knows it.
    pub protocol: &'static str,
    pub suite: Option<&'static Suite>,
    pub group: Option<NamedGroup>,
    /// The protocol of ALPN.
    pub alpn: Option<Vec<u8>>,
    pub is_reused: bool,
}

enum Conn {
    /// A client before its start, a server before the ClientHello.
    Waiting,
    /// A server with a ClientHello, whose bytes are in `rest`.
    Asking,
    Client(Box<UnbufferedClientConnection>),
    Server(Box<UnbufferedServerConnection>),
    /// A client that may only use a version that we do not have: it has asked the peer.
    Old,
    Dead,
}

/// One TLS connection.
pub struct TlsEngine {
    conn: Conn,
    is_server: bool,
    /// The handshake is over.
    is_done: bool,
    is_closed: bool,
    wants_ocsp: bool,
    /// Bytes of the peer that were not used.
    rest: Vec<u8>,
    hello: Option<Rc<Hello>>,
    notes: Notes,
    /// The last session of a client.
    token: Option<Token>,
    /// The random number of the server.
    random: [u8; 32],
    /// The most plain bytes of a record that we send.
    fragment: usize,
    /// The last record of the peer was not a full one.
    is_short: bool,
    /// What was known of an open connection before it failed: the program may hear of the end of the handshake later.
    last: Option<Box<(Info, Vec<Vec<u8>>)>>,
}

/// A connection of either side.
trait Side {
    type Data;
    fn step<'c, 'i>(&'c mut self, wire: &'i mut [u8]) -> UnbufferedStatus<'c, 'i, Self::Data>;
    fn common(&self) -> &CommonState;
}

impl Side for UnbufferedClientConnection {
    type Data = rustls::client::ClientConnectionData;
    fn step<'c, 'i>(&'c mut self, wire: &'i mut [u8]) -> UnbufferedStatus<'c, 'i, Self::Data> {
        self.process_tls_records(wire)
    }
    fn common(&self) -> &CommonState {
        self
    }
}

impl Side for UnbufferedServerConnection {
    type Data = rustls::server::ServerConnectionData;
    fn step<'c, 'i>(&'c mut self, wire: &'i mut [u8]) -> UnbufferedStatus<'c, 'i, Self::Data> {
        self.process_tls_records(wire)
    }
    fn common(&self) -> &CommonState {
        self
    }
}

impl TlsEngine {
    /// A server that waits for a ClientHello.
    pub fn server() -> TlsEngine {
        TlsEngine::new(true)
    }

    /// A client that waits for [`TlsEngine::start`].
    pub fn client() -> TlsEngine {
        TlsEngine::new(false)
    }

    fn new(is_server: bool) -> TlsEngine {
        TlsEngine {
            conn: Conn::Waiting,
            is_server,
            is_done: false,
            is_closed: false,
            wants_ocsp: false,
            rest: Vec::new(),
            hello: None,
            notes: Notes::default(),
            token: None,
            random: [0; 32],
            fragment: RECORD,
            is_short: false,
            last: None,
        }
    }

    pub fn is_server(&self) -> bool {
        self.is_server
    }

    /// Is the handshake over and the connection good?
    pub fn is_open(&self) -> bool {
        self.is_done && !matches!(self.conn, Conn::Dead)
    }

    /// Did it fail?
    pub fn is_dead(&self) -> bool {
        matches!(self.conn, Conn::Dead)
    }

    /// Did a client or a server connection start its handshake?
    pub fn is_started(&self) -> bool {
        !matches!(self.conn, Conn::Waiting)
    }

    /// The ClientHello of a server connection.
    /// (Without its long lists after the answer.)
    pub fn hello(&self) -> Option<&Hello> {
        self.hello.as_deref()
    }

    /// Ends the connection with `e`, and with an alert for the peer if there is one.
    fn fail(&mut self, e: TlsError, alert: Option<u8>, sink: &mut Sink<'_>) {
        if let Some(alert) = alert {
            sink.out.put(&[0x15, 3, 3, 0, 2, 2, alert]);
        }
        if self.is_done {
            let peer = self.peer().into_iter().map(<[u8]>::to_vec);
            self.last = Some(Box::new((self.info(), peer.collect::<Vec<Vec<u8>>>())));
        }
        self.conn = Conn::Dead;
        self.rest = Vec::new();
        sink.tell(Event::Failed(e));
    }

    /// The program let the connection go: it ends with no word to anybody.
    pub fn stop(&mut self) {
        self.conn = Conn::Dead;
        (self.rest, self.hello) = (Vec::new(), None);
    }

    /// Starts a client: its ClientHello goes to `sink.out`.
    pub fn start(&mut self, context: &Rc<Context>, opts: ClientOpts<'_>, sink: &mut Sink<'_>) {
        if context.look(|s| s.versions.is_legacy()) {
            let version = context.look(|s| s.versions.max);
            let Some(hello) = old_hello(version) else {
                return self.fail(TlsError::of("INTERNAL_ERROR"), None, sink);
            };
            sink.out.put(&hello);
            self.conn = Conn::Old;
            return;
        }
        if !context.has_suites() {
            return self.fail(TlsError::of("NO_CIPHERS_AVAILABLE"), None, sink);
        }
        // (without a name, or with one that no certificate can have: an address, for which rustls sends no SNI)
        let name = ServerName::try_from(opts.name.to_owned()).unwrap_or(ServerName::IpAddress(
            std::net::Ipv4Addr::UNSPECIFIED.into(),
        ));
        self.wants_ocsp = opts.wants_ocsp;
        self.notes = Notes {
            keylog: opts.wants_keylog.then(Vec::new),
            schemes: context.schemes(),
            identities: config::limited(context.certified(), context.schemes().as_ref()),
            offered: opts.session.and_then(session::find),
            ..Notes::default()
        };
        let made = context.client().and_then(|config| {
            current::run(&mut self.notes, || {
                UnbufferedClientConnection::new_with_alpn(config, name, opts.protocols)
            })
            .map_err(|e| TlsError::from_rustls(&e))
        });
        match made {
            Ok(c) => {
                self.conn = Conn::Client(Box::new(c));
                let mut wire = std::mem::take(&mut self.rest);
                self.open(&mut wire, sink);
            }
            Err(e) => self.fail(e, None, sink),
        }
    }

    /// Gives the program's answer to the ClientHello.
    pub fn answer(&mut self, a: Answer<'_>, sink: &mut Sink<'_>) {
        if !matches!(self.conn, Conn::Asking) {
            return;
        }
        let Some(hello) = self.hello.clone() else {
            return;
        };
        let versions = a.first.look(|s| s.versions);
        let offered = hello.version;
        if versions.is_legacy() || offered < 0x0303 {
            return self.fail(TlsError::of("UNSUPPORTED_PROTOCOL"), Some(70), sink);
        }
        // (`TLS_FALLBACK_SCSV`, RFC 7507: the client comes back with an older version because its first try broke. Somebody
        // between the two did that, if the server has the newer one. rustls does not look at it)
        if offered < 0x0304 && a.first.has_13() && hello.suites.contains(&0x5600.into()) {
            return self.fail(TlsError::of("INAPPROPRIATE_FALLBACK"), Some(86), sink);
        }
        // (a context for a name that has no certificate changes nothing)
        let chosen = a.chosen();
        if !chosen.has_identity() {
            return self.fail(TlsError::of("NO_CERTIFICATE_SET"), Some(80), sink);
        }
        if !a.first.has_suites() {
            return self.fail(TlsError::of("NO_SHARED_CIPHER"), Some(40), sink);
        }
        let auth = match (a.asks_cert, a.needs_cert) {
            (false, _) => Auth::None,
            (true, false) => Auth::Asked,
            (true, true) => Auth::Needed,
        };
        // (a name that no client can send, with one byte too many: rustls answers with the alert `no_application_protocol`)
        let refused: &[u8] = &[0; 256];
        let protocol = a.protocol.as_ref().map(|p| p.as_deref().unwrap_or(refused));
        self.notes = Notes {
            keylog: a.wants_keylog.then(Vec::new),
            schemes: a.first.schemes(),
            bound: a.first.tickets(),
            stored: a.keeps_sessions.then(Vec::new),
            loaded: a.session,
            is_old: offered < 0x0304,
            ..Notes::default()
        };
        let made = chosen
            .server(a.first, &hello, protocol, auth, a.ocsp)
            .and_then(|config| {
                current::run(&mut self.notes, || UnbufferedServerConnection::new(config))
                    .map_err(|e| TlsError::from_rustls(&e))
            });
        match made {
            Ok(c) => {
                // (the client chose how long its lists are: up to 1.3 MB for many protocols)
                self.hello = Some(Rc::new(Hello {
                    schemes: a.first.shared_schemes(&hello.schemes),
                    server_name: hello.server_name.clone(),
                    session_id: hello.session_id.clone(),
                    protocols: Vec::new(),
                    suites: Vec::new(),
                    groups: Vec::new(),
                    shares: Vec::new(),
                    ..*hello
                }));
                self.conn = Conn::Server(Box::new(c));
                let mut wire = std::mem::take(&mut self.rest);
                self.open(&mut wire, sink);
            }
            Err(e) => self.fail(e, Some(80), sink),
        }
    }

    /// Does it wait for [`TlsEngine::answer`] or [`TlsEngine::start`]? It looks at no byte of the peer until then.
    pub fn holds(&self) -> bool {
        match self.conn {
            Conn::Asking => true,
            Conn::Waiting => !self.is_server,
            _ => false,
        }
    }

    /// Takes new bytes while it [`TlsEngine::holds`]; else `false`. (With [`TlsEngine::feed`] each of them would be
    /// copied for each one that follows.)
    pub fn hold(&mut self, new: &[u8]) -> bool {
        let holds = self.holds();
        if holds {
            self.rest.extend_from_slice(new);
        }
        holds
    }

    /// The bytes of the peer that were not used yet.
    pub fn rest(&self) -> &[u8] {
        &self.rest
    }

    /// Bytes of the peer: first those of [`TlsEngine::rest`] again, then the new ones.
    pub fn feed(&mut self, wire: &mut [u8], sink: &mut Sink<'_>) {
        match &self.conn {
            Conn::Client(_) | Conn::Server(_) => self.open(wire, sink),
            Conn::Waiting if self.is_server => {
                self.keep(wire);
                match hello::look(wire) {
                    Look::More => {}
                    Look::Found(h) => {
                        self.hello = Some(Rc::from(h));
                        self.conn = Conn::Asking;
                        sink.tell(Event::Hello);
                    }
                    Look::Bad(e, alert) => self.fail(e, alert, sink),
                }
            }
            Conn::Waiting | Conn::Asking => self.keep(wire),
            Conn::Old => {
                self.keep(wire);
                if let Some(&[kind, _, _, _, _, _, alert]) = wire.first_chunk::<7>() {
                    let e = if kind == 0x15 {
                        TlsError::alert(alert.into())
                    } else {
                        TlsError::of("UNSUPPORTED_PROTOCOL")
                    };
                    let answer = (kind != 0x15).then_some(70);
                    self.fail(e, answer, sink);
                }
            }
            Conn::Dead => {}
        }
    }

    fn keep(&mut self, wire: &[u8]) {
        self.rest.clear();
        self.rest.extend_from_slice(wire);
    }

    /// Runs rustls over `wire`.
    fn open(&mut self, wire: &mut [u8], sink: &mut Sink<'_>) {
        let mut state = Progress {
            is_done: self.is_done,
            is_closed: self.is_closed,
            ocsp: self.wants_ocsp && !self.is_done,
            token: self.token,
            is_short: self.is_short,
        };
        let start = sink.out.len;
        if !self.is_server
            && !self.is_done
            && let Some(random) = export::server_random(wire)
        {
            self.random = random;
        }
        let (used, failed) = match &mut self.conn {
            Conn::Client(c) => drive(&mut **c, wire, &mut self.notes, &mut state, sink),
            Conn::Server(c) => drive(&mut **c, wire, &mut self.notes, &mut state, sink),
            _ => return,
        };
        if self.is_server
            && !self.is_done
            && let Some(random) = sink
                .out
                .filled()
                .get(start..)
                .and_then(export::server_random)
        {
            self.random = random;
        }
        self.is_done = state.is_done;
        self.is_closed = state.is_closed;
        self.token = state.token;
        self.is_short = state.is_short;
        match failed {
            Some(e) => self.fail(e, None, sink),
            None => self.keep(wire.get(used..).unwrap_or_default()),
        }
    }

    /// `setMaxSendFragment`: 512 to 16384 bytes. `false`: another number.
    pub fn set_fragment(&mut self, n: usize) -> bool {
        let is_good = (512..=RECORD).contains(&n);
        if is_good {
            self.fragment = n;
        }
        is_good
    }

    /// Packs plain bytes: `parts` one after the other, in as few records as they need. `false`: the connection cannot
    /// send (no handshake yet, or it is over).
    pub fn seal(&mut self, parts: &[&[u8]], out: &mut Sealed) -> bool {
        if !self.is_open() {
            return false;
        }
        match &mut self.conn {
            Conn::Client(c) => pack(&mut **c, &mut self.rest, (parts, self.fragment), out),
            Conn::Server(c) => pack(&mut **c, &mut self.rest, (parts, self.fragment), out),
            _ => false,
        }
    }

    /// Ends our side: `close_notify`. Nothing before the handshake is over (as OpenSSL).
    pub fn close(&mut self, out: &mut Sealed) {
        if !self.is_open() {
            return;
        }
        match &mut self.conn {
            Conn::Client(c) => end(&mut **c, &mut self.rest, out),
            Conn::Server(c) => end(&mut **c, &mut self.rest, out),
            _ => {}
        }
    }

    fn common(&self) -> Option<&CommonState> {
        match &self.conn {
            Conn::Client(c) => Some(c.common()),
            Conn::Server(c) => Some(c.common()),
            _ => None,
        }
    }

    /// What is known of the connection.
    pub fn info(&self) -> Info {
        let Some(c) = self.common() else {
            return self
                .last
                .as_ref()
                .map_or_else(Info::default, |l| l.0.clone());
        };
        Info {
            protocol: c.protocol_version().map_or("", version_name),
            suite: c
                .negotiated_cipher_suite()
                .and_then(|s| ciphers::by_id(s.suite())),
            group: c.negotiated_key_exchange_group().map(|g| g.name()),
            alpn: c.alpn_protocol().map(<[u8]>::to_vec),
            is_reused: c.handshake_kind() == Some(HandshakeKind::Resumed),
        }
    }

    /// The certificates of the peer, leaf first, as DER.
    pub fn peer(&self) -> Vec<&[u8]> {
        if let Some(last) = &self.last {
            return last.1.iter().map(Vec::as_slice).collect::<Vec<&[u8]>>();
        }
        let certs = self.common().and_then(CommonState::peer_certificates);
        certs
            .unwrap_or_default()
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<&[u8]>>()
    }

    /// The token of the last session of a client; one that names nothing if none came yet.
    pub fn token(&mut self) -> Option<Token> {
        if self.is_server || !self.is_done {
            return None;
        }
        if self.token.is_none() {
            self.token = session::token();
        }
        self.token
    }

    /// `exportKeyingMaterial`. Validates established state and parameter bounds before allocating.
    pub fn export(
        &self,
        label: &[u8],
        context: Option<&[u8]>,
        len: usize,
    ) -> Result<Wiped, ExportError> {
        if !self.is_done {
            return Err(ExportError::NotEstablished);
        }
        let Some(secret) = &self.notes.secret else {
            return Err(ExportError::NotEstablished);
        };
        let is_sha384 = self
            .info()
            .suite
            .is_some_and(|s| s.name.ends_with("SHA384"));
        export::validate(secret, is_sha384, label, context, len)?;
        let mut out = Wiped::new(len);
        export::export(secret, &self.random, is_sha384, label, context, &mut out)?;
        Ok(out)
    }
}

/// The part of an [`TlsEngine`] that [`drive`] changes.
struct Progress {
    is_done: bool,
    is_closed: bool,
    /// The OCSP answer is still to be told.
    ocsp: bool,
    token: Option<Token>,
    /// The last record was not a full one.
    is_short: bool,
}

impl Progress {
    /// Tells what the callbacks noted: these events come before the end of the handshake (or before
    /// application data read in the same step), as in node.
    fn note(&mut self, notes: &mut Notes, is_resumed: bool, sink: &mut Sink<'_>) {
        for line in notes.keylog.iter_mut().flat_map(|l| l.drain(..)) {
            sink.tell(Event::KeyLog(line));
        }
        for (id, data) in notes.stored.iter_mut().flat_map(|l| l.drain(..)) {
            sink.tell(Event::Store(id, data));
        }
        for s in notes.got.drain(..) {
            if let Some(token) = session::keep(s) {
                self.token = Some(token);
                sink.tell(Event::Session(token));
            }
        }
        for ticket in notes.fresh_v13.drain(..) {
            // On a resumed TLS 1.3 handshake, refill the offered session's ticket pool with fresh
            // single-use tickets so reusing the original session Buffer succeeds repeatedly.
            let pool = match (&notes.offered, is_resumed) {
                (Some(Session::V13(offered)), true) => Arc::clone(offered),
                _ => Arc::clone(&notes.tickets),
            };
            pool.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(ticket);
            if let Some(token) = session::keep(Session::V13(pool)) {
                self.token = Some(token);
                sink.tell(Event::Session(token));
            }
        }
    }

    fn done(&mut self, notes: &mut Notes, sink: &mut Sink<'_>) {
        if !self.is_done {
            self.is_done = true;
            if self.ocsp {
                sink.tell(Event::Ocsp(notes.ocsp.take()));
            }
            sink.tell(Event::Secure);
        }
    }
}

/// Runs a connection over `wire` until it wants more bytes. Gives the bytes that it used, and its error.
fn drive<C: Side>(
    c: &mut C,
    wire: &mut [u8],
    notes: &mut Notes,
    at: &mut Progress,
    sink: &mut Sink<'_>,
) -> (usize, Option<TlsError>) {
    let mut used = 0;
    let failed = loop {
        // In TLS 1.3, `handshake_kind()` is finalized upon receiving ServerHello, strictly before
        // any post-handshake `NewSessionTicket` can arrive. Reading it here lets `at.note()` run
        // before `ReadTraffic` appends plaintext, preserving ticket-before-data event ordering.
        let is_resumed = c.common().handshake_kind() == Some(HandshakeKind::Resumed);
        let rest = wire.get_mut(used..).unwrap_or_default();
        let UnbufferedStatus { discard, state } = current::run(notes, || c.step(rest));
        at.note(notes, is_resumed, sink);
        let (mut is_over, mut is_end) = (false, false);
        match state {
            Ok(ConnectionState::ReadTraffic(mut r)) => {
                at.done(notes, sink);
                while let Some(Ok(record)) = r.next_record() {
                    let bytes = record.payload;
                    if at.is_short && !sink.plain.is_empty() && !bytes.is_empty() {
                        sink.tell(Event::Cut);
                    }
                    at.is_short = bytes.len() < RECORD;
                    sink.plain.extend_from_slice(bytes);
                }
            }
            Ok(ConnectionState::EncodeTlsData(mut e)) => encode(&mut e, sink.out),
            Ok(ConnectionState::TransmitTlsData(t)) => t.done(),
            Ok(ConnectionState::PeerClosed) => is_end = true,
            Ok(ConnectionState::WriteTraffic(_)) => {
                at.done(notes, sink);
                is_over = true;
            }
            // (`BlockedHandshake`, `Closed`; there is no early data)
            Ok(_) => is_over = true,
            Err(e) => break Some(e),
        }
        used += discard;
        if is_end {
            // (the last record of the handshake and the end can come together)
            if !c.common().is_handshaking() {
                at.done(notes, sink);
            }
            at.is_closed = true;
            sink.tell(Event::Closed);
        }
        if is_over {
            break None;
        }
    };
    let Some(e) = failed else {
        return (used, None);
    };
    if !c.common().is_handshaking() {
        // (the last record of the handshake was good, and the broken one came with it)
        at.done(notes, sink);
    }
    // The alert for the peer. (While something waits to be sent, rustls does not look at the bytes that we give.)
    let start = sink.out.len;
    while c.common().wants_write() {
        let Ok(ConnectionState::EncodeTlsData(mut e)) = c.step(&mut []).state else {
            break;
        };
        encode(&mut e, sink.out);
    }
    if e == rustls::Error::NoCertificatesPresented
        && c.common().protocol_version() == Some(ProtocolVersion::TLSv1_2)
        && let Some([0x15, .., alert]) = sink.out.bytes.get_mut(start..sink.out.len)
    {
        // (`certificate_required` is an alert of TLS 1.3; TLS 1.2 has `handshake_failure`)
        *alert = 40;
    }
    (used, Some(TlsError::from_rustls(&e)))
}

/// Takes a record of the handshake.
fn encode<D>(e: &mut EncodeTlsData<'_, D>, out: &mut Sealed) {
    if let Err(EncodeError::InsufficientSize(s)) = e.encode(&mut [])
        && let Ok(n) = e.encode(out.spare(s.required_size))
    {
        out.len += n;
    }
}

/// The state in which a connection can send, if it is there.
fn traffic<C: Side, R>(
    c: &mut C,
    rest: &mut [u8],
    f: impl FnOnce(&mut WriteTraffic<'_, C::Data>) -> R,
) -> Option<R> {
    // (nothing in `rest` is whole, so the call uses none of it)
    match c.step(rest).state {
        Ok(ConnectionState::WriteTraffic(mut w)) => Some(f(&mut w)),
        _ => None,
    }
}

/// The plain bytes of a full record.
const RECORD: usize = 16 * 1024;

/// What a record adds at most: its head, the nonce of TLS 1.2, the type and the tag.
const EXTRA: usize = 5 + 8 + 1 + 16;

fn pack<C: Side>(
    c: &mut C,
    rest: &mut [u8],
    (parts, fragment): (&[&[u8]], usize),
    out: &mut Sealed,
) -> bool {
    let sealed = traffic(c, rest, |w| {
        let mut joined = std::mem::take(&mut out.joined);
        joined.clear();
        let mut run = |bytes: &[u8]| {
            // (and a KeyUpdate that may go first)
            let mut room = bytes.len() + (bytes.len() / RECORD + 2) * EXTRA + 64;
            loop {
                match w.encrypt(bytes, out.spare(room)) {
                    Ok(n) => {
                        out.len += n;
                        return true;
                    }
                    Err(EncryptError::InsufficientSize(s)) if s.required_size > room => {
                        room = s.required_size;
                    }
                    Err(_) => return false,
                }
            }
        };
        let mut one = |bytes: &[u8]| match fragment < RECORD {
            true => bytes.chunks(fragment).all(&mut run),
            false => run(bytes),
        };
        let mut is_good = true;
        for (i, part) in parts.iter().enumerate() {
            let mut part = *part;
            if !joined.is_empty() {
                let (head, rest) = part.split_at(part.len().min(RECORD - joined.len()));
                joined.extend_from_slice(head);
                part = rest;
                if joined.len() == RECORD {
                    is_good &= one(&joined);
                    joined.clear();
                }
            }
            // Full records come straight from the part; what is left waits for the next one.
            let is_last = i + 1 == parts.len();
            let full = if is_last {
                part.len()
            } else {
                part.len() / RECORD * RECORD
            };
            let (full, rest) = part.split_at(full);
            if !full.is_empty() {
                is_good &= one(full);
            }
            joined.extend_from_slice(rest);
        }
        if !joined.is_empty() {
            is_good &= one(&joined);
        }
        (is_good, joined)
    });
    match sealed {
        Some((is_good, joined)) => {
            out.joined = joined;
            is_good
        }
        None => false,
    }
}

fn end<C: Side>(c: &mut C, rest: &mut [u8], out: &mut Sealed) {
    let n = traffic(c, rest, |w| {
        w.queue_close_notify(out.spare(EXTRA + 32)).unwrap_or(0)
    });
    out.len += n.unwrap_or(0);
}

/// The ClientHello of a client whose context allows TLS 1.0 or 1.1 only. We cannot go on from a ServerHello, but the
/// peer says itself what it thinks of the version: its alert is the error of the connection, as in node.
fn old_hello(version: u16) -> Option<Vec<u8>> {
    let [major, minor] = version.to_be_bytes();
    let mut body = vec![major, minor];
    let mut random = [0u8; 32];
    aws_lc_rs::rand::fill(&mut random).ok()?;
    body.extend_from_slice(&random);
    // No session; ECDHE with AES and SHA-1; no compression; two groups and the form of a point.
    body.extend_from_slice(&[0, 0, 6, 0xc0, 0x14, 0xc0, 0x13, 0x00, 0x2f, 1, 0]);
    let extensions: &[u8] = &[0, 10, 0, 6, 0, 4, 0, 23, 0, 24, 0, 11, 0, 2, 1, 0];
    body.extend_from_slice(&[0, extensions.len() as u8]);
    body.extend_from_slice(extensions);
    let mut out = vec![
        0x16,
        3,
        1,
        0,
        body.len() as u8 + 4,
        1,
        0,
        0,
        body.len() as u8,
    ];
    out.extend_from_slice(&body);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_debug_redacts_secrets() {
        let tok = [0xabu8; 32];
        let s = format!("{:?}", Event::Session(tok));
        assert!(!s.contains("171") && !s.contains("ab"), "{s}");
        assert!(s.contains("redacted"), "{s}");

        let kl = format!(
            "{:?}",
            Event::KeyLog(b"CLIENT_RANDOM deadbeef cafebabe\n".to_vec())
        );
        assert!(!kl.contains("deadbeef") && !kl.contains("cafebabe"), "{kl}");
        assert!(kl.contains("redacted"), "{kl}");

        let st = format!(
            "{:?}",
            Event::Store(b"SECRET_ID".to_vec(), b"SECRET_DATA".to_vec())
        );
        assert!(!st.contains("SECRET"), "{st}");
    }
}
