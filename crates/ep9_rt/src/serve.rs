//! `Ep9.serve` (R40 W4-4): the bridge between the HTTP handler of `net/http.rs` and the fetch
//! classes. Rust keeps no JS value (H40 rule 3); the JS side is `web/lib/serve.js`.
//!
//! ```text
//!  POLL: HttpHandler ─► Task::Io(id, seq)          one complete request (net/http.rs)
//!  turn.rs  for each request of the task (at most BATCH_MAX pipelined ones)
//!    begin(id, seq)             it runs once; a late task does nothing
//!    dispatch ─► K[0](token, server, method, url, body, text)     `host_dispatch`: 1 call of JS
//!                 ─► fetch(req)
//!         a Response: its state ─► the answer is in `batch`                         (F3)
//!         an object:  a promise ─► the drain ─► settle_after_drain
//!              fulfilled  the answer now                                            (F4)
//!              pending    2 reactions; the answer goes out in their turn
//!              rejected   500, one line on stderr
//!    after_turn(id)             the next pipelined request, or read on, or close
//!  flush(id)                    1 write for all answers of the task                 (F8)
//!    then  the next request      its task: now, or when the socket took all bytes (net/http.rs)
//!          a pending promise     net/ watches the connection: a client that leaves is seen
//! ```
//!
//! - A token names a request in JS: one Number, the connection id times 2^26 plus `seq`. A
//!   token of a request that has its answer, or whose connection closed, is late: its answer is
//!   dropped. A value that is no token is a `TypeError`.
//! - No borrow of [`State`] or of [`Http`] lives across a call into JS: a handler can call
//!   `Ep9.serve` and `stop()`. The buffers leave the state while a function uses them.
//! - This module allocates nothing for a GET with a short text answer in the steady state: the
//!   slot of `net/http.rs`, the buffers here (kept up to [`KEEP`] bytes) and the `Date` text of
//!   the current second (F5). The whole path is not at 0: some POLL waits allocate 64 bytes in
//!   tokio (`tests/serve_alloc.rs` prints the count and names the site).
//! - Headers are lazy (F1): `n.requestHeaders` of `lib/fetch.js` makes the list at the first read
//!   of `req.headers`. After the answer their bytes are gone: a first read is a `TypeError`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod target;
#[cfg(test)]
mod tests;

use std::cell::{Cell, OnceCell, RefCell};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ep9_http::{
    ConnLine, FixDate, HeaderBlock, Limits, Method, PreparedResponse, Response, WriteError,
    write_head, write_head_block,
};
use ep9_vm::{
    Args, Cx, ErrorKind, FlatStr, HostFn, IntrinsicId, JsArray, JsObject, JsResult, JsStr,
    JsString, Local, PromiseState, Throw,
};

use self::target::Href;
use crate::keep::{self, ServeFn};
use crate::loop_::Task;
use crate::net::ListenOptions;
use crate::net::http::{FIELD, Http, HttpHandler, Next, ServerOptions};
use crate::node::{global_value, object_of, run_lib, shared, throw_code};
use crate::state::Shared;
use crate::web::{
    FETCH_RECORD, ListBuilder, ServeParts, define_lazy, new_uint8_array, request_state,
    serve_parts, slot, slots, take_response, utf8_of,
};

/// The key of the record of `lib/serve.js` in `K.mods` (not a module id).
pub(crate) const RECORD: &str = "ep9:serve";

/// The most pipelined requests that one task runs: then the timers and the other connections
/// get their turn.
pub(crate) const BATCH_MAX: usize = 16;

/// A task with this many answer bytes runs no more pipelined requests: they wait until the bytes
/// left.
const BATCH_BYTES: usize = 64 * 1024;

/// After an answer with this many body bytes the next request starts with a clear stack
/// ([`run_handler`]). A smaller body does not pay for the clear.
const LARGE_BODY: usize = 4 * 1024;

/// A buffer that grew past this is dropped after its use.
const KEEP: usize = 256 * 1024;

/// The element type of a `Uint8Array` (a Table 71 row).
const UINT8: u8 = 1;

/// One header line for `ep9_http::write_head`: the name, the value.
type Pair<'a> = (&'a [u8], &'a [u8]);

/// The items of a response header list that are read at once (even).
const LIST_CHUNK: usize = 32;

/// The value that `new Response("…")` gives, and the one that `@hono/node-server` sends for it
/// (RP-5, CT-NODE).
const TEXT_PLAIN: &[u8] = b"text/plain;charset=UTF-8";
const TEXT_PLAIN_NODE: &[u8] = b"text/plain; charset=UTF-8";

/// The buffers of one answer.
#[derive(Default)]
struct Scratch {
    /// Pre-validated, wire-formatted caller header lines (`HeaderBlock`).
    text: Vec<u8>,
    /// The bytes of a body that is not an ASCII string.
    body: Vec<u8>,
}

/// The answers of the connection whose task runs now.
#[derive(Default)]
struct Batch {
    conn: Option<u32>,
    out: Vec<u8>,
}

#[cfg(test)]
type FlushHook = Box<dyn FnMut(usize)>;
#[cfg(test)]
type TestHook = Box<dyn FnMut()>;

/// Guard band subtracted from the monotonic `Date` cache window so slight `CLOCK_REALTIME`
/// ahead-of-monotonic slew (e.g. NTP adjustment on virtualized hosts) cannot serve a previous
/// second's `Date` header right across a wall-clock second rollover.
const DATE_SKEW_GUARD: Duration = Duration::from_millis(5);

/// The state of the HTTP servers of a runtime: empty, with no allocation, until the first
/// `Ep9.serve`.
#[derive(Default)]
pub(crate) struct State {
    http: OnceCell<Rc<RefCell<Http>>>,
    batch: RefCell<Batch>,
    scratch: RefCell<Scratch>,
    /// One answer outside a batch.
    single: RefCell<Vec<u8>>,
    /// The URL of a request.
    url: RefCell<Href>,
    /// An answer had [`LARGE_BODY`] bytes, and no request started after it.
    large: Cell<bool>,
    /// The second of the last answer and its validated `Date` text.
    date: Cell<Option<(u64, FixDate)>>,
    /// Monotonic second window `(from, until, unix_secs)` avoiding per-request `SystemTime::now()`.
    date_window: Cell<Option<(Instant, Instant, u64)>>,
    /// A request got its answer since [`take_over`], also a late one that nobody reads.
    over: Cell<bool>,
    /// The sweep timer: its id and its period in ms.
    sweep: Cell<Option<(u32, u64)>>,
    /// The flushes with at least 1 byte (test S5).
    #[cfg(test)]
    flushes: Cell<usize>,
    /// The handler promises that got 2 reactions (test S5: none for a ready promise, F4).
    #[cfg(test)]
    reactions: Cell<usize>,
    /// The idle trims that a request put off (test S19).
    #[cfg(test)]
    held_trims: Cell<usize>,
    /// The ends of requests that the VM saw (test S5).
    #[cfg(test)]
    ended: Cell<usize>,
    /// The settings of each server that listened (test S4).
    #[cfg(test)]
    listened: RefCell<Vec<ServerOptions>>,
    /// Test hook fired after a non-empty flush completes (count = total flushes so far).
    #[cfg(test)]
    on_flush: RefCell<Option<FlushHook>>,
    /// Test hook fired right after `after_turn` advances HTTP state.
    #[cfg(test)]
    on_after_turn: RefCell<Option<TestHook>>,
    /// Test hook fired inside out-of-batch async serialization before `after_answer`.
    #[cfg(test)]
    on_async_write: RefCell<Option<TestHook>>,
}

