//! What the primary has for a server of its workers: lib/internal/cluster/round_robin_handle.js and
//! shared_handle.js.
//!
//! ```text
//!  round robin   net.Server ─► its handle ─► connection ─► queue ─► the first free worker ─► { accepted } ─► free again
//!  shared        the listening handle goes to each worker that asks
//! ```

use ep9_vm::{Args, Cx, JsArray, JsObject, JsResult, Local, ObjectClass};

use super::super::dgram::child as dgram;
use super::super::get;
use super::super::net::child as net;
use super::primary::answer;
use super::{BoundHandle, C, It, call_m, first_of, new_map, on, read, send, text, write};

// The places of the record of a handle.
/// Map: the number of a worker ─► the worker.
const ALL: u64 = 0;
const HANDLE: u64 = 1;
const DATA: u64 = 2;
/// The error of a shared handle.
const ERRNO: u64 = 3;
/// Round robin: the server while it does not listen yet, else null. Shared: undefined.
const SERVER: u64 = 4;
/// Map: the workers that wait for a connection.
const FREE: u64 = 5;
/// Map: a number ─► a connection that waits for a worker. The next number.
const QUEUE: u64 = 6;
const NEXT: u64 = 7;
const KEY: u64 = 8;
const LEN: usize = 9;

fn record<'s>(cx: &mut Cx<'s>, handle: Local<'s>) -> JsResult<BoundHandle<'s>> {
    match handle.as_array() {
        Some(a) => Ok(BoundHandle(a)),
        None => Err(cx.throw_type_error("ep9_rt: the record of a server of a cluster is missing")),
    }
}

fn new_record<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsArray>> {
    let h = cx.new_record(&[Local::undefined(); LEN]);
    let all = new_map(cx);
    BoundHandle(h).put(cx, ALL, all)?;
    BoundHandle(h).put(cx, HANDLE, Local::null())?;
    Ok(h)
}

fn id_of<'s>(cx: &mut Cx<'s>, worker: Local<'s>) -> JsResult<Local<'s>> {
    read(cx, worker, "id")
}

pub(super) fn data<'s>(cx: &Cx<'s>, handle: Local<'s>) -> Local<'s> {
    match handle.as_array() {
        Some(a) => BoundHandle(a).item(cx, DATA),
        None => Local::undefined(),
    }
}

pub(super) fn set_data<'s>(cx: &mut Cx<'s>, handle: Local<'s>, v: Local<'s>) -> JsResult<()> {
    record(cx, handle)?.put(cx, DATA, v)
}

pub(super) fn has<'s>(cx: &mut Cx<'s>, handle: Local<'s>, worker: Local<'s>) -> JsResult<bool> {
    let h = record(cx, handle)?;
    let id = id_of(cx, worker)?;
    let all = h.item(cx, ALL);
    cx.collection_has(all, ObjectClass::Map, id)
}

/// `handle.add(worker, send)`.
pub(super) fn add<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    handle: Local<'s>,
    worker: Local<'s>,
    query: [Local<'s>; 5],
) -> JsResult<()> {
    let h = record(cx, handle)?;
    let (id, all) = (id_of(cx, worker)?, h.item(cx, ALL));
    cx.collection_set(all, ObjectClass::Map, id, worker)?;
    let server = h.item(cx, SERVER);
    if server.is_object() {
        // (it does not listen yet)
        let f = c.closure(cx, on_ready, "done", 0, &query);
        on(cx, server, "once", "listening", f)?;
        let f = c.closure(cx, on_failed, "", 1, &query);
        return on(cx, server, "once", "error", f);
    }
    let [a, b, d, e, f] = query;
    let state = cx.new_record(&[c.0.into(), a, b, d, e, f]);
    if server.is_undefined() {
        let (errno, own) = (h.item(cx, ERRNO), h.item(cx, HANDLE));
        return answer(cx, c, BoundHandle(state), (errno, None, own));
    }
    ready(cx, c, h, worker, BoundHandle(state))
}

