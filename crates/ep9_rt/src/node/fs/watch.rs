//! `fs.watchFile`, `fs.unwatchFile`, and `StatWatcher` (ported from Node.js v24.22.1
//! `lib/fs.js` and `lib/internal/fs/watchers.js`, with libuv's `src/fs-poll.c` polling model;
//! MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  fs.watchFile(path, opts, fn) ─► resolve path ─► statWatchers Map ─► new StatWatcher extends EventEmitter
//!  StatWatcher[kStart]          ─► Poll { #state } ─► PendingOp::WatchStat (POLL) ─► statbuf_eq ─► emit('change')
//!                                                  ─► timers::set_timeout (internal, clamped to 2^31-1)
//!  fs.unwatchFile(path, fn)     ─► remove listener(s) ─► stop() ─► nextTick(emitStop) + Poll.close()
//! ```
//!
//! All state (`statWatchers` Map, `Poll` state, last 18 `i64` stat numbers in a 144-byte `ArrayBuffer`)
//! lives in GC-traced JS objects with zero Rust slabs and zero leaks.

use std::time::{SystemTime, UNIX_EPOCH};

use ep9_vm::{
    Args, Cx, HostKey, HostTable, JsArray, JsObject, JsResult, Local, ObjectClass, PropAttrs,
};

use super::super::async_hooks::scope;
use super::super::{get, path as node_path, timers};
use super::checks;
use super::error::uv_of;
use super::promises::{self, AsyncPath, PendingOp, StepCtx, StepOutcome};
use super::{FsPath, Numbers, front, more, numbers_at, parts, stats};
use crate::keep;
use crate::web::slots;

const FILE: &str = "node:internal/fs/watchers";

/// Maximum timer delay accepted by `timers::set_timeout` without emitting `TimeoutOverflowWarning`.
const MAX_TIMER_MS: f64 = 2_147_483_647.0;

// ---- WatchData record slots ----------------------------------------------------------------------

const W_MORE: u64 = 0;
const W_CLASS: u64 = 1;
const W_POLL_PROTO: u64 = 2;
const W_POLL_KEY: u64 = 3;
const W_POLL_LIKE: u64 = 4;
const W_MAP: u64 = 5;
const W_SYM_OLD_STATUS: u64 = 6;
const W_SYM_USE_BIGINT: u64 = 7;
const W_SYM_START: u64 = 8;
const W_SYM_REF_COUNT: u64 = 9;
const W_SYM_MAX_REF_COUNT: u64 = 10;
const W_SYM_ADD_OR_CLEAN_REF: u64 = 11;
const W_EMIT_STOP: u64 = 12;
const W_EE_CTOR: u64 = 13;
const W_SLOTS: usize = 14;

// ---- PollState private record slots --------------------------------------------------------------
// Layout: [wdata, watcher, path, interval, bigint, open, refed, state, timer, start_ms, last_buf, kept]

const PS_WATCHER: u64 = 1;
const PS_PATH: u64 = 2;
const PS_INTERVAL: u64 = 3;
const PS_BIGINT: u64 = 4;
const PS_OPEN: u64 = 5;
const PS_REFED: u64 = 6;
const PS_STATE: u64 = 7; // 0 = no stat yet, 1 = last ok, < 0 = last errno
const PS_TIMER: u64 = 8;
const PS_START_MS: u64 = 9;
const PS_LAST_BUF: u64 = 10; // 144-byte ArrayBuffer holding [i64; 18] LE
const PS_KEPT: u64 = 11; // what the listeners get back (`scope::keep`)

const fn sym_item(slot: u64) -> HostKey {
    HostKey::Item(slot as u32)
}

// ---- HostTables & exports ------------------------------------------------------------------------

fn fs_exports_table(t: &mut HostTable) {
    t.file("node:fs");
    t.method("unwatchFile", 2, fs_unwatch_file)
        .enumerable()
        .constructs();
    t.method("watchFile", 3, fs_watch_file)
        .enumerable()
        .constructs();
}