impl State {
    fn http(&self) -> &Rc<RefCell<Http>> {
        self.http.get_or_init(Rc::default)
    }

    /// True if a request waits for its answer ([`Http::waits`]): no idle trim then.
    pub(crate) fn request_waits(&self) -> bool {
        let waits = self.http.get().is_some_and(|h| h.borrow().waits());
        #[cfg(test)]
        self.held_trims
            .set(self.held_trims.get() + usize::from(waits));
        waits
    }

    /// Whether `id` is the loop timer of [`sweep`].
    pub(crate) fn is_sweep(&self, id: u32) -> bool {
        self.sweep.get().is_some_and(|(s, _)| s == id)
    }

    /// The `Date` text of the second `now` (F5: made once for a second).
    fn date(&self, now: u64) -> FixDate {
        match self.date.get() {
            Some((at, text)) if at == now => text,
            _ => {
                let text = FixDate::from_unix_secs(now);
                self.date.set(Some((now, text)));
                text
            }
        }
    }

    /// The `Date` text at monotonic instant `now`, calling `wall` at most once per wall-clock
    /// second outside the trailing [`DATE_SKEW_GUARD`] band (and whenever `now` falls outside the
    /// anchored second window).
    fn date_at(&self, now: Instant, wall: impl FnOnce() -> Duration) -> FixDate {
        let secs = match self.date_window.get() {
            Some((from, until, secs)) if now >= from && now < until => secs,
            _ => {
                let d = wall();
                let secs = d.as_secs();
                let rem = Duration::from_nanos(
                    1_000_000_000u64.saturating_sub(u64::from(d.subsec_nanos())),
                )
                .saturating_sub(DATE_SKEW_GUARD);
                self.date_window.set(if rem.is_zero() {
                    None
                } else {
                    now.checked_add(rem).map(|until| (now, until, secs))
                });
                secs
            }
        };
        self.date(secs)
    }

    /// The `Date` text at monotonic instant `now` using [`SystemTime::now`].
    fn date_for(&self, now: Instant) -> FixDate {
        self.date_at(now, unix_duration)
    }
}

fn unix_duration() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
}

/// Empties `buf`; drops its memory if it grew past [`KEEP`] (no test reads that memory).
fn trim(buf: &mut Vec<u8>) {
    buf.clear();
    buf.shrink_to(KEEP);
}

// ---- the request turn (turn.rs) ---------------------------------------------------------------

/// Starts the request (`id`, `seq`) of a task: false if it is late, so nothing runs.
pub(crate) fn begin(rt: &Shared, id: u32, seq: u32) -> bool {
    let ready = rt.serve.http().borrow_mut().begin(id, seq);
    if ready {
        rt.serve.batch.borrow_mut().conn = Some(id);
    }
    ready
}

/// What the connection `id` does after the request that ran: `None` while that request has no
/// answer.
pub(crate) fn after_turn(rt: &Shared, id: u32) -> Option<Next> {
    let next = {
        let mut batch = rt.serve.batch.borrow_mut();
        let mut http = rt.serve.http().borrow_mut();
        http.after_answer(id, Instant::now, &mut batch.out)
    };
    #[cfg(test)]
    if let Some(cb) = rt.serve.on_after_turn.borrow_mut().as_mut() {
        cb();
    }
    next
}

/// Whether the answers of the task that runs are enough for one write.
pub(crate) fn batch_full(rt: &Shared) -> bool {
    rt.serve.batch.borrow().out.len() >= BATCH_BYTES
}

/// The end of a task: 1 write for its answers (F8), then `next`.
pub(crate) fn flush(rt: &Shared, id: u32, next: Option<Next>) {
    let mut batch = rt.serve.batch.borrow_mut();
    batch.conn = None;
    #[cfg(test)]
    let flushed_count = if !batch.out.is_empty() {
        let n = rt.serve.flushes.get() + 1;
        rt.serve.flushes.set(n);
        Some(n)
    } else {
        None
    };
    write_and_go_on(rt, id, &batch.out, next);
    trim(&mut batch.out);
    drop(batch);
    #[cfg(test)]
    if let Some(n) = flushed_count
        && let Some(cb) = rt.serve.on_flush.borrow_mut().as_mut()
    {
        cb(n);
    }
}

/// True once after the end of a request ([`State::over`], `Isolate::request_ended`).
pub(crate) fn take_over(rt: &Shared) -> bool {
    let over = rt.serve.over.replace(false);
    #[cfg(test)]
    rt.serve.ended.set(rt.serve.ended.get() + usize::from(over));
    over
}

/// Writes `bytes` to the connection `id`; then what it does `next` (`None`: its request waits for
/// the promise of the handler).
fn write_and_go_on(rt: &Shared, id: u32, bytes: &[u8], next: Option<Next>) {
    if !bytes.is_empty() {
        rt.lp.net_write(id, bytes);
    }
    let sending = rt.lp.net_sending(id);
    if sending {
        rt.serve.http().borrow_mut().sending(id);
    }
    match next {
        Some(Next::Ready(seq)) => {
            // The request is complete: it runs also when its client ended its write side.
            rt.lp.net_unwatch(id);
            // While bytes are on their way, `HttpHandler::on_sent` gives the request its task.
            if !sending {
                rt.lp.waker().post(Task::Io {
                    handle: id,
                    token: seq,
                });
            }
        }
        Some(Next::Resume) => {
            rt.lp.net_resume(id);
        }
        Some(Next::Refused) => rt.lp.net_finish(id),
        None => rt.lp.net_watch(id),
    }
}

/// Runs the handler for the request (`id`, `seq`): `None` when the request has its answer, else
/// the promise to wait for. An error other than a termination is a 500.
pub(crate) fn dispatch<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: u32,
    seq: u32,
) -> JsResult<Option<Local<'s, JsObject>>> {
    match run_handler(cx, k, rt, id, seq) {
        Ok(p) => Ok(p),
        Err(t) => {
            fail_throw(cx, rt, id, seq, t)?;
            Ok(None)
        }
    }
}

