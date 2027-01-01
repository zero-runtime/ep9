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
// Ported for ep9 from Node.js lib/zlib.js and src/node_zlib.cc (v24.22.1).

//! The object `stream._handle`: node's C++ classes `Zlib`, `BrotliEncoder`, `BrotliDecoder`, `ZstdCompress` and
//! `ZstdDecompress`, which have one form here.
//!
//! ```text
//!  handle   #word, #id, #callback, #state, #input,     what node has in C++
//!           #context
//!           owner, onerror, buffer, cb, ..             what lib/zlib.js writes on it
//!  #id      0: no codec so far (made from #word at the first write)   n: State.live[n]   -1: closed
//!
//!  write()     ─► a copy of the input ─► a thread runs the codec, up to AHEAD bytes of output
//!                                    ─► Task::Completion ─► finish ─► the output, `_writeState`, processCallback
//!  writeSync() ─► the codec runs here
//! ```
//!
//! - A thread goes on after a full output ([`work`]): the next calls of `write`, which `processCallback` makes with the
//!   rest of the same input, find their output here. Each one still answers in its own turn. Other calls get the same
//!   bytes, in the same order ([`Early`]).
//! - The answers run in the async context that made the handle, as in node: the handle is the resource `ZLIB`.
//! - The packer of zstd cannot change its thread. It sits in one of the pool ([`Seated`]).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};

use ep9_vm::{Args, Cx, ErrorKind, HostTable, JsKey, JsObject, JsResult, Local, Throw, WeakId};
use ep9_zlib::{Codec, Left, PackZstd, Problem, Step, ZstdSettings};

use super::options::{Maker, codec_of};
use super::{D, FIELDS as FIRST_FIELD, FILE, It, Kind, LIKES, stream};
use crate::keep;
use crate::loop_::Task;
use crate::node::async_hooks::scope;
use crate::node::crypto::calls::{self, read_key};
use crate::node::crypto::data::Data;
use crate::node::errors::throw_code;
use crate::node::{pool, shared};
use crate::web::buffer_source;

/// The output that a thread makes with nobody asking for it yet.
const AHEAD: usize = 128 << 10;
/// The input that `writeSync` copies at a time, for a codec that may not take all of it.
const PIECE: usize = 64 << 10;

// ---- the codecs of a runtime ----------------------------------------------------------------------

/// The codecs of the handles of this runtime.
#[derive(Default)]
pub(crate) struct State {
    live: RefCell<Live>,
    /// The places of the jobs whose answers did not come yet, by the ids of their operations: those of the handles, and
    /// those of `oneshot.rs`.
    waiting: RefCell<HashMap<u32, Place>>,
    pub(super) oneshots: RefCell<HashMap<u32, super::oneshot::Place>>,
}

#[derive(Default)]
struct Live {
    /// The entry of the id n is at n - 1.
    list: Vec<Option<Entry>>,
    free: Vec<usize>,
    count: usize,
    /// At this count the next new entry looks for dead handles.
    sweep_at: usize,
}

struct Entry {
    /// The handle.
    weak: WeakId,
    /// What the collector knows of the memory of the codec.
    weight: usize,
    codec: Kept,
    /// The last work of a thread, with the outputs that wait.
    work: Option<Work>,
    /// Outputs that wait for calls that did not come.
    early: Option<Early>,
    /// A thread has the codec.
    is_busy: bool,
    /// `close()` came while it was busy.
    closes: bool,
}

enum Kept {
    Codec(Box<Codec>),
    /// The packer of zstd: what makes it, on this thread, or on one of the pool.
    New(Box<ZstdSettings>),
    Here(Box<PackZstd>),
    Seated(Seated),
    /// A job has it.
    Away,
}

/// A packer in the thread-local of a thread of the pool.
struct Seated {
    seat: usize,
    key: u64,
}

static KEYS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static PACKERS: RefCell<HashMap<u64, PackZstd>> = RefCell::default();
}

impl Seated {
    /// Runs `f` with the packer on its thread, which makes it at the first time from `settings`.
    fn run(
        &self,
        settings: Option<Box<ZstdSettings>>,
        f: impl FnOnce(&mut PackZstd) + Send + 'static,
    ) {
        let key = self.key;
        let job = move || {
            PACKERS.with_borrow_mut(|all| {
                if let Some(settings) = settings {
                    all.insert(key, PackZstd::new(*settings));
                }
                if let Some(packer) = all.get_mut(&key) {
                    f(packer);
                }
            });
        };
        pool::run_at(self.seat, Box::new(job));
    }
}

impl Drop for Seated {
    fn drop(&mut self) {
        let key = self.key;
        let last = move || drop(PACKERS.with_borrow_mut(|all| all.remove(&key)));
        pool::rise(self.seat, Box::new(last));
    }
}

impl Kept {
    fn of(maker: Maker) -> Kept {
        match maker {
            Maker::Codec(codec) => Kept::Codec(codec),
            Maker::Zstd(settings) => Kept::New(settings),
            Maker::Word(_) => Kept::Away,
        }
    }

    fn weight(&self) -> usize {
        match self {
            Kept::Codec(codec) => codec.weight(),
            Kept::New(settings) => settings.weight(),
            _ => 0,
        }
    }
}

/// The least count of codecs that makes a look for dead handles.
const FIRST_SWEEP: usize = 64;

impl Live {
    fn get(&mut self, id: usize) -> Option<&mut Entry> {
        self.list.get_mut(id.checked_sub(1)?)?.as_mut()
    }

