//! Standard stream creation (`process.stdin`, `process.stdout`, `process.stderr`) and the
//! `consoleState` / `hooks.console` / `hooks.handOver` / `hooks.clear` / `hooks.stream` bridge
//! with `node/stdio.rs` and `node/tty.rs`.

use ep9_vm::{Args, Cx, JsArray, JsResult, Local};

use super::super::{get, stdio, stream as stream_mod, uv};
use super::{
    BOUND_1, BOUND_2, EE_EMIT, ENV_PROXY, FORCED, FW_FILE, FW_MASK, FW_READY, FW_STATE, FW_WRITE,
    GET_STDERR, GET_STDOUT, OTHER_1, OTHER_2, QUIET_1, QUIET_2, STDIO_REC, STREAM_0, STREAM_1,
    STREAM_2, data_of, keep_of, proc_of, set_slot,
};
use crate::keep;

/// Returns `K.mods["ep9:stdio"]`, caching it in `data[STDIO_REC]`.
pub(super) fn stdio_of<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    let cached = cx
        .dense_element(data, STDIO_REC)
        .unwrap_or(Local::undefined());
    if !cached.is_undefined() {
        return Ok(cached);
    }
    let k = keep_of(cx, data)?;
    let rec = get(cx, k, stdio::RECORD)?;
    set_slot(cx, data, STDIO_REC, rec)?;
    Ok(rec)
}

/// Returns `process.stdin` (0), `process.stdout` (1), or `process.stderr` (2), creating it on
/// first access via `ep9:stdio` (`node/tty.rs`).
#[inline(never)]
pub(super) fn stream_of<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    fd: i32,
) -> JsResult<Local<'s>> {
    let slot = match fd {
        0 => STREAM_0,
        1 => STREAM_1,
        _ => STREAM_2,
    };
    let existing = cx.dense_element(data, slot).unwrap_or(Local::undefined());
    if !existing.is_undefined() {
        return Ok(existing);
    }
    let stdio_rec = stdio_of(cx, data)?;
    let k = keep_of(cx, data)?;
    let fw = get(cx, k, stream_mod::FAST)?;
    let fw_state = cx.get_v(fw, "kState")?;
    set_slot(cx, data, FW_STATE, fw_state)?;
    let fw_file = cx.get_v(fw, "kFastFile")?;
    set_slot(cx, data, FW_FILE, fw_file)?;
    let fw_mask = cx.get_v(fw, "kFastMask")?;
    set_slot(cx, data, FW_MASK, fw_mask)?;
    let fw_ready = cx.get_v(fw, "kFastReady")?;
    set_slot(cx, data, FW_READY, fw_ready)?;
    let fw_write = cx.get_v(fw, "write")?;
    set_slot(cx, data, FW_WRITE, fw_write)?;

    let made = if fd == 0 {
        let f = cx.get_v(stdio_rec, "makeInput")?;
        cx.call(f, stdio_rec, &[])?
    } else {
        let f = cx.get_v(stdio_rec, "makeOutput")?;
        cx.call(f, stdio_rec, &[Local::int32(fd)])?
    };
    set_slot(cx, data, slot, made)?;
    if fd != 0 {
        let other_slot = if fd == 2 { OTHER_2 } else { OTHER_1 };
        if cx
            .dense_element(data, other_slot)
            .is_none_or(|v| v.is_undefined())
        {
            let q = make_quiet_record(cx, data, made)?;
            let quiet_slot = if fd == 2 { QUIET_2 } else { QUIET_1 };
            set_slot(cx, data, quiet_slot, q.into())?;
        }
    }
    Ok(made)
}

/// `[stream, stream._writableState, stream._writableState[kFastFile]?.own]`.
#[inline(never)]
fn make_quiet_record<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    stream: Local<'s>,
) -> JsResult<Local<'s, JsArray>> {
    let w = cx.get_v(stream, "_writableState")?;
    let k_fast_file = cx
        .dense_element(data, FW_FILE)
        .unwrap_or(Local::undefined());
    let own = if w.is_object() {
        let key = cx.to_property_key(k_fast_file)?;
        let ff = cx.get_v(w, key)?;
        if ff.is_object() {
            cx.get_v(ff, "own")?
        } else {
            Local::undefined()
        }
    } else {
        Local::undefined()
    };
    Ok(cx.new_record(&[stream, w, own]))
}

/// Returns the stream that `console` writes to for `fd` (1 or 2).
fn console_stream<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, fd: i32) -> JsResult<Local<'s>> {
    let other_slot = if fd == 2 { OTHER_2 } else { OTHER_1 };
    let other = cx
        .dense_element(data, other_slot)
        .unwrap_or(Local::undefined());
    if let Some(arr) = other.as_array() {
        return Ok(cx.dense_element(arr, 0).unwrap_or(Local::undefined()));
    }
    stream_of(cx, data, fd)
}

