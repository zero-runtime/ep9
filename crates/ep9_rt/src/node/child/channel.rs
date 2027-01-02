//! The channel between a process and a child that has an `'ipc'` stream: `setupChannel`, `Control`,
//! `handleConversion` and `_forkChild` of `lib/internal/child_process.js`, and `json` of
//! `lib/internal/child_process/serialization.js` (Node.js v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  target = the ChildProcess, or `process` in the child
//!  target.send ─► target._send ─► a line of JSON, or a length and the bytes of clone/channel.rs ─► the Pipe
//!                     └ a handle: { cmd: 'NODE_HANDLE', type, msg }, and the socket itself (net/child.rs).
//!                       The next messages wait in target._handleQueue for the NODE_HANDLE_ACK of the other side
//!  bytes ─► on_bytes ─► each message ─► process.nextTick(emit, 'message' | 'internalMessage', message, handle)
//!                     └ a part of a message waits with the socket (`Net::sock_keep_text`)
//!  the end ─► on_end ─► target.disconnect()
//! ```
//!
//! All JS values of a channel are in one record ([`Ch`]), the closure data of its functions (H40 rule 4). The record
//! stands at the `Pipe` in the place of a parser of `node:http`, so bytes come here with no function of JS between.

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local, Throw};

use super::super::buffer::check::host_of;
use super::super::buffer::{self, Enc, find_byte_fwd};
use super::super::dgram::child as dgram;
use super::super::errors::{self, Code, host, validate};
use super::super::net::child::{self as net, Message, Sent};
use super::super::shared;
use super::data::{
    ChildData, Cp, FILE_INTERNAL, assign_prop, call_fn, call_method, emit_ev, get_idx, get_process,
    get_prop, get_slot, js_str, keep_of, key_d, mk_cb, mk_rec, next_tick, obj_len, on_ev, put_d,
    put_prop, set_idx, set_slot, throw_arg_type,
};
use super::process_handle::maybe_close;
use super::socket_list;
use crate::clone::channel as serial;
use crate::net::child::CameAs;

/// `UV_READABLE` of the other side is so far behind: the program should send no more.
const HIGH: usize = 65536 * 2;
/// `MAX_HANDLE_RETRANSMISSIONS`.
const MOST_TRIES: i32 = 3;

/// The record of a channel.
#[derive(Clone, Copy)]
pub(super) struct Ch<'s>(Local<'s, JsArray>);

// The places of the record.
const DATA: u64 = 0;
const TARGET: u64 = 1;
const PIPE: u64 = 2;
const CONTROL: u64 = 3;
/// `channel.sockets.send` and `channel.sockets.got`: lists of sockets by the key of their server.
const SENT: u64 = 4;
const GOT: u64 = 5;
/// The handles that came, and whose message did not.
const CAME: u64 = 6;
const ADVANCED: u64 = 7;
/// A part of a message has come.
const BUFFERING: u64 = 8;
const EMIT: u64 = 9;
/// The process on the other side (Windows: a socket is made for it).
const PID: u64 = 10;
/// `JSON.parse` and `JSON.stringify` as they were at the start.
const PARSE: u64 = 11;
const STRINGIFY: u64 = 12;

impl<'s> Ch<'s> {
    fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(Ch<'s>, ChildData<'s>)> {
        let data = cx.closure_data(args.callee());
        Ch::from(cx, data)
    }

    fn from(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<(Ch<'s>, ChildData<'s>)> {
        if let Some(record) = v.as_array()
            && let Some(d) = ChildData::from(get_slot(cx, record, DATA))
        {
            return Ok((Ch(record), d));
        }
        Err(cx.throw_type_error("ep9_rt: the record of a channel is missing"))
    }

    fn at(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        get_slot(cx, self.0, i)
    }

    fn put(self, cx: &mut Cx<'s>, i: u64, v: impl Into<Local<'s>>) -> JsResult<()> {
        set_slot(cx, self.0, i, v.into())
    }

    fn target(self, cx: &Cx<'s>) -> Local<'s> {
        self.at(cx, TARGET)
    }

    fn is(self, cx: &Cx<'s>, i: u64) -> bool {
        self.at(cx, i).as_bool() == Some(true)
    }

    fn function(
        self,
        cx: &mut Cx<'s>,
        f: ep9_vm::HostFn,
        name: &'static str,
        length: u32,
    ) -> Local<'s> {
        mk_cb(cx, f, name, length, self.0.into())
    }
}

fn truthy<'s>(cx: &mut Cx<'s>, o: Local<'s>, name: &str) -> JsResult<bool> {
    let v = get_prop(cx, o, name)?;
    Ok(cx.to_boolean(v))
}

// ---- the start --------------------------------------------------------------------------------------

/// The variables that tell a child of its channel.
pub(super) fn env_of(fd: usize, advanced: bool) -> [String; 2] {
    let mode = if advanced { "advanced" } else { "json" };
    [
        format!("{CHANNEL_FD}={fd}"),
        format!("{CHANNEL_MODE}={mode}"),
    ]
}

/// The variables of a process with a channel. `process.env` does not show them.
pub(crate) const CHANNEL_FD: &str = "NODE_CHANNEL_FD";
pub(crate) const CHANNEL_MODE: &str = "NODE_CHANNEL_SERIALIZATION_MODE";

