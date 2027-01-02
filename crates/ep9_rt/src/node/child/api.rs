//! Public functions of `node:child_process`: `spawn`, `spawnSync`, `exec`, `execSync`, `execFile`,
//! `execFileSync`, `fork`, `_forkChild`, and `[util.promisify.custom]` wrappers for `exec` and
//! `execFile`.
//!
//! Ported from Node.js v24.22.1 `lib/child_process.js` and `lib/internal/child_process.js`
//! (MIT: `THIRD-PARTY-LICENSE`, "Node.js").

use std::collections::HashSet;
use std::time::Duration;

use ep9_platform::signal::SIGNALS;
use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local, ObjectClass,
    OwnKind, PropAttrs, WellKnownSymbol,
};

use super::super::errors::{self, Code, validate};
use super::super::{buffer, get, inspect, process, shared, signals};
use super::channel;
use super::data::{
    ChildData, Cp, FILE_CP, assign_own_enumerable, assign_prop, assign_props, call_fn, call_method,
    call_method_key, call_timer, concat_strs, copy_array_items, def_fixed, emit_ev,
    get_buffer_ctor, get_idx, get_process, get_prop, get_slot, is_int32, is_str_eq, is_windows,
    join_array, join_js_strings, js_str, keep_of, key_d, make_errno_exception, match_ascii_table,
    mk_cb, mk_rec, new_abort_error, new_max_buffer_error, next_tick, obj_len, object_from_template,
    on_ev, put_d, put_prop, put_props, set_idx, set_slot, shallow_copy_null_proto, spread,
    str_contains_nul, strings_to_js_array, throw_arg_type, throw_arg_val, throw_no_nul, to_str,
};
use super::process_handle::{
    build_run_options, copy_stdio_slots, cp_spawn_direct, js_strings, materialize_spawn_options,
    new_child_process, parse_valid_stdio, slots_of, stdio_string_to_array,
};
use super::run::{self, Limits, Trouble};
use super::{end_values, error_name_text, system_code, uv_of};
use crate::keep;

/// Default `maxBuffer` (1 MiB) for `exec`, `execFile`, and `spawnSync`.
const MAX_BUFFER: f64 = (1024 * 1024) as f64;

const SPAWN_SYNC_OK_KEYS: [&str; 6] = ["status", "signal", "output", "pid", "stdout", "stderr"];
const SPAWN_SYNC_ERR_KEYS: [&str; 7] = [
    "error", "status", "signal", "output", "pid", "stdout", "stderr",
];
const EXEC_RESULT_KEYS: [&str; 2] = ["stdout", "stderr"];

// ---- module exports table ------------------------------------------------------------------------

/// Defines the 9 exports of `node:child_process` in exact Node.js v24.22.1 own-key order.
pub(super) fn exports_table(t: &mut HostTable) {
    t.file(FILE_CP);
    t.method("_forkChild", 2, host_fork_child)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.item("ChildProcess", Cp::ChildProcessClass as u32)
        .attrs(PropAttrs::ALL);
    t.method("exec", 3, host_exec)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("execFile", 4, host_exec_file)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("execFileSync", 3, host_exec_file_sync)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("execSync", 2, host_exec_sync)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("fork", 1, host_fork)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("spawn", 3, host_spawn)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("spawnSync", 3, host_spawn_sync)
        .attrs(PropAttrs::ALL)
        .constructs();
}

fn custom_promisify_table(t: &mut HostTable) {
    t.file(FILE_CP);
    t.method("exec", 0, host_exec_promisify)
        .attrs(PropAttrs::ALL)
        .constructs();
    t.method("execFile", 0, host_exec_file_promisify)
        .attrs(PropAttrs::ALL)
        .constructs();
}

/// Attaches non-writable, non-enumerable, non-configurable `[Symbol.for('nodejs.util.promisify.custom')]`
/// to `exports.exec` and `exports.execFile`.
#[cold]
pub(super) fn attach_custom_promisify<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    exports: Local<'s, JsObject>,
) -> JsResult<()> {
    let holder = cx.new_object_with_proto(Local::null());
    cx.define_host_members(holder, custom_promisify_table, d.value())?;
    let sym = key_d(cx, d, Cp::SymCustomPromisify)?;
    for name in ["exec", "execFile"] {
        let target = cx.get(exports, name)?;
        let custom = cx.get(holder, name)?;
        if let Some(target_obj) = target.as_object() {
            def_fixed(cx, target_obj, sym, custom)?;
        }
    }
    Ok(())
}

// ---- validators & scanners -----------------------------------------------------------------------

/// Hand-written scanner equivalent to `/^(?:.*\\)?cmd(?:\.exe)?$/i` (zero regex).
pub(super) fn is_windows_cmd_shell(file: &str) -> bool {
    if file
        .chars()
        .any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
    {
        return false;
    }
    let tail = match file.rsplit_once('\\') {
        Some((_, rest)) => rest,
        None => file,
    };
    tail.eq_ignore_ascii_case("cmd") || tail.eq_ignore_ascii_case("cmd.exe")
}

/// `convertToValidSignal(signal)` (Node's `lib/internal/util.js`).
#[inline(never)]
pub(super) fn convert_to_valid_signal<'s>(cx: &mut Cx<'s>, signal: Local<'s>) -> JsResult<i32> {
    if let Some(n) = signal.as_number()
        && n != 0.0
        && n.is_finite()
        && n.trunc() == n
        && n >= f64::from(i32::MIN)
        && n <= f64::from(i32::MAX)
    {
        let num = n as i32;
        if SIGNALS.iter().any(|&(_, v)| v == num) {
            return Ok(num);
        }
    } else if let Some(s) = signal.as_string() {
        let raw = to_str(cx, s.into())?;
        let upper = if raw.is_ascii() {
            raw.to_ascii_uppercase()
        } else {
            raw.to_uppercase()
        };
        if let Some(num) = signals::lookup(&upper) {
            return Ok(num);
        }
    }
    Err(errors::throw_unknown_signal(cx, signal))
}

/// `sanitizeKillSignal(killSignal)`.
#[inline(never)]
fn sanitize_kill_signal<'s>(cx: &mut Cx<'s>, kill_signal: Local<'s>) -> JsResult<Option<i32>> {
    if kill_signal.is_string() || kill_signal.is_number() {
        Ok(Some(convert_to_valid_signal(cx, kill_signal)?))
    } else if !kill_signal.is_undefined_or_null() {
        Err(throw_arg_type(
            cx,
            "options.killSignal",
            &["string", "number"],
            kill_signal,
        ))
    } else {
        Ok(None)
    }
}

/// `validateTimeout(timeout)`.
#[inline(never)]
fn validate_timeout<'s>(cx: &mut Cx<'s>, timeout: Local<'s>) -> JsResult<f64> {
    if timeout.is_undefined_or_null() {
        return Ok(0.0);
    }
    if let Some(n) = timeout.as_number()
        && n.is_finite()
        && n.trunc() == n
        && n >= 0.0
    {
        return Ok(n);
    }
    Err(errors::out_of_range(
        cx,
        &"timeout".into(),
        "an unsigned integer",
        timeout,
    ))
}

/// `validateMaxBuffer(maxBuffer)`.
#[inline(never)]
fn validate_max_buffer<'s>(cx: &mut Cx<'s>, max_buffer: Local<'s>) -> JsResult<Option<f64>> {
    if max_buffer.is_undefined_or_null() {
        return Ok(None);
    }
    if let Some(n) = max_buffer.as_number()
        && n >= 0.0
    {
        return Ok(Some(n));
    }
    Err(errors::out_of_range(
        cx,
        &"options.maxBuffer".into(),
        "a positive number",
        max_buffer,
    ))
}

/// `validateAbortSignal(signal, 'options.signal')`.
#[inline(never)]
fn validate_abort_signal<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    let ok = v.is_undefined()
        || match v.as_object() {
            Some(signal) if !v.is_callable() => cx.has_property(signal, "aborted")?,
            _ => false,
        };
    if ok {
        Ok(())
    } else {
        Err(throw_arg_type(cx, name, &["AbortSignal"], v))
    }
}

/// `validateArgumentNullCheck(arg, propName)`.
#[inline(never)]
fn validate_arg_null_check<'s>(cx: &mut Cx<'s>, arg: Local<'s>, prop_name: &str) -> JsResult<()> {
    if arg.is_string() && str_contains_nul(cx, arg)? {
        return Err(throw_no_nul(cx, prop_name, arg));
    }
    Ok(())
}

/// `validateArgumentsNullCheck(args, propName)` on a JS array-like.
#[inline(never)]
fn validate_args_null_check<'s>(
    cx: &mut Cx<'s>,
    args: Local<'s, JsObject>,
    prop_name: &str,
) -> JsResult<()> {
    let len = obj_len(cx, args)?;
    for i in 0..len {
        if (i & 255) == 255 {
            cx.poll_interrupt()?;
        }
        let item = get_idx(cx, args, i)?;
        if item.is_string() && str_contains_nul(cx, item)? {
            let idx_str = i.to_string();
            let label = concat_strs(&[prop_name, "[", &idx_str, "]"]);
            return Err(throw_no_nul(cx, &label, item));
        }
    }
    Ok(())
}