/// The getter of `process.stdout` (1) or `process.stderr` (2) is that of the runtime. True before `process` is made.
pub(in crate::node) fn own_stream(cx: &mut Cx<'_>, fd: i32) -> JsResult<bool> {
    let k = keep::of_global(cx)?;
    if keep::mods_get(cx, k, "node:process")?.is_none() {
        return Ok(true);
    }
    let f = keep::console_fn(cx, k)?;
    let Some(data) = f.as_function().and_then(|f| cx.closure_data(f).as_array()) else {
        return Ok(false);
    };
    let (name, getter) = match fd {
        2 => ("stderr", GET_STDERR),
        _ => ("stdout", GET_STDOUT),
    };
    let proc = proc_of(cx, data)?;
    let own = cx.dense_element(data, getter).unwrap_or(Local::undefined());
    let now = cx.get_own_property(proc, name)?.and_then(|d| d.get);
    Ok(now.is_some_and(|g| g.is_same_bits(&own)))
}

/// Checks if the program replaced `process.stdout`/`process.stderr` or `Writable.prototype.write`
/// before the console's first write to `fd`.
#[inline(never)]
fn bind<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, fd: i32) -> JsResult<()> {
    let proc = proc_of(cx, data)?;
    let (name, orig_getter_slot, other_slot, quiet_slot, bound_slot) = if fd == 2 {
        ("stderr", GET_STDERR, OTHER_2, QUIET_2, BOUND_2)
    } else {
        ("stdout", GET_STDOUT, OTHER_1, QUIET_1, BOUND_1)
    };
    let orig_get = cx
        .dense_element(data, orig_getter_slot)
        .unwrap_or(Local::undefined());
    let cur_get = cx.get_own_property(proc, name)?.and_then(|d| d.get);
    let getter_changed = !cur_get.is_some_and(|g| g.is_same_bits(&orig_get));

    let write_changed = if !getter_changed {
        let k = keep_of(cx, data)?;
        match keep::mods_get(cx, k, stream_mod::FAST)? {
            Some(fw) => {
                let f = cx.get_v(fw, "changed")?;
                let res = cx.call(f, fw, &[])?;
                cx.to_boolean(res)
            }
            None => false,
        }
    } else {
        false
    };

    if getter_changed || write_changed {
        let s = cx.get(proc, name)?;
        let holder = cx.new_record(&[s]);
        set_slot(cx, data, other_slot, holder.into())?;
        set_slot(cx, data, quiet_slot, Local::undefined())?;
    }
    // (a getter that throws is asked again at the next write)
    set_slot(cx, data, bound_slot, Local::boolean(true))?;
    Ok(())
}

