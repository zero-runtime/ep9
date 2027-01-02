//! `ChildProcess` (`extends EventEmitter`), `Process` (`_handle`), `getValidStdio`, `slotsOf`,
//! and the event of the loop (`dispatch_ended`) for `node:child_process`. The streams of a child are `net.Socket`s on
//! a `Pipe`, as in node (`node/net/child.rs`).
//!
//! Ported from Node.js v24.22.1 `lib/internal/child_process.js` (MIT: `THIRD-PARTY-LICENSE`,
//! "Node.js").

use std::io::ErrorKind;

use ep9_platform::child::Slot;
use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local, ObjectClass,
    PropAttrs, ReadSite, WellKnownSymbol,
};

use super::super::async_hooks::scope::{self, Held};
use super::super::errors::{self, Code, validate};
use super::super::net::child as net;
use super::super::{diagnostics_channel, events, fs, inspect, process, shared, uv};
use super::api::{OptsSnapRef, convert_to_valid_signal, materialize_snapshot};
use super::data::{
    ChildData, Cp, FILE_INTERNAL, assign_prop, assign_props, call_fn, call_method, call_method_key,
    concat_strs, copy_array_items, emit_ev, ensure_children_map, get_idx, get_prop, get_slot,
    js_str, keep_of, key_d, make_errno_exception, match_ascii_table, mk_cb, mk_rec, next_tick,
    obj_len, object_from_template, on_ev, put_d, put_prop, put_props, set_idx, set_slot, shared_fn,
    slice_from_1, strings_to_js_array, throw_arg_val, throw_not_built, to_str,
};
use super::run::{Options, SIGKILL};
use super::{channel, system_code, uv_of};
use crate::net::child::Near;
use crate::net::sock::SockKind;

/// Cached property read sites for `new ChildProcess()` fast path (indices 26..=29 are unused by
/// `events` [0..=5] and `stream` [6..=25]).
static SITE_CP_PROTO: ReadSite = ReadSite::new(26, "prototype");
static SITE_CP_EVENTS: ReadSite = ReadSite::new(27, "_events");
static SITE_CP_MAX_LISTENERS: ReadSite = ReadSite::new(28, "_maxListeners");
static SITE_EE_CALL: ReadSite = ReadSite::new(29, "call");

/// Special negative slot numbers for `stdio` (non-fd).
const K_PIPE: i32 = -1;
const K_IGNORE: i32 = -2;
const K_INHERIT: i32 = -3;
const K_IPC: i32 = -4;

/// The most descriptors of a child. (More than a process can have open by default.)
const MOST: usize = 1 << 16;

// ---- Process (_handle) class ---------------------------------------------------------------------

fn process_table(t: &mut HostTable) {
    t.file(FILE_INTERNAL);
    t.class("Process", 0, process_ctor);
    t.method("spawn", 2, process_spawn);
    t.method("kill", 1, process_kill);
    t.method("ref", 0, process_ref);
    t.method("unref", 0, process_unref);
    t.method("hasRef", 0, process_has_ref);
    t.method("close", 0, process_close);
}

#[cold]
#[inline(never)]
fn ensure_process_class<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> JsResult<Local<'s>> {
    let existing = d.item(cx, Cp::ProcessClass);
    if !existing.is_undefined() {
        return Ok(existing);
    }
    let priv_id = cx.new_private_name("#id");
    let priv_entry = cx.new_private_name("#entry");
    put_d(cx, d, Cp::PrivProcId, priv_id.value())?;
    put_d(cx, d, Cp::PrivProcEntry, priv_entry.value())?;

    let cls = cx.new_host_class(process_table, d.value(), None)?;
    let proto = cx.get(cls, "prototype")?;
    let spawn_fn = cx.get_v(proto, "spawn")?;
    let kill_fn = cx.get_v(proto, "kill")?;
    let ref_fn = cx.get_v(proto, "ref")?;
    let unref_fn = cx.get_v(proto, "unref")?;

    if let Some(proto_obj) = proto.as_object() {
        let onexit_k = cx.key("onexit");
        let tpl = cx.new_template(
            proto_obj,
            &[
                (onexit_k, Local::null()),
                (priv_id, Local::int32(0)),
                (priv_entry, Local::undefined()),
            ],
        );
        put_d(cx, d, Cp::LikeProcess, tpl.into())?;
    }
    put_d(cx, d, Cp::ProcessClass, cls.into())?;
    put_d(cx, d, Cp::ProcessProto, proto)?;
    put_d(cx, d, Cp::ProcessSpawnFn, spawn_fn)?;
    put_d(cx, d, Cp::ProcessKillFn, kill_fn)?;
    put_d(cx, d, Cp::ProcessRefFn, ref_fn)?;
    put_d(cx, d, Cp::ProcessUnrefFn, unref_fn)?;
    Ok(cls.into())
}

/// Allocates a new `Process` handle instance (fast template or fallback).
#[inline(never)]
fn new_process_instance<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> JsResult<Local<'s, JsObject>> {
    ensure_process_class(cx, d)?;
    if let Some(tpl) = d.like(cx, Cp::LikeProcess)
        && let Some(o) =
            cx.new_object_from(tpl, &[Local::null(), Local::int32(0), Local::undefined()])
    {
        return Ok(o);
    }
    let proto = d.item(cx, Cp::ProcessProto);
    let o = cx.new_object_with_proto(proto);
    put_prop(cx, o, "onexit", Local::null())?;
    let priv_id = key_d(cx, d, Cp::PrivProcId)?;
    let priv_entry = key_d(cx, d, Cp::PrivProcEntry)?;
    cx.private_define(o, priv_id, Local::int32(0));
    cx.private_define(o, priv_entry, Local::undefined());
    Ok(o)
}

fn process_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(nt) = new_target.as_object() else {
        return Err(
            cx.throw_type_error("Class constructor Process cannot be invoked without 'new'")
        );
    };
    let d = ChildData::of(cx, &args)?;
    let o = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    put_prop(cx, o, "onexit", Local::null())?;
    let priv_id = key_d(cx, d, Cp::PrivProcId)?;
    let priv_entry = key_d(cx, d, Cp::PrivProcEntry)?;
    cx.private_define(o, priv_id, Local::int32(0));
    cx.private_define(o, priv_entry, Local::undefined());
    Ok(o.into())
}

/// The descriptors of a new child, and our ends of its pipes (by its numbers).
#[derive(Default)]
pub(super) struct Stdio {
    pub(super) slots: Vec<Slot>,
    near: Vec<Option<Near>>,
}

/// Core Rust spawn on a `Process` handle; returns `None` on success or `Some((code, errno))` on error. The `Pipe`s of the
/// streams are in the private `#entry` of the handle then, by the numbers of the child.
#[inline(never)]
fn process_spawn_core<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    proc_obj: Local<'s, JsObject>,
    run_opts: Result<(Options, Vec<Option<Near>>), std::io::Error>,
) -> JsResult<Option<(&'static str, i32)>> {
    let rt = shared(cx)?;
    let (started, near) = match run_opts {
        Err(e) => (Err(e), Vec::new()),
        Ok((opts, near)) => {
            rt.out.flush();
            (rt.children.spawn(&rt.lp, opts), near)
        }
    };
    let (id, result) = match started {
        Ok((id, pid)) => (id, Ok(pid)),
        // (the streams of a child that did not start end at once: nobody has the other ends)
        Err(e) => (rt.children.none(&rt.lp).unwrap_or(0), Err(uv_of(&e))),
    };
    if id != 0 {
        scope::hold(cx, Held::Handle(id), "PROCESSWRAP", proc_obj)?;
    }
    let adopt_pipes = matches!(result, Ok(_) | Err(("EACCES" | "EAGAIN" | "ENOENT", _)));
    let k = keep_of(cx, d)?;
    let pipes = cx.new_array();
    if adopt_pipes {
        for (i, near) in near.into_iter().enumerate() {
            let Some(near) = near else { continue };
            let child = if result.is_ok() { id } else { 0 };
            let socket = rt.lp.socks(|net| net.sock_adopt(near, child));
            let pipe = net::handle_of(cx, k, SockKind::Pipe, socket)?;
            set_idx(cx, pipes.into(), i as u64, pipe)?;
        }
    }
    let priv_entry = key_d(cx, d, Cp::PrivProcEntry)?;
    cx.private_set(proc_obj, priv_entry, pipes);

    match result {
        Ok(pid) => {
            let priv_id = key_d(cx, d, Cp::PrivProcId)?;
            cx.private_set(proc_obj, priv_id, Local::number(f64::from(id)));
            let pid_key = key_d(cx, d, Cp::KeyPid)?;
            cx.put(proc_obj, pid_key, Local::number(f64::from(pid)))?;
            let map = ensure_children_map(cx, d)?;
            let id = Local::number(f64::from(id));
            cx.collection_set(map, ObjectClass::Map, id, proc_obj)?;
            Ok(None)
        }
        Err(pair) => Ok(Some(pair)),
    }
}