/// `getValidatedPath(fileURLOrPath, propName)`.
#[inline(never)]
fn get_validated_path<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    val: Local<'s>,
    prop_name: &str,
) -> JsResult<String> {
    let mut path = val;
    if !path.is_string() && !path.is_undefined_or_null() {
        let href = get_prop(cx, path, "href")?;
        if cx.to_boolean(href) {
            let protocol = get_prop(cx, path, "protocol")?;
            if cx.to_boolean(protocol)
                && get_prop(cx, path, "auth")?.is_undefined()
                && get_prop(cx, path, "path")?.is_undefined()
            {
                let k = keep_of(cx, d)?;
                let url_mod = get(cx, k, "node:url")?;
                path = call_method(cx, url_mod, "fileURLToPath", &[path])?;
            }
        }
    }
    let text = if let Some(s) = path.as_string() {
        to_str(cx, s.into())?
    } else if let Some(view) = buffer::ViewBytes::of_uint8(cx, path)? {
        let bytes = view.read(cx)?;
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        return Err(throw_arg_type(
            cx,
            prop_name,
            &["string", "Buffer", "URL"],
            path,
        ));
    };
    if text.contains('\0') {
        return Err(throw_arg_val(
            cx,
            prop_name,
            path,
            "must be a string, Uint8Array, or URL without null bytes",
        ));
    }
    Ok(text)
}

// ---- normalizeSpawnArguments ---------------------------------------------------------------------

const OPT_CWD: usize = 0;
const OPT_DETACHED: usize = 1;
const OPT_UID: usize = 2;
const OPT_GID: usize = 3;
const OPT_SHELL: usize = 4;
const OPT_ARGV0: usize = 5;
const OPT_WINDOWS_HIDE: usize = 6;
const OPT_WINDOWS_VERBATIM: usize = 7;
const OPT_ENV: usize = 8;
const OPT_TIMEOUT: usize = 9;
const OPT_KILL_SIGNAL: usize = 10;
const OPT_MAX_BUFFER: usize = 11;
const OPT_STDIO: usize = 12;
const OPT_INPUT: usize = 13;
const OPT_ENCODING: usize = 14;
const OPT_SIGNAL: usize = 15;
const OPT_SERIALIZATION: usize = 16;

const OPT_NAMES: [&str; 17] = [
    "cwd",
    "detached",
    "uid",
    "gid",
    "shell",
    "argv0",
    "windowsHide",
    "windowsVerbatimArguments",
    "env",
    "timeout",
    "killSignal",
    "maxBuffer",
    "stdio",
    "input",
    "encoding",
    "signal",
    "serialization",
];

/// Borrowed view of the immutable pre-validation `{ __proto__: null, ...options }` snapshot.
#[derive(Clone, Copy)]
pub(super) enum OptsSnapRef<'a, 's> {
    Empty,
    Copied(Local<'s, JsObject>),
    Fields(&'a [(Local<'s, JsKey>, Local<'s>)]),
}

/// Compact tag stored in `RawOpts` (avoids copying the 20-entry stack field buffer by value).
#[derive(Clone, Copy)]
enum SnapKind<'s> {
    Empty,
    Copied(Local<'s, JsObject>),
    Fields(usize),
}

/// Materializes an immutable `OptsSnapRef` into a fresh null-prototype JS object.
#[cold]
#[inline(never)]
pub(super) fn materialize_snapshot<'s>(
    cx: &mut Cx<'s>,
    snap: OptsSnapRef<'_, 's>,
) -> JsResult<Local<'s, JsObject>> {
    match snap {
        OptsSnapRef::Empty => Ok(cx.new_object_with_proto(Local::null())),
        OptsSnapRef::Copied(copy) => shallow_copy_null_proto(cx, copy),
        OptsSnapRef::Fields(fields) => {
            let dst = cx.new_object_with_proto(Local::null());
            for &(k, v) in fields {
                cx.create_data_property_or_throw(dst, k, v)?;
            }
            Ok(dst)
        }
    }
}

/// Parsed fields of user `options` copied via `{ __proto__: null, ...options }`.
struct RawOpts<'s> {
    snap: SnapKind<'s>,
    vals: [Local<'s>; 17],
    has_max_buffer: bool,
}

impl<'s> RawOpts<'s> {
    fn empty() -> Self {
        Self {
            snap: SnapKind::Empty,
            vals: [Local::undefined(); 17],
            has_max_buffer: false,
        }
    }

    #[inline(always)]
    fn get(&self, idx: usize) -> Local<'s> {
        self.vals.get(idx).copied().unwrap_or(Local::undefined())
    }

    #[inline(always)]
    fn snap_ref<'a>(&self, buf: &'a [(Local<'s, JsKey>, Local<'s>)]) -> OptsSnapRef<'a, 's> {
        match self.snap {
            SnapKind::Empty => OptsSnapRef::Empty,
            SnapKind::Copied(copy) => OptsSnapRef::Copied(copy),
            SnapKind::Fields(n) => OptsSnapRef::Fields(buf.get(..n).unwrap_or(&[])),
        }
    }
}

/// Copies own enumerable properties of `opts_obj` into `RawOpts` (writing plain-object key/value
/// pairs into `snap_buf` in-place to avoid moving 20-entry arrays by value).
/// Falls back to `shallow_copy_null_proto` for Proxies, getters, dictionary shapes, or
/// `Cx::set_human_fast_paths(false)`.
#[inline(never)]
fn extract_raw_opts<'s>(
    cx: &mut Cx<'s>,
    opts_obj: Local<'s, JsObject>,
    snap_buf: &mut [(Local<'s, JsKey>, Local<'s>); 20],
) -> JsResult<RawOpts<'s>> {
    let mut raw = RawOpts::empty();
    if let Some(n) = cx.own_enumerable_fields(opts_obj, snap_buf) {
        if let Some(slice) = snap_buf.get(..n) {
            for &(k, v) in slice {
                if let Some(idx) = match_ascii_table(cx, k.value(), &OPT_NAMES)? {
                    if let Some(slot) = raw.vals.get_mut(idx) {
                        *slot = v;
                    }
                    if idx == OPT_MAX_BUFFER {
                        raw.has_max_buffer = true;
                    }
                }
            }
        }
        raw.snap = SnapKind::Fields(n);
        return Ok(raw);
    }

    let copy = shallow_copy_null_proto(cx, opts_obj)?;
    raw.snap = SnapKind::Copied(copy);
    for (idx, &name) in OPT_NAMES.iter().enumerate() {
        let v = if idx == OPT_MAX_BUFFER {
            raw.has_max_buffer = cx.has_own_property(copy, name)?;
            if raw.has_max_buffer {
                get_prop(cx, copy.into(), name)?
            } else {
                Local::undefined()
            }
        } else {
            get_prop(cx, copy.into(), name)?
        };
        if let Some(slot) = raw.vals.get_mut(idx) {
            *slot = v;
        }
    }
    Ok(raw)
}

struct NormalizedSpawn<'s> {
    file: String,
    /// Original JS `args` array `[argv0 || file, ...args]` (not coerced until native launch,
    /// matching Node's order where `envPairs` is snapshotted before non-shell `arg.toString()`).
    args_js: Local<'s, JsArray>,
    cwd: Option<String>,
    env_pairs: Vec<String>,
    detached: bool,
    hide: bool,
    verbatim: bool,
    uid: Option<u32>,
    gid: Option<u32>,
    raw: RawOpts<'s>,
}

