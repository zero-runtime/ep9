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
// Ported for ep9 from Node.js lib/dgram.js and lib/internal/dgram.js (v24.22.1).

//! `node:dgram`: a port of `lib/dgram.js`, `lib/internal/dgram.js` and `src/udp_wrap.cc` from node v24.22.1 (MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  Socket (socket.rs, send.rs)      the JS object, a host class above EventEmitter
//!      │ [state symbol].handle
//!      ▼
//!  UDP (handle.rs)                  its id, the sends that wait, `onmessage`
//!      │ id
//!      ▼
//!  crate::net::udp                  descriptors, bytes: Rust only
//!      │ Task::Udp(id), Task::NetClosed(id)
//!      ▼
//!  deliver(), closed()              one turn for each event (turn.rs)
//! ```
//!
//! | File | What |
//! |---|---|
//! | `mod.rs` | the record of the module, its exports, small helpers |
//! | `socket.rs` | the class `Socket`: bind, connect, close, the options |
//! | `send.rs` | `socket.send` |
//! | `handle.rs` | the classes `UDP` and `SendWrap`, and the events of the reactor |
//! | `child.rs` | what `node:child_process` and `node:cluster` have of this module |
//!
//! All JS values live in one record ([`It`]), the closure data of each function here (H40 rule 4), kept as
//! `K.mods["ep9:dgram"]`. No borrow of the socket table lives across a call into JS (H40 rule 12).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

pub(super) mod child;
mod handle;
mod send;
mod socket;

use ep9_vm::{Args, Cx, HostFn, HostTable, JsArray, JsObject, JsResult, Local};

pub(crate) use handle::{active, closed, deliver};

use super::crypto::data::Data;
use super::net::{call_m, read, text};
use super::{get, shared};
use crate::keep;

/// The record of this module among the modules: no id of a module.
const RECORD: &str = "ep9:dgram";

macro_rules! items {
    ($($name:ident)*) => {
        /// The places of the record.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        enum It { $($name),* }
        const ITEMS: usize = [$(It::$name),*].len();
    };
}

items! {
    Keep Process Emitter
    // id of a socket ─► its handle
    Handles
    // symbols
    State AsyncId Owner ErrorMonitor
    // private names of a handle
    PId PSends PClose
    // classes, and the objects that new ones are copies of
    Udp UdpModel SendWrap Socket StateModel InfoModel
    // functions that are made once
    Bind6 Connect6 Send6 OnMessage OnError OnListenError OnListenSuccess AfterSend SendNt EmitNt CloseNt ConnectFailedNt
    // texts
    Ipv4 Ipv6 Loop4 Loop6
    // the warning about the old names is out
    Warned
}

impl From<It> for u64 {
    fn from(it: It) -> u64 {
        it as u64
    }
}

type D<'s> = Data<'s>;

fn keep_of<'s>(cx: &mut Cx<'s>, d: D<'s>) -> JsResult<Local<'s, JsObject>> {
    d.object(cx, It::Keep)
}

/// The function `i` of the module, made at its first use.
fn function<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    i: It,
    f: HostFn,
    name: &'static str,
    length: u32,
) -> JsResult<Local<'s>> {
    let v = d.item(cx, i);
    if !v.is_undefined() {
        return Ok(v);
    }
    let made: Local<'s> = cx.new_builtin_closure(f, name, length, d.value()).into();
    d.put(cx, i, made)?;
    Ok(made)
}

/// A new function with the record and `state`: [`bound`].
fn closure<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    f: HostFn,
    name: &'static str,
    length: u32,
    state: &[Local<'s>],
) -> Local<'s> {
    // (on the stack: the GC looks for values there, and not in a Vec)
    let mut all = [Local::undefined(); 10];
    let n = state.len().min(9);
    for (to, v) in all.iter_mut().zip([d.value()].iter().chain(state)) {
        *to = *v;
    }
    let data = cx.new_record(all.get(..=n).unwrap_or_default());
    cx.new_builtin_closure(f, name, length, data).into()
}

/// The record of a [`closure`], and its own state, whose items count from 1.
fn bound<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(D<'s>, D<'s>)> {
    let state = Data::of(cx, args)?;
    match Data::from(state.item(cx, 0_u64)) {
        Some(d) => Ok((d, state)),
        None => Err(cx.throw_type_error("ep9_rt: the state of a function is missing")),
    }
}

/// `process.nextTick(...entry)`.
fn tick<'s>(cx: &mut Cx<'s>, d: D<'s>, entry: &[Local<'s>]) -> JsResult<()> {
    let k = keep_of(cx, d)?;
    let entry = cx.new_record(entry);
    let rt = shared(cx)?;
    keep::push_tick(cx, k, entry, &rt.ticks_maybe)
}