/// The `Pipe` of the descriptor `i` of the child of `handle`: undefined if there is none.
fn pipe_at<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    handle: Local<'s>,
    i: usize,
) -> JsResult<Local<'s>> {
    let entry = d.item(cx, Cp::PrivProcEntry);
    let pipes = cx
        .as_key(entry)
        .and_then(|k| cx.private_get(handle, k))
        .and_then(|v| v.as_object());
    match pipes {
        Some(pipes) => get_idx(cx, pipes, i as u64),
        None => Ok(Local::undefined()),
    }
}

/// `Process.prototype.spawn(options, slots)` when called from JS directly.
fn process_spawn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let Some(proc_obj) = this.as_object() else {
        return Err(cx.throw_type_error("Invalid Process receiver"));
    };
    let rt = shared(cx)?;
    let opts = options_from_js(cx, &rt, args.get(0), args.get(1))?;
    drop(rt);
    match process_spawn_core(cx, d, proc_obj, opts)? {
        None => Ok(Local::undefined()),
        Some((code, errno)) => make_uv_pair(cx, code, errno),
    }
}

/// `Process.prototype.kill(signal)`: returns `true`, `false`, or `[code, errno]`.
fn process_kill<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let priv_id = key_d(cx, d, Cp::PrivProcId)?;
    let id = cx
        .private_get(this, priv_id)
        .and_then(|v| v.as_number())
        .unwrap_or(0.0) as u32;
    if id == 0 {
        return Ok(Local::boolean(false));
    }
    let signal = cx.to_int32(args.get(0))?;
    match kill_by_id(cx, id, signal)? {
        Ok(sent) => Ok(Local::boolean(sent)),
        Err((code, errno)) => make_uv_pair(cx, code, errno),
    }
}

#[inline(never)]
fn kill_by_id(
    cx: &mut Cx<'_>,
    id: u32,
    signal: i32,
) -> JsResult<Result<bool, (&'static str, i32)>> {
    let rt = shared(cx)?;
    let signal = if cfg!(windows) && ![0, 2, 3, 15, 28].contains(&signal) {
        SIGKILL
    } else {
        signal
    };
    Ok(match rt.children.kill(id, signal) {
        Ok(sent) => Ok(sent),
        Err(e) if e.kind() == ErrorKind::Unsupported => Err(system_code("ENOSYS")),
        Err(e) => Err(uv_of(&e)),
    })
}

fn process_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    process_set_ref(cx, d, this, true)?;
    Ok(Local::undefined())
}

fn process_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    process_set_ref(cx, d, this, false)?;
    Ok(Local::undefined())
}

#[inline(never)]
fn process_set_ref<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    this: Local<'s>,
    on: bool,
) -> JsResult<()> {
    let priv_id = key_d(cx, d, Cp::PrivProcId)?;
    let id = cx
        .private_get(this, priv_id)
        .and_then(|v| v.as_number())
        .unwrap_or(0.0) as u32;
    if id != 0 {
        let rt = shared(cx)?;
        rt.children.set_ref(&rt.lp, id, on);
    }
    Ok(())
}

fn process_has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let priv_id = key_d(cx, d, Cp::PrivProcId)?;
    let id = cx.private_get(this, priv_id).and_then(|v| v.as_number());
    let id = id.unwrap_or(0.0) as u32;
    Ok(Local::boolean(shared(cx)?.children.has_ref(id)))
}

/// (the handle closes with the end of the child)
fn process_close<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// Builds `[code, errno]`.
#[cold]
#[inline(never)]
pub(super) fn make_uv_pair<'s>(cx: &mut Cx<'s>, code: &str, errno: i32) -> JsResult<Local<'s>> {
    let pair = cx.new_array();
    let code_js = js_str(cx, code)?;
    set_idx(cx, pair.into(), 0, code_js)?;
    set_idx(cx, pair.into(), 1, Local::int32(errno))?;
    Ok(pair.into())
}

/// The descriptors for the numbers `codes`; numbers of this process are copied now, before the arguments of the program
/// become texts. `blocking`: `spawnSync`, which reads and writes the pipes itself.
#[inline(never)]
pub(super) fn copy_stdio_slots(
    rt: &crate::state::Shared,
    codes: &[i32],
    blocking: bool,
) -> Result<Stdio, std::io::Error> {
    let mut stdio = Stdio::default();
    for (i, &code) in codes.iter().enumerate() {
        let mut near = None;
        let slot = match code {
            K_PIPE if blocking => Slot::Pipe,
            K_PIPE | K_IPC => {
                let (ours, theirs) = rt.lp.child_ends(code == K_IPC)?;
                near = Some(ours);
                Slot::File(theirs)
            }
            K_IGNORE if i < 3 => Slot::Null,
            K_IGNORE => Slot::Nothing,
            K_INHERIT => Slot::Inherit,
            fd if fd < 0 => return Err(std::io::Error::from(ErrorKind::InvalidInput)),
            fd => Slot::File(fs::copy(rt, fd)?),
        };
        stdio.slots.push(slot);
        stdio.near.push(near);
    }
    Ok(stdio)
}

/// Shared `Options` builder for `cp_spawn_direct` and `spawn_sync_inner`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn build_run_options(
    rt: &crate::state::Shared,
    file: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: Vec<String>,
    stdio: Result<Stdio, std::io::Error>,
    detached: bool,
    hide: bool,
    verbatim: bool,
    uid: Option<u32>,
    gid: Option<u32>,
) -> Result<(Options, Vec<Option<Near>>), std::io::Error> {
    let here = rt.proc.cwd.display().to_string();
    let abs_cwd = match cwd {
        Some(c) => Some(rt.proc.cwd.join(c).display().to_string()),
        // (a folder that is gone: the child starts there all the same)
        None if std::env::current_dir().map_or(true, |cur| cur == rt.proc.cwd) => None,
        None => Some(here.clone()),
    };
    let Stdio { slots, near } = stdio?;
    let options = Options {
        file,
        args,
        cwd: abs_cwd,
        search_cwd: here,
        env,
        stdio: slots,
        detached,
        hide,
        verbatim,
        uid,
        gid,
    };
    Ok((options, near))
}

/// How a child starts, and this program's ends of its pipes.
type Ready = (Options, Vec<Option<Near>>);

/// Extracts `Options` from a JS options object + slots array (for direct `child.spawn(options)`).
#[inline(never)]
fn options_from_js<'s>(
    cx: &mut Cx<'s>,
    rt: &crate::state::Shared,
    o: Local<'s>,
    slots_val: Local<'s>,
) -> JsResult<std::io::Result<Ready>> {
    let env_list = get_prop(cx, o, "envPairs")?;
    let env = js_strings(cx, env_list)?;
    let cwd_v = get_prop(cx, o, "cwd")?;
    let cwd = if cwd_v.is_undefined_or_null() {
        None
    } else {
        Some(to_str(cx, cwd_v)?)
    };
    let mut slots = Vec::new();
    if let Some(list) = slots_val.as_object() {
        for i in 0..obj_len(cx, list)?.min(MOST as u64) {
            slots.push(
                get_idx(cx, list, i)?
                    .as_number()
                    .map_or(K_IGNORE, |n| n as i32),
            );
        }
    }
    while slots.len() < 3 {
        slots.push(K_IGNORE);
    }
    let stdio_res = copy_stdio_slots(rt, &slots, false);
    let uid = get_prop(cx, o, "uid")?
        .as_number()
        .map(|n| (n as i32).cast_unsigned());
    let gid = get_prop(cx, o, "gid")?
        .as_number()
        .map(|n| (n as i32).cast_unsigned());
    let args_v = get_prop(cx, o, "args")?;
    let file_v = get_prop(cx, o, "file")?;
    let file = if file_v.is_undefined_or_null() {
        String::new()
    } else {
        to_str(cx, file_v)?
    };
    let args_vec = js_strings(cx, args_v)?;
    let detached = get_prop(cx, o, "detached")?.as_bool() == Some(true);
    let hide = get_prop(cx, o, "windowsHide")?.as_bool() == Some(true);
    let verbatim = get_prop(cx, o, "windowsVerbatimArguments")?.as_bool() == Some(true);
    Ok(build_run_options(
        rt, file, args_vec, cwd, env, stdio_res, detached, hide, verbatim, uid, gid,
    ))
}

