// Copyright (c) 2018 Fedor Indutny. MIT license (THIRD-PARTY-LICENSE, "llhttp").
// Copyright Node.js contributors. MIT license (THIRD-PARTY-LICENSE, "Node.js").
// Ported for ep9 from llhttp v9.4.3 (src/llhttp/{http,url}.ts, src/native/http.c) and the part of
// src/node_http_parser.cc of node v24.22.1 that needs no JS.

//! The parser of `node:http`: requests and responses, with the grammar, the errors and the places of llhttp
//! as node uses it. ([`crate::Conn`] is the parser of `Ep9.serve`: requests only, stricter, one head in one
//! buffer.) No IO, no JS, no `unsafe`.
//!
//! ```text
//!  p.start_input();                              one piece of bytes, of any length
//!  loop { match p.next(piece) {
//!    Begin           a message starts
//!    Limit           the first header of a head or of the trailers: set_limit(n)
//!    Fields          31 headers, or the trailers: field(i), url(); they are gone at the next call
//!    Head            the head is complete: field(i), url(), method(), status(), ..; then answer(n)
//!    Body(from, to)  a part of the body: piece[from..to]
//!    End             the message is complete
//!    Upgrade         piece[at()..] is of another protocol
//!    Fault           fault(): code, reason, at; each later call gives it again
//!    More            the piece is used up; the texts of an open head are kept in the parser
//!  } }
//!  p.finish()                                    the connection ended
//! ```
//!
//! The caller is asked, it is not called back: so it can let the parser go, run JS and come again.
//!
//! A state is a node of llhttp's grammar that waits for a byte. The place of an error is the one that llhttp
//! gives: behind the byte for a byte that a node takes, at the byte for one that it only looks at.
//! `tests/node_parser.rs` has the events of llhttp's own test files, made with the C code of node.

mod words;

use words::{ALPHA, QUOTED, TOKEN, URL, USERINFO, VALUE, is, skip, skip_value};
pub use words::{METHODS, is_token, is_value};

/// The lenient flags of node (`HTTPParser.kLenient*`).
pub mod lenient {
    #![allow(missing_docs)]
    pub const HEADERS: u16 = 1;
    pub const CHUNKED_LENGTH: u16 = 1 << 1;
    pub const KEEP_ALIVE: u16 = 1 << 2;
    pub const TRANSFER_ENCODING: u16 = 1 << 3;
    pub const VERSION: u16 = 1 << 4;
    pub const DATA_AFTER_CLOSE: u16 = 1 << 5;
    pub const OPTIONAL_LF_AFTER_CR: u16 = 1 << 6;
    pub const OPTIONAL_CRLF_AFTER_CHUNK: u16 = 1 << 7;
    pub const OPTIONAL_CR_BEFORE_LF: u16 = 1 << 8;
    pub const SPACES_AFTER_CHUNK_SIZE: u16 = 1 << 9;
    pub const HEADER_VALUE_RELAXED: u16 = 1 << 10;
    /// All but the relaxed values.
    pub const ALL: u16 = (1 << 10) - 1;
}

/// The headers that go to the caller at once: with one more, those before it go first ([`Event::Fields`]).
const FIELDS: usize = 31;
/// The most bytes of the extensions of one chunk.
const MAX_EXTENSIONS: u64 = 16384;
/// A text buffer above this size is not kept for the next message.
const KEPT: usize = 16384;

/// What a parser reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Requests (a server).
    Request,
    /// Responses (a client).
    Response,
}

/// What [`Parser::next`] found (module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The piece is used up.
    More,
    /// A message starts.
    Begin,
    /// The limit of the header count is needed: [`Parser::set_limit`].
    Limit,
    /// Headers that the caller must take now.
    Fields,
    /// The head is complete: [`Parser::answer`] must come next.
    Head,
    /// Bytes of the body: from, to.
    Body(usize, usize),
    /// The message is complete.
    End,
    /// The bytes behind [`Parser::at`] are of another protocol.
    Upgrade,
    /// [`Parser::fault`].
    Fault,
}

/// An error, with the words of node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    /// `error.code`.
    pub code: &'static str,
    /// `error.reason`.
    pub reason: &'static str,
    /// `error.bytesParsed`.
    pub at: usize,
}

/// The flags of a message (`FLAGS` of llhttp).
mod flag {
    pub(super) const KEEP_ALIVE: u16 = 1;
    pub(super) const CLOSE: u16 = 1 << 1;
    pub(super) const CONNECTION_UPGRADE: u16 = 1 << 2;
    pub(super) const CHUNKED: u16 = 1 << 3;
    pub(super) const UPGRADE: u16 = 1 << 4;
    pub(super) const LENGTH: u16 = 1 << 5;
    pub(super) const SKIP_BODY: u16 = 1 << 6;
    pub(super) const TRAILING: u16 = 1 << 7;
    pub(super) const ENCODING: u16 = 1 << 9;
}

/// The header that is read now (`HEADER_STATE` of llhttp).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Header {
    General,
    Connection,
    Length,
    Encoding,
    Upgrade,
    KeepAlive,
    Close,
    ConnectionUpgrade,
    Chunked,
}

/// What the end of the connection means now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Finish {
    Safe,
    /// It is the end of the body.
    Ends,
    Unsafe,
}

/// A text that grows with the bytes that come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Text {
    Url,
    Status,
    Name,
    Value,
    Extension,
}

/// The nodes of llhttp's grammar that wait for a byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Start,
    // the first line of a request
    Method,
    FirstSpace,
    Spaces,
    UrlStart,
    UrlSchema,
    UrlDelimiter,
    UrlServer,
    UrlServerAt,
    UrlPath,
    UrlQuery,
    UrlFragment,
    Http09,
    UrlDone,
    UrlDone09,
    ProtocolStart,
    // the protocol: both kinds
    Protocol,
    Slash,
    Major,
    Dot,
    Minor,
    VersionEnd,
    VersionLf,
    Pri,
    // the first line of a response
    AfterVersion,
    Status1,
    Status2,
    Status3,
    StatusEnd,
    StatusText,
    StatusLf,
    // headers
    HeadersStart,
    FieldStart,
    Field,
    FieldSpaces,
    ValueSpaces,
    ValueSpacesLf,
    ValueFold,
    Value,
    ValueEnd,
    ValueLenient,
    ValueRelaxed,
    ValueLf,
    ValueAfter,
    TeChunked,
    TeChunkedLast,
    TeToken,
    TeSpaces,
    Length,
    LengthSpaces,
    Connection,
    ConnectionEnd,
    ConnectionToken,
    HeadersLf,
    // the body
    Answer,
    Body,
    BodyToEnd,
    ChunkSizeFirst,
    ChunkSize,
    ChunkSizeEnd,
    ChunkLf,
    Extensions,
    ExtensionName,
    ExtensionValue,
    Quoted,
    QuotedPair,
    QuotedEnd,
    ChunkData,
    ChunkDataEnd,
    // the end of a message: no byte is needed
    Complete,
    AfterComplete,
    CompleteUpgrade,
    Cleanup,
    Closed,
}

/// A text of the head: in the piece of now, or in `Parser::kept`.
#[derive(Clone, Copy, Debug, Default)]
struct Span {
    from: usize,
    len: usize,
    is_kept: bool,
}

/// How a word of the grammar ended.
enum Word {
    More,
    Done,
    Wrong,
}