fn run_handler<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: u32,
    seq: u32,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if rt.serve.large.take() {
        // The calls of the last request left words here that name its body. A GC in this handler would
        // take them for roots, and each minor GC would move one dead body to the old space.
        cx.clear_dead_stack();
    }
    let f = keep::serve_fn(cx, k, ServeFn::Dispatch)?;
    let Some(args) = request_args(cx, rt, id, seq)? else {
        // A refused target: 400 with no body, and the connection stays (F6).
        send(rt, id, seq, &answer(400, &[], b""));
        return Ok(None);
    };
    let r = cx.call(f, Local::undefined(), &args)?;
    match r.as_object() {
        Some(o) if cx.is_promise(o) => Ok(Some(o)),
        Some(o) => {
            // A thenable, or a value that is no Response: settle decides.
            let promise = cx.intrinsic(IntrinsicId::Promise);
            Ok(cx.promise_resolve(promise, o)?.as_object())
        }
        None => {
            if rt.serve.http().borrow().asked(id, seq).is_some() {
                fail(rt, id, seq, "the request got no answer");
            }
            Ok(None)
        }
    }
}

/// The arguments of the lib's `dispatch` for the request (`id`, `seq`); `None` for a target that
/// the URL rule refuses.
fn request_args<'s>(
    cx: &mut Cx<'s>,
    rt: &Shared,
    id: u32,
    seq: u32,
) -> JsResult<Option<[Local<'s>; 6]>> {
    let mut url = rt.serve.url.take();
    // No JS runs in this borrow: it makes strings and one Uint8Array.
    let args = {
        let http = rt.serve.http().borrow();
        let Some(v) = http.view(id, seq) else {
            return Err(cx.throw_type_error("ep9: the request is closed"));
        };
        if target::url_of(v.host, v.target, &mut url).is_err() {
            None
        } else {
            let href = cx.new_string(url.as_str())?;
            // As @hono/node-server: GET and HEAD have no body.
            let body = if v.body.is_empty() || matches!(v.method, Method::Get | Method::Head) {
                Local::null()
            } else {
                new_uint8_array(cx, v.body)?.into()
            };
            let text = if v.method == Method::Other {
                cx.new_string_latin1(v.method_text)?.into()
            } else {
                Local::undefined()
            };
            Some([
                token_of(id, seq),
                Local::number(f64::from(v.server)),
                Local::int32(method_index(v.method)),
                href.into(),
                body,
                text,
            ])
        }
    };
    if url.capacity() <= KEEP {
        rt.serve.url.replace(url);
    }
    Ok(args)
}

/// The place of `m` in `METHODS` of `lib/serve.js`.
fn method_index(m: Method) -> i32 {
    match m {
        Method::Get => 0,
        Method::Head => 1,
        Method::Post => 2,
        Method::Put => 3,
        Method::Delete => 4,
        Method::Options => 5,
        Method::Patch => 6,
        Method::Trace => 7,
        Method::Other => 8,
    }
}

/// After the drain: the promise `p` of the handler of the request (`id`, `seq`).
pub(crate) fn settle_after_drain<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: u32,
    seq: u32,
    p: Local<'s, JsObject>,
) -> JsResult<()> {
    match cx.promise_state(p)? {
        PromiseState::Fulfilled => {
            let v = cx.promise_result(p)?;
            settle(cx, k, rt, id, seq, v)
        }
        PromiseState::Pending => {
            #[cfg(test)]
            rt.serve.reactions.set(rt.serve.reactions.get() + 1);
            let token = token_of(id, seq);
            let on_ok = cx.new_builtin_closure(on_fulfilled, "", 1, token);
            let on_err = cx.new_builtin_closure(on_rejected, "", 1, token);
            cx.perform_promise_then(p, on_ok, on_err, None);
            Ok(())
        }
        PromiseState::Rejected => {
            let e = cx.promise_result(p)?;
            rejected(cx, k, rt, id, seq, e)?;
            // "Handled": the rejection does not end the run.
            let none = cx.new_builtin_closure(nothing, "", 1, Local::undefined());
            cx.perform_promise_then(p, Local::undefined(), none, None);
            Ok(())
        }
    }
}

/// Sends the value `v` of the handler's promise.
fn settle<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: u32,
    seq: u32,
    v: Local<'s>,
) -> JsResult<()> {
    let r = keep::serve_fn(cx, k, ServeFn::Settle)
        .and_then(|f| cx.call(f, Local::undefined(), &[token_of(id, seq), v]));
    match r {
        Ok(_) => Ok(()),
        Err(t) => fail_throw(cx, rt, id, seq, t),
    }
}

/// The 500 of a handler whose promise rejected with `e`.
fn rejected<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    rt: &Shared,
    id: u32,
    seq: u32,
    e: Local<'s>,
) -> JsResult<()> {
    let what = cx.new_string("the promise of fetch rejected")?;
    let r = entry(cx, k, "failed")
        .and_then(|f| cx.call(f, Local::undefined(), &[token_of(id, seq), what.into(), e]));
    match r {
        Ok(_) => Ok(()),
        Err(t) => fail_throw(cx, rt, id, seq, t),
    }
}

/// The fulfill reaction of a pending handler promise (closure data: the token).
fn on_fulfilled<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let token = cx.closure_data(args.callee());
    let (id, seq) = token_arg(cx, token)?;
    let rt = shared(cx)?;
    let k = keep::of_global(cx)?;
    settle(cx, k, &rt, id, seq, args.get(0))?;
    Ok(Local::undefined())
}

/// The reject reaction of a pending handler promise (closure data: the token).
fn on_rejected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let token = cx.closure_data(args.callee());
    let (id, seq) = token_arg(cx, token)?;
    let rt = shared(cx)?;
    let k = keep::of_global(cx)?;
    rejected(cx, k, &rt, id, seq, args.get(0))?;
    Ok(Local::undefined())
}

fn nothing<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `K.mods["ep9:serve"][name]`, a function (user code can write the record: H40 rule 9). For the
/// cold functions: a request turn reads `dispatch` and `settle` with [`keep::serve_fn`].
fn entry<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, name: &str) -> JsResult<Local<'s>> {
    let record = crate::node::get(cx, k, RECORD)?;
    function_of(cx, record, RECORD, name)
}

/// `record[name]`, a function, of the internal record `key`.
fn function_of<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    key: &str,
    name: &str,
) -> JsResult<Local<'s>> {
    if let Some(o) = record.as_object() {
        let f = cx.get(o, name)?;
        if f.is_callable() {
            return Ok(f);
        }
    }
    Err(cx.throw_type_error(&format!(
        "ep9_rt: the internal record {key} has no function {name}"
    )))
}

// ---- tokens -----------------------------------------------------------------------------------

