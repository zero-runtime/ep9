//! `process.report` (port of node v24.22.1's `lib/internal/process/report.js`).

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, PropAttrs};

use super::super::buffer::check::host_of;
use super::super::errors::{self, Code, validate};
use super::super::{get, shared, signals, stdio, sys, uv};
use super::{data_of, keep_of, proc_of, push_idx, put_nums, put_prop, put_props, set_slot};
use crate::keep;

const FILE: &str = "node:internal/process/report";

/// Slots in the `report` state record (`rstate`).
const R_PROC_DATA: u64 = 0;
const R_DIR: u64 = 1;
const R_FILE: u64 = 2;
const R_COMPACT: u64 = 3;
const R_EXCLUDE_NET: u64 = 4;
const R_SIGNAL: u64 = 5;
const R_ON_FATAL: u64 = 6;
const R_ON_SIGNAL: u64 = 7;
const R_ON_UNCAUGHT: u64 = 8;
const R_EXCLUDE_ENV: u64 = 9;
const R_COUNT: u64 = 10;
const R_SIG_HANDLER: u64 = 11;
const R_SLOTS: usize = 12;

fn report_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("writeReport", 2, write_report).attrs(all);
    t.method("getReport", 1, get_report).attrs(all);
    t.accessor("directory", get_slot::<R_DIR>, set_str::<R_DIR>)
        .enumerable();
    t.accessor("filename", get_slot::<R_FILE>, set_str::<R_FILE>)
        .enumerable();
    t.accessor("compact", get_slot::<R_COMPACT>, set_bool::<R_COMPACT>)
        .enumerable();
    t.accessor(
        "excludeNetwork",
        get_slot::<R_EXCLUDE_NET>,
        set_bool::<R_EXCLUDE_NET>,
    )
    .enumerable();
    t.accessor("signal", get_slot::<R_SIGNAL>, set_signal)
        .enumerable();
    t.accessor(
        "reportOnFatalError",
        get_slot::<R_ON_FATAL>,
        set_not_yet::<R_ON_FATAL>,
    )
    .enumerable();
    t.accessor(
        "reportOnSignal",
        get_slot::<R_ON_SIGNAL>,
        set_report_on_signal,
    )
    .enumerable();
    t.accessor(
        "reportOnUncaughtException",
        get_slot::<R_ON_UNCAUGHT>,
        set_not_yet::<R_ON_UNCAUGHT>,
    )
    .enumerable();
    t.accessor(
        "excludeEnv",
        get_slot::<R_EXCLUDE_ENV>,
        set_bool::<R_EXCLUDE_ENV>,
    )
    .enumerable();
}

/// Creates the `process.report` object lazily on first read of `process.report`.
#[inline(never)]
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    proc_data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsObject>> {
    let empty = cx.new_string("")?;
    let sig = cx.new_string("SIGUSR2")?;
    let items: [Local<'s>; R_SLOTS] = [
        proc_data.into(),      // 0: R_PROC_DATA
        empty.into(),          // 1: R_DIR
        empty.into(),          // 2: R_FILE
        Local::boolean(false), // 3: R_COMPACT
        Local::boolean(false), // 4: R_EXCLUDE_NET
        sig.into(),            // 5: R_SIGNAL
        Local::boolean(false), // 6: R_ON_FATAL
        Local::boolean(false), // 7: R_ON_SIGNAL
        Local::boolean(false), // 8: R_ON_UNCAUGHT
        Local::boolean(false), // 9: R_EXCLUDE_ENV
        Local::int32(0),       // 10: R_COUNT
        Local::undefined(),    // 11: R_SIG_HANDLER
    ];
    let rstate = cx.new_record(&items);
    let handler = cx.new_builtin_closure(signal_handler, "signalHandler", 1, rstate);
    set_slot(cx, rstate, R_SIG_HANDLER, handler.into())?;

    let report = cx.new_object();
    cx.define_host_members(report, report_table, rstate)?;
    Ok(report)
}

fn rstate_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    data_of(cx, args)
}

fn proc_data_of<'s>(cx: &mut Cx<'s>, rstate: Local<'s, JsArray>) -> JsResult<Local<'s, JsArray>> {
    cx.dense_element(rstate, R_PROC_DATA)
        .and_then(|v| v.as_array())
        .ok_or_else(|| cx.throw_type_error("ep9_rt: report has no process record"))
}

