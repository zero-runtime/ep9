// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js src/node_http_parser.cc (v24.22.1).

//! `HTTPParser` and `ConnectionsList`: what `src/node_http_parser.cc` of node gives to JS.
//!
//! ```text
//!  parser.execute(buffer) ─► a copy of the bytes ─► feed(cx, h, parser, id, &[u8]) ─► a count, or the Error
//!  bytes of the reactor ────────────────────────────►│  (the fast way of a server or a client: no Buffer)
//!                                                    │ each event of ep9_http::node::Parser
//!                                                    ▼
//!      parser[kOnHeaders](headers, url)   parser[kOnHeadersComplete](..)   parser[kOnBody](buffer)
//!      parser[kOnMessageBegin]()          parser[kOnMessageComplete]()
//! ```
//!
//! - The parser of `ep9_http` lives in [`State`] by the id that the JS object has under a private name. `close()`
//!   drops it. A borrow ends before JS runs.
//! - While a callback runs, the program can free this parser and give it to another connection. `initialize` and
//!   `execute` give it a new number ([`Entry::turn`]), and the call below them stops: it hands out nothing more. (node
//!   goes on and gives the rest to the new owner.)
//! - A function of `common.rs` in a slot is called as Rust, with no arguments of JS between.
//! - `consume(handle)`: the bytes of a socket of `node:net` go from the reactor to [`on_bytes`], with no Buffer and no
//!   event. node runs the ticks and the jobs behind each part of a body and each call of `kOnHeaders` then, so the turn
//!   ends there and [`go_on`] parses the rest in the next one. Last, the slot `kOnExecute` gets the count or the Error.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use ep9_http::node::{Event, Fault, Kind, Parser, lenient};
use ep9_vm::{Args, Cx, HostFn, HostTable, JsObject, JsResult, Local, PropAttrs};

use super::super::async_hooks::scope;
use super::super::{buffer, net, shared};
use super::{H, It, common, define, keep_of, make_class};
use crate::state::Shared;

/// The numbers of the callback slots of a parser.
pub(super) const ON_MESSAGE_BEGIN: u64 = 0;
pub(super) const ON_HEADERS: u64 = 1;
pub(super) const ON_HEADERS_COMPLETE: u64 = 2;
pub(super) const ON_BODY: u64 = 3;
pub(super) const ON_MESSAGE_COMPLETE: u64 = 4;
pub(super) const ON_EXECUTE: u64 = 5;
pub(super) const ON_TIMEOUT: u64 = 6;

/// The most headers that one callback gets.
const MOST_FIELDS: usize = 32;
/// `--max-http-header-size` with no flag.
pub(super) const MAX_HEAD: u64 = 16 * 1024;
/// A copy buffer above this size is not kept for the next call.
const KEPT_BYTES: usize = 256 * 1024;
/// What a parser says after a throw in a part of a body or in a list of headers.
const JS_THREW: (&str, &str) = ("HPE_JS_EXCEPTION", "JS Exception");

// ---- the parsers of a runtime -------------------------------------------------------------------------------

/// One parser. Rust data only.
struct Entry {
    parser: Parser,
    /// The number of the last `initialize` or `execute` ([`State::next_turn`]): a call that is still open below a
    /// callback sees that it is over.
    turn: u32,
    /// `remove()` ran: no callback until `initialize`.
    is_removed: bool,
    /// The list of connections, or 0.
    list: u32,
    in_list: bool,
    is_active: bool,
    has_head: bool,
    /// The headers of a head are handed out, and the ticks run behind them: the head itself comes next.
    owes_head: bool,
    /// The ticks run behind a part of a body, and not behind a list of headers.
    is_in_body: bool,
    /// A tick behind a list of headers threw: `kOnExecute` does not hear of this input.
    is_silent: bool,
    /// When the message started; `None`: the connection is idle.
    started: Option<Instant>,
    /// The bytes of the call that runs (`getCurrentBuffer`).
    current: Option<Rc<Vec<u8>>>,
}

impl Entry {
    /// A place in the lists, if there is one: `started` is the time of the message that runs.
    fn enlist(&mut self, started: Option<Instant>) {
        self.started = started;
        self.in_list = self.list != 0;
        self.is_active = self.in_list && started.is_some();
    }
}

/// The value of `--max-http-header-size`.
pub(super) fn max_header_size(rt: &crate::state::Shared) -> u64 {
    let given = rt.node.whole("--max-http-header-size");
    given
        .and_then(|n| u64::try_from(n).ok())
        .filter(|n| *n > 0)
        .unwrap_or(MAX_HEAD)
}

/// The parsers and the lists of a runtime.
#[derive(Default)]
pub(crate) struct State {
    // (boxed: an entry has about 500 bytes, and most programs have none)
    all: RefCell<Vec<Option<Box<Entry>>>>,
    free: RefCell<Vec<u32>>,
    lists: Cell<u32>,
    /// The last number of [`State::next_turn`].
    turns: Cell<u32>,
    /// The buffer for the copy of the input.
    spare: RefCell<Option<Rc<Vec<u8>>>>,
    /// The parser (its id and its turn) that has bytes left for the next turn: the item `Rest` of the record is it.
    rest: Cell<Option<(u32, u32)>>,
}

impl State {
    /// Has a parser bytes left ([`go_on`])?
    pub(crate) fn has_rest(&self) -> bool {
        self.rest.get().is_some()
    }