    fn put(&mut self, entry: Entry) -> usize {
        self.count += 1;
        let at = self.free.pop().unwrap_or(self.list.len());
        match self.list.get_mut(at) {
            Some(place) => *place = Some(entry),
            None => self.list.push(Some(entry)),
        }
        at + 1
    }

    fn take(&mut self, id: usize) -> Option<Entry> {
        let at = id.checked_sub(1)?;
        let entry = self.list.get_mut(at)?.take()?;
        self.free.push(at);
        self.count -= 1;
        // (after a time with many streams the next look for dead ones comes as early as before it)
        self.sweep_at = self.sweep_at.min(self.count * 2 + FIRST_SWEEP);
        Some(entry)
    }

    /// The ids of the entries whose handles are dead.
    fn dead(&mut self, cx: &Cx<'_>) -> Vec<usize> {
        let mut dead = Vec::new();
        for (id, entry) in (1..).zip(&self.list) {
            if let Some(entry) = entry
                && !entry.is_busy
                && cx.weak_value(entry.weak).is_none()
            {
                dead.push(id);
            }
        }
        dead
    }
}

/// Takes the entry `id` away, and its codec with it.
fn free(cx: &mut Cx<'_>, id: usize) -> JsResult<()> {
    let entry = shared(cx)?.zlib.live.borrow_mut().take(id);
    if let Some(entry) = entry {
        cx.drop_weak(entry.weak);
        cx.remove_external_bytes(entry.weight);
    }
    Ok(())
}

/// A new entry for the codec of `maker`.
fn keep_codec<'s>(cx: &mut Cx<'s>, handle: Local<'s>, maker: Maker) -> JsResult<usize> {
    let rt = shared(cx)?;
    let dead = {
        let mut live = rt.zlib.live.borrow_mut();
        match live.count >= live.sweep_at.max(FIRST_SWEEP) {
            true => live.dead(cx),
            false => Vec::new(),
        }
    };
    for id in &dead {
        free(cx, *id)?;
    }
    let codec = Kept::of(match maker {
        Maker::Word(word) => codec_of(word),
        maker => maker,
    });
    let weight = codec.weight();
    // (false: the count of the collector is full)
    let weight = if cx.add_external_bytes(weight) {
        weight
    } else {
        0
    };
    let entry = Entry {
        weak: cx.new_weak(handle, 0),
        weight,
        codec,
        work: None,
        early: None,
        is_busy: false,
        closes: false,
    };
    let mut live = rt.zlib.live.borrow_mut();
    let id = live.put(entry);
    if !dead.is_empty() || live.count > live.sweep_at {
        live.sweep_at = live.count * 2;
    }
    Ok(id)
}

// ---- the work of a thread -------------------------------------------------------------------------

/// The calls of the codec for one input.
struct Work {
    codec: Option<Box<Codec>>,
    flush: u32,
    /// A copy of the bytes from `in_off` on.
    input: Vec<u8>,
    /// How many of them are left after the last output that JS has.
    left: usize,
    /// The room of the first output, and of each one after it.
    room: usize,
    next_room: usize,
    /// The outputs that wait, one behind the other from `at` on.
    out: Vec<u8>,
    at: usize,
    done: VecDeque<Done>,
}

/// One call of the codec.
struct Done {
    left: Left,
    wrote: usize,
    problem: Option<Problem>,
}

/// Runs the codec as `processCallback` and `write` do together: again after each full output, up to [`AHEAD`].
fn work(codec: &mut dyn Step, w: &mut Work) {
    let (mut end, mut room) = (0, w.room);
    let mut left = w.left;
    w.at = 0;
    loop {
        if w.out.len() < end + room {
            w.out.resize(end + room, 0);
        }
        let input = w.input.get(w.input.len() - left..).unwrap_or_default();
        let output = w.out.get_mut(end..end + room).unwrap_or_default();
        let now = codec.run(w.flush, input, output);
        let problem = codec.problem();
        let is_last = problem.is_some() || now.output != 0;
        w.done.push_back(Done {
            left: now,
            wrote: room - now.output,
            problem,
        });
        left = now.input;
        end += room;
        room = w.next_room;
        if is_last || end + room > AHEAD {
            return;
        }
    }
}

/// What a thread made ahead for calls that did not come: the program changed `_chunkSize` in the middle of a chunk, or
/// called `writeSync` between two answers. These bytes go out before all others.
struct Early {
    bytes: Vec<u8>,
    at: usize,
    /// The call for the rest of the same chunk has this flush and this many bytes, and the codec has read some of them.
    flush: u32,
    left: usize,
    read: usize,
    /// The codec stopped by itself, with this problem or with none: it is not to run for that chunk again.
    end: Option<Option<Problem>>,
}

/// A call that ran behind the bytes of `early`.
struct Behind {
    early: Option<Early>,
    input: Vec<u8>,
    out: Vec<u8>,
    done: Done,
}

impl Early {
    fn of(w: &Work) -> Early {
        let mut early = Early {
            bytes: Vec::new(),
            at: 0,
            flush: w.flush,
            left: w.left,
            read: 0,
            end: None,
        };
        let (mut at, mut room) = (w.at, w.room);
        for done in &w.done {
            if done.problem.is_none() {
                let made = w.out.get(at..at + done.wrote).unwrap_or_default();
                early.bytes.extend_from_slice(made);
            }
            early.read = w.left.saturating_sub(done.left.input);
            if done.problem.is_some() || done.left.output != 0 {
                early.end = Some(done.problem.clone());
            }
            at += room;
            room = w.next_room;
        }
        early
    }

