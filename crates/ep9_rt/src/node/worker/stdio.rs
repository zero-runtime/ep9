//! The standard streams of workers: `worker.stdin`, `worker.stdout`, `worker.stderr` in the parent and
//! `process.stdin`, `process.stdout`, `process.stderr` in the worker (`ReadableWorkerStdio` and `WritableWorkerStdio` of
//! node's lib/internal/worker/io.js, and their part of lib/internal/worker.js, v24.22.1, MIT).
//!
//! ```text
//!  the worker                                                     the parent
//!  process.stdout.write ─► _writev ─► Event::Text ───────────────► worker.stdout.push(chunk) ─► pipe ─► process.stdout
//!        its callback  ◄── Down::More ◄─────────────────────────── worker.stdout._read()
//!  console.log: nobody made process.stdout ─► Event::Text at once
//!                                                    nobody made worker.stdout and process.stdout ─► a direct write
//!  process.stdin.push ◄── Down::Input ◄─────────────────────────── worker.stdin.write
//!  process.stdin._read ─► Event::More ───────────────────────────► its callback
//! ```
//!
//! - The state of a stream ([`St`]) is a record in a private field. Its owner is the loop handle of the worker, or 0 in
//!   the worker: a write that waits and a reader that has started hold the loop there (node's `kWaitingStreams`).
//! - Node makes the two streams of the parent and their pipes with each worker. Here that happens when the program asks
//!   for them, when `process.stdout` is a stream already, or when its reader is slow: a program cannot tell, and a worker
//!   that only logs costs no stream in the parent.

use ep9_vm::{Args, Cx, HostTable, JsArray, JsObject, JsResult, Local};

use super::super::event_target::data::{Data, Item};
use super::super::event_target::{fail, js};
use super::super::process::{self, chunk_bytes};
use super::super::{buffer, get};
use super::{Event, Link, hold_worker, lock, threads::Down};
use crate::node::shared;
use crate::state::Shared;

/// The `K.mods` key of the record. Not a module id.
pub(crate) const RECORD: &str = "ep9:worker_stdio";

/// The file that a stack trace names.
const FILE: &str = "node:internal/worker/io";

/// The items of the record of the classes.
#[derive(Clone, Copy)]
enum Ws {
    K,
    Writable,
    Readable,
    /// The private name of the state of a stream.
    State,
    /// `process.stdin`, `process.stdout` and `process.stderr` of this worker.
    Stdin,
    Stdout,
    Stderr,
    Len,
}

/// The items of the state of a stream.
#[derive(Clone, Copy)]
enum St {
    /// The loop handle of the worker; 0: this runtime is the worker.
    Owner,
    /// 0 to 2.
    Fd,
    /// The callback of the write that waits.
    Callback,
    /// A reader that has started holds the loop.
    Holds,
    Started,
    Len,
}

/// The items of the record that a Worker has for its streams.
#[derive(Clone, Copy)]
pub(super) enum Ps {
    /// The loop handle of the worker.
    Owner,
    /// The streams, or undefined; `Stdin` is null without the option.
    Stdin,
    Stdout,
    Stderr,
    /// The texts go to `process.stdout` and `process.stderr` (no option of that name).
    PipedOut,
    PipedErr,
    /// The worker has ended the stream, or has ended itself.
    EndedOut,
    EndedErr,
    /// The questions that wait: a Map from the number to the functions of the promise.
    Questions,
    /// The heap profile that runs.
    HeapProfile,
    Len,
}

impl Item for Ws {
    fn at(self) -> u64 {
        self as u64
    }
}
impl Item for St {
    fn at(self) -> u64 {
        self as u64
    }
}
impl Item for Ps {
    fn at(self) -> u64 {
        self as u64
    }
}

// ---- the classes -------------------------------------------------------------------------------------------

#[cold]
fn writable_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("WritableWorkerStdio", 2, writable_new);
    t.method("_writev", 2, writable_writev);
    t.method("_final", 1, writable_final);
}

