//! The remaining `process` methods, lazy properties, `finalization`, `allowedNodeEnvironmentFlags`,
//! `config`, `release`, and `UnhandledPromiseRejection` (replacing `lib/process_more.js`).

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass, PropAttrs,
    PropertyDescriptor, WellKnownSymbol,
};

use super::super::buffer::check::old_kind;
use super::super::errors::{self, Code, validate};
use super::super::source_map::cache as source_map;
use super::super::{get, shared, signals, sys, uv};
#[cfg(not(windows))]
use super::push_idx;
use super::{
    CAPTURE_FN, FN_TO_STR, MAX_SAFE, OBJ_TO_STR, TPL_CPU, TPL_MEM, TPL_RUSAGE, UNHANDLED_CTOR,
    arch, console, data_of, keep_of, object_from_template, platform, proc_of, put_prop, put_props,
    put_strs, set_slot, template_of,
};
use crate::keep;

const FILE: &str = "node:internal/process/per_thread";
const FILE_FINALIZATION: &str = "node:internal/process/finalization";

// ---- exitCode validation -------------------------------------------------------------------------

/// Node's rule for `process.exitCode` (v24.22.1): undefined/null clears it; a safe integer or a
/// non-empty numeric string that parses to a safe integer sets it (truncating to low 32 bits).
pub(super) fn exit_code_of<'s>(cx: &mut Cx<'s>, code: Local<'s>) -> JsResult<Option<i32>> {
    if code.is_undefined_or_null() {
        return Ok(None);
    }
    if let Some(n) = code.as_number()
        && n.is_finite()
        && n.trunc() == n
        && n.abs() <= MAX_SAFE
    {
        return Ok(Some(n as i64 as i32));
    }
    let mut target = code;
    if let Some(s) = code.as_string()
        && cx.string_len(s) > 0
    {
        let n = cx.to_number(code)?;
        if !n.is_nan() {
            target = Local::number(n);
        }
    }
    let n = validate::integer(cx, target, "code".into(), (-MAX_SAFE, MAX_SAFE))?;
    Ok(Some(n as i64 as i32))
}

// ---- memoryUsage, resourceUsage, cpuUsage, threadCpuUsage ----------------------------------------

fn is_valid_cpu_num(v: Local<'_>) -> bool {
    v.as_number().is_some_and(|n| (0.0..=MAX_SAFE).contains(&n))
}

#[cold]
#[inline(never)]
fn reject_cpu_field<'s>(
    cx: &mut Cx<'s>,
    prev: Local<'s>,
    field: &str,
    full_name: &str,
    check_obj: bool,
) -> JsResult<()> {
    if check_obj {
        validate::object(cx, prev, "prevValue".into(), 0)?;
    }
    let again = cx.get_v(prev, field)?;
    validate::number(cx, again, full_name.into(), None, None)?;
    let again2 = cx.get_v(prev, field)?;
    Err(errors::invalid_arg_value_range(
        cx,
        &full_name.into(),
        again2,
        &"is invalid".into(),
    ))
}

#[inline(never)]
fn usage_since<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    prev: Local<'s>,
    now: fn() -> std::io::Result<(u64, u64)>,
    syscall: &str,
) -> JsResult<Local<'s>> {
    let has_prev = cx.to_boolean(prev);
    if has_prev {
        let prev_user = cx.get_v(prev, "user")?;
        if !is_valid_cpu_num(prev_user) {
            reject_cpu_field(cx, prev, "user", "prevValue.user", true)?;
        }
        let prev_sys = cx.get_v(prev, "system")?;
        if !is_valid_cpu_num(prev_sys) {
            reject_cpu_field(cx, prev, "system", "prevValue.system", false)?;
        }
    }
    let (user_raw, sys_raw) = match now() {
        Ok(pair) => pair,
        Err(e) => {
            return Err(errors::throw_uv_exception(
                cx,
                uv::of(&e).1,
                syscall,
                None,
                None,
            ));
        }
    };
    let (user, system) = if has_prev {
        let pu_v = cx.get_v(prev, "user")?;
        let pu = cx.to_number(pu_v)?;
        let ps_v = cx.get_v(prev, "system")?;
        let ps = cx.to_number(ps_v)?;
        (user_raw as f64 - pu, sys_raw as f64 - ps)
    } else {
        (user_raw as f64, sys_raw as f64)
    };
    let names = ["user", "system"];
    let tpl = template_of(cx, data, TPL_CPU, &names)?;
    let out = object_from_template(
        cx,
        tpl,
        &names,
        &[Local::number(user), Local::number(system)],
    )?;
    Ok(out.into())
}

fn proc_usage_pair() -> std::io::Result<(u64, u64)> {
    ep9_os::usage().map(|u| (u.user_us, u.system_us))
}

#[inline(never)]
pub(super) fn cpu_usage_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    usage_since(cx, data, args.get(0), proc_usage_pair, "uv_getrusage")
}

#[inline(never)]
pub(super) fn thread_cpu_usage_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    usage_since(
        cx,
        data,
        args.get(0),
        ep9_os::thread_time,
        "uv_getrusage_thread",
    )
}

pub(super) fn rss_raw(cx: &mut Cx<'_>) -> JsResult<f64> {
    match ep9_os::resident_memory() {
        Ok(n) => Ok(n as f64),
        Err(e) => Err(errors::throw_uv_exception(
            cx,
            uv::of(&e).1,
            "uv_resident_set_memory",
            None,
            None,
        )),
    }
}

pub(super) fn rss<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(rss_raw(cx)?))
}

#[inline(never)]
pub(super) fn memory_usage_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let (heap, external) = cx.heap_bytes();
    let rss_val = rss_raw(cx)?;
    let names = ["rss", "heapTotal", "heapUsed", "external", "arrayBuffers"];
    let tpl = template_of(cx, data, TPL_MEM, &names)?;
    let out = object_from_template(
        cx,
        tpl,
        &names,
        &[
            Local::number(rss_val),
            Local::number(heap as f64),
            Local::number(heap as f64),
            Local::number(external as f64),
            Local::number(external as f64),
        ],
    )?;
    Ok(out.into())
}