/// `setupChannel(target, channel, serializationMode)`: the `Control`. `pid`: the process on the other side.
pub(super) fn set_up<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    target: Local<'s>,
    (pipe, pid): (Local<'s>, Local<'s>),
    advanced: bool,
) -> JsResult<Local<'s>> {
    let k = keep_of(cx, d)?;
    let control = new_control(cx, d, pipe)?;
    let (sent, got) = (
        cx.new_object_with_proto(Local::null()),
        cx.new_object_with_proto(Local::null()),
    );
    let came = cx.new_array();
    let (parse, stringify) = (json(cx, "parse", 2)?, json(cx, "stringify", 3)?);
    let record = mk_rec(
        cx,
        &[
            d.value(),
            target,
            pipe,
            control,
            sent.into(),
            got.into(),
            came.into(),
            Local::boolean(advanced),
            Local::boolean(false),
            Local::undefined(),
            pid,
            parse,
            stringify,
        ],
    );
    let ch = Ch(record);
    let emit = ch.function(cx, emit_message, "emit", 3);
    ch.put(cx, EMIT, emit)?;
    assign_prop(cx, target, "channel", control)?;
    let key = channel_handle(cx, d)?;
    cx.put(target, key, pipe)?;
    if let Some(o) = target.as_object() {
        let both = ep9_vm::PropertyDescriptor {
            value: None,
            get: Some(ch.function(cx, get_old_channel, "", 0)),
            set: Some(ch.function(cx, set_old_channel, "", 1)),
            writable: None,
            enumerable: Some(false),
            configurable: Some(true),
        };
        cx.define_property_or_throw(o, "_channel", both)?;
    }
    assign_prop(cx, target, "_handleQueue", Local::null())?;
    assign_prop(cx, target, "_pendingMessage", Local::null())?;
    net::join(cx, k, pipe, record)?;

    let f = ch.function(cx, on_internal, "", 2);
    on_ev(cx, target, "on", "internalMessage", f)?;
    let f = ch.function(cx, on_new_listener, "", 0);
    on_ev(cx, target, "on", "newListener", f)?;
    let send = ch.function(cx, send, "", 4);
    assign_prop(cx, target, "send", send)?;
    let f = ch.function(cx, send_now, "", 4);
    assign_prop(cx, target, "_send", f)?;
    assign_prop(cx, target, "connected", Local::boolean(true))?;
    let f = ch.function(cx, disconnect, "", 0);
    assign_prop(cx, target, "disconnect", f)?;
    let f = ch.function(cx, disconnect_now, "", 0);
    assign_prop(cx, target, "_disconnect", f)?;
    net::start_reads(cx, k, pipe)?;
    Ok(control)
}

/// A function of `JSON` that no program has changed.
fn json<'s>(cx: &mut Cx<'s>, name: &'static str, length: u32) -> JsResult<Local<'s>> {
    if let Some(f) = host_of(IntrinsicId::Json, name) {
        return Ok(mk_cb(cx, f, name, length, Local::undefined()));
    }
    let json = cx.intrinsic(IntrinsicId::Json);
    cx.get(json, name)
}

/// The symbol `kChannelHandle`.
fn channel_handle<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> JsResult<Local<'s, JsKey>> {
    if d.item(cx, Cp::SymChannelHandle).is_undefined() {
        let text = cx.new_string("kChannelHandle")?;
        let symbol = cx.new_symbol(text)?;
        put_d(cx, d, Cp::SymChannelHandle, symbol.into())?;
    }
    key_d(cx, d, Cp::SymChannelHandle)
}

/// `_forkChild(fd, serializationMode)`: the channel to the parent of this process.
pub(super) fn to_parent<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    fd: i32,
    advanced: bool,
) -> JsResult<()> {
    let k = keep_of(cx, d)?;
    let pipe = net::new_pipe(cx, k)?;
    let id = net::id(cx, k, pipe)?.unwrap_or(0);
    let rt = shared(cx)?;
    #[cfg(unix)]
    let opened = rt.lp.socks(|net| net.sock_open(id, fd, None));
    #[cfg(windows)]
    let opened = usize::try_from(fd)
        .ok()
        .and_then(ep9_platform::child::given)
        .ok_or_else(crate::net::sock::no_socket)
        .and_then(|end| rt.lp.socks_at(|net, _| net.sock_parent(id, end)));
    // (node too goes on without it: a program between has closed the descriptor, and the variable is left)
    drop(opened);
    rt.lp.socks(|net| net.sock_set_ref(id, false));
    drop(rt);
    let process = get_process(cx, d)?;
    let parent = Local::number(ep9_os::parent_pid() as f64);
    let control = set_up(cx, d, process, (pipe, parent), advanced)?;
    let record = mk_rec(cx, &[d.value(), control]);
    let f = mk_cb(
        cx,
        count_listener::<true>,
        "onNewListener",
        1,
        record.into(),
    );
    on_ev(cx, process, "on", "newListener", f)?;
    let f = mk_cb(
        cx,
        count_listener::<false>,
        "onRemoveListener",
        1,
        record.into(),
    );
    on_ev(cx, process, "on", "removeListener", f)
}

/// A listener of `process` for the messages keeps the channel alive, and so the process.
fn count_listener<'s, const MORE: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(record) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(d) = ChildData::from(get_slot(cx, record, 0)) else {
        return Ok(Local::undefined());
    };
    let names = ["message", "disconnect"];
    if super::data::match_ascii_table(cx, args.get(0), &names)?.is_some() {
        let control = get_slot(cx, record, 1);
        count(cx, d, control, MORE)?;
    }
    Ok(Local::undefined())
}

// ---- class Control ----------------------------------------------------------------------------------

// The private record of a `Control`: its pipe (null after the end), its users, and if a program has said `ref()` or
// `unref()`; the messages that no listener has heard.
const C_PIPE: u64 = 0;
const C_USERS: u64 = 1;
const C_SET: u64 = 2;
const C_UNHEARD: u64 = 3;

fn control_table(t: &mut HostTable) {
    t.file(FILE_INTERNAL);
    t.class("Control", 1, control_ctor);
    t.method("refCounted", 0, control_count::<true>);
    t.method("unrefCounted", 0, control_count::<false>);
    t.method("ref", 0, control_ref::<true>);
    t.method("unref", 0, control_ref::<false>);
    t.getter("fd", control_fd);
}