    /// True while a cell is borrowed (H40 rule 12: not when JS runs).
    #[cfg(debug_assertions)]
    pub(crate) fn is_held(&self) -> bool {
        self.all.try_borrow_mut().is_err()
            || self.free.try_borrow_mut().is_err()
            || self.spare.try_borrow_mut().is_err()
    }

    /// A number that no other call has. One counter for all parsers: the id of a closed parser goes to the next new
    /// one, and a counter of its own would come to the number of a call that is still open for the closed one.
    fn next_turn(&self) -> u32 {
        let turn = self.turns.get().wrapping_add(1);
        self.turns.set(turn);
        turn
    }

    fn add(&self) -> u32 {
        let entry = Some(Box::new(Entry {
            parser: Parser::new(Kind::Request, MAX_HEAD, 0),
            turn: self.next_turn(),
            is_removed: false,
            list: 0,
            in_list: false,
            is_active: false,
            has_head: false,
            owes_head: false,
            is_in_body: false,
            is_silent: false,
            started: None,
            current: None,
        }));
        let mut all = self.all.borrow_mut();
        let free = self.free.borrow_mut().pop();
        if let Some(id) = free
            && let Some(place) = all.get_mut(id as usize)
        {
            *place = entry;
            return id;
        }
        all.push(entry);
        (all.len() - 1) as u32
    }

    fn drop_entry(&self, id: u32) {
        let gone = self
            .all
            .borrow_mut()
            .get_mut(id as usize)
            .and_then(|p| p.take());
        if gone.is_some() {
            self.free.borrow_mut().push(id);
        }
    }

    /// A new input for the parser `id`: the turn of the call that parses it. `None`: the parser is closed.
    fn start(&self, id: u32) -> Option<u32> {
        let turn = self.next_turn();
        self.with(id, |e| {
            e.parser.start_input();
            (e.owes_head, e.is_silent) = (false, false);
            e.turn = turn;
            turn
        })
    }

    /// `f` with the entry `id`, if it is there.
    fn with<T>(&self, id: u32, f: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        let mut all = self.all.borrow_mut();
        all.get_mut(id as usize)?.as_deref_mut().map(f)
    }

    /// The same for the call `turn`: `None` if it is over.
    fn within<T>(&self, id: u32, turn: u32, f: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        self.with(id, |e| (e.turn == turn).then(|| f(e)))?
    }

    /// The input `bytes` of the parser `id` is of no use any more.
    fn give_back(&self, id: u32, bytes: Rc<Vec<u8>>) {
        self.with(id, |e| {
            if e.current.as_ref().is_some_and(|c| Rc::ptr_eq(c, &bytes)) {
                e.current = None;
            }
        });
        if bytes.capacity() <= KEPT_BYTES {
            self.spare.replace(Some(bytes));
        }
    }

    /// The parsers of the list `list` that `keep` takes: the idle ones, then by the start of their message.
    fn listed(&self, list: u32, mut keep: impl FnMut(&mut Entry) -> bool) -> Vec<u32> {
        let mut all = self.all.borrow_mut();
        let mut found: Vec<(Option<Instant>, u32)> = (0u32..)
            .zip(all.iter_mut())
            .filter_map(|(id, e)| Some((id, e.as_deref_mut()?)))
            .filter(|(_, e)| e.list == list && e.in_list)
            .filter_map(|(id, e)| keep(e).then_some((e.started, id)))
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, id)| id).collect()
    }
}

// ---- the classes --------------------------------------------------------------------------------------------

const PLAIN: PropAttrs = PropAttrs::ALL;