/// The token of the request (`id`, `seq`): both are below 2^26, so the Number is exact.
fn token_of(id: u32, seq: u32) -> Local<'static> {
    Local::number(f64::from(id) * f64::from(FIELD) + f64::from(seq))
}

/// The (connection id, `seq`) of a token; a `TypeError` for another value.
fn token_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<(u32, u32)> {
    let field = f64::from(FIELD);
    match v.as_number() {
        Some(t) if t.fract() == 0.0 && t >= field && t < field * field => {
            // A whole number below 2^52, so the cast is exact. Integers split it: a float `%`
            // by a power of 2 becomes a fused multiply-add (H36; fp-check).
            let t = t as u64;
            let field = u64::from(FIELD);
            Ok(((t / field) as u32, (t % field) as u32))
        }
        _ => Err(cx.throw_type_error("ep9_rt: not a request token")),
    }
}

// ---- the answer -------------------------------------------------------------------------------

/// The last lines of a head with the length 0 (`ep9_http::write_head` writes the length last).
const ZERO_LENGTH: &[u8] = b"Content-Length: 0\r\n\r\n";

/// An answer as bytes.
struct Answer<'a> {
    status: u16,
    /// With no name that `write_head` refuses.
    headers: &'a [Pair<'a>],
    /// The handler asked for `Connection: close`.
    close: bool,
    /// `None`: a null body.
    body: Option<&'a [u8]>,
    /// The `Content-Length` of the handler, if it is a number. Only the answer to HEAD with a null
    /// body has it: every other length is the one of the body.
    length: Option<u64>,
}

fn answer<'a>(status: u16, headers: &'a [Pair<'a>], body: &'a [u8]) -> Answer<'a> {
    Answer {
        status,
        headers,
        close: false,
        body: Some(body),
        length: None,
    }
}

/// Writes the answer of the request (`id`, `seq`): into the batch if the task of its connection
/// runs now, else to the socket, and the connection goes on. Nothing for a late answer. On an
/// error nothing is written and the request still waits.
#[expect(
    clippy::too_many_arguments,
    reason = "shared write path for prepared and raw answer heads"
)]
fn send_with(
    rt: &Shared,
    id: u32,
    seq: u32,
    status: u16,
    close: bool,
    body: Option<&[u8]>,
    declared_length: Option<u64>,
    write_fn: impl FnOnce(&mut Vec<u8>, u16, Option<u64>, &FixDate, ConnLine) -> Result<(), WriteError>,
) -> Result<(), WriteError> {
    let st = &rt.serve;
    let Some(asked) = st.http().borrow().asked(id, seq) else {
        return Ok(());
    };
    let close = close || !asked.keep_alive;
    let body_bytes = body.unwrap_or_default();
    let no_length = status < 200 || status == 204 || (status == 304 && body_bytes.is_empty());
    // The answer to HEAD must not name a length that the answer to GET does not have (RFC 9110
    // 8.6), and the server cannot know that one from a null body.
    let bare_head = asked.head_only && body.is_none() && !no_length;
    let length = if bare_head {
        declared_length.unwrap_or(0)
    } else {
        body_bytes.len() as u64
    };
    let conn_line = if close {
        ConnLine::Close
    } else {
        ConnLine::Default
    };
    let length_opt = (!no_length).then_some(length);
    let mut batch = st.batch.borrow_mut();
    let in_batch = batch.conn == Some(id);
    let now = Instant::now();
    let date = st.date_for(now);
    let write = |out: &mut Vec<u8>| -> Result<(), WriteError> {
        write_fn(out, status, length_opt, &date, conn_line)?;
        if bare_head && declared_length.is_none() && out.ends_with(ZERO_LENGTH) {
            // `write_head` has no form for "no length" on a connection that stays open.
            out.truncate(out.len() - ZERO_LENGTH.len());
            out.extend_from_slice(b"\r\n");
        }
        if !asked.head_only {
            out.extend_from_slice(body_bytes);
        }
        st.http().borrow_mut().answered(id, close);
        Ok(())
    };
    if in_batch {
        return write(&mut batch.out);
    }
    drop(batch);
    let mut out: Vec<u8> = st.single.take();
    let res = write(&mut out);
    #[cfg(test)]
    if res.is_ok()
        && let Some(cb) = st.on_async_write.borrow_mut().as_mut()
    {
        cb();
    }
    if res.is_ok() {
        let next = st
            .http()
            .borrow_mut()
            .after_answer(id, Instant::now, &mut out);
        write_and_go_on(rt, id, &out, next);
    }
    trim(&mut out);
    st.single.replace(out);
    res
}

/// [`send_with`] for a cold internal answer (`400` / `500`) using [`write_head`].
fn try_send(rt: &Shared, id: u32, seq: u32, a: &Answer<'_>) -> Result<(), WriteError> {
    send_with(
        rt,
        id,
        seq,
        a.status,
        a.close,
        a.body,
        a.length,
        |out, status, length, date, connection| {
            let head = Response {
                status,
                headers: a.headers,
                length,
                date: date.as_bytes(),
                connection,
            };
            write_head(out, &head)
        },
    )
}

/// [`try_send`] for an answer of this file: `write_head` takes it.
fn send(rt: &Shared, id: u32, seq: u32, a: &Answer<'_>) {
    let sent = try_send(rt, id, seq, a);
    debug_assert!(sent.is_ok(), "{sent:?}");
}

/// `text` as one report on stderr, and the 500 answer of the request (`id`, `seq`). A late one (its
/// client left) has the report only: nothing else tells of the error.
fn fail(rt: &Shared, id: u32, seq: u32, text: &str) {
    rt.out.error_line(&format!("ep9rt: Ep9.serve: {text}"));
    rt.serve.over.set(true);
    if rt.serve.http().borrow().asked(id, seq).is_none() {
        return;
    }
    let headers: [Pair<'_>; 1] = [(b"content-type", TEXT_PLAIN_NODE)];
    send(
        rt,
        id,
        seq,
        &answer(500, &headers, b"Internal Server Error"),
    );
}

/// [`fail`] with the text of the throw `t`; a termination goes on.
fn fail_throw(cx: &mut Cx<'_>, rt: &Shared, id: u32, seq: u32, t: Throw) -> JsResult<()> {
    let e = cx.catch_exception(t)?;
    let text = match cx.to_rust_string(e) {
        Ok(s) => s,
        Err(t) => {
            cx.catch_exception(t)?;
            "an error with no text".to_string()
        }
    };
    fail(rt, id, seq, &text);
    Ok(())
}

/// `n.fail(token, text)`.
fn host_fail<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (id, seq) = token_arg(cx, args.get(0))?;
    let rt = shared(cx)?;
    let text = cx.to_rust_string(args.get(1))?;
    fail(&rt, id, seq, &text);
    Ok(Local::undefined())
}