/// Coerces an array-like JS value to `Vec<String>` (polling interrupts every 256 elements).
#[inline(never)]
pub(super) fn js_strings<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<String>> {
    let mut out = Vec::new();
    let Some(list) = v.as_object() else {
        return Ok(out);
    };
    let n = obj_len(cx, list)?;
    for i in 0..n {
        if (i & 255) == 255 {
            cx.poll_interrupt()?;
        }
        let item = get_idx(cx, list, i)?;
        out.push(to_str(cx, item)?);
    }
    Ok(out)
}

// ---- getValidStdio / stdioStringToArray / slotsOf ------------------------------------------------

/// Parsed representation of one `stdio` entry.
#[derive(Clone, Copy)]
pub(super) enum StdioEntry {
    Ignore,
    Pipe,
    Overlapped,
    Ipc,
    Inherit(i32),
    Fd(f64),
    /// A stream of this process: its descriptor.
    Wrap(i32),
}

/// Parsed `stdio`. A huge sparse array (`length = 2**32 - 1`) takes no memory: the entries end with the last one that is
/// not `'ignore'`.
pub(super) struct ParsedStdio<'s> {
    entries: Vec<StdioEntry>,
    len: usize,
    /// The number of the channel.
    pub(super) ipc: Option<usize>,
    /// `[number, value, ..]`: the streams of this process that the child gets.
    wraps: Option<Local<'s, JsArray>>,
}

impl ParsedStdio<'_> {
    pub(super) fn len(&self) -> usize {
        self.len
    }

    fn at(&self, i: usize) -> StdioEntry {
        self.entries.get(i).copied().unwrap_or(StdioEntry::Ignore)
    }
}

const STDIO_KEYWORDS: [&str; 5] = ["ignore", "pipe", "overlapped", "ipc", "inherit"];

/// Classifies a stdio keyword string via the shared non-unrolled ASCII table scanner.
#[inline(never)]
fn match_stdio_keyword<'s>(cx: &mut Cx<'s>, v: Local<'s>, i: i32) -> JsResult<Option<StdioEntry>> {
    Ok(match match_ascii_table(cx, v, &STDIO_KEYWORDS)? {
        Some(0) => Some(StdioEntry::Ignore),
        Some(1) => Some(StdioEntry::Pipe),
        Some(2) => Some(StdioEntry::Overlapped),
        Some(3) => Some(StdioEntry::Ipc),
        Some(4) => Some(StdioEntry::Inherit(i)),
        _ => None,
    })
}

/// `stdioStringToArray(stdio, channel)` (returns a JS Array).
#[inline(never)]
pub(super) fn stdio_string_to_array<'s>(
    cx: &mut Cx<'s>,
    stdio: Local<'s>,
    channel: Option<&str>,
) -> JsResult<Local<'s, JsArray>> {
    let out = cx.new_array();
    match match_stdio_keyword(cx, stdio, 0)? {
        Some(StdioEntry::Ignore | StdioEntry::Overlapped | StdioEntry::Pipe) => {
            for i in 0..3 {
                set_idx(cx, out.into(), i, stdio)?;
            }
        }
        Some(StdioEntry::Inherit(_)) => {
            for i in 0..3 {
                set_idx(cx, out.into(), i, Local::int32(i as i32))?;
            }
        }
        _ => {
            return Err(throw_arg_val(cx, "stdio", stdio, "is invalid"));
        }
    }
    if let Some(ch) = channel {
        let ch_js = js_str(cx, ch)?;
        set_idx(cx, out.into(), 3, ch_js)?;
    }
    Ok(out)
}

/// Parses `stdio` per Node's `getValidStdio(stdio, sync)`.
/// Returns `(parsed, js_stdio)`. When `build_js` is `true`, also returns the JS array of
/// `{ type, ... }` objects to assign to `options.stdio`.
#[inline(never)]
pub(super) fn parse_valid_stdio<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    stdio_val: Local<'s>,
    sync: bool,
    build_js: bool,
) -> JsResult<(ParsedStdio<'s>, Option<Local<'s, JsArray>>)> {
    let stdio_arr: Local<'s, JsArray> = if stdio_val.is_string() {
        stdio_string_to_array(cx, stdio_val, None)?
    } else if stdio_val.is_object() && cx.is_array_or_throw(stdio_val)? {
        if let Some(a) = stdio_val.as_array() {
            let len = cx.array_length(a).unwrap_or(0);
            for i in len..3 {
                cx.set_index(a, i, Local::undefined(), true)?;
            }
            a
        } else {
            let copy = cx.new_array();
            let obj = cx.to_object(stdio_val)?;
            let len = copy_array_items(cx, copy, obj, 0)?;
            for i in len..3 {
                set_idx(cx, copy.into(), i, Local::undefined())?;
            }
            copy
        }
    } else {
        return Err(throw_arg_val(cx, "stdio", stdio_val, "is invalid"));
    };

    let count = obj_len(cx, stdio_arr.into())?.max(3);
    let mut all = ParsedStdio {
        entries: Vec::with_capacity(4),
        len: 0,
        ipc: None,
        wraps: None,
    };
    let js_all = build_js.then(|| cx.new_array());

    for i in 0..count {
        if (i & 255) == 255 {
            cx.poll_interrupt()?;
        }
        let raw = get_idx(cx, stdio_arr.into(), i)?;
        let entry = if raw.is_undefined_or_null() {
            if i < 3 {
                StdioEntry::Pipe
            } else {
                StdioEntry::Ignore
            }
        } else if let Some(kw) = match_stdio_keyword(cx, raw, i as i32)? {
            if matches!(kw, StdioEntry::Ipc) {
                if sync {
                    return Err(errors::throw_with(cx, Code::IpcSyncFork, &[]));
                }
                if all.ipc.is_some() {
                    return Err(errors::throw_with(cx, Code::IpcOnePipe, &[]));
                }
                all.ipc = Some(all.len);
            }
            kw
        } else if let Some(n) = raw.as_number() {
            if n < 0.0 {
                StdioEntry::Pipe
            } else {
                StdioEntry::Fd(n)
            }
        } else if raw.is_object()
            && let Some(fd) = get_prop(cx, raw, "fd")?.as_number()
        {
            StdioEntry::Fd(fd)
        } else if process::is_view(cx, raw) || raw.is_string() {
            if !sync {
                let shown = inspect::inspect(cx, raw, 2)?;
                return Err(errors::throw_with(
                    cx,
                    Code::InvalidSyncForkInput,
                    &[&shown],
                ));
            }
            continue;
        } else if let Some(fd) = wrapped_fd(cx, d, raw)? {
            let wraps = match all.wraps {
                Some(wraps) => wraps,
                None => *all.wraps.insert(cx.new_array()),
            };
            let at = obj_len(cx, wraps.into())?;
            set_idx(cx, wraps.into(), at, raw)?;
            StdioEntry::Wrap(fd)
        } else {
            return Err(throw_arg_val(cx, "stdio", raw, "is invalid"));
        };

        if let Some(js) = js_all {
            let obj = stdio_entry_to_js(cx, d, entry, i)?;
            set_idx(cx, js.into(), all.len as u64, obj.into())?;
        }
        if all.len < 3 || !matches!(entry, StdioEntry::Ignore) {
            if all.len >= MOST {
                let what = "a child process with so many descriptors";
                return Err(throw_not_built(cx, what));
            }
            all.entries.resize(all.len, StdioEntry::Ignore);
            all.entries.push(entry);
        }
        all.len += 1;
    }
    Ok((all, js_all))
}