fn stat_watcher_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("StatWatcher", 1, sw_ctor);
    // Exact Node 24.22.1 own-key order & descriptors on StatWatcher.prototype:
    t.method("start", 0, sw_start_noop)
        .attrs(PropAttrs::ALL)
        .named("");
    t.method("stop", 0, sw_stop)
        .attrs(PropAttrs::ALL)
        .named("")
        .constructs();
    t.method("ref", 0, sw_ref)
        .attrs(PropAttrs::ALL)
        .named("")
        .constructs();
    t.method("unref", 0, sw_unref)
        .attrs(PropAttrs::ALL)
        .named("")
        .constructs();
    t.method(sym_item(W_SYM_START), 3, sw_k_start)
        .attrs(PropAttrs::ALL)
        .named("")
        .constructs();
    t.method(sym_item(W_SYM_ADD_OR_CLEAN_REF), 1, sw_k_add_or_clean_ref)
        .attrs(PropAttrs::ALL)
        .named("")
        .constructs();
}

fn poll_proto_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("ref", 0, poll_ref);
    t.method("unref", 0, poll_unref);
    t.method("close", 0, poll_close);
}

/// Attaches `watchFile` and `unwatchFile` to `node:fs`. `WatchData` is built lazily on first call.
#[inline(never)]
pub(super) fn add_fs<'s>(
    cx: &mut Cx<'s>,
    exports: Local<'s, JsObject>,
    more_rec: Local<'s>,
) -> JsResult<()> {
    cx.define_host_members(exports, fs_exports_table, more_rec)
}

fn put_sym<'s>(cx: &mut Cx<'s>, rec: Local<'s>, slot: u64, desc: &str) -> JsResult<()> {
    let s = cx.key(desc).value();
    let sym = cx.new_symbol(s)?;
    front::put_slot(cx, rec, slot, sym);
    Ok(())
}

/// Lazily initializes `WatchData` in `more_rec[WATCH_DATA]`.
#[inline(never)]
fn ensure_watch_data<'s>(cx: &mut Cx<'s>, more_rec: Local<'s>) -> JsResult<Local<'s>> {
    let [existing] = slots(cx, more_rec, more::WATCH_DATA)?;
    if !existing.is_undefined() {
        return Ok(existing);
    }
    let front_rec = more::front_of(cx, more_rec)?;
    let k = checks::keep(cx, front_rec)?;
    let ee = get(cx, k, "node:events")?;

    let wdata = cx.new_record(&[Local::undefined(); W_SLOTS]);
    let wv: Local<'s> = wdata.into();
    front::put_slot(cx, wv, W_MORE, more_rec);
    front::put_slot(cx, wv, W_EE_CTOR, ee);

    put_sym(cx, wv, W_SYM_OLD_STATUS, "kOldStatus")?;
    put_sym(cx, wv, W_SYM_USE_BIGINT, "kUseBigint")?;
    put_sym(cx, wv, W_SYM_START, "kFSStatWatcherStart")?;
    put_sym(cx, wv, W_SYM_REF_COUNT, "KFSStatWatcherRefCount")?;
    put_sym(cx, wv, W_SYM_MAX_REF_COUNT, "KFSStatWatcherMaxRefCount")?;
    put_sym(
        cx,
        wv,
        W_SYM_ADD_OR_CLEAN_REF,
        "kFSStatWatcherAddOrCleanRef",
    )?;

    let sw_cls = cx.new_host_class(stat_watcher_table, wv, ee.as_function())?;
    front::put_slot(cx, wv, W_CLASS, sw_cls);

    let poll_key = cx.new_private_name("#poll");
    let poll_proto = cx.new_object();
    cx.define_host_members(poll_proto, poll_proto_table, wv)?;
    let poll_like = cx.new_private_object(poll_proto, poll_key, Local::null());
    front::put_slot(cx, wv, W_POLL_PROTO, poll_proto);
    front::put_slot(cx, wv, W_POLL_KEY, poll_key.value());
    front::put_slot(cx, wv, W_POLL_LIKE, poll_like);

    let map = cx.new_collection(Local::null(), ObjectClass::Map);
    front::put_slot(cx, wv, W_MAP, map);

    let emit_stop_fn = cx.new_builtin_closure(emit_stop, "emitStop", 1, wv);
    front::put_slot(cx, wv, W_EMIT_STOP, emit_stop_fn);

    front::put_slot(cx, more_rec, more::WATCH_DATA, wv);
    Ok(wv)
}

fn front_of<'s>(cx: &mut Cx<'s>, wdata: Local<'s>) -> JsResult<Local<'s>> {
    let [more_rec] = slots(cx, wdata, W_MORE)?;
    more::front_of(cx, more_rec)
}

fn sym_key<'s>(cx: &mut Cx<'s>, wdata: Local<'s>, slot: u64) -> JsResult<Local<'s, ep9_vm::JsKey>> {
    let [sym] = slots(cx, wdata, slot)?;
    cx.to_property_key(sym)
}