/// A body of `n.respond`, with no borrow of the VM.
enum Body<'s> {
    Null,
    Text(Local<'s, FlatStr>),
    /// Its bytes are in [`Scratch::body`].
    Bytes,
}

/// `n.respond(token, status, body, list, length)`: `body` is null, a string or a Uint8Array;
/// `list` is `[name, value, …]` with the names in lower case, and `length` is its length (JS code
/// reads it for less than a `get` by name here).
fn host_respond<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let len = list_length(args.get(4));
    respond_to(
        cx,
        args.get(0),
        args.get(1),
        args.get(2),
        (args.get(3), len),
        false,
    )?;
    Ok(Local::undefined())
}

/// The answer of the request `token`; nothing when that request waits for no answer. `list` is the
/// header list with its length; `text_only`: it is the one line `content-type` of a string body.
fn respond_to<'s>(
    cx: &mut Cx<'s>,
    token: Local<'s>,
    status: Local<'s>,
    body: Local<'s>,
    list: (Local<'s>, Option<u64>),
    text_only: bool,
) -> JsResult<()> {
    let (id, seq) = token_arg(cx, token)?;
    let rt = shared(cx)?;
    // Also a late answer (the client left) ends the work for the request.
    rt.serve.over.set(true);
    if rt.serve.http().borrow().asked(id, seq).is_none() {
        return Ok(());
    }
    let status = match status.as_number() {
        Some(n) if n.fract() == 0.0 && (200.0..=999.0).contains(&n) => n as u16,
        _ => return Err(cx.throw_type_error("ep9_rt: not an HTTP status")),
    };
    let mut sc = rt.serve.scratch.take();
    sc.text.clear();
    sc.body.clear();
    let is_string_body = body.as_string().is_some();
    let sent = {
        let mut headers = HeaderBlock::new(&mut sc.text);
        let parsed = if text_only && is_string_body {
            headers.push_content_type_text_plain_utf8();
            ParsedHeaders::default()
        } else {
            read_lines(cx, list, is_string_body, &mut headers)?
        };
        let body = read_body(cx, body, &mut sc.body)?;
        // Plain Rust from here to the end of the borrow of `cx`.
        respond(
            cx,
            &rt,
            id,
            seq,
            status,
            &headers,
            parsed,
            &mut sc.body,
            &body,
        )
    };
    trim(&mut sc.text);
    trim(&mut sc.body);
    rt.serve.scratch.replace(sc);
    match sent {
        Ok(()) => {}
        Err(e) => fail(
            &rt,
            id,
            seq,
            &format!("the answer cannot be written: {e:?}"),
        ),
    }
    Ok(())
}

/// Writes the answer of `n.respond` from the pre-validated header block and body (RP-1 to RP-5).
#[expect(
    clippy::too_many_arguments,
    reason = "borrows pre-validated header block, parsed metadata, and body without re-borrowing State"
)]
fn respond(
    cx: &Cx<'_>,
    rt: &Shared,
    id: u32,
    seq: u32,
    status: u16,
    headers: &HeaderBlock<'_>,
    parsed: ParsedHeaders,
    buf: &mut Vec<u8>,
    body: &Body<'_>,
) -> Result<(), WriteError> {
    if let Some(e) = parsed.error {
        return Err(e);
    }
    let bytes = match body {
        Body::Null => None,
        Body::Text(flat) => Some(utf8_of(cx.json_units(*flat), buf).0),
        Body::Bytes => Some(buf.as_slice()),
    };
    if bytes.is_some_and(|b| b.len() >= LARGE_BODY) {
        rt.serve.large.set(true);
    }
    send_with(
        rt,
        id,
        seq,
        status,
        parsed.close,
        bytes,
        parsed.length,
        |out, status, length, date, connection| {
            let head = PreparedResponse {
                status,
                length,
                date,
                connection,
            };
            write_head_block(out, &head, headers)
        },
    )
}

/// A `Content-Length` value: digits only.
fn number(value: &[u8]) -> Option<u64> {
    let digits = value.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(value)
        .ok()
        .filter(|_| digits)?
        .parse()
        .ok()
}

/// Result of single-pass header reading, filtering, and HTTP validation in [`read_lines`].
#[derive(Default)]
struct ParsedHeaders {
    close: bool,
    length: Option<u64>,
    error: Option<WriteError>,
}

/// Reads and validates the header list `[name, value, …]`, given with its length, directly into
/// `headers` in one pass.
fn read_lines<'s>(
    cx: &mut Cx<'s>,
    (list, len): (Local<'s>, Option<u64>),
    is_string_body: bool,
    headers: &mut HeaderBlock<'_>,
) -> JsResult<ParsedHeaders> {
    let (Some(a), Some(len)) = (list.as_array(), len) else {
        return Err(cx.throw_type_error("ep9_rt: not a header list"));
    };
    let mut out = ParsedHeaders::default();
    if len < 2 {
        return Ok(out);
    }
    let mut items = [Local::undefined(); LIST_CHUNK];
    let mut i = 0;
    while i + 1 < len {
        let want = usize::try_from(len - i).map_or(LIST_CHUNK, |rest| rest.min(LIST_CHUNK));
        let run = items.get_mut(..want).unwrap_or_default();
        let count = cx.dense_items(a, i, run);
        for &[name, value] in run.get(..count).unwrap_or_default().as_chunks::<2>().0 {
            push_header_pair(cx, name, value, is_string_body, headers, &mut out)?;
            i += 2;
        }
        if count < 2 {
            // A hole, or the end of the array: an item that is no string is a TypeError.
            let name = cx.get_index(a, i)?;
            let value = cx.get_index(a, i + 1)?;
            push_header_pair(cx, name, value, is_string_body, headers, &mut out)?;
            i += 2;
        }
    }
    Ok(out)
}

/// An array length (a whole number below 2^32), or `None`. A length past the end of the list is
/// seen at its first item that is no string.
fn list_length(v: Local<'_>) -> Option<u64> {
    let n = v.as_number()?;
    (n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&n)).then_some(n as u64)
}

/// Flattens `v` and checks that it is a string with all code units <= 0xFF.
fn flatten_latin1<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, FlatStr>> {
    let Some(s) = v.as_string() else {
        return Err(cx.throw_type_error("ep9_rt: a header line needs strings"));
    };
    let flat = cx.flatten(s)?;
    if let JsStr::Utf16(u) = cx.json_units(flat)
        && u.iter().any(|&c| c > 0xFF)
    {
        return Err(cx.throw_type_error("ep9_rt: a header line has a unit above 0xFF"));
    }
    Ok(flat)
}