/// `getHandleWrapType(stdio)`, of its `handle` and of its `_handle`: the descriptor of a stream of `node:net`.
fn wrapped_fd<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, raw: Local<'s>) -> JsResult<Option<i32>> {
    match wrapped_handle(cx, d, raw)? {
        Some(handle) => {
            let fd = get_prop(cx, handle, "fd")?
                .as_number()
                .map_or(-1, |n| n as i32);
            if !cfg!(windows) && fd < 0 {
                let errno = uv::number_of("EINVAL");
                let ex = make_errno_exception(cx, "EINVAL", errno, "spawn")?;
                return Err(cx.throw(ex));
            }
            #[cfg(unix)]
            {
                let k = keep_of(cx, d)?;
                if let Some(id) = net::id(cx, k, handle)? {
                    // (an error: it has no descriptor, and the start of the child says so)
                    let _ = shared(cx)?.lp.socks_at(|net, rt| net.sock_lend(id, rt));
                }
            }
            Ok(Some(fd))
        }
        None => Ok(None),
    }
}

fn wrapped_handle<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    raw: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !raw.is_object() {
        return Ok(None);
    }
    let k = keep_of(cx, d)?;
    for name in ["handle", "_handle"] {
        let handle = get_prop(cx, raw, name)?;
        if net::sent(cx, k, handle)? == Some(net::Sent::Handle) {
            return Ok(Some(handle));
        }
    }
    Ok(None)
}

#[inline(never)]
fn stdio_entry_to_js<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    entry: StdioEntry,
    i: u64,
) -> JsResult<Local<'s, JsObject>> {
    match entry {
        StdioEntry::Ignore => {
            let s = js_str(cx, "ignore")?;
            object_from_template(cx, d, Cp::LikeStdioIgnore, &["type"], &[s])
        }
        StdioEntry::Pipe | StdioEntry::Overlapped => {
            let ty = if matches!(entry, StdioEntry::Overlapped) {
                "overlapped"
            } else {
                "pipe"
            };
            let s = js_str(cx, ty)?;
            object_from_template(
                cx,
                d,
                Cp::LikeStdioPipe,
                &["type", "readable", "writable"],
                &[s, Local::boolean(i == 0), Local::boolean(i != 0)],
            )
        }
        StdioEntry::Ipc => {
            let s = js_str(cx, "pipe")?;
            let o = object_from_template(cx, d, Cp::LikeStdioIgnore, &["type"], &[s])?;
            put_prop(cx, o, "ipc", Local::boolean(true))?;
            Ok(o)
        }
        StdioEntry::Inherit(fd) => {
            let s = js_str(cx, "inherit")?;
            object_from_template(
                cx,
                d,
                Cp::LikeStdioInherit,
                &["type", "fd"],
                &[s, Local::int32(fd)],
            )
        }
        StdioEntry::Fd(fd) => {
            let s = js_str(cx, "fd")?;
            object_from_template(
                cx,
                d,
                Cp::LikeStdioFd,
                &["type", "fd"],
                &[s, Local::number(fd)],
            )
        }
        StdioEntry::Wrap(_) => {
            let s = js_str(cx, "wrap")?;
            object_from_template(cx, d, Cp::LikeStdioIgnore, &["type"], &[s])
        }
    }
}

/// The numbers of `stdio` for [`copy_stdio_slots`].
#[inline(never)]
pub(super) fn slots_of(cx: &mut Cx<'_>, parsed: &ParsedStdio<'_>) -> JsResult<Vec<i32>> {
    let mut out = Vec::with_capacity(parsed.entries.len());
    for entry in &parsed.entries {
        out.push(match *entry {
            StdioEntry::Ignore => K_IGNORE,
            StdioEntry::Inherit(_) => K_INHERIT,
            StdioEntry::Ipc => K_IPC,
            // (Windows: a socket is no handle that a program could read)
            StdioEntry::Wrap(_) if cfg!(windows) => {
                let what = "a stream of this process as the stdio of a child process";
                return Err(throw_not_built(cx, what));
            }
            StdioEntry::Wrap(fd) => fd,
            StdioEntry::Fd(fd) => {
                if fd.is_finite() && fd.trunc() == fd && fd >= 0.0 && fd <= f64::from(i32::MAX) {
                    fd as i32
                } else {
                    K_IGNORE
                }
            }
            StdioEntry::Pipe | StdioEntry::Overlapped => K_PIPE,
        });
    }
    Ok(out)
}

// ---- ChildProcess class --------------------------------------------------------------------------

pub(super) fn child_process_table(t: &mut HostTable) {
    t.file(FILE_INTERNAL);
    t.function_class("ChildProcess", 0, cp_ctor);
    t.method("spawn", 1, cp_spawn)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("kill", 1, cp_kill)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("ref", 0, cp_ref)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("unref", 0, cp_unref)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method(WellKnownSymbol::DISPOSE, 0, cp_dispose)
        .named("")
        .attrs(PropAttrs::ALL)
        .constructs();
}

/// Lazily creates the `LikeChildProcess` instance template (exact Node 24.22.1 own-key order).
#[cold]
#[inline(never)]
fn ensure_cp_template<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if let Some(tpl) = d.like(cx, Cp::LikeChildProcess) {
        return Ok(Some(tpl));
    }
    let Some(cp_proto) = d.item(cx, Cp::ChildProcessProto).as_object() else {
        return Ok(None);
    };
    let ee = d.item(cx, Cp::EventEmitter);
    let Some((k_shape, k_capture)) = events::stream_symbols(cx, ee) else {
        return Ok(None);
    };
    let u = Local::undefined();
    let f = Local::boolean(false);
    let n = Local::null();
    let fields: [(Local<'s, JsKey>, Local<'s>); 13] = [
        (cx.key("_events"), u),
        (cx.key("_eventsCount"), Local::int32(0)),
        (cx.key("_maxListeners"), u),
        (cx.key("_closesNeeded"), Local::int32(1)),
        (cx.key("_closesGot"), Local::int32(0)),
        (cx.key("connected"), f),
        (cx.key("signalCode"), n),
        (cx.key("exitCode"), n),
        (cx.key("killed"), f),
        (cx.key("spawnfile"), n),
        (cx.key("_handle"), n),
        (k_shape, f),
        (k_capture, f),
    ];
    let tpl = cx.new_template(cp_proto, &fields);
    put_d(cx, d, Cp::LikeChildProcess, tpl.into())?;
    Ok(Some(tpl))
}

/// Verifies `ChildProcess.prototype` and `Process.prototype` chains have no setters, read-only
/// shadows, or proxies for any property written by `new ChildProcess()`. Cached by `prototype_changes()`.
#[inline]
fn is_cp_proto_safe<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> bool {
    let Some(now) = cx.prototype_changes() else {
        return false;
    };
    let seen = d.item(cx, Cp::ProtoFreeEpoch);
    if Local::number(f64::from(now)).is_same_bits(&seen) {
        return true;
    }
    check_cp_proto_safe(cx, d)
}

#[cold]
#[inline(never)]
fn check_cp_proto_safe<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> bool {
    if ensure_process_class(cx, d).is_err() {
        return false;
    }
    let Ok(Some(_)) = ensure_cp_template(cx, d) else {
        return false;
    };
    let Some(proc_proto) = d.item(cx, Cp::ProcessProto).as_object() else {
        return false;
    };
    let Ok(onexit_k) = key_d(cx, d, Cp::KeyOnexit) else {
        return false;
    };
    if !cx.reads_undefined(proc_proto, onexit_k) {
        return false;
    }
    let Some(cp_proto) = d.item(cx, Cp::ChildProcessProto).as_object() else {
        return false;
    };
    let ee = d.item(cx, Cp::EventEmitter);
    let Some((k_shape, k_capture)) = events::stream_symbols(cx, ee) else {
        return false;
    };
    for name in [
        "_closesNeeded",
        "_closesGot",
        "connected",
        "signalCode",
        "exitCode",
        "killed",
        "spawnfile",
        "_handle",
    ] {
        let k = cx.key(name);
        if !cx.reads_undefined(cp_proto, k) {
            return false;
        }
    }
    if !cx.reads_undefined(cp_proto, k_shape) {
        return false;
    }
    // `_events`, `_eventsCount`, `_maxListeners`, and `kCapture` live on `EventEmitter.prototype`:
    // verify ordinary prototype chain and that the first own descriptor (if any) is writable data.
    for key in [
        cx.key("_events"),
        cx.key("_eventsCount"),
        cx.key("_maxListeners"),
        k_capture,
    ] {
        if cx.stored_prop(cp_proto.into(), key).is_none() {
            return false;
        }
        let mut cur: Local<'s> = cp_proto.into();
        while let Some(obj) = cur.as_object() {
            let Ok(desc_opt) = cx.get_own_property(obj, key) else {
                return false;
            };
            if let Some(desc) = desc_opt {
                if desc.value.is_none() || desc.writable != Some(true) {
                    return false;
                }
                break;
            }
            let Ok(next) = cx.get_prototype_of(obj) else {
                return false;
            };
            cur = next;
        }
    }
    if let Some(now) = cx.prototype_changes() {
        let _ = put_d(cx, d, Cp::ProtoFreeEpoch, Local::number(f64::from(now)));
    }
    true
}