/// Port of `normalizeSpawnArguments(file, args, options)` (`lib/child_process.js`).
#[inline(never)]
fn normalize_spawn_arguments<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    file: Local<'s>,
    args_arg: Local<'s>,
    options_arg: Local<'s>,
    snap_buf: &mut [(Local<'s, JsKey>, Local<'s>); 20],
) -> JsResult<NormalizedSpawn<'s>> {
    validate::string(cx, file, "file".into())?;
    validate_arg_null_check(cx, file, "file")?;
    let mut file_str = to_str(cx, file)?;
    if file_str.is_empty() {
        return Err(throw_arg_val(cx, "file", file, "cannot be empty"));
    }

    let (args_arr, options_val) = if args_arg.is_object() && cx.is_array_or_throw(args_arg)? {
        let src = cx.to_object(args_arg)?;
        let sliced = cx.new_array();
        copy_array_items(cx, sliced, src, 0)?;
        (Some(sliced), options_arg)
    } else if args_arg.is_undefined_or_null() {
        (None, options_arg)
    } else if !args_arg.is_object() || args_arg.is_callable() {
        return Err(throw_arg_type(cx, "args", &["object"], args_arg));
    } else {
        (None, args_arg)
    };

    if let Some(arr) = args_arr {
        validate_args_null_check(cx, arr.into(), "args")?;
    }

    let raw = if options_val.is_undefined() {
        RawOpts::empty()
    } else {
        validate::object(cx, options_val, "options".into(), 0)?;
        let opts_obj = cx.to_object(options_val)?;
        extract_raw_opts(cx, opts_obj, snap_buf)?
    };

    let cwd_v = raw.get(OPT_CWD);
    let cwd = if cwd_v.is_undefined_or_null() {
        None
    } else {
        Some(get_validated_path(cx, d, cwd_v, "options.cwd")?)
    };

    let detached_v = raw.get(OPT_DETACHED);
    let uid_v = raw.get(OPT_UID);
    let gid_v = raw.get(OPT_GID);
    let shell_v = raw.get(OPT_SHELL);
    let argv0_v = raw.get(OPT_ARGV0);
    let hide_v = raw.get(OPT_WINDOWS_HIDE);
    let verbatim_v = raw.get(OPT_WINDOWS_VERBATIM);

    if !detached_v.is_undefined_or_null() {
        validate::boolean(cx, detached_v, "options.detached".into())?;
    }
    for (name, v) in [("options.uid", uid_v), ("options.gid", gid_v)] {
        if !v.is_undefined_or_null() && !is_int32(cx, v)? {
            return Err(throw_arg_type(cx, name, &["int32"], v));
        }
    }
    if !shell_v.is_undefined_or_null() && !shell_v.is_bool() && !shell_v.is_string() {
        return Err(throw_arg_type(
            cx,
            "options.shell",
            &["boolean", "string"],
            shell_v,
        ));
    }
    if !argv0_v.is_undefined_or_null() {
        validate::string(cx, argv0_v, "options.argv0".into())?;
        validate_arg_null_check(cx, argv0_v, "options.argv0")?;
    }
    for (name, v) in [
        ("options.windowsHide", hide_v),
        ("options.windowsVerbatimArguments", verbatim_v),
    ] {
        if !v.is_undefined_or_null() {
            validate::boolean(cx, v, name.into())?;
        }
    }

    let mut verbatim = cx.to_boolean(verbatim_v);
    let win = is_windows(cx, d);

    let args_js = cx.new_array();
    if cx.to_boolean(shell_v) {
        validate_arg_null_check(cx, shell_v, "options.shell")?;
        let args_len = args_arr.and_then(|a| cx.array_length(a)).unwrap_or(0);
        if args_len > 0 && d.item(cx, Cp::EmittedDep0190).as_bool() != Some(true) {
            let proc = get_process(cx, d)?;
            let msg = js_str(
                cx,
                "Passing args to a child process with shell option true can lead to security \
                 vulnerabilities, as the arguments are not escaped, only concatenated.",
            )?;
            let kind = js_str(cx, "DeprecationWarning")?;
            let code = js_str(cx, "DEP0190")?;
            call_method(cx, proc, "emitWarning", &[msg, kind, code])?;
            put_d(cx, d, Cp::EmittedDep0190, Local::boolean(true))?;
        }
        let command = if let Some(arr) = args_arr
            && args_len > 0
        {
            let joined = join_array(cx, arr.into(), " ")?;
            concat_strs(&[&file_str, " ", &joined])
        } else {
            file_str.clone()
        };
        let tail: Vec<String>;
        if win {
            if let Some(s) = shell_v.as_string() {
                file_str = to_str(cx, s.into())?;
            } else {
                let proc = get_process(cx, d)?;
                let p_env = get_prop(cx, proc, "env")?;
                let comspec = get_prop(cx, p_env, "comspec")?;
                file_str = if cx.to_boolean(comspec) {
                    to_str(cx, comspec)?
                } else {
                    String::from("cmd.exe")
                };
            }
            if is_windows_cmd_shell(&file_str) {
                tail = vec![
                    String::from("/d"),
                    String::from("/s"),
                    String::from("/c"),
                    concat_strs(&["\"", &command, "\""]),
                ];
                verbatim = true;
            } else {
                tail = vec![String::from("-c"), command];
            }
        } else {
            file_str = if let Some(s) = shell_v.as_string() {
                to_str(cx, s.into())?
            } else {
                String::from("/bin/sh")
            };
            tail = vec![String::from("-c"), command];
        }
        let first_js = if let Some(a0) = argv0_v.as_string() {
            a0.into()
        } else {
            js_str(cx, &file_str)?
        };
        set_idx(cx, args_js.into(), 0, first_js)?;
        for (i, s) in tail.iter().enumerate() {
            let js = js_str(cx, s)?;
            set_idx(cx, args_js.into(), (i + 1) as u64, js)?;
        }
    } else {
        // Keep original JS argument values uncoerced until native launch (AFTER env snapshot).
        let first_js = if let Some(a0) = argv0_v.as_string() {
            a0.into()
        } else {
            js_str(cx, &file_str)?
        };
        set_idx(cx, args_js.into(), 0, first_js)?;
        if let Some(arr) = args_arr {
            copy_array_items(cx, args_js, arr.into(), 1)?;
        }
    }

    let env_pairs = collect_env_pairs(cx, d, raw.get(OPT_ENV), win)?;
    let uid = uid_v.as_number().map(|n| (n as i32).cast_unsigned());
    let gid = gid_v.as_number().map(|n| (n as i32).cast_unsigned());

    Ok(NormalizedSpawn {
        file: file_str,
        args_js,
        cwd,
        env_pairs,
        detached: cx.to_boolean(detached_v),
        hide: cx.to_boolean(hide_v),
        verbatim,
        uid,
        gid,
        raw,
    })
}

/// Collects `envPairs` matching Node's `normalizeSpawnArguments` (including `NODE_V8_COVERAGE`
/// propagation, prototype `for..in` enumeration, Windows UTF-16 sort + case-insensitive dedupe,
/// and NUL checks).
#[inline(never)]
fn collect_env_pairs<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    opt_env: Local<'s>,
    win: bool,
) -> JsResult<Vec<String>> {
    let proc = get_process(cx, d)?;
    let p_env = get_prop(cx, proc, "env")?;
    let has_opt_env = cx.to_boolean(opt_env);

    // Fast path when `options.env` is omitted, `process.env` is our unmodified `ep9:env` proxy,
    // and `Object.prototype` has no own enumerable string properties.
    if !has_opt_env
        && let Some(target) = fast_process_env_target(cx, d, p_env)?
        && let Some(keys) = cx.own_enumerable(target, OwnKind::Keys)?
    {
        return collect_env_from_keys(cx, target, keys, win);
    }

    let env_obj: Local<'s, JsObject> = if has_opt_env {
        cx.to_object(opt_env)?
    } else {
        let copy = cx.new_object();
        if let Some(pe_obj) = p_env.as_object() {
            inspect::copy_data_properties(cx, copy, pe_obj)?;
        }
        copy
    };

    // copyProcessEnvToEnv(env, 'NODE_V8_COVERAGE', options.env)
    let cov = get_prop(cx, p_env, "NODE_V8_COVERAGE")?;
    if cx.to_boolean(cov) {
        let opt_has = match (has_opt_env, opt_env.as_object()) {
            (true, Some(o)) => cx.has_own_property(o, "NODE_V8_COVERAGE")?,
            _ => false,
        };
        if !opt_has {
            let dst = if has_opt_env { opt_env } else { env_obj.into() };
            assign_prop(cx, dst, "NODE_V8_COVERAGE", cov)?;
        }
    }

    // `for (const key in env)` (prototype enumerable string keys intentionally included).
    let keys = collect_for_in_keys(cx, env_obj)?;
    collect_env_from_keys(cx, env_obj, keys, win)
}

#[inline(never)]
fn collect_env_from_keys<'s>(
    cx: &mut Cx<'s>,
    env_obj: Local<'s, JsObject>,
    keys: Local<'s, JsArray>,
    win: bool,
) -> JsResult<Vec<String>> {
    let key_count = cx.array_length(keys).unwrap_or(0);
    let mut key_strs: Vec<String> = Vec::with_capacity(key_count as usize);
    for i in 0..key_count {
        let k = get_idx(cx, keys.into(), i)?;
        key_strs.push(to_str(cx, k)?);
    }
    if win {
        key_strs = dedupe_windows_env_keys(key_strs);
    }
    let mut pairs = Vec::with_capacity(key_strs.len());
    for key_str in key_strs {
        let key_js = js_str(cx, &key_str)?;
        let pk = cx.to_property_key(key_js)?;
        let val = cx.get(env_obj, pk)?;
        if !val.is_undefined() {
            push_env_pair(cx, &mut pairs, key_js, &key_str, val)?;
        }
    }
    Ok(pairs)
}

fn fast_process_env_target<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    p_env: Local<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let k = keep_of(cx, d)?;
    let Some(pair) = keep::mods_get(cx, k, "ep9:env")?.and_then(|v| v.as_array()) else {
        return Ok(None);
    };
    let proxy = get_slot(cx, pair, 0);
    if !proxy.is_same_bits(&p_env) {
        return Ok(None);
    }
    let Some(target) = get_slot(cx, pair, 1).as_object() else {
        return Ok(None);
    };
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let Some(proto_keys) = cx.own_enumerable(obj_proto, OwnKind::Keys)? else {
        return Ok(None);
    };
    if cx.array_length(proto_keys).unwrap_or(1) != 0 {
        return Ok(None);
    }
    Ok(Some(target))
}

/// Exact JS `for (const key in source)` key enumeration (V8 order).
#[inline(never)]
fn collect_for_in_keys<'s>(
    cx: &mut Cx<'s>,
    source: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsArray>> {
    let keys = cx.new_array();
    let seen = cx.new_collection(Local::null(), ObjectClass::Set);
    let of_proxy = cx.is_proxy(source);
    let (mut count, mut hops) = (0u64, 0u32);
    let mut o = source;
    loop {
        let is_proxy = cx.is_proxy(o);
        let own = cx.own_property_keys(o)?;
        let n = cx.array_length(own).unwrap_or(0);
        for i in 0..n {
            let key = get_idx(cx, own.into(), i)?;
            if key.is_symbol() || cx.collection_has(seen, ObjectClass::Set, key)? {
                continue;
            }
            let pk = cx.to_property_key(key)?;
            let enumerable = match cx.get_own_property(o, pk)? {
                Some(d) => d.enumerable == Some(true),
                None => continue,
            };
            cx.collection_set(seen, ObjectClass::Set, key, key)?;
            if enumerable {
                set_idx(cx, keys.into(), count, key)?;
                count += 1;
            }
        }
        let above = cx.prototype_walk_step(o, &mut hops)?;
        match above.as_object() {
            Some(above) if !is_proxy || of_proxy => o = above,
            _ => break,
        }
    }
    Ok(keys)
}