#[inline(never)]
fn get_rslot<'s>(cx: &mut Cx<'s>, args: Args<'s>, slot: u64) -> JsResult<Local<'s>> {
    let rstate = rstate_of(cx, &args)?;
    Ok(cx.dense_element(rstate, slot).unwrap_or(Local::undefined()))
}

fn get_slot<'s, const SLOT: u64>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_rslot(cx, args, SLOT)
}

#[inline(never)]
fn set_rstr<'s>(cx: &mut Cx<'s>, args: Args<'s>, slot: u64, name: &str) -> JsResult<Local<'s>> {
    let rstate = rstate_of(cx, &args)?;
    let v = args.get(0);
    validate::string(cx, v, name.into())?;
    set_slot(cx, rstate, slot, v)?;
    Ok(Local::undefined())
}

fn set_str<'s, const SLOT: u64>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_rstr(
        cx,
        args,
        SLOT,
        if SLOT == R_DIR {
            "directory"
        } else {
            "filename"
        },
    )
}

#[inline(never)]
fn set_rbool<'s>(cx: &mut Cx<'s>, args: Args<'s>, slot: u64, name: &str) -> JsResult<Local<'s>> {
    let rstate = rstate_of(cx, &args)?;
    let v = args.get(0);
    validate::boolean(cx, v, name.into())?;
    set_slot(cx, rstate, slot, v)?;
    Ok(Local::undefined())
}

fn set_bool<'s, const SLOT: u64>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = match SLOT {
        R_COMPACT => "compact",
        R_EXCLUDE_NET => "excludeNetwork",
        _ => "excludeEnv",
    };
    set_rbool(cx, args, SLOT, name)
}

#[inline(never)]
fn set_rnot_yet<'s>(cx: &mut Cx<'s>, args: Args<'s>, slot: u64, name: &str) -> JsResult<Local<'s>> {
    let rstate = rstate_of(cx, &args)?;
    let v = args.get(0);
    validate::boolean(cx, v, "trigger".into())?;
    if v.as_bool() == Some(true) {
        return Err(errors::throw_not_built(cx, name));
    }
    set_slot(cx, rstate, slot, v)?;
    Ok(Local::undefined())
}

fn set_not_yet<'s, const SLOT: u64>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_rnot_yet(
        cx,
        args,
        SLOT,
        if SLOT == R_ON_FATAL {
            "process.report.reportOnFatalError = true"
        } else {
            "process.report.reportOnUncaughtException = true"
        },
    )
}

fn set_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rstate = rstate_of(cx, &args)?;
    let v = args.get(0);
    validate::string(cx, v, "signal".into())?;
    let sig = cx.to_rust_string(v)?;
    if signals::lookup(&sig).is_none() {
        let upper = sig.to_ascii_uppercase();
        let note = if signals::lookup(&upper).is_some() {
            format!("{sig} (signals must use all capital letters)")
        } else {
            sig
        };
        let note_js = cx.new_string(&note)?;
        return Err(errors::throw_unknown_signal(cx, note_js.into()));
    }
    let old_sig = cx
        .dense_element(rstate, R_SIGNAL)
        .unwrap_or(Local::undefined());
    let handler = cx
        .dense_element(rstate, R_SIG_HANDLER)
        .unwrap_or(Local::undefined());
    let pd = proc_data_of(cx, rstate)?;
    let proc = proc_of(cx, pd)?;
    let remove = cx.get(proc, "removeListener")?;
    cx.call(remove, proc, &[old_sig, handler])?;
    set_slot(cx, rstate, R_SIGNAL, v)?;
    watch_signal(cx, rstate)?;
    Ok(Local::undefined())
}

fn set_report_on_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rstate = rstate_of(cx, &args)?;
    let v = args.get(0);
    validate::boolean(cx, v, "trigger".into())?;
    set_slot(cx, rstate, R_ON_SIGNAL, v)?;
    watch_signal(cx, rstate)?;
    Ok(Local::undefined())
}