#[cold]
fn readable_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("ReadableWorkerStdio", 2, readable_new);
    t.method("_read", 0, readable_read);
}

/// Makes the record.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let ws = Data::make::<{ Ws::Len as usize }>(cx);
    ws.put(cx, Ws::K, k)?;
    let state = cx.new_private_name("#state");
    ws.put(cx, Ws::State, state.value())?;
    let stream = get(cx, k, "node:stream")?;
    let parent = js::get(cx, stream, "Writable")?.as_function();
    let class = cx.new_host_class(writable_table, ws.value(), parent)?;
    ws.put(cx, Ws::Writable, class)?;
    let parent = js::get(cx, stream, "Readable")?.as_function();
    let class = cx.new_host_class(readable_table, ws.value(), parent)?;
    ws.put(cx, Ws::Readable, class)?;
    Ok(ws.value())
}

fn record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    let v = get(cx, k, RECORD)?;
    Data::from(v).ok_or_else(|| cx.throw_type_error("ep9_rt: the streams of workers are broken"))
}

fn state_of<'s>(cx: &mut Cx<'s>, ws: Data<'s>, stream: Local<'s>) -> JsResult<Option<Data<'s>>> {
    let key = ws.key(cx, Ws::State)?;
    Ok(cx.private_get(stream, key).and_then(Data::from))
}

fn number(v: Local<'_>) -> u32 {
    v.as_number().unwrap_or(0.0) as u32
}

/// A new stream `fd` of the class `class`.
fn open<'s>(
    cx: &mut Cx<'s>,
    ws: Data<'s>,
    class: Ws,
    (owner, fd): (u32, usize),
    holds: bool,
) -> JsResult<Local<'s>> {
    let st = Data::make::<{ St::Len as usize }>(cx);
    st.put(cx, St::Owner, Local::number(f64::from(owner)))?;
    st.put(cx, St::Fd, Local::int32(fd as i32))?;
    st.put(cx, St::Holds, Local::boolean(holds))?;
    st.put(cx, St::Started, Local::boolean(false))?;
    let class = ws.item(cx, class);
    let stream = js::construct(cx, class, &[])?;
    let key = ws.key(cx, Ws::State)?;
    cx.private_define(stream, key, st.value());
    Ok(stream.into())
}

fn writable_new<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        return Err(fail::no_new(cx, &args, "WritableWorkerStdio"));
    }
    let options = cx.new_object();
    cx.create_data_property_or_throw(options, "decodeStrings", Local::boolean(false))?;
    Ok(cx
        .construct_super(args.callee(), &[options.into()], nt)?
        .into())
}

fn readable_new<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        return Err(fail::no_new(cx, &args, "ReadableWorkerStdio"));
    }
    let this: Local<'s> = cx.construct_super(args.callee(), &[], nt)?.into();
    let data = cx.closure_data(args.callee());
    let parts = cx.new_record(&[data, this]);
    let ended = cx.new_builtin_closure(readable_ended, "", 0, parts);
    let on = js::get(cx, this, "on")?;
    for ev in ["end", "close"] {
        let name = cx.key(ev).value();
        js::call(cx, on, this, &[name, ended.into()])?;
    }
    Ok(this)
}

fn readable_ended<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(parts) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let at = |cx: &Cx<'s>, i| cx.dense_element(parts, i).unwrap_or(Local::undefined());
    if let Some(ws) = Data::from(at(cx, 0))
        && let Some(st) = {
            let stream = at(cx, 1);
            state_of(cx, ws, stream)?
        }
    {
        let rt = shared(cx)?;
        let owner = number(st.item(cx, St::Owner));
        let fd = number(st.item(cx, St::Fd)) as usize;
        if js::truthy(cx, st.item(cx, St::Started)) && js::truthy(cx, st.item(cx, St::Holds)) {
            st.put(cx, St::Started, Local::boolean(false))?;
            st.put(cx, St::Holds, Local::boolean(false))?;
            hold(&rt, owner, false);
        }
        want_more(&rt, owner, fd);
    }
    Ok(Local::undefined())
}

