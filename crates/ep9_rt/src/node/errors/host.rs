//! The errors with an address of node's `lib/internal/errors.js` (v24.22.1), for `node:net` and `node:dns`:
//! `UVExceptionWithHostPort`, `ExceptionWithHostPort`, `DNSException`, `NodeAggregateError`, and the codes whose
//! message is made of an address. MIT (THIRD-PARTY-LICENSE, "Node.js").
//!
//! ```text
//!  listen(errno, "listen", "127.0.0.1", 80)      "listen EADDRINUSE: address already in use 127.0.0.1:80"
//!  connect(errno, "connect", "127.0.0.1", 80)    "connect ECONNREFUSED 127.0.0.1:80"
//!  lookup("ENOTFOUND", "getaddrinfo", "a.b")     "getaddrinfo ENOTFOUND a.b"
//! ```
//!
//! Each gives the error as a value: `node:net` gives most of them to a listener or a callback.

use ep9_vm::{Cx, IntrinsicId, JsArray, JsObject, JsResult, Local};

use super::super::uv;
use super::system::errno_prototype;
use super::{Code, Item, Text, class_above, kept_item, messages, new_error, read};

/// Is `v` a port that the text shows (`port && port > 0`)?
fn shows_port(cx: &Cx<'_>, v: Local<'_>) -> bool {
    v.as_number().is_some_and(|n| n > 0.0) || v.is_string() && cx.to_boolean(v)
}

/// ` address:port` or ` address`, if they are there.
fn push_place<'s>(
    cx: &mut Cx<'s>,
    text: &mut Text,
    address: Local<'s>,
    port: Local<'s>,
) -> JsResult<()> {
    if shows_port(cx, port) {
        text.push(" ");
        text.push_value(cx, address)?;
        text.push(":");
        text.push_value(cx, port)?;
    } else if cx.to_boolean(address) {
        text.push(" ");
        text.push_value(cx, address)?;
    }
    Ok(())
}

/// The error `text` with the own keys `fields`, those of node in their order.
fn build<'s>(cx: &mut Cx<'s>, text: Text, fields: &[(&str, Local<'s>)]) -> JsResult<Local<'s>> {
    let proto = errno_prototype(cx)?;
    let message = text.finish(cx)?;
    let e = cx.new_error_object(proto, Some(message));
    for (key, v) in fields {
        cx.put(e, *key, *v)?;
    }
    Ok(e.into())
}

/// `new UVExceptionWithHostPort(errno, syscall, address, port)`.
pub(crate) fn listen_error<'s>(
    cx: &mut Cx<'s>,
    errno: i32,
    syscall: &str,
    address: Local<'s>,
    port: Local<'s>,
) -> JsResult<Local<'s>> {
    let (code, own) = uv::code_and_text(errno);
    let mut text = Text::new();
    text.push_all([syscall, " ", &code, ": ", &own]);
    push_place(cx, &mut text, address, port)?;
    let fields = [
        ("code", cx.new_string(&code)?.into()),
        ("errno", Local::int32(errno)),
        ("syscall", cx.new_string(syscall)?.into()),
        ("address", address),
        ("port", port),
    ];
    let n = if cx.to_boolean(port) { 5 } else { 4 };
    build(cx, text, fields.get(..n).unwrap_or_default())
}

/// `new ExceptionWithHostPort(errno, syscall, address, port, additional)`.
pub(crate) fn connect_error<'s>(
    cx: &mut Cx<'s>,
    errno: i32,
    syscall: &str,
    address: Local<'s>,
    port: Local<'s>,
    additional: Option<&str>,
) -> JsResult<Local<'s>> {
    let (code, _) = uv::code_and_text(errno);
    let mut text = Text::new();
    text.push_all([syscall, " ", &code]);
    push_place(cx, &mut text, address, port)?;
    if let Some(more) = additional {
        text.push_all([" - Local (", more, ")"]);
    }
    let fields = [
        ("errno", Local::int32(errno)),
        ("code", cx.new_string(&code)?.into()),
        ("syscall", cx.new_string(syscall)?.into()),
        ("address", address),
        ("port", port),
    ];
    let n = if cx.to_boolean(port) { 5 } else { 4 };
    build(cx, text, fields.get(..n).unwrap_or_default())
}

/// `new DNSException(errno, syscall, hostname)`: a number of libuv.
pub(crate) fn dns_error<'s>(
    cx: &mut Cx<'s>,
    errno: i32,
    syscall: &str,
    hostname: Local<'s>,
) -> JsResult<Local<'s>> {
    let (code, _) = uv::code_and_text(errno);
    // (no name of POSIX: node has it since its first days)
    let code = match &*code {
        "EAI_NODATA" | "EAI_NONAME" => "ENOTFOUND",
        code => code,
    };
    dns_exception(cx, Local::int32(errno), code, syscall, hostname)
}