/// Fast-path `new ChildProcess()` using `LikeProcess` and `LikeChildProcess` templates.
/// Returns `Ok(None)` whenever JS hooks, prototype mutations, or `set_human_fast_paths(false)`
/// require the full step-by-step path.
#[inline(never)]
fn try_fast_new_child_process<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if !is_cp_proto_safe(cx, d) {
        return Ok(None);
    }
    let cp_class = d.item(cx, Cp::ChildProcessClass);
    let cp_proto = d.item(cx, Cp::ChildProcessProto);
    if !cx
        .read_site(&SITE_CP_PROTO, cp_class)
        .is_some_and(|p| p.is_same_bits(&cp_proto))
    {
        return Ok(None);
    }
    if !cx
        .read_site(&SITE_CP_EVENTS, cp_proto)
        .is_some_and(|v| v.is_undefined())
    {
        return Ok(None);
    }
    if !cx
        .read_site(&SITE_CP_MAX_LISTENERS, cp_proto)
        .is_some_and(|v| v.is_undefined() || !cx.to_boolean(v))
    {
        return Ok(None);
    }
    let ee = d.item(cx, Cp::EventEmitter);
    if !cx
        .read_site(&SITE_EE_CALL, ee)
        .is_some_and(|c| cx.is_intrinsic(c, IntrinsicId::FunctionPrototypeCall))
    {
        return Ok(None);
    }
    let Some(capture) = events::fast_stream_init_capture(cx, ee, false) else {
        return Ok(None);
    };
    let Some(like_proc) = d.like(cx, Cp::LikeProcess) else {
        return Ok(None);
    };
    let Some(like_cp) = d.like(cx, Cp::LikeChildProcess) else {
        return Ok(None);
    };

    let onexit_rec = cx.new_record(&[d.value(), Local::undefined()]);
    let onexit = cx.new_builtin_closure(cp_onexit, "", 2, onexit_rec);
    let Some(handle) = cx.new_object_from(
        like_proc,
        &[onexit.into(), Local::int32(0), Local::undefined()],
    ) else {
        return Ok(None);
    };
    let ev_obj = cx.new_instance(Local::null());
    let f = Local::boolean(false);
    let n = Local::null();
    let Some(child) = cx.new_object_from(
        like_cp,
        &[
            ev_obj.into(),
            Local::int32(0),
            Local::undefined(),
            Local::int32(1),
            Local::int32(0),
            f,
            n,
            n,
            f,
            n,
            handle.into(),
            f,
            capture,
        ],
    ) else {
        return Ok(None);
    };
    if !cx.set_dense_item(onexit_rec, 1, child) {
        set_slot(cx, onexit_rec, 1, child.into())?;
    }
    Ok(Some(child))
}

/// Initializes a `ChildProcess` receiver (works for `new ChildProcess()`, subclasses, and `ChildProcess.call(obj)`).
fn cp_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    if new_target.is_same_bits(&d.item(cx, Cp::ChildProcessClass))
        && let Some(child) = try_fast_new_child_process(cx, d)?
    {
        tell(cx, "child_process", child.into(), None)?;
        return Ok(child.into());
    }
    let target: Local<'s> = match new_target.as_object() {
        Some(nt) => cx
            .ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?
            .into(),
        None => this,
    };
    init_child_process(cx, d, target)?;
    tell(cx, "child_process", target, None)?;
    Ok(if new_target.is_object() {
        target
    } else {
        Local::undefined()
    })
}

/// Shared body of `new ChildProcess()` / `ChildProcess.call(target)` (slow / subclass / call path).
#[inline(never)]
pub(super) fn init_child_process<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    target: Local<'s>,
) -> JsResult<()> {
    let ee = d.item(cx, Cp::EventEmitter);
    if cx
        .read_site(&SITE_EE_CALL, ee)
        .is_some_and(|c| cx.is_intrinsic(c, IntrinsicId::FunctionPrototypeCall))
    {
        cx.call(ee, target, &[])?;
    } else {
        call_method(cx, ee, "call", &[target])?;
    }

    let handle = new_process_instance(cx, d)?;
    assign_props(
        cx,
        target,
        &[
            ("_closesNeeded", Local::int32(1)),
            ("_closesGot", Local::int32(0)),
            ("connected", Local::boolean(false)),
            ("signalCode", Local::null()),
            ("exitCode", Local::null()),
            ("killed", Local::boolean(false)),
            ("spawnfile", Local::null()),
            ("_handle", handle.into()),
        ],
    )?;

    let onexit_rec = mk_rec(cx, &[d.value(), target]);
    let onexit = mk_cb(cx, cp_onexit, "", 2, onexit_rec.into());
    let onexit_key = key_d(cx, d, Cp::KeyOnexit)?;
    cx.put(handle, onexit_key, onexit)?;
    Ok(())
}

/// Constructs a direct `new ChildProcess()`.
#[inline(never)]
pub(super) fn new_child_process<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
) -> JsResult<Local<'s, JsObject>> {
    if let Some(child) = try_fast_new_child_process(cx, d)? {
        tell(cx, "child_process", child.into(), None)?;
        return Ok(child);
    }
    let cp_class = d.object(cx, Cp::ChildProcessClass)?;
    let obj = cx.ordinary_create_from_constructor(cp_class, IntrinsicId::ObjectPrototype)?;
    init_child_process(cx, d, obj.into())?;
    tell(cx, "child_process", obj.into(), None)?;
    Ok(obj)
}

/// `channel(name).publish({ process, [key]: value })`, if somebody listens.
fn tell<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    process: Local<'s>,
    more: Option<(&str, Local<'s>)>,
) -> JsResult<()> {
    diagnostics_channel::tell(cx, name, |cx| {
        let o = cx.new_object();
        cx.create_data_property_or_throw(o, "process", process)?;
        if let Some((key, v)) = more {
            cx.create_data_property_or_throw(o, key, v)?;
        }
        Ok(o.into())
    })
}

const SPAWN_START: &str = "tracing:child_process.spawn:start";
const SPAWN_END: &str = "tracing:child_process.spawn:end";
const SPAWN_ERROR: &str = "tracing:child_process.spawn:error";

/// Decodes either a negative libuv errno number or an internal `[code, errno]` pair.
#[cold]
#[inline(never)]
fn decode_uv_err<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<(String, i32)> {
    if let Some(n) = v.as_number()
        && n < 0.0
    {
        let errno = n as i32;
        let (code, _) = uv::code_and_text(errno);
        return Ok((code, errno));
    }
    let obj = cx.to_object(v)?;
    let c_v = get_idx(cx, obj, 0)?;
    let c = to_str(cx, c_v)?;
    let e = get_idx(cx, obj, 1)?.as_number().unwrap_or(0.0) as i32;
    Ok((c, e))
}