/// Compact `O(n log n)` in-place heapsort by UTF-16 code units (avoids ~8 KiB `drift::sort` +
/// `quicksort` generic monomorphizations in `.text`).
#[inline(never)]
fn sort_utf16_strings(keys: &mut [String]) {
    let n = keys.len();
    if n < 2 {
        return;
    }
    let gt = |a: &String, b: &String| a.encode_utf16().cmp(b.encode_utf16()).is_gt();
    let sift = |s: &mut [String], mut root: usize, end: usize| loop {
        let left = root * 2 + 1;
        if left >= end {
            break;
        }
        let right = left + 1;
        let mut best = root;
        if let (Some(bl), Some(bb)) = (s.get(left), s.get(best))
            && gt(bl, bb)
        {
            best = left;
        }
        if right < end
            && let (Some(br), Some(bb)) = (s.get(right), s.get(best))
            && gt(br, bb)
        {
            best = right;
        }
        if best == root {
            break;
        }
        s.swap(root, best);
        root = best;
    };
    for start in (0..n / 2).rev() {
        sift(keys, start, n);
    }
    for end in (1..n).rev() {
        keys.swap(0, end);
        sift(keys, 0, end);
    }
}

/// Windows env key sort (UTF-16 code unit order) + case-insensitive deduplication.
#[inline(never)]
fn dedupe_windows_env_keys(mut keys: Vec<String>) -> Vec<String> {
    sort_utf16_strings(&mut keys);
    let mut saw = HashSet::with_capacity(keys.len());
    keys.retain(|k| {
        let upper = if k.is_ascii() {
            k.to_ascii_uppercase()
        } else {
            k.to_uppercase()
        };
        saw.insert(upper)
    });
    keys
}

#[inline(never)]
fn push_env_pair<'s>(
    cx: &mut Cx<'s>,
    pairs: &mut Vec<String>,
    key_js: Local<'s>,
    key_str: &str,
    val: Local<'s>,
) -> JsResult<()> {
    if key_str.contains('\0') {
        let prop = concat_strs(&["options.env['", key_str, "']"]);
        return Err(throw_no_nul(cx, &prop, key_js));
    }
    if val.is_string() && str_contains_nul(cx, val)? {
        let prop = concat_strs(&["options.env['", key_str, "']"]);
        return Err(throw_no_nul(cx, &prop, val));
    }
    let val_str = to_str(cx, val)?;
    let mut pair = String::with_capacity(key_str.len() + 1 + val_str.len());
    pair.push_str(key_str);
    pair.push('=');
    pair.push_str(&val_str);
    pairs.push(pair);
    Ok(())
}

// ---- spawn ---------------------------------------------------------------------------------------

fn host_spawn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    spawn_inner(cx, d, args.get(0), args.get(1), args.get(2))
}

#[inline(never)]
fn spawn_inner<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    file: Local<'s>,
    args_arg: Local<'s>,
    options_arg: Local<'s>,
) -> JsResult<Local<'s>> {
    let empty_key = cx.key("");
    let mut snap_buf = [(empty_key, Local::undefined()); 20];
    let norm = normalize_spawn_arguments(cx, d, file, args_arg, options_arg, &mut snap_buf)?;
    let timeout_ms = validate_timeout(cx, norm.raw.get(OPT_TIMEOUT))?;
    let signal_val = norm.raw.get(OPT_SIGNAL);
    validate_abort_signal(cx, signal_val, "options.signal")?;
    let kill_signal = sanitize_kill_signal(cx, norm.raw.get(OPT_KILL_SIGNAL))?;
    let kill_sig_js = kill_signal.map_or(Local::undefined(), Local::int32);

    let child = new_child_process(cx, d)?;

    let spawn_key = key_d(cx, d, Cp::KeySpawn)?;
    let spawn_fn = cx.get(child, spawn_key)?;
    let expected_spawn = d.item(cx, Cp::SpawnProtoFn);
    let snap = norm.raw.snap_ref(&snap_buf);
    if spawn_fn.is_same_bits(&expected_spawn) {
        cp_spawn_direct(
            cx,
            d,
            child,
            snap,
            norm.raw.get(OPT_STDIO),
            norm.raw.get(OPT_SERIALIZATION),
            norm.file,
            norm.args_js,
            norm.cwd,
            norm.env_pairs,
            norm.detached,
            norm.hide,
            norm.verbatim,
            norm.uid,
            norm.gid,
        )?;
    } else {
        let norm_obj = materialize_spawn_options(
            cx,
            d,
            snap,
            None,
            &norm.file,
            norm.args_js.into(),
            norm.cwd.as_deref(),
            &norm.env_pairs,
            norm.detached,
            norm.hide,
            norm.verbatim,
        )?;
        call_fn(cx, spawn_fn, child.into(), &[norm_obj.into()])?;
    }

    if timeout_ms > 0.0 {
        let state = mk_rec(cx, &[d.value(), child.into(), kill_sig_js, Local::null()]);
        let on_timeout = mk_cb(cx, spawn_timeout_cb, "", 0, state.into());
        let tid = call_timer(
            cx,
            d,
            Cp::FnSetTimeout,
            &[on_timeout, Local::number(timeout_ms)],
        )?;
        set_slot(cx, state, 3, tid)?;

        let on_close = mk_cb(cx, spawn_timeout_clear_cb, "", 0, state.into());
        on_ev(cx, child.into(), "once", "close", on_close)?;
    }

    if cx.to_boolean(signal_val) {
        let abort_rec = mk_rec(cx, &[d.value(), child.into(), kill_sig_js, signal_val]);
        let on_abort = mk_cb(
            cx,
            spawn_abort_listener,
            "onAbortListener",
            0,
            abort_rec.into(),
        );
        let aborted = get_prop(cx, signal_val, "aborted")?;
        if cx.to_boolean(aborted) {
            next_tick(cx, d, on_abort, &[])?;
        } else {
            let ee = d.item(cx, Cp::EventEmitter);
            let disposable = call_method(cx, ee, "addAbortListener", &[signal_val, on_abort])?;
            let dispose_sym = cx.well_known_symbol(WellKnownSymbol::DISPOSE);
            let dispose_fn = cx.get_v(disposable, dispose_sym)?;
            on_ev(cx, child.into(), "once", "exit", dispose_fn)?;
        }
    }

    Ok(child.into())
}

fn spawn_timeout_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(d) = ChildData::from(get_slot(cx, st, 0)) else {
        return Ok(Local::undefined());
    };
    let tid = get_slot(cx, st, 3);
    if cx.to_boolean(tid) {
        let child = get_slot(cx, st, 1);
        let kill_sig = get_slot(cx, st, 2);
        let kill_key = key_d(cx, d, Cp::KeyKill)?;
        if let Err(t) = call_method_key(cx, child, kill_key, &[kill_sig]) {
            let err = cx.catch_exception(t)?;
            emit_ev(cx, d, child, "error", &[err])?;
        }
        set_slot(cx, st, 3, Local::null())?;
    }
    Ok(Local::undefined())
}

fn spawn_timeout_clear_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(d) = ChildData::from(get_slot(cx, st, 0)) else {
        return Ok(Local::undefined());
    };
    let tid = get_slot(cx, st, 3);
    if cx.to_boolean(tid) {
        call_timer(cx, d, Cp::FnClearTimeout, &[tid])?;
        set_slot(cx, st, 3, Local::null())?;
    }
    Ok(Local::undefined())
}

fn spawn_abort_listener<'s>(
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
    if !cx.to_boolean(child) {
        return Ok(Local::undefined());
    }
    let kill_sig = get_slot(cx, rec, 2);
    let signal = get_slot(cx, rec, 3);
    let reason = get_prop(cx, signal, "reason")?;
    let kill_key = key_d(cx, d, Cp::KeyKill)?;
    let res = (|| -> JsResult<()> {
        let killed = call_method_key(cx, child, kill_key, &[kill_sig])?;
        if cx.to_boolean(killed) {
            let err = new_abort_error(cx, d, reason)?;
            emit_ev(cx, d, child, "error", &[err])?;
        }
        Ok(())
    })();
    if let Err(t) = res {
        let err = cx.catch_exception(t)?;
        emit_ev(cx, d, child, "error", &[err])?;
    }
    Ok(Local::undefined())
}

// ---- spawnSync / execFileSync / execSync ---------------------------------------------------------

fn host_spawn_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    Ok(spawn_sync_inner(cx, d, args.get(0), args.get(1), args.get(2))?.into())
}