    /// One call of the codec behind the bytes that wait. `is_rest`: `input` is the rest of the same chunk. `true`: with
    /// it, or with the next chunk (`is_next`), nothing is left here.
    fn run(
        &mut self,
        codec: &mut Kept,
        [is_rest, is_next]: [bool; 2],
        flush: u32,
        mut input: &[u8],
        output: &mut [u8],
    ) -> (Left, Option<Problem>, bool) {
        let waits = self.bytes.get(self.at..).unwrap_or_default();
        let (to, place) = output.split_at_mut(waits.len().min(output.len()));
        for (to, from) in to.iter_mut().zip(waits) {
            *to = *from;
        }
        self.at += to.len();
        let mut left = Left {
            input: input.len(),
            output: place.len(),
        };
        if place.is_empty() {
            return (left, None, false);
        }
        if is_rest {
            input = input.get(self.read..).unwrap_or_default();
            left.input = input.len();
            if let Some(problem) = self.end.take() {
                return (left, problem, true);
            }
        }
        let (left, problem) = codec.run(flush, input, place);
        (left, problem, is_rest || is_next)
    }
}

/// The place where a thread leaves its work.
type Place = Arc<Mutex<Option<Work>>>;

// ---- the object -----------------------------------------------------------------------------------

/// The fields of a handle, in the order of the model object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Word,
    Id,
    /// `processCallback`.
    Callback,
    /// `_writeState`.
    State,
    /// The chunk whose bytes [`Entry::work`] has.
    Input,
    /// What the answers run in (`scope::keep`).
    Context,
    // What a program sees.
    Owner,
    OnError,
    Buffer,
    Cb,
    AvailOutBefore,
    AvailInBefore,
    InOff,
    FlushFlag,
}

/// The names of the fields; that of [`Field::Owner`] is a symbol.
pub(super) const FIELDS: [&str; 14] = [
    "#word",
    "#id",
    "#callback",
    "#state",
    "#input",
    "#context",
    "",
    "onerror",
    "buffer",
    "cb",
    "availOutBefore",
    "availInBefore",
    "inOff",
    "flushFlag",
];

/// The class of the handle of `kind`: its place among the items from [`LIKES`] on.
fn class_index(kind: Kind) -> u64 {
    match kind {
        Kind::BrotliCompress => 1,
        Kind::BrotliDecompress => 2,
        Kind::ZstdCompress => 3,
        Kind::ZstdDecompress => 4,
        _ => 0,
    }
}

/// A handle.
#[derive(Clone, Copy)]
pub(super) struct ZlibHandle<'s> {
    o: Local<'s>,
    d: D<'s>,
    like: Local<'s, JsObject>,
    /// `o` had the form of `like` at the last look.
    is_plain: bool,
}