fn watch_signal<'s>(cx: &mut Cx<'s>, rstate: Local<'s, JsArray>) -> JsResult<()> {
    let sig = cx
        .dense_element(rstate, R_SIGNAL)
        .unwrap_or(Local::undefined());
    let handler = cx
        .dense_element(rstate, R_SIG_HANDLER)
        .unwrap_or(Local::undefined());
    let pd = proc_data_of(cx, rstate)?;
    let proc = proc_of(cx, pd)?;
    let remove = cx.get(proc, "removeListener")?;
    cx.call(remove, proc, &[sig, handler])?;
    if cx
        .dense_element(rstate, R_ON_SIGNAL)
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        let on = cx.get(proc, "on")?;
        cx.call(on, proc, &[sig, handler])?;
    }
    Ok(())
}

fn signal_handler<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rstate = rstate_of(cx, &args)?;
    let event = cx.to_rust_string(args.get(0))?;
    let _ = write_report_inner(cx, rstate, &event, "Signal", None, Local::undefined())?;
    Ok(Local::undefined())
}

/// `process.report.writeReport([file][, err])`.
fn write_report<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rstate = rstate_of(cx, &args)?;
    let mut file = args.get(0);
    let mut err = args.get(1);
    if file.is_object() && !file.is_callable() {
        err = file;
        file = Local::undefined();
    } else if !file.is_undefined() {
        validate::string(cx, file, "file".into())?;
    }
    if err.is_undefined() {
        err = synthetic_error(cx, args.callee().into())?;
    } else {
        validate::object(cx, err, "err".into(), 0)?;
    }
    let file_str = if file.is_string() {
        Some(cx.to_rust_string(file)?)
    } else {
        None
    };
    let name = write_report_inner(
        cx,
        rstate,
        "JavaScript API",
        "API",
        file_str.as_deref(),
        err,
    )?;
    Ok(cx.new_string(&name)?.into())
}

/// `process.report.getReport([err])`.
fn get_report<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rstate = rstate_of(cx, &args)?;
    let mut err = args.get(0);
    if err.is_undefined() {
        err = synthetic_error(cx, args.callee().into())?;
    } else {
        validate::object(cx, err, "err".into(), 0)?;
    }
    let report = make_report(
        cx,
        rstate,
        "JavaScript API",
        "GetReport",
        Local::null(),
        err,
    )?;
    let text = json_stringify(cx, report.into(), None)?;
    let pd = proc_data_of(cx, rstate)?;
    let k = keep_of(cx, pd)?;
    let parse = keep::json_parse(cx, k)?;
    cx.call(parse, Local::undefined(), &[text])
}

/// Synthetic error for `getReport()` / `writeReport()` without an explicit error argument.
fn synthetic_error<'s>(cx: &mut Cx<'s>, omit: Local<'s>) -> JsResult<Local<'s>> {
    let msg = cx.new_string(Code::Synthetic.text())?;
    let e = errors::new_error(cx, Code::Synthetic, msg)?;
    cx.capture_stack_trace(e, omit)?;
    Ok(e.into())
}

/// Calls primordial `JSON.stringify(val, null, space)`.
fn json_stringify<'s>(cx: &mut Cx<'s>, val: Local<'s>, space: Option<i32>) -> JsResult<Local<'s>> {
    let Some(stringify_fn) = host_of(IntrinsicId::Json, "stringify") else {
        let json = cx.intrinsic(IntrinsicId::Json);
        let f = cx.get(json, "stringify")?;
        return match space {
            Some(n) => cx.call(f, json, &[val, Local::null(), Local::int32(n)]),
            None => cx.call(f, json, &[val]),
        };
    };
    let f = cx.new_builtin_closure(stringify_fn, "stringify", 3, Local::undefined());
    match space {
        Some(n) => cx.call(
            f,
            Local::undefined(),
            &[val, Local::null(), Local::int32(n)],
        ),
        None => cx.call(f, Local::undefined(), &[val]),
    }
}