#[inline(never)]
pub(super) fn resource_usage_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let u = match ep9_os::usage() {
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
    let names = [
        "userCPUTime",
        "systemCPUTime",
        "maxRSS",
        "sharedMemorySize",
        "unsharedDataSize",
        "unsharedStackSize",
        "minorPageFault",
        "majorPageFault",
        "swappedOut",
        "fsRead",
        "fsWrite",
        "ipcSent",
        "ipcReceived",
        "signalsCount",
        "voluntaryContextSwitches",
        "involuntaryContextSwitches",
    ];
    let tpl = template_of(cx, data, TPL_RUSAGE, &names)?;
    let out = object_from_template(
        cx,
        tpl,
        &names,
        &[
            Local::number(u.user_us as f64),
            Local::number(u.system_us as f64),
            Local::number(u.max_rss_kib as f64),
            Local::number(u.shared_memory as f64),
            Local::number(u.unshared_data as f64),
            Local::number(u.unshared_stack as f64),
            Local::number(u.minor_faults as f64),
            Local::number(u.major_faults as f64),
            Local::number(u.swaps as f64),
            Local::number(u.fs_reads as f64),
            Local::number(u.fs_writes as f64),
            Local::number(u.ipc_sent as f64),
            Local::number(u.ipc_received as f64),
            Local::number(u.signals as f64),
            Local::number(u.voluntary_switches as f64),
            Local::number(u.involuntary_switches as f64),
        ],
    )?;
    Ok(out.into())
}

pub(super) fn available_memory<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(ep9_os::memory().available as f64))
}

pub(super) fn constrained_memory<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(ep9_os::memory().constrained as f64))
}

// ---- active resources & handles ------------------------------------------------------------------

pub(super) fn get_active_resources_info<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let names = cx.new_array();
    let mut idx: u64 = 0;

    let rt = shared(cx)?;
    let [requests, sockets] = rt.lp.socks(|net| net.sock_names());
    let files = ["FSReqCallback", "FSReqPromise"].into_iter();
    let files = files.zip(rt.files.requests());
    let files = files.flat_map(|(name, count)| std::iter::repeat_n(name, count));
    for name in requests.into_iter().chain(rt.dns.names()).chain(files) {
        let name = cx.new_string(name)?;
        cx.create_data_property_index_or_throw(names, idx, name)?;
        idx += 1;
    }

    let has_streams = rt.stdio.has_streams_open();
    if has_streams {
        let stdio_rec = console::stdio_of(cx, data)?;
        let active_fn = cx.get_v(stdio_rec, "active")?;
        let active = cx.call(active_fn, stdio_rec, &[])?;
        if let Some(arr) = active.as_object() {
            let raw_len = cx.get(arr, "length")?;
            let len = cx.to_uint32(raw_len)?;
            for i in 0..u64::from(len) {
                cx.poll_interrupt()?;
                let h = cx.get_index(arr, i)?;
                let ctor = cx.get_v(h, "constructor")?;
                let cname_v = cx.get_v(ctor, "name")?;
                let cname = cx.to_rust_string(cname_v)?;
                let label = if cname == "TTY" {
                    "TTYWrap"
                } else {
                    "PipeWrap"
                };
                let s = cx.new_string(label)?;
                cx.create_data_property_index_or_throw(names, idx, s)?;
                idx += 1;
            }
        }
    }

    for name in sockets {
        let name = cx.new_string(name)?;
        cx.create_data_property_index_or_throw(names, idx, name)?;
        idx += 1;
    }

    let watched = rt.watches.paths();
    if watched > 0 {
        let name = cx.new_string("FSEventWrap")?;
        for _ in 0..watched {
            cx.create_data_property_index_or_throw(names, idx, name)?;
            idx += 1;
        }
    }

    let children = rt.children.refed();
    if children > 0 {
        let name = cx.new_string("ProcessWrap")?;
        for _ in 0..children {
            cx.create_data_property_index_or_throw(names, idx, name)?;
            idx += 1;
        }
    }

    let (timers, immediates) = shared(cx)?.lp.refed();
    if timers > 0 {
        let t = cx.new_string("Timeout")?;
        for _ in 0..timers {
            cx.create_data_property_index_or_throw(names, idx, t)?;
            idx += 1;
        }
    }
    if immediates > 0 {
        let imm = cx.new_string("Immediate")?;
        for _ in 0..immediates {
            cx.create_data_property_index_or_throw(names, idx, imm)?;
            idx += 1;
        }
    }
    Ok(names.into())
}

pub(super) fn get_active_handles<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let out = cx.new_array();
    let k = keep_of(cx, data)?;
    if !shared(cx)?.stdio.has_streams_open() {
        super::super::net::active(cx, k, out)?;
        super::super::dgram::active(cx, k, out)?;
        watchers(cx, out)?;
        return Ok(out.into());
    }
    let stdio_rec = console::stdio_of(cx, data)?;
    let active_fn = cx.get_v(stdio_rec, "active")?;
    let active = cx.call(active_fn, stdio_rec, &[])?;
    let owner_fn = cx.get_v(stdio_rec, "owner")?;
    if let Some(arr) = active.as_object() {
        let raw_len = cx.get(arr, "length")?;
        let len = cx.to_uint32(raw_len)?;
        for i in 0..u64::from(len) {
            cx.poll_interrupt()?;
            let h = cx.get_index(arr, i)?;
            let o = cx.call(owner_fn, Local::undefined(), &[h])?;
            cx.create_data_property_index_or_throw(out, i, o)?;
        }
    }
    super::super::net::active(cx, k, out)?;
    super::super::dgram::active(cx, k, out)?;
    watchers(cx, out)?;
    Ok(out.into())
}

/// The watchers of `fs.watch` that keep the program alive.
fn watchers<'s>(cx: &mut Cx<'s>, out: Local<'s, JsArray>) -> JsResult<()> {
    let mut at = cx.get(out, "length")?.as_number().unwrap_or(0.0) as u64;
    for root in shared(cx)?.watches.active() {
        if let Some(root) = cx.global_value(root)
            && let Some(watcher) = crate::node::watcher_of(cx, root)?
        {
            cx.create_data_property_index_or_throw(out, at, watcher)?;
            at += 1;
        }
    }
    Ok(())
}

pub(super) fn get_active_requests<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let [sockets, _] = rt.lp.socks(|net| net.sock_names());
    let count = sockets.len() + rt.dns.names().len() + rt.files.requests().iter().sum::<usize>();
    let out = cx.new_array();
    // (node gives its own objects, which have no documented member)
    for i in 0..count as u64 {
        let request = cx.new_object();
        cx.create_data_property_index_or_throw(out, i, request)?;
    }
    Ok(out.into())
}

// ---- chdir, umask, kill, openStdin, ref/unref, binding, execve, _rawDebug ------------------------