impl<'s> ZlibHandle<'s> {
    /// A new one: the codec is made at the first write, or it is there because the options needed one.
    pub(super) fn make(
        cx: &mut Cx<'s>,
        d: D<'s>,
        kind: Kind,
        maker: Maker,
        state: Local<'s>,
        owner: Local<'s>,
    ) -> JsResult<ZlibHandle<'s>> {
        let like = d.object(cx, LIKES + class_index(kind))?;
        let (none, zero) = (Local::undefined(), Local::int32(0));
        let word = match &maker {
            Maker::Word(word) => Local::int32(*word),
            _ => none,
        };
        let callback = d.item(cx, It::ProcessCallback);
        let on_error = d.item(cx, It::OnError);
        let values = [
            word, zero, callback, state, none, none, owner, on_error, none, none, none, none, none,
            none,
        ];
        let Some(o) = cx.new_object_from(like, &values) else {
            return Err(broken(cx));
        };
        let handle = ZlibHandle {
            o: o.into(),
            d,
            like,
            is_plain: true,
        };
        let context = scope::keep(cx, "ZLIB", handle.o)?;
        if !context.is_undefined() {
            handle.set(cx, Field::Context, context)?;
        }
        if !matches!(maker, Maker::Word(_)) {
            let id = keep_codec(cx, handle.o, maker)?;
            handle.set(cx, Field::Id, Local::int32(id as i32))?;
        }
        Ok(handle)
    }

    /// `None` if `v` is not one.
    pub(super) fn of(cx: &mut Cx<'s>, d: D<'s>, v: Local<'s>) -> JsResult<Option<ZlibHandle<'s>>> {
        for i in 0..5 {
            let like = d.object(cx, LIKES + i)?;
            if cx.field_of(v, like, Field::Id as usize).is_some() {
                return Ok(Some(ZlibHandle {
                    o: v,
                    d,
                    like,
                    is_plain: true,
                }));
            }
        }
        let name = d.key(cx, FIRST_FIELD + Field::Id as u64)?;
        if cx.private_get(v, name).is_none() {
            return Ok(None);
        }
        let like = d.object(cx, LIKES)?;
        Ok(Some(ZlibHandle {
            o: v,
            d,
            like,
            is_plain: false,
        }))
    }

    pub(super) fn value(self) -> Local<'s> {
        self.o
    }

    fn key(self, cx: &mut Cx<'s>, field: Field) -> JsResult<Local<'s, JsKey>> {
        self.d.key(cx, FIRST_FIELD + field as u64)
    }

    /// A field. For one that a program sees: the property.
    pub(super) fn get(self, cx: &mut Cx<'s>, field: Field) -> JsResult<Local<'s>> {
        if self.is_plain
            && let Some(v) = cx.field_of(self.o, self.like, field as usize)
        {
            return Ok(v);
        }
        let key = self.key(cx, field)?;
        if (field as usize) < Field::Owner as usize {
            return cx.private_get(self.o, key).ok_or_else(|| broken(cx));
        }
        read_key(cx, self.o, key)
    }

    pub(super) fn set(
        self,
        cx: &mut Cx<'s>,
        field: Field,
        v: impl Into<Local<'s>>,
    ) -> JsResult<()> {
        let v = v.into();
        if self.is_plain && cx.set_field_of(self.o, self.like, field as usize, v) {
            return Ok(());
        }
        let key = self.key(cx, field)?;
        if (field as usize) < Field::Owner as usize {
            return match cx.private_set(self.o, key, v) {
                true => Ok(()),
                false => Err(broken(cx)),
            };
        }
        cx.put(self.o, key, v)
    }

    fn id(self, cx: &mut Cx<'s>) -> JsResult<i32> {
        Ok(self.get(cx, Field::Id)?.as_int32().unwrap_or(-1))
    }

    /// The id of its entry, which the first call makes. An error for a closed one.
    fn open(self, cx: &mut Cx<'s>) -> JsResult<usize> {
        let id = self.id(cx)?;
        if id > 0 {
            return Ok(id as usize);
        }
        let word = self.get(cx, Field::Word)?.as_int32();
        let Some(word) = word.filter(|_| id == 0) else {
            // (node ends the program here: `Assertion failed: !closed_ && "already finalized"`)
            return Err(calls::error(cx, "zlib binding closed"));
        };
        let id = keep_codec(cx, self.o, Maker::Word(word))?;
        self.set(cx, Field::Id, Local::int32(id as i32))?;
        Ok(id)
    }

    /// `handle.close()`.
    pub(super) fn close(self, cx: &mut Cx<'s>) -> JsResult<()> {
        let id = self.id(cx)?;
        if id > 0 {
            let rt = shared(cx)?;
            let mut live = rt.zlib.live.borrow_mut();
            if let Some(entry) = live.get(id as usize)
                && entry.is_busy
            {
                entry.closes = true;
                return Ok(());
            }
            drop(live);
            free(cx, id as usize)?;
        }
        if id >= 0 {
            let context = self.get(cx, Field::Context)?;
            scope::over(cx, context);
        }
        self.set(cx, Field::Input, Local::undefined())?;
        self.set(cx, Field::Id, Local::int32(-1))
    }

    /// Writes what is left to `_writeState`: `[availOut, availIn]`.
    fn tell(self, cx: &mut Cx<'s>, left: Left) -> JsResult<()> {
        let state = self.get(cx, Field::State)?;
        let mut bytes = [0u8; 8];
        let words = [left.output as u32, left.input as u32];
        for (to, from) in bytes
            .iter_mut()
            .zip(words.map(u32::to_ne_bytes).as_flattened())
        {
            *to = *from;
        }
        match buffer_source(cx, state)? {
            Some((buffer, at, 8..)) => cx.write_buffer_bytes(buffer, at, &bytes),
            // (a program took its memory away)
            _ => Ok(()),
        }
    }

    /// `EmitError`: `handle.onerror(message, errno, code)`.
    fn fail(self, cx: &mut Cx<'s>, problem: &Problem) -> JsResult<()> {
        let f = self.get(cx, Field::OnError)?;
        let message = calls::text(cx, &problem.message)?;
        let code = calls::text(cx, &problem.code)?;
        if f.is_callable() {
            cx.call(f, self.o, &[message, Local::int32(problem.errno), code])?;
        }
        Ok(())
    }

    /// `handle.write(..)`: the answer comes in a later turn.
    pub(super) fn write_later(self, cx: &mut Cx<'s>, call: &WriteCall<'s>) -> JsResult<()> {
        let id = self.open(cx)?;
        let rt = shared(cx)?;
        let (room, in_len) = (call.out_len as usize, call.in_len as usize);
        let is_same = self.get(cx, Field::Input)?.is_same_bits(&call.input);
        let (codec, old) = {
            let mut live = rt.zlib.live.borrow_mut();
            let Some(entry) = live.get(id) else {
                return Err(broken(cx));
            };
            if entry.is_busy {
                // (node ends the program here: `CHECK_EQ(false, write_in_progress_)`)
                return Err(calls::error(
                    cx,
                    "a write of this zlib handle is in progress",
                ));
            }
            let has_more = entry.work.as_ref().is_some_and(|w| !w.done.is_empty());
            if let Some(w) = &entry.work
                && has_more
                && is_same
                && (w.flush, w.left, w.next_room) == (call.flush, in_len, room)
            {
                entry.is_busy = true;
                drop(live);
                return self.wait(cx, id, call, None);
            }
            if has_more || entry.early.is_some() {
                drop(live);
                return self.write_behind(cx, id, call);
            }
            entry.is_busy = true;
            (
                std::mem::replace(&mut entry.codec, Kept::Away),
                entry.work.take(),
            )
        };
        // The rest of the bytes that are here, or a copy of the new ones into the same memory.
        let goes_on = is_same
            && in_len != 0
            && (old.as_ref())
                .is_some_and(|w| w.done.is_empty() && w.left == in_len && w.flush == call.flush);
        let (mut input, out) = old.map_or_else(Default::default, |w| (w.input, w.out));
        if !goes_on {
            input.clear();
            if in_len != 0 {
                let (from, at) = call.input_at;
                cx.read_buffer_bytes(from, at, u64::from(call.in_len), &mut input)?;
            }
            self.set(cx, Field::Input, call.input)?;
        }
        let is_ours = {
            let callback = self.get(cx, Field::Callback)?;
            callback.is_same_bits(&self.d.item(cx, It::ProcessCallback))
        };
        let mut w = Work {
            codec: None,
            flush: call.flush,
            input,
            left: in_len,
            room,
            // (only `processCallback` is known to ask for the rest)
            next_room: match is_ours {
                true => room + call.out_off as usize,
                false => AHEAD,
            },
            out,
            at: 0,
            done: VecDeque::new(),
        };
        let place = Place::default();
        let waker = rt.lp.waker();
        let op = rt.lp.next_id();
        let to = Arc::clone(&place);
        let give = move |w: Work| {
            *to.lock().unwrap_or_else(PoisonError::into_inner) = Some(w);
            waker.post(Task::Completion { op, result: Ok(0) });
        };
        let (settings, seated) = match codec {
            Kept::Codec(mut codec) => {
                pool::run(Box::new(move || {
                    work(&mut *codec, &mut w);
                    w.codec = Some(codec);
                    give(w);
                }));
                return self.wait(cx, id, call, Some((op, place)));
            }
            Kept::Here(mut packer) => {
                // (it was made on this thread, by a `writeSync` before)
                work(&mut *packer, &mut w);
                give(w);
                if let Some(entry) = rt.zlib.live.borrow_mut().get(id) {
                    entry.codec = Kept::Here(packer);
                }
                return self.wait(cx, id, call, Some((op, place)));
            }
            Kept::New(settings) => {
                let seated = Seated {
                    seat: pool::sit(),
                    key: KEYS.fetch_add(1, Ordering::Relaxed),
                };
                (Some(settings), seated)
            }
            Kept::Seated(seated) => (None, seated),
            Kept::Away => return Err(broken(cx)),
        };
        seated.run(settings, move |packer| {
            work(packer, &mut w);
            give(w);
        });
        if let Some(entry) = rt.zlib.live.borrow_mut().get(id) {
            entry.codec = Kept::Seated(seated);
        }
        self.wait(cx, id, call, Some((op, place)))
    }

    /// [`ZlibHandle::write_later`] with outputs that wait for other calls: this rare one runs here, and its answer comes in
    /// a later turn as always.
    #[cold]
    fn write_behind(self, cx: &mut Cx<'s>, id: usize, call: &WriteCall<'s>) -> JsResult<()> {
        let (mut codec, early) = self.take(cx, id)?;
        let made = self.step_behind(cx, &mut codec, early, call, true);
        self.set(cx, Field::Input, call.input)?;
        let rt = shared(cx)?;
        let mut live = rt.zlib.live.borrow_mut();
        let Some(entry) = live.get(id) else {
            return Err(broken(cx));
        };
        entry.codec = codec;
        let Behind {
            early,
            input,
            out,
            done,
        } = made?;
        entry.early = early;
        entry.is_busy = true;
        entry.work = Some(Work {
            codec: None,
            flush: call.flush,
            left: input.len(),
            input,
            room: out.len(),
            next_room: AHEAD,
            out,
            at: 0,
            done: VecDeque::from([done]),
        });
        drop(live);
        self.wait(cx, id, call, None)
    }

    /// One call of the codec behind the bytes of `early`.
    fn step_behind(
        self,
        cx: &mut Cx<'s>,
        codec: &mut Kept,
        early: Option<Early>,
        call: &WriteCall<'s>,
        is_next: bool,
    ) -> JsResult<Behind> {
        let is_same = self.get(cx, Field::Input)?.is_same_bits(&call.input);
        let (mut input, mut out) = (Vec::new(), vec![0; call.out_len as usize]);
        let (from, at) = call.input_at;
        cx.read_buffer_bytes(from, at, u64::from(call.in_len), &mut input)?;
        let Some(mut early) = early else {
            return Err(broken(cx));
        };
        let is_rest = is_same && (early.flush, early.left) == (call.flush, input.len());
        let (left, problem, is_over) =
            early.run(codec, [is_rest, is_next], call.flush, &input, &mut out);
        let done = Done {
            left,
            wrote: out.len() - left.output,
            problem,
        };
        Ok(Behind {
            early: (!is_over).then_some(early),
            input,
            out,
            done,
        })
    }

    /// Keeps what [`finish`] needs. With no job (`None`) the output is there: its turn is the next one.
    fn wait(
        self,
        cx: &mut Cx<'s>,
        id: usize,
        call: &WriteCall<'s>,
        job: Option<(u32, Place)>,
    ) -> JsResult<()> {
        let rt = shared(cx)?;
        let k = self.d.object(cx, It::Keep)?;
        let is_ready = job.is_none();
        let (op, place) = job.unwrap_or_else(|| (rt.lp.next_id(), Place::default()));
        rt.zlib.waiting.borrow_mut().insert(op, place);
        let kept = cx.new_record(&[
            Local::number(f64::from(op)),
            Local::int32(id as i32),
            self.o,
            call.output,
            Local::number(f64::from(call.out_off)),
        ]);
        let entry = cx.new_record(&[self.d.item(cx, It::Finish), kept.into()]);
        // (the resource that a program sees is the handle)
        scope::quiet(cx, |cx| keep::store(cx, k, op, "ZLIB", entry))?;
        rt.lp.begin_op(op);
        if is_ready {
            rt.lp.waker().post(Task::Completion { op, result: Ok(0) });
        }
        Ok(())
    }

    /// `AfterThreadPoolWork`: the answer of one write. `new`: what the thread left; else the output was there before.
    fn answer(
        self,
        cx: &mut Cx<'s>,
        id: usize,
        new: Option<Work>,
        output: Local<'s>,
        off: u64,
    ) -> JsResult<()> {
        let rt = shared(cx)?;
        let mut live = rt.zlib.live.borrow_mut();
        let Some(entry) = live.get(id) else {
            return Ok(());
        };
        entry.is_busy = false;
        if let Some(mut new) = new {
            if let Some(codec) = new.codec.take() {
                entry.codec = Kept::Codec(codec);
            }
            entry.work = Some(new);
        }
        let has_early = entry.early.is_some();
        let mut work = entry.work.take();
        drop(live);
        let done = work.as_mut().and_then(|w| w.done.pop_front());
        let mut problem = None;
        if let (Some(w), Some(done)) = (&mut work, done) {
            if done.problem.is_none() {
                let bytes = w.out.get(w.at..w.at + done.wrote).unwrap_or_default();
                // (a program can have taken the memory away since)
                if let Some((to, at, len)) = buffer_source(cx, output)?
                    && off + bytes.len() as u64 <= len
                {
                    cx.write_buffer_bytes(to, at + off, bytes)?;
                }
                self.tell(cx, done.left)?;
            }
            w.at += w.room;
            w.room = w.next_room;
            w.left = done.left.input;
            problem = done.problem;
        }
        // (with nothing left the memory goes: a program can have many streams that wait for bytes)
        work = work.filter(|w| w.left != 0 || !w.done.is_empty());
        if work.is_none() && !has_early {
            self.set(cx, Field::Input, Local::undefined())?;
        }
        if let Some(entry) = rt.zlib.live.borrow_mut().get(id) {
            entry.work = work;
        }
        if let Some(problem) = problem {
            return self.fail(cx, &problem);
        }
        let callback = self.get(cx, Field::Callback)?;
        match callback.is_same_bits(&self.d.item(cx, It::ProcessCallback)) {
            true => stream::process_callback(cx, self.d, self),
            false => cx.call(callback, self.o, &[]).map(drop),
        }
    }

    /// The end of an answer: a `close()` that came while the thread worked, also if a function of the program threw.
    fn close_if_asked(self, cx: &mut Cx<'s>, id: usize, done: JsResult<()>) -> JsResult<()> {
        let rt = shared(cx)?;
        let mut live = rt.zlib.live.borrow_mut();
        let entry = live.get(id).filter(|entry| !entry.is_busy);
        let closes = entry.is_some_and(|entry| std::mem::take(&mut entry.closes));
        drop(live);
        if !closes {
            return done;
        }
        let e = done.err().map(|t| cx.catch_exception(t)).transpose()?;
        self.close(cx)?;
        e.map_or(Ok(()), |e| Err(cx.throw(e)))
    }

    /// `handle.writeSync(..)`.
    pub(super) fn write_now(self, cx: &mut Cx<'s>, call: &WriteCall<'s>) -> JsResult<()> {
        let id = self.open(cx)?;
        let (mut codec, early) = self.take(cx, id)?;
        let mut left_early = None;
        let done = if early.is_some() {
            let made = self.step_behind(cx, &mut codec, early, call, false);
            made.and_then(|made| {
                left_early = made.early;
                let (to, at) = call.output_at;
                let bytes = made.out.get(..made.done.wrote).unwrap_or_default();
                cx.write_buffer_bytes(to, at, bytes)?;
                Ok((made.done.left, made.done.problem))
            })
        } else {
            self.steps_now(cx, &mut codec, call, &mut Vec::new())
        };
        let rt = shared(cx)?;
        if let Some(entry) = rt.zlib.live.borrow_mut().get(id) {
            entry.codec = codec;
            entry.early = left_early;
        }
        let (left, problem) = done?;
        match problem {
            Some(problem) => self.fail(cx, &problem),
            None => self.tell(cx, left),
        }
    }

    /// The codec of the entry `id`, for a call on this thread, and the outputs that wait for other calls.
    fn take(self, cx: &mut Cx<'s>, id: usize) -> JsResult<(Kept, Option<Early>)> {
        let rt = shared(cx)?;
        let mut live = rt.zlib.live.borrow_mut();
        let entry = live.get(id).filter(|entry| !entry.is_busy);
        let taken = entry.map(|entry| {
            let work = entry.work.take().filter(|w| !w.done.is_empty());
            let early = entry.early.take().or(work.as_ref().map(Early::of));
            (std::mem::replace(&mut entry.codec, Kept::Away), early)
        });
        drop(live);
        match taken {
            Some((Kept::New(settings), early)) => {
                Ok((Kept::Here(Box::new(PackZstd::new(*settings))), early))
            }
            Some(taken) => Ok(taken),
            None => Err(calls::error(
                cx,
                "a write of this zlib handle is in progress",
            )),
        }
    }

    fn steps_now(
        self,
        cx: &mut Cx<'s>,
        codec: &mut Kept,
        call: &WriteCall<'s>,
        input: &mut Vec<u8>,
    ) -> JsResult<(Left, Option<Problem>)> {
        let (from, at) = call.input_at;
        let (to, to_at) = call.output_at;
        let is_packer = !matches!(codec, Kept::Codec(codec) if codec.may_stop());
        let mut left = Left {
            input: call.in_len as usize,
            output: call.out_len as usize,
        };
        loop {
            // A packer takes all. Another codec gets no more than it can use, as far as one knows: the caller comes
            // back with the rest.
            let part = match is_packer {
                true => left.input,
                false => left.input.min(PIECE),
            };
            let is_last = part == left.input;
            input.clear();
            if part != 0 {
                let at = at + u64::from(call.in_len) - left.input as u64;
                cx.read_buffer_bytes(from, at, part as u64, input)?;
            }
            let flush = if is_last { call.flush } else { 0 };
            let place = to_at + u64::from(call.out_len) - left.output as u64;
            let (now, problem) = if cx.is_shared_array_buffer(to) {
                let mut output = vec![0; left.output];
                let done = codec.run(flush, input, &mut output);
                cx.write_buffer_bytes(to, place, &output)?;
                done
            } else {
                cx.fill_buffer_bytes(to, place, left.output as u64, |output| {
                    codec.run(flush, input, output)
                })?
            };
            left.input -= part - now.input;
            left.output = now.output;
            if is_last || problem.is_some() || now.input != 0 || now.output == 0 {
                return Ok((left, problem));
            }
        }
    }

    /// `handle.reset()`.
    pub(super) fn reset(self, cx: &mut Cx<'s>) -> JsResult<()> {
        let id = self.id(cx)?;
        if id <= 0 {
            return Ok(());
        }
        let rt = shared(cx)?;
        let mut live = rt.zlib.live.borrow_mut();
        let Some(entry) = live.get(id as usize) else {
            return Ok(());
        };
        if entry.is_busy {
            drop(live);
            let why = "Cannot reset zlib stream while a write is in progress";
            return Err(calls::error(cx, why));
        }
        // (outputs that wait are of the old stream of bytes; the input that made them comes again)
        if let Some(work) = &mut entry.work {
            work.done.clear();
        }
        entry.early = None;
        let problem = match &mut entry.codec {
            Kept::Codec(codec) => codec.reset().err(),
            Kept::Here(packer) => packer.reset().err(),
            Kept::Seated(seated) => {
                // (it gives no error)
                seated.run(None, |packer| drop(packer.reset()));
                None
            }
            Kept::New(_) | Kept::Away => None,
        };
        drop(live);
        match problem {
            Some(problem) => self.fail(cx, &problem),
            None => Ok(()),
        }
    }

    /// `handle.params(level, strategy)`.
    pub(super) fn set_level(self, cx: &mut Cx<'s>, level: i32) -> JsResult<()> {
        let id = self.open(cx)?;
        let rt = shared(cx)?;
        let mut live = rt.zlib.live.borrow_mut();
        let done = match live.get(id).map(|entry| &mut entry.codec) {
            Some(Kept::Codec(codec)) => codec.set_level(level),
            _ => Ok(()),
        };
        drop(live);
        match done {
            Ok(()) => Ok(()),
            Err(problem) => self.fail(cx, &problem),
        }
    }
}

impl Kept {
    /// One call on this thread.
    fn run(&mut self, flush: u32, input: &[u8], output: &mut [u8]) -> (Left, Option<Problem>) {
        let codec: &mut dyn Step = match self {
            Kept::Codec(codec) => &mut **codec,
            Kept::Here(packer) => &mut **packer,
            Kept::Seated(seated) => return seated.run_and_wait(flush, input, output),
            Kept::New(_) | Kept::Away => {
                let left = Left {
                    input: input.len(),
                    output: output.len(),
                };
                return (left, None);
            }
        };
        let left = codec.run(flush, input, output);
        (left, codec.problem())
    }
}

impl Seated {
    /// A `writeSync` after a `write`: this thread waits for the other one.
    fn run_and_wait(&self, flush: u32, input: &[u8], output: &mut [u8]) -> (Left, Option<Problem>) {
        let (give, get) = mpsc::channel();
        let (input_len, room) = (input.len(), output.len());
        let input = input.to_vec();
        self.run(None, move |packer| {
            let mut output = vec![0; room];
            let left = packer.run(flush, &input, &mut output);
            // (the other side is there: it waits)
            let _ = give.send((left, packer.problem(), output));
        });
        match get.recv() {
            Ok((left, problem, bytes)) => {
                for (to, from) in output.iter_mut().zip(bytes) {
                    *to = from;
                }
                (left, problem)
            }
            Err(_) => {
                let left = Left {
                    input: input_len,
                    output: room,
                };
                (left, None)
            }
        }
    }
}

/// An object of this file has not the form that this file gave it.
#[cold]
fn broken(cx: &mut Cx<'_>) -> Throw {
    calls::type_error(cx, "Illegal invocation")
}

/// The answer for the entry `args.get(0)` came. With `args.get(1)` the program ends: nobody gets it.
fn finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let d = Data::of(cx, &args)?;
    let is_end = args.get(1).as_bool() == Some(true);
    let Some(kept) = args.get(0).as_array().filter(|_| !is_end) else {
        return Ok(none);
    };
    let [op, id, handle, output, out_off] =
        [0, 1, 2, 3, 4].map(|i| cx.dense_element(kept, i).unwrap_or(none));
    let (op, id) = (cx.to_uint32(op)?, cx.to_uint32(id)? as usize);
    let off = out_off.as_number().unwrap_or(0.0) as u64;
    let rt = shared(cx)?;
    let place = rt.zlib.waiting.borrow_mut().remove(&op);
    let new = place.and_then(|p| p.lock().unwrap_or_else(PoisonError::into_inner).take());
    let Some(handle) = ZlibHandle::of(cx, d, handle)? else {
        return Ok(none);
    };
    let context = handle.get(cx, Field::Context)?;
    scope::run(cx, context, |cx| {
        let done = handle.answer(cx, id, new, output, off);
        handle.close_if_asked(cx, id, done)
    })?;
    Ok(none)
}