fn new_control<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, pipe: Local<'s>) -> JsResult<Local<'s>> {
    if d.item(cx, Cp::ControlClass).is_undefined() {
        let name = cx.new_private_name("#channel");
        put_d(cx, d, Cp::PrivControl, name.value())?;
        let parent = d.item(cx, Cp::EventEmitter).as_function();
        let class = cx.new_host_class(control_table, d.value(), parent)?;
        put_d(cx, d, Cp::ControlClass, class.into())?;
    }
    let class = d.object(cx, Cp::ControlClass)?;
    Ok(cx.construct(class, &[pipe], class)?.into())
}

fn control_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(nt) = nt.as_object() else {
        return Err(
            cx.throw_type_error("Class constructor Control cannot be invoked without 'new'")
        );
    };
    let d = ChildData::of(cx, &args)?;
    let this = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    let emitter = d.item(cx, Cp::EventEmitter);
    cx.call(emitter, this, &[])?;
    let unheard = cx.new_array();
    let none = Local::boolean(false);
    let record = mk_rec(cx, &[args.get(0), Local::int32(0), none, unheard.into()]);
    let key = key_d(cx, d, Cp::PrivControl)?;
    cx.private_define(this, key, record);
    Ok(this.into())
}

fn control_record<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    control: Local<'s>,
) -> JsResult<Local<'s, JsArray>> {
    let key = key_d(cx, d, Cp::PrivControl)?;
    match cx.private_get(control, key).and_then(|v| v.as_array()) {
        Some(record) => Ok(record),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// `ref` or `unref` of the pipe of a `Control`.
fn set_ref<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    record: Local<'s, JsArray>,
    on: bool,
) -> JsResult<()> {
    let k = keep_of(cx, d)?;
    let pipe = get_slot(cx, record, C_PIPE);
    if let Some(id) = net::id(cx, k, pipe)? {
        shared(cx)?.lp.socks(|net| net.sock_set_ref(id, on));
    }
    Ok(())
}

/// One user of the channel more or less: a listener, or a write that waits.
fn count<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, control: Local<'s>, more: bool) -> JsResult<()> {
    let record = control_record(cx, d, control)?;
    let users = get_slot(cx, record, C_USERS).as_int32().unwrap_or(0);
    let users = if more { users + 1 } else { users - 1 };
    set_slot(cx, record, C_USERS, Local::int32(users))?;
    if users == i32::from(more) && get_slot(cx, record, C_SET).as_bool() != Some(true) {
        set_ref(cx, d, record, more)?;
    }
    Ok(())
}

fn control_count<'s, const MORE: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    count(cx, d, this, MORE)?;
    Ok(Local::undefined())
}

fn control_ref<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let record = control_record(cx, d, this)?;
    set_slot(cx, record, C_SET, Local::boolean(true))?;
    set_ref(cx, d, record, ON)?;
    Ok(Local::undefined())
}

fn control_fd<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let record = control_record(cx, d, this)?;
    let pipe = get_slot(cx, record, C_PIPE);
    match pipe.is_object() {
        true => get_prop(cx, pipe, "fd"),
        false => Ok(Local::undefined()),
    }
}

// ---- target._channel --------------------------------------------------------------------------------

fn warn_old_channel<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> JsResult<()> {
    if d.item(cx, Cp::EmittedDep0129).as_bool() == Some(true) {
        return Ok(());
    }
    put_d(cx, d, Cp::EmittedDep0129, Local::boolean(true))?;
    let process = get_process(cx, d)?;
    let text = js_str(
        cx,
        "_channel is deprecated. Use ChildProcess.channel instead.",
    )?;
    let kind = js_str(cx, "DeprecationWarning")?;
    let code = js_str(cx, "DEP0129")?;
    call_method(cx, process, "emitWarning", &[text, kind, code])?;
    Ok(())
}

fn get_old_channel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ch, d) = Ch::of(cx, &args)?;
    warn_old_channel(cx, d)?;
    get_prop(cx, ch.target(cx), "channel")
}

fn set_old_channel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ch, d) = Ch::of(cx, &args)?;
    warn_old_channel(cx, d)?;
    assign_prop(cx, ch.target(cx), "channel", args.get(0))?;
    Ok(Local::undefined())
}

// ---- what comes -------------------------------------------------------------------------------------

/// Is it a message of the runtime itself (`cmd: 'NODE_..'`)? Then `Some(true)` for `NODE_HANDLE`.
fn internal<'s>(cx: &mut Cx<'s>, message: Local<'s>) -> JsResult<Option<bool>> {
    if !message.is_object() {
        return Ok(None);
    }
    let Some(cmd) = get_prop(cx, message, "cmd")?.as_string() else {
        return Ok(None);
    };
    let text = cx.to_rust_string(cmd)?;
    Ok((text.len() > 5 && text.starts_with("NODE_")).then_some(text == "NODE_HANDLE"))
}