#[inline(never)]
pub(super) fn chdir_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let dir_arg = args.get(0);
    validate::string(cx, dir_arg, "directory".into())?;
    let from = shared(cx)?.proc.cwd.display().to_string();
    let dir = cx.to_rust_string(dir_arg)?;
    let errno = sys::chdir(cx, &dir)?;
    if errno != 0 {
        return Err(errors::throw_uv_exception(
            cx,
            errno,
            "chdir",
            Some(&from),
            Some(&dir),
        ));
    }
    Ok(Local::undefined())
}

/// Parses an octal string or uint32 file mode (no regex).
fn parse_file_mode<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<u32> {
    let target = if let Some(s) = v.as_string() {
        let text = cx.to_rust_string(s)?;
        if text.is_empty() || !text.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return Err(errors::invalid_arg_value(
                cx,
                &name.into(),
                v,
                &"must be a 32-bit unsigned integer or an octal string".into(),
            ));
        }
        let mut num = 0.0_f64;
        for b in text.bytes() {
            num = num * 8.0 + f64::from(b - b'0');
        }
        Local::number(num)
    } else {
        v
    };
    let n = validate::integer(cx, target, name.into(), validate::UINT32)?;
    Ok(n as u32)
}

#[inline(never)]
pub(super) fn umask_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let mask = args.get(0);
    let parsed = if mask.is_undefined() {
        None
    } else {
        Some(parse_file_mode(cx, mask, "mask")?)
    };
    Ok(Local::number(f64::from(ep9_os::umask(parsed))))
}

/// Abstract equality `v == target_i32` for `process.kill` (`pid != (pid | 0)`).
fn loose_eq_int32<'s>(cx: &mut Cx<'s>, v: Local<'s>, target: i32) -> JsResult<bool> {
    if let Some(n) = v.as_number() {
        return Ok(n == f64::from(target));
    }
    if v.is_undefined_or_null() || v.is_symbol() {
        return Ok(false);
    }
    if let Some(b) = v.as_bool() {
        return Ok(i32::from(b) == target);
    }
    if v.is_string() {
        let n = cx.to_number(v)?;
        return Ok(n == f64::from(target));
    }
    if cx.is_bigint(v) {
        return Ok(cx.bigint_to_i128(v) == Some(i128::from(target)));
    }
    // Object: ToPrimitive(v, Default) then compare against number.
    let prim = cx.to_primitive(v, ep9_vm::ToPrimitiveHint::Default)?;
    loose_eq_int32(cx, prim, target)
}

/// `process.kill(pid, sig)` (lib/internal/process/per_thread.js).
#[inline(never)]
pub(super) fn kill_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let pid = args.get(0);
    let sig = args.get(1);

    let pid_i32 = cx.to_int32(pid)?;
    if !loose_eq_int32(cx, pid, pid_i32)? {
        return Err(errors::invalid_arg_type(
            cx,
            &"pid".into(),
            &["number".into()],
            pid,
        ));
    }

    let sig_i32 = cx.to_int32(sig)?;
    let proc = proc_of(cx, data)?;
    let (raw_kill, sig_num): (Local<'s>, Local<'s>) = if sig.as_number() == Some(f64::from(sig_i32))
    {
        (cx.get(proc, "_kill")?, sig)
    } else if !cx.to_boolean(sig) {
        let num = signals::lookup("SIGTERM").unwrap_or(15);
        (cx.get(proc, "_kill")?, Local::int32(num))
    } else {
        // Match Node 24's `if (signals[sig]) return this._kill(pid, signals[sig])`: look up
        // `sig` as a property key, resolve `this._kill`, then look up `sig` again for the arg.
        let lookup_sig = |cx: &mut Cx<'s>| -> JsResult<Option<i32>> {
            let pk = cx.to_property_key(sig)?;
            Ok(match pk.as_string() {
                Some(s) => signals::lookup(&cx.to_rust_string(s)?),
                None => None,
            })
        };
        match lookup_sig(cx)? {
            Some(n) if n != 0 => {
                let raw_kill = cx.get(proc, "_kill")?;
                let arg = match lookup_sig(cx)? {
                    Some(n2) => Local::int32(n2),
                    None => Local::undefined(),
                };
                (raw_kill, arg)
            }
            _ => return Err(errors::throw_unknown_signal(cx, sig)),
        }
    };

    let err = cx.call(raw_kill, proc, &[pid, sig_num])?;
    if cx.to_boolean(err) {
        return Err(errors::throw_errno_exception(cx, uv::int(err), "kill"));
    }
    Ok(Local::boolean(true))
}

#[inline(never)]
pub(super) fn open_stdin_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let proc = proc_of(cx, data)?;
    let stdin = cx.get(proc, "stdin")?;
    let resume = cx.get_v(stdin, "resume")?;
    cx.call(resume, stdin, &[])?;
    cx.get(proc, "stdin")
}

#[inline(never)]
pub(super) fn ref_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    call_ref(cx, args.get(0), "nodejs.ref", "ref")
}

#[inline(never)]
pub(super) fn unref_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    call_ref(cx, args.get(0), "nodejs.unref", "unref")
}

fn call_ref<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
    sym_name: &str,
    method: &str,
) -> JsResult<Local<'s>> {
    if o.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    let sym_str = cx.new_string(sym_name)?;
    let sym = cx.symbol_for(sym_str)?;
    let mut f = cx.get_v(o, sym)?;
    if !cx.to_boolean(f) {
        f = cx.get_v(o, method)?;
    }
    if f.is_callable() {
        cx.call(f, o, &[])?;
    }
    Ok(Local::undefined())
}

#[inline(never)]
pub(super) fn set_source_maps_enabled_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    validate::boolean(cx, v, "enabled".into())?;
    let k = keep::of_global(cx)?;
    let support = source_map::Support::all(v.as_bool() == Some(true));
    source_map::set_support(cx, k, support)?;
    Ok(Local::undefined())
}

#[inline(never)]
pub(super) fn binding_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let name = cx.to_rust_string(args.get(0))?;
    let mut text = String::with_capacity(name.len() + 17);
    text.push_str("process.binding(");
    text.push_str(&name);
    text.push(')');
    Err(errors::throw_not_built(cx, &text))
}

#[inline(never)]
pub(super) fn raw_debug_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k = keep_of(cx, data)?;
    let util_mod = get(cx, k, "node:util")?;
    let fmt_fn = cx.get_v(util_mod, "format")?;
    let mut call_args = cx.args_builder();
    for v in args.iter() {
        call_args.push(cx, v)?;
    }
    let formatted = cx.call_built(fmt_fn, util_mod, call_args)?;
    let text = cx.to_rust_string(formatted)?;
    sys::raw_debug_line(cx, &text)?;
    Ok(Local::undefined())
}