// ---- `Numbers` <-> 144-byte `ArrayBuffer` & libuv `statbuf_eq` -----------------------------------

fn encode_numbers(nums: &Numbers) -> [u8; 144] {
    let mut out = [0u8; 144];
    for (i, n) in nums.iter().enumerate() {
        let bytes = n.to_le_bytes();
        if let Some(dst) = out.get_mut(i * 8..i * 8 + 8) {
            dst.copy_from_slice(&bytes);
        }
    }
    out
}

fn read_numbers<'s>(cx: &mut Cx<'s>, buf_v: Local<'s>) -> JsResult<Numbers> {
    let mut out = [0i64; 18];
    let Some(buf) = buf_v.as_object() else {
        return Ok(out);
    };
    let mut raw: Vec<u8> = Vec::new();
    cx.read_buffer_bytes(buf, 0, 144, &mut raw)?;
    for (i, dst) in out.iter_mut().enumerate() {
        if let Some(slice) = raw.get(i * 8..i * 8 + 8)
            && let Ok(arr) = <[u8; 8]>::try_from(slice)
        {
            *dst = i64::from_le_bytes(arr);
        }
    }
    Ok(out)
}

fn write_numbers<'s>(
    cx: &mut Cx<'s>,
    pstate_v: Local<'s>,
    buf_v: Local<'s>,
    nums: &Numbers,
) -> JsResult<()> {
    let raw = encode_numbers(nums);
    if let Some(buf) = buf_v.as_object() {
        cx.write_buffer_bytes(buf, 0, &raw)?;
    } else {
        let ab = cx.new_array_buffer_with(Local::null(), &raw)?;
        front::put_slot(cx, pstate_v, PS_LAST_BUF, ab);
    }
    Ok(())
}

/// libuv's `statbuf_eq`: skips `nlink` (2), `rdev` (5), `blksize` (6), `blocks` (9), `atime` (10, 11).
fn statbuf_eq(a: &Numbers, b: &Numbers) -> bool {
    const CHECK: [usize; 12] = [0, 1, 3, 4, 7, 8, 12, 13, 14, 15, 16, 17];
    CHECK.iter().all(|&i| a.get(i) == b.get(i))
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

// ---- `Poll` handle -------------------------------------------------------------------------------

fn get_poll_state<'s>(
    cx: &mut Cx<'s>,
    wdata: Local<'s>,
    this: Local<'s>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let [key_v] = slots(cx, wdata, W_POLL_KEY)?;
    if let Some(key) = cx.as_key(key_v)
        && let Some(st) = cx.private_get(this, key)
    {
        return Ok(st.as_array());
    }
    Ok(None)
}

#[inline(never)]
fn make_poll<'s>(
    cx: &mut Cx<'s>,
    wdata: Local<'s>,
    watcher: Local<'s>,
    path_js: Local<'s>,
    interval: f64,
    bigint: bool,
) -> JsResult<Local<'s, JsObject>> {
    let interval = if interval == 0.0 { 1.0 } else { interval };
    let pstate = cx.new_record(&[
        wdata,
        watcher,
        path_js,
        Local::number(interval),
        Local::boolean(bigint),
        Local::boolean(true), // open
        Local::boolean(true), // refed
        Local::int32(0),      // state: 0 = initial
        Local::undefined(),   // timer
        Local::number(0.0),   // start_ms
        Local::undefined(),   // last_buf (allocated lazily on first stat success)
        Local::undefined(),   // kept
    ]);
    let [poll_proto, poll_key_v, poll_like] = slots(cx, wdata, W_POLL_PROTO)?;
    let Some(poll_key) = cx.as_key(poll_key_v) else {
        return Err(cx.throw_type_error("ep9_rt: Poll missing private key"));
    };
    let handle = if let Some(like_obj) = poll_like.as_object()
        && let Some(o) = cx.new_object_like(like_obj, pstate)
    {
        o
    } else if let Some(proto_obj) = poll_proto.as_object() {
        cx.new_private_object(proto_obj, poll_key, pstate)
    } else {
        return Err(cx.throw_type_error("ep9_rt: Poll missing prototype"));
    };
    let kept = scope::keep(cx, "STATWATCHER", handle.into())?;
    front::put_slot(cx, pstate.into(), PS_KEPT, kept);
    schedule_poll_stat(cx, wdata, pstate)?;
    Ok(handle)
}