fn parser_table(t: &mut HostTable) {
    t.file("node:_http_common");
    t.function_class("HTTPParser", 0, new_parser);
    let rows: [(&'static str, HostFn); 11] = [
        ("close", close),
        ("free", free),
        ("remove", remove),
        ("execute", execute),
        ("finish", finish),
        ("initialize", initialize),
        ("pause", pause),
        ("resume", resume),
        ("consume", consume),
        ("unconsume", unconsume),
        ("getCurrentBuffer", get_current_buffer),
    ];
    for (name, f) in rows {
        t.method(name, 0, f).attrs(PLAIN);
    }
    t.on_class();
    let numbers: [(&'static str, u64); 22] = [
        ("REQUEST", 1),
        ("RESPONSE", 2),
        ("kOnMessageBegin", ON_MESSAGE_BEGIN),
        ("kOnHeaders", ON_HEADERS),
        ("kOnHeadersComplete", ON_HEADERS_COMPLETE),
        ("kOnBody", ON_BODY),
        ("kOnMessageComplete", ON_MESSAGE_COMPLETE),
        ("kOnExecute", ON_EXECUTE),
        ("kOnTimeout", ON_TIMEOUT),
        ("kLenientNone", 0),
        ("kLenientHeaders", lenient::HEADERS.into()),
        ("kLenientChunkedLength", lenient::CHUNKED_LENGTH.into()),
        ("kLenientKeepAlive", lenient::KEEP_ALIVE.into()),
        (
            "kLenientTransferEncoding",
            lenient::TRANSFER_ENCODING.into(),
        ),
        ("kLenientVersion", lenient::VERSION.into()),
        ("kLenientDataAfterClose", lenient::DATA_AFTER_CLOSE.into()),
        (
            "kLenientOptionalLFAfterCR",
            lenient::OPTIONAL_LF_AFTER_CR.into(),
        ),
        (
            "kLenientOptionalCRLFAfterChunk",
            lenient::OPTIONAL_CRLF_AFTER_CHUNK.into(),
        ),
        (
            "kLenientOptionalCRBeforeLF",
            lenient::OPTIONAL_CR_BEFORE_LF.into(),
        ),
        (
            "kLenientSpacesAfterChunkSize",
            lenient::SPACES_AFTER_CHUNK_SIZE.into(),
        ),
        (
            "kLenientHeaderValueRelaxed",
            lenient::HEADER_VALUE_RELAXED.into(),
        ),
        ("kLenientAll", lenient::ALL.into()),
    ];
    for (name, n) in numbers {
        t.number(name, n as f64).attrs(PLAIN);
    }
}

fn list_table(t: &mut HostTable) {
    t.file("node:_http_common");
    t.function_class("ConnectionsList", 0, new_list);
    let rows: [(&'static str, HostFn); 4] = [
        ("all", all),
        ("idle", idle),
        ("active", active),
        ("expired", expired),
    ];
    for (name, f) in rows {
        t.method(name, 0, f).attrs(PLAIN);
    }
}

pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    let at = (It::Parser, Some(It::ParserProto));
    make_class(cx, h, parser_table, None, at)?;
    let at = (It::ConnectionsList, None);
    make_class(cx, h, list_table, None, at)?;
    Ok(())
}

fn new_parser<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let Some(nt) = nt.as_object() else {
        let text = "Class constructor HTTPParser cannot be invoked without 'new'";
        return Err(cx.throw_type_error(text));
    };
    let proto = ep9_vm::IntrinsicId::ObjectPrototype;
    let o = cx.ordinary_create_from_constructor(nt, proto)?;
    give_parser(cx, h, o.into())?;
    Ok(o.into())
}

/// Puts a new parser under the private names of `o`.
fn give_parser<'s>(cx: &mut Cx<'s>, h: H<'s>, o: Local<'s>) -> JsResult<()> {
    let id = shared(cx)?.http.add();
    let key = h.key(cx, It::PId)?;
    cx.private_define(o, key, Local::int32(id as i32));
    for name in [It::PKept, It::PHandle] {
        let key = h.key(cx, name)?;
        cx.private_define(o, key, Local::undefined());
    }
    Ok(())
}

/// A new parser with no slot set: `new HTTPParser()`.
pub(super) fn fresh<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<Local<'s>> {
    let proto = h.item(cx, It::ParserProto);
    let o = cx.new_object_with_proto(proto).into();
    give_parser(cx, h, o)?;
    Ok(o)
}

/// The id of the parser `v`: `None` for another value, and after `close()`.
pub(super) fn id_of<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>) -> JsResult<Option<u32>> {
    let key = h.key(cx, It::PId)?;
    let id = cx.private_get(v, key).and_then(|v| v.as_int32());
    Ok(id.and_then(|id| u32::try_from(id).ok()))
}

/// The record and the id of a method's receiver: `None` after `close()`, where each method does nothing.
fn this_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(H<'s>, Option<u32>)> {
    let h = H::of(cx, args)?;
    let key = h.key(cx, It::PId)?;
    match cx.private_get(this, key).and_then(|v| v.as_int32()) {
        Some(id) => Ok((h, u32::try_from(id).ok())),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

// ---- the methods of a parser --------------------------------------------------------------------------------

fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, id) = this_id(cx, this, &args)?;
    if let Some(id) = id {
        end_scope(cx, h, this)?;
        unlist(cx, h, id)?;
        let key = h.key(cx, It::PId)?;
        cx.private_set(this, key, Local::int32(-1));
        shared(cx)?.http.drop_entry(id);
    }
    Ok(Local::undefined())
}

pub(super) fn free<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, _) = this_id(cx, this, &args)?;
    end_scope(cx, h, this)?;
    Ok(Local::undefined())
}

/// `parser.free()`: the resource of `node:async_hooks` ends.
pub(super) fn end_scope<'s>(cx: &mut Cx<'s>, h: H<'s>, parser: Local<'s>) -> JsResult<()> {
    let key = h.key(cx, It::PKept)?;
    if let Some(kept) = cx.private_get(parser, key)
        && !kept.is_undefined()
    {
        cx.private_set(parser, key, Local::undefined());
        scope::over(cx, kept);
    }
    Ok(())
}

fn remove<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, id) = this_id(cx, this, &args)?;
    if let Some(id) = id {
        remove_id(cx, h, id)?;
    }
    Ok(Local::undefined())
}

/// `parser.remove()`: no callback any more, and no place in a list.
pub(super) fn remove_id<'s>(cx: &mut Cx<'s>, h: H<'s>, id: u32) -> JsResult<()> {
    shared(cx)?.http.with(id, |e| e.is_removed = true);
    unlist(cx, h, id)
}

/// Takes the parser out of its list.
fn unlist<'s>(cx: &mut Cx<'s>, h: H<'s>, id: u32) -> JsResult<()> {
    let was = shared(cx)?.http.with(id, |e| {
        (e.in_list, e.is_active) = (false, false);
        std::mem::take(&mut e.list) != 0
    });
    if was == Some(true) {
        let all = h.item(cx, It::Listed);
        cx.set_dense_item(all, u64::from(id), Local::undefined());
    }
    Ok(())
}