// ---- Unix credentials ----------------------------------------------------------------------------

#[cfg(not(windows))]
fn validate_id<'s>(cx: &mut Cx<'s>, id: Local<'s>, name: &str) -> JsResult<ep9_os::ids::Id> {
    if id.is_number() {
        let n = validate::integer(cx, id, name.into(), validate::UINT32)?;
        return Ok(ep9_os::ids::Id::Number(n as u32));
    }
    if let Some(s) = id.as_string() {
        return Ok(ep9_os::ids::Id::Name(cx.to_rust_string(s)?));
    }
    Err(errors::invalid_arg_type(
        cx,
        &name.into(),
        &["number".into(), "string".into()],
        id,
    ))
}

#[cfg(not(windows))]
pub(super) fn get_uid<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(f64::from(ep9_os::ids::uid())))
}

#[cfg(not(windows))]
pub(super) fn get_euid<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(f64::from(ep9_os::ids::effective_uid())))
}

#[cfg(not(windows))]
pub(super) fn get_gid<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(f64::from(ep9_os::ids::gid())))
}

#[cfg(not(windows))]
pub(super) fn get_egid<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(f64::from(ep9_os::ids::effective_gid())))
}

#[cfg(not(windows))]
pub(super) fn get_groups<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    match ep9_os::ids::groups() {
        Ok(list) => {
            let out = cx.new_array();
            for (i, n) in (0u64..).zip(list) {
                push_idx(cx, out, i, Local::number(f64::from(n)))?;
            }
            Ok(out.into())
        }
        Err(e) => Err(errors::throw_credential_error(
            cx,
            uv::of(&e).1,
            "getgroups",
        )),
    }
}

#[cfg(not(windows))]
#[inline(never)]
fn set_id_inner<'s>(cx: &mut Cx<'s>, args: Args<'s>, which: u8) -> JsResult<Local<'s>> {
    let raw = args.get(0);
    let id = validate_id(cx, raw, "id")?;
    let (syscall, kind, res) = match which {
        0 => ("setuid", "User", ep9_os::ids::set_uid(&id)),
        1 => ("seteuid", "User", ep9_os::ids::set_effective_uid(&id)),
        2 => ("setgid", "Group", ep9_os::ids::set_gid(&id)),
        _ => ("setegid", "Group", ep9_os::ids::set_effective_gid(&id)),
    };
    match res {
        Ok(true) => Ok(Local::undefined()),
        Ok(false) => {
            let shown = match id {
                ep9_os::ids::Id::Number(n) => n.to_string(),
                ep9_os::ids::Id::Name(s) => s,
            };
            Err(errors::throw_with(
                cx,
                Code::UnknownCredential,
                &[kind, &shown],
            ))
        }
        Err(e) => Err(errors::throw_credential_error(cx, uv::of(&e).1, syscall)),
    }
}

#[cfg(not(windows))]
pub(super) fn set_id_steps<'s, const WHICH: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    set_id_inner(cx, args, WHICH)
}

#[cfg(not(windows))]
#[inline(never)]
pub(super) fn set_groups_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let list_arg = args.get(0);
    validate::array(cx, list_arg, "groups".into())?;
    let list = cx.to_object(list_arg)?;
    let mut ids: Vec<ep9_os::ids::Id> = Vec::new();
    let mut i: u64 = 0;
    loop {
        cx.poll_interrupt()?;
        let raw_len = cx.get(list, "length")?;
        let len = super::super::buffer::check::compared(cx, raw_len)?;
        if !(i < u64::MAX && (i as f64) < len) {
            break;
        }
        let item = cx.get_index(list, i)?;
        let mut label = String::from("groups[");
        label.push_str(&i.to_string());
        label.push(']');
        ids.push(validate_id(cx, item, &label)?);
        i += 1;
    }
    match ep9_os::ids::set_groups(&ids) {
        Ok(()) => Ok(Local::undefined()),
        Err(Ok(bad_idx)) => {
            let shown = match ids.get(bad_idx) {
                Some(ep9_os::ids::Id::Number(n)) => n.to_string(),
                Some(ep9_os::ids::Id::Name(s)) => s.clone(),
                None => String::new(),
            };
            Err(errors::throw_with(
                cx,
                Code::UnknownCredential,
                &["Group", &shown],
            ))
        }
        Err(Err(e)) => Err(errors::throw_credential_error(
            cx,
            uv::of(&e).1,
            "setgroups",
        )),
    }
}

#[cfg(not(windows))]
#[inline(never)]
pub(super) fn init_groups_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let user = validate_id(cx, args.get(0), "user")?;
    let group = validate_id(cx, args.get(1), "extraGroup")?;
    match ep9_os::ids::init_groups(&user, &group) {
        Ok(()) => Ok(Local::undefined()),
        Err(Ok(missing_user)) => {
            let (kind, id) = if missing_user {
                ("User", &user)
            } else {
                ("Group", &group)
            };
            let shown = match id {
                ep9_os::ids::Id::Number(n) => n.to_string(),
                ep9_os::ids::Id::Name(s) => s.clone(),
            };
            Err(errors::throw_with(
                cx,
                Code::UnknownCredential,
                &[kind, &shown],
            ))
        }
        Err(Err(e)) => Err(errors::throw_credential_error(
            cx,
            uv::of(&e).1,
            "initgroups",
        )),
    }
}

// ---- uncaughtExceptionCaptureCallback ------------------------------------------------------------

#[inline(never)]
pub(super) fn set_capture_callback_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let fn_arg = args.get(0);
    if fn_arg.is_null() {
        set_slot(cx, data, CAPTURE_FN, Local::null())?;
        return Ok(Local::undefined());
    }
    if !fn_arg.is_callable() {
        return Err(errors::invalid_arg_type(
            cx,
            &"fn".into(),
            &["Function".into(), "null".into()],
            fn_arg,
        ));
    }
    let old = cx.dense_element(data, CAPTURE_FN).unwrap_or(Local::null());
    if !old.is_null() {
        return Err(errors::throw_with(
            cx,
            Code::UncaughtExceptionCaptureAlreadySet,
            &[],
        ));
    }
    set_slot(cx, data, CAPTURE_FN, fn_arg)?;
    Ok(Local::undefined())
}