#[inline(never)]
fn schedule_poll_stat<'s>(
    cx: &mut Cx<'s>,
    wdata: Local<'s>,
    pstate: Local<'s, JsArray>,
) -> JsResult<()> {
    let [open_v] = slots(cx, pstate, PS_OPEN)?;
    if open_v.as_bool() != Some(true) {
        return Ok(());
    }
    front::put_slot(cx, pstate.into(), PS_START_MS, Local::number(now_ms()));
    let [path_js] = slots(cx, pstate, PS_PATH)?;
    let front_rec = front_of(cx, wdata)?;
    let raw_os = checks::given_path(cx, front_rec, path_js, "filename")?.name(cx)?;
    let ap = AsyncPath::capture(cx, raw_os)?;
    let op = PendingOp::WatchStat(Box::new(WatchStatOp { path: ap }));
    scope::quiet(cx, |cx| {
        promises::schedule_op_extra(
            cx,
            front_rec,
            Local::undefined(),
            Local::undefined(),
            Local::undefined(),
            &[wdata, pstate.into()],
            op,
        )
    })
}

pub(super) struct WatchStatOp {
    path: AsyncPath,
}

pub(super) fn step_watch_stat<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: WatchStatOp,
) -> JsResult<StepOutcome<'s>> {
    // WatchStat has no completion callback; any exception thrown during polling or inside a
    // user `'change'` listener must propagate as `StepOutcome::Uncaught` (never into `finish`).
    match step_watch_stat_inner(cx, sc, op) {
        Ok(outcome) => Ok(outcome),
        Err(t) => Ok(StepOutcome::Uncaught(cx.catch_exception(t)?)),
    }
}

#[inline(never)]
fn step_watch_stat_inner<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: WatchStatOp,
) -> JsResult<StepOutcome<'s>> {
    let [wdata, pstate_v] = slots(cx, sc.state, promises::S_EXTRA0)?;
    let Some(pstate) = pstate_v.as_array() else {
        return Ok(StepOutcome::Pending);
    };
    let [open_v] = slots(cx, pstate_v, PS_OPEN)?;
    if open_v.as_bool() != Some(true) {
        return Ok(StepOutcome::Pending);
    }

    let fs_path: FsPath = op.path.into_fs_path(cx)?;
    let stat_res = numbers_at(&fs_path.at, false);

    let [state_v] = slots(cx, pstate_v, PS_STATE)?;
    let mut st = state_v.as_int32().unwrap_or(0);
    let [last_buf] = slots(cx, pstate_v, PS_LAST_BUF)?;
    let before = read_numbers(cx, last_buf)?;
    let zero: Numbers = [0; 18];

    let mut emitted_err: Option<Local<'s>> = None;
    match stat_res {
        Err(e) => {
            let (_, errno, _) = uv_of(&e);
            if st != errno {
                st = errno;
                front::put_slot(cx, pstate_v, PS_STATE, Local::int32(st));
                if let Err(t) = emit_poll_change(cx, wdata, sc.record, pstate, st, &zero, &before) {
                    emitted_err = Some(cx.catch_exception(t)?);
                }
            }
        }
        Ok(now) => {
            let differs = st < 0 || (st == 1 && !statbuf_eq(&before, &now));
            write_numbers(cx, pstate_v, last_buf, &now)?;
            front::put_slot(cx, pstate_v, PS_STATE, Local::int32(1));
            if differs
                && let Err(t) = emit_poll_change(cx, wdata, sc.record, pstate, 0, &now, &before)
            {
                emitted_err = Some(cx.catch_exception(t)?);
            }
        }
    }

    // Re-check open after user 'change' listener ran (it frequently calls unwatchFile -> stop).
    // Even if the listener threw (and an `uncaughtException` handler catches it), libuv keeps
    // polling unless the watcher was stopped, so schedule the next timer before rethrowing.
    let [open_after] = slots(cx, pstate_v, PS_OPEN)?;
    if open_after.as_bool() == Some(true) {
        let [interval_v] = slots(cx, pstate_v, PS_INTERVAL)?;
        let [start_v] = slots(cx, pstate_v, PS_START_MS)?;
        let interval = interval_v.as_number().unwrap_or(5007.0).max(1.0);
        let elapsed = (now_ms() - start_v.as_number().unwrap_or(0.0)).max(0.0);
        let rem = if elapsed < interval {
            elapsed
        } else if interval.is_finite() {
            elapsed - (elapsed / interval).floor() * interval
        } else {
            0.0
        };
        let wait = (interval - rem.clamp(0.0, interval)).min(MAX_TIMER_MS);

        let k = checks::keep(cx, sc.record)?;
        let timer_rec = keep::timers(cx, k)?;
        let set_to = cx.new_builtin_closure(timers::set_timeout, "setTimeout", 2, timer_rec);
        let wake_data = cx.new_record(&[wdata, pstate_v]);
        let wake = cx.new_builtin_closure(poll_timer_wake, "", 0, wake_data);
        let timer = scope::quiet(cx, |cx| {
            let args = [wake.into(), Local::number(wait)];
            cx.call(set_to, Local::undefined(), &args)
        })?;
        front::put_slot(cx, pstate_v, PS_TIMER, timer);
        let [refed_v] = slots(cx, pstate_v, PS_REFED)?;
        if refed_v.as_bool() != Some(true) {
            timers::set_ref_from(cx, k, timer, false)?;
        }
    }

    match emitted_err {
        Some(err) => Ok(StepOutcome::Uncaught(err)),
        None => Ok(StepOutcome::Pending),
    }
}