#[inline(never)]
fn spawn_sync_inner<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    file: Local<'s>,
    args_arg: Local<'s>,
    options_arg: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let empty_key = cx.key("");
    let mut snap_buf = [(empty_key, Local::undefined()); 20];
    let norm = normalize_spawn_arguments(cx, d, file, args_arg, options_arg, &mut snap_buf)?;
    let max_buf_val = if norm.raw.has_max_buffer {
        norm.raw.get(OPT_MAX_BUFFER)
    } else {
        Local::number(MAX_BUFFER)
    };
    let timeout_ms = validate_timeout(cx, norm.raw.get(OPT_TIMEOUT))?;
    let max_buffer = validate_max_buffer(cx, max_buf_val)?;
    let kill_signal = sanitize_kill_signal(cx, norm.raw.get(OPT_KILL_SIGNAL))?.unwrap_or(15);

    let raw_stdio = norm.raw.get(OPT_STDIO);
    let stdio_in = if cx.to_boolean(raw_stdio) {
        raw_stdio
    } else {
        js_str(cx, "pipe")?
    };
    let (parsed, _) = parse_valid_stdio(cx, d, stdio_in, true, false)?;

    let raw_input = norm.raw.get(OPT_INPUT);
    let encoding = norm.raw.get(OPT_ENCODING);
    let input_bytes = if cx.to_boolean(raw_input) {
        encode_sync_input(cx, d, raw_input, encoding)?
    } else {
        Vec::new()
    };

    let slots = slots_of(cx, &parsed)?;
    let limits = Limits {
        timeout: (timeout_ms > 0.0)
            .then(|| Duration::try_from_secs_f64(timeout_ms / 1000.0).ok())
            .flatten(),
        max_buffer,
        kill_signal,
    };

    let file_str = norm.file;
    // Duplicate numeric stdio fds BEFORE coercing JS args so `arg.toString()` closing or reopening
    // an fd cannot redirect the child's stdio.
    let stdio_res = {
        let rt = shared(cx)?;
        copy_stdio_slots(&rt, &slots, true)
    };
    let args_vec = js_strings(cx, norm.args_js.into())?;

    let mut stopped = None;
    let ran = {
        let rt = shared(cx)?;
        match build_run_options(
            &rt,
            file_str.clone(),
            args_vec.clone(),
            norm.cwd,
            norm.env_pairs,
            stdio_res,
            norm.detached,
            norm.hide,
            norm.verbatim,
            norm.uid,
            norm.gid,
        ) {
            Err(e) => Err(e),
            Ok((run_opts, _)) => {
                rt.out.flush();
                run::run(run_opts, input_bytes, &limits, || {
                    stopped = cx.poll_interrupt_now().err();
                    stopped.is_some()
                })
            }
        }
    };
    if let Some(termination) = stopped {
        return Err(termination);
    }

    let k = keep_of(cx, d)?;
    let ran = match ran {
        Ok(ran) => ran,
        Err(e) => {
            let (code, errno) = uv_of(&e);
            return make_sync_err_result(
                cx,
                d,
                code,
                errno,
                &file_str,
                &args_vec,
                [
                    Local::null(),
                    Local::null(),
                    Local::null(),
                    Local::int32(0),
                    Local::undefined(),
                    Local::undefined(),
                ],
            );
        }
    };

    let (status, signal) = end_values(cx, ran.end)?;
    let pid = Local::number(f64::from(ran.pid));

    let decode_text = cx.to_boolean(encoding) && !is_str_eq(cx, encoding, "buffer")?;
    let direct_enc = if decode_text && buffer::to_string_untouched(cx, k)? {
        buffer::name_enc(cx, encoding)?
    } else {
        None
    };

    let output = cx.new_array();
    set_idx(cx, output.into(), 0, Local::null())?;
    let mut out_vals = [Local::null(); 2];
    let stdio_len = parsed.len();
    for (idx, bytes_opt) in ran.output.into_iter().enumerate() {
        let v = match bytes_opt {
            Some(bytes) => {
                if let Some(enc) = direct_enc {
                    buffer::bytes_text(cx, bytes, enc)?
                } else {
                    let buf = buffer::new_buffer(cx, k, &bytes)?;
                    if decode_text {
                        call_method(cx, buf, "toString", &[encoding])?
                    } else {
                        buf
                    }
                }
            }
            None => Local::null(),
        };
        if let Some(to) = out_vals.get_mut(idx) {
            *to = v;
        }
        set_idx(cx, output.into(), (idx + 1) as u64, v)?;
    }
    for i in slots.len()..stdio_len {
        set_idx(cx, output.into(), i as u64, Local::null())?;
    }

    let fields = [status, signal, output.into(), pid, out_vals[0], out_vals[1]];
    if let Some(trouble) = &ran.trouble {
        let (code, errno) = match trouble {
            Trouble::System(e) => uv_of(e),
            Trouble::TimedOut => system_code("ETIMEDOUT"),
            Trouble::TooMuchOutput => system_code("ENOBUFS"),
        };
        make_sync_err_result(cx, d, code, errno, &file_str, &args_vec, fields)
    } else {
        object_from_template(cx, d, Cp::LikeSpawnSyncOk, &SPAWN_SYNC_OK_KEYS, &fields)
    }
}

#[cold]
#[inline(never)]
fn make_sync_err_result<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    code: &str,
    errno: i32,
    file: &str,
    args: &[String],
    tail: [Local<'s>; 6],
) -> JsResult<Local<'s, JsObject>> {
    let syscall = concat_strs(&["spawnSync ", file]);
    let err = make_errno_exception(cx, code, errno, &syscall)?;
    let path_js = js_str(cx, file)?;
    assign_prop(cx, err.into(), "path", path_js)?;
    let spawnargs = strings_to_js_array(cx, args.get(1..).unwrap_or(&[]))?;
    assign_prop(cx, err.into(), "spawnargs", spawnargs)?;
    object_from_template(
        cx,
        d,
        Cp::LikeSpawnSyncErr,
        &SPAWN_SYNC_ERR_KEYS,
        &[
            err.into(),
            tail[0],
            tail[1],
            tail[2],
            tail[3],
            tail[4],
            tail[5],
        ],
    )
}

#[inline(never)]
fn encode_sync_input<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    input: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Vec<u8>> {
    if process::is_view(cx, input) {
        let mut out = Vec::new();
        if let Some((buf, start, len)) = crate::web::buffer_source(cx, input)? {
            cx.read_buffer_bytes(buf, start, len, &mut out)?;
        }
        return Ok(out);
    }
    if let Some(s) = input.as_string() {
        let is_non_empty_str = encoding.as_string().is_some_and(|es| cx.string_len(es) > 0);
        if is_non_empty_str && !check_is_encoding(cx, d, encoding)? {
            let enc_str = to_str(cx, encoding)?;
            return Err(errors::throw_with(cx, Code::UnknownEncoding, &[&enc_str]));
        }
        let k = keep_of(cx, d)?;
        if buffer::from_untouched(cx, k)? {
            let enc = if encoding.is_undefined() || !is_non_empty_str {
                Some(buffer::Enc::Utf8)
            } else {
                buffer::name_enc(cx, encoding)?
            };
            if let Some(enc) = enc {
                return buffer::text_bytes(cx, s, enc);
            }
        }
        let buf_ctor = get_buffer_ctor(cx, d)?;
        let buf = call_method(cx, buf_ctor, "from", &[input, encoding])?;
        let mut out = Vec::new();
        if let Some((b, start, len)) = crate::web::buffer_source(cx, buf)? {
            cx.read_buffer_bytes(b, start, len, &mut out)?;
        }
        return Ok(out);
    }
    Err(throw_arg_type(
        cx,
        "options.stdio[0]",
        &["Buffer", "TypedArray", "DataView", "string"],
        input,
    ))
}

#[inline(never)]
fn check_is_encoding<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, encoding: Local<'s>) -> JsResult<bool> {
    let k = keep_of(cx, d)?;
    if keep::mods_get(cx, k, "node:buffer")?.is_none()
        && d.item(cx, Cp::BufferCaptured).as_bool() != Some(true)
    {
        return Ok(buffer::name_enc(cx, encoding)?.is_some());
    }
    let buf_ctor = get_buffer_ctor(cx, d)?;
    let is_enc_fn = get_prop(cx, buf_ctor, "isEncoding")?;
    if buffer::is_native_is_encoding(cx, is_enc_fn) {
        return Ok(buffer::name_enc(cx, encoding)?.is_some());
    }
    let res = call_fn(cx, is_enc_fn, buf_ctor, &[encoding])?;
    Ok(cx.to_boolean(res))
}

/// `checkExecSyncError(ret, args, cmd)` (`lib/child_process.js`).
#[inline(never)]
fn check_exec_sync_error<'s>(
    cx: &mut Cx<'s>,
    ret: Local<'s, JsObject>,
    err_args: Option<Local<'s>>,
    cmd: Option<Local<'s>>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let err_v = get_prop(cx, ret.into(), "error")?;
    if cx.to_boolean(err_v) {
        let err_obj = cx.to_object(err_v)?;
        assign_own_enumerable(cx, err_obj, ret)?;
        return Ok(Some(err_obj));
    }
    let status = get_prop(cx, ret.into(), "status")?;
    if status.as_number() != Some(0.0) {
        let mut msg = String::from("Command failed: ");
        if let Some(cmd_v) = cmd
            && cx.to_boolean(cmd_v)
        {
            msg.push_str(&to_str(cx, cmd_v)?);
        } else if let Some(args_v) = err_args {
            msg.push_str(&join_array(cx, args_v, " ")?);
        }
        let stderr = get_prop(cx, ret.into(), "stderr")?;
        if cx.to_boolean(stderr) {
            let len = get_prop(cx, stderr, "length")?.as_number().unwrap_or(0.0);
            if len > 0.0 {
                let text = call_method(cx, stderr, "toString", &[])?;
                msg.push('\n');
                msg.push_str(&to_str(cx, text)?);
            }
        }
        let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
        let msg_js = cx.new_string(&msg)?;
        let err = cx.new_error_object(proto, Some(msg_js));
        assign_own_enumerable(cx, err, ret)?;
        return Ok(Some(err));
    }
    Ok(None)
}