/// Converts milliseconds since the Unix epoch into `(year, month, day, hour, minute, second)`.
/// Uses Howard Hinnant's civil-from-days algorithm (proleptic Gregorian calendar).
fn civil_from_ms(ms: i64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = ms.div_euclid(1_000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = y + i64::from(m <= 2);
    (year, m, d, hour, minute, second)
}

fn now_ms_and_local(cx: &mut Cx<'_>) -> (i64, (i64, u32, u32, u32, u32, u32)) {
    let epoch_ms = (cx.now_epoch_ns() / 1_000_000) as i64;
    let local_offset = cx.local_tz_offset_ms(epoch_ms as f64, true) as i64;
    (epoch_ms, civil_from_ms(epoch_ms + local_offset))
}

fn push_pad(out: &mut String, val: i64, width: usize) {
    let s = val.to_string();
    for _ in s.len()..width {
        out.push('0');
    }
    out.push_str(&s);
}

fn report_name<'s>(cx: &mut Cx<'s>, rstate: Local<'s, JsArray>) -> JsResult<String> {
    let (_, (y, m, d, hh, mm, ss)) = now_ms_and_local(cx);
    let next = cx
        .dense_element(rstate, R_COUNT)
        .and_then(|v| v.as_int32())
        .unwrap_or(0)
        + 1;
    set_slot(cx, rstate, R_COUNT, Local::int32(next))?;
    let pd = proc_data_of(cx, rstate)?;
    let proc = proc_of(cx, pd)?;
    let pid_v = cx.get(proc, "pid")?;
    let pid = cx.to_rust_string(pid_v)?;
    let mut out = String::with_capacity(48);
    out.push_str("report.");
    push_pad(&mut out, y, 4);
    push_pad(&mut out, i64::from(m), 2);
    push_pad(&mut out, i64::from(d), 2);
    out.push('.');
    push_pad(&mut out, i64::from(hh), 2);
    push_pad(&mut out, i64::from(mm), 2);
    push_pad(&mut out, i64::from(ss), 2);
    out.push('.');
    out.push_str(&pid);
    out.push_str(".0.");
    push_pad(&mut out, i64::from(next), 3);
    out.push_str(".json");
    Ok(out)
}

#[inline(never)]
fn write_report_inner<'s>(
    cx: &mut Cx<'s>,
    rstate: Local<'s, JsArray>,
    event: &str,
    trigger: &str,
    file: Option<&str>,
    err: Local<'s>,
) -> JsResult<String> {
    let setting_file = cx.to_rust_string(
        cx.dense_element(rstate, R_FILE)
            .unwrap_or(Local::undefined()),
    )?;
    let name = match file {
        Some(f) if !f.is_empty() => f.to_owned(),
        _ if !setting_file.is_empty() => setting_file,
        _ => report_name(cx, rstate)?,
    };
    let name_js = cx.new_string(&name)?;
    let report = make_report(cx, rstate, event, trigger, name_js.into(), err)?;
    let compact = cx
        .dense_element(rstate, R_COMPACT)
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let text_js = json_stringify(cx, report.into(), Some(if compact { 0 } else { 2 }))?;
    let mut text = cx.to_rust_string(text_js)?;
    text.push('\n');

    if name == "stdout" || name == "stderr" {
        let fd = if name == "stdout" { 1 } else { 2 };
        let rt = shared(cx)?;
        let _ = stdio::write_file_now(&rt, fd, text.as_bytes());
        return Ok(name);
    }

    let dir = cx.to_rust_string(
        cx.dense_element(rstate, R_DIR)
            .unwrap_or(Local::undefined()),
    )?;
    let path = if dir.is_empty() {
        name.clone()
    } else {
        let mut p = dir.clone();
        p.push(if cfg!(windows) { '\\' } else { '/' });
        p.push_str(&name);
        p
    };
    let mut line = String::from("\nWriting Node.js report to file: ");
    line.push_str(&name);
    sys::raw_debug_line(cx, &line)?;
    let pd = proc_data_of(cx, rstate)?;
    let k = keep_of(cx, pd)?;
    let write_res: JsResult<()> = (|| {
        let fs_mod = get(cx, k, "node:fs")?;
        let write_sync = cx.get_v(fs_mod, "writeFileSync")?;
        let path_js = cx.new_string(&path)?;
        let body_js = cx.new_string(&text)?;
        cx.call(write_sync, fs_mod, &[path_js.into(), body_js.into()])?;
        Ok(())
    })();
    if let Err(t) = write_res {
        let e = cx.catch_exception(t)?;
        let errno_v = cx.get_v(e, "errno")?;
        let errno = -cx.to_number(errno_v)?;
        let mut fail = String::from("\nFailed to open Node.js report file: ");
        fail.push_str(&name);
        if !dir.is_empty() {
            fail.push_str(" directory: ");
            fail.push_str(&dir);
        }
        fail.push_str(" (errno: ");
        fail.push_str(&errno.to_string());
        fail.push(')');
        sys::raw_debug_line(cx, &fail)?;
        return Ok(String::new());
    }
    sys::raw_debug_line(cx, "Node.js report completed")?;
    Ok(name)
}

