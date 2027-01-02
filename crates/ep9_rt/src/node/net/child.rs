//! What `node:child_process` and `node:cluster` have of this module: the streams of a child, the channel between a
//! child and its parent, and the sockets that go over it.
//!
//! ```text
//!  child.stdout       net.Socket ─► Pipe ─► a socket of crate::net::child
//!  the channel        Pipe, and its record (node/child/channel.rs) in the place of the parser of node:http:
//!                     its bytes go there, and its end
//!  a handle that came ─► taken() ─► a TCP or a Pipe
//! ```

use ep9_vm::{Cx, JsArray, JsObject, JsResult, Local};

use super::super::async_hooks::scope;
use super::super::{get, uv};
use super::{It, N, define, handle, is_a, read, rt, server, write};
use crate::net::sock::{SockKind, Wrote};

/// The record of `node:net`, which is loaded now.
fn load<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<N<'s>> {
    if let Some(n) = N::loaded(cx, k)? {
        return Ok(n);
    }
    get(cx, k, "node:net")?;
    match N::loaded(cx, k)? {
        Some(n) => Ok(n),
        None => Err(cx.throw_type_error("ep9_rt: the record of node:net is missing")),
    }
}

/// `new Pipe(..)` with no descriptor yet.
pub(in crate::node) fn new_pipe<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let n = load(cx, k)?;
    handle::fresh(cx, n, SockKind::Pipe)
}

/// The object for the socket `id`, which has none yet.
pub(in crate::node) fn handle_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    kind: SockKind,
    id: u32,
) -> JsResult<Local<'s>> {
    let n = load(cx, k)?;
    handle::made(cx, n, kind, id)
}

/// `net.Socket({ handle, readable, writable })`. (`None`: the option is not there.)
pub(in crate::node) fn socket<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
    readable: bool,
    writable: Option<bool>,
) -> JsResult<Local<'s>> {
    let n = load(cx, k)?;
    let options = cx.new_object();
    define(cx, options, "handle", handle)?;
    define(cx, options, "readable", Local::boolean(readable))?;
    if let Some(on) = writable {
        define(cx, options, "writable", Local::boolean(on))?;
    }
    let class = n.item(cx, It::Socket);
    Ok(cx.construct(class, &[options.into()], class)?.into())
}

/// `handle[owner_symbol]`: the server or the socket of a handle; undefined for none.
pub(in crate::node) fn owner<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<Local<'s>> {
    match N::loaded(cx, k)? {
        Some(n) => super::read_at(cx, n, handle, It::Owner),
        None => Ok(Local::undefined()),
    }
}

/// The number of the socket of `handle`; `None`: it is closed, or no handle of this module.
pub(in crate::node) fn id<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<Option<u32>> {
    match N::loaded(cx, k)? {
        Some(n) => handle::id_of(cx, n, handle),
        None => Ok(None),
    }
}

/// What a value is that a program sends to another process, or gives a child as a descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) enum Sent {
    Socket,
    Server,
    Bound,
    /// A `TCP` or a `Pipe`.
    Handle,
}

/// `None`: it is nothing of this module.
pub(in crate::node) fn sent<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<Option<Sent>> {
    let Some(n) = N::loaded(cx, k)? else {
        return Ok(None);
    };
    let kinds = [
        (It::Socket, Sent::Socket),
        (It::Server, Sent::Server),
        (It::BoundSocket, Sent::Bound),
        (It::Tcp, Sent::Handle),
        (It::Pipe, Sent::Handle),
    ];
    for (class, kind) in kinds {
        if is_a(cx, n, v, class)? {
            if kind == Sent::Handle && handle::is_below(cx, n, v)? {
                return Ok(None);
            }
            return Ok(Some(kind));
        }
    }
    Ok(None)
}

/// `new net.Server()`.
pub(in crate::node) fn new_server<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let n = load(cx, k)?;
    let class = n.item(cx, It::Server);
    Ok(cx.construct(class, &[], class)?.into())
}

/// A `BoundSocket` that has `handle`, which came from somewhere else.
pub(in crate::node) fn new_bound<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = load(cx, k)?;
    server::bound_of(cx, n, handle)
}

/// `boundSocket[kTransfer]().data.handle`: the handle, which the `BoundSocket` has no more.
pub(in crate::node) fn take_bound<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    bound: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = load(cx, k)?;
    server::transfer(cx, n, bound)
}

/// The bytes and the end of `handle` go to `record` from now on, and it reads.
pub(in crate::node) fn join<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
    record: Local<'s, JsArray>,
) -> JsResult<()> {
    let n = load(cx, k)?;
    let key = n.key(cx, It::PParser)?;
    cx.private_set(handle, key, record);
    if let Some(id) = handle::id_of(cx, n, handle)? {
        rt(cx)?.lp.socks(|net| net.sock_join(id));
    }
    Ok(())
}

pub(in crate::node) fn start_reads<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<i32> {
    let n = load(cx, k)?;
    handle::start_reads(cx, n, handle)
}

/// The bytes of `handle` go to nobody from now on, and it reads no more: another process has the socket.
pub(in crate::node) fn give_away<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<()> {
    let n = load(cx, k)?;
    write(
        cx,
        handle,
        "onread",
        cx.intrinsic(ep9_vm::IntrinsicId::FunctionPrototype),
    )?;
    handle::stop_reads(cx, n, handle)?;
    Ok(())
}

pub(in crate::node) fn close<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<()> {
    let n = load(cx, k)?;
    handle::close_handle(cx, n, handle, Local::undefined())
}

/// How a write to a channel went.
pub(in crate::node) enum Message {
    Sent,
    /// `done` is called at its end.
    Waits,
    Failed(i32),
}

/// The write `wrote` of a message to the channel `handle`; `done`: a function with no arguments.
pub(in crate::node) fn after_write<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
    wrote: Wrote,
    done: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s>>,
) -> JsResult<Message> {
    Ok(match wrote {
        Wrote::All => Message::Sent,
        Wrote::Failed(e) => Message::Failed(uv::of(&e).1),
        Wrote::Waits => {
            let n = load(cx, k)?;
            let done = done(cx)?;
            let done = scope::bind_once(cx, "WRITEWRAP", done)?;
            let request = cx.new_object();
            define(cx, request, "oncomplete", done)?;
            handle::wait_write(cx, n, handle, request.into())?;
            Message::Waits
        }
    })
}

/// The fields of a socket that this process gives a child as a descriptor: it reads no more.
pub(in crate::node) fn stop_as_stdio<'s>(
    cx: &mut Cx<'s>,
    handle: Local<'s>,
    stream: Local<'s>,
) -> JsResult<()> {
    write(cx, handle, "reading", Local::boolean(false))?;
    super::call_m(cx, handle, "readStop", &[])?;
    super::call_m(cx, stream, "pause", &[])?;
    write(cx, stream, "readableFlowing", Local::boolean(false))?;
    let state = read(cx, stream, "_readableState")?;
    write(cx, state, "reading", Local::boolean(false))
}