/// Copies a Latin-1 UTF-16 slice (every unit already verified <= 0xFF) into `stack` or `heap`.
fn utf16_to_latin1<'a>(units: &[u16], stack: &'a mut [u8; 256], heap: &'a mut Vec<u8>) -> &'a [u8] {
    if let Some(dst) = stack.get_mut(..units.len()) {
        for (d, &u) in dst.iter_mut().zip(units) {
            *d = u as u8;
        }
        dst
    } else {
        heap.clear();
        heap.reserve(units.len());
        for &u in units {
            heap.push(u as u8);
        }
        heap.as_slice()
    }
}

/// Applies the server-owned header rules and pushes a validated header line into `headers`.
fn apply_header_pair(
    name: &[u8],
    value: &[u8],
    is_string_body: bool,
    headers: &mut HeaderBlock<'_>,
    out: &mut ParsedHeaders,
) {
    match name {
        // The server owns these lines.
        b"content-length" => {
            out.length = number(value);
            return;
        }
        b"transfer-encoding" | b"date" | b"keep-alive" => return,
        b"connection" => {
            out.close |= value
                .split(|&b| b == b',')
                .any(|t| t.trim_ascii().eq_ignore_ascii_case(b"close"));
            return;
        }
        b"content-type" if is_string_body && value == TEXT_PLAIN => {
            headers.push_content_type_text_plain_utf8();
            return;
        }
        _ => {}
    }
    if let Err(e) = headers.push(name, value) {
        out.error = Some(e);
    }
}

/// Flattens one `(name, value)` header pair and validates/writes it directly into `headers`.
fn push_header_pair<'s>(
    cx: &mut Cx<'s>,
    name_val: Local<'s>,
    value_val: Local<'s>,
    is_string_body: bool,
    headers: &mut HeaderBlock<'_>,
    out: &mut ParsedHeaders,
) -> JsResult<()> {
    let nflat = flatten_latin1(cx, name_val)?;
    let vflat = flatten_latin1(cx, value_val)?;
    if out.error.is_some() {
        return Ok(());
    }
    match (cx.json_units(nflat), cx.json_units(vflat)) {
        (JsStr::Latin1(name), JsStr::Latin1(value)) => {
            apply_header_pair(name, value, is_string_body, headers, out);
        }
        (nunits, vunits) => {
            let mut nstack = [0u8; 256];
            let mut nheap: Vec<u8> = Vec::new();
            let name = match nunits {
                JsStr::Latin1(b) => b,
                JsStr::Utf16(u) => utf16_to_latin1(u, &mut nstack, &mut nheap),
            };
            let mut vstack = [0u8; 256];
            let mut vheap: Vec<u8> = Vec::new();
            let value = match vunits {
                JsStr::Latin1(b) => b,
                JsStr::Utf16(u) => utf16_to_latin1(u, &mut vstack, &mut vheap),
            };
            apply_header_pair(name, value, is_string_body, headers, out);
        }
    }
    Ok(())
}

/// The body argument of `n.respond`; the bytes of a Uint8Array go to `buf`.
fn read_body<'s>(cx: &mut Cx<'s>, v: Local<'s>, buf: &mut Vec<u8>) -> JsResult<Body<'s>> {
    if v.is_null() {
        return Ok(Body::Null);
    }
    if let Some(s) = v.as_string() {
        return Ok(Body::Text(cx.flatten(s)?));
    }
    if cx.typed_array_element(v) != Some(UINT8) {
        return Err(cx.throw_type_error("ep9_rt: not a body"));
    }
    let len = cx.typed_array_length(v)?.unwrap_or(0);
    let from = cx.typed_array_byte_offset(v)?;
    let buffer = cx.typed_array_buffer(v)?;
    cx.read_buffer_bytes(buffer, from, len, buf)?;
    Ok(Body::Bytes)
}

// ---- the request turn in JS -------------------------------------------------------------------

/// The Array in the closure data of [`host_dispatch`] and [`host_settle`]: what each request reads,
/// then the functions of `lib/serve.js` (its head has them).
const BRIDGE_LAST: u64 = 0;
const BRIDGE_SERVER_OF: u64 = 5;
const BRIDGE_THREW: u64 = 6;
const BRIDGE_FINISH: u64 = 7;
const BRIDGE_SETTLED: u64 = 8;

/// The first items of that Array.
struct Bridge<'s> {
    env: Local<'s, JsArray>,
    /// `last` and `METHODS` of the lib.
    last: Local<'s>,
    methods: Local<'s>,
    classes: ServeParts<'s>,
}

impl<'s> Bridge<'s> {
    fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Bridge<'s>> {
        let env = cx.closure_data(args.callee()).as_array();
        if let Some(env) = env {
            let [last, methods, request, response, text_list] = slots(cx, env, BRIDGE_LAST)?;
            if let Some(request) = request.as_object() {
                let classes = ServeParts {
                    request,
                    response,
                    text_list,
                };
                return Ok(Bridge {
                    env,
                    last,
                    methods,
                    classes,
                });
            }
        }
        Err(cx.throw_type_error("ep9_rt: broken fetch classes"))
    }

    /// Calls the function `f` of the lib.
    fn call(&self, cx: &mut Cx<'s>, f: u64, args: &[Local<'s>]) -> JsResult<Local<'s>> {
        let f = slot(cx, self.env, f)?;
        cx.call(f, Local::undefined(), args)
    }

    /// Sends `v` as the answer of the request `token` if it is a Response that can be sent. False:
    /// it is not, and nothing changed.
    fn send(&self, cx: &mut Cx<'s>, token: Local<'s>, v: Local<'s>) -> JsResult<bool> {
        let Some(name) = self.classes.response.as_symbol() else {
            return Ok(false);
        };
        let Some(state) = cx.private_get(v, name.into()).and_then(|s| s.as_array()) else {
            return Ok(false);
        };
        let Some(taken) = take_response(cx, state)? else {
            return Ok(false);
        };
        let len = cx.array_length(taken.list);
        let text_only = taken.list.is_same_bits(&self.classes.text_list);
        respond_to(
            cx,
            token,
            taken.status,
            taken.src,
            (taken.list, len),
            text_only,
        )?;
        Ok(true)
    }
}

/// `n.bridge(parts)` (closure data: `serveRequest` of the record of `lib/fetch.js`): `{ dispatch,
/// settle }`.
fn host_bridge<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let serve_request = cx.closure_data(args.callee());
    let Some(classes) = serve_parts(cx, serve_request) else {
        return Err(cx.throw_type_error(&format!(
            "ep9_rt: the internal record {FETCH_RECORD} is broken"
        )));
    };
    let [last, methods, server_of, threw, finish, settled] = slots(cx, args.get(0), 0)?;
    let env = cx.new_record(&[
        last,
        methods,
        classes.request.into(),
        classes.response,
        classes.text_list,
        server_of,
        threw,
        finish,
        settled,
    ]);
    let table: [(&str, u32, HostFn); 2] =
        [("dispatch", 6, host_dispatch), ("settle", 2, host_settle)];
    Ok(object_of(cx, &table, env.into())?.into())
}