#[inline(never)]
fn put_cpu_stats<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    user: f64,
    system: f64,
    seconds: f64,
) -> JsResult<()> {
    put_nums(
        cx,
        o,
        &[
            ("userCpuSeconds", user / 1e6),
            ("kernelCpuSeconds", system / 1e6),
            ("cpuConsumptionPercent", ((user + system) / 1e4) / seconds),
            ("userCpuConsumptionPercent", (user / 1e4) / seconds),
            ("kernelCpuConsumptionPercent", (system / 1e4) / seconds),
        ],
    )
}

#[inline(never)]
fn copy_own_enumerable_into<'s>(
    cx: &mut Cx<'s>,
    src: Local<'s>,
    dst: Local<'s, JsObject>,
) -> JsResult<()> {
    if let Some(src_obj) = src.as_object() {
        let keys = cx.own_property_keys(src_obj)?;
        let len = cx.array_length(keys).unwrap_or(0);
        for i in 0..len {
            cx.poll_interrupt()?;
            let key = cx.get_index(keys, i)?;
            let pk = cx.to_property_key(key)?;
            if let Some(d) = cx.get_own_property(src_obj, pk)?
                && d.enumerable == Some(true)
            {
                let v = cx.get(src_obj, pk)?;
                cx.create_data_property_or_throw(dst, pk, v)?;
            }
        }
    }
    Ok(())
}

fn copy_own_enumerable<'s>(cx: &mut Cx<'s>, src: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let dst = cx.new_object();
    copy_own_enumerable_into(cx, src, dst)?;
    Ok(dst)
}

#[inline(never)]
fn javascript_stack<'s>(cx: &mut Cx<'s>, err: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let stack_val = if err.is_undefined_or_null() {
        Local::undefined()
    } else {
        cx.get_v(err, "stack")?
    };
    let out = cx.new_object();
    if let Some(s) = stack_val.as_string() {
        let text = cx.to_rust_string(s)?;
        let mut lines = text.split('\n');
        let first = lines.next().unwrap_or_default();
        let msg = cx.new_string(first)?;
        let stack_arr = cx.new_array();
        for (i, line) in (0u64..).zip(lines) {
            cx.poll_interrupt()?;
            let trimmed = cx.new_string(line.trim())?;
            push_idx(cx, stack_arr, i, trimmed.into())?;
        }
        let props = cx.new_object();
        if let Some(err_obj) = err.as_object() {
            let keys = cx.own_property_keys(err_obj)?;
            let len = cx.array_length(keys).unwrap_or(0);
            for i in 0..len {
                cx.poll_interrupt()?;
                let key = cx.get_index(keys, i)?;
                if !key.is_string() {
                    continue;
                }
                let pk = cx.to_property_key(key)?;
                if let Some(d) = cx.get_own_property(err_obj, pk)?
                    && d.enumerable == Some(true)
                {
                    let converted: JsResult<Option<Local<'s>>> = (|| {
                        let v = cx.get(err_obj, pk)?;
                        if v.is_symbol() {
                            return Ok(None);
                        }
                        Ok(Some(cx.to_string(v)?.into()))
                    })();
                    match converted {
                        Ok(Some(vs)) => cx.create_data_property_or_throw(props, pk, vs)?,
                        Ok(None) => {}
                        Err(t) => {
                            // Propagate isolate termination; skip unprintable or throwing fields.
                            let _ = cx.catch_exception(t)?;
                        }
                    }
                }
            }
        }
        put_props(
            cx,
            out,
            &[
                ("message", msg.into()),
                ("stack", stack_arr.into()),
                ("errorProperties", props.into()),
            ],
        )?;
        return Ok(out);
    }
    let msg = cx.new_string("No stack.")?;
    let arr = cx.new_array();
    let unavail = cx.new_string("Unavailable.")?;
    push_idx(cx, arr, 0, unavail.into())?;
    let props = cx.new_object();
    put_props(
        cx,
        out,
        &[
            ("message", msg.into()),
            ("stack", arr.into()),
            ("errorProperties", props.into()),
        ],
    )?;
    Ok(out)
}