/// Bytes came over the channel `record`.
pub(in crate::node) fn on_bytes<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    record: Local<'s, JsArray>,
    count: usize,
) -> JsResult<()> {
    let (ch, d) = Ch::from(cx, record.into())?;
    let pipe = ch.at(cx, PIPE);
    let Some(id) = net::id(cx, k, pipe)? else {
        return Ok(());
    };
    let rt = shared(cx)?;
    let (mut text, from) = rt.lp.socks(|net| net.sock_take_text(id, count));
    while let Some(came) = rt.lp.socks(|net| net.sock_got(id)) {
        let handle = match crate::net::child::kind_of(&came) {
            Some(CameAs::Sock(kind)) => {
                let id = rt.lp.socks(|net| net.sock_taken(kind, came));
                net::handle_of(cx, k, kind, id)?
            }
            Some(CameAs::Udp) => dgram::taken(cx, k, came)?,
            // (nobody gets it, and the sender hears of that)
            None => continue,
        };
        let came = ch.at(cx, CAME);
        call_method(cx, came, "push", &[handle])?;
    }
    let mut at = 0;
    let read = take_all(cx, d, ch, &text, from, &mut at);
    // (also after an error: the next message is there, and the next read must scan from 0)
    text.drain(..at.min(text.len()));
    ch.put(cx, BUFFERING, Local::boolean(!text.is_empty()))?;
    let rescan = read.is_err() && !text.is_empty();
    rt.lp.socks(|net| net.sock_keep_text(id, text, rescan));
    read
}

/// The whole messages of `text`; no end of one is before `from`. `at`: where the rest begins.
fn take_all<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    ch: Ch<'s>,
    text: &[u8],
    from: usize,
    at: &mut usize,
) -> JsResult<()> {
    if ch.is(cx, ADVANCED) {
        let k = keep_of(cx, d)?;
        while let Some((place, end)) = serial::next(text.get(*at..).unwrap_or_default()) {
            let message = text.get(*at + place.start..*at + place.end);
            *at += end;
            let message = serial::read(cx, k, message.unwrap_or_default())?;
            take_message(cx, d, ch, message)?;
        }
        return Ok(());
    }
    let parse = ch.at(cx, PARSE);
    let mut look = from;
    while let Some(n) = text.get(look..).and_then(|t| find_byte_fwd(t, b'\n')) {
        let line = text.get(*at..look + n).unwrap_or_default().to_vec();
        look += n + 1;
        *at = look;
        let line = buffer::bytes_text(cx, line, Enc::Utf8)?;
        let message = call_fn(cx, parse, Local::undefined(), &[line])?;
        take_message(cx, d, ch, message)?;
    }
    Ok(())
}

/// One whole message: `handleMessage`.
fn take_message<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    ch: Ch<'s>,
    message: Local<'s>,
) -> JsResult<()> {
    let kind = internal(cx, message)?;
    let handle = if kind == Some(true) {
        let came = ch.at(cx, CAME);
        call_method(cx, came, "shift", &[])?
    } else {
        Local::undefined()
    };
    tell(cx, d, ch, message, handle, kind.is_some())
}

/// `handleMessage(message, handle, internal)`.
fn tell<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    ch: Ch<'s>,
    message: Local<'s>,
    handle: Local<'s>,
    is_internal: bool,
) -> JsResult<()> {
    if !truthy(cx, ch.target(cx), "channel")? {
        return Ok(());
    }
    let event = if is_internal {
        "internalMessage"
    } else {
        "message"
    };
    let event = cx.key(event).value();
    let emit = ch.at(cx, EMIT);
    next_tick(cx, d, emit, &[event, message, handle])
}

/// `emit(event, message, handle)`.
fn emit_message<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ch, d) = Ch::of(cx, &args)?;
    let target = ch.target(cx);
    let (event, message, handle) = (args.get(0), args.get(1), args.get(2));
    let internal = cx.key("internalMessage").value();
    let heard = cx.is_strictly_equal(event, internal) || has_listener(cx, target)?;
    if heard {
        call_method(cx, target, "emit", &[event, message, handle])?;
        return Ok(Local::undefined());
    }
    // (the channel can have ended before this tick: then node throws here)
    let control = ch.at(cx, CONTROL);
    let record = control_record(cx, d, control)?;
    let one = cx.new_array();
    for (i, v) in (0..).zip([event, message, handle]) {
        set_idx(cx, one.into(), i, v)?;
    }
    let unheard = get_slot(cx, record, C_UNHEARD);
    call_method(cx, unheard, "push", &[one.into()])?;
    Ok(Local::undefined())
}

/// `target.listenerCount('message')` is not 0.
fn has_listener<'s>(cx: &mut Cx<'s>, target: Local<'s>) -> JsResult<bool> {
    let event = cx.key("message").value();
    let n = call_method(cx, target, "listenerCount", &[event])?;
    Ok(cx.to_boolean(n))
}

/// The first listener for messages hears those that came before it.
fn on_new_listener<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ch, d) = Ch::of(cx, &args)?;
    let f = ch.function(cx, hear, "", 0);
    next_tick(cx, d, f, &[])?;
    Ok(Local::undefined())
}

fn hear<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ch, d) = Ch::of(cx, &args)?;
    let target = ch.target(cx);
    if !truthy(cx, target, "channel")? {
        return Ok(Local::undefined());
    }
    if !has_listener(cx, target)? {
        return Ok(Local::undefined());
    }
    let control = ch.at(cx, CONTROL);
    let record = control_record(cx, d, control)?;
    let Some(unheard) = get_slot(cx, record, C_UNHEARD).as_object() else {
        return Ok(Local::undefined());
    };
    let count = obj_len(cx, unheard)?;
    if count == 0 {
        return Ok(Local::undefined());
    }
    for i in 0..count {
        let Some(one) = get_idx(cx, unheard, i)?.as_object() else {
            continue;
        };
        let mut all = [Local::undefined(); 3];
        for (i, v) in (0..).zip(&mut all) {
            *v = get_idx(cx, one, i)?;
        }
        call_method(cx, target, "emit", &all)?;
    }
    let none = cx.new_array();
    set_slot(cx, record, C_UNHEARD, none.into())?;
    Ok(Local::undefined())
}