fn readable_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ws = Data::of(cx, &args)?;
    let Some(st) = state_of(cx, ws, this)? else {
        return Ok(Local::undefined());
    };
    let rt = shared(cx)?;
    let owner = number(st.item(cx, St::Owner));
    if !js::truthy(cx, st.item(cx, St::Started)) && js::truthy(cx, st.item(cx, St::Holds)) {
        st.put(cx, St::Started, Local::boolean(true))?;
        hold(&rt, owner, true);
    }
    want_more(&rt, owner, number(st.item(cx, St::Fd)) as usize);
    Ok(Local::undefined())
}

/// The bytes of `chunk`; a text has the encoding `encoding`.
fn bytes_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Vec<u8>> {
    if chunk.is_string() && encoding.is_string() {
        let name = cx.to_rust_string(encoding)?;
        if !matches!(name.as_str(), "utf8" | "utf-8" | "buffer") {
            let module = get(cx, k, "node:buffer")?;
            let class = js::get(cx, module, "Buffer")?;
            let from = js::get(cx, class, "from")?;
            let b = js::call(cx, from, class, &[chunk, encoding])?;
            return chunk_bytes(cx, b);
        }
    }
    chunk_bytes(cx, chunk)
}

fn writable_writev<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ws = Data::of(cx, &args)?;
    let Some(st) = state_of(cx, ws, this)? else {
        return Ok(Local::undefined());
    };
    let k = ws.object(cx, Ws::K)?;
    let (list, callback) = (args.get(0), args.get(1));
    let len = js::get(cx, list, "length")?;
    let list = cx.to_object(list)?;
    let mut chunks: Vec<Option<Vec<u8>>> = Vec::new();
    for i in 0..u64::from(number(len)) {
        let one = cx.get_index(list, i)?;
        let (chunk, encoding) = (js::get(cx, one, "chunk")?, js::get(cx, one, "encoding")?);
        chunks.push(Some(bytes_of(cx, k, chunk, encoding)?));
    }
    let rt = shared(cx)?;
    let owner = number(st.item(cx, St::Owner));
    let waits = !rt.exit.exit_emitted.get();
    if waits {
        st.put(cx, St::Callback, callback)?;
        hold(&rt, owner, true);
    }
    send(&rt, owner, number(st.item(cx, St::Fd)) as u8, chunks, waits);
    if !waits {
        js::call(cx, callback, Local::undefined(), &[])?;
    }
    Ok(Local::undefined())
}

fn writable_final<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ws = Data::of(cx, &args)?;
    if let Some(st) = state_of(cx, ws, this)? {
        let (owner, fd) = (
            number(st.item(cx, St::Owner)),
            number(st.item(cx, St::Fd)) as u8,
        );
        send(&*shared(cx)?, owner, fd, vec![None], false);
    }
    js::call(cx, args.get(0), Local::undefined(), &[])
}

/// The other side wants more of `stream`: the callback of its write (node's `kStdioWantsMoreDataCallback`).
fn wants_more<'s>(cx: &mut Cx<'s>, ws: Data<'s>, stream: Local<'s>) -> JsResult<()> {
    let Some(st) = state_of(cx, ws, stream)? else {
        return Ok(());
    };
    let callback = st.item(cx, St::Callback);
    if !callback.is_callable() {
        return Ok(());
    }
    st.put(cx, St::Callback, Local::undefined())?;
    let r = js::call(cx, callback, Local::undefined(), &[]);
    hold(&*shared(cx)?, number(st.item(cx, St::Owner)), false);
    r.map(|_| ())
}

// ---- between the threads ---------------------------------------------------------------------------------------

/// One more stream holds the loop for its owner, or one less.
fn hold(rt: &Shared, owner: u32, on: bool) {
    let change = |n: u32| {
        if on {
            n.saturating_add(1)
        } else {
            n.saturating_sub(1)
        }
    };
    if owner != 0 {
        return hold_worker(rt, owner, |c| c.waits = change(c.waits));
    }
    let n = change(rt.workers.waits.get());
    rt.workers.waits.set(n);
    if let Some(id) = rt.workers.control.get() {
        rt.lp.set_handle_ref(id, n > 0);
    }
}

