//! The object `Ep9` and the request turn in JS values: which server has a request, the call of its
//! `fetch`, and what its result means.
//!
//! ```text
//!  Ep9.serve(options) ─► the options, each read once, in the order of the docs ─► listen (serve.rs)
//!     ─► servers[id] = [fetch, options]       fetch is read once; the options are its `this`
//!     ─► { port, hostname, stop }
//!
//!  dispatch     fetch(req) ─► a Response   ─► the answer
//!                          ─► a throw      ─► 500, one report on stderr
//!                          ─► a promise, or another object that is no Response ─► the caller waits
//!                          ─► a primitive  ─► 500, one report
//!  settle       the value of that promise: the answer, else 500 with one report
//! ```
//!
//! The record behind them ([`Env`]) is an Array that only Rust writes: Rust keeps no JS value (H40 rule 3).
//! It is in the private record of `keep.rs` (`Own::Serve`), so no code of a program can take it away, put
//! another one there, or run while Rust reads it. The id of a server that is gone is given again: [`forget`]
//! needs that.

use ep9_vm::{Args, Cx, HostTable, JsArray, JsObject, JsResult, Local, Throw};

use super::{ServerSettings, fail, listen, respond_to, stop_server, token_of};
use crate::keep::{self, Own};
use crate::node::shared;
use crate::state::Shared;
use crate::web::{FetchLib, Take, fetch_lib, serve_request, slots, take_response};

/// What a stack trace names for the functions.
const FILE: &str = "ep9:internal/serve";

// The defaults of both forms: Ep9.serve and the default-export rule (its port is the one of
// ep9rt --port).
const PORT: i32 = 3000;
const HOSTNAME: &str = "127.0.0.1";
const MAX_BODY: i32 = 1_048_576;
const HEADER_MS: i32 = 60_000;
const IDLE_MS: i32 = 5_000;

/// The names of `ep9_http::Method`, in its order; `Other` has its own text.
const METHODS: [&str; 8] = [
    "GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS", "PATCH", "TRACE",
];

// The items of the record.
/// The record behind the fetch classes ([`FetchLib::value`]).
const FETCH: u64 = 0;
/// An object with no prototype: `[fetch, owner]` of each server that listens, at its id.
const SERVERS: u64 = 1;
/// The server of the last request: its id, `fetch`, `owner`.
const LAST: u64 = 2;
const FIRST_METHOD: u64 = 5;
const ITEMS: usize = FIRST_METHOD as usize + METHODS.len();

/// The record.
#[derive(Clone, Copy)]
pub(super) struct Env<'s>(Local<'s, JsArray>);

impl<'s> Env<'s> {
    /// The record of the runtime: made at the first call (`Ep9` is read, or the default export serves).
    pub(super) fn of_runtime(cx: &mut Cx<'s>) -> JsResult<Env<'s>> {
        match keep::own(cx, Own::Serve)?.as_array() {
            Some(record) => Ok(Env(record)),
            None => Env::make(cx),
        }
    }

    #[inline(never)]
    fn make(cx: &mut Cx<'s>) -> JsResult<Env<'s>> {
        let mut items = [Local::undefined(); ITEMS];
        const { assert!(FETCH == 0 && SERVERS == 1) };
        items[0] = fetch_lib(cx)?.value();
        items[1] = cx.new_object_with_proto(Local::null()).into();
        for (slot, name) in items.iter_mut().skip(FIRST_METHOD as usize).zip(METHODS) {
            *slot = cx.key(name).value();
        }
        let env = Env(cx.new_record(&items));
        env.no_last(cx)?;
        keep::set_own(cx, Own::Serve, env.0)?;
        Ok(env)
    }

    /// The name of the method `i` of [`METHODS`].
    pub(super) fn method(self, cx: &mut Cx<'s>, i: usize) -> JsResult<Local<'s>> {
        let [name] = slots(cx, self.0, FIRST_METHOD + i as u64)?;
        Ok(name)
    }

    fn lib(self, cx: &mut Cx<'s>) -> JsResult<FetchLib<'s>> {
        let [lib] = slots(cx, self.0, FETCH)?;
        FetchLib::from(lib).ok_or_else(|| broken(cx))
    }

    fn servers(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        let [servers] = slots(cx, self.0, SERVERS)?;
        match servers.as_object() {
            Some(servers) => Ok(servers),
            None => Err(broken(cx)),
        }
    }

    fn set_last(self, cx: &mut Cx<'s>, last: [Local<'s>; 3]) -> JsResult<()> {
        for (i, v) in (LAST..).zip(last) {
            cx.create_data_property_index_or_throw(self.0, i, v)?;
        }
        Ok(())
    }

    /// The id of a server is given again, and a server that is gone must not be held.
    fn no_last(self, cx: &mut Cx<'s>) -> JsResult<()> {
        self.set_last(cx, [Local::int32(-1), Local::null(), Local::null()])
    }

    /// `fetch` and its `this` of the server `id`.
    fn server(self, cx: &mut Cx<'s>, id: Local<'s>) -> JsResult<[Local<'s>; 2]> {
        let [last, fetch, owner] = slots(cx, self.0, LAST)?;
        if cx.is_strictly_equal(last, id) {
            return Ok([fetch, owner]);
        }
        let servers = self.servers(cx)?;
        let key = cx.to_property_key(id)?;
        let server = cx.get(servers, key)?;
        if server.is_undefined() {
            return Err(cx.throw_type_error("ep9_rt: Ep9.serve has no such server"));
        }
        let [fetch, owner] = slots(cx, server, 0)?;
        self.set_last(cx, [id, fetch, owner])?;
        Ok([fetch, owner])
    }
}

#[cold]
fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: the record of Ep9.serve is broken")
}

// ---- the request turn -----------------------------------------------------------------------------

/// A request, checked: the id of its server, then the method, the href and the body (null or a
/// Uint8Array) of its Request.
pub(super) struct Turn<'s> {
    pub(super) server: Local<'s>,
    pub(super) method: Local<'s>,
    pub(super) url: Local<'s>,
    pub(super) body: Local<'s>,
}

/// Makes the Request of the request (`id`, `seq`) and calls `fetch` of its server. `None` when the request
/// has its answer, else the object to wait for.
pub(super) fn dispatch<'s>(
    cx: &mut Cx<'s>,
    env: Env<'s>,
    rt: &Shared,
    (id, seq): (u32, u32),
    turn: &Turn<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let [fetch, owner] = env.server(cx, turn.server)?;
    let lib = env.lib(cx)?;
    let token = token_of(id, seq);
    let req = serve_request(cx, lib, turn.method, turn.url, turn.body, token)?;
    let res = match cx.call(fetch, owner, &[req]) {
        Ok(res) => res,
        Err(t) => {
            // A termination goes on.
            let e = cx.catch_exception(t)?;
            failed(cx, rt, id, seq, "fetch threw", e)?;
            return Ok(None);
        }
    };
    if send(cx, lib, rt, id, seq, res)? {
        return Ok(None);
    }
    if res.is_object() {
        return Ok(res.as_object());
    }
    no_response(cx, rt, id, seq, res)?;
    Ok(None)
}