/// Closes any received handles in `CAME` that were never claimed by a `NODE_HANDLE` message.
fn close_came<'s>(cx: &mut Cx<'s>, ch: Ch<'s>) -> JsResult<()> {
    let Some(came) = ch.at(cx, CAME).as_object() else {
        return Ok(());
    };
    let count = obj_len(cx, came)?;
    if count == 0 {
        return Ok(());
    }
    let fresh = cx.new_array();
    ch.put(cx, CAME, fresh)?;
    for i in 0..count {
        let handle = get_idx(cx, came, i)?;
        if handle.is_object() {
            call_method(cx, handle, "close", &[])?;
        }
    }
    Ok(())
}

/// The other side has gone, or the read failed.
pub(in crate::node) fn on_end<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    record: Local<'s, JsArray>,
) -> JsResult<()> {
    let (ch, d) = Ch::from(cx, record.into())?;
    let target = ch.target(cx);
    ch.put(cx, BUFFERING, Local::boolean(false))?;
    close_came(cx, ch)?;
    call_method(cx, target, "disconnect", &[])?;
    net::close(cx, k, ch.at(cx, PIPE))?;
    assign_prop(cx, target, "channel", Local::null())?;
    maybe_close(cx, d, target)
}

/// The listener for the messages of the runtime itself.
fn on_internal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ch, d) = Ch::of(cx, &args)?;
    let (message, handle) = (args.get(0), args.get(1));
    let target = ch.target(cx);
    let cmd = get_prop(cx, message, "cmd")?;
    let names = ["NODE_HANDLE", "NODE_HANDLE_ACK", "NODE_HANDLE_NACK"];
    match super::data::match_ascii_table(cx, cmd, &names)? {
        Some(0) => {}
        Some(i) => {
            on_answer(cx, d, ch, i == 1)?;
            return Ok(Local::undefined());
        }
        None => return Ok(Local::undefined()),
    }
    let answer = |cx: &mut Cx<'s>, cmd: &str| {
        let o = cx.new_object();
        let cmd = js_str(cx, cmd)?;
        put_prop(cx, o, "cmd", cmd)?;
        let all = [o.into(), Local::null(), Local::boolean(true)];
        call_method(cx, target, "_send", &all)
    };
    // (the system can lose the handle: the sender sends it again)
    if !cx.to_boolean(handle) {
        answer(cx, "NODE_HANDLE_NACK")?;
        return Ok(Local::undefined());
    }
    answer(cx, "NODE_HANDLE_ACK")?;
    came(cx, d, ch, message, handle)?;
    Ok(Local::undefined())
}

/// The other side has the handle of the last message, or did not get it.
fn on_answer<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, ch: Ch<'s>, good: bool) -> JsResult<()> {
    let target = ch.target(cx);
    if let Some(pending) = get_prop(cx, target, "_pendingMessage")?.as_array() {
        let tries = get_slot(cx, pending, Q_TRIES).as_int32().unwrap_or(0);
        if good {
            close_pending(cx, d, target)?;
        } else {
            set_slot(cx, pending, Q_TRIES, Local::int32(tries + 1))?;
            if tries == MOST_TRIES {
                close_pending(cx, d, target)?;
                let process = get_process(cx, d)?;
                let text = js_str(cx, "Handle did not reach the receiving process correctly")?;
                let kind = js_str(cx, "SentHandleNotReceivedWarning")?;
                call_method(cx, process, "emitWarning", &[text, kind])?;
            }
        }
    }
    let queue = get_prop(cx, target, "_handleQueue")?;
    let Some(queue) = queue.as_object() else {
        // (an answer that nobody waits for; node ends with an assertion here)
        return Ok(());
    };
    assign_prop(cx, target, "_handleQueue", Local::null())?;
    if let Some(pending) = get_prop(cx, target, "_pendingMessage")?.as_array() {
        send_again(cx, target, pending)?;
    }
    for i in 0..obj_len(cx, queue)? {
        if let Some(one) = get_idx(cx, queue, i)?.as_array() {
            send_again(cx, target, one)?;
        }
    }
    // A disconnect that waited for the queue.
    if !truthy(cx, target, "connected")?
        && truthy(cx, target, "channel")?
        && !truthy(cx, target, "_handleQueue")?
    {
        call_method(cx, target, "_disconnect", &[])?;
    }
    Ok(())
}

/// `closePendingHandle(target)`.
fn close_pending<'s>(cx: &mut Cx<'s>, _d: ChildData<'s>, target: Local<'s>) -> JsResult<()> {
    if let Some(pending) = get_prop(cx, target, "_pendingMessage")?.as_array() {
        let handle = get_slot(cx, pending, Q_HANDLE);
        call_method(cx, handle, "close", &[])?;
    }
    assign_prop(cx, target, "_pendingMessage", Local::null())
}

/// The handle `handle` came with `message`: what the program gets for it (`handleConversion[type].got`).
fn came<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    ch: Ch<'s>,
    message: Local<'s>,
    handle: Local<'s>,
) -> JsResult<()> {
    let k = keep_of(cx, d)?;
    let kind = get_prop(cx, message, "type")?;
    let inner = get_prop(cx, message, "msg")?;
    let names = [
        "net.Socket",
        "net.Server",
        "net.BoundSocket",
        "net.Native",
        "dgram.Native",
        "dgram.Socket",
    ];
    let shown = match super::data::match_ascii_table(cx, kind, &names)? {
        Some(0) => {
            let socket = net::socket(cx, k, handle, true, Some(true))?;
            let key = get_prop(cx, message, "key")?;
            if cx.to_boolean(key) {
                let list = list_of(cx, d, ch, false, key)?;
                socket_list::add(cx, d, list, socket)?;
            }
            socket
        }
        Some(1) => {
            let server = net::new_server(cx, k)?;
            let record = mk_rec(cx, &[ch.0.into(), inner, server]);
            let f = mk_cb(cx, server_listens, "", 0, record.into());
            call_method(cx, server, "listen", &[handle, f])?;
            return Ok(());
        }
        Some(2) => net::new_bound(cx, k, handle)?,
        Some(5) => {
            let kind = get_prop(cx, message, "dgramType")?;
            let socket = dgram::new_socket(cx, k, kind)?;
            let record = mk_rec(cx, &[ch.0.into(), inner, socket]);
            let f = mk_cb(cx, server_listens, "", 0, record.into());
            call_method(cx, socket, "bind", &[handle, f])?;
            return Ok(());
        }
        Some(_) => handle,
        None => {
            return Err(cx.throw_type_error("Cannot read properties of undefined (reading 'got')"));
        }
    };
    let is_internal = internal(cx, inner)?.is_some();
    tell(cx, d, ch, inner, shown, is_internal)
}