/// The parser (module docs).
#[derive(Debug)]
pub struct Parser {
    kind: Kind,
    state: State,
    header: Header,
    finish: Finish,
    lenient: u16,
    flags: u16,
    method: u8,
    major: u8,
    minor: u8,
    upgrade: bool,
    /// A message was complete before.
    status: u16,
    length: u64,
    fault: Option<Fault>,
    /// [`Parser::pause`] ran: the next piece is refused.
    is_paused: bool,
    /// The bytes of the word that is read now, over the end of a piece, and which word it is.
    seen: usize,
    which: u8,
    /// The place in the piece.
    at: usize,
    /// The text that is open, and where it starts in the piece.
    open: Option<(Text, usize)>,
    // ---- what node's binding counts
    head_read: u64,
    max_head: u64,
    extensions: u64,
    pairs: f64,
    limit: Option<f64>,
    flushed: bool,
    /// The headers were handed out: the next call forgets them.
    taken: bool,
    // ---- the texts
    url: Span,
    message: Span,
    names: Vec<Span>,
    values: Vec<Span>,
    kept: Vec<u8>,
}

fn part(input: &[u8], from: usize, to: usize) -> &[u8] {
    input.get(from..to).unwrap_or_default()
}

/// A line end or a space, HTAB and FF excluded.
fn is_line_or_space(b: u8) -> bool {
    matches!(b, b' ' | b'\r' | b'\n')
}

fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

impl Parser {
    /// A parser for `kind`. A head of `max_head` bytes or more is refused.
    pub fn new(kind: Kind, max_head: u64, lenient: u16) -> Parser {
        Parser {
            kind,
            state: State::Start,
            header: Header::General,
            finish: Finish::Safe,
            lenient,
            flags: 0,
            method: 0,
            major: 0,
            minor: 0,
            upgrade: false,
            status: 0,
            length: 0,
            fault: None,
            is_paused: false,
            seen: 0,
            which: 0,
            at: 0,
            open: None,
            head_read: 0,
            max_head,
            extensions: 0,
            pairs: 0.0,
            limit: None,
            flushed: false,
            taken: false,
            url: Span::default(),
            message: Span::default(),
            names: Vec::new(),
            values: Vec::new(),
            kept: Vec::new(),
        }
    }

    /// [`Parser::new`] in place: the buffers stay.
    pub fn reset(&mut self, kind: Kind, max_head: u64, lenient: u16) {
        let mut names = std::mem::take(&mut self.names);
        let mut values = std::mem::take(&mut self.values);
        let mut kept = std::mem::take(&mut self.kept);
        names.clear();
        values.clear();
        kept.clear();
        kept.shrink_to(KEPT);
        *self = Parser {
            names,
            values,
            kept,
            ..Parser::new(kind, max_head, lenient)
        };
    }

    // ---- what the caller reads ------------------------------------------------------------------------

    /// The place in the piece: the bytes that are parsed.
    pub fn at(&self) -> usize {
        self.at
    }

    /// The error, if there was one.
    pub fn fault(&self) -> Option<Fault> {
        self.fault
    }

    /// The kind of the messages.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The method, a place in [`METHODS`].
    pub fn method(&self) -> u8 {
        self.method
    }

    /// The version: major, minor.
    pub fn version(&self) -> (u8, u8) {
        (self.major, self.minor)
    }

    /// The status of a response.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// The message asks for another protocol (or it is a CONNECT).
    pub fn is_upgrade(&self) -> bool {
        self.upgrade
    }

    /// Headers went out with [`Event::Fields`] since [`Parser::reset`]: then node hands out the rest that way too.
    pub fn is_flushed(&self) -> bool {
        self.flushed
    }

    /// The caller handed out headers and the target of now in the way of [`Event::Fields`].
    pub fn set_flushed(&mut self) {
        self.flushed = true;
        self.url = Span::default();
    }

    /// The headers that are there, whole ones only.
    pub fn fields(&self) -> usize {
        self.values.len()
    }