fn poll_timer_wake<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [wdata, pstate_v] = slots(cx, data, 0)?;
    if let Some(pstate) = pstate_v.as_array() {
        front::put_slot(cx, pstate_v, PS_TIMER, Local::undefined());
        schedule_poll_stat(cx, wdata, pstate)?;
    }
    Ok(Local::undefined())
}

#[inline(never)]
fn emit_poll_change<'s>(
    cx: &mut Cx<'s>,
    wdata: Local<'s>,
    front_rec: Local<'s>,
    pstate: Local<'s, JsArray>,
    status: i32,
    now: &Numbers,
    before: &Numbers,
) -> JsResult<()> {
    let [watcher] = slots(cx, pstate, PS_WATCHER)?;
    let [bigint_v] = slots(cx, pstate, PS_BIGINT)?;
    let bigint = bigint_v.as_bool() == Some(true);
    let old_key = sym_key(cx, wdata, W_SYM_OLD_STATUS)?;
    let old_status = cx.get_v(watcher, old_key)?.as_number().unwrap_or(0.0);
    if old_status == -1.0 && status == -1 && now.get(2) == before.get(2) {
        return Ok(());
    }
    if let Some(w_obj) = watcher.as_object() {
        cx.set(w_obj, old_key, Local::int32(status), true)?;
    }
    let sr = front::stats_record(cx, front_rec)?;
    let curr_stats = stats::of_numbers(cx, sr, now, bigint)?;
    let prev_stats = stats::of_numbers(cx, sr, before, bigint)?;
    let emit_fn = cx.get_v(watcher, "emit")?;
    let ev = cx.key("change").value();
    let [kept] = slots(cx, pstate, PS_KEPT)?;
    scope::run(cx, kept, |cx| {
        cx.call(emit_fn, watcher, &[ev, curr_stats, prev_stats])
    })?;
    Ok(())
}

fn poll_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wdata = cx.closure_data(args.callee());
    if let Some(pstate) = get_poll_state(cx, wdata, this)? {
        front::put_slot(cx, pstate.into(), PS_REFED, Local::boolean(true));
        let [timer] = slots(cx, pstate, PS_TIMER)?;
        if !timer.is_undefined() {
            let front_rec = front_of(cx, wdata)?;
            let k = checks::keep(cx, front_rec)?;
            timers::set_ref_from(cx, k, timer, true)?;
        }
    }
    Ok(Local::undefined())
}

fn poll_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wdata = cx.closure_data(args.callee());
    if let Some(pstate) = get_poll_state(cx, wdata, this)? {
        front::put_slot(cx, pstate.into(), PS_REFED, Local::boolean(false));
        let [timer] = slots(cx, pstate, PS_TIMER)?;
        if !timer.is_undefined() {
            let front_rec = front_of(cx, wdata)?;
            let k = checks::keep(cx, front_rec)?;
            timers::set_ref_from(cx, k, timer, false)?;
        }
    }
    Ok(Local::undefined())
}