fn server_listens<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(record) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let (ch, d) = Ch::from(cx, get_slot(cx, record, 0))?;
    let (inner, server) = (get_slot(cx, record, 1), get_slot(cx, record, 2));
    let is_internal = internal(cx, inner)?.is_some();
    tell(cx, d, ch, inner, server, is_internal)?;
    Ok(Local::undefined())
}

/// `getSocketList(type, worker, key)`.
fn list_of<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    ch: Ch<'s>,
    sent: bool,
    key: Local<'s>,
) -> JsResult<Local<'s>> {
    let lists = ch.at(cx, if sent { SENT } else { GOT });
    let at = cx.to_property_key(key)?;
    let list = cx.get_v(lists, at)?;
    if list.is_object() {
        return Ok(list);
    }
    let target = ch.target(cx);
    let list = socket_list::new_list(cx, d, sent, target, key)?;
    cx.put(lists, at, list)?;
    Ok(list)
}

// ---- what goes --------------------------------------------------------------------------------------

// A message that waits: in `_handleQueue`, or as `_pendingMessage`.
const Q_CALLBACK: u64 = 0;
const Q_MESSAGE: u64 = 1;
const Q_HANDLE: u64 = 2;
const Q_OPTIONS: u64 = 3;
const Q_TRIES: u64 = 4;

/// `target._send(..)` for a message that waited.
fn send_again<'s>(cx: &mut Cx<'s>, target: Local<'s>, one: Local<'s, JsArray>) -> JsResult<()> {
    let all = [Q_MESSAGE, Q_HANDLE, Q_OPTIONS, Q_CALLBACK].map(|i| get_slot(cx, one, i));
    call_method(cx, target, "_send", &all)?;
    Ok(())
}

/// The options of a message that count.
#[derive(Clone, Copy, Default)]
struct How {
    swallow: bool,
    keep_open: bool,
}

impl How {
    fn of<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<How> {
        if let Some(swallow) = options.as_bool() {
            return Ok(How {
                swallow,
                keep_open: false,
            });
        }
        if !options.is_object() {
            return Ok(How::default());
        }
        Ok(How {
            swallow: truthy(cx, options, "swallowErrors")?,
            keep_open: truthy(cx, options, "keepOpen")?,
        })
    }
}

/// `target.send(message, handle, options, callback)`.
fn send<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ch, d) = Ch::of(cx, &args)?;
    let none = Local::undefined();
    let [message, mut handle, mut options, mut callback] = [0, 1, 2, 3].map(|i| args.get(i));
    if handle.is_callable() {
        (callback, handle, options) = (handle, none, none);
    } else if options.is_callable() {
        (callback, options) = (options, none);
    } else if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
    }
    if truthy(cx, this, "connected")? {
        let f = get_prop(cx, this, "_send")?;
        if cx.runs_host(f, send_now) && this.is_same_bits(&ch.target(cx)) {
            let how = How::of(cx, options)?;
            return send_steps(cx, d, ch, [message, handle, options, callback], how);
        }
        if !options.is_object() {
            options = cx.new_object().into();
            assign_prop(cx, options, "swallowErrors", Local::boolean(false))?;
        }
        return call_fn(cx, f, this, &[message, handle, options, callback]);
    }
    let e = host::error_of(cx, Code::IpcChannelClosed, &[])?;
    fail_later(cx, d, this, callback, e)?;
    Ok(Local::boolean(false))
}

/// The callback gets the error `e` in the next tick, or an `'error'` of `target` has it.
fn fail_later<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    target: Local<'s>,
    callback: Local<'s>,
    e: Local<'s>,
) -> JsResult<()> {
    if callback.is_callable() {
        return next_tick(cx, d, callback, &[e]);
    }
    let record = mk_rec(cx, &[d.value(), target, e]);
    let f = mk_cb(cx, emit_error, "", 0, record.into());
    next_tick(cx, d, f, &[])
}

fn emit_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(record) = cx.closure_data(args.callee()).as_array()
        && let Some(d) = ChildData::from(get_slot(cx, record, 0))
    {
        let (target, e) = (get_slot(cx, record, 1), get_slot(cx, record, 2));
        emit_ev(cx, d, target, "error", &[e])?;
    }
    Ok(Local::undefined())
}

/// `target._send(message, handle, options, callback)`.
fn send_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ch, d) = Ch::of(cx, &args)?;
    let all = [0, 1, 2, 3].map(|i| args.get(i));
    let how = How::of(cx, all[2])?;
    send_steps(cx, d, ch, all, how)
}

/// What a value is that a program sends: of `node:net`, or (`Err`) of `node:dgram`. `None`: it cannot go.
fn sent<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<Option<Result<Sent, dgram::Sent>>> {
    Ok(match net::sent(cx, k, v)? {
        Some(kind) => Some(Ok(kind)),
        None => dgram::sent(cx, k, v)?.map(Err),
    })
}

fn bad_handle<'s>(cx: &mut Cx<'s>) -> Throw {
    errors::throw_with(cx, Code::InvalidHandleType, &[])
}