#[inline(never)]
fn finish_exec_sync<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    inherit_stderr: bool,
    ret: Local<'s, JsObject>,
    err_args: Option<Local<'s>>,
    cmd: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    if inherit_stderr {
        let stderr = get_prop(cx, ret.into(), "stderr")?;
        if cx.to_boolean(stderr) {
            let proc = get_process(cx, d)?;
            let p_stderr = get_prop(cx, proc, "stderr")?;
            call_method(cx, p_stderr, "write", &[stderr])?;
        }
    }
    if let Some(err) = check_exec_sync_error(cx, ret, err_args, cmd)? {
        return Err(cx.throw(err));
    }
    get_prop(cx, ret.into(), "stdout")
}

/// `execFileSync(file, args, options)`.
fn host_exec_file_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let (file, norm_args, opts, _) = normalize_exec_file_args(
        cx,
        args.get(0),
        args.get(1),
        args.get(2),
        Local::undefined(),
    )?;
    let stdio_opt = get_prop(cx, opts, "stdio")?;
    let inherit_stderr = !cx.to_boolean(stdio_opt);
    let ret = spawn_sync_inner(cx, d, file, norm_args, opts)?;

    let err_args = cx.new_array();
    let argv0 = get_prop(cx, opts, "argv0")?;
    let head = if cx.to_boolean(argv0) { argv0 } else { file };
    set_idx(cx, err_args.into(), 0, head)?;
    if let Some(arr) = norm_args.as_object() {
        copy_array_items(cx, err_args, arr, 1)?;
    }
    finish_exec_sync(cx, d, inherit_stderr, ret, Some(err_args.into()), None)
}

/// `execSync(command, options)`.
fn host_exec_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let (file, opts, _) = normalize_exec_args(cx, args.get(0), args.get(1), Local::null())?;
    let stdio_opt = get_prop(cx, opts.into(), "stdio")?;
    let inherit_stderr = !cx.to_boolean(stdio_opt);
    let ret = spawn_sync_inner(cx, d, file, opts.into(), Local::undefined())?;
    finish_exec_sync(cx, d, inherit_stderr, ret, None, Some(args.get(0)))
}

// ---- exec / execFile / promisify.custom ----------------------------------------------------------

/// `normalizeExecArgs(command, options, callback)`.
#[inline(never)]
fn normalize_exec_args<'s>(
    cx: &mut Cx<'s>,
    command: Local<'s>,
    mut options: Local<'s>,
    mut callback: Local<'s>,
) -> JsResult<(Local<'s>, Local<'s, JsObject>, Local<'s>)> {
    validate::string(cx, command, "command".into())?;
    validate_arg_null_check(cx, command, "command")?;

    if options.is_callable() {
        callback = options;
        options = Local::undefined();
    }

    let copy = cx.new_object_with_proto(Local::null());
    if let Some(o) = options.as_object() {
        inspect::copy_data_properties(cx, copy, o)?;
    }
    let shell = cx.get(copy, "shell")?;
    if !shell.is_string() {
        put_prop(cx, copy, "shell", Local::boolean(true))?;
    }
    Ok((command, copy, callback))
}

/// `exec(command, options, callback)`: dynamically calls `exports.execFile`.
fn host_exec<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    exec_inner(cx, d, args.get(0), args.get(1), args.get(2))
}

#[inline(never)]
fn exec_inner<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    command: Local<'s>,
    options: Local<'s>,
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    let (file, opts, cb) = normalize_exec_args(cx, command, options, callback)?;
    let exports = d.item(cx, Cp::Exports);
    let key = key_d(cx, d, Cp::KeyExecFile)?;
    call_method_key(cx, exports, key, &[file, opts.into(), cb])
}

/// `normalizeExecFileArgs(file, args, options, callback)`.
#[inline(never)]
fn normalize_exec_file_args<'s>(
    cx: &mut Cx<'s>,
    file: Local<'s>,
    args_in: Local<'s>,
    mut options: Local<'s>,
    mut callback: Local<'s>,
) -> JsResult<(Local<'s>, Local<'s>, Local<'s>, Local<'s>)> {
    let norm_args: Local<'s>;
    if args_in.is_object() && cx.is_array_or_throw(args_in)? {
        let src = cx.to_object(args_in)?;
        let arr = cx.new_array();
        copy_array_items(cx, arr, src, 0)?;
        norm_args = arr.into();
    } else if !args_in.is_undefined_or_null() && args_in.is_object() && !args_in.is_callable() {
        callback = options;
        options = args_in;
        norm_args = cx.new_array().into();
    } else if args_in.is_callable() {
        callback = args_in;
        options = Local::null();
        norm_args = cx.new_array().into();
    } else if args_in.is_undefined_or_null() {
        norm_args = cx.new_array().into();
    } else {
        // Non-nullish primitive (e.g. number/string/boolean): preserved as-is so `spawn` /
        // `spawnSync` throws `ERR_INVALID_ARG_TYPE` for `'args'`, matching Node.js.
        norm_args = args_in;
    }

    if options.is_callable() {
        callback = options;
        options = Local::null();
    } else if !options.is_undefined_or_null() {
        validate::object(cx, options, "options".into(), 0)?;
    }

    let opts = if options.is_undefined_or_null() {
        cx.new_object_with_proto(Local::null()).into()
    } else {
        options
    };

    if !callback.is_undefined_or_null() {
        validate::function(cx, callback, "callback".into())?;
    }

    let argv0 = get_prop(cx, opts, "argv0")?;
    if !argv0.is_undefined_or_null() {
        validate::string(cx, argv0, "options.argv0".into())?;
        validate_arg_null_check(cx, argv0, "options.argv0")?;
    }

    Ok((file, norm_args, opts, callback))
}

/// Slots in the `execFile` per-call state record (`ef_state`).
const EF_DATA: u64 = 0;
const EF_CHILD: u64 = 1;
const EF_CALLBACK: u64 = 2;
const EF_CMD: u64 = 3;
const EF_ARGS: u64 = 4;
const EF_ENCODING: u64 = 5;
const EF_MAX_BUFFER: u64 = 6;
const EF_KILL_SIGNAL: u64 = 7;
const EF_STDOUT: u64 = 8;
const EF_STDERR: u64 = 9;
const EF_STDOUT_LEN: u64 = 10;
const EF_STDERR_LEN: u64 = 11;
const EF_KILLED: u64 = 12;
const EF_EXITED: u64 = 13;
const EF_TIMEOUT_ID: u64 = 14;
const EF_EX: u64 = 15;

/// `execFile(file, args, options, callback)`.
fn host_exec_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    exec_file_inner(cx, d, args.get(0), args.get(1), args.get(2), args.get(3))
}

#[inline(never)]
fn exec_file_inner<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    file_in: Local<'s>,
    args_in: Local<'s>,
    options_in: Local<'s>,
    callback_in: Local<'s>,
) -> JsResult<Local<'s>> {
    let (file, norm_args, raw_opts, callback) =
        normalize_exec_file_args(cx, file_in, args_in, options_in, callback_in)?;

    let opts = cx.new_object_with_proto(Local::null());
    let utf8 = js_str(cx, "utf8")?;
    let sigterm = js_str(cx, "SIGTERM")?;
    put_props(
        cx,
        opts,
        &[
            ("encoding", utf8),
            ("timeout", Local::int32(0)),
            ("maxBuffer", Local::number(MAX_BUFFER)),
            ("killSignal", sigterm),
            ("cwd", Local::null()),
            ("env", Local::null()),
            ("shell", Local::boolean(false)),
        ],
    )?;
    if let Some(src) = raw_opts.as_object() {
        inspect::copy_data_properties(cx, opts, src)?;
    }

    let timeout_v = get_prop(cx, opts.into(), "timeout")?;
    let timeout_ms = validate_timeout(cx, timeout_v)?;
    let max_buf_v = get_prop(cx, opts.into(), "maxBuffer")?;
    let _ = validate_max_buffer(cx, max_buf_v)?;
    let kill_sig_v = get_prop(cx, opts.into(), "killSignal")?;
    let kill_sig = sanitize_kill_signal(cx, kill_sig_v)?;
    let kill_sig_js = kill_sig.map_or(Local::undefined(), Local::int32);

    let spawn_opts = cx.new_object();
    for key in ["cwd", "env", "gid", "shell", "signal", "uid"] {
        let v = get_prop(cx, opts.into(), key)?;
        put_prop(cx, spawn_opts, key, v)?;
    }
    let wh_v = get_prop(cx, opts.into(), "windowsHide")?;
    let wh = cx.to_boolean(wh_v);
    let wva_v = get_prop(cx, opts.into(), "windowsVerbatimArguments")?;
    let wva = cx.to_boolean(wva_v);
    put_props(
        cx,
        spawn_opts,
        &[
            ("windowsHide", Local::boolean(wh)),
            ("windowsVerbatimArguments", Local::boolean(wva)),
        ],
    )?;

    let child = spawn_inner(cx, d, file, norm_args, spawn_opts.into())?;

    let enc_opt = get_prop(cx, opts.into(), "encoding")?;
    let encoding = if !is_str_eq(cx, enc_opt, "buffer")? && check_is_encoding(cx, d, enc_opt)? {
        enc_opt
    } else {
        Local::null()
    };

    let stdout_arr = cx.new_array();
    let stderr_arr = cx.new_array();
    let ef_state = mk_rec(
        cx,
        &[
            d.value(),
            child,
            callback,
            file,
            norm_args,
            encoding,
            max_buf_v,
            kill_sig_js,
            stdout_arr.into(),
            stderr_arr.into(),
            Local::number(0.0),
            Local::number(0.0),
            Local::boolean(false),
            Local::boolean(false),
            Local::null(),
            Local::null(),
        ],
    );

    if timeout_ms > 0.0 {
        let delayed = mk_cb(cx, ef_delayed_kill, "delayedKill", 0, ef_state.into());
        let tid = call_timer(
            cx,
            d,
            Cp::FnSetTimeout,
            &[delayed, Local::number(timeout_ms)],
        )?;
        set_slot(cx, ef_state, EF_TIMEOUT_ID, tid)?;
    }

    for (name, cb_name, cb_fn) in [
        ("stdout", "onChildStdout", ef_on_stdout as ep9_vm::HostFn),
        ("stderr", "onChildStderr", ef_on_stderr as ep9_vm::HostFn),
    ] {
        let stream = get_prop(cx, child, name)?;
        if cx.to_boolean(stream) {
            if cx.to_boolean(encoding) {
                call_method(cx, stream, "setEncoding", &[encoding])?;
            }
            let on_chunk = mk_cb(cx, cb_fn, cb_name, 1, ef_state.into());
            on_ev(cx, stream, "on", "data", on_chunk)?;
        }
    }

    let exit_fn = mk_cb(cx, ef_exit_handler, "exithandler", 2, ef_state.into());
    let err_fn = mk_cb(cx, ef_error_handler, "errorhandler", 1, ef_state.into());
    on_ev(cx, child, "addListener", "close", exit_fn)?;
    on_ev(cx, child, "addListener", "error", err_fn)?;

    Ok(child)
}