fn poll_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wdata = cx.closure_data(args.callee());
    if let Some(pstate) = get_poll_state(cx, wdata, this)? {
        front::put_slot(cx, pstate.into(), PS_OPEN, Local::boolean(false));
        let [kept] = slots(cx, pstate, PS_KEPT)?;
        front::put_slot(cx, pstate.into(), PS_KEPT, Local::undefined());
        scope::over(cx, kept);
        let [timer] = slots(cx, pstate, PS_TIMER)?;
        if !timer.is_undefined() {
            front::put_slot(cx, pstate.into(), PS_TIMER, Local::undefined());
            let front_rec = front_of(cx, wdata)?;
            let k = checks::keep(cx, front_rec)?;
            let timer_rec = keep::timers(cx, k)?;
            let clear = cx.new_builtin_closure(timers::clear_timeout, "clearTimeout", 1, timer_rec);
            cx.call(clear, Local::undefined(), &[timer])?;
        }
    }
    Ok(Local::undefined())
}

// ---- `StatWatcher` methods -----------------------------------------------------------------------

fn sw_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wdata = cx.closure_data(args.callee());
    let obj = if nt.is_object() {
        cx.construct_super(args.callee(), &[], nt)?
    } else {
        let [ee_ctor] = slots(cx, wdata, W_EE_CTOR)?;
        cx.call(ee_ctor, this, &[])?;
        match this.as_object() {
            Some(o) => o,
            None => return Ok(Local::undefined()),
        }
    };
    cx.set(obj, "_handle", Local::null(), true)?;
    let [s_old, s_big, _, s_ref, s_max] = slots(cx, wdata, W_SYM_OLD_STATUS)?;
    let k_old = cx.to_property_key(s_old)?;
    let k_big = cx.to_property_key(s_big)?;
    let k_ref = cx.to_property_key(s_ref)?;
    let k_max = cx.to_property_key(s_max)?;
    cx.set(obj, k_old, Local::int32(-1), true)?;
    cx.set(obj, k_big, args.get(0), true)?;
    cx.set(obj, k_ref, Local::int32(1), true)?;
    cx.set(obj, k_max, Local::int32(1), true)?;
    Ok(if nt.is_object() {
        obj.into()
    } else {
        Local::undefined()
    })
}

fn sw_start_noop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

fn sw_k_start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wdata = cx.closure_data(args.callee());
    let handle_cur = cx.get_v(this, "_handle")?;
    if !handle_cur.is_null() {
        return Ok(Local::undefined());
    }
    let front_rec = front_of(cx, wdata)?;
    let fn_arg = args.get(0);
    let persistent = cx.to_boolean(args.get(1));
    let interval_v = args.get(2);
    let given = checks::given_path(cx, front_rec, fn_arg, "filename")?;
    let raw_os = given.name(cx)?;
    let filename = if fn_arg.is_string() {
        fn_arg
    } else {
        parts::exact(cx, front_rec, &raw_os)?
    };
    let interval = checks::integer(cx, front_rec, interval_v, "interval", 0, checks::MAX_UINT32)?;
    let k_big = sym_key(cx, wdata, W_SYM_USE_BIGINT)?;
    let big_v = cx.get_v(this, k_big)?;
    let bigint = cx.to_boolean(big_v);
    let poll = make_poll(cx, wdata, this, filename, interval as f64, bigint)?;
    if let Some(obj) = this.as_object() {
        cx.set(obj, "_handle", poll, true)?;
    }
    if !persistent {
        let unref_fn = cx.get_v(this, "unref")?;
        cx.call(unref_fn, this, &[])?;
    }
    let k_old = sym_key(cx, wdata, W_SYM_OLD_STATUS)?;
    if let Some(obj) = this.as_object() {
        cx.set(obj, k_old, Local::int32(-1), true)?;
    }
    Ok(Local::undefined())
}

fn emit_stop<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let self_v = args.get(0);
    let emit_fn = cx.get_v(self_v, "emit")?;
    let ev = cx.key("stop").value();
    cx.call(emit_fn, self_v, &[ev])?;
    Ok(Local::undefined())
}

fn sw_stop<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wdata = cx.closure_data(args.callee());
    let handle = cx.get_v(this, "_handle")?;
    if handle.is_null() {
        return Ok(Local::undefined());
    }
    let front_rec = front_of(cx, wdata)?;
    let [emit_stop_fn] = slots(cx, wdata, W_EMIT_STOP)?;
    promises::push_next_tick(cx, front_rec, emit_stop_fn, &[this])?;
    let close_fn = cx.get_v(handle, "close")?;
    cx.call(close_fn, handle, &[])?;
    if let Some(obj) = this.as_object() {
        cx.set(obj, "_handle", Local::null(), true)?;
    }
    Ok(Local::undefined())
}