fn send_steps<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    ch: Ch<'s>,
    [given, handle, options, callback]: [Local<'s>; 4],
    how: How,
) -> JsResult<Local<'s>> {
    let target = ch.target(cx);
    if given.is_undefined() {
        return Err(errors::missing_args(cx, &["message"]));
    }
    let good = given.is_string() || given.is_number() || given.as_bool().is_some();
    if !good && (given.is_callable() || !given.is_object() && !given.is_null()) {
        let kinds = ["string", "object", "number", "boolean"];
        return Err(throw_arg_type(cx, "message", &kinds, given));
    }
    let k = keep_of(cx, d)?;
    let (mut message, mut native, mut after) = (given, None, false);
    let queue = get_prop(cx, target, "_handleQueue")?;
    if cx.to_boolean(handle) {
        let Some(kind) = sent(cx, k, handle)? else {
            return Err(bad_handle(cx));
        };
        if let Some(queue) = queue.as_object() {
            return wait_in(cx, queue, [callback, given, handle, options]);
        }
        let wrapped = cx.new_object();
        let name = match kind {
            Ok(Sent::Socket) => "net.Socket",
            Ok(Sent::Server) => "net.Server",
            Ok(Sent::Bound) => "net.BoundSocket",
            Ok(Sent::Handle) => "net.Native",
            Err(dgram::Sent::Socket) => "dgram.Socket",
            Err(dgram::Sent::Handle) => "dgram.Native",
        };
        let (cmd, name) = (js_str(cx, "NODE_HANDLE")?, js_str(cx, name)?);
        put_prop(cx, wrapped, "cmd", cmd)?;
        put_prop(cx, wrapped, "type", name)?;
        put_prop(cx, wrapped, "msg", given)?;
        let found = match kind {
            Ok(Sent::Socket) => give_socket(cx, d, ch, wrapped, handle, how)?,
            Ok(Sent::Server) => get_prop(cx, handle, "_handle")?,
            Ok(Sent::Bound) => {
                if truthy(cx, handle, "isPipe")? {
                    return Err(bad_handle(cx));
                }
                net::take_bound(cx, k, handle)?
            }
            Err(dgram::Sent::Socket) => {
                let (kind, native) = dgram::parts_of(cx, k, handle)?;
                put_prop(cx, wrapped, "dgramType", kind)?;
                native
            }
            Ok(Sent::Handle) | Err(dgram::Sent::Handle) => handle,
        };
        // (one that was sent twice: a text with no handle)
        if cx.to_boolean(found) {
            message = wrapped.into();
            native = Some(found);
            after = matches!(kind, Ok(Sent::Socket | Sent::Bound)) && !how.keep_open;
        }
    } else if let Some(queue) = queue.as_object()
        && !is_answer(cx, message)?
    {
        // (so the messages keep their order)
        return wait_in(cx, queue, [callback, given, Local::null(), options]);
    }

    let mut bytes = if ch.is(cx, ADVANCED) {
        serial::write(cx, k, message)?
    } else {
        let f = ch.at(cx, STRINGIFY);
        let text = call_fn(cx, f, Local::undefined(), &[message])?;
        let text = cx.to_string(text)?;
        buffer::utf8_bytes(cx, text)?
    };
    if !ch.is(cx, ADVANCED) {
        bytes.push(b'\n');
    }
    let pipe = ch.at(cx, PIPE);
    let Some(id) = net::id(cx, k, pipe)? else {
        // (EBADF, as a write to a handle that is closed)
        let status = super::super::uv::number_of("EBADF");
        return failed(cx, d, target, (native, after), callback, how, status);
    };
    let rt = shared(cx)?;
    let gift = match native {
        None => Ok(None),
        Some(native) => {
            let pid = ch.at(cx, PID).as_number().unwrap_or(0.0) as u32;
            match dgram::id(cx, k, native)? {
                Some(socket) => rt.lp.socks(|net| net.udp_gift(socket, pid)).map(Some),
                None if net::sent(cx, k, native)? == Some(Sent::Handle) => {
                    let socket = net::id(cx, k, native)?.unwrap_or(0);
                    rt.lp.socks(|net| net.sock_gift(socket, pid)).map(Some)
                }
                None => Ok(None),
            }
        }
    };
    let is_given = gift.is_ok();
    let wrote = match gift {
        Ok(gift) => rt
            .lp
            .sock_write_with(id, |net, at| net.sock_give(id, bytes, gift, at)),
        Err(e) => crate::net::sock::Wrote::Failed(e),
    };
    let done = |cx: &mut Cx<'s>| {
        let record = mk_rec(cx, &[d.value(), ch.at(cx, CONTROL), callback]);
        Ok(mk_cb(cx, write_over, "", 0, record.into()))
    };
    let wrote = net::after_write(cx, k, pipe, wrote, done)?;
    let wrote = match wrote {
        // (a process that ended just now, and a handle for it: libuv says it when the write is over, and node does not
        // look at it there. So a cluster goes on when a worker ends at this moment.)
        Message::Failed(_) if native.is_some() && is_given => Message::Sent,
        Message::Failed(status) => {
            return failed(cx, d, target, (native, after), callback, how, status);
        }
        wrote => wrote,
    };
    if let Some(native) = native {
        if !truthy(cx, target, "_handleQueue")? {
            let none = cx.new_array();
            assign_prop(cx, target, "_handleQueue", none.into())?;
        }
        if after {
            // (the handle closes when the other side has it)
            let all = [callback, message, native, options, Local::int32(0)];
            let pending = mk_rec(cx, &all);
            assign_prop(cx, target, "_pendingMessage", pending.into())?;
        }
    }
    match wrote {
        Message::Waits => count(cx, d, ch.at(cx, CONTROL), true)?,
        _ if callback.is_callable() => next_tick(cx, d, callback, &[Local::null()])?,
        _ => {}
    }
    let waiting = rt.lp.socks(|net| net.sock_counts(id).2);
    Ok(Local::boolean(waiting < HIGH))
}