// ---- the methods ----------------------------------------------------------------------------------

/// The arguments of `write` and `writeSync`: `(flush, in, in_off, in_len, out, out_off, out_len)`.
pub(super) struct WriteCall<'s> {
    pub(super) flush: u32,
    pub(super) input: Local<'s>,
    /// The buffer of the input and the place of its first byte.
    input_at: (Local<'s, JsObject>, u64),
    in_len: u32,
    output: Local<'s>,
    output_at: (Local<'s, JsObject>, u64),
    out_off: u32,
    out_len: u32,
}

impl<'s> WriteCall<'s> {
    /// The checks of node.
    pub(super) fn of(
        cx: &mut Cx<'s>,
        [flush, input, in_off, in_len, output, out_off, out_len]: [Local<'s>; 7],
    ) -> JsResult<WriteCall<'s>> {
        let flush = cx.to_uint32(flush)?;
        let (in_off, in_len) = match input.is_null() {
            true => (0, 0),
            false => (cx.to_uint32(in_off)?, cx.to_uint32(in_len)?),
        };
        let (out_off, out_len) = (cx.to_uint32(out_off)?, cx.to_uint32(out_len)?);
        let Some((to, to_at, to_size)) = buffer_source(cx, output)? else {
            return Err(broken(cx));
        };
        let (from, from_at, from_size) = match input.is_null() {
            true => (to, 0, 0),
            false => match buffer_source(cx, input)? {
                Some(source) => source,
                None => return Err(broken(cx)),
            },
        };
        for (off, len, size, name) in [
            (in_off, in_len, from_size, "input"),
            (out_off, out_len, to_size, "output"),
        ] {
            if u64::from(off) + u64::from(len) > size {
                let why = format!("{name} buffer is out of bounds");
                let kind = ErrorKind::RangeError;
                return Err(throw_code(cx, kind, &why, "ERR_OUT_OF_RANGE"));
            }
        }
        Ok(WriteCall {
            flush,
            input,
            input_at: (from, from_at + u64::from(in_off)),
            in_len,
            output,
            output_at: (to, to_at + u64::from(out_off)),
            out_off,
            out_len,
        })
    }

    fn of_args(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<WriteCall<'s>> {
        WriteCall::of(cx, [0, 1, 2, 3, 4, 5, 6].map(|i| args.get(i)))
    }
}

/// The handle that a method of its class runs on.
fn this_handle<'s>(cx: &mut Cx<'s>, args: &Args<'s>, this: Local<'s>) -> JsResult<ZlibHandle<'s>> {
    let d = Data::of(cx, args)?;
    match ZlibHandle::of(cx, d, this)? {
        Some(handle) => Ok(handle),
        None => Err(broken(cx)),
    }
}