/// `K.console(fd, known)`: returns bitmask (+1 direct write ok, +2 colorize).
pub(super) fn console_state<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let fd = uv::int(args.get(0));
    let known = uv::int(args.get(1));

    let (bound_slot, quiet_slot, other_slot) = if fd == 2 {
        (BOUND_2, QUIET_2, OTHER_2)
    } else {
        (BOUND_1, QUIET_1, OTHER_1)
    };
    let is_bound = cx
        .dense_element(data, bound_slot)
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if (known & 1) == 0 && !is_bound {
        bind(cx, data, fd)?;
    }

    let mut bits: i32 = 0;
    let mut stream_val = Local::undefined();
    let mut tty = false;

    let quiet = cx
        .dense_element(data, quiet_slot)
        .unwrap_or(Local::undefined());
    let other = cx
        .dense_element(data, other_slot)
        .unwrap_or(Local::undefined());

    if let Some(q) = quiet.as_array() {
        let s = cx.dense_element(q, 0).unwrap_or(Local::undefined());
        let w = cx.dense_element(q, 1).unwrap_or(Local::undefined());
        let own = cx.dense_element(q, 2).unwrap_or(Local::undefined());
        stream_val = s;

        let k_state = cx
            .dense_element(data, FW_STATE)
            .unwrap_or(Local::undefined());
        let k_mask = cx
            .dense_element(data, FW_MASK)
            .and_then(|v| v.as_int32())
            .unwrap_or(0);
        let k_ready = cx
            .dense_element(data, FW_READY)
            .and_then(|v| v.as_int32())
            .unwrap_or(0);
        let fw_write = cx
            .dense_element(data, FW_WRITE)
            .unwrap_or(Local::undefined());
        let ee_emit = cx
            .dense_element(data, EE_EMIT)
            .unwrap_or(Local::undefined());

        let state_key = cx.to_property_key(k_state)?;
        let st_val = cx.get_v(w, state_key)?;
        let st_bits = cx.to_int32(st_val)?;
        // Short-circuit in Node's exact order so a busy stream or replaced `write` never reads `_write`/`emit`.
        let quiet_ok = if (st_bits & k_mask) == k_ready {
            let s_write = cx.get_v(s, "write")?;
            if cx.is_strictly_equal(s_write, fw_write) {
                let s_own = cx.get_v(s, "_write")?;
                if cx.is_strictly_equal(s_own, own) {
                    let s_emit = cx.get_v(s, "emit")?;
                    cx.is_strictly_equal(s_emit, ee_emit)
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        if quiet_ok {
            let e = cx.get_v(s, "_events")?;
            let count = cx.get_v(s, "_eventsCount")?;
            let no_listeners = count.as_number() == Some(0.0)
                || (cx.get_v(e, "error")?.is_undefined()
                    && cx.get_v(e, "drain")?.is_undefined()
                    && cx.get_v(e, "close")?.is_undefined());
            if no_listeners {
                bits = 1;
            }
        }
        let is_tty = cx.get_v(s, "isTTY")?;
        tty = cx.to_boolean(is_tty);
    } else if let Some(arr) = other.as_array() {
        let s = cx.dense_element(arr, 0).unwrap_or(Local::undefined());
        stream_val = s;
        if !s.is_undefined_or_null() {
            let is_tty = cx.get_v(s, "isTTY")?;
            tty = cx.to_boolean(is_tty);
        }
    } else {
        bits = 1;
        tty = (known & 2) != 0;
    }

    let proc = proc_of(cx, data)?;
    let env = cx.get(proc, "env")?;
    let env_proxy = cx
        .dense_element(data, ENV_PROXY)
        .unwrap_or(Local::undefined());
    let has_force = if env.is_same_bits(&env_proxy) {
        cx.dense_element(data, FORCED)
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    } else {
        !cx.get_v(env, "FORCE_COLOR")?.is_undefined()
    };

    let k = keep_of(cx, data)?;
    if has_force {
        let colors = get(cx, k, stdio::COLORS)?;
        let f = cx.get_v(colors, "getColorDepth")?;
        let depth = cx.call(f, colors, &[])?;
        if cx.to_number(depth)? > 2.0 {
            bits += 2;
        }
    } else if tty {
        if stream_val.is_undefined() {
            stream_val = get(cx, k, stdio::COLORS)?;
        }
        let f = cx.get_v(stream_val, "getColorDepth")?;
        if !f.is_callable() {
            bits += 2;
        } else {
            let depth = cx.call(f, stream_val, &[])?;
            if cx.to_number(depth)? > 2.0 {
                bits += 2;
            }
        }
    }
    Ok(Local::int32(bits))
}

/// `K.hooks.stream(id, kind, val, data)`.
pub(super) fn hook_stream<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let rec = stdio_of(cx, data)?;
    let f = cx.get_v(rec, "event")?;
    cx.call(
        f,
        rec,
        &[args.get(0), args.get(1), args.get(2), args.get(3)],
    )?;
    Ok(Local::undefined())
}

/// `K.hooks.console(fd, text)`.
pub(super) fn hook_console<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let fd = uv::int(args.get(0));
    let text = args.get(1);
    let rec = stdio_of(cx, data)?;
    let s = console_stream(cx, data, fd)?;
    let f = cx.get_v(rec, "consoleWrite")?;
    cx.call(f, rec, &[s, text])?;
    Ok(Local::undefined())
}

/// `K.hooks.handOver()`.
pub(super) fn hook_hand_over<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    for slot in [STREAM_1, STREAM_2] {
        let s = cx.dense_element(data, slot).unwrap_or(Local::undefined());
        if !s.is_undefined() {
            let rec = stdio_of(cx, data)?;
            let f = cx.get_v(rec, "handOver")?;
            cx.call(f, rec, &[s])?;
        }
    }
    Ok(Local::undefined())
}

/// `K.hooks.clear()` (`console.clear()`).
pub(super) fn hook_clear<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let s = console_stream(cx, data, 1)?;
    let is_tty = cx.get_v(s, "isTTY")?;
    if !cx.to_boolean(is_tty) {
        return Ok(Local::undefined());
    }
    let proc = proc_of(cx, data)?;
    let env = cx.get(proc, "env")?;
    let term = cx.get_v(env, "TERM")?;
    if term.is_string() && cx.to_rust_string(term)? == "dumb" {
        return Ok(Local::undefined());
    }
    let k = keep_of(cx, data)?;
    let rl = get(cx, k, "node:readline")?;
    let cursor_to = cx.get_v(rl, "cursorTo")?;
    cx.call(cursor_to, rl, &[s, Local::int32(0), Local::int32(0)])?;
    let clear_down = cx.get_v(rl, "clearScreenDown")?;
    cx.call(clear_down, rl, &[s])?;
    Ok(Local::undefined())
}

/// Getter body for `process.stdin` (0), `process.stdout` (1), and `process.stderr` (2).
pub(super) fn stream_get_steps<'s, const FD: i32>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    stream_of(cx, data, FD)
}