/// `dispatch(token, id, method, url, body, text)`: makes the Request and calls `fetch` of the server
/// `id`. The result is undefined when the request has its answer, else an object to wait for.
fn host_dispatch<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = Bridge::of(cx, &args)?;
    let (token, id, method) = (args.get(0), args.get(1), args.get(2));
    let mut last: [Local<'s>; 3] = slots(cx, env.last, 0)?;
    if !cx.is_strictly_equal(id, last[0]) {
        env.call(cx, BRIDGE_SERVER_OF, &[id])?;
        last = slots(cx, env.last, 0)?;
    }
    let [_, fetch, owner] = last;
    if !fetch.is_callable() {
        return Err(cx.throw_type_error("ep9_rt: Ep9.serve has no such server"));
    }
    // `Method::Other` has its text.
    let method = match method.as_int32().and_then(|m| u64::try_from(m).ok()) {
        Some(m) if m < 8 => {
            let [name] = slots(cx, env.methods, m)?;
            name
        }
        _ => args.get(5),
    };
    let state = request_state(cx, method, args.get(3), args.get(4), token);
    let Some(req) = cx.new_object_like(env.classes.request, state) else {
        return Err(cx.throw_type_error("ep9_rt: broken fetch classes"));
    };
    let res = match cx.call(fetch, owner, &[req.into()]) {
        Ok(res) => res,
        Err(t) => {
            // A termination goes on.
            let e = cx.catch_exception(t)?;
            env.call(cx, BRIDGE_THREW, &[token, e])?;
            return Ok(Local::undefined());
        }
    };
    if env.send(cx, token, res)? {
        return Ok(Local::undefined());
    }
    if cx.is_promise(res) {
        return Ok(res);
    }
    env.call(cx, BRIDGE_FINISH, &[token, res])
}

/// `settle(token, v)`: the answer `v` of the promise of `fetch`.
fn host_settle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env = Bridge::of(cx, &args)?;
    let (token, v) = (args.get(0), args.get(1));
    if !env.send(cx, token, v)? {
        env.call(cx, BRIDGE_SETTLED, &[token, v])?;
    }
    Ok(Local::undefined())
}

// ---- the request headers (lib/fetch.js) -------------------------------------------------------

/// A new string from the Latin-1 `name`, its ASCII letters in lower case.
fn lower_string<'s>(cx: &mut Cx<'s>, name: &[u8]) -> JsResult<Local<'s, JsString>> {
    let mut few = [0u8; 32];
    match few.get_mut(..name.len()) {
        Some(lower) => {
            lower.copy_from_slice(name);
            lower.make_ascii_lowercase();
            cx.new_string_latin1(lower)
        }
        None => cx.new_string_latin1(&name.to_ascii_lowercase()),
    }
}

/// `n.requestHeaders(rid)` of `lib/fetch.js`: a new array `[name, value, …]` of the request
/// `rid`, the names in lower case, in the order of the head. A `TypeError` once the request has
/// its answer, or its connection closed.
pub(crate) fn host_request_headers<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(request_headers(cx, args.get(0))?.into())
}

/// [`host_request_headers`] of the token `rid`.
pub(crate) fn request_headers<'s>(cx: &mut Cx<'s>, rid: Local<'s>) -> JsResult<Local<'s, JsArray>> {
    let (id, seq) = token_arg(cx, rid)?;
    let rt = shared(cx)?;
    let mut list = ListBuilder::new();
    // No JS runs in this borrow: it makes strings and array elements.
    let http = rt.serve.http().borrow();
    let mut i = 0;
    loop {
        let line = match http.header(id, seq, i) {
            Ok(line) => line,
            Err(_) => return Err(cx.throw_type_error("ep9: the request is closed")),
        };
        let Some((name, value)) = line else {
            break;
        };
        let pair = [
            lower_string(cx, name)?.into(),
            cx.new_string_latin1(value)?.into(),
        ];
        list.extend(cx, &pair)?;
        i += 1;
    }
    list.finish(cx)
}

// ---- Ep9.serve --------------------------------------------------------------------------------

/// Defines the lazy global `Ep9` (the bootstrap): no lib runs, no socket and no timer is made.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    define_lazy(cx, k, "Ep9", global_ep9)
}

fn global_ep9<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "Ep9", RECORD)
}

/// The bootstrap of a runtime with the default-export rule (`RuntimeOptions::port`): `K.serveMain`,
/// which the entry wrapper calls with the namespace of the entry (`module::wrap_source`).
pub(crate) fn install_main<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, port: u16) -> JsResult<()> {
    let f = cx.new_builtin_closure(serve_main, "", 1, Local::int32(i32::from(port)));
    keep::set_serve_main(cx, k, f)
}

/// `K.serveMain(ns)` (closure data: the port): serves the default export if it is an object or a
/// function with a `fetch` function, and prints where. Any other module is a plain run.
fn serve_main<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let port = cx.closure_data(args.callee());
    let Some(ns) = args.get(0).as_object() else {
        return Err(cx.throw_type_error("ep9_rt: K.serveMain needs a module namespace"));
    };
    let app = cx.get(ns, "default")?;
    let Some(owner) = app.as_object() else {
        return Ok(Local::undefined());
    };
    let fetch = cx.get(owner, "fetch")?;
    if !fetch.is_callable() {
        return Ok(Local::undefined());
    }
    let k = keep::of_global(cx)?;
    let start = entry(cx, k, "serveDefault")?;
    let port = cx.call(start, Local::undefined(), &[fetch, app, port])?;
    let port = cx.to_rust_string(port)?;
    shared(cx)?
        .out
        .error_line(&format!("ep9rt: listening on http://127.0.0.1:{port}"));
    Ok(Local::undefined())
}

/// The host functions of `lib/serve.js`: name, `length`, function.
const TABLE: [(&str, u32, HostFn); 4] = [
    ("listen", 5, host_listen),
    ("stop", 1, host_stop),
    ("respond", 5, host_respond),
    ("fail", 2, host_fail),
];

/// Runs `lib/serve.js` with its host functions and gives its record (`node/mod.rs` keeps it in
/// `K.mods["ep9:serve"]`); its 2 functions of a request turn go to `K` too.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let n = object_of(cx, &TABLE, k.into())?;
    let fetch = crate::node::get(cx, k, FETCH_RECORD)?;
    let take = function_of(cx, fetch, FETCH_RECORD, "takeResponse")?;
    cx.create_data_property_or_throw(n, "takeResponse", take)?;
    let request = function_of(cx, fetch, FETCH_RECORD, "serveRequest")?;
    let bridge = cx.new_builtin_closure(host_bridge, "bridge", 1, request);
    cx.create_data_property_or_throw(n, "bridge", bridge)?;
    let f = run_lib(cx, "ep9:internal/serve", include_str!("web/lib/serve.js"))?;
    let record = cx.call(f, Local::undefined(), &[n.into()])?;
    if record.as_object().is_none() {
        return Err(cx.throw_type_error("ep9_rt: lib/serve.js gave no record"));
    }
    for (f, name) in [(ServeFn::Dispatch, "dispatch"), (ServeFn::Settle, "settle")] {
        let v = function_of(cx, record, RECORD, name)?;
        keep::set_serve_fn(cx, k, f, v)?;
    }
    Ok(record)
}