/// `this._handle.onexit = (exitCode, signalCode) => { ... }`.
fn cp_onexit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(rec) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(d) = ChildData::from(get_slot(cx, rec, 0)) else {
        return Ok(Local::undefined());
    };
    let child = get_slot(cx, rec, 1);
    let exit_code = args.get(0);
    let signal_code = args.get(1);

    // `exitCode` may be `[code, errno]` (our internal error pair) or a negative errno number
    // (if user code invokes `child._handle.onexit(-2, null)` directly).
    let failed: Option<(String, i32)> = if exit_code.is_object()
        || (!cx.to_boolean(signal_code) && exit_code.as_number().is_some_and(|n| n < 0.0))
    {
        Some(decode_uv_err(cx, exit_code)?)
    } else {
        None
    };

    if cx.to_boolean(signal_code) {
        assign_prop(cx, child, "signalCode", signal_code)?;
    } else {
        let code_val = match &failed {
            Some((_, errno)) => Local::int32(*errno),
            None => exit_code,
        };
        assign_prop(cx, child, "exitCode", code_val)?;
    }

    let stdin = get_prop(cx, child, "stdin")?;
    if cx.to_boolean(stdin) {
        call_method(cx, stdin, "destroy", &[])?;
    }

    assign_prop(cx, child, "_handle", Local::null())?;

    if let Some((code, errno)) = failed {
        let spawnfile = get_prop(cx, child, "spawnfile")?;
        let has_file = cx.to_boolean(spawnfile);
        let syscall = if has_file {
            let sf = to_str(cx, spawnfile)?;
            concat_strs(&["spawn ", &sf])
        } else {
            String::from("spawn")
        };
        let err = make_errno_exception(cx, &code, errno, &syscall)?;
        if has_file {
            assign_prop(cx, err.into(), "path", spawnfile)?;
        }
        let spawnargs = get_prop(cx, child, "spawnargs")?;
        let sliced = slice_from_1(cx, spawnargs)?;
        assign_prop(cx, err.into(), "spawnargs", sliced)?;
        emit_ev(cx, d, child, "error", &[err.into()])?;
    } else {
        let ec = get_prop(cx, child, "exitCode")?;
        let sc = get_prop(cx, child, "signalCode")?;
        emit_ev(cx, d, child, "exit", &[ec, sc])?;
    }

    let flush = shared_fn(cx, d, Cp::FnFlushStdio, "flushStdio", 1, flush_stdio)?;
    next_tick(cx, d, flush, &[child])?;
    maybe_close(cx, d, child)?;
    Ok(Local::undefined())
}

fn flush_stdio<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let subprocess = args.get(0);
    let stdio = get_prop(cx, subprocess, "stdio")?;
    let Some(arr) = stdio.as_object() else {
        return Ok(Local::undefined());
    };
    let len = obj_len(cx, arr)?;
    for i in 0..len {
        let stream = get_idx(cx, arr, i)?;
        if !cx.to_boolean(stream) {
            continue;
        }
        let readable = get_prop(cx, stream, "readable")?;
        if !cx.to_boolean(readable) {
            continue;
        }
        if let Some(key) = cx.as_key(d.item(cx, Cp::SymUsedAsStdio)) {
            let used = cx.get_v(stream, key)?;
            if cx.to_boolean(used) {
                continue;
            }
        }
        call_method(cx, stream, "resume", &[])?;
    }
    Ok(Local::undefined())
}

pub(super) fn maybe_close<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    subprocess: Local<'s>,
) -> JsResult<()> {
    let got = get_prop(cx, subprocess, "_closesGot")?
        .as_number()
        .unwrap_or(0.0)
        + 1.0;
    assign_prop(cx, subprocess, "_closesGot", Local::number(got))?;
    let needed = get_prop(cx, subprocess, "_closesNeeded")?
        .as_number()
        .unwrap_or(0.0);
    if got == needed {
        let ec = get_prop(cx, subprocess, "exitCode")?;
        let sc = get_prop(cx, subprocess, "signalCode")?;
        emit_ev(cx, d, subprocess, "close", &[ec, sc])?;
    }
    Ok(())
}

fn on_error_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let self_obj = args.get(0);
    let err = args.get(1);
    let handle = get_prop(cx, self_obj, "_handle")?;
    call_method(cx, handle, "onexit", &[err])?;
    Ok(Local::undefined())
}

fn on_spawn_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    emit_ev(cx, d, args.get(0), "spawn", &[])?;
    Ok(Local::undefined())
}

fn socket_close_listener<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(rec) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(d) = ChildData::from(get_slot(cx, rec, 0)) else {
        return Ok(Local::undefined());
    };
    let child = get_slot(cx, rec, 1);
    maybe_close(cx, d, child)?;
    Ok(Local::undefined())
}

/// Validates `options.serialization` (must be undefined, `'json'`, or `'advanced'`). True: `'advanced'`.
#[inline(never)]
pub(super) fn validate_serialization<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    if v.is_undefined() {
        return Ok(false);
    }
    if let Some(i) = match_ascii_table(cx, v, &["json", "advanced"])? {
        return Ok(i == 1);
    }
    Err(throw_arg_val(
        cx,
        "options.serialization",
        v,
        "must be one of: undefined, 'json', 'advanced'",
    ))
}

/// `ChildProcess.prototype.spawn(options)`.
fn cp_spawn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let options = args.get(0);
    validate::object(cx, options, "options".into(), 0)?;

    let raw_stdio = get_prop(cx, options, "stdio")?;
    let stdio_in = if cx.to_boolean(raw_stdio) {
        raw_stdio
    } else {
        js_str(cx, "pipe")?
    };
    let (parsed, js_stdio) = parse_valid_stdio(cx, d, stdio_in, false, true)?;
    if let Some(js_stdio) = js_stdio {
        assign_prop(cx, options, "stdio", js_stdio.into())?;
    }

    let ser = get_prop(cx, options, "serialization")?;
    let advanced = validate_serialization(cx, ser)?;

    if let Some(fd) = parsed.ipc {
        let mut env_pairs = get_prop(cx, options, "envPairs")?;
        if env_pairs.is_undefined() {
            env_pairs = cx.new_array().into();
            assign_prop(cx, options, "envPairs", env_pairs)?;
        } else {
            validate::array(cx, env_pairs, "options.envPairs".into())?;
        }
        for pair in channel::env_of(fd, advanced) {
            let pair = js_str(cx, &pair)?;
            call_method(cx, env_pairs, "push", &[pair])?;
        }
    }

    let file = get_prop(cx, options, "file")?;
    validate::string(cx, file, "options.file".into())?;
    assign_prop(cx, this, "spawnfile", file)?;

    let raw_args = get_prop(cx, options, "args")?;
    if raw_args.is_undefined() {
        let empty = cx.new_array();
        assign_prop(cx, this, "spawnargs", empty.into())?;
    } else {
        validate::array(cx, raw_args, "options.args".into())?;
        assign_prop(cx, this, "spawnargs", raw_args)?;
    }

    let slots = slots_of(cx, &parsed)?;
    tell(cx, SPAWN_START, this, Some(("options", options)))?;
    let handle = get_prop(cx, this, "_handle")?;

    // Resolve `handle.spawn` ONCE: native fast path when unmodified, else invoke the resolved fn.
    let err_pair: Option<(String, i32)> =
        match resolve_custom_handle_method(cx, d, handle, Cp::KeySpawn, Cp::ProcessSpawnFn)? {
            None => {
                let proc_obj = cx.to_object(handle)?;
                let rt = shared(cx)?;
                let slots_arr = slots_to_js_array(cx, &slots)?;
                let run_opts = options_from_js(cx, &rt, options, slots_arr)?;
                drop(rt);
                process_spawn_core(cx, d, proc_obj, run_opts)?.map(|(c, e)| (c.to_owned(), e))
            }
            Some(spawn_fn) => call_custom_handle_spawn(cx, handle, spawn_fn, options, &slots)?,
        };

    finish_cp_spawn(cx, d, this, handle, (&parsed, advanced), err_pair)
}

/// Calls an already-resolved custom `handle.spawn(options, slots)` without re-reading the property,
/// decoding either Node's numeric errno return (`0` / negative errno) or ep9's `undefined` /
/// `[code, errno]` pair.
#[cold]
#[inline(never)]
fn call_custom_handle_spawn<'s>(
    cx: &mut Cx<'s>,
    handle: Local<'s>,
    spawn_fn: Local<'s>,
    options: Local<'s>,
    slots: &[i32],
) -> JsResult<Option<(String, i32)>> {
    if !spawn_fn.is_callable() {
        return Err(cx.throw_type_error("spawn is not a function"));
    }
    let slots_arr = slots_to_js_array(cx, slots)?;
    let res = call_fn(cx, spawn_fn, handle, &[options, slots_arr])?;
    if res.is_undefined() || res.as_number() == Some(0.0) {
        return Ok(None);
    }
    Ok(Some(decode_uv_err(cx, res)?))
}