#[inline(never)]
fn flatten_network_interfaces<'s>(
    cx: &mut Cx<'s>,
    os_mod: Local<'s>,
) -> JsResult<Local<'s, JsArray>> {
    let f = cx.get_v(os_mod, "networkInterfaces")?;
    let table = cx.call(f, os_mod, &[])?;
    let all = cx.new_array();
    let mut out_idx: u64 = 0;
    if let Some(table_obj) = table.as_object() {
        let keys = cx.own_property_keys(table_obj)?;
        let klen = cx.array_length(keys).unwrap_or(0);
        for i in 0..klen {
            cx.poll_interrupt()?;
            let name = cx.get_index(keys, i)?;
            if !name.is_string() {
                continue;
            }
            let pk = cx.to_property_key(name)?;
            if let Some(d) = cx.get_own_property(table_obj, pk)?
                && d.enumerable == Some(true)
                && let Some(list) = cx.get(table_obj, pk)?.as_object()
            {
                let raw_len = cx.get(list, "length")?;
                let llen = cx.to_uint32(raw_len)?;
                for j in 0..u64::from(llen) {
                    cx.poll_interrupt()?;
                    let item = cx.get_index(list, j)?;
                    let entry = cx.new_object();
                    put_prop(cx, entry, "name", name)?;
                    for prop in ["internal", "mac", "address", "netmask", "family"] {
                        let v = cx.get_v(item, prop)?;
                        put_prop(cx, entry, prop, v)?;
                    }
                    let scope = cx.get_v(item, "scopeid")?;
                    if !scope.is_undefined() {
                        put_prop(cx, entry, "scopeid", scope)?;
                    }
                    push_idx(cx, all, out_idx, entry.into())?;
                    out_idx += 1;
                }
            }
        }
    }
    Ok(all)
}