/// `parser.initialize(type, resource, maxHeaderSize, lenientFlags, connections)`.
fn initialize<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, id) = this_id(cx, this, &args)?;
    let kind = match args.get(0).as_number() {
        Some(1.0) => Kind::Request,
        Some(2.0) => Kind::Response,
        _ => {
            let text = "ep9_rt: a parser is of the kind REQUEST or RESPONSE";
            return Err(cx.throw_type_error(text));
        }
    };
    let Some(id) = id else {
        return Ok(Local::undefined());
    };
    let max = args.get(2).as_number().unwrap_or(0.0) as u64;
    let flags = args.get(3).as_number().unwrap_or(0.0) as u16;
    start(
        cx,
        h,
        (this, id),
        kind,
        args.get(1),
        (max, flags),
        args.get(4),
    )?;
    Ok(Local::undefined())
}

/// The steps of `initialize`: `max` 0 is the size of the command line.
pub(super) fn start<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    (parser, id): (Local<'s>, u32),
    kind: Kind,
    resource: Local<'s>,
    (max, flags): (u64, u16),
    list: Local<'s>,
) -> JsResult<()> {
    let list = if list.is_undefined_or_null() {
        0
    } else {
        list_id(cx, h, list)?
    };
    end_scope(cx, h, parser)?;
    let name = match kind {
        Kind::Request => "HTTPINCOMINGMESSAGE",
        Kind::Response => "HTTPCLIENTREQUEST",
    };
    let kept = scope::keep(cx, name, resource)?;
    if !kept.is_undefined() {
        let key = h.key(cx, It::PKept)?;
        cx.private_set(parser, key, kept);
    }
    unlist(cx, h, id)?;
    let rt = shared(cx)?;
    let http = &rt.http;
    let max = if max == 0 { max_header_size(&rt) } else { max };
    let turn = http.next_turn();
    http.with(id, |e| {
        e.parser.reset(kind, max, flags);
        e.turn = turn;
        (e.is_removed, e.has_head, e.owes_head) = (false, false, false);
        e.list = list;
        e.enlist((list != 0).then(Instant::now));
    });
    if list != 0
        && let Some(all) = h.item(cx, It::Listed).as_object()
    {
        cx.set_index(all, u64::from(id), parser, true)?;
    }
    Ok(())
}

fn pause<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let (_, Some(id)) = this_id(cx, this, &args)? {
        shared(cx)?.http.with(id, |e| e.parser.pause());
    }
    Ok(Local::undefined())
}

fn resume<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let (_, Some(id)) = this_id(cx, this, &args)? {
        shared(cx)?.http.with(id, |e| e.parser.resume());
    }
    Ok(Local::undefined())
}

/// `parser.consume(handle)`.
fn consume<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, _) = this_id(cx, this, &args)?;
    take_over(cx, h, this, args.get(0))?;
    Ok(Local::undefined())
}

/// The bytes of `handle` go to `parser` from now on. False: it is no open handle of `node:net`, or a parser had it
/// before (a handle whose bytes a program wants again stays with its stream).
pub(super) fn take_over<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    parser: Local<'s>,
    handle: Local<'s>,
) -> JsResult<bool> {
    let k = keep_of(cx, h)?;
    if !net::consume(cx, k, handle, parser)? {
        return Ok(false);
    }
    let key = h.key(cx, It::PHandle)?;
    cx.private_set(parser, key, handle);
    Ok(true)
}

/// `parser.unconsume()`: the bytes of its handle go to the stream again.
fn unconsume<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, _) = this_id(cx, this, &args)?;
    let key = h.key(cx, It::PHandle)?;
    let handle = cx.private_get(this, key).unwrap_or(Local::undefined());
    if handle.is_object() {
        cx.private_set(this, key, Local::undefined());
        let k = keep_of(cx, h)?;
        net::release(cx, k, handle)?;
    }
    Ok(Local::undefined())
}

/// A copy of the bytes that are parsed now, also inside of `kOnExecute`; an empty Buffer outside of it.
fn get_current_buffer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, id) = this_id(cx, this, &args)?;
    let http = &shared(cx)?.http;
    let bytes = id.and_then(|id| http.with(id, |e| e.current.clone())?);
    let k = keep_of(cx, h)?;
    buffer::new_buffer(cx, k, bytes.as_deref().map_or(&[], |b| b.as_slice()))
}

/// `parser.execute(buffer)`: the count of the bytes that are parsed, or an Error.
fn execute<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, id) = this_id(cx, this, &args)?;
    let view = buffer::ViewBytes::of(cx, args.get(0))?;
    let Some(id) = id else {
        return Ok(Local::undefined());
    };
    // JS code can change, detach or grow the buffer while a callback runs: the parser reads a copy.
    let rt = shared(cx)?;
    let mut bytes = rt.http.spare.take().unwrap_or_default();
    match Rc::get_mut(&mut bytes) {
        Some(room) => {
            room.clear();
            view.read_into(cx, room)?;
        }
        None => bytes = Rc::new(view.read(cx)?),
    }
    rt.http.with(id, |e| e.current = Some(bytes.clone()));
    let out = feed(cx, h, (this, id), &bytes);
    rt.http.give_back(id, bytes);
    out
}

// ---- the bytes of a handle ----------------------------------------------------------------------------------