    /// The name and the value of header `i`; the value has no SP and no HTAB at its end.
    pub fn field<'a>(&'a self, i: usize, input: &'a [u8]) -> (&'a [u8], &'a [u8]) {
        let name = self.names.get(i).map(|s| self.text(s, input));
        let mut value = self
            .values
            .get(i)
            .map(|s| self.text(s, input))
            .unwrap_or_default();
        while let Some((b' ' | b'\t', rest)) = value.split_last() {
            value = rest;
        }
        (name.unwrap_or_default(), value)
    }

    /// The target of a request.
    pub fn url<'a>(&'a self, input: &'a [u8]) -> &'a [u8] {
        self.text(&self.url, input)
    }

    /// The text behind the status.
    pub fn status_message<'a>(&'a self, input: &'a [u8]) -> &'a [u8] {
        self.text(&self.message, input)
    }

    fn text<'a>(&'a self, s: &Span, input: &'a [u8]) -> &'a [u8] {
        let from = if s.is_kept { &self.kept } else { input };
        part(from, s.from, s.from + s.len)
    }

    /// Does the connection stay open behind this message?
    pub fn should_keep_alive(&self) -> bool {
        let stays = if self.major > 0 && self.minor > 0 {
            self.flags & flag::CLOSE == 0
        } else {
            self.flags & flag::KEEP_ALIVE != 0
        };
        stays && !self.needs_end()
    }

    /// Does only the end of the connection end this message?
    fn needs_end(&self) -> bool {
        if self.kind == Kind::Request
            || self.status / 100 == 1
            || matches!(self.status, 204 | 304)
            || self.flags & flag::SKIP_BODY != 0
        {
            return false;
        }
        if self.flags & flag::ENCODING != 0 && self.flags & flag::CHUNKED == 0 {
            return true;
        }
        self.flags & (flag::CHUNKED | flag::LENGTH) == 0
    }

    // ---- what the caller says -------------------------------------------------------------------------

    /// A new piece starts.
    pub fn start_input(&mut self) {
        self.at = 0;
        if self.is_paused {
            self.pause_with("Paused");
        }
        if let Some((_, from)) = &mut self.open {
            *from = 0;
        }
    }

    /// The most items of the header list, 2 for each header; 0 for no limit. The answer to [`Event::Limit`].
    pub fn set_limit(&mut self, limit: f64) {
        self.limit = Some(if limit > 0.0 { limit } else { 0.0 });
    }

    /// The answer to [`Event::Head`]: 0; 1 if the message has no body; 2 if the rest is of another protocol.
    pub fn answer(&mut self, answer: i32) {
        self.forget_fields();
        self.keep_url();
        match answer {
            0 => {}
            1 => self.flags |= flag::SKIP_BODY,
            2 => {
                self.upgrade = true;
                self.flags |= flag::SKIP_BODY;
            }
            21 => self.pause_with("Paused by on_headers_complete"),
            _ => {
                self.stop("HPE_CB_HEADERS_COMPLETE", "User callback error");
                return;
            }
        }
        self.state = State::Answer;
    }

    /// Nothing more is parsed: each later call gives this error.
    pub fn stop(&mut self, code: &'static str, reason: &'static str) {
        self.fault = Some(Fault {
            code,
            reason,
            at: self.at,
        });
    }

    /// The next piece is refused with `HPE_PAUSED`, until [`Parser::resume`]. A piece that is parsed now goes on to its
    /// end: llhttp looks for this error only where a piece starts.
    pub fn pause(&mut self) {
        self.is_paused = self.fault.is_none();
    }

    fn pause_with(&mut self, reason: &'static str) {
        if self.fault.is_none() {
            self.stop(PAUSED, reason);
        }
    }

    /// Ends [`Parser::pause`].
    pub fn resume(&mut self) {
        self.is_paused = false;
        if self.fault.is_some_and(|f| f.code == PAUSED) {
            self.fault = None;
        }
    }

    /// The connection ended. `Ok(true)`: that was the end of the message.
    pub fn finish(&mut self) -> Result<bool, Fault> {
        if self.fault.is_some() || self.is_paused {
            return Ok(false);
        }
        match self.finish {
            Finish::Safe => Ok(false),
            Finish::Ends => Ok(true),
            Finish::Unsafe => Err(Fault {
                code: "HPE_INVALID_EOF_STATE",
                reason: "Invalid EOF state",
                at: 0,
            }),
        }
    }

    // ---- the texts ------------------------------------------------------------------------------------

    fn forget_fields(&mut self) {
        self.names.clear();
        self.values.clear();
        self.pairs = 0.0;
        self.limit = None;
    }

    /// Forgets the kept texts but the target: node hands it out with the trailers too. (It is the first text of a
    /// message, so it stands at the start.)
    fn keep_url(&mut self) {
        let end = if self.url.is_kept {
            self.url.from + self.url.len
        } else {
            0
        };
        self.kept.truncate(end);
    }

    /// The bytes `from..to` of the piece belong to the open text `text`: node's callbacks of a span. `skip`: the
    /// bytes behind `to` that are parsed too, for the place of an error. `Some`: an error, or something that the
    /// caller must do first; then the same step runs again.
    #[inline]
    fn grow(
        &mut self,
        input: &[u8],
        text: Text,
        (from, to): (usize, usize),
        skip: usize,
    ) -> Option<Event> {
        let len = to - from;
        if text == Text::Extension {
            self.extensions += len as u64;
            if self.extensions > MAX_EXTENSIONS {
                let why = "Chunk extensions overflow";
                return Some(self.fail("HPE_CHUNK_EXTENSIONS_OVERFLOW", why, to + skip));
            }
            return None;
        }
        if self.head_read + len as u64 >= self.max_head {
            return Some(self.overflow(to + skip));
        }
        let is_new = self.names.len() == self.values.len();
        if text == Text::Name && is_new {
            if self.kind == Kind::Request {
                let Some(limit) = self.limit else {
                    return Some(Event::Limit);
                };
                if limit > 0.0 && self.pairs + 2.0 > limit {
                    return Some(self.overflow(to + skip));
                }
            }
            if self.names.len() == FIELDS {
                self.taken = true;
                return Some(Event::Fields);
            }
            self.pairs += 2.0;
            self.names.push(Span::default());
        } else if text == Text::Value && !is_new {
            self.values.push(Span::default());
        }
        self.head_read += len as u64;
        let slot = match text {
            Text::Url => &mut self.url,
            Text::Status => &mut self.message,
            Text::Name => self.names.last_mut()?,
            Text::Value => self.values.last_mut()?,
            Text::Extension => return None,
        };
        if slot.len == 0 {
            *slot = Span {
                from,
                len,
                is_kept: false,
            };
        } else if !slot.is_kept && slot.from + slot.len == from {
            slot.len += len;
        } else {
            if !slot.is_kept {
                let at = self.kept.len();
                self.kept
                    .extend_from_slice(part(input, slot.from, slot.from + slot.len));
                (slot.from, slot.is_kept) = (at, true);
            } else if slot.from + slot.len != self.kept.len() {
                let at = self.kept.len();
                self.kept
                    .extend_from_within(slot.from..slot.from + slot.len);
                slot.from = at;
            }
            self.kept.extend_from_slice(part(input, from, to));
            slot.len += len;
        }
        None
    }

    fn overflow(&mut self, at: usize) -> Event {
        self.fail("HPE_HEADER_OVERFLOW", "Header overflow", at)
    }

    /// The open text ends at `to`; the place goes to `to + skip`.
    #[inline]
    fn close(&mut self, input: &[u8], to: usize, skip: usize) -> Option<Event> {
        if let Some((text, from)) = self.open {
            let e = self.grow(input, text, (from, to), skip);
            if e.is_some() {
                return e;
            }
        }
        self.open = None;
        self.at = to + skip;
        None
    }

    /// The piece is used up: the texts that are in it go into the parser.
    #[cold]
    fn more(&mut self, input: &[u8]) -> Event {
        self.at = input.len();
        if let Some((text, from)) = self.open {
            let e = self.grow(input, text, (from, input.len()), 0);
            if let Some(e) = e {
                return e;
            }
            self.open = Some((text, input.len()));
        }
        let kept = &mut self.kept;
        let mut keep = |s: &mut Span| {
            if !s.is_kept && s.len > 0 {
                let at = kept.len();
                kept.extend_from_slice(part(input, s.from, s.from + s.len));
                (s.from, s.is_kept) = (at, true);
            }
        };
        keep(&mut self.url);
        keep(&mut self.message);
        // (in the order of the bytes: the text that is not complete is the last one)
        for (i, name) in self.names.iter_mut().enumerate() {
            keep(name);
            if let Some(value) = self.values.get_mut(i) {
                keep(value);
            }
        }
        Event::More
    }

    #[cold]
    fn fail(&mut self, code: &'static str, reason: &'static str, at: usize) -> Event {
        self.at = at;
        self.fault = Some(Fault { code, reason, at });
        Event::Fault
    }

    fn is_lenient(&self, flag: u16) -> bool {
        self.lenient & flag != 0
    }

    /// Reads the rest of `word` (small letters match large ones if `fold`).
    fn word(&mut self, input: &[u8], word: &[u8], fold: bool) -> Word {
        while let Some(&want) = word.get(self.seen) {
            let Some(&b) = input.get(self.at) else {
                return Word::More;
            };
            if b != want && !(fold && b.to_ascii_lowercase() == want) {
                self.seen = 0;
                return Word::Wrong;
            }
            self.seen += 1;
            self.at += 1;
        }
        self.seen = 0;
        Word::Done
    }

    /// The flags of the header value that ended (`setHeaderFlags` of llhttp).
    fn set_header_flags(&mut self) {
        let flag = match self.header {
            Header::KeepAlive => flag::KEEP_ALIVE,
            Header::Close => flag::CLOSE,
            Header::ConnectionUpgrade => flag::CONNECTION_UPGRADE,
            Header::Chunked => {
                self.flags |= flag::CHUNKED;
                return;
            }
            _ => return,
        };
        self.flags |= flag;
        self.header = Header::Connection;
    }

    // ---- the grammar ------------------------------------------------------------------------------------

    /// The next event of the piece `input` (module docs).
    pub fn next(&mut self, input: &[u8]) -> Event {
        if self.fault.is_some() {
            return Event::Fault;
        }
        if self.taken {
            self.taken = false;
            let pairs = self.pairs;
            let limit = self.limit;
            self.forget_fields();
            (self.pairs, self.limit) = (pairs, limit);
        }
        loop {
            if let Some(e) = self.step(input) {
                return e;
            }
        }
    }

    /// One node of the grammar. `None`: the next one can run.
    #[allow(clippy::too_many_lines)] // (one arm for each node of llhttp)
    fn step(&mut self, input: &[u8]) -> Option<Event> {
        use State as S;
        let p = self.at;
        // The nodes that need no byte.
        match self.state {
            S::Answer => return self.after_head(),
            S::Complete | S::CompleteUpgrade => {
                if !self.names.is_empty() {
                    self.taken = true;
                    return Some(Event::Fields);
                }
                self.pairs = 0.0;
                self.keep_url();
                self.state = match self.state {
                    S::CompleteUpgrade => S::AfterComplete,
                    _ if self.which == UPGRADE_AFTER && self.upgrade => S::AfterComplete,
                    _ => S::Cleanup,
                };
                self.which = 0;
                return Some(Event::End);
            }
            S::AfterComplete => {
                self.state = S::Cleanup;
                return Some(Event::Upgrade);
            }
            S::Cleanup => {
                let stays = self.should_keep_alive();
                self.finish = Finish::Safe;
                self.flags = 0;
                if stays {
                    self.length = 0;
                }
                self.state = if stays || self.is_lenient(lenient::KEEP_ALIVE) {
                    S::Start
                } else {
                    S::Closed
                };
                return None;
            }
            S::Body | S::ChunkData => {
                let rest = (input.len() - p) as u64;
                if rest == 0 {
                    return Some(self.more(input));
                }
                if rest >= self.length {
                    self.at = p + self.length as usize;
                    self.length = 0;
                    self.state = if self.state == S::Body {
                        self.which = UPGRADE_AFTER;
                        S::Complete
                    } else {
                        S::ChunkDataEnd
                    };
                } else {
                    self.length -= rest;
                    self.at = input.len();
                }
                return Some(Event::Body(p, self.at));
            }
            S::BodyToEnd => {
                if p == input.len() {
                    return Some(self.more(input));
                }
                self.at = input.len();
                return Some(Event::Body(p, self.at));
            }
            _ => {}
        }
        let Some(&b) = input.get(p) else {
            return Some(self.more(input));
        };
        match self.state {
            // ---- between two messages
            S::Start => {
                if matches!(b, b'\r' | b'\n') {
                    self.at += 1;
                    return None;
                }
                self.finish = Finish::Unsafe;
                self.forget_fields();
                self.kept.clear();
                (self.url, self.message) = (Span::default(), Span::default());
                self.extensions = 0;
                self.seen = 0;
                self.state = match self.kind {
                    Kind::Request => S::Method,
                    Kind::Response => S::Protocol,
                };
                return Some(Event::Begin);
            }
            S::Closed => {
                self.at += 1;
                if !matches!(b, b'\r' | b'\n') && !self.is_lenient(lenient::DATA_AFTER_CLOSE) {
                    let why = "Data after `Connection: close`";
                    return Some(self.fail("HPE_CLOSED_CONNECTION", why, p + 1));
                }
            }

            // ---- the first line of a request
            S::Method => return self.read_method(input),
            S::FirstSpace => {
                if b != b' ' {
                    return Some(self.fail(INVALID_METHOD, "Expected space after method", p));
                }
                self.at += 1;
                self.state = S::Spaces;
            }
            S::Spaces => {
                if b == b' ' {
                    self.at += 1;
                    return None;
                }
                if matches!(b, b'\t' | b'\x0c') {
                    return Some(self.fail(INVALID_URL, URL_CHARACTERS, p + 1));
                }
                self.open = Some((Text::Url, p));
                self.state = if self.method == words::CONNECT {
                    S::UrlServer
                } else {
                    S::UrlStart
                };
            }
            S::UrlStart
            | S::UrlSchema
            | S::UrlDelimiter
            | S::UrlServer
            | S::UrlServerAt
            | S::UrlPath
            | S::UrlQuery
            | S::UrlFragment => return self.read_url(input, b),
            S::Http09 => match self.word(input, b"\r\n", false) {
                Word::More => return Some(self.more(input)),
                Word::Wrong => return Some(self.fail(INVALID_URL, "Expected CRLF", self.at)),
                Word::Done => self.enter_http09(),
            },
            // (each node of the URL grammar refuses these two bytes, also the two behind the target)
            S::UrlDone | S::UrlDone09 => {
                if matches!(b, b'\t' | b'\x0c') {
                    return Some(self.fail(INVALID_URL, URL_CHARACTERS, p + 1));
                }
                self.state = if self.state == S::UrlDone {
                    S::ProtocolStart
                } else {
                    S::HeadersStart
                };
            }
            S::ProtocolStart => {
                if b == b' ' {
                    self.at += 1;
                } else {
                    self.state = S::Protocol;
                }
            }

            // ---- the protocol and its version
            S::Protocol => {
                if self.seen == 0 {
                    self.which = match b {
                        b'R' => 1,
                        b'I' => 2,
                        _ => 0,
                    };
                }
                let words: [&[u8]; 3] = [b"HTTP", b"RTSP", b"ICE"];
                let which = self.which;
                let word = words.get(usize::from(which)).copied().unwrap_or_default();
                match self.word(input, word, false) {
                    Word::More => return Some(self.more(input)),
                    Word::Wrong => return Some(self.fail(INVALID_CONSTANT, PROTOCOL, self.at)),
                    Word::Done => {}
                }
                self.which = 0;
                if self.kind == Kind::Request {
                    let m = self.method;
                    let (is_good, why) = match which {
                        0 => (words::is_http(m), "Invalid method for HTTP/x.x request"),
                        1 => (words::is_rtsp(m), "Invalid method for RTSP/x.x request"),
                        _ => (
                            m == words::SOURCE,
                            "Expected SOURCE method for ICE/x.x request",
                        ),
                    };
                    if !is_good {
                        return Some(self.fail(INVALID_CONSTANT, why, self.at));
                    }
                }
                self.state = S::Slash;
            }
            S::Slash => {
                if b != b'/' {
                    return Some(self.fail(INVALID_CONSTANT, PROTOCOL, p));
                }
                self.at += 1;
                self.state = S::Major;
            }
            S::Major => {
                if !b.is_ascii_digit() {
                    return Some(self.fail(INVALID_VERSION, "Invalid major version", p));
                }
                self.at += 1;
                self.major = b - b'0';
                self.state = S::Dot;
            }
            S::Dot => {
                if b != b'.' {
                    return Some(self.fail(INVALID_VERSION, "Expected dot", p));
                }
                self.at += 1;
                self.state = S::Minor;
            }
            S::Minor => {
                if !b.is_ascii_digit() {
                    return Some(self.fail(INVALID_VERSION, "Invalid minor version", p));
                }
                self.at += 1;
                self.minor = b - b'0';
                let is_known = matches!(self.version(), (0, 9) | (1, 0 | 1) | (2, 0));
                if !is_known && !self.is_lenient(lenient::VERSION) {
                    return Some(self.fail(INVALID_VERSION, "Invalid HTTP version", p + 1));
                }
                self.state = match self.kind {
                    Kind::Response => S::AfterVersion,
                    Kind::Request if self.method == words::PRI => S::Pri,
                    Kind::Request => S::VersionEnd,
                };
            }
            S::VersionEnd => {
                let is_good = match b {
                    b'\r' => true,
                    b'\n' => self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF),
                    _ => return Some(self.fail(INVALID_VERSION, CRLF_AFTER_VERSION, p)),
                };
                if !is_good {
                    return Some(self.fail(INVALID_VERSION, CRLF_AFTER_VERSION, p + 1));
                }
                self.at += 1;
                self.state = S::VersionLf;
            }
            S::VersionLf => {
                if let Some(e) = self.line_feed(b, CRLF_AFTER_VERSION) {
                    return Some(e);
                }
                self.state = S::HeadersStart;
            }
            S::Pri => match self.word(input, b"\r\n\r\nSM\r\n\r\n", false) {
                Word::More => return Some(self.more(input)),
                Word::Wrong => {
                    let why = "Expected HTTP/2 Connection Preface";
                    return Some(self.fail(INVALID_VERSION, why, self.at));
                }
                Word::Done => {
                    let why = "Pause on PRI/Upgrade";
                    return Some(self.fail("HPE_PAUSED_H2_UPGRADE", why, self.at));
                }
            },

            // ---- the first line of a response
            S::AfterVersion => {
                if b != b' ' {
                    return Some(self.fail(INVALID_VERSION, "Expected space after version", p));
                }
                self.at += 1;
                self.status = 0;
                self.state = S::Status1;
            }
            S::Status1 | S::Status2 | S::Status3 => {
                if !b.is_ascii_digit() {
                    return Some(self.fail(INVALID_STATUS, "Invalid status code", p));
                }
                self.at += 1;
                self.status = self.status * 10 + u16::from(b - b'0');
                self.state = match self.state {
                    S::Status1 => S::Status2,
                    S::Status2 => S::Status3,
                    _ => S::StatusEnd,
                };
            }
            S::StatusEnd => {
                let why = "Invalid response status";
                self.at += 1;
                self.state = match b {
                    b' ' => {
                        self.open = Some((Text::Status, p + 1));
                        S::StatusText
                    }
                    b'\r' => S::StatusLf,
                    b'\n' if self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF) => S::HeadersStart,
                    b'\n' => return Some(self.fail(INVALID_STATUS, why, p + 1)),
                    _ => return Some(self.fail(INVALID_STATUS, why, p)),
                };
            }
            S::StatusText => {
                let rest = part(input, p, input.len());
                let Some(n) = rest.iter().position(|b| matches!(b, b'\r' | b'\n')) else {
                    return Some(self.more(input));
                };
                let end = p + n;
                if let Some(e) = self.close(input, end, 1) {
                    return Some(e);
                }
                self.state = if input.get(end) == Some(&b'\r') {
                    S::StatusLf
                } else if self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF) {
                    S::HeadersStart
                } else {
                    let why = "Missing expected CR after response line";
                    return Some(self.fail(CR_EXPECTED, why, end + 1));
                };
            }
            S::StatusLf => {
                if let Some(e) = self.line_feed(b, "Expected LF after CR") {
                    return Some(e);
                }
                self.state = S::HeadersStart;
            }

            // ---- a header
            S::HeadersStart => {
                if b == b' ' {
                    self.at += 1;
                    if !self.is_lenient(lenient::HEADERS) {
                        let why = "Unexpected space after start line";
                        return Some(self.fail("HPE_UNEXPECTED_SPACE", why, p + 1));
                    }
                }
                self.state = S::FieldStart;
            }
            S::FieldStart => match b {
                b'\r' => {
                    self.at += 1;
                    self.state = S::HeadersLf;
                }
                b'\n' => {
                    self.at += 1;
                    if !self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF) {
                        return Some(self.fail(INVALID_TOKEN, "Invalid header field char", p + 1));
                    }
                    return self.headers_end();
                }
                b':' => return Some(self.fail(INVALID_TOKEN, "Invalid header token", p)),
                _ => {
                    self.open = Some((Text::Name, p));
                    self.header = Header::General;
                    self.which = 0;
                    self.state = S::Field;
                }
            },
            S::Field => return self.read_name(input),
            S::FieldSpaces => {
                if b == b' ' {
                    self.at += 1;
                } else {
                    if b != b':' {
                        // (`Connection x`: a name of its own from here on)
                        self.which = PLAIN_NAME;
                    }
                    self.state = S::Field;
                }
            }
            S::ValueSpaces => match b {
                b' ' | b'\t' => self.at += 1,
                b'\r' => {
                    self.at += 1;
                    self.state = S::ValueSpacesLf;
                }
                b'\n' => {
                    self.at += 1;
                    if !self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF) {
                        return Some(self.fail(INVALID_TOKEN, VALUE_CHARACTER, p + 1));
                    }
                    self.state = S::ValueFold;
                }
                _ => {
                    self.open = Some((Text::Value, p));
                    return self.start_value(input);
                }
            },
            S::ValueSpacesLf => {
                if b == b'\n' {
                    self.at += 1;
                } else if !self.is_lenient(lenient::HEADERS) {
                    return Some(self.fail(STRICT, "Expected LF after CR", p));
                }
                self.state = S::ValueFold;
            }
            S::ValueFold => {
                if is_blank(b) {
                    self.at += 1;
                    if !self.is_lenient(lenient::HEADERS) {
                        return Some(self.fail(INVALID_TOKEN, VALUE_CHARACTER, p + 1));
                    }
                    self.state = S::ValueSpaces;
                    return None;
                }
                match self.header {
                    Header::Length => {
                        return Some(self.fail(INVALID_LENGTH, "Empty Content-Length", p));
                    }
                    Header::Encoding => {
                        return Some(self.fail(INVALID_ENCODING, "Empty Transfer-Encoding", p));
                    }
                    _ => {}
                }
                self.set_header_flags();
                self.open = Some((Text::Value, p));
                if let Some(e) = self.close(input, p, 0) {
                    return Some(e);
                }
                self.state = S::FieldStart;
            }
            S::Value => {
                self.at = skip_value(input, p);
                if self.at < input.len() {
                    self.state = S::ValueEnd;
                }
            }
            S::ValueEnd => match b {
                b'\r' => {
                    if let Some(e) = self.close(input, p, 1) {
                        return Some(e);
                    }
                    self.state = S::ValueLf;
                }
                b'\n' => {
                    if let Some(e) = self.close(input, p, 0) {
                        return Some(e);
                    }
                    if !self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF) {
                        let why = "Missing expected CR after header value";
                        return Some(self.fail(CR_EXPECTED, why, p));
                    }
                    self.state = S::ValueLf;
                }
                _ if self.is_lenient(lenient::HEADERS) => self.state = S::ValueLenient,
                _ if self.is_lenient(lenient::HEADER_VALUE_RELAXED) => {
                    self.state = S::ValueRelaxed;
                }
                _ => {
                    if let Some(e) = self.close(input, p, 0) {
                        return Some(e);
                    }
                    return Some(self.fail(INVALID_TOKEN, VALUE_CHARACTER, p));
                }
            },
            S::ValueLenient => {
                let rest = part(input, p, input.len());
                let Some(n) = rest.iter().position(|b| matches!(b, b'\r' | b'\n')) else {
                    return Some(self.more(input));
                };
                let skip = usize::from(rest.get(n) == Some(&b'\r'));
                if let Some(e) = self.close(input, p + n, skip) {
                    return Some(e);
                }
                self.state = S::ValueLf;
            }
            S::ValueRelaxed => {
                let rest = part(input, p, input.len());
                let is_end = |b: &u8| matches!(b, b'\r' | b'\n' | 0);
                let end = p + rest.iter().position(is_end).unwrap_or(rest.len());
                self.at = end;
                match input.get(end) {
                    None => {}
                    // (`ValueEnd` would come back here)
                    Some(0) => {
                        if let Some(e) = self.close(input, end, 0) {
                            return Some(e);
                        }
                        return Some(self.fail(INVALID_TOKEN, VALUE_CHARACTER, end));
                    }
                    Some(_) => self.state = S::ValueEnd,
                }
            }
            S::ValueLf => {
                if b != b'\n' {
                    let why = "Missing expected LF after header value";
                    return Some(self.fail("HPE_LF_EXPECTED", why, p));
                }
                self.at += 1;
                self.state = S::ValueAfter;
            }
            S::ValueAfter => {
                if !is_blank(b) {
                    self.set_header_flags();
                    self.state = S::FieldStart;
                    return None;
                }
                if !self.is_lenient(lenient::HEADERS) {
                    let why = "Unexpected whitespace after header value";
                    return Some(self.fail(INVALID_TOKEN, why, p));
                }
                if self.header == Header::Chunked {
                    self.header = Header::General;
                }
                self.open = Some((Text::Value, p));
                return self.start_value(input);
            }

            // ---- the value of Transfer-Encoding
            S::TeChunked => match self.word(input, b"chunked", true) {
                Word::More => return Some(self.more(input)),
                Word::Wrong => self.state = S::TeToken,
                Word::Done => self.state = S::TeChunkedLast,
            },
            S::TeChunkedLast => match b {
                b' ' => self.at += 1,
                b'\r' | b'\n' => {
                    self.header = Header::Chunked;
                    self.state = S::ValueEnd;
                }
                b',' => {
                    if let Some(e) = self.refuse_after_chunked(input, p) {
                        return Some(e);
                    }
                    self.state = S::TeChunked;
                }
                _ => self.state = S::TeToken,
            },
            S::TeToken => {
                self.at = skip_token(input, p);
                match input.get(self.at) {
                    None => {}
                    Some(b',') => {
                        self.at += 1;
                        self.state = S::TeSpaces;
                    }
                    Some(_) => {
                        self.header = Header::General;
                        self.state = S::Value;
                    }
                }
            }
            S::TeSpaces => {
                if is_blank(b) {
                    self.at += 1;
                } else {
                    self.state = S::TeChunked;
                }
            }

            // ---- the value of Content-Length
            S::Length => {
                if !b.is_ascii_digit() {
                    self.state = S::LengthSpaces;
                    return None;
                }
                self.at += 1;
                let digit = u64::from(b - b'0');
                let length = self.length.checked_mul(10);
                let Some(length) = length.and_then(|n| n.checked_add(digit)) else {
                    if let Some(e) = self.close(input, p + 1, 0) {
                        return Some(e);
                    }
                    return Some(self.fail(INVALID_LENGTH, "Content-Length overflow", p + 1));
                };
                self.length = length;
            }
            S::LengthSpaces => match b {
                b' ' | b'\t' => self.at += 1,
                b'\r' | b'\n' => {
                    self.flags |= flag::LENGTH;
                    self.state = S::ValueEnd;
                }
                _ => {
                    if let Some(e) = self.close(input, p, 0) {
                        return Some(e);
                    }
                    let why = "Invalid character in Content-Length";
                    return Some(self.fail(INVALID_LENGTH, why, p));
                }
            },

            // ---- the value of Connection
            S::Connection => {
                if self.seen == 0 {
                    if is_blank(b) {
                        self.at += 1;
                        return None;
                    }
                    self.which = match b.to_ascii_lowercase() {
                        b'u' => 1,
                        b'k' => 2,
                        _ => 0,
                    };
                }
                let words: [(&[u8], Header); 3] = [
                    (b"close", Header::Close),
                    (b"upgrade", Header::ConnectionUpgrade),
                    (b"keep-alive", Header::KeepAlive),
                ];
                let (word, header) = words.get(usize::from(self.which)).copied()?;
                self.state = match self.word(input, word, true) {
                    Word::More => return Some(self.more(input)),
                    Word::Wrong => S::ConnectionToken,
                    Word::Done => {
                        self.header = header;
                        S::ConnectionEnd
                    }
                };
            }
            S::ConnectionEnd => match b {
                b',' => {
                    self.at += 1;
                    self.set_header_flags();
                    self.state = S::Connection;
                }
                b' ' | b'\t' => self.at += 1,
                b'\r' | b'\n' => self.state = S::ValueEnd,
                _ => {
                    self.header = Header::General;
                    self.state = S::ConnectionToken;
                }
            },
            S::ConnectionToken => {
                self.at = skip_token(input, p);
                match input.get(self.at) {
                    None => {}
                    Some(b',') => {
                        self.at += 1;
                        self.state = S::Connection;
                    }
                    Some(_) => self.state = S::ValueEnd,
                }
            }
            S::HeadersLf => {
                if let Some(e) = self.line_feed(b, "Expected LF after headers") {
                    return Some(e);
                }
                return self.headers_end();
            }

            // ---- a chunk
            S::ChunkSizeFirst | S::ChunkSize => {
                let digit = match b {
                    b'0'..=b'9' => b - b'0',
                    b'a'..=b'f' => b - b'a' + 10,
                    b'A'..=b'F' => b - b'A' + 10,
                    _ if self.state == S::ChunkSizeFirst => {
                        return Some(self.fail(INVALID_CHUNK, CHUNK_CHARACTER, p));
                    }
                    _ => {
                        self.state = S::ChunkSizeEnd;
                        return None;
                    }
                };
                self.at += 1;
                if self.length > u64::MAX >> 4 {
                    return Some(self.fail(INVALID_CHUNK, "Chunk size overflow", p + 1));
                }
                self.length = self.length << 4 | u64::from(digit);
                self.state = S::ChunkSize;
            }
            S::ChunkSizeEnd => {
                self.at += 1;
                match b {
                    b' ' | b'\t' => {
                        if !self.is_lenient(lenient::SPACES_AFTER_CHUNK_SIZE) {
                            return Some(self.fail(INVALID_CHUNK, CHUNK_CHARACTER, p + 1));
                        }
                    }
                    b'\r' => self.state = S::ChunkLf,
                    b'\n' => {
                        if !self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF) {
                            let why = "Missing expected CR after chunk size";
                            return Some(self.fail(CR_EXPECTED, why, p + 1));
                        }
                        self.state = S::ChunkLf;
                    }
                    b';' => self.state = S::Extensions,
                    _ => return Some(self.fail(INVALID_CHUNK, CHUNK_CHARACTER, p)),
                }
            }
            S::ChunkLf => {
                if let Some(e) = self.line_feed(b, "Expected LF after chunk size") {
                    return Some(e);
                }
                (self.head_read, self.extensions) = (0, 0);
                if self.length == 0 {
                    self.flags |= flag::TRAILING;
                    self.state = S::FieldStart;
                } else {
                    self.state = S::ChunkData;
                }
            }
            S::Extensions => {
                if matches!(b, b' ' | b'\r') {
                    let why = "Invalid character in chunk extensions";
                    return Some(self.fail(STRICT, why, p + 1));
                }
                self.open = Some((Text::Extension, p));
                self.state = S::ExtensionName;
            }
            S::ExtensionName | S::ExtensionValue => return self.read_extension(input),
            S::Quoted => {
                let end = skip(input, p, QUOTED);
                self.at = end;
                match input.get(end) {
                    None => {}
                    Some(b'"') => {
                        if let Some(e) = self.close(input, end + 1, 0) {
                            return Some(e);
                        }
                        self.state = S::QuotedEnd;
                    }
                    Some(b'\\') => {
                        self.at += 1;
                        self.state = S::QuotedPair;
                    }
                    Some(_) => {
                        let why = "Invalid character in chunk extensions quoted value";
                        return Some(self.bad_extension(input, end, why));
                    }
                }
            }
            S::QuotedPair => {
                if !is(b, VALUE) {
                    let why = "Invalid quoted-pair in chunk extensions quoted value";
                    return Some(self.bad_extension(input, p, why));
                }
                self.at += 1;
                self.state = S::Quoted;
            }
            S::QuotedEnd => match b {
                b';' => {
                    self.at += 1;
                    self.state = S::Extensions;
                }
                b'\r' => {
                    self.at += 1;
                    self.state = S::ChunkLf;
                }
                b'\n' => {
                    if !self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF) {
                        return Some(self.fail(CR_EXPECTED, CR_AFTER_VALUE, p));
                    }
                    self.state = S::ChunkLf;
                }
                _ => {
                    let why = "Invalid character in chunk extensions quote value";
                    return Some(self.fail(STRICT, why, p));
                }
            },
            S::ChunkDataEnd => {
                let is_second = self.seen == 1;
                let is_good = match b {
                    b'\r' if !is_second => {
                        self.seen = 1;
                        self.at += 1;
                        return None;
                    }
                    b'\n' if is_second => {
                        self.at += 1;
                        true
                    }
                    b'\n' => {
                        self.at += 1;
                        if !self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF) {
                            let why = "Missing expected CR after chunk data";
                            return Some(self.fail(CR_EXPECTED, why, p + 1));
                        }
                        true
                    }
                    _ => self.is_lenient(lenient::OPTIONAL_CRLF_AFTER_CHUNK),
                };
                if !is_good {
                    return Some(self.fail(STRICT, "Expected LF after chunk data", p));
                }
                self.seen = 0;
                self.head_read = 0;
                self.length = 0;
                self.state = S::ChunkSizeFirst;
            }
            S::Answer
            | S::Body
            | S::BodyToEnd
            | S::ChunkData
            | S::Complete
            | S::CompleteUpgrade
            | S::AfterComplete
            | S::Cleanup => {}
        }
        None
    }

    /// The LF behind a CR, with the flag that lets it out.
    fn line_feed(&mut self, b: u8, why: &'static str) -> Option<Event> {
        if b == b'\n' {
            self.at += 1;
        } else if !self.is_lenient(lenient::OPTIONAL_LF_AFTER_CR) {
            return Some(self.fail(STRICT, why, self.at));
        }
        None
    }

    fn read_method(&mut self, input: &[u8]) -> Option<Event> {
        if self.seen == 0 {
            let rest = part(input, self.at, input.len());
            let fast = if rest.starts_with(b"GET ") {
                Some((words::GET, 3))
            } else if rest.starts_with(b"POST ") {
                Some((words::POST, 4))
            } else {
                None
            };
            if let Some((method, len)) = fast {
                self.method = method;
                self.at += len;
                self.state = State::FirstSpace;
                return None;
            }
        }
        // `which` is a method that starts with the `seen` bytes of before.
        loop {
            let Some(&b) = input.get(self.at) else {
                return Some(self.more(input));
            };
            let now = METHODS.get(usize::from(self.which)).copied()?.as_bytes();
            let head = part(now, 0, self.seen);
            let next = METHODS.iter().position(|m| {
                let m = m.as_bytes();
                m.starts_with(head) && m.get(self.seen) == Some(&b)
            });
            if let Some(next) = next {
                self.which = next as u8;
                self.seen += 1;
                self.at += 1;
                continue;
            }
            let whole = METHODS.iter().position(|m| m.as_bytes() == head);
            let Some(method) = whole else {
                return Some(self.fail(INVALID_METHOD, "Invalid method encountered", self.at));
            };
            self.method = method as u8;
            (self.seen, self.which) = (0, 0);
            self.state = State::FirstSpace;
            return None;
        }
    }

    fn read_url(&mut self, input: &[u8], b: u8) -> Option<Event> {
        use State as S;
        let p = self.at;
        let is_early = matches!(self.state, S::UrlStart | S::UrlSchema)
            || (self.state == S::UrlDelimiter && self.seen == 0);
        if (matches!(b, b'\t' | b'\x0c') && (self.state != S::UrlDelimiter || self.seen == 0))
            || (is_early && is_line_or_space(b))
        {
            return Some(self.fail(INVALID_URL, URL_CHARACTERS, p + 1));
        }
        let why = match self.state {
            S::UrlStart => {
                if matches!(b, b'/' | b'*') {
                    self.at += 1;
                    self.state = S::UrlPath;
                    return None;
                }
                if is(b, ALPHA) {
                    self.state = S::UrlSchema;
                    return None;
                }
                "Unexpected start char in url"
            }
            S::UrlSchema => {
                self.at = skip(input, p, ALPHA);
                match input.get(self.at) {
                    None => return None,
                    Some(b':') => {
                        self.at += 1;
                        self.state = S::UrlDelimiter;
                        return None;
                    }
                    Some(_) if self.at != p => return None,
                    Some(_) => "Unexpected char in url schema",
                }
            }
            S::UrlDelimiter => match self.word(input, b"//", false) {
                Word::More => return Some(self.more(input)),
                Word::Wrong => {
                    let why = "Unexpected char in url schema";
                    return Some(self.fail(INVALID_URL, why, self.at));
                }
                Word::Done => {
                    self.state = S::UrlServer;
                    return None;
                }
            },
            S::UrlServer | S::UrlServerAt => {
                if is(b, USERINFO) || matches!(b, b'[' | b']') {
                    self.at += 1;
                    self.state = S::UrlServer;
                    return None;
                }
                match b {
                    b'/' => {
                        self.at += 1;
                        self.state = S::UrlPath;
                        return None;
                    }
                    b'?' => {
                        self.at += 1;
                        self.state = S::UrlQuery;
                        return None;
                    }
                    b'@' if self.state == S::UrlServer => {
                        self.at += 1;
                        self.state = S::UrlServerAt;
                        return None;
                    }
                    b'@' => return Some(self.fail(INVALID_URL, "Double @ in url", p + 1)),
                    _ => "Unexpected char in url server",
                }
            }
            S::UrlPath => {
                self.at = skip(input, p, URL);
                match input.get(self.at) {
                    None => return None,
                    Some(b'?') => {
                        self.at += 1;
                        self.state = S::UrlQuery;
                        return None;
                    }
                    Some(b'#') => {
                        self.at += 1;
                        self.state = S::UrlFragment;
                        return None;
                    }
                    Some(b' ' | b'\r' | b'\n') => return self.end_url(input),
                    Some(_) if self.at != p => return None,
                    Some(_) => "Invalid char in url path",
                }
            }
            S::UrlQuery | S::UrlFragment => {
                let is_fragment = self.state == S::UrlFragment;
                self.at = skip(input, p, URL);
                match input.get(self.at) {
                    None => return None,
                    Some(b'?') => {
                        self.at += 1;
                        return None;
                    }
                    Some(b'#') => {
                        self.at += 1;
                        self.state = S::UrlFragment;
                        return None;
                    }
                    Some(b' ' | b'\r' | b'\n') => return self.end_url(input),
                    Some(_) if self.at != p => return None,
                    Some(_) if is_fragment => "Invalid char in url fragment start",
                    Some(_) => "Invalid char in url query",
                }
            }
            _ => return None,
        };
        if is_line_or_space(b) {
            return self.end_url(input);
        }
        Some(self.fail(INVALID_URL, why, p))
    }

    /// The target ends at the place of now, before a space or a line end.
    fn end_url(&mut self, input: &[u8]) -> Option<Event> {
        let p = self.at;
        let e = self.close(input, p, 0);
        if e.is_some() {
            return e;
        }
        match input.get(p) {
            Some(b'\r') => self.state = State::Http09,
            Some(b'\n') => {
                self.at += 1;
                self.enter_http09();
            }
            _ => {
                self.at += 1;
                self.state = State::UrlDone;
            }
        }
        None
    }

    fn enter_http09(&mut self) {
        (self.major, self.minor) = (0, 9);
        self.state = State::UrlDone09;
    }

    /// The name of a header, to its colon.
    fn read_name(&mut self, input: &[u8]) -> Option<Event> {
        let from = self.at;
        let p = skip(input, from, TOKEN);
        self.at = p;
        if self.which == SPACED_NAME && p != from {
            self.which = PLAIN_NAME;
        }
        let Some(&b) = input.get(p) else {
            return Some(self.more(input));
        };
        if self.which == 0 && matches!(b, b':' | b' ') {
            self.header = self.special(input, p);
        } else if self.which == PLAIN_NAME {
            self.header = Header::General;
        }
        match b {
            b':' => {
                if let Some(e) = self.close(input, p, 1) {
                    return Some(e);
                }
                self.which = 0;
                let is_loose = self.is_lenient(lenient::CHUNKED_LENGTH);
                match self.header {
                    Header::Encoding if self.flags & flag::LENGTH != 0 && !is_loose => {
                        let why = "Transfer-Encoding can't be present with Content-Length";
                        return Some(self.fail(INVALID_ENCODING, why, p + 1));
                    }
                    Header::Length if self.flags & flag::ENCODING != 0 && !is_loose => {
                        let why = "Content-Length can't be present with Transfer-Encoding";
                        return Some(self.fail(INVALID_LENGTH, why, p + 1));
                    }
                    _ => {}
                }
                self.state = State::ValueSpaces;
                None
            }
            // Only behind a name that llhttp knows: with the flag spaces may come before the colon.
            b' ' if self.header != Header::General => {
                if self.is_lenient(lenient::HEADERS) {
                    self.which = SPACED_NAME;
                    self.state = State::FieldSpaces;
                    return None;
                }
                if let Some(e) = self.close(input, p, 1) {
                    return Some(e);
                }
                Some(self.fail(INVALID_TOKEN, "Invalid header field char", p + 1))
            }
            _ => Some(self.fail(INVALID_TOKEN, "Invalid header token", p)),
        }
    }

    /// Which header has the open name, which ends at `to`?
    fn special(&self, input: &[u8], to: usize) -> Header {
        let from = self.open.map_or(to, |(_, from)| from);
        let here = part(input, from, to);
        // The part of the name that came with the pieces before.
        let before: &[u8] = if self.names.len() > self.values.len() {
            self.names
                .last()
                .map(|s| self.text(s, input))
                .unwrap_or_default()
        } else {
            &[]
        };
        let is = |name: &[u8]| {
            name.len() == before.len() + here.len()
                && name.split_at_checked(before.len()).is_some_and(|(a, b)| {
                    a.eq_ignore_ascii_case(before) && b.eq_ignore_ascii_case(here)
                })
        };
        match before.len() + here.len() {
            7 if is(b"upgrade") => Header::Upgrade,
            10 if is(b"connection") => Header::Connection,
            14 if is(b"content-length") => Header::Length,
            16 if is(b"proxy-connection") => Header::Connection,
            17 if is(b"transfer-encoding") => Header::Encoding,
            _ => Header::General,
        }
    }

    /// The first byte of a value (or of its next line).
    fn start_value(&mut self, input: &[u8]) -> Option<Event> {
        let p = self.at;
        self.state = match self.header {
            Header::Upgrade => {
                self.flags |= flag::UPGRADE;
                self.header = Header::General;
                State::Value
            }
            Header::Encoding => {
                if self.flags & flag::CHUNKED != 0
                    && let Some(e) = self.refuse_after_chunked(input, p)
                {
                    return Some(e);
                }
                self.flags |= flag::ENCODING;
                self.flags &= !flag::CHUNKED;
                self.seen = 0;
                State::TeChunked
            }
            Header::Length if self.flags & flag::LENGTH != 0 => {
                let why = "Duplicate Content-Length";
                return Some(self.fail("HPE_UNEXPECTED_CONTENT_LENGTH", why, p));
            }
            Header::Length => State::Length,
            Header::Connection => {
                self.seen = 0;
                State::Connection
            }
            _ => State::Value,
        };
        None
    }

    /// `chunked` is the last encoding of a request.
    fn refuse_after_chunked(&mut self, input: &[u8], p: usize) -> Option<Event> {
        if self.kind == Kind::Response || self.is_lenient(lenient::TRANSFER_ENCODING) {
            return None;
        }
        if let Some(e) = self.close(input, p, 1) {
            return Some(e);
        }
        let why = "Invalid `Transfer-Encoding` header value";
        Some(self.fail(INVALID_ENCODING, why, p + 1))
    }

    /// The name or the value of a chunk extension.
    fn read_extension(&mut self, input: &[u8]) -> Option<Event> {
        let p = skip(input, self.at, TOKEN);
        self.at = p;
        let is_name = self.state == State::ExtensionName;
        let &b = match input.get(p) {
            Some(b) => b,
            None => return Some(self.more(input)),
        };
        match b {
            b'"' if !is_name => {
                self.at += 1;
                self.state = State::Quoted;
            }
            b'=' if is_name => {
                if let Some(e) = self.close(input, p, 1) {
                    return Some(e);
                }
                self.open = Some((Text::Extension, p + 1));
                self.state = State::ExtensionValue;
            }
            b';' | b'\r' => {
                if let Some(e) = self.close(input, p, 1) {
                    return Some(e);
                }
                self.state = if b == b';' {
                    State::Extensions
                } else {
                    State::ChunkLf
                };
            }
            b'\n' => {
                if let Some(e) = self.close(input, p, 0) {
                    return Some(e);
                }
                if !self.is_lenient(lenient::OPTIONAL_CR_BEFORE_LF) {
                    let why = if is_name {
                        "Missing expected CR after chunk extension name"
                    } else {
                        CR_AFTER_VALUE
                    };
                    return Some(self.fail(CR_EXPECTED, why, p));
                }
                self.state = State::ChunkLf;
            }
            _ => {
                let why = if is_name {
                    "Invalid character in chunk extensions name"
                } else {
                    "Invalid character in chunk extensions value"
                };
                return Some(self.bad_extension(input, p, why));
            }
        }
        None
    }

    fn bad_extension(&mut self, input: &[u8], p: usize, why: &'static str) -> Event {
        match self.close(input, p, 1) {
            Some(e) => e,
            None => self.fail(STRICT, why, p + 1),
        }
    }

    /// The empty line behind the headers, or behind the trailers.
    fn headers_end(&mut self) -> Option<Event> {
        self.head_read = 0;
        if self.flags & flag::TRAILING != 0 {
            self.which = UPGRADE_AFTER;
            self.state = State::Complete;
            return None;
        }
        const BOTH: u16 = flag::UPGRADE | flag::CONNECTION_UPGRADE;
        self.upgrade = if self.flags & BOTH == BOTH {
            self.kind == Kind::Request || self.status == 101
        } else {
            self.method == words::CONNECT
        };
        Some(Event::Head)
    }

    /// The body that the head says (`llhttp__after_headers_complete`).
    fn after_head(&mut self) -> Option<Event> {
        use State as S;
        let is_response = self.kind == Kind::Response;
        let has_body = self.flags & flag::CHUNKED != 0 || self.length > 0;
        let skips = self.flags & flag::SKIP_BODY != 0;
        self.which = 0;
        if (self.upgrade && (self.method == words::CONNECT || skips || !has_body))
            || (is_response && self.status == 101)
        {
            self.state = S::CompleteUpgrade;
            return None;
        }
        let is_loose = self.is_lenient(lenient::CHUNKED_LENGTH | lenient::TRANSFER_ENCODING);
        self.state = if skips || (is_response && matches!(self.status, 100 | 102 | 103 | 204 | 304))
        {
            S::Complete
        } else if self.flags & flag::CHUNKED != 0 {
            self.length = 0;
            S::ChunkSizeFirst
        } else if self.flags & flag::ENCODING != 0 {
            if !is_response && !is_loose {
                let why = "Request has invalid `Transfer-Encoding`";
                return Some(self.fail(INVALID_ENCODING, why, self.at));
            }
            self.finish = Finish::Ends;
            S::BodyToEnd
        } else if self.flags & flag::LENGTH == 0 {
            if self.needs_end() {
                self.finish = Finish::Ends;
                S::BodyToEnd
            } else {
                S::Complete
            }
        } else if self.length == 0 {
            S::Complete
        } else {
            S::Body
        };
        None
    }
}

