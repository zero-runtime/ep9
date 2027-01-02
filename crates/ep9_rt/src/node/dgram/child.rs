//! What `node:child_process` and `node:cluster` have of this module: the sockets that go to another process, and the
//! handles that the primary of a cluster opens for its workers (Linux, macOS; libuv has no such thing on Windows).
//!
//! ```text
//!  child.send(m, socket)   sent() ─► socket[state].handle ─► Net::udp_gift ─► the channel
//!  process.on('message')   taken() ─► a UDP with the descriptor that came ─► new Socket(type).bind(handle)
//!  a worker: socket.bind ─► cluster._getServer ─► the primary: bound_handle() ─► taken() ─► replaceHandle
//! ```

use ep9_vm::{Cx, JsObject, JsResult, Local};

use super::super::get;
use super::super::net::read;
use super::{D, It, St, field, handle, loaded, shared, socket, state_of};
use crate::net::child::Came;

/// The record of the module, which is loaded now.
fn load<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<D<'s>> {
    if let Some(d) = loaded(cx, k)? {
        return Ok(d);
    }
    get(cx, k, "node:dgram")?;
    match loaded(cx, k)? {
        Some(d) => Ok(d),
        None => Err(cx.throw_type_error("ep9_rt: the record of node:dgram is missing")),
    }
}

/// What a value of this module is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) enum Sent {
    Socket,
    /// A `UDP`.
    Handle,
}

/// `None`: it is nothing of this module.
pub(in crate::node) fn sent<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<Option<Sent>> {
    let Some(d) = loaded(cx, k)? else {
        return Ok(None);
    };
    for (class, kind) in [(It::Socket, Sent::Socket), (It::Udp, Sent::Handle)] {
        let class = d.item(cx, class);
        if v.is_object() && cx.instance_of(v, class)? {
            return Ok(Some(kind));
        }
    }
    Ok(None)
}

/// `socket.type` and `socket[kStateSymbol].handle`.
pub(in crate::node) fn parts_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    socket: Local<'s>,
) -> JsResult<(Local<'s>, Local<'s>)> {
    let d = load(cx, k)?;
    let kind = read(cx, socket, "type")?;
    let state = state_of(cx, d, socket)?;
    Ok((kind, field(cx, d, state, St::Handle)?))
}

/// The number of the socket of `handle`. `None`: it is closed, or no handle of this module.
pub(in crate::node) fn id<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<Option<u32>> {
    match loaded(cx, k)? {
        Some(d) => handle::id_of(cx, d, handle),
        None => Ok(None),
    }
}

/// `handle[owner_symbol]`: the socket of a handle; undefined for none.
pub(in crate::node) fn owner<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    handle: Local<'s>,
) -> JsResult<Local<'s>> {
    match loaded(cx, k)? {
        Some(d) => {
            let key = d.key(cx, It::Owner)?;
            cx.get_v(handle, key)
        }
        None => Ok(Local::undefined()),
    }
}

/// A `UDP` with the descriptor `came` of another process.
pub(in crate::node) fn taken<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    came: Came,
) -> JsResult<Local<'s>> {
    let d = load(cx, k)?;
    let handle = handle::fresh(cx, d)?;
    if let Some(id) = handle::id_of(cx, d, handle)? {
        shared(cx)?.lp.socks(|net| net.udp_take(id, came));
    }
    Ok(handle)
}

/// `new dgram.Socket(kind)`.
pub(in crate::node) fn new_socket<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    kind: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = load(cx, k)?;
    let class = d.item(cx, It::Socket);
    Ok(cx.construct(class, &[kind], class)?.into())
}

/// `_createSocketHandle(address, port, type, fd, flags)` of lib/internal/dgram.js: a handle, or the number of an
/// error.
pub(in crate::node) fn bound_handle<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    query: [Local<'s>; 5],
) -> JsResult<Local<'s>> {
    let d = load(cx, k)?;
    socket::bound_handle(cx, d, query)
}