/// `process.nextTick(() => socket.emit(event, value))`; `if_open`: not if the socket has closed until then.
fn emit_later<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    socket: Local<'s>,
    event: &str,
    value: Option<Local<'s>>,
    if_open: bool,
) -> JsResult<()> {
    let f = function(cx, d, It::EmitNt, emit_nt, "", 0)?;
    let all = [
        f,
        socket,
        cx.key(event).value(),
        Local::boolean(if_open),
        value.unwrap_or(Local::undefined()),
    ];
    let n = if value.is_some() { 5 } else { 4 };
    tick(cx, d, all.get(..n).unwrap_or_default())
}

fn emit_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let socket = args.get(0);
    if args.get(2).as_bool() == Some(true) {
        let state = state_of(cx, d, socket)?;
        let handle = field(cx, d, state, St::Handle)?;
        if !cx.to_boolean(handle) {
            return Ok(Local::undefined());
        }
    }
    let all = [args.get(1), args.get(3)];
    let n = if args.len() > 3 { 2 } else { 1 };
    call_m(cx, socket, "emit", all.get(..n).unwrap_or_default())?;
    Ok(Local::undefined())
}

// ---- the state of a socket ------------------------------------------------------------------------------------

macro_rules! state {
    ($($name:ident = $key:literal,)*) => {
        /// The fields of `socket[kStateSymbol]`, in the order of node.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        enum St { $($name),* }
        const STATE: [&str; [$(St::$name),*].len()] = [$($key),*];
        impl St {
            fn key(self) -> &'static str {
                match self { $(St::$name => $key),* }
            }
        }
    };
}

state! {
    Handle = "handle",
    Receiving = "receiving",
    BindState = "bindState",
    ConnectState = "connectState",
    Queue = "queue",
    ReuseAddr = "reuseAddr",
    ReusePort = "reusePort",
    Ipv6Only = "ipv6Only",
    RecvBufferSize = "recvBufferSize",
    SendBufferSize = "sendBufferSize",
    ReceiveBlockList = "receiveBlockList",
    SendBlockList = "sendBlockList",
}

/// The values of `bindState`.
const UNBOUND: i32 = 0;
const BINDING: i32 = 1;
const BOUND: i32 = 2;

/// The values of `connectState`.
const DISCONNECTED: i32 = 0;
const CONNECTING: i32 = 1;
const CONNECTED: i32 = 2;

/// `socket[kStateSymbol]`.
fn state_of<'s>(cx: &mut Cx<'s>, d: D<'s>, socket: Local<'s>) -> JsResult<Local<'s>> {
    let key = d.key(cx, It::State)?;
    cx.get_v(socket, key)
}

/// `state[f]`.
fn field<'s>(cx: &mut Cx<'s>, d: D<'s>, state: Local<'s>, f: St) -> JsResult<Local<'s>> {
    let like = d.object(cx, It::StateModel)?;
    match cx.field_of(state, like, f as usize) {
        Some(v) => Ok(v),
        None => read(cx, state, f.key()),
    }
}

/// `state[f] = v`.
fn set<'s>(cx: &mut Cx<'s>, state: Local<'s>, f: St, v: impl Into<Local<'s>>) -> JsResult<()> {
    cx.put(state, f.key(), v.into())
}

/// `state[f] === n`.
fn is<'s>(cx: &mut Cx<'s>, d: D<'s>, state: Local<'s>, f: St, n: i32) -> JsResult<bool> {
    Ok(field(cx, d, state, f)?.as_number() == Some(f64::from(n)))
}

// ---- the module -----------------------------------------------------------------------------------------------

/// The names that a program can import from `node:dgram`, in the order of node.
pub(super) const NAMES: &[&str] = &["_createSocketHandle", "createSocket", "Socket"];

fn exports(t: &mut HostTable) {
    t.file("node:dgram");
    t.method("_createSocketHandle", 5, socket::create_socket_handle)
        .named("deprecated")
        .enumerable()
        .constructs();
    t.method("createSocket", 2, socket::create_socket)
        .enumerable()
        .constructs();
    t.item("Socket", It::Socket as u32).enumerable();
}

/// Makes the exports of `node:dgram`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let d = make_record(cx, k)?;
    let out = cx.new_object();
    cx.define_host_members(out, exports, d.value())?;
    Ok(out.into())
}