/// The answer `v` of the promise of `fetch`.
pub(super) fn settle<'s>(
    cx: &mut Cx<'s>,
    env: Env<'s>,
    rt: &Shared,
    id: u32,
    seq: u32,
    v: Local<'s>,
) -> JsResult<()> {
    let lib = env.lib(cx)?;
    if send(cx, lib, rt, id, seq, v)? {
        return Ok(());
    }
    no_response(cx, rt, id, seq, v)
}

/// Sends `v` if it is a Response; `false`: it is not one, and nothing changed.
fn send<'s>(
    cx: &mut Cx<'s>,
    lib: FetchLib<'s>,
    rt: &Shared,
    id: u32,
    seq: u32,
    v: Local<'s>,
) -> JsResult<bool> {
    match take_response(cx, lib, v) {
        Take::NoResponse => return Ok(false),
        Take::Taken(taken) => respond_to(cx, rt, id, seq, &taken)?,
        Take::Unusable => {
            let text = "Response body object should not be disturbed or locked";
            let t = cx.throw_type_error(text);
            let e = cx.catch_exception(t)?;
            failed(cx, rt, id, seq, "the Response cannot be sent", e)?;
        }
    }
    Ok(true)
}

/// The report `what: e` and the 500 answer.
pub(super) fn failed<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    id: u32,
    seq: u32,
    what: &str,
    e: Local<'s>,
) -> JsResult<()> {
    let text = text_of(cx, e)?;
    fail(rt, id, seq, &format!("{what}: {text}"));
    Ok(())
}

fn no_response<'s>(cx: &mut Cx<'s>, rt: &Shared, id: u32, seq: u32, v: Local<'s>) -> JsResult<()> {
    let what = match (v.is_callable(), v.is_object()) {
        (true, _) => "a value of type function".to_string(),
        (_, true) => "a value of type object".to_string(),
        _ => text_of(cx, v)?,
    };
    fail(rt, id, seq, &format!("fetch gave no Response: {what}"));
    Ok(())
}

/// The text of a thrown value: the stack of an error, else its string. Only a termination is an error.
fn text_of<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<String> {
    fn steps<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<String> {
        if let Some(o) = e.as_object()
            && let Some(stack) = cx.get(o, "stack")?.as_string()
            && cx.string_len(stack) != 0
        {
            return cx.to_rust_string(stack);
        }
        let text = match e.as_symbol() {
            Some(symbol) => cx.descriptive_string(symbol)?,
            None => cx.to_string(e)?,
        };
        cx.to_rust_string(text)
    }
    match steps(cx, e) {
        Ok(text) => Ok(text),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok("a value with no text".to_string())
        }
    }
}

// ---- Ep9.serve ------------------------------------------------------------------------------------

fn table(t: &mut HostTable) {
    t.file(FILE);
    t.method("serve", 1, serve).enumerable();
}

/// The record `{ Ep9 }` for `K.mods["ep9:serve"]`.
pub(super) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let env = Env::of_runtime(cx)?;
    let object = cx.new_object();
    cx.define_host_members(object, table, env.0)?;
    let record = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(record, "Ep9", object)?;
    Ok(record.into())
}