#[inline(never)]
pub(super) fn has_capture_callback_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let old = cx.dense_element(data, CAPTURE_FN).unwrap_or(Local::null());
    Ok(Local::boolean(!old.is_null()))
}

// ---- process.release, process.config -------------------------------------------------------------

#[inline(never)]
pub(super) fn make_release<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    const BASE: &str = "https://nodejs.org/download/release/v24.22.1";
    let o = cx.new_object();
    put_strs(
        cx,
        o,
        &[
            ("name", "node"),
            ("lts", "Krypton"),
            (
                "sourceUrl",
                "https://nodejs.org/download/release/v24.22.1/node-v24.22.1.tar.gz",
            ),
            (
                "headersUrl",
                "https://nodejs.org/download/release/v24.22.1/node-v24.22.1-headers.tar.gz",
            ),
        ],
    )?;
    if cfg!(windows) {
        let mut url = String::from(BASE);
        url.push_str("/win-");
        url.push_str(arch());
        url.push_str("/node.lib");
        let lib_url = cx.new_string(&url)?;
        put_prop(cx, o, "libUrl", lib_url.into())?;
    }
    Ok(o)
}

/// Deep-freezes an object graph produced by `JSON.parse` without recursion.
fn freeze_all<'s>(cx: &mut Cx<'s>, root: Local<'s, JsObject>) -> JsResult<()> {
    let work = cx.scratch_list();
    work.push(root);
    let mut i = 0;
    while i < work.len() {
        cx.poll_interrupt()?;
        let cur = work.get(i);
        i += 1;
        let Some(o) = cur.as_object() else {
            continue;
        };
        let keys = cx.own_property_keys(o)?;
        let len = cx.array_length(keys).unwrap_or(0);
        for k_i in 0..len {
            let k = cx.get_index(keys, k_i)?;
            let pk = cx.to_property_key(k)?;
            let v = cx.get(o, pk)?;
            if v.is_object() {
                work.push(v);
            }
        }
        freeze_one(cx, o)?;
    }
    Ok(())
}

/// `Object.freeze(o)`.
pub(crate) fn freeze_one<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
    if cx.set_own_integrity(o, true)? {
        return Ok(());
    }
    cx.prevent_extensions(o)?;
    cx.set_elements_integrity(o, true);
    let keys = cx.own_property_keys(o)?;
    let len = cx.array_length(keys).unwrap_or(0);
    for i in 0..len {
        let k = cx.get_index(keys, i)?;
        let pk = cx.to_property_key(k)?;
        if let Some(d) = cx.get_own_property(o, pk)? {
            let next = if d.is_accessor() {
                PropertyDescriptor {
                    configurable: Some(false),
                    ..PropertyDescriptor::default()
                }
            } else {
                PropertyDescriptor {
                    writable: Some(false),
                    configurable: Some(false),
                    ..PropertyDescriptor::default()
                }
            };
            cx.define_property_or_throw(o, pk, next)?;
        }
    }
    Ok(())
}

#[inline(never)]
pub(super) fn make_config<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let parse = keep::json_parse(cx, k)?;
    let raw = cx.new_string(include_str!("../lib/node_config.json"))?;
    let parsed = cx.call(parse, Local::undefined(), &[raw.into()])?;
    let target_defaults = cx.get_v(parsed, "target_defaults")?;
    let raw_vars = cx.get_v(parsed, "variables")?;
    let variables = cx.to_object(raw_vars)?;
    let changes = cx.get_v(parsed, "changes")?;
    let mut key = String::from(platform());
    key.push('-');
    key.push_str(arch());
    if let Some(own) = cx.get_v(changes, key.as_str())?.as_object() {
        let keys = cx.own_property_keys(own)?;
        let len = cx.array_length(keys).unwrap_or(0);
        for i in 0..len {
            let k = cx.get_index(keys, i)?;
            let pk = cx.to_property_key(k)?;
            let v = cx.get(own, pk)?;
            if v.is_null() {
                let _ = cx.delete(variables, pk)?;
            } else {
                cx.set(variables, pk, v, true)?;
            }
        }
    }
    let out = cx.new_object();
    put_props(
        cx,
        out,
        &[
            ("target_defaults", target_defaults),
            ("variables", variables.into()),
        ],
    )?;
    freeze_all(cx, out)?;
    Ok(out)
}

// ---- process.allowedNodeEnvironmentFlags ---------------------------------------------------------

fn flags_set_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("NodeEnvironmentFlagsSet", 0, flags_set_ctor);
    t.method("add", 0, flags_add);
    t.method("delete", 0, flags_delete);
    t.method("clear", 0, flags_clear);
    t.method("has", 1, flags_has);
    t.method("entries", 0, flags_entries);
    t.method("forEach", 1, flags_for_each);
    t.getter("size", flags_size);
    t.method("values", 0, flags_values);
}

/// The record of the class: the names, and a Set of them for the iterators.
const FLAG_NAMES: u64 = 0;
const FLAG_SET: u64 = 1;

fn flag_item<'s>(cx: &mut Cx<'s>, args: &Args<'s>, item: u64) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee()).as_array();
    let value = record.and_then(|r| cx.dense_element(r, item));
    Ok(value.unwrap_or(Local::undefined()))
}

/// node's rule: `_` is `-`, a value behind `=` does not count, and a name can come with no `-` at its start.
fn flags_has<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !args.get(0).is_string() {
        return Ok(Local::boolean(false));
    }
    let key = cx.to_rust_string(args.get(0))?.replace('_', "-");
    let all = crate::cli::allowed_in_env();
    let has = if key.starts_with('-') {
        let name = key.split('=').next().unwrap_or_default();
        all.iter().any(|f| f == name)
    } else {
        all.iter().any(|f| f.trim_start_matches('-') == key)
    };
    Ok(Local::boolean(has))
}

fn flags_size<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let names = flag_item(cx, &args, FLAG_NAMES)?;
    cx.get_v(names, "length")
}

fn flags_iterator<'s>(cx: &mut Cx<'s>, args: &Args<'s>, method: &str) -> JsResult<Local<'s>> {
    let set = flag_item(cx, args, FLAG_SET)?;
    let method = cx.get_v(set, method)?;
    cx.call(method, set, &[])
}

fn flags_entries<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    flags_iterator(cx, &args, "entries")
}

fn flags_values<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    flags_iterator(cx, &args, "values")
}