/// Chunks of a stream go to the other side. `wants`: the writer waits until the reader wants more.
fn send(rt: &Shared, owner: u32, fd: u8, chunks: Vec<Option<Vec<u8>>>, wants: bool) {
    if owner == 0 {
        if let Some(me) = &rt.workers.me {
            for chunk in chunks {
                me.link.text(fd, chunk, wants);
            }
        }
        return;
    }
    if let Some(c) = rt.workers.children.borrow().get(&owner) {
        if wants {
            lock(&c.link.state).wants[0] = true;
        }
        c.link.inbox.push(Down::Input(chunks));
    }
}

/// The reader of stream `fd` wants more.
fn want_more(rt: &Shared, owner: u32, fd: usize) {
    if owner == 0 {
        if let Some(me) = &rt.workers.me
            && me.link.more(fd)
        {
            me.link.push(Event::More);
        }
        return;
    }
    if let Some(c) = rt.workers.children.borrow().get(&owner)
        && c.link.more(fd)
    {
        c.link.inbox.push(Down::More(fd as u8));
    }
}

// ---- in the worker ------------------------------------------------------------------------------------------------

/// A text of the console or the runtime for stdout (1) or stderr (2), if this runtime is a worker.
pub(crate) fn print(rt: &Shared, fd: i32, bytes: &[u8]) -> bool {
    let Some(me) = &rt.workers.me else {
        return false;
    };
    me.link.text(fd as u8, Some(bytes.to_vec()), false);
    true
}

/// Makes `process.stdin` (0), `process.stdout` (1) or `process.stderr` (2) of this worker.
pub(crate) fn make_own<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    fd: i32,
) -> JsResult<Local<'s>> {
    let ws = record(cx, k)?;
    let (class, place) = match fd {
        0 => (Ws::Readable, Ws::Stdin),
        1 => (Ws::Writable, Ws::Stdout),
        _ => (Ws::Writable, Ws::Stderr),
    };
    let stream = open(cx, ws, class, (0, fd as usize), true)?;
    ws.put(cx, place, stream)?;
    let rt = shared(cx)?;
    if fd == 0 && !rt.workers.me.as_ref().is_some_and(|m| m.has_stdin) {
        push(cx, stream, Local::null())?;
    }
    Ok(stream)
}

/// [`Down::More`] for stdout (1) or stderr (2) of this worker.
pub(super) fn own_more<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, fd: usize) -> JsResult<()> {
    let ws = record(cx, k)?;
    let stream = ws.item(cx, if fd == 2 { Ws::Stderr } else { Ws::Stdout });
    match stream.is_undefined() {
        true => Ok(()),
        false => wants_more(cx, ws, stream),
    }
}

/// [`Down::Input`]: chunks for `process.stdin`.
pub(super) fn input<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    chunks: &[Option<Vec<u8>>],
) -> JsResult<()> {
    let process = get(cx, k, "node:process")?;
    let stdin = js::get(cx, process, "stdin")?;
    for chunk in chunks {
        let chunk = value_of(cx, k, chunk.as_deref())?;
        push(cx, stdin, chunk)?;
    }
    Ok(())
}

/// The end of the run (node's `flushSync`, a listener of `exit`): what waits in stdout and stderr goes out.
pub(crate) fn flush<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let ws = record(cx, k)?;
    for at in [Ws::Stdout, Ws::Stderr] {
        let stream = ws.item(cx, at);
        if !stream.is_undefined() {
            wants_more(cx, ws, stream)?;
        }
    }
    Ok(())
}

// ---- in the parent -------------------------------------------------------------------------------------------------

fn push<'s>(cx: &mut Cx<'s>, stream: Local<'s>, chunk: Local<'s>) -> JsResult<()> {
    let f = js::get(cx, stream, "push")?;
    js::call(cx, f, stream, &[chunk])?;
    Ok(())
}