/// `count` bytes came for a handle that `parser` has ([`take_over`]).
pub(crate) fn on_bytes<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    parser: Local<'s>,
    count: usize,
) -> JsResult<()> {
    let Some(h) = super::loaded(cx, k)? else {
        return Ok(());
    };
    let Some(id) = id_of(cx, h, parser)? else {
        return Ok(());
    };
    let rt = shared(cx)?;
    let mut bytes = rt.http.spare.take().unwrap_or_default();
    let copy = |room: &mut Vec<u8>| {
        room.clear();
        rt.lp
            .socks(|net| room.extend_from_slice(net.sock_bytes(count)));
    };
    match Rc::get_mut(&mut bytes) {
        Some(room) => copy(room),
        None => {
            let mut room = Vec::new();
            copy(&mut room);
            bytes = Rc::new(room);
        }
    }
    rt.http.with(id, |e| e.current = Some(bytes.clone()));
    match Feeding::start(&rt, h, parser, id) {
        Some(run) => run.of_handle(cx, &rt, bytes),
        None => Ok(()),
    }
}

/// The next turn of a read whose bytes are not all parsed ([`State::has_rest`]). `threw`: a tick behind the last
/// callback threw, and the program goes on. In node the ticks belong to that callback: behind a part of a body the
/// parser ends there, and behind a list of headers it goes on to the end of the input, and `kOnExecute` is not called.
pub(crate) fn go_on<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, threw: bool) -> JsResult<()> {
    let rt = shared(cx)?;
    let (Some((id, turn)), Some(h)) = (rt.http.rest.take(), super::loaded(cx, k)?) else {
        return Ok(());
    };
    let parser = h.item(cx, It::Rest);
    h.put(cx, It::Rest, Local::undefined())?;
    let Some(Some(bytes)) = rt.http.within(id, turn, |e| e.current.clone()) else {
        // (a tick gave the parser to another connection: no call of it is open now, so its input is of no use)
        rt.http.with(id, |e| e.current = None);
        return Ok(());
    };
    if threw {
        let is_over = rt.http.within(id, turn, |e| {
            if e.is_in_body {
                let (code, reason) = JS_THREW;
                e.parser.stop(code, reason);
            }
            e.is_silent = !e.is_in_body;
            e.is_in_body
        });
        if is_over == Some(true) {
            rt.http.give_back(id, bytes);
            return Ok(());
        }
    }
    let run = Feeding {
        h,
        parser,
        id,
        turn,
    };
    run.of_handle(cx, &rt, bytes)
}

/// `parser.finish()`: the connection ended. undefined, or an Error.
fn finish<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (h, id) = this_id(cx, this, &args)?;
    match id {
        Some(id) => feed_end(cx, h, (this, id)),
        None => Ok(Local::undefined()),
    }
}

/// The steps of `finish()`.
pub(super) fn feed_end<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    (parser, id): (Local<'s>, u32),
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let ended = rt.http.with(id, |e| {
        let end = e.parser.finish();
        (end, e.turn, e.is_removed, e.parser.is_upgrade())
    });
    match ended {
        Some((Ok(true), turn, false, _)) => {
            let run = Feeding {
                h,
                parser,
                id,
                turn,
            };
            run.on_end(cx, &[])?;
        }
        Some((Err(fault), _, _, false)) => return parse_error(cx, fault),
        _ => {}
    }
    Ok(Local::undefined())
}

/// The Error that `execute` gives: `Parse Error`, with `bytesParsed`, `code` and `reason`.
fn parse_error<'s>(cx: &mut Cx<'s>, fault: Fault) -> JsResult<Local<'s>> {
    let t = cx.throw_error(ep9_vm::ErrorKind::Error, "Parse Error");
    let e = cx.catch_exception(t)?;
    if let Some(o) = e.as_object() {
        define(cx, o, "bytesParsed", Local::number(fault.at as f64))?;
        let code = cx.new_string(fault.code)?;
        define(cx, o, "code", code)?;
        let reason = cx.new_string(fault.reason)?;
        define(cx, o, "reason", reason)?;
    }
    Ok(e)
}

// ---- the events ---------------------------------------------------------------------------------------------

/// The head of a message, as `kOnHeadersComplete` gets it. The header list and the target are undefined if
/// `kOnHeaders` had them.
pub(super) struct HeadParts<'s> {
    pub(super) version: (u8, u8),
    pub(super) headers: Local<'s>,
    /// The number of the method; `None` for a response.
    pub(super) method: Option<u8>,
    pub(super) url: Local<'s>,
    /// The status code, and its text.
    pub(super) status: Option<u16>,
    pub(super) message: Local<'s>,
    pub(super) is_upgrade: bool,
    pub(super) stays: bool,
}

/// A call of [`feed`] that runs.
#[derive(Clone, Copy)]
struct Feeding<'s> {
    h: H<'s>,
    parser: Local<'s>,
    id: u32,
    turn: u32,
}

/// Parses `input` and runs the callbacks of `parser`, whose id is `id`: the count of the bytes that are parsed as a
/// number, or the Error of a wrong byte. A throw of a callback goes out, and the parser is at its end then.
///
/// `input` is Rust memory that no JS code can change: a copy of a Buffer, or the bytes of the reactor.
pub(super) fn feed<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    (parser, id): (Local<'s>, u32),
    input: &[u8],
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let Some(run) = Feeding::start(&rt, h, parser, id) else {
        return Ok(Local::undefined());
    };
    let out = run.go(cx, input, false)?;
    Ok(out.unwrap_or(Local::undefined()))
}