macro_rules! methods {
    ($($name:ident($cx:ident, $handle:ident, $args:ident) $body:block)*) => {$(
        pub(super) fn $name<'s>(
            $cx: &mut Cx<'s>,
            this: Local<'s>,
            $args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let $handle = this_handle($cx, &$args, this)?;
            $body
            Ok(Local::undefined())
        }
    )*};
}

methods! {
    write(cx, handle, args) {
        let call = WriteCall::of_args(cx, &args)?;
        handle.write_later(cx, &call)?;
    }
    write_sync(cx, handle, args) {
        let call = WriteCall::of_args(cx, &args)?;
        handle.write_now(cx, &call)?;
    }
    close(cx, handle, args) {
        let _ = args;
        handle.close(cx)?;
    }
    params(cx, handle, args) {
        // (the codec has no other strategy after its start)
        let level = cx.to_int32(args.get(0))?;
        cx.to_int32(args.get(1))?;
        handle.set_level(cx, level)?;
    }
    reset(cx, handle, args) {
        let _ = args;
        handle.reset(cx)?;
    }
}

fn no_new<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(broken(cx))
}

fn members(t: &mut HostTable, name: &'static str) {
    t.file(FILE);
    t.function_class(name, 0, no_new);
    t.method("write", 0, write).enumerable();
    t.method("writeSync", 0, write_sync).enumerable();
    t.method("close", 0, close).enumerable();
    t.method("params", 0, params).enumerable();
    t.method("reset", 0, reset).enumerable();
}