fn sw_k_add_or_clean_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wdata = cx.closure_data(args.callee());
    let op = args.get(0);
    let k_ref = sym_key(cx, wdata, W_SYM_REF_COUNT)?;
    let k_max = sym_key(cx, wdata, W_SYM_MAX_REF_COUNT)?;
    if checks::is_text(cx, op, "add")? {
        let rc_v = cx.get_v(this, k_ref)?;
        let rc = cx.to_number(rc_v)? + 1.0;
        let mc_v = cx.get_v(this, k_max)?;
        let mc = cx.to_number(mc_v)? + 1.0;
        if let Some(obj) = this.as_object() {
            cx.set(obj, k_ref, Local::number(rc), true)?;
            cx.set(obj, k_max, Local::number(mc), true)?;
        }
    } else if checks::is_text(cx, op, "clean")? {
        let mc_v = cx.get_v(this, k_max)?;
        let mc = cx.to_number(mc_v)? - 1.0;
        if let Some(obj) = this.as_object() {
            cx.set(obj, k_max, Local::number(mc), true)?;
        }
        let unref_fn = cx.get_v(this, "unref")?;
        cx.call(unref_fn, this, &[])?;
    } else if checks::is_text(cx, op, "cleanAll")? {
        if let Some(obj) = this.as_object() {
            cx.set(obj, k_max, Local::int32(0), true)?;
            cx.set(obj, k_ref, Local::int32(0), true)?;
        }
        let handle = cx.get_v(this, "_handle")?;
        if !handle.is_undefined_or_null() {
            let unref_fn = cx.get_v(handle, "unref")?;
            cx.call(unref_fn, handle, &[])?;
        }
    }
    Ok(Local::undefined())
}

fn sw_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wdata = cx.closure_data(args.callee());
    let k_ref = sym_key(cx, wdata, W_SYM_REF_COUNT)?;
    let k_max = sym_key(cx, wdata, W_SYM_MAX_REF_COUNT)?;
    let rc = cx.get_v(this, k_ref)?;
    let mc = cx.get_v(this, k_max)?;
    if cx.is_strictly_equal(rc, mc) {
        return Ok(this);
    }
    let handle = cx.get_v(this, "_handle")?;
    if cx.to_boolean(handle) {
        let cur = cx.to_number(rc)?;
        if let Some(obj) = this.as_object() {
            cx.set(obj, k_ref, Local::number(cur + 1.0), true)?;
        }
        if cur == 0.0 {
            let ref_fn = cx.get_v(handle, "ref")?;
            cx.call(ref_fn, handle, &[])?;
        }
    }
    Ok(this)
}

fn sw_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wdata = cx.closure_data(args.callee());
    let k_ref = sym_key(cx, wdata, W_SYM_REF_COUNT)?;
    let rc = cx.get_v(this, k_ref)?;
    if rc.as_number() == Some(0.0) {
        return Ok(this);
    }
    let handle = cx.get_v(this, "_handle")?;
    if cx.to_boolean(handle) {
        let next = cx.to_number(rc)? - 1.0;
        if let Some(obj) = this.as_object() {
            cx.set(obj, k_ref, Local::number(next), true)?;
        }
        if next == 0.0 {
            let unref_fn = cx.get_v(handle, "unref")?;
            cx.call(unref_fn, handle, &[])?;
        }
    }
    Ok(this)
}

// ---- `fs.watchFile` & `fs.unwatchFile` -----------------------------------------------------------

#[inline(never)]
fn resolve_watch_filename<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    raw: Local<'s>,
) -> JsResult<Local<'s>> {
    match checks::given_path(cx, front_rec, raw, "path")? {
        checks::Given::Text(os) => {
            let rust_s = os.to_string_lossy();
            let resolved = node_path::resolve_one(cx, &rust_s, cfg!(windows))?;
            Ok(cx.new_string(&resolved)?.into())
        }
        checks::Given::Bytes(v) => {
            // Buffer/Uint8Array: delegate to `path.resolve` so exact Node `ERR_INVALID_ARG_TYPE` matches.
            let k = checks::keep(cx, front_rec)?;
            let path_mod = get(cx, k, "node:path")?;
            let resolve_fn = cx.get_v(path_mod, "resolve")?;
            cx.call(resolve_fn, path_mod, &[v])
        }
    }
}