/// The option `name`, an integer from `min` to `max`.
fn integer<'s>(
    cx: &mut Cx<'s>,
    options: Local<'s, JsObject>,
    name: &str,
    (min, max, value): (i32, i32, i32),
) -> JsResult<i32> {
    let v = cx.get(options, name)?;
    if v.is_undefined() {
        return Ok(value);
    }
    match v.as_number() {
        Some(n) if n.fract() == 0.0 && n >= f64::from(min) && n <= f64::from(max) => Ok(n as i32),
        _ => Err(cx.throw_type_error(&format!(
            "Ep9.serve: {name} must be an integer from {min} to {max}"
        ))),
    }
}

/// `Ep9.serve(options)`: `{ port, hostname, stop }`.
fn serve<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = Env::of_runtime(cx)?;
    let Some(options) = args.get(0).as_object() else {
        return Err(cx.throw_type_error("Ep9.serve: the options must be an object"));
    };
    let fetch = cx.get(options, "fetch")?;
    if !fetch.is_callable() {
        return Err(cx.throw_type_error("Ep9.serve: fetch must be a function"));
    }
    let port = integer(cx, options, "port", (0, 65_535, PORT))?;
    let hostname = cx.get(options, "hostname")?;
    let hostname = if hostname.is_undefined() {
        cx.new_string(HOSTNAME)?
    } else {
        match hostname.as_string() {
            Some(hostname) => hostname,
            None => return Err(cx.throw_type_error("Ep9.serve: hostname must be a string")),
        }
    };
    let max_body = integer(cx, options, "maxBodyBytes", (0, 1_073_741_824, MAX_BODY))?;
    let header_ms = integer(cx, options, "headerTimeoutMs", (1, i32::MAX, HEADER_MS))?;
    let idle_ms = integer(cx, options, "idleTimeoutMs", (1, i32::MAX, IDLE_MS))?;
    let settings = ServerSettings {
        port: port as u16,
        hostname: cx.to_rust_string(hostname)?,
        max_body: max_body as u64,
        header_ms: header_ms as u64,
        idle_ms: idle_ms as u64,
    };
    let (id, port) = start(cx, env, fetch, options, settings)?;

    let server = cx.new_object();
    cx.create_data_property_or_throw(server, "port", Local::int32(i32::from(port)))?;
    cx.create_data_property_or_throw(server, "hostname", hostname)?;
    let data = cx.new_record(&[Local::number(f64::from(id)), Local::boolean(true)]);
    let stop = cx.new_builtin_closure(stop, "stop", 0, data);
    cx.create_data_property_or_throw(server, "stop", stop)?;
    Ok(server.into())
}

/// A server that listens: its id and its port.
fn start<'s>(
    cx: &mut Cx<'s>,
    env: Env<'s>,
    fetch: Local<'s>,
    owner: Local<'s, JsObject>,
    settings: ServerSettings,
) -> JsResult<(u32, u16)> {
    let (id, port) = listen(cx, settings)?;
    let servers = env.servers(cx)?;
    let server = cx.new_record(&[fetch, owner.into()]);
    cx.create_data_property_index_or_throw(servers, u64::from(id), server)?;
    env.no_last(cx)?;
    Ok((id, port))
}

/// The default-export rule (`K.serveMain`): `owner` is the default export, `fetch` its function. Gives
/// the real port.
pub(super) fn serve_default<'s>(
    cx: &mut Cx<'s>,
    fetch: Local<'s>,
    owner: Local<'s, JsObject>,
    port: u16,
) -> JsResult<u16> {
    let env = Env::of_runtime(cx)?;
    let settings = ServerSettings {
        port,
        hostname: HOSTNAME.to_string(),
        max_body: MAX_BODY as u64,
        header_ms: HEADER_MS as u64,
        idle_ms: IDLE_MS as u64,
    };
    Ok(start(cx, env, fetch, owner, settings)?.1)
}

/// `stop()` of a server (closure data: its id, and whether it still runs).
fn stop<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [id, open] = slots(cx, data, 0)?;
    if let Some(data) = data.as_array()
        && let Some(id) = id.as_number()
        && cx.to_boolean(open)
    {
        cx.create_data_property_index_or_throw(data, 1, Local::boolean(false))?;
        let rt = shared(cx)?;
        stop_server(&rt, id as u32);
    }
    Ok(Local::undefined())
}

/// Forgets the servers that are stopped and whose last connection closed: their `fetch` and their options
/// can be collected.
///
/// `Ep9.serve` gives the id of such a server to a new one. So the ids are taken here, when all that the
/// deletes need is read, and not before: no code of a program runs from the take to the last delete, and no
/// server can get one of these ids in between.
pub(super) fn forget(cx: &mut Cx<'_>) -> JsResult<()> {
    let env = Env::of_runtime(cx)?;
    let servers = env.servers(cx)?;
    let rt = shared(cx)?;
    let gone = rt.serve.http().borrow_mut().take_gone();
    for id in gone {
        cx.delete_index(servers, u64::from(id), false)?;
    }
    env.no_last(cx)
}