/// Materializes normalized JS `options` from the immutable pre-validation `snapshot`.
/// When `parsed` is `Some`, also sets `options.stdio` from the already-parsed entries without
/// re-evaluating user getters.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn materialize_spawn_options<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    snapshot: OptsSnapRef<'_, 's>,
    parsed: Option<&ParsedStdio<'s>>,
    file_str: &str,
    args_js: Local<'s>,
    cwd: Option<&str>,
    env_pairs: &[String],
    detached: bool,
    hide: bool,
    verbatim: bool,
) -> JsResult<Local<'s, JsObject>> {
    let dst = materialize_snapshot(cx, snapshot)?;
    if let Some(parsed) = parsed {
        let js_stdio = cx.new_array();
        for i in 0..parsed.len {
            let o = stdio_entry_to_js(cx, d, parsed.at(i), i as u64)?;
            set_idx(cx, js_stdio.into(), i as u64, o.into())?;
        }
        put_prop(cx, dst, "stdio", js_stdio.into())?;
    }
    let env_js = strings_to_js_array(cx, env_pairs)?;
    let cwd_js = match cwd {
        Some(c) => js_str(cx, c)?,
        None => Local::undefined(),
    };
    let file_js = js_str(cx, file_str)?;
    put_props(
        cx,
        dst,
        &[
            ("args", args_js),
            ("cwd", cwd_js),
            ("detached", Local::boolean(detached)),
            ("envPairs", env_js),
            ("file", file_js),
            ("windowsHide", Local::boolean(hide)),
            ("windowsVerbatimArguments", Local::boolean(verbatim)),
        ],
    )?;
    Ok(dst)
}

/// Fast path invoked by `child_process.spawn` when `ChildProcess.prototype.spawn` is unmodified.
/// Skips allocating intermediate JS `normalizedOptions`, `envPairs`, and `stdio` descriptor objects
/// unless a stdio getter or property setter replaces `_handle` / `_handle.spawn` during setup.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn cp_spawn_direct<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    child: Local<'s, JsObject>,
    snapshot: OptsSnapRef<'_, 's>,
    stdio_val: Local<'s>,
    serialization_val: Local<'s>,
    file_str: String,
    args_js: Local<'s, JsArray>,
    cwd: Option<String>,
    mut env_pairs: Vec<String>,
    detached: bool,
    hide: bool,
    verbatim: bool,
    uid: Option<u32>,
    gid: Option<u32>,
) -> JsResult<()> {
    let stdio_in = if cx.to_boolean(stdio_val) {
        stdio_val
    } else {
        js_str(cx, "pipe")?
    };
    let (parsed, _) = parse_valid_stdio(cx, d, stdio_in, false, false)?;
    let advanced = validate_serialization(cx, serialization_val)?;
    if let Some(fd) = parsed.ipc {
        env_pairs.extend(channel::env_of(fd, advanced));
    }

    let file_js = js_str(cx, &file_str)?;
    assign_prop(cx, child.into(), "spawnfile", file_js)?;
    assign_prop(cx, child.into(), "spawnargs", args_js.into())?;

    let slots = slots_of(cx, &parsed)?;
    if diagnostics_channel::any(&*shared(cx)?) {
        let opts = materialize_spawn_options(
            cx,
            d,
            snapshot,
            Some(&parsed),
            &file_str,
            args_js.into(),
            cwd.as_deref(),
            &env_pairs,
            detached,
            hide,
            verbatim,
        )?;
        let opts = Some(("options", opts.into()));
        tell(cx, SPAWN_START, child.into(), opts)?;
    }
    // Read `_handle` and resolve `_handle.spawn` ONCE AFTER observable setup steps (stdio getters /
    // property setters may have replaced `_handle` or `_handle.spawn`).
    let handle = get_prop(cx, child.into(), "_handle")?;

    let err_pair =
        match resolve_custom_handle_method(cx, d, handle, Cp::KeySpawn, Cp::ProcessSpawnFn)? {
            None => {
                let proc_obj = cx.to_object(handle)?;
                // Duplicate numeric stdio fds BEFORE coercing JS args so `arg.toString()` closing
                // or reopening an fd cannot redirect the child's stdio.
                let stdio_res = {
                    let rt = shared(cx)?;
                    copy_stdio_slots(&rt, &slots, false)
                };
                let args_vec = js_strings(cx, args_js.into())?;
                let rt = shared(cx)?;
                let run_opts = build_run_options(
                    &rt, file_str, args_vec, cwd, env_pairs, stdio_res, detached, hide, verbatim,
                    uid, gid,
                );
                drop(rt);
                process_spawn_core(cx, d, proc_obj, run_opts)?.map(|(c, e)| (c.to_owned(), e))
            }
            Some(spawn_fn) => {
                let opts = materialize_spawn_options(
                    cx,
                    d,
                    snapshot,
                    Some(&parsed),
                    &file_str,
                    args_js.into(),
                    cwd.as_deref(),
                    &env_pairs,
                    detached,
                    hide,
                    verbatim,
                )?;
                call_custom_handle_spawn(cx, handle, spawn_fn, opts.into(), &slots)?
            }
        };

    let _ = finish_cp_spawn(cx, d, child.into(), handle, (&parsed, advanced), err_pair)?;
    Ok(())
}

/// Shared post-`handle.spawn` steps: schedule `onSpawnNT`/`onErrorNT`, set `pid`, build stdio sockets,
/// and assign `stdin`, `stdout`, `stderr`, `stdio` in exact Node 24.22.1 own-key order.
/// Closes any adopted stdio pipes stored on `handle` when `finish_cp_spawn` exits early without
/// handing them to `net.Socket` instances.
fn close_adopted_pipes<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, handle: Local<'s>) -> JsResult<()> {
    let entry = d.item(cx, Cp::PrivProcEntry);
    let Some(key) = cx.as_key(entry) else {
        return Ok(());
    };
    let Some(pipes) = cx.private_get(handle, key).and_then(|v| v.as_object()) else {
        return Ok(());
    };
    cx.private_set(handle, key, Local::undefined());
    let k = keep_of(cx, d)?;
    for i in 0..obj_len(cx, pipes)? {
        let pipe = get_idx(cx, pipes, i)?;
        if pipe.is_object() {
            net::close(cx, k, pipe)?;
        }
    }
    Ok(())
}

#[inline(never)]
fn finish_cp_spawn<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    this: Local<'s>,
    handle: Local<'s>,
    (stdio, advanced): (&ParsedStdio<'s>, bool),
    err_pair: Option<(String, i32)>,
) -> JsResult<Local<'s>> {
    let ret_code = match &err_pair {
        None => {
            tell(cx, SPAWN_END, this, None)?;
            let f = shared_fn(cx, d, Cp::FnOnSpawnNt, "onSpawnNT", 1, on_spawn_nt)?;
            next_tick(cx, d, f, &[this])?;
            0
        }
        Some((code, errno))
            if matches!(
                code.as_str(),
                "EACCES" | "EAGAIN" | "EMFILE" | "ENFILE" | "ENOENT"
            ) =>
        {
            if diagnostics_channel::any(&*shared(cx)?) {
                let e = make_errno_exception(cx, code, *errno, "spawn")?;
                tell(cx, SPAWN_ERROR, this, Some(("error", e.into())))?;
            }
            let pair = make_uv_pair(cx, code, *errno)?;
            let f = shared_fn(cx, d, Cp::FnOnErrorNt, "onErrorNT", 2, on_error_nt)?;
            next_tick(cx, d, f, &[this, pair])?;
            if code == "EMFILE" || code == "ENFILE" {
                close_adopted_pipes(cx, d, handle)?;
                return Ok(Local::int32(*errno));
            }
            *errno
        }
        Some((code, errno)) => {
            close_adopted_pipes(cx, d, handle)?;
            assign_prop(cx, this, "_handle", Local::null())?;
            let ex = make_errno_exception(cx, code, *errno, "spawn")?;
            tell(cx, SPAWN_ERROR, this, Some(("error", ex.into())))?;
            return Err(cx.throw(ex));
        }
    };

    let pid_key = key_d(cx, d, Cp::KeyPid)?;
    let pid = cx.get_v(handle, pid_key)?;
    assign_prop(cx, this, "pid", pid)?;

    let k = keep_of(cx, d)?;
    let mut std3 = [Local::null(); 3];
    let stdio_out = cx.new_array();
    let mut close_cb: Option<Local<'s>> = None;
    let mut ipc = None;
    let mut wraps = 0;
    for i in 0..stdio.len {
        let mut shown = Local::null();
        match stdio.at(i) {
            StdioEntry::Ipc => {
                ipc = Some(pipe_at(cx, d, handle, i)?);
                add_close(cx, this)?;
            }
            StdioEntry::Wrap(_) => {
                let list = stdio.wraps.map(JsArrayItem);
                let stream = list.map_or(Local::undefined(), |list| list.at(cx, wraps));
                wraps += 1;
                if let Some(handle) = wrapped_handle(cx, d, stream)? {
                    net::stop_as_stdio(cx, handle, stream)?;
                }
                let key = used_as_stdio(cx, d)?;
                cx.put(stream, key, Local::boolean(true))?;
            }
            StdioEntry::Pipe | StdioEntry::Overlapped => {
                let pipe = pipe_at(cx, d, handle, i)?;
                shown = net::socket(cx, k, pipe, i > 0, None)?;
                if i > 0 {
                    add_close(cx, this)?;
                    let cb = match close_cb {
                        Some(cb) => cb,
                        None => {
                            let rec = mk_rec(cx, &[d.value(), this]);
                            let f = mk_cb(cx, socket_close_listener, "", 0, rec.into());
                            *close_cb.insert(f)
                        }
                    };
                    on_ev(cx, shown, "on", "close", cb)?;
                }
            }
            StdioEntry::Ignore | StdioEntry::Inherit(_) | StdioEntry::Fd(_) => {}
        }
        if let Some(to) = std3.get_mut(i) {
            *to = shown;
        }
        set_idx(cx, stdio_out.into(), i as u64, shown)?;
    }

    // Exact Node 24.22.1 own-key order: `stdin`, `stdout`, `stderr`, `stdio`.
    assign_props(
        cx,
        this,
        &[
            ("stdin", std3[0]),
            ("stdout", std3[1]),
            ("stderr", std3[2]),
            ("stdio", stdio_out.into()),
        ],
    )?;
    if let Some(pipe) = ipc
        && pipe.is_object()
    {
        let pid = get_prop(cx, this, "pid")?;
        channel::set_up(cx, d, this, (pipe, pid), advanced)?;
    }

    Ok(Local::int32(ret_code))
}