fn flags_for_each<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let names = flag_item(cx, &args, FLAG_NAMES)?;
    let (names, callback, this_arg) = (cx.to_object(names)?, args.get(0), args.get(1));
    let length = cx.get(names, "length")?.as_number().unwrap_or(0.0) as u64;
    for i in 0..length {
        let name = cx.get_index(names, i)?;
        cx.call(callback, this_arg, &[name, name, this])?;
    }
    Ok(Local::undefined())
}

fn flags_set_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(cx.throw_type_error(
            "Class constructor NodeEnvironmentFlagsSet cannot be invoked without 'new'",
        ));
    }
    cx.construct_super(args.callee(), &[], nt).map(Into::into)
}

fn flags_add<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

fn flags_delete<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(false))
}

fn flags_clear<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

#[inline(never)]
pub(super) fn make_allowed_flags<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let set_ctor: Local<'s> = cx.intrinsic(IntrinsicId::Set).into();
    let names = cx.new_array();
    let set_proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let set = cx.new_collection(set_proto, ObjectClass::Set);
    for (i, name) in (0u64..).zip(crate::cli::allowed_in_env()) {
        let name = cx.new_string(&name)?;
        cx.create_data_property_index_or_throw(names, i, name)?;
        cx.collection_set(set, ObjectClass::Set, name, Local::undefined())?;
    }
    let record = cx.new_record(&[names.into(), set.into()]);
    let cls = cx.new_host_class(flags_set_table, record, set_ctor.downcast())?;
    let proto_v = cx.get(cls, "prototype")?;
    let proto = cx.to_object(proto_v)?;
    let values = cx.get(proto, "values")?;
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    let member = PropertyDescriptor::data(values, false, false, false);
    cx.define_property_or_throw(proto, iterator, member)?;
    cx.define_property_or_throw(proto, "keys", member)?;
    let cls_obj = cx.to_object(cls)?;
    freeze_one(cx, cls_obj)?;
    freeze_one(cx, proto)?;
    let inst = cx.construct(cls, &[], cls)?;
    freeze_one(cx, inst)?;
    Ok(inst)
}

// ---- process.finalization ------------------------------------------------------------------------

const FIN_PROC: u64 = 0;
const FIN_REGISTRY: u64 = 1;
const FIN_EXIT_SET: u64 = 2;
const FIN_BEFORE_SET: u64 = 3;
const FIN_ON_EXIT: u64 = 4;
const FIN_ON_BEFORE: u64 = 5;
const FIN_CLEANUP: u64 = 6;
const FIN_SLOTS: usize = 7;

old_kind! {
    fin_register_fn => fin_register_steps;
    fin_register_before_fn => fin_register_before_steps;
    fin_unregister_fn => fin_unregister_steps;
}

fn finalization_table(t: &mut HostTable) {
    t.file(FILE_FINALIZATION);
    let all = PropAttrs::ALL;
    t.method("register", 2, fin_register_fn)
        .attrs(all)
        .constructs();
    t.method("registerBeforeExit", 2, fin_register_before_fn)
        .attrs(all)
        .constructs();
    t.method("unregister", 1, fin_unregister_fn)
        .attrs(all)
        .constructs();
}

#[inline(never)]
pub(super) fn make_finalization<'s>(
    cx: &mut Cx<'s>,
    proc: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let set_proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let exit_set = cx.new_collection(set_proto, ObjectClass::Set);
    let before_set = cx.new_collection(set_proto, ObjectClass::Set);
    let items: [Local<'s>; FIN_SLOTS] = [
        proc.into(),        // 0: FIN_PROC
        Local::undefined(), // 1: FIN_REGISTRY
        exit_set.into(),    // 2: FIN_EXIT_SET
        before_set.into(),  // 3: FIN_BEFORE_SET
        Local::undefined(), // 4: FIN_ON_EXIT
        Local::undefined(), // 5: FIN_ON_BEFORE
        Local::undefined(), // 6: FIN_CLEANUP
    ];
    let fstate = cx.new_record(&items);

    let on_exit = cx.new_builtin_closure(fin_on_event::<0>, "", 0, fstate);
    let on_before = cx.new_builtin_closure(fin_on_event::<1>, "", 0, fstate);
    let cleanup = cx.new_builtin_closure(fin_cleanup, "clear", 1, fstate);
    set_slot(cx, fstate, FIN_ON_EXIT, on_exit.into())?;
    set_slot(cx, fstate, FIN_ON_BEFORE, on_before.into())?;
    set_slot(cx, fstate, FIN_CLEANUP, cleanup.into())?;

    let o = cx.new_object();
    cx.define_host_members(o, finalization_table, fstate)?;
    Ok(o)
}

fn fin_warn<'s>(cx: &mut Cx<'s>, fstate: Local<'s, JsArray>, name: &str) -> JsResult<()> {
    let proc = cx
        .dense_element(fstate, FIN_PROC)
        .unwrap_or(Local::undefined());
    let emit_w = cx.get_v(proc, "emitWarning")?;
    let mut text = String::from(name);
    text.push_str(" is an experimental feature and might change at any time");
    let msg = cx.new_string(&text)?;
    let kind = cx.new_string("ExperimentalWarning")?;
    cx.call(emit_w, proc, &[msg.into(), kind.into()])?;
    Ok(())
}

fn fin_install<'s>(cx: &mut Cx<'s>, fstate: Local<'s, JsArray>, which: u8) -> JsResult<()> {
    let (set_slot_i, fn_slot_i, event_name) = if which == 0 {
        (FIN_EXIT_SET, FIN_ON_EXIT, "exit")
    } else {
        (FIN_BEFORE_SET, FIN_ON_BEFORE, "beforeExit")
    };
    let set = cx
        .dense_element(fstate, set_slot_i)
        .unwrap_or(Local::undefined());
    if cx.collection_size(set, ObjectClass::Set)? > 0 {
        return Ok(());
    }
    let proc = cx
        .dense_element(fstate, FIN_PROC)
        .unwrap_or(Local::undefined());
    let handler = cx
        .dense_element(fstate, fn_slot_i)
        .unwrap_or(Local::undefined());
    let on = cx.get_v(proc, "on")?;
    let ev = cx.new_string(event_name)?;
    cx.call(on, proc, &[ev.into(), handler])?;
    Ok(())
}