/// `new DNSException(code, syscall, hostname)`: a code of a name server, which has no number.
pub(crate) fn resolver_error<'s>(
    cx: &mut Cx<'s>,
    code: &str,
    syscall: &str,
    hostname: Local<'s>,
) -> JsResult<Local<'s>> {
    dns_exception(cx, Local::undefined(), code, syscall, hostname)
}

fn dns_exception<'s>(
    cx: &mut Cx<'s>,
    errno: Local<'s>,
    code: &str,
    syscall: &str,
    hostname: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut text = Text::new();
    text.push_all([syscall, " ", code]);
    if cx.to_boolean(hostname) {
        text.push(" ");
        text.push_value(cx, hostname)?;
    }
    let fields = [
        ("errno", errno),
        ("code", cx.new_string(code)?.into()),
        ("syscall", cx.new_string(syscall)?.into()),
        ("hostname", hostname),
    ];
    let n = if cx.to_boolean(hostname) { 4 } else { 3 };
    build(cx, text, fields.get(..n).unwrap_or_default())
}

/// `new NodeAggregateError(errors)`.
pub(crate) fn aggregate_error<'s>(
    cx: &mut Cx<'s>,
    errors: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    let proto = kept_item(cx, Item::Aggregate, |cx| {
        let above = cx.intrinsic(IntrinsicId::AggregateErrorPrototype);
        let proto = cx.new_object_with_proto(above);
        let class = cx.intrinsic(IntrinsicId::AggregateError);
        let data = cx.new_record(&[Local::undefined(), class.into()]);
        cx.define_host_members(proto, aggregate_members, data)?;
        Ok(proto)
    })?;
    let class = cx.intrinsic(IntrinsicId::AggregateError);
    let e = cx.construct(class, &[errors.into()], class)?;
    cx.set_prototype_of(e, proto)?;
    let first = cx.get_index(errors, 0)?;
    let code = if first.is_undefined_or_null() {
        Local::undefined()
    } else {
        read(cx, first, "code")?
    };
    cx.put(e, "code", code)?;
    Ok(e.into())
}

fn aggregate_members(t: &mut ep9_vm::HostTable) {
    t.file("node:internal/errors");
    t.getter("constructor", class_above);
}

/// `new ERR_INVALID_ADDRESS_FAMILY(family, host, port)`.
pub(crate) fn address_family_error<'s>(
    cx: &mut Cx<'s>,
    family: Local<'s>,
    host: Local<'s>,
    port: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut text = Text::new();
    text.push("Invalid address family: ");
    text.push_value(cx, family)?;
    text.push(" ");
    text.push_value(cx, host)?;
    text.push(":");
    text.push_value(cx, port)?;
    let e = coded(cx, Code::InvalidAddressFamily, text)?;
    cx.put(e, "host", host)?;
    cx.put(e, "port", port)?;
    Ok(e.into())
}

/// `new ERR_IP_BLOCKED(address)`.
pub(crate) fn blocked_error<'s>(cx: &mut Cx<'s>, address: Local<'s>) -> JsResult<Local<'s>> {
    let mut text = Text::new();
    text.push("IP(");
    text.push_value(cx, address)?;
    text.push(") is blocked by net.BlockList");
    Ok(coded(cx, Code::IpBlocked, text)?.into())
}

/// `new ERR_SOCKET_BAD_PORT(name, port, zero)`; `zero`: port 0 is good too.
pub(crate) fn port_error<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    port: Local<'s>,
    zero: bool,
) -> JsResult<Local<'s>> {
    let least = if zero { ">=" } else { ">" };
    let mut text = Text::new();
    text.push_all([name, " should be ", least, " 0 and < 65536. Received "]);
    messages::push_type(cx, &mut text, port)?;
    text.push(".");
    Ok(coded(cx, Code::SocketBadPort, text)?.into())
}

fn coded<'s>(cx: &mut Cx<'s>, code: Code, text: Text) -> JsResult<Local<'s, JsObject>> {
    let message = text.finish(cx)?;
    new_error(cx, code, message)
}

/// The error of `code` as a value; each `%s` of its text is the next one of `words`.
pub(crate) fn error_of<'s>(cx: &mut Cx<'s>, code: Code, words: &[&str]) -> JsResult<Local<'s>> {
    let mut text = Text::new();
    super::fill(&mut text, code, words);
    Ok(coded(cx, code, text)?.into())
}

/// `new ErrnoException(errno, syscall)` as a value.
pub(crate) fn errno_error<'s>(cx: &mut Cx<'s>, errno: i32, syscall: &str) -> JsResult<Local<'s>> {
    let t = super::throw_errno_exception(cx, errno, syscall);
    cx.catch_exception(t)
}