impl<'s> Feeding<'s> {
    /// A new input for the parser `id`. `None`: it is closed.
    fn start(rt: &Shared, h: H<'s>, parser: Local<'s>, id: u32) -> Option<Feeding<'s>> {
        let turn = rt.http.start(id)?;
        Some(Feeding {
            h,
            parser,
            id,
            turn,
        })
    }

    /// Parses `bytes`, those of a handle, up to a place where the ticks run, or to the end.
    fn of_handle(&self, cx: &mut Cx<'s>, rt: &Shared, bytes: Rc<Vec<u8>>) -> JsResult<()> {
        let done = match self.go(cx, &bytes, true) {
            Ok(None) => {
                self.h.put(cx, It::Rest, self.parser)?;
                rt.http.rest.set(Some((self.id, self.turn)));
                return Ok(());
            }
            Ok(Some(ret)) => self.tell_executed(cx, rt, ret),
            Err(t) => Err(t),
        };
        rt.http.give_back(self.id, bytes);
        done
    }

    /// `parser[kOnExecute](ret)`, if the parser has its owner still and no tick behind a list of headers threw.
    fn tell_executed(&self, cx: &mut Cx<'s>, rt: &Shared, ret: Local<'s>) -> JsResult<()> {
        if rt.http.within(self.id, self.turn, |e| e.is_silent) != Some(false) {
            return Ok(());
        }
        let Some(f) = self.slot(cx, ON_EXECUTE)? else {
            return Ok(());
        };
        let kept = self.scope(cx)?;
        scope::run(cx, kept, |cx| cx.call(f, self.parser, &[ret]).map(|_| ()))
    }

    /// Parses from the place of the parser in `input`: what `execute` gives. `None`: with `rests`, it stopped behind
    /// a callback that has ticks behind it.
    fn go(&self, cx: &mut Cx<'s>, input: &[u8], rests: bool) -> JsResult<Option<Local<'s>>> {
        let rt = shared(cx)?;
        let (id, turn) = (self.id, self.turn);
        let count = |n: usize| Ok(Some(Local::number(n as f64)));
        loop {
            let mut is_told = false;
            let next = rt.http.within(id, turn, |e| {
                is_told = std::mem::take(&mut e.owes_head);
                let event = match is_told {
                    true => Event::Head,
                    false => e.parser.next(input),
                };
                (event, e.is_removed, e.parser.at())
            });
            // (freed, or with another owner: a callback did it)
            let Some((event, is_removed, at)) = next else {
                return count(input.len());
            };
            match event {
                Event::More | Event::Upgrade => return count(at),
                Event::Fault => {
                    let fault = rt.http.within(id, turn, |e| {
                        let is_upgrade = e.parser.is_upgrade();
                        e.parser.fault().filter(|_| !is_upgrade)
                    });
                    return match fault.flatten() {
                        Some(fault) => parse_error(cx, fault).map(Some),
                        None => count(at),
                    };
                }
                _ if is_removed => {
                    rt.http.within(id, turn, |e| match event {
                        Event::Limit => e.parser.set_limit(0.0),
                        Event::Head => e.parser.answer(0),
                        _ => {}
                    });
                }
                Event::Begin => self.on_begin(cx)?,
                Event::Limit => self.on_limit(cx)?,
                Event::Fields => {
                    self.on_fields(cx, input)?;
                    if rests {
                        rt.http.within(id, turn, |e| e.is_in_body = false);
                        return Ok(None);
                    }
                }
                Event::Head => {
                    if !is_told && self.is_told_early(cx, &rt)? {
                        self.on_fields(cx, input)?;
                        is_told = true;
                        if rests {
                            rt.http.within(id, turn, |e| {
                                (e.owes_head, e.is_in_body) = (true, false);
                            });
                            return Ok(None);
                        }
                    }
                    self.on_head(cx, input, is_told)?;
                }
                Event::Body(from, to) => {
                    self.on_body(cx, input.get(from..to).unwrap_or_default())?;
                    if rests && to > from {
                        rt.http.within(id, turn, |e| e.is_in_body = true);
                        return Ok(None);
                    }
                }
                Event::End => self.on_end(cx, input)?,
            }
        }
    }

    /// The async context that `initialize` kept.
    fn scope(&self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let key = self.h.key(cx, It::PKept)?;
        let kept = cx.private_get(self.parser, key);
        Ok(kept.unwrap_or(Local::undefined()))
    }

    /// The function in the slot `i`, if there is one.
    fn slot(&self, cx: &mut Cx<'s>, i: u64) -> JsResult<Option<Local<'s>>> {
        let Some(parser) = self.parser.as_object() else {
            return Ok(None);
        };
        let f = cx.get_index(parser, i)?;
        Ok(f.is_callable().then_some(f))
    }

    /// Runs `f` in the async context of the parser. A throw ends the parser with `code`.
    fn call<T>(
        &self,
        cx: &mut Cx<'s>,
        (code, reason): (&'static str, &'static str),
        f: impl FnOnce(&mut Cx<'s>) -> JsResult<T>,
    ) -> JsResult<T> {
        let kept = self.scope(cx)?;
        let out = scope::run(cx, kept, f);
        if out.is_err() {
            // (no `?`: the exception of the program is pending)
            if let Some(rt) = crate::state::current() {
                rt.http
                    .within(self.id, self.turn, |e| e.parser.stop(code, reason));
            }
        }
        out
    }

    fn on_begin(&self, cx: &mut Cx<'s>) -> JsResult<()> {
        shared(cx)?.http.within(self.id, self.turn, |e| {
            e.has_head = false;
            if e.list != 0 {
                e.enlist(Some(Instant::now()));
            }
        });
        if let Some(f) = self.slot(cx, ON_MESSAGE_BEGIN)? {
            let why = ("HPE_CB_MESSAGE_BEGIN", "`on_message_begin` callback error");
            self.call(cx, why, |cx| cx.call(f, self.parser, &[]))?;
        }
        Ok(())
    }

    /// `parser.maxHeaderPairs`, which can be a getter: node reads it once for each head.
    fn on_limit(&self, cx: &mut Cx<'s>) -> JsResult<()> {
        let v = cx.get_v(self.parser, "maxHeaderPairs");
        let limit = match &v {
            Ok(v) => v.as_number().unwrap_or(0.0),
            Err(_) => 0.0,
        };
        if let Some(rt) = crate::state::current() {
            rt.http
                .within(self.id, self.turn, |e| e.parser.set_limit(limit));
        }
        v.map(|_| ())
    }

    /// The headers that the parser holds, as a list of names and values.
    fn headers(&self, cx: &mut Cx<'s>, input: &[u8]) -> JsResult<Local<'s>> {
        let mut list = [Local::undefined(); 2 * MOST_FIELDS];
        let rt = shared(cx)?;
        let h = self.h;
        // (no JS runs in here: a new string is a GC point, and no more)
        let made = rt.http.within(self.id, self.turn, |e| {
            let n = e.parser.fields().min(MOST_FIELDS);
            for (i, pair) in list.as_chunks_mut::<2>().0.iter_mut().take(n).enumerate() {
                let (name, value) = e.parser.field(i, input);
                *pair = [
                    common::name_text(cx, h, name)?,
                    cx.new_string_latin1(value)?.into(),
                ];
            }
            Ok(2 * n)
        });
        let n = made.unwrap_or(Ok(0))?;
        let list = list.get(..n).unwrap_or_default();
        Ok(cx.create_array_from_list(list)?.into())
    }

    fn url(&self, cx: &mut Cx<'s>, input: &[u8]) -> JsResult<Local<'s>> {
        let rt = shared(cx)?;
        let made = rt.http.within(self.id, self.turn, |e| {
            cx.new_string_latin1(e.parser.url(input))
        });
        match made {
            Some(url) => Ok(url?.into()),
            None => Ok(cx.new_string("")?.into()),
        }
    }

    /// Hands out the headers of now and the target: more than 31 headers, and the trailers.
    fn on_fields(&self, cx: &mut Cx<'s>, input: &[u8]) -> JsResult<()> {
        let Some(f) = self.slot(cx, ON_HEADERS)? else {
            return Ok(());
        };
        let headers = self.headers(cx, input)?;
        let url = self.url(cx, input)?;
        shared(cx)?
            .http
            .within(self.id, self.turn, |e| e.parser.set_flushed());
        self.call(cx, JS_THREW, |cx| {
            if cx.runs_host(f, common::parser_on_headers) {
                common::on_headers(cx, self.h, self.parser, headers, url)
            } else {
                cx.call(f, self.parser, &[headers, url]).map(|_| ())
            }
        })
    }

    /// Do the headers of this head go to `kOnHeaders`? After the first list that went there, all of this parser do, up
    /// to the next `initialize`.
    fn is_told_early(&self, cx: &mut Cx<'s>, rt: &Shared) -> JsResult<bool> {
        let is_flushed = rt
            .http
            .within(self.id, self.turn, |e| e.parser.is_flushed());
        Ok(is_flushed == Some(true) && self.slot(cx, ON_HEADERS_COMPLETE)?.is_some())
    }

    /// `is_told`: `kOnHeaders` had the headers and the target.
    fn on_head(&self, cx: &mut Cx<'s>, input: &[u8], is_told: bool) -> JsResult<()> {
        let rt = shared(cx)?;
        let answer = |answer: i32| {
            rt.http
                .within(self.id, self.turn, |e| e.parser.answer(answer));
        };
        let state = rt.http.within(self.id, self.turn, |e| {
            e.has_head = true;
            let p = &e.parser;
            let is_request = p.kind() == Kind::Request;
            HeadParts {
                version: p.version(),
                headers: Local::undefined(),
                method: is_request.then(|| p.method()),
                url: Local::undefined(),
                status: (!is_request).then(|| p.status()),
                message: Local::undefined(),
                is_upgrade: p.is_upgrade(),
                stays: p.should_keep_alive(),
            }
        });
        let Some(mut head) = state else {
            return Ok(());
        };
        let Some(f) = self.slot(cx, ON_HEADERS_COMPLETE)? else {
            answer(0);
            return Ok(());
        };
        if !is_told {
            head.headers = self.headers(cx, input)?;
            if head.method.is_some() {
                head.url = self.url(cx, input)?;
            }
        }
        if head.status.is_some() {
            let made = rt.http.within(self.id, self.turn, |e| {
                cx.new_string_latin1(e.parser.status_message(input))
            });
            if let Some(text) = made {
                head.message = text?.into();
            }
        }
        let why = ("HPE_CB_HEADERS_COMPLETE", "User callback error");
        let n = self.call(cx, why, |cx| {
            let v = if cx.runs_host(f, common::parser_on_headers_complete) {
                common::on_headers_complete(cx, self.h, self.parser, &head)?
            } else {
                let number = |v: Option<i32>| v.map_or(Local::undefined(), Local::int32);
                let args = [
                    Local::int32(head.version.0.into()),
                    Local::int32(head.version.1.into()),
                    head.headers,
                    number(head.method.map(i32::from)),
                    head.url,
                    number(head.status.map(i32::from)),
                    head.message,
                    Local::boolean(head.is_upgrade),
                    Local::boolean(head.stays),
                ];
                cx.call(f, self.parser, &args)?
            };
            match v.as_int32() {
                Some(n) => Ok(n),
                // (`undefined` of an `onIncoming` with no return is 0)
                None if v.is_undefined() => Ok(0),
                None => {
                    let n = cx.to_number(v)?;
                    // (IntegerValue, then the low half)
                    Ok(if n.is_finite() { n as i64 as i32 } else { 0 })
                }
            }
        })?;
        answer(n);
        Ok(())
    }

    fn on_body(&self, cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let Some(f) = self.slot(cx, ON_BODY)? else {
            return Ok(());
        };
        let k = keep_of(cx, self.h)?;
        let part = buffer::new_buffer(cx, k, bytes)?;
        self.call(cx, JS_THREW, |cx| {
            if cx.runs_host(f, common::parser_on_body) {
                common::on_body(cx, self.h, self.parser, part)
            } else {
                cx.call(f, self.parser, &[part]).map(|_| ())
            }
        })
    }

    fn on_end(&self, cx: &mut Cx<'s>, input: &[u8]) -> JsResult<()> {
        let has_trailers = shared(cx)?.http.within(self.id, self.turn, |e| {
            e.enlist(None);
            e.parser.fields() > 0
        });
        if has_trailers == Some(true) {
            self.on_fields(cx, input)?;
        }
        let Some(f) = self.slot(cx, ON_MESSAGE_COMPLETE)? else {
            return Ok(());
        };
        let why = (
            "HPE_CB_MESSAGE_COMPLETE",
            "`on_message_complete` callback error",
        );
        self.call(cx, why, |cx| {
            if cx.runs_host(f, common::parser_on_message_complete) {
                common::on_message_complete(cx, self.h, self.parser)
            } else {
                cx.call(f, self.parser, &[]).map(|_| ())
            }
        })
    }
}

// ---- the connections of a server ----------------------------------------------------------------------------

fn new_list<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let Some(nt) = nt.as_object() else {
        let text = "Class constructor ConnectionsList cannot be invoked without 'new'";
        return Err(cx.throw_type_error(text));
    };
    let proto = ep9_vm::IntrinsicId::ObjectPrototype;
    let o = cx.ordinary_create_from_constructor(nt, proto)?;
    let lists = &shared(cx)?.http.lists;
    let id = lists.get() + 1;
    lists.set(id);
    let key = h.key(cx, It::PList)?;
    cx.private_define(o, key, Local::int32(id as i32));
    Ok(o.into())
}

fn list_id<'s>(cx: &mut Cx<'s>, h: H<'s>, list: Local<'s>) -> JsResult<u32> {
    let key = h.key(cx, It::PList)?;
    match cx.private_get(list, key).and_then(|v| v.as_int32()) {
        Some(id) => Ok(id as u32),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// The parsers of the list `this` that `keep` takes, as an Array.
fn list_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    keep: impl FnMut(&mut Entry) -> bool,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, args)?;
    let list = list_id(cx, h, this)?;
    let ids = shared(cx)?.http.listed(list, keep);
    let out = cx.new_array();
    let all = h.item(cx, It::Listed).as_object();
    let mut n = 0;
    for id in ids {
        let parser = all.and_then(|all| cx.dense_element(all, u64::from(id)));
        if let Some(parser) = parser.filter(|p| p.is_object()) {
            cx.create_data_property_index_or_throw(out, n, parser)?;
            n += 1;
        }
    }
    Ok(out.into())
}

fn all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    list_of(cx, this, &args, |_| true)
}

fn idle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    list_of(cx, this, &args, |e| e.started.is_none())
}