#[inline(never)]
fn collect_ef_stream<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    child: Local<'s>,
    encoding: Local<'s>,
    stream_name: &str,
    chunks: Local<'s>,
) -> JsResult<Local<'s>> {
    let str_mode = cx.to_boolean(encoding) || {
        let s = get_prop(cx, child, stream_name)?;
        if s.is_undefined_or_null() {
            false
        } else {
            let re = get_prop(cx, s, "readableEncoding")?;
            cx.to_boolean(re)
        }
    };
    if str_mode {
        join_js_strings(cx, chunks)
    } else {
        let buf_ctor = get_buffer_ctor(cx, d)?;
        call_method(cx, buf_ctor, "concat", &[chunks])
    }
}

#[inline(never)]
fn destroy_child_stdio<'s>(cx: &mut Cx<'s>, child: Local<'s>) -> JsResult<()> {
    for name in ["stdout", "stderr"] {
        let s = get_prop(cx, child, name)?;
        if cx.to_boolean(s) {
            call_method(cx, s, "destroy", &[])?;
        }
    }
    Ok(())
}

#[inline(never)]
fn ef_run_exit<'s>(
    cx: &mut Cx<'s>,
    st: Local<'s, JsArray>,
    code: Local<'s>,
    signal: Local<'s>,
) -> JsResult<()> {
    if get_slot(cx, st, EF_EXITED).as_bool() == Some(true) {
        return Ok(());
    }
    set_slot(cx, st, EF_EXITED, Local::boolean(true))?;

    let Some(d) = ChildData::from(get_slot(cx, st, EF_DATA)) else {
        return Ok(());
    };
    let tid = get_slot(cx, st, EF_TIMEOUT_ID);
    if cx.to_boolean(tid) {
        call_timer(cx, d, Cp::FnClearTimeout, &[tid])?;
        set_slot(cx, st, EF_TIMEOUT_ID, Local::null())?;
    }

    let cb = get_slot(cx, st, EF_CALLBACK);
    if !cx.to_boolean(cb) {
        return Ok(());
    }

    let child = get_slot(cx, st, EF_CHILD);
    let encoding = get_slot(cx, st, EF_ENCODING);
    let stdout_val = collect_ef_stream(
        cx,
        d,
        child,
        encoding,
        "stdout",
        get_slot(cx, st, EF_STDOUT),
    )?;
    let stderr_val = collect_ef_stream(
        cx,
        d,
        child,
        encoding,
        "stderr",
        get_slot(cx, st, EF_STDERR),
    )?;

    let ex = get_slot(cx, st, EF_EX);
    if !cx.to_boolean(ex) && code.as_number() == Some(0.0) && signal.is_null() {
        call_fn(
            cx,
            cb,
            Local::undefined(),
            &[Local::null(), stdout_val, stderr_val],
        )?;
        return Ok(());
    }

    let cmd_v = get_slot(cx, st, EF_CMD);
    let mut cmd = to_str(cx, cmd_v)?;
    let norm_args = get_slot(cx, st, EF_ARGS);
    if let Some(arr) = norm_args.as_array()
        && cx.array_length(arr).unwrap_or(0) > 0
    {
        let joined = join_array(cx, norm_args, " ")?;
        cmd.push(' ');
        cmd.push_str(&joined);
    }

    let err_val = if cx.to_boolean(ex) {
        ex
    } else {
        let prefix = cx.new_string(&concat_strs(&["Command failed: ", &cmd, "\n"]))?;
        let stderr_s = cx.to_string(stderr_val)?;
        let msg = cx.string_concat(prefix, stderr_s)?;
        let err_code = if code.as_number().is_some_and(|n| n < 0.0) {
            let name = error_name_text(code);
            js_str(cx, &name)?
        } else {
            code
        };
        let child_killed = get_prop(cx, child, "killed")?;
        let killed =
            cx.to_boolean(child_killed) || get_slot(cx, st, EF_KILLED).as_bool() == Some(true);
        let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
        let err = cx.new_error_object(proto, Some(msg));
        assign_props(
            cx,
            err.into(),
            &[
                ("code", err_code),
                ("killed", Local::boolean(killed)),
                ("signal", signal),
            ],
        )?;
        err.into()
    };

    let cmd_js = js_str(cx, &cmd)?;
    assign_prop(cx, err_val, "cmd", cmd_js)?;
    call_fn(
        cx,
        cb,
        Local::undefined(),
        &[err_val, stdout_val, stderr_val],
    )?;
    Ok(())
}

#[inline(never)]
fn ef_run_kill<'s>(cx: &mut Cx<'s>, st: Local<'s, JsArray>) -> JsResult<()> {
    let child = get_slot(cx, st, EF_CHILD);
    destroy_child_stdio(cx, child)?;
    set_slot(cx, st, EF_KILLED, Local::boolean(true))?;
    let kill_sig = get_slot(cx, st, EF_KILL_SIGNAL);
    if let Err(t) = call_method(cx, child, "kill", &[kill_sig]) {
        let e = cx.catch_exception(t)?;
        set_slot(cx, st, EF_EX, e)?;
        ef_run_exit(cx, st, Local::undefined(), Local::undefined())?;
    }
    Ok(())
}

fn ef_exit_handler<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(st) = cx.closure_data(args.callee()).as_array() {
        ef_run_exit(cx, st, args.get(0), args.get(1))?;
    }
    Ok(Local::undefined())
}

fn ef_error_handler<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(st) = cx.closure_data(args.callee()).as_array() {
        set_slot(cx, st, EF_EX, args.get(0))?;
        let child = get_slot(cx, st, EF_CHILD);
        destroy_child_stdio(cx, child)?;
        ef_run_exit(cx, st, Local::undefined(), Local::undefined())?;
    }
    Ok(Local::undefined())
}

fn ef_delayed_kill<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(st) = cx.closure_data(args.callee()).as_array() {
        ef_run_kill(cx, st)?;
        set_slot(cx, st, EF_TIMEOUT_ID, Local::null())?;
    }
    Ok(Local::undefined())
}

fn ef_on_stdout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    ef_on_chunk(cx, &args, true)?;
    Ok(Local::undefined())
}

fn ef_on_stderr<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    ef_on_chunk(cx, &args, false)?;
    Ok(Local::undefined())
}

#[inline(never)]
fn ef_on_chunk<'s>(cx: &mut Cx<'s>, args: &Args<'s>, is_stdout: bool) -> JsResult<()> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(());
    };
    let Some(d) = ChildData::from(get_slot(cx, st, EF_DATA)) else {
        return Ok(());
    };
    let chunk = args.get(0);
    let (arr_slot, len_slot, stream_name) = if is_stdout {
        (EF_STDOUT, EF_STDOUT_LEN, "stdout")
    } else {
        (EF_STDERR, EF_STDERR_LEN, "stderr")
    };
    let Some(arr) = get_slot(cx, st, arr_slot).as_array() else {
        return Ok(());
    };
    let max_buf_v = get_slot(cx, st, EF_MAX_BUFFER);
    // Match JS `total > options.maxBuffer`: `null` coerces to `0`, `undefined` is unlimited.
    let max_buf: Option<f64> = if max_buf_v.is_null() {
        Some(0.0)
    } else {
        max_buf_v.as_number()
    };
    if max_buf == Some(f64::INFINITY) {
        let idx = cx.array_length(arr).unwrap_or(0);
        set_idx(cx, arr.into(), idx, chunk)?;
        return Ok(());
    }
    let child = get_slot(cx, st, EF_CHILD);
    let stream = get_prop(cx, child, stream_name)?;
    let enc = get_prop(cx, stream, "readableEncoding")?;
    let chunk_len = if cx.to_boolean(enc) {
        let buf_ctor = get_buffer_ctor(cx, d)?;
        call_method(cx, buf_ctor, "byteLength", &[chunk, enc])?
            .as_number()
            .unwrap_or(0.0)
    } else {
        get_prop(cx, chunk, "length")?.as_number().unwrap_or(0.0)
    };
    let prev = get_slot(cx, st, len_slot).as_number().unwrap_or(0.0);
    let total = prev + chunk_len;
    set_slot(cx, st, len_slot, Local::number(total))?;

    if max_buf.is_some_and(|max| total > max) {
        let max = max_buf.unwrap_or(0.0);
        let truncated_len = max - prev;
        let sliced = call_method(
            cx,
            chunk,
            "slice",
            &[Local::int32(0), Local::number(truncated_len)],
        )?;
        let idx = cx.array_length(arr).unwrap_or(0);
        set_idx(cx, arr.into(), idx, sliced)?;
        let err = new_max_buffer_error(cx, stream_name)?;
        set_slot(cx, st, EF_EX, err.into())?;
        ef_run_kill(cx, st)?;
    } else {
        let idx = cx.array_length(arr).unwrap_or(0);
        set_idx(cx, arr.into(), idx, chunk)?;
    }
    Ok(())
}