/// A message waits in `queue` for the answer to the last handle. True: it is the only one.
fn wait_in<'s>(
    cx: &mut Cx<'s>,
    queue: Local<'s, JsObject>,
    [callback, message, handle, options]: [Local<'s>; 4],
) -> JsResult<Local<'s>> {
    let one = mk_rec(cx, &[callback, message, handle, options]);
    let n = call_method(cx, queue.into(), "push", &[one.into()])?;
    Ok(Local::boolean(n.as_number() == Some(1.0)))
}

/// Is it the answer to a handle that came? It does not wait for the answer to one that went.
fn is_answer<'s>(cx: &mut Cx<'s>, message: Local<'s>) -> JsResult<bool> {
    if !message.is_object() {
        return Ok(false);
    }
    let cmd = get_prop(cx, message, "cmd")?;
    let names = ["NODE_HANDLE_ACK", "NODE_HANDLE_NACK"];
    Ok(super::data::match_ascii_table(cx, cmd, &names)?.is_some())
}

/// The write of a message failed.
fn failed<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    target: Local<'s>,
    (native, after): (Option<Local<'s>>, bool),
    callback: Local<'s>,
    how: How,
    status: i32,
) -> JsResult<Local<'s>> {
    if let Some(native) = native.filter(|_| after) {
        call_method(cx, native, "close", &[])?;
    }
    if !how.swallow {
        let e = host::errno_error(cx, status, "write")?;
        fail_later(cx, d, target, callback, e)?;
    }
    Ok(Local::boolean(true))
}

/// A write that waited is over.
fn write_over<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(record) = cx.closure_data(args.callee()).as_array()
        && let Some(d) = ChildData::from(get_slot(cx, record, 0))
    {
        let (control, callback) = (get_slot(cx, record, 1), get_slot(cx, record, 2));
        count(cx, d, control, false)?;
        if callback.is_callable() {
            call_fn(cx, callback, Local::undefined(), &[Local::null()])?;
        }
    }
    Ok(Local::undefined())
}

/// `handleConversion['net.Socket'].send`: the handle of `socket`, which the socket has no more.
fn give_socket<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    ch: Ch<'s>,
    message: Local<'s, JsObject>,
    socket: Local<'s>,
    how: How,
) -> JsResult<Local<'s>> {
    let handle = get_prop(cx, socket, "_handle")?;
    if !cx.to_boolean(handle) {
        return Ok(Local::undefined());
    }
    let server = get_prop(cx, socket, "server")?;
    if cx.to_boolean(server) {
        // The other process counts the connection from now on.
        let key = get_prop(cx, server, "_connectionKey")?;
        put_prop(cx, message, "key", key)?;
        let lists = ch.at(cx, SENT);
        let at = cx.to_property_key(key)?;
        let is_first = !cx.get_v(lists, at)?.is_object();
        let list = list_of(cx, d, ch, true, key)?;
        if is_first {
            call_method(cx, server, "_setupWorker", &[list])?;
        }
        if !how.keep_open {
            let count = get_prop(cx, server, "_connections")?;
            let count = cx.to_number(count)?;
            assign_prop(cx, server, "_connections", Local::number(count - 1.0))?;
        }
    }
    if !how.keep_open {
        let k = keep_of(cx, d)?;
        net::give_away(cx, k, handle)?;
        assign_prop(cx, socket, "_handle", Local::null())?;
        call_method(cx, socket, "setTimeout", &[Local::int32(0)])?;
        super::super::http::leave_socket(cx, k, socket)?;
    }
    Ok(handle)
}

// ---- the end ----------------------------------------------------------------------------------------

/// `target.disconnect()`.
fn disconnect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, d) = Ch::of(cx, &args)?;
    if !truthy(cx, this, "connected")? {
        let e = host::error_of(cx, Code::IpcDisconnected, &[])?;
        emit_ev(cx, d, this, "error", &[e])?;
        return Ok(Local::undefined());
    }
    assign_prop(cx, this, "connected", Local::boolean(false))?;
    // (else after the last message of the queue: `on_answer`)
    if !truthy(cx, this, "_handleQueue")? {
        call_method(cx, this, "_disconnect", &[])?;
    }
    Ok(Local::undefined())
}

/// `target._disconnect()`.
fn disconnect_now<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (ch, d) = Ch::of(cx, &args)?;
    assign_prop(cx, this, "channel", Local::null())?;
    let key = channel_handle(cx, d)?;
    cx.put(this, key, Local::null())?;
    if truthy(cx, this, "_pendingMessage")? {
        close_pending(cx, d, this)?;
    }
    let record = mk_rec(cx, &[ch.0.into(), Local::boolean(false)]);
    let f = mk_cb(cx, finish, "finish", 0, record.into());
    // (a message that has come in part: the end waits for the rest)
    if ch.is(cx, BUFFERING) {
        on_ev(cx, this, "once", "message", f)?;
        on_ev(cx, this, "once", "internalMessage", f)?;
        return Ok(Local::undefined());
    }
    next_tick(cx, d, f, &[])?;
    Ok(Local::undefined())
}

fn finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(record) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    if get_slot(cx, record, 1).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    set_slot(cx, record, 1, Local::boolean(true))?;
    let (ch, d) = Ch::from(cx, get_slot(cx, record, 0))?;
    let k = keep_of(cx, d)?;
    close_came(cx, ch)?;
    net::close(cx, k, ch.at(cx, PIPE))?;
    emit_ev(cx, d, ch.target(cx), "disconnect", &[])?;
    Ok(Local::undefined())
}