/// Makes the record with the symbols, the private names and the classes.
fn make_record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<D<'s>> {
    let d = Data::new::<ITEMS>(cx);
    d.put(cx, It::Keep, k)?;
    for (at, name) in [(It::Process, "node:process"), (It::Emitter, "node:events")] {
        let module = get(cx, k, name)?;
        d.put(cx, at, module)?;
    }
    let handles: Local<'s, JsArray> = cx.new_array();
    d.put(cx, It::Handles, handles)?;
    for (at, name) in [
        (It::State, "state symbol"),
        (It::AsyncId, "async_id_symbol"),
        (It::Owner, "owner_symbol"),
    ] {
        let name = cx.new_string(name)?;
        let symbol = cx.new_symbol(name)?;
        d.put(cx, at, symbol)?;
    }
    let monitor = read(cx, d.item(cx, It::Emitter), "errorMonitor")?;
    d.put(cx, It::ErrorMonitor, monitor)?;
    for (at, name) in [
        (It::PId, "#id"),
        (It::PSends, "#sends"),
        (It::PClose, "#close"),
    ] {
        let name = cx.new_private_name(name);
        d.put(cx, at, name.value())?;
    }
    for (at, name) in [
        (It::Ipv4, "IPv4"),
        (It::Ipv6, "IPv6"),
        (It::Loop4, "127.0.0.1"),
        (It::Loop6, "::1"),
    ] {
        let name = text(cx, name)?;
        d.put(cx, at, name)?;
    }
    let none = Local::undefined();
    let above = cx.intrinsic(ep9_vm::IntrinsicId::ObjectPrototype);
    let mut fields = [(cx.key("handle"), none); STATE.len()];
    for (to, name) in fields.iter_mut().zip(STATE) {
        to.0 = cx.key(name);
    }
    let like = cx.new_template(above, &fields);
    d.put(cx, It::StateModel, like)?;
    handle::make_classes(cx, d)?;
    socket::make_class(cx, d)?;
    keep::mods_set(cx, k, RECORD, d.value())?;
    Ok(d)
}

/// The record of the module, if a program has loaded it.
fn loaded<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Option<D<'s>>> {
    Ok(keep::mods_get(cx, k, RECORD)?.and_then(Data::from))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::{Arc, Mutex};

    use crate::{Entry, EntryKind, Runtime, RuntimeOptions, Stdio};

    fn run_eval(code: &str) -> (u8, String) {
        let buf: Arc<Mutex<Vec<u8>>> = Arc::default();
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_string(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            ..RuntimeOptions::default()
        };
        let thread = std::thread::Builder::new().stack_size(64 << 20);
        let status = thread
            .spawn(move || {
                let mut rt = Runtime::new(opts).expect("runtime");
                rt.run_main()
            })
            .expect("thread")
            .join()
            .expect("join");
        let out = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        (status, out)
    }

    #[test]
    fn dgram_receive_does_not_hold_net_borrow_across_k_mods_getter() {
        let (status, out) = run_eval(
            r#"
            const dgram = require('node:dgram');
            const K = globalThis[Symbol.for('ep9.rt')];
            const a = dgram.createSocket('udp4');
            const b = dgram.createSocket('udp4');
            a.bind(0, '127.0.0.1', () => {
              b.bind(0, '127.0.0.1', () => {
                const origMods = K.mods;
                let inGet = false;
                let reentered = 0;
                Object.defineProperty(K, 'mods', {
                  configurable: true,
                  get() {
                    if (!inGet) {
                      inGet = true;
                      if (a.address().port > 0) reentered++;
                      inGet = false;
                    }
                    return origMods;
                  },
                });
                a.once('message', (msg) => {
                  Object.defineProperty(K, 'mods', {
                    configurable: true,
                    writable: true,
                    enumerable: true,
                    value: origMods,
                  });
                  print('UDP_OK', msg.toString(), reentered >= 2);
                  a.close();
                  b.close();
                });
                b.send(Buffer.from('hi'), a.address().port, '127.0.0.1');
              });
            });
            "#,
        );
        assert_eq!((status, out.as_str()), (0, "UDP_OK hi true\n"));
    }

    #[test]
    fn net_receive_does_not_hold_net_borrow_across_k_mods_getter() {
        let (status, out) = run_eval(
            r#"
            const net = require('node:net');
            const K = globalThis[Symbol.for('ep9.rt')];
            const srv = net.createServer((sock) => {
              const origMods = K.mods;
              let inGet = false;
              let reentered = 0;
              Object.defineProperty(K, 'mods', {
                configurable: true,
                get() {
                  if (!inGet) {
                    inGet = true;
                    if (sock.address().port > 0) reentered++;
                    inGet = false;
                  }
                  return origMods;
                },
              });
              sock.once('data', (chunk) => {
                Object.defineProperty(K, 'mods', {
                  configurable: true,
                  writable: true,
                  enumerable: true,
                  value: origMods,
                });
                print('TCP_OK', chunk.toString(), reentered >= 2);
                sock.end();
                srv.close();
              });
            });
            srv.listen(0, '127.0.0.1', () => {
              const cli = net.connect(srv.address().port, '127.0.0.1', () => {
                cli.end('hello');
              });
            });
            "#,
        );
        assert_eq!((status, out.as_str()), (0, "TCP_OK hello true\n"));
    }
}