/// Makes the 5 classes with their model objects, and the functions of the answers.
pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, d: D<'s>) -> JsResult<()> {
    for (i, name) in (FIRST_FIELD..).zip(FIELDS) {
        let key = match name {
            "" => d.item(cx, It::Owner),
            _ if name.starts_with('#') => cx.new_private_name(name).value(),
            _ => cx.key(name).value(),
        };
        d.put(cx, i, key)?;
    }
    let done = cx.new_builtin_closure(finish, "", 2, d.value());
    d.put(cx, It::Finish, done)?;
    let tables: [ep9_vm::HostTableFn; 5] = [
        |t| members(t, "Zlib"),
        |t| members(t, "BrotliEncoder"),
        |t| members(t, "BrotliDecoder"),
        |t| members(t, "ZstdCompress"),
        |t| members(t, "ZstdDecompress"),
    ];
    let mut fields = [(cx.key(""), Local::undefined()); FIELDS.len()];
    for (i, field) in (FIRST_FIELD..).zip(&mut fields) {
        field.0 = d.key(cx, i)?;
    }
    for (i, table) in (LIKES..).zip(tables) {
        let class = cx.new_host_class(table, d.value(), None)?;
        let proto = calls::read(cx, class.into(), "prototype")?;
        let Some(proto) = proto.as_object() else {
            return Err(broken(cx));
        };
        let like = cx.new_template(proto, &fields);
        d.put(cx, i, like)?;
    }
    Ok(())
}