/// `handle.remove(worker)`: true if nobody has it any more; then it is closed.
pub(super) fn remove<'s>(cx: &mut Cx<'s>, handle: Local<'s>, worker: Local<'s>) -> JsResult<bool> {
    let h = record(cx, handle)?;
    let (id, all) = (id_of(cx, worker)?, h.item(cx, ALL));
    if !cx.collection_delete(all, ObjectClass::Map, id)? {
        return Ok(false);
    }
    let free = h.item(cx, FREE);
    if free.is_object() {
        cx.collection_delete(free, ObjectClass::Map, id)?;
    }
    if cx.collection_size(all, ObjectClass::Map)? != 0 {
        return Ok(false);
    }
    while let Some(client) = next_client(cx, h)? {
        call_m(cx, client, "close", &[])?;
    }
    let own = h.item(cx, HANDLE);
    if own.is_object() {
        call_m(cx, own, "close", &[])?;
    } else if h.item(cx, SERVER).is_object() {
        // (node: a TypeError; the server closes when it listens)
        let server = h.item(cx, SERVER);
        call_m(cx, server, "close", &[])?;
    }
    h.put(cx, HANDLE, Local::null())?;
    Ok(true)
}

// ---- shared ----------------------------------------------------------------------------------------

/// `new SharedHandle(key, address, message)`.
pub(super) fn make_shared<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    address: Local<'s>,
    message: Local<'s>,
    is_udp: bool,
) -> JsResult<Local<'s>> {
    let h = new_record(cx)?;
    let mut all = [address; 5];
    let names = ["port", "addressType", "fd", "flags"];
    for (to, name) in all.iter_mut().skip(1).zip(names) {
        *to = read(cx, message, name)?;
    }
    let k = c.object(cx, It::Keep)?;
    let made = if is_udp {
        dgram::bound_handle(cx, k, all)?
    } else {
        let module = get(cx, k, "node:net")?;
        call_m(cx, module, "_createServerHandle", &all)?
    };
    let (errno, handle) = match made.is_number() {
        true => (made, Local::null()),
        false => (Local::int32(0), made),
    };
    BoundHandle(h).put(cx, ERRNO, errno)?;
    BoundHandle(h).put(cx, HANDLE, handle)?;
    Ok(h.into())
}

// ---- round robin -----------------------------------------------------------------------------------

/// `new RoundRobinHandle(key, address, message)`.
pub(super) fn make_round_robin<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    key: Local<'s>,
    address: Local<'s>,
    message: Local<'s>,
) -> JsResult<Local<'s>> {
    /// `UV_TCP_IPV6ONLY`.
    const V6_ONLY: i32 = 1;
    let k = c.object(cx, It::Keep)?;
    let h = new_record(cx)?;
    let state = BoundHandle(h);
    for at in [FREE, QUEUE] {
        let map = new_map(cx);
        state.put(cx, at, map)?;
    }
    state.put(cx, NEXT, Local::int32(0))?;
    state.put(cx, KEY, key)?;
    let server = net::new_server(cx, k)?;
    state.put(cx, SERVER, server)?;
    let options = cx.new_object();
    let take = |cx: &mut Cx<'s>, to: Local<'s, JsObject>, name: &str| {
        let v = read(cx, message, name)?;
        cx.create_data_property_or_throw(to, name, v)
    };
    let fd = read(cx, message, "fd")?;
    let port = read(cx, message, "port")?;
    if fd.as_number().is_some_and(|fd| fd >= 0.0) {
        take(cx, options, "fd")?;
        take(cx, options, "backlog")?;
    } else if port.as_number().is_some_and(|port| port >= 0.0) {
        take(cx, options, "port")?;
        cx.create_data_property_or_throw(options, "host", address)?;
        let flags = read(cx, message, "flags")?;
        let only = Local::boolean(cx.to_int32(flags)? & V6_ONLY != 0);
        cx.create_data_property_or_throw(options, "ipv6Only", only)?;
        take(cx, options, "backlog")?;
    } else {
        cx.create_data_property_or_throw(options, "path", address)?;
        for name in ["backlog", "readableAll", "writableAll"] {
            take(cx, options, name)?;
        }
    }
    call_m(cx, server, "listen", &[options.into()])?;
    let f = c.closure(cx, on_listening, "", 0, &[h.into()]);
    on(cx, server, "once", "listening", f)?;
    Ok(h.into())
}

/// The handle leaves its server: this module gets the connections now.
fn on_listening<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let handle = state.item(cx, 1);
    let h = record(cx, handle)?;
    let server = h.item(cx, SERVER);
    let own = read(cx, server, "_handle")?;
    h.put(cx, HANDLE, own)?;
    let f = c.closure(cx, on_connection, "", 2, &[handle]);
    write(cx, own, "onconnection", f)?;
    write(cx, server, "_handle", Local::null())?;
    h.put(cx, SERVER, Local::null())?;
    Ok(Local::undefined())
}