fn fin_uninstall<'s>(cx: &mut Cx<'s>, fstate: Local<'s, JsArray>, which: u8) -> JsResult<()> {
    let (set_slot_i, fn_slot_i, event_name) = if which == 0 {
        (FIN_EXIT_SET, FIN_ON_EXIT, "exit")
    } else {
        (FIN_BEFORE_SET, FIN_ON_BEFORE, "beforeExit")
    };
    let set = cx
        .dense_element(fstate, set_slot_i)
        .unwrap_or(Local::undefined());
    if cx.collection_size(set, ObjectClass::Set)? > 0 {
        return Ok(());
    }
    let proc = cx
        .dense_element(fstate, FIN_PROC)
        .unwrap_or(Local::undefined());
    let handler = cx
        .dense_element(fstate, fn_slot_i)
        .unwrap_or(Local::undefined());
    let remove = cx.get_v(proc, "removeListener")?;
    let ev = cx.new_string(event_name)?;
    cx.call(remove, proc, &[ev.into(), handler])?;
    let exit_set = cx
        .dense_element(fstate, FIN_EXIT_SET)
        .unwrap_or(Local::undefined());
    let before_set = cx
        .dense_element(fstate, FIN_BEFORE_SET)
        .unwrap_or(Local::undefined());
    if cx.collection_size(exit_set, ObjectClass::Set)? == 0
        && cx.collection_size(before_set, ObjectClass::Set)? == 0
    {
        set_slot(cx, fstate, FIN_REGISTRY, Local::undefined())?;
    }
    Ok(())
}

fn fin_add<'s>(
    cx: &mut Cx<'s>,
    fstate: Local<'s, JsArray>,
    which: u8,
    obj: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    if !obj.is_object() {
        return Err(errors::invalid_arg_type(
            cx,
            &"obj".into(),
            &["Object".into()],
            obj,
        ));
    }
    fin_install(cx, fstate, which)?;
    let wr_proto = cx.intrinsic(IntrinsicId::WeakRefPrototype);
    let wr = cx.new_weak_ref(wr_proto, obj);
    // Record entry: [weakRef, cb]
    let entry = cx.new_record(&[wr.into(), cb]);
    let reg = match cx.dense_element(fstate, FIN_REGISTRY) {
        Some(r) if r.is_object() => r,
        _ => {
            let fr_proto = cx.intrinsic(IntrinsicId::FinalizationRegistryPrototype);
            let cleanup = cx
                .dense_element(fstate, FIN_CLEANUP)
                .unwrap_or(Local::undefined());
            let r: Local<'s> = cx.new_finalization_registry(fr_proto, cleanup).into();
            set_slot(cx, fstate, FIN_REGISTRY, r)?;
            r
        }
    };
    cx.finalization_registry_register(reg, obj, entry, obj)?;
    let set_slot_i = if which == 0 {
        FIN_EXIT_SET
    } else {
        FIN_BEFORE_SET
    };
    let set = cx
        .dense_element(fstate, set_slot_i)
        .unwrap_or(Local::undefined());
    cx.collection_set(set, ObjectClass::Set, entry, Local::undefined())?;
    Ok(())
}

#[inline(never)]
fn fin_on_event_inner<'s>(cx: &mut Cx<'s>, args: Args<'s>, which: u8) -> JsResult<Local<'s>> {
    let fstate = data_of(cx, &args)?;
    let (set_slot_i, event_name) = if which == 0 {
        (FIN_EXIT_SET, "exit")
    } else {
        (FIN_BEFORE_SET, "beforeExit")
    };
    let set = cx
        .dense_element(fstate, set_slot_i)
        .unwrap_or(Local::undefined());
    let ev_str = cx.new_string(event_name)?;
    let mut cursor = cx.collection_cursor(set, ObjectClass::Set)?;
    while let Some((entry, _)) = cx.collection_next(&mut cursor) {
        cx.poll_interrupt()?;
        if let Some(rec) = entry.as_array() {
            let wr = cx.dense_element(rec, 0).unwrap_or(Local::undefined());
            let cb = cx.dense_element(rec, 1).unwrap_or(Local::undefined());
            let obj = cx.weak_ref_deref(wr)?;
            if !obj.is_undefined() {
                cx.call(cb, Local::undefined(), &[obj, ev_str.into()])?;
            }
        }
    }
    cx.collection_clear(set, ObjectClass::Set)?;
    Ok(Local::undefined())
}

fn fin_on_event<'s, const WHICH: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    fin_on_event_inner(cx, args, WHICH)
}

fn fin_cleanup<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fstate = data_of(cx, &args)?;
    let entry = args.get(0);
    for (which, slot) in [(0u8, FIN_EXIT_SET), (1u8, FIN_BEFORE_SET)] {
        let set = cx.dense_element(fstate, slot).unwrap_or(Local::undefined());
        if cx.collection_delete(set, ObjectClass::Set, entry)? {
            fin_uninstall(cx, fstate, which)?;
        }
    }
    Ok(Local::undefined())
}

#[inline(never)]
fn fin_register_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let fstate = data_of(cx, &args)?;
    fin_warn(cx, fstate, "process.finalization.register")?;
    fin_add(cx, fstate, 0, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

#[inline(never)]
fn fin_register_before_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let fstate = data_of(cx, &args)?;
    fin_warn(cx, fstate, "process.finalization.registerBeforeExit")?;
    fin_add(cx, fstate, 1, args.get(0), args.get(1))?;
    Ok(Local::undefined())
}

#[inline(never)]
fn fin_unregister_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let fstate = data_of(cx, &args)?;
    fin_warn(cx, fstate, "process.finalization.unregister")?;
    let obj = args.get(0);
    let Some(reg) = cx
        .dense_element(fstate, FIN_REGISTRY)
        .filter(|r| r.is_object())
    else {
        return Ok(Local::undefined());
    };
    if !cx.can_be_held_weakly(obj) {
        let mut msg = String::from("Invalid unregisterToken ('");
        msg.push_str(&cx.shown(obj));
        msg.push_str("')");
        return Err(cx.throw_type_error(&msg));
    }
    let _ = cx.finalization_registry_unregister(reg, obj)?;
    for (which, slot) in [(0u8, FIN_EXIT_SET), (1u8, FIN_BEFORE_SET)] {
        let set = cx.dense_element(fstate, slot).unwrap_or(Local::undefined());
        let to_del = cx.scratch_list();
        let mut cursor = cx.collection_cursor(set, ObjectClass::Set)?;
        while let Some((entry, _)) = cx.collection_next(&mut cursor) {
            cx.poll_interrupt()?;
            if let Some(rec) = entry.as_array() {
                let wr = cx.dense_element(rec, 0).unwrap_or(Local::undefined());
                let target = cx.weak_ref_deref(wr)?;
                if !cx.to_boolean(target) || cx.is_strictly_equal(target, obj) {
                    to_del.push(entry);
                }
            }
        }
        for i in 0..to_del.len() {
            cx.poll_interrupt()?;
            cx.collection_delete(set, ObjectClass::Set, to_del.get(i))?;
        }
        fin_uninstall(cx, fstate, which)?;
    }
    Ok(Local::undefined())
}