fn active<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    list_of(cx, this, &args, |e| e.is_active)
}

/// `list.expired(headersTimeout, requestTimeout)`: the connections whose head, or whose message, takes longer. Each
/// is in the answer once.
fn expired<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ms = |i: usize| args.get(i).as_number().map(|v| v as u32 as u64);
    let (Some(mut head), Some(mut whole)) = (ms(0), ms(1)) else {
        return Err(cx.throw_type_error("ep9_rt: expired() takes two numbers"));
    };
    if whole > 0 && head > whole {
        (head, whole) = (whole, head);
    }
    let now = Instant::now();
    list_of(cx, this, &args, |e| {
        let Some(started) = e.started.filter(|_| e.is_active) else {
            return false;
        };
        let age = now.saturating_duration_since(started).as_nanos();
        let is_over = |limit: u64| limit > 0 && age > u128::from(limit) * 1_000_000;
        let is_expired = (!e.has_head && is_over(head)) || is_over(whole);
        if is_expired {
            e.is_active = false;
        }
        is_expired
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A callback closes its parser, and the next new parser gets the same id: the call that is still open below the
    /// callback must not go on with that one.
    #[test]
    fn a_call_ends_with_its_parser() {
        let state = State::default();
        let id = state.add();
        let open = state.start(id).unwrap();
        assert_eq!(state.within(id, open, |_| ()), Some(()));
        state.drop_entry(id);
        assert_eq!(state.within(id, open, |_| ()), None);
        assert_eq!(state.add(), id);
        for _ in 0..4 {
            assert_eq!(state.within(id, open, |_| ()), None);
            let turn = state.start(id).unwrap();
            assert_eq!(state.within(id, turn, |_| ()), Some(()));
        }
    }
}