/// The number argument `i`, which `lib/serve.js` checked; 0 for another value.
fn number_arg(args: &Args<'_>, i: usize) -> f64 {
    args.get(i).as_number().unwrap_or(0.0)
}

/// node's error of a failed listen: `listen EADDRINUSE: address already in use 127.0.0.1:80`,
/// with its `code`.
fn listen_error(cx: &mut Cx<'_>, e: &std::io::Error, addr: SocketAddr) -> Throw {
    use std::io::ErrorKind as K;
    let (code, text) = match e.kind() {
        K::AddrInUse => ("EADDRINUSE", "address already in use"),
        K::AddrNotAvailable => ("EADDRNOTAVAIL", "address not available"),
        K::PermissionDenied => ("EACCES", "permission denied"),
        K::InvalidInput => ("EINVAL", "invalid argument"),
        _ => ("EIO", "i/o error"),
    };
    let msg = format!("listen {code}: {text} {addr}");
    throw_code(cx, ErrorKind::Error, &msg, code)
}

/// `ip` as the host of a URL, in the one form that the URL parser gives: `target::url_of` compares
/// the two. The text of Rust is another one for an IPv4-mapped address.
fn url_host(ip: Ipv6Addr) -> String {
    let host = format!("[{ip}]");
    match ep9_url::parse(format!("http://{host}/").as_bytes(), None) {
        Ok(url) => url.hostname().to_string(),
        Err(_) => host,
    }
}

/// `n.listen(port, hostname, maxBodyBytes, headerTimeoutMs, idleTimeoutMs)`: `{ id, port }`.
fn host_listen<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let name = cx.to_rust_string(args.get(1))?;
    let ip = match name.parse::<IpAddr>() {
        Ok(ip) => ip,
        Err(_) if name.eq_ignore_ascii_case("localhost") => IpAddr::V4(Ipv4Addr::LOCALHOST),
        Err(_) => {
            return Err(cx.throw_type_error(&format!(
                "Ep9.serve: hostname must be an IP address or \"localhost\", not \"{name}\""
            )));
        }
    };
    let addr = SocketAddr::new(ip, number_arg(&args, 0) as u16);
    let millis = |i: usize| Duration::from_millis(number_arg(&args, i) as u64);
    let http = rt.serve.http();
    let options = ServerOptions {
        host: match ip {
            IpAddr::V6(ip) => url_host(ip),
            IpAddr::V4(_) => name,
        },
        limits: Limits {
            max_body: number_arg(&args, 2) as u64,
            ..Limits::default()
        },
        header_timeout: millis(3),
        idle_timeout: millis(4),
    };
    #[cfg(test)]
    rt.serve.listened.borrow_mut().push(options.clone());
    let sid = http.borrow_mut().add_server(options);
    let handler = HttpHandler::new(Rc::clone(http), sid);
    let opts = ListenOptions {
        // As node's http server. No test reads it (the socket is not reachable from one).
        nodelay: true,
        ..ListenOptions::new(addr)
    };
    let listener = match rt.lp.listen(opts, Box::new(handler)) {
        Ok(listener) => listener,
        Err(e) => {
            http.borrow_mut().stop_server(sid, &mut |_| {});
            return Err(listen_error(cx, &e, addr));
        }
    };
    http.borrow_mut().listening(sid, listener);
    arm_sweep(&rt);
    let port = rt.lp.local_addr(listener).map_or(0, |a| a.port());
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "id", Local::number(f64::from(sid)))?;
    cx.create_data_property_or_throw(o, "port", Local::int32(i32::from(port)))?;
    Ok(o.into())
}

/// `n.stop(id)`: closes the listener and the connections with no request. The request that runs, or
/// the one that is half read, gets its answer with `Connection: close`; a request behind it gets no
/// answer. An answer that was made before this call does not have that line, and its connection
/// closes too.
fn host_stop<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let sid = number_arg(&args, 0) as u32;
    // `net_close` of a connection only marks it: the next POLL closes it and calls the handler.
    rt.serve.http().borrow_mut().stop_server(sid, &mut |id| {
        rt.lp.net_close(id);
    });
    Ok(Local::undefined())
}

// ---- the sweep timer --------------------------------------------------------------------------

/// Sets the one loop timer of the servers: repeating, unref'd, with the period of a quarter of
/// the smallest timeout (10 ms to 1 s).
fn arm_sweep(rt: &Shared) {
    let Some(least) = rt.serve.http().borrow().least_timeout() else {
        return;
    };
    let quarter = u64::try_from(least.as_millis() / 4).unwrap_or(u64::MAX);
    let period = quarter.clamp(10, 1_000);
    if let Some((id, now)) = rt.serve.sweep.get() {
        if now <= period {
            return;
        }
        rt.lp.clear_timer(id);
    }
    let id = rt.lp.next_id();
    rt.lp.add_timer(id, period, true);
    rt.lp.set_timer_ref(id, false);
    rt.serve.sweep.set(Some((id, period)));
}

/// The sweep timer: ends the connections whose time is over (408 for a request that did not come in
/// time); with no server left the timer goes. Rust only. Gives the servers that left since the last
/// call, for [`forget`].
pub(crate) fn sweep(rt: &Shared) -> Vec<u32> {
    let mut http = rt.serve.http().borrow_mut();
    if http.least_timeout().is_none()
        && let Some((id, _)) = rt.serve.sweep.take()
    {
        rt.lp.clear_timer(id);
    }
    http.sweep(Instant::now(), rt.lp.io_age(), &mut |id, bytes| {
        if bytes.is_empty() {
            rt.lp.net_close(id);
        } else {
            rt.lp.net_write(id, bytes);
            rt.lp.net_finish(id);
        }
    });
    http.take_gone()
}

/// The lib forgets the servers `gone`: their `fetch` functions and options can be collected. A
/// record that user code broke changes nothing here.
pub(crate) fn forget<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, gone: &[u32]) -> JsResult<()> {
    for &sid in gone {
        let sid = Local::number(f64::from(sid));
        let r = entry(cx, k, "forget").and_then(|f| cx.call(f, Local::undefined(), &[sid]));
        if let Err(t) = r {
            cx.catch_exception(t)?;
        }
    }
    Ok(())
}