/// `[util.promisify.custom]` for `exec`.
fn host_exec_promisify<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    custom_promise_exec(cx, &args, true)
}

/// `[util.promisify.custom]` for `execFile`.
fn host_exec_file_promisify<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    custom_promise_exec(cx, &args, false)
}

#[inline(never)]
fn custom_promise_exec<'s>(cx: &mut Cx<'s>, args: &Args<'s>, is_exec: bool) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, args)?;
    let promise_ctor = cx.intrinsic(IntrinsicId::Promise);
    let cap = cx.new_promise_capability(promise_ctor)?;
    let cb_rec = mk_rec(cx, &[d.value(), cap.resolve, cap.reject]);
    let cb = mk_cb(cx, custom_promise_cb, "", 3, cb_rec.into());

    // Match `orig(...args, cb)` where `cb` is appended after all caller arguments without
    // overwriting a caller-supplied 3rd arg (`exec`) or 4th arg (`execFile`).
    let arity = if is_exec { 3 } else { 4 };
    let n = args.len();
    let mut a = [Local::undefined(); 4];
    for (i, slot) in a.iter_mut().take(n.min(arity)).enumerate() {
        *slot = args.get(i);
    }
    if n < arity
        && let Some(slot) = a.get_mut(n)
    {
        *slot = cb;
    }
    let child = if is_exec {
        exec_inner(cx, d, a[0], a[1], a[2])?
    } else {
        exec_file_inner(cx, d, a[0], a[1], a[2], a[3])?
    };
    assign_prop(cx, cap.promise.into(), "child", child)?;
    Ok(cap.promise.into())
}

fn custom_promise_cb<'s>(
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
    let resolve = get_slot(cx, rec, 1);
    let reject = get_slot(cx, rec, 2);
    let err = args.get(0);
    let stdout = args.get(1);
    let stderr = args.get(2);
    if !err.is_null() {
        assign_prop(cx, err, "stdout", stdout)?;
        assign_prop(cx, err, "stderr", stderr)?;
        call_fn(cx, reject, Local::undefined(), &[err])?;
    } else {
        let res = object_from_template(
            cx,
            d,
            Cp::LikeExecResult,
            &EXEC_RESULT_KEYS,
            &[stdout, stderr],
        )?;
        call_fn(cx, resolve, Local::undefined(), &[res.into()])?;
    }
    Ok(Local::undefined())
}

// ---- fork / _forkChild ---------------------------------------------------------------------------

/// `fork(modulePath, args = [], options)`: runs Node's full validation, then delegates to `spawn`.
#[cold]
fn host_fork<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let module_path = get_validated_path(cx, d, args.get(0), "modulePath")?;

    let mut fork_args_val = args.get(1);
    let mut options_val = args.get(2);

    if fork_args_val.is_undefined_or_null() {
        fork_args_val = cx.new_array().into();
    } else if fork_args_val.is_object()
        && !fork_args_val.is_callable()
        && !cx.is_array_or_throw(fork_args_val)?
    {
        options_val = fork_args_val;
        fork_args_val = cx.new_array().into();
    } else {
        validate::array(cx, fork_args_val, "args".into())?;
    }

    if !options_val.is_undefined_or_null() {
        validate::object(cx, options_val, "options".into(), 0)?;
    }

    let opts = cx.new_object_with_proto(Local::null());
    if let Some(o) = options_val.as_object() {
        inspect::copy_data_properties(cx, opts, o)?;
    }
    put_prop(cx, opts, "shell", Local::boolean(false))?;

    let proc = get_process(cx, d)?;
    let mut exec_path = get_prop(cx, opts.into(), "execPath")?;
    if !cx.to_boolean(exec_path) {
        exec_path = get_prop(cx, proc, "execPath")?;
        put_prop(cx, opts, "execPath", exec_path)?;
    }
    validate_arg_null_check(cx, exec_path, "options.execPath")?;

    let proc_exec_argv = get_prop(cx, proc, "execArgv")?;
    let opt_exec_argv = get_prop(cx, opts.into(), "execArgv")?;
    let mut exec_argv = if cx.to_boolean(opt_exec_argv) {
        opt_exec_argv
    } else {
        proc_exec_argv
    };
    let exec_argv_obj = cx.to_object(exec_argv)?;
    validate_args_null_check(cx, exec_argv_obj, "options.execArgv")?;

    let proc_eval = get_prop(cx, proc, "_eval")?;
    if exec_argv.is_same_bits(&proc_exec_argv) && !proc_eval.is_undefined_or_null() {
        let len = obj_len(cx, exec_argv_obj)?;
        let mut found: Option<u64> = None;
        for i in (0..len).rev() {
            if (i & 255) == 255 {
                cx.poll_interrupt()?;
            }
            let v = get_idx(cx, exec_argv_obj, i)?;
            if cx.is_strictly_equal(v, proc_eval) {
                found = Some(i);
                break;
            }
        }
        if let Some(idx) = found
            && idx > 0
        {
            let trimmed = cx.new_array();
            let mut out_i = 0u64;
            for i in 0..len {
                if i == idx - 1 || i == idx {
                    continue;
                }
                let v = get_idx(cx, exec_argv_obj, i)?;
                set_idx(cx, trimmed.into(), out_i, v)?;
                out_i += 1;
            }
            exec_argv = trimmed.into();
        }
    }

    let combined = cx.new_array();
    let at = spread(cx, combined, exec_argv, "execArgv")?;
    let mp_js = js_str(cx, &module_path)?;
    set_idx(cx, combined.into(), at, mp_js)?;
    let fa_obj = cx.to_object(fork_args_val)?;
    copy_array_items(cx, combined, fa_obj, at + 1)?;

    let opt_stdio = get_prop(cx, opts.into(), "stdio")?;
    if opt_stdio.is_string() {
        let arr = stdio_string_to_array(cx, opt_stdio, Some("ipc"))?;
        put_prop(cx, opts, "stdio", arr.into())?;
    } else if !opt_stdio.is_object() || !cx.is_array_or_throw(opt_stdio)? {
        let silent_v = get_prop(cx, opts.into(), "silent")?;
        let silent = cx.to_boolean(silent_v);
        let mode = js_str(cx, if silent { "pipe" } else { "inherit" })?;
        let arr = stdio_string_to_array(cx, mode, Some("ipc"))?;
        put_prop(cx, opts, "stdio", arr.into())?;
    } else {
        let s_obj = cx.to_object(opt_stdio)?;
        let s_len = obj_len(cx, s_obj)?;
        let mut has_ipc = false;
        for i in 0..s_len {
            if (i & 255) == 255 {
                cx.poll_interrupt()?;
            }
            let v = get_idx(cx, s_obj, i)?;
            if is_str_eq(cx, v, "ipc")? {
                has_ipc = true;
                break;
            }
        }
        if !has_ipc {
            return Err(errors::throw_with(
                cx,
                Code::ChildProcessIpcRequired,
                &["options.stdio"],
            ));
        }
    }

    spawn_inner(cx, d, exec_path, combined.into(), opts.into())
}

/// `_forkChild(fd, serializationMode)`: the channel to the parent of this process.
#[cold]
fn host_fork_child<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let fd = cx.to_int32(args.get(0))?;
    let advanced = is_str_eq(cx, args.get(1), "advanced")?;
    channel::to_parent(cx, d, fd, advanced)?;
    Ok(Local::undefined())
}

#[cfg(test)]
mod scanner_tests {
    use super::{dedupe_windows_env_keys, is_windows_cmd_shell};

    #[test]
    fn windows_cmd_shell_scanner_matches_regex() {
        for yes in [
            "cmd",
            "CMD",
            "cmd.exe",
            "CMD.EXE",
            "C:\\Windows\\System32\\cmd.exe",
            "\\cmd",
            "a\\b\\Cmd.Exe",
        ] {
            assert!(is_windows_cmd_shell(yes), "expected true for {yes:?}");
        }
        for no in [
            "",
            "cmd.exe ",
            " cmd.exe",
            "acmd.exe",
            "C:/Windows/System32/cmd.exe",
            "a\n\\cmd.exe",
            "a\r\\cmd.exe",
            "cmd.bat",
            "powershell.exe",
        ] {
            assert!(!is_windows_cmd_shell(no), "expected false for {no:?}");
        }
    }

    #[test]
    fn windows_env_key_sort_and_dedupe_matches_utf16() {
        let input: Vec<String> = ["path", "PATH", "Z", "a", "B", "Path", "b"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(dedupe_windows_env_keys(input), vec!["B", "PATH", "Z", "a"]);
    }
}