/// A Buffer of the chunk, or null for the end.
fn value_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    chunk: Option<&[u8]>,
) -> JsResult<Local<'s>> {
    match chunk {
        Some(bytes) => buffer::new_buffer(cx, k, bytes),
        None => Ok(Local::null()),
    }
}

/// `[fd, ...chunks]` of an [`Event::Text`].
pub(super) fn list_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    fd: u8,
    chunks: &[Option<Vec<u8>>],
) -> JsResult<Local<'s>> {
    let list = cx.new_array();
    cx.create_data_property_index_or_throw(list, 0, Local::int32(i32::from(fd)))?;
    for (i, chunk) in (1u64..).zip(chunks) {
        let chunk = value_of(cx, k, chunk.as_deref())?;
        cx.create_data_property_index_or_throw(list, i, chunk)?;
    }
    Ok(list.into())
}

/// The record of a new Worker with the handle `id`. `options`: what `stdin`, `stdout` and `stderr` say.
pub(super) fn open_parent<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    [stdin, stdout, stderr]: [bool; 3],
) -> JsResult<Data<'s>> {
    let ps = Data::make::<{ Ps::Len as usize }>(cx);
    ps.put(cx, Ps::Owner, Local::number(f64::from(id)))?;
    ps.put(cx, Ps::Stdin, Local::null())?;
    ps.put(cx, Ps::PipedOut, Local::boolean(!stdout))?;
    ps.put(cx, Ps::PipedErr, Local::boolean(!stderr))?;
    ps.put(cx, Ps::EndedOut, Local::boolean(false))?;
    ps.put(cx, Ps::EndedErr, Local::boolean(false))?;
    if stdin {
        let ws = record(cx, k)?;
        let stream = open(cx, ws, Ws::Writable, (id, 0), true)?;
        ps.put(cx, Ps::Stdin, stream)?;
    }
    for (fd, own) in [(1, stdout), (2, stderr)] {
        if !own && !direct(cx, fd)? {
            output(cx, k, ps, fd)?;
        }
    }
    Ok(ps)
}

/// A text of a worker goes straight to stdout (1) or stderr (2) of this runtime: nobody has made its stream or changed
/// `process`, and the reader takes what comes.
fn direct(cx: &mut Cx<'_>, fd: usize) -> JsResult<bool> {
    let rt = shared(cx)?;
    Ok(rt.stdio.takes_directly(&rt, fd as i32) && process::own_stream(cx, fd as i32)?)
}

/// `worker.stdout` (1) or `worker.stderr` (2); the first call makes it.
pub(super) fn output<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    ps: Data<'s>,
    fd: usize,
) -> JsResult<Local<'s>> {
    let (place, piped, ended) = places(fd);
    let made = ps.item(cx, place);
    if !made.is_undefined() {
        return Ok(made);
    }
    let ws = record(cx, k)?;
    let owner = number(ps.item(cx, Ps::Owner));
    let piped = js::truthy(cx, ps.item(cx, piped));
    let stream = open(cx, ws, Ws::Readable, (owner, fd), !piped)?;
    ps.put(cx, place, stream)?;
    if piped {
        let process = get(cx, k, "node:process")?;
        let to = js::get(cx, process, if fd == 2 { "stderr" } else { "stdout" })?;
        pipe_without_warning(cx, stream, to)?;
    }
    if js::truthy(cx, ps.item(cx, ended)) {
        push(cx, stream, Local::null())?;
    }
    Ok(stream)
}

fn places(fd: usize) -> (Ps, Ps, Ps) {
    match fd {
        2 => (Ps::Stderr, Ps::PipedErr, Ps::EndedErr),
        _ => (Ps::Stdout, Ps::PipedOut, Ps::EndedOut),
    }
}