/// An array of this module.
#[derive(Clone, Copy)]
struct JsArrayItem<'s>(Local<'s, JsArray>);

impl<'s> JsArrayItem<'s> {
    fn at(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        get_slot(cx, self.0, i)
    }
}

/// `subprocess._closesNeeded++`.
fn add_close<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<()> {
    let needed = get_prop(cx, this, "_closesNeeded")?.as_number();
    assign_prop(
        cx,
        this,
        "_closesNeeded",
        Local::number(needed.unwrap_or(1.0) + 1.0),
    )
}

/// The symbol `kIsUsedAsStdio`: [`flush_stdio`] leaves a stream with it alone.
fn used_as_stdio<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> JsResult<Local<'s, JsKey>> {
    if d.item(cx, Cp::SymUsedAsStdio).is_undefined() {
        let text = cx.new_string("kIsUsedAsStdio")?;
        let symbol = cx.new_symbol(text)?;
        put_d(cx, d, Cp::SymUsedAsStdio, symbol.into())?;
    }
    key_d(cx, d, Cp::SymUsedAsStdio)
}

#[cold]
#[inline(never)]
fn slots_to_js_array<'s>(cx: &mut Cx<'s>, slots: &[i32]) -> JsResult<Local<'s>> {
    let arr = cx.new_array();
    for (i, code) in slots.iter().enumerate() {
        set_idx(cx, arr.into(), i as u64, Local::int32(*code))?;
    }
    Ok(arr.into())
}

/// Resolves `handle[key_slot]` ONCE. Returns `Ok(None)` when `handle` is one of our native
/// `Process` instances AND the resolved method is unmodified (`fn_slot`); otherwise returns
/// `Ok(Some(method))` so the caller invokes that exact value without re-reading the property.
#[inline(never)]
fn resolve_custom_handle_method<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    handle: Local<'s>,
    key_slot: Cp,
    fn_slot: Cp,
) -> JsResult<Option<Local<'s>>> {
    let key = key_d(cx, d, key_slot)?;
    let actual = cx.get_v(handle, key)?;
    let priv_id = d.item(cx, Cp::PrivProcId);
    let is_native = cx
        .as_key(priv_id)
        .and_then(|k| cx.private_get(handle, k))
        .is_some()
        && actual.is_same_bits(&d.item(cx, fn_slot));
    Ok((!is_native).then_some(actual))
}

/// `ChildProcess.prototype.kill(sig)`.
fn cp_kill<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let sig = args.get(0);
    let signal = if sig.as_number() == Some(0.0) {
        0
    } else if sig.is_undefined() {
        let term = js_str(cx, "SIGTERM")?;
        convert_to_valid_signal(cx, term)?
    } else {
        convert_to_valid_signal(cx, sig)?
    };

    let handle = get_prop(cx, this, "_handle")?;
    if cx.to_boolean(handle) {
        let outcome: Result<bool, (String, i32)> =
            match resolve_custom_handle_method(cx, d, handle, Cp::KeyKill, Cp::ProcessKillFn)? {
                None => {
                    let priv_id = key_d(cx, d, Cp::PrivProcId)?;
                    let id = cx
                        .private_get(handle, priv_id)
                        .and_then(|v| v.as_number())
                        .unwrap_or(0.0) as u32;
                    if id == 0 {
                        Ok(false)
                    } else {
                        kill_by_id(cx, id, signal)?.map_err(|(c, e)| (c.to_owned(), e))
                    }
                }
                Some(kill_fn) => {
                    if !kill_fn.is_callable() {
                        return Err(cx.throw_type_error("kill is not a function"));
                    }
                    let sent = call_fn(cx, kill_fn, handle, &[Local::int32(signal)])?;
                    if sent.as_bool() == Some(true) || sent.as_number() == Some(0.0) {
                        Ok(true)
                    } else if sent.as_bool() == Some(false) {
                        Ok(false)
                    } else {
                        Err(decode_uv_err(cx, sent)?)
                    }
                }
            };

        match outcome {
            Ok(true) => {
                assign_prop(cx, this, "killed", Local::boolean(true))?;
                return Ok(Local::boolean(true));
            }
            Ok(false) => {}
            Err((code, _)) if code == "ESRCH" => {}
            Err((code, errno)) if code == "EINVAL" || code == "ENOSYS" => {
                let ex = make_errno_exception(cx, &code, errno, "kill")?;
                return Err(cx.throw(ex));
            }
            Err((code, errno)) => {
                let ex = make_errno_exception(cx, &code, errno, "kill")?;
                emit_ev(cx, d, this, "error", &[ex.into()])?;
            }
        }
    }
    Ok(Local::boolean(false))
}

/// `ChildProcess.prototype[Symbol.dispose]()`.
fn cp_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let killed = get_prop(cx, this, "killed")?;
    if !cx.to_boolean(killed) {
        let kill_key = key_d(cx, d, Cp::KeyKill)?;
        call_method_key(cx, this, kill_key, &[])?;
    }
    Ok(Local::undefined())
}

/// `ChildProcess.prototype.ref()`.
fn cp_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let handle = get_prop(cx, this, "_handle")?;
    if cx.to_boolean(handle) {
        call_method(cx, handle, "ref", &[])?;
    }
    Ok(Local::undefined())
}

/// `ChildProcess.prototype.unref()`.
fn cp_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let handle = get_prop(cx, this, "_handle")?;
    if cx.to_boolean(handle) {
        call_method(cx, handle, "unref", &[])?;
    }
    Ok(Local::undefined())
}

// ---- direct event loop delivery (no JS dispatch function) ----------------------------------------

/// Dispatches child process end (`Task::End`) directly to `handle.onexit(a, b)`.
pub(super) fn dispatch_ended<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    id: u32,
    a: Local<'s>,
    b: Local<'s>,
) -> JsResult<()> {
    let Some(map) = d.item(cx, Cp::ChildrenMap).as_object() else {
        return Ok(());
    };
    let id = Local::number(f64::from(id));
    let Some(handle) = cx.collection_get(map, ObjectClass::Map, id)? else {
        return Ok(());
    };
    cx.collection_delete(map, ObjectClass::Map, id)?;
    let onexit_key = key_d(cx, d, Cp::KeyOnexit)?;
    call_method_key(cx, handle, onexit_key, &[a, b])?;
    Ok(())
}