fn on_ready<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, query) = C::bound(cx, &args)?;
    let handle = query.item(cx, super::primary::Q_HANDLE);
    let worker = query.item(cx, super::primary::Q_WORKER);
    let h = record(cx, handle)?;
    ready(cx, c, h, worker, query)?;
    Ok(Local::undefined())
}

fn on_failed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, query) = C::bound(cx, &args)?;
    let errno = read(cx, args.get(0), "errno")?;
    answer(cx, c, query, (errno, None, Local::undefined()))?;
    Ok(Local::undefined())
}

/// The server listens: the worker hears of it, and gets a connection if one waits.
fn ready<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    h: BoundHandle<'s>,
    worker: Local<'s>,
    query: BoundHandle<'s>,
) -> JsResult<()> {
    let (own, null) = (h.item(cx, HANDLE), Local::null());
    let mut sockname = None;
    // (a local socket has none)
    if own.is_object() {
        let f = read(cx, own, "getsockname")?;
        if f.is_callable() {
            let out: Local<'s> = cx.new_object().into();
            cx.call(f, own, &[out])?;
            sockname = Some(out);
        }
    }
    answer(cx, c, query, (null, sockname, null))?;
    hand_off(cx, c, h, worker)
}

fn next_client<'s>(cx: &mut Cx<'s>, h: BoundHandle<'s>) -> JsResult<Option<Local<'s>>> {
    let queue = h.item(cx, QUEUE);
    if !queue.is_object() {
        return Ok(None);
    }
    let Some((at, client)) = first_of(cx, queue)? else {
        return Ok(None);
    };
    cx.collection_delete(queue, ObjectClass::Map, at)?;
    Ok(Some(client))
}

/// `handle.onconnection(status, client)`.
fn on_connection<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    // (an `accept` that failed has no client)
    if !cx.to_boolean(args.get(0)) {
        let handle = state.item(cx, 1);
        let h = record(cx, handle)?;
        distribute(cx, c, h, args.get(1))?;
    }
    Ok(Local::undefined())
}

fn distribute<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    h: BoundHandle<'s>,
    client: Local<'s>,
) -> JsResult<()> {
    let n = h.item(cx, NEXT).as_number().unwrap_or(0.0);
    h.put(cx, NEXT, Local::number(n + 1.0))?;
    let (queue, free) = (h.item(cx, QUEUE), h.item(cx, FREE));
    cx.collection_set(queue, ObjectClass::Map, Local::number(n), client)?;
    if let Some((id, worker)) = first_of(cx, free)? {
        cx.collection_delete(free, ObjectClass::Map, id)?;
        hand_off(cx, c, h, worker)?;
    }
    Ok(())
}

/// The worker gets the next connection, or waits for one.
fn hand_off<'s>(cx: &mut Cx<'s>, c: C<'s>, h: BoundHandle<'s>, worker: Local<'s>) -> JsResult<()> {
    let (id, all) = (id_of(cx, worker)?, h.item(cx, ALL));
    // (it closes the server, or has closed it)
    if !cx.collection_has(all, ObjectClass::Map, id)? {
        return Ok(());
    }
    let Some(client) = next_client(cx, h)? else {
        let free = h.item(cx, FREE);
        return cx.collection_set(free, ObjectClass::Map, id, worker);
    };
    let process = read(cx, worker, "process")?;
    let (act, key) = (text(cx, "newconn")?, h.item(cx, KEY));
    let f = c.closure(cx, on_accepted, "", 1, &[h.0.into(), worker, client]);
    let more = [("act", act), ("key", key)];
    send(cx, c, process, None, &more, [client, f])?;
    Ok(())
}

fn on_accepted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let (handle, worker, client) = (state.item(cx, 1), state.item(cx, 2), state.item(cx, 3));
    let h = record(cx, handle)?;
    let accepted = read(cx, args.get(0), "accepted")?;
    if cx.to_boolean(accepted) {
        call_m(cx, client, "close", &[])?;
    } else {
        // (it ends: another one gets the connection)
        distribute(cx, c, h, client)?;
    }
    hand_off(cx, c, h, worker)?;
    Ok(Local::undefined())
}