fn fs_watch_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let more_rec = cx.closure_data(args.callee());
    let front_rec = more::front_of(cx, more_rec)?;
    let filename = resolve_watch_filename(cx, front_rec, args.get(0))?;
    let opt_arg = args.get(1);
    let (opts_v, listener) = if opt_arg.is_null() || !opt_arg.is_object() || opt_arg.is_callable() {
        (Local::null(), opt_arg)
    } else {
        (opt_arg, args.get(2))
    };

    // Spread `{ interval: 5007, persistent: true, ...options }`.
    let merged = cx.new_object();
    cx.create_data_property_or_throw(merged, "interval", Local::int32(5007))?;
    cx.create_data_property_or_throw(merged, "persistent", Local::boolean(true))?;
    if let Some(opt_obj) = opts_v.as_object() {
        front::spread(cx, merged, opt_obj)?;
    }
    checks::function(cx, front_rec, listener, "listener")?;

    let wdata = ensure_watch_data(cx, more_rec)?;
    let [sw_cls] = slots(cx, wdata, W_CLASS)?;
    let [map_v] = slots(cx, wdata, W_MAP)?;
    let Some(map_obj) = map_v.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: watchFile lost statWatchers map"));
    };

    let stat = match cx.collection_get(map_obj, ObjectClass::Map, filename)? {
        Some(existing) => {
            let k_add = sym_key(cx, wdata, W_SYM_ADD_OR_CLEAN_REF)?;
            let add_fn = cx.get_v(existing, k_add)?;
            let add_str = cx.key("add").value();
            cx.call(add_fn, existing, &[add_str])?;
            existing
        }
        None => {
            let bigint = cx.get(merged, "bigint")?;
            let persistent = cx.get(merged, "persistent")?;
            let interval = cx.get(merged, "interval")?;
            let created: Local<'s> = cx.construct(sw_cls, &[bigint], sw_cls)?.into();
            let k_start = sym_key(cx, wdata, W_SYM_START)?;
            let start_fn = cx.get_v(created, k_start)?;
            cx.call(start_fn, created, &[filename, persistent, interval])?;
            cx.collection_set(map_obj, ObjectClass::Map, filename, created)?;
            created
        }
    };
    let add_listener = cx.get_v(stat, "addListener")?;
    let ev = cx.key("change").value();
    cx.call(add_listener, stat, &[ev, listener])?;
    Ok(stat)
}

fn fs_unwatch_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let more_rec = cx.closure_data(args.callee());
    let front_rec = more::front_of(cx, more_rec)?;
    let filename = resolve_watch_filename(cx, front_rec, args.get(0))?;
    let [wdata] = slots(cx, more_rec, more::WATCH_DATA)?;
    if wdata.is_undefined() {
        return Ok(Local::undefined());
    }
    let [map_v] = slots(cx, wdata, W_MAP)?;
    let Some(map_obj) = map_v.as_object() else {
        return Ok(Local::undefined());
    };
    let Some(stat) = cx.collection_get(map_obj, ObjectClass::Map, filename)? else {
        return Ok(Local::undefined());
    };
    let ev = cx.key("change").value();
    let listener = args.get(1);
    let k_clean = sym_key(cx, wdata, W_SYM_ADD_OR_CLEAN_REF)?;
    if listener.is_callable() {
        let lc_fn = cx.get_v(stat, "listenerCount")?;
        let before = cx.call(lc_fn, stat, &[ev])?.as_number().unwrap_or(0.0);
        let rm_fn = cx.get_v(stat, "removeListener")?;
        cx.call(rm_fn, stat, &[ev, listener])?;
        let lc_fn2 = cx.get_v(stat, "listenerCount")?;
        let after = cx.call(lc_fn2, stat, &[ev])?.as_number().unwrap_or(0.0);
        if after < before {
            let clean_fn = cx.get_v(stat, k_clean)?;
            let clean_str = cx.key("clean").value();
            cx.call(clean_fn, stat, &[clean_str])?;
        }
    } else {
        let rm_all = cx.get_v(stat, "removeAllListeners")?;
        cx.call(rm_all, stat, &[ev])?;
        let clean_fn = cx.get_v(stat, k_clean)?;
        let clean_all_str = cx.key("cleanAll").value();
        cx.call(clean_fn, stat, &[clean_all_str])?;
    }
    let lc_fn3 = cx.get_v(stat, "listenerCount")?;
    let remaining = cx.call(lc_fn3, stat, &[ev])?.as_number().unwrap_or(0.0);
    if remaining == 0.0 {
        let stop_fn = cx.get_v(stat, "stop")?;
        cx.call(stop_fn, stat, &[])?;
        cx.collection_delete(map_obj, ObjectClass::Map, filename)?;
    }
    Ok(Local::undefined())
}