// ---- UnhandledPromiseRejection -------------------------------------------------------------------

/// Walks the prototype chain reading own data property `key` only (no getters run).
fn data_of_proto<'s>(
    cx: &mut Cx<'s>,
    mut o: Local<'s, JsObject>,
    key: &str,
) -> JsResult<Local<'s>> {
    let mut step = 0u32;
    loop {
        if let Some(d) = cx.get_own_property(o, key)? {
            return Ok(d.value.unwrap_or(Local::undefined()));
        }
        let next = cx.prototype_walk_step(o, &mut step)?;
        let Some(next_obj) = next.as_object() else {
            return Ok(Local::undefined());
        };
        o = next_obj;
    }
}

/// V8's plain text for a rejection reason without calling user `toString`.
fn plain_text<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, v: Local<'s>) -> JsResult<String> {
    if v.is_callable() {
        let f = cx
            .dense_element(data, FN_TO_STR)
            .unwrap_or(Local::undefined());
        if f.is_callable() {
            let s = cx.call(f, v, &[])?;
            return cx.to_rust_string(s);
        }
        return Ok(String::from("[Function]"));
    }
    if let Some(sym) = v.as_symbol() {
        let s = cx.descriptive_string(sym)?;
        return cx.to_rust_string(s);
    }
    let Some(obj) = v.as_object() else {
        return cx.to_rust_string(v);
    };
    let obj_to_str = cx
        .dense_element(data, OBJ_TO_STR)
        .unwrap_or(Local::undefined());
    let to_str = data_of_proto(cx, obj, "toString")?;
    if !obj_to_str.is_undefined() && to_str.is_same_bits(&obj_to_str) {
        let ctor = data_of_proto(cx, obj, "constructor")?;
        if let Some(ctor_obj) = ctor.as_object().filter(|_| ctor.is_callable()) {
            let name = data_of_proto(cx, ctor_obj, "name")?;
            if let Some(s) = name.as_string()
                && cx.string_len(s) > 0
            {
                let mut out = String::from("#<");
                out.push_str(&cx.to_rust_string(s)?);
                out.push('>');
                return Ok(out);
            }
        }
    }
    if obj_to_str.is_callable() {
        let s = cx.call(obj_to_str, v, &[])?;
        return cx.to_rust_string(s);
    }
    Ok(String::from("[object Object]"))
}

fn unhandled_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("UnhandledPromiseRejection", 1, unhandled_ctor);
}

fn unhandled_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(cx.throw_type_error(
            "Class constructor UnhandledPromiseRejection cannot be invoked without 'new'",
        ));
    }
    let data = data_of(cx, &args)?;
    let reason = plain_text(cx, data, args.get(0))?;
    let mut msg_s = String::from(
        "This error originated either by throwing inside of an async function without a catch \
         block, or by rejecting a promise which was not handled with .catch(). The promise \
         rejected with the reason \"",
    );
    msg_s.push_str(&reason);
    msg_s.push_str("\".");
    let msg = cx.new_string(&msg_s)?;
    let err = cx.construct_super(args.callee(), &[msg.into()], nt)?;
    let code = cx.new_string("ERR_UNHANDLED_REJECTION")?;
    put_prop(cx, err, "code", code.into())?;
    let name = cx.new_string("UnhandledPromiseRejection")?;
    cx.put(err, "name", name)?;
    Ok(err.into())
}

/// The 2 warnings of node for a rejection that no one takes (`emitUnhandledRejectionWarning`).
pub(super) fn warn_rejection<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    reason: Local<'s>,
) -> JsResult<()> {
    const NAME: &str = "UnhandledPromiseRejectionWarning";
    let count = {
        let rt = shared(cx)?;
        rt.exit.rejections.set(rt.exit.rejections.get() + 1);
        rt.exit.rejections.get()
    };
    let text = format!(
        "Unhandled promise rejection. This error originated either by throwing inside of an async \
         function without a catch block, or by rejecting a promise which was not handled with .catch(). \
         To terminate the node process on unhandled promise rejection, use the CLI flag \
         `--unhandled-rejections=strict` (see \
         https://nodejs.org/api/cli.html#cli_unhandled_rejections_mode). (rejection id: {count})"
    );
    let own = match reason.as_object().filter(|_| !reason.is_callable()) {
        Some(o) => cx.has_own_property(o, "stack")?,
        None => false,
    };
    let (shown, stack) = if own {
        let stack = cx.get_v(reason, "stack")?;
        (stack, stack)
    } else {
        let shown = plain_text(cx, data, reason)?;
        let stack = cx.new_string(&format!("{NAME}: {text}"))?;
        (cx.new_string(&shown)?.into(), stack.into())
    };
    let proc = super::proc_of(cx, data)?;
    let emit = cx.get(proc, "emitWarning")?;
    let name = cx.new_string(NAME)?;
    cx.call(emit, proc, &[shown, name.into()])?;
    let message = cx.new_string(&text)?;
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let warning = cx.new_error_object(proto, Some(message));
    for (member, value) in [("name", Local::from(name)), ("stack", stack)] {
        cx.define_property_or_throw(
            warning,
            member,
            PropertyDescriptor::data(value, true, false, true),
        )?;
    }
    cx.call(emit, proc, &[warning.into()])?;
    Ok(())
}

/// Constructs `new UnhandledPromiseRejection(reason)`.
pub(super) fn new_unhandled_rejection<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    reason: Local<'s>,
) -> JsResult<Local<'s>> {
    let ctor = match cx
        .dense_element(data, UNHANDLED_CTOR)
        .filter(|v| v.is_callable())
    {
        Some(c) => c,
        None => {
            let err_cls: Local<'s> = cx.intrinsic(IntrinsicId::Error).into();
            let c: Local<'s> = cx
                .new_host_class(unhandled_table, data, err_cls.downcast())?
                .into();
            set_slot(cx, data, UNHANDLED_CTOR, c)?;
            c
        }
    };
    let ctor_obj = cx.to_object(ctor)?;
    cx.construct(ctor_obj, &[reason], ctor_obj).map(Into::into)
}