/// `Parser::which` before [`State::Complete`]: behind a body, an upgrade ends the messages.
const UPGRADE_AFTER: u8 = 1;
/// `Parser::which` in a name: spaces came behind a name that llhttp knows, or it is no such name any more.
const SPACED_NAME: u8 = 1;
const PLAIN_NAME: u8 = 2;

const PAUSED: &str = "HPE_PAUSED";
const STRICT: &str = "HPE_STRICT";
const CR_EXPECTED: &str = "HPE_CR_EXPECTED";
const INVALID_METHOD: &str = "HPE_INVALID_METHOD";
const INVALID_URL: &str = "HPE_INVALID_URL";
const INVALID_CONSTANT: &str = "HPE_INVALID_CONSTANT";
const INVALID_VERSION: &str = "HPE_INVALID_VERSION";
const INVALID_TOKEN: &str = "HPE_INVALID_HEADER_TOKEN";
const INVALID_LENGTH: &str = "HPE_INVALID_CONTENT_LENGTH";
const INVALID_CHUNK: &str = "HPE_INVALID_CHUNK_SIZE";
const INVALID_STATUS: &str = "HPE_INVALID_STATUS";
const INVALID_ENCODING: &str = "HPE_INVALID_TRANSFER_ENCODING";

const URL_CHARACTERS: &str = "Invalid characters in url";
const PROTOCOL: &str = "Expected HTTP/, RTSP/ or ICE/";
const CRLF_AFTER_VERSION: &str = "Expected CRLF after version";
const VALUE_CHARACTER: &str = "Invalid header value char";
const CHUNK_CHARACTER: &str = "Invalid character in chunk size";
const CR_AFTER_VALUE: &str = "Missing expected CR after chunk extension value";

/// The first place from `from` on with a comma or a byte that no value has.
fn skip_token(input: &[u8], from: usize) -> usize {
    let rest = input.get(from..).unwrap_or_default();
    let is_end = |&b: &u8| b == b',' || !is(b, VALUE);
    from + rest.iter().position(is_end).unwrap_or(rest.len())
}