/// `source.pipe(dest)` with no limit for the listeners of the two meanwhile.
fn pipe_without_warning<'s>(cx: &mut Cx<'s>, source: Local<'s>, dest: Local<'s>) -> JsResult<()> {
    let old = [
        js::get(cx, source, "_maxListeners")?,
        js::get(cx, dest, "_maxListeners")?,
    ];
    for s in [source, dest] {
        let f = js::get(cx, s, "setMaxListeners")?;
        js::call(cx, f, s, &[Local::number(f64::INFINITY)])?;
    }
    let pipe = js::get(cx, source, "pipe")?;
    js::call(cx, pipe, source, &[dest])?;
    for (s, old) in [source, dest].into_iter().zip(old) {
        let s = cx.to_object(s)?;
        cx.set(s, "_maxListeners", old, true)?;
    }
    Ok(())
}

/// An [`Event::Text`] in a turn of its own. False: [`arrived`] has to give it to the streams.
pub(super) fn arrived_directly<'s>(
    cx: &mut Cx<'s>,
    ps: Data<'s>,
    fd: u8,
    chunks: &[Option<Vec<u8>>],
) -> JsResult<bool> {
    let (place, _, ended) = places(usize::from(fd));
    if !ps.item(cx, place).is_undefined()
        || !js::truthy(cx, ps.item(cx, places(usize::from(fd)).1))
        || !direct(cx, usize::from(fd))?
    {
        return Ok(false);
    }
    let rt = shared(cx)?;
    for chunk in chunks {
        match chunk {
            Some(bytes) => rt.stdio.write_directly(&rt, i32::from(fd), bytes),
            None => ps.put(cx, ended, Local::boolean(true))?,
        }
    }
    want_more(&rt, number(ps.item(cx, Ps::Owner)), usize::from(fd));
    Ok(true)
}

/// The list `[fd, ...chunks]` of an [`Event::Text`] goes to the stream.
pub(super) fn arrived<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    ps: Data<'s>,
    list: Local<'s, JsArray>,
) -> JsResult<()> {
    let fd = number(cx.dense_element(list, 0).unwrap_or(Local::undefined())) as usize;
    let stream = output(cx, k, ps, fd)?;
    let destroyed = js::get(cx, stream, "destroyed")?;
    if js::truthy(cx, destroyed) {
        let rt = shared(cx)?;
        want_more(&rt, number(ps.item(cx, Ps::Owner)), fd);
        return Ok(());
    }
    let mut i = 1;
    while let Some(chunk) = cx.dense_element(list, i) {
        if chunk.is_null() {
            ps.put(cx, places(fd).2, Local::boolean(true))?;
        }
        push(cx, stream, chunk)?;
        i += 1;
    }
    Ok(())
}

/// [`Event::More`]: the worker wants more of `worker.stdin`.
pub(super) fn stdin_more<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    ps: Data<'s>,
) -> JsResult<()> {
    let ws = record(cx, k)?;
    let stdin = ps.item(cx, Ps::Stdin);
    wants_more(cx, ws, stdin)
}

/// The worker has ended: so do its streams (the end of node's `kDispose`).
pub(super) fn close_parent<'s>(cx: &mut Cx<'s>, ps: Data<'s>) -> JsResult<()> {
    for fd in [1, 2] {
        let (place, _, ended) = places(fd);
        ps.put(cx, ended, Local::boolean(true))?;
        let stream = ps.item(cx, place);
        if !stream.is_undefined() {
            let done = js::get(cx, stream, "readableEnded")?;
            let destroyed = js::get(cx, stream, "destroyed")?;
            if !js::truthy(cx, done) && !js::truthy(cx, destroyed) {
                push(cx, stream, Local::null())?;
            }
        }
    }
    Ok(())
}

/// The end of the program: the texts of a worker that the loop did not see go out.
pub(super) fn last_texts(rt: &Shared, link: &Link) {
    let events = std::mem::take(&mut lock(&link.state).events);
    for e in events {
        if let Event::Text { fd, chunks } = e {
            for bytes in chunks.into_iter().flatten() {
                rt.stdio.write_directly(rt, i32::from(fd), &bytes);
            }
        }
    }
}