#[inline(never)]
fn make_report<'s>(
    cx: &mut Cx<'s>,
    rstate: Local<'s, JsArray>,
    event: &str,
    trigger: &str,
    filename: Local<'s>,
    err: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let proc_data = proc_data_of(cx, rstate)?;
    let k = keep_of(cx, proc_data)?;
    let proc = proc_of(cx, proc_data)?;
    let os_mod = get(cx, k, "node:os")?;

    let (epoch_ms, local_dt) = now_ms_and_local(cx);
    let (y, m, d, hh, mm, ss) = if cfg!(windows) {
        civil_from_ms(epoch_ms)
    } else {
        local_dt
    };
    let mut dump_time = String::with_capacity(20);
    push_pad(&mut dump_time, y, 4);
    dump_time.push('-');
    push_pad(&mut dump_time, i64::from(m), 2);
    dump_time.push('-');
    push_pad(&mut dump_time, i64::from(d), 2);
    dump_time.push('T');
    push_pad(&mut dump_time, i64::from(hh), 2);
    dump_time.push(':');
    push_pad(&mut dump_time, i64::from(mm), 2);
    dump_time.push(':');
    push_pad(&mut dump_time, i64::from(ss), 2);
    dump_time.push('Z');
    let dump_ts = epoch_ms.to_string();

    let mem = ep9_os::memory();
    let (heap, external) = cx.heap_bytes();
    let usage = match ep9_os::usage() {
        Ok(u) => u,
        Err(e) => {
            return Err(errors::throw_uv_exception(
                cx,
                uv::of(&e).1,
                "uv_getrusage",
                None,
                None,
            ));
        }
    };
    let rss_val = match ep9_os::resident_memory() {
        Ok(n) => n as f64,
        Err(e) => {
            return Err(errors::throw_uv_exception(
                cx,
                uv::of(&e).1,
                "uv_resident_set_memory",
                None,
                None,
            ));
        }
    };
    let (thr_user, thr_sys) = match ep9_os::thread_time() {
        Ok(pair) => pair,
        Err(e) => {
            return Err(errors::throw_uv_exception(
                cx,
                uv::of(&e).1,
                "uv_getrusage_thread",
                None,
                None,
            ));
        }
    };

    let uptime_fn = cx.get(proc, "uptime")?;
    let uptime_val = cx.call(uptime_fn, proc, &[])?;
    let seconds = cx.to_number(uptime_val)?;

    // ---- header ----
    let header = cx.new_object();
    let event_js = cx.new_string(event)?;
    let trigger_js = cx.new_string(trigger)?;
    let dump_time_js = cx.new_string(&dump_time)?;
    let dump_ts_js = cx.new_string(&dump_ts)?;
    let pid = cx.get(proc, "pid")?;
    let cwd_fn = cx.get(proc, "cwd")?;
    let cwd = cx.call(cwd_fn, proc, &[])?;

    // commandLine: built from runtime's stored execPath, worker execArgv, and argv[1..] (matching
    // Node's C++ command line and avoiding user-replaced sparse array lengths).
    let (exec_path_s, exec_argv_list, argv_rest) = {
        let rt = shared(cx)?;
        (
            rt.proc.exec_path.clone(),
            rt.workers.exec_argv().to_vec(),
            rt.proc.argv.get(1..).unwrap_or_default().to_vec(),
        )
    };
    let cmd_line = cx.new_array();
    let mut cmd_i: u64 = 0;
    let exec_path = cx.new_string(&exec_path_s)?;
    push_idx(cx, cmd_line, cmd_i, exec_path.into())?;
    cmd_i += 1;
    for arg in exec_argv_list.iter().chain(argv_rest.iter()) {
        cx.poll_interrupt()?;
        let s = cx.new_string(arg)?;
        push_idx(cx, cmd_line, cmd_i, s.into())?;
        cmd_i += 1;
    }

    let version = cx.get(proc, "version")?;
    put_props(
        cx,
        header,
        &[
            ("reportVersion", Local::int32(5)),
            ("event", event_js.into()),
            ("trigger", trigger_js.into()),
            ("filename", filename),
            ("dumpEventTime", dump_time_js.into()),
            ("dumpEventTimeStamp", dump_ts_js.into()),
            ("processId", pid),
            ("threadId", Local::int32(0)),
            ("cwd", cwd),
            ("commandLine", cmd_line.into()),
            ("nodejsVersion", version),
        ],
    )?;
    if let Some(glibc) = ep9_os::glibc_version() {
        let g = cx.new_string(&glibc)?;
        put_prop(cx, header, "glibcVersionRuntime", g.into())?;
    }
    let arch = cx.get(proc, "arch")?;
    let plat = cx.get(proc, "platform")?;
    let raw_versions = cx.get(proc, "versions")?;
    let comp_versions = copy_own_enumerable(cx, raw_versions)?;
    let raw_release = cx.get(proc, "release")?;
    let release = copy_own_enumerable(cx, raw_release)?;
    put_props(
        cx,
        header,
        &[
            ("wordSize", Local::int32(64)),
            ("arch", arch),
            ("platform", plat),
            ("componentVersions", comp_versions.into()),
            ("release", release.into()),
        ],
    )?;

    for (hkey, okey) in [
        ("osName", "type"),
        ("osRelease", "release"),
        ("osVersion", "version"),
        ("osMachine", "machine"),
    ] {
        let f = cx.get_v(os_mod, okey)?;
        let v = cx.call(f, os_mod, &[])?;
        put_prop(cx, header, hkey, v)?;
    }

    // cpus
    let cpus_fn = cx.get_v(os_mod, "cpus")?;
    let raw_cpus = cx.call(cpus_fn, os_mod, &[])?;
    let cpus_out = cx.new_array();
    if let Some(raw_obj) = raw_cpus.as_object() {
        let raw_len = cx.get(raw_obj, "length")?;
        let len = cx.to_uint32(raw_len)?;
        for i in 0..u64::from(len) {
            cx.poll_interrupt()?;
            let item = cx.get_index(raw_obj, i)?;
            let c = cx.new_object();
            let model = cx.get_v(item, "model")?;
            let speed = cx.get_v(item, "speed")?;
            put_props(cx, c, &[("model", model), ("speed", speed)])?;
            let times = cx.get_v(item, "times")?;
            copy_own_enumerable_into(cx, times, c)?;
            push_idx(cx, cpus_out, i, c.into())?;
        }
    }
    put_prop(cx, header, "cpus", cpus_out.into())?;

    let exclude_net = cx
        .dense_element(rstate, R_EXCLUDE_NET)
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !exclude_net {
        let ni = flatten_network_interfaces(cx, os_mod)?;
        put_prop(cx, header, "networkInterfaces", ni.into())?;
    }
    let host_fn = cx.get_v(os_mod, "hostname")?;
    let host = cx.call(host_fn, os_mod, &[])?;
    put_prop(cx, header, "host", host)?;

    // ---- javascriptStack ----
    let js_stack = javascript_stack(cx, err)?;

    // ---- javascriptHeap ----
    let js_heap = cx.new_object();
    put_nums(
        cx,
        js_heap,
        &[
            ("totalMemory", heap as f64),
            ("totalCommittedMemory", heap as f64),
            ("usedMemory", heap as f64),
            ("externalMemory", external as f64),
        ],
    )?;
    let heap_spaces = cx.new_object();
    put_prop(cx, js_heap, "heapSpaces", heap_spaces.into())?;

    // ---- resourceUsage ----
    let res = cx.new_object();
    put_nums(
        cx,
        res,
        &[
            ("free_memory", mem.free as f64),
            ("total_memory", mem.total as f64),
            ("rss", rss_val),
        ],
    )?;
    if mem.constrained != 0 {
        put_prop(
            cx,
            res,
            "constrained_memory",
            Local::number(mem.constrained as f64),
        )?;
    }
    put_prop(
        cx,
        res,
        "available_memory",
        Local::number(mem.available as f64),
    )?;
    put_cpu_stats(
        cx,
        res,
        usage.user_us as f64,
        usage.system_us as f64,
        seconds,
    )?;
    let page_faults = cx.new_object();
    put_nums(
        cx,
        page_faults,
        &[
            ("IORequired", usage.major_faults as f64),
            ("IONotRequired", usage.minor_faults as f64),
        ],
    )?;
    let fs_act = cx.new_object();
    put_nums(
        cx,
        fs_act,
        &[
            ("reads", usage.fs_reads as f64),
            ("writes", usage.fs_writes as f64),
        ],
    )?;
    put_props(
        cx,
        res,
        &[
            ("maxRss", Local::number((usage.max_rss_kib as f64) * 1024.0)),
            ("pageFaults", page_faults.into()),
            ("fsActivity", fs_act.into()),
        ],
    )?;

    let uv_cpu = cx.new_object();
    put_cpu_stats(cx, uv_cpu, thr_user as f64, thr_sys as f64, seconds)?;

    // ---- assemble report ----
    let report = cx.new_object();
    let native_stack = cx.new_array();
    let libuv = cx.new_array();
    let workers = cx.new_array();
    put_props(
        cx,
        report,
        &[
            ("header", header.into()),
            ("javascriptStack", js_stack.into()),
            ("javascriptHeap", js_heap.into()),
            ("nativeStack", native_stack.into()),
            ("resourceUsage", res.into()),
            ("uvthreadResourceUsage", uv_cpu.into()),
            ("libuv", libuv.into()),
            ("workers", workers.into()),
        ],
    )?;

    let exclude_env = cx
        .dense_element(rstate, R_EXCLUDE_ENV)
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !exclude_env {
        let raw_env = cx.get(proc, "env")?;
        let env_copy = copy_own_enumerable(cx, raw_env)?;
        put_prop(cx, report, "environmentVariables", env_copy.into())?;
    }

    #[cfg(not(windows))]
    {
        let user_limits = cx.new_object();
        let unlim = cx.new_string("unlimited")?;
        for (name, soft, hard) in ep9_os::limits() {
            let entry = cx.new_object();
            let s: Local<'s> = match soft {
                Some(n) => Local::number(n as f64),
                None => unlim.into(),
            };
            let h: Local<'s> = match hard {
                Some(n) => Local::number(n as f64),
                None => unlim.into(),
            };
            put_props(cx, entry, &[("soft", s), ("hard", h)])?;
            put_prop(cx, user_limits, name, entry.into())?;
        }
        put_prop(cx, report, "userLimits", user_limits.into())?;
    }

    let shared_objs = cx.new_array();
    for (i, s) in (0u64..).zip(ep9_os::shared_objects()) {
        cx.poll_interrupt()?;
        let v = cx.new_string(&s)?;
        push_idx(cx, shared_objs, i, v.into())?;
    }
    put_prop(cx, report, "sharedObjects", shared_objs.into())?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::civil_from_ms;

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_ms(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil_from_ms(951_782_400_000), (2000, 2, 29, 0, 0, 0));
        assert_eq!(civil_from_ms(1_798_459_200_000), (2026, 12, 28, 12, 0, 0));
    }
}
