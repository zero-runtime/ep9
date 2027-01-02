//! `process.env` Proxy (node: `src/node_env_var.cc`): values are coerced to strings, properties
//! are always writable/enumerable/configurable, NUL truncates keys and values, empty keys or
//! keys containing `=` are ignored, and Windows keys are case-insensitive.
//!
//! On Unix only `set`, `defineProperty`, `deleteProperty`, and `preventExtensions` traps are
//! installed so `process.env.X` reads forward directly to the target object with zero trap call.

#[cfg(windows)]
use ep9_vm::PropertyDescriptor;
use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsArray, JsObject, JsResult, JsStr, JsString, Local};

use super::super::child::channel::{CHANNEL_FD, CHANNEL_MODE};
use super::super::{shared, sys, throw_code};
use super::{ENV_PROXY, ENV_TARGET, FORCED, set_slot};
use crate::keep;

/// `K.mods` key of `[process.env proxy, backing env object]` for [`clone_form`].
const ENV_KEEP: &str = "ep9:env";

/// Slots in the `env` Proxy closure record (`env_data`).
const TARGET: u64 = 0;
const PROXY: u64 = 1;
const PROC_DATA: u64 = 2;
/// Windows: null-proto map from upper-case key -> original key.
#[cfg(windows)]
const NAMES: u64 = 3;
/// Windows: last queried missing key.
#[cfg(windows)]
const MISSING: u64 = 4;

/// Creates the backing env object, wraps it in node's Proxy, stores it in `proc_data` and
/// `K.mods["ep9:env"]`, and updates `proc_data[FORCED]`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    proc_data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsObject>> {
    let target = build_target(cx)?;
    let names: Local<'s> = if cfg!(windows) {
        let map = cx.new_object_with_proto(Local::null());
        let keys = cx.own_property_keys(target)?;
        let len = cx.array_length(keys).unwrap_or(0);
        for i in 0..len {
            let key = cx.get_index(keys, i)?;
            if let Some(s) = key.as_string() {
                let upper = cx.to_rust_string(s)?.to_uppercase();
                let upper_key = cx.new_string(&upper)?;
                let pk = cx.to_property_key(upper_key)?;
                cx.create_data_property_or_throw(map, pk, key)?;
            }
        }
        map.into()
    } else {
        Local::undefined()
    };

    let env_data = cx.new_record(&[
        target.into(),
        Local::undefined(),
        proc_data.into(),
        names,
        Local::undefined(),
    ]);

    let traps = cx.new_object_with_proto(Local::null());
    let base_traps: [(&str, u32, HostFn); 4] = [
        ("set", 4, trap_set),
        ("defineProperty", 3, trap_define_property),
        ("deleteProperty", 2, trap_delete_property),
        ("preventExtensions", 1, trap_prevent_extensions),
    ];
    for (name, len, f) in base_traps {
        let func = cx.new_builtin_closure(f, name, len, env_data);
        cx.create_data_property_or_throw(traps, name, func)?;
    }
    #[cfg(windows)]
    {
        let win_traps: [(&str, u32, HostFn); 3] = [
            ("get", 3, trap_get_win),
            ("has", 2, trap_has_win),
            ("getOwnPropertyDescriptor", 2, trap_get_own_desc_win),
        ];
        for (name, len, f) in win_traps {
            let func = cx.new_builtin_closure(f, name, len, env_data);
            cx.create_data_property_or_throw(traps, name, func)?;
        }
    }

    let proxy = cx.proxy_create(target, traps)?;
    set_slot(cx, env_data, PROXY, proxy.into())?;
    set_slot(cx, proc_data, ENV_PROXY, proxy.into())?;
    set_slot(cx, proc_data, ENV_TARGET, target.into())?;

    let forced = !cx.get(proxy, "FORCE_COLOR")?.is_undefined();
    set_slot(cx, proc_data, FORCED, Local::boolean(forced))?;

    let pair = cx.new_array();
    cx.create_data_property_index_or_throw(pair, 0, proxy)?;
    cx.create_data_property_index_or_throw(pair, 1, target)?;
    keep::mods_set(cx, k, ENV_KEEP, pair.into())?;

    Ok(proxy)
}

/// What a parent tells this process with the environment.
const OURS: [&str; 3] = [crate::cli::CHILD_ENV, CHANNEL_FD, CHANNEL_MODE];

/// Builds the plain backing object from the worker's env pairs or `std::env::vars_os()`.
fn build_target<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    let rt = shared(cx)?;
    if let Some(pairs) = rt.workers.env() {
        for (key, val) in pairs {
            let v = cx.new_string(val)?;
            cx.create_data_property_or_throw(o, key.as_str(), v)?;
        }
        return Ok(o);
    }
    let node = std::sync::Arc::clone(&rt.node);
    drop(rt);
    for (key, val) in std::env::vars_os() {
        let (key, val) = (key.to_string_lossy(), val.to_string_lossy());
        // (Windows keeps per-drive cwd in names like `=C:`: node does not list them. And how a parent of this
        // runtime marks its children is nothing for the program.)
        if !key.starts_with('=') && !OURS.contains(&&*key) {
            let v = cx.new_string(&val)?;
            cx.create_data_property_or_throw(o, &*key, v)?;
        }
    }
    // `--env-file`: what the environment does not have. The last file wins.
    for (key, val) in &node.env_file {
        if std::env::var_os(key).is_none() {
            let v = cx.new_string(val)?;
            cx.create_data_property_or_throw(o, key.as_str(), v)?;
        }
    }
    Ok(o)
}

/// What `structuredClone` copies for `o`: for `process.env` (a Proxy here, plain object in node)
/// the backing object; else `o`.
pub(crate) fn clone_form<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    if !cx.is_proxy(o) {
        return Ok(o);
    }
    let k = keep::of_global(cx)?;
    let Some(pair) = keep::mods_get(cx, k, ENV_KEEP)?.and_then(|p| p.as_object()) else {
        return Ok(o);
    };
    let (proxy, env) = (cx.get_index(pair, 0)?, cx.get_index(pair, 1)?);
    Ok(match env.as_object() {
        Some(env) if proxy.is_same_bits(&o) => env,
        _ => o,
    })
}

fn env_data_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    cx.closure_data(args.callee())
        .as_array()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: env trap has no record"))
}

/// Truncates a JS string at its first NUL code unit, returning the original handle if none.
fn cut_at_nul<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Local<'s, JsString>> {
    let flat = cx.flatten(s)?;
    match cx.json_units(flat) {
        JsStr::Latin1(bytes) => match bytes.iter().position(|&b| b == 0) {
            Some(pos) => {
                let prefix: Vec<u8> = bytes.get(..pos).unwrap_or_default().to_vec();
                cx.new_string_latin1(&prefix)
            }
            None => Ok(s),
        },
        JsStr::Utf16(units) => match units.iter().position(|&u| u == 0) {
            Some(pos) => {
                let prefix: Vec<u16> = units.get(..pos).unwrap_or_default().to_vec();
                cx.new_string_utf16(&prefix)
            }
            None => Ok(s),
        },
    }
}

/// True if `s` contains `=`.
fn has_equals<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<bool> {
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(bytes) => bytes.contains(&b'='),
        JsStr::Utf16(units) => units.contains(&u16::from(b'=')),
    })
}

/// Windows: resolves a string key to its existing case variant in `NAMES`, or returns `key`.
fn name_of<'s>(
    cx: &mut Cx<'s>,
    env_data: Local<'s, JsArray>,
    key: Local<'s>,
) -> JsResult<Local<'s>> {
    #[cfg(windows)]
    if let Some(s) = key.as_string()
        && let Some(names) = cx
            .dense_element(env_data, NAMES)
            .and_then(|v| v.as_object())
    {
        let upper = cx.to_rust_string(s)?.to_uppercase();
        let uk = cx.new_string(&upper)?;
        let pk = cx.to_property_key(uk)?;
        // Authoritative lookup on the internal null-prototype map: absent keys return undefined,
        // so only accept an actual stored string spelling.
        let existing = cx.get(names, pk)?;
        if existing.is_string() {
            return Ok(existing);
        }
    }
    #[cfg(not(windows))]
    let _ = (cx, env_data);
    Ok(key)
}

fn update_forced<'s>(
    cx: &mut Cx<'s>,
    env_data: Local<'s, JsArray>,
    key_len: usize,
) -> JsResult<()> {
    if key_len == 11
        && let Some(proxy) = cx
            .dense_element(env_data, PROXY)
            .and_then(|v| v.as_object())
        && let Some(proc_data) = cx
            .dense_element(env_data, PROC_DATA)
            .and_then(|v| v.as_array())
    {
        let forced = !cx.get(proxy, "FORCE_COLOR")?.is_undefined();
        set_slot(cx, proc_data, FORCED, Local::boolean(forced))?;
    }
    Ok(())
}

/// Core write of `process.env[key] = val` (`set` and `defineProperty` traps).
fn set_env<'s>(
    cx: &mut Cx<'s>,
    env_data: Local<'s, JsArray>,
    key: Local<'s>,
    val: Local<'s>,
) -> JsResult<Local<'s>> {
    let key_s = cx.to_string(key)?;
    let key_s = cut_at_nul(cx, key_s)?;
    let val_s = cx.to_string(val)?;
    let val_s = cut_at_nul(cx, val_s)?;

    let key_len = cx.string_len(key_s);
    if key_len == 0 || has_equals(cx, key_s)? {
        return Ok(Local::boolean(true));
    }

    #[cfg(windows)]
    let final_key: Local<'s> = {
        let resolved = name_of(cx, env_data, key_s.into())?;
        if let Some(names) = cx
            .dense_element(env_data, NAMES)
            .and_then(|v| v.as_object())
        {
            let upper = cx.to_rust_string(resolved)?.to_uppercase();
            let uk = cx.new_string(&upper)?;
            let pk = cx.to_property_key(uk)?;
            cx.create_data_property_or_throw(names, pk, resolved)?;
        }
        set_slot(cx, env_data, MISSING, Local::undefined())?;
        resolved
    };
    #[cfg(not(windows))]
    let final_key: Local<'s> = key_s.into();

    let Some(target) = cx
        .dense_element(env_data, TARGET)
        .and_then(|v| v.as_object())
    else {
        return Ok(Local::boolean(true));
    };
    let pk = cx.to_property_key(final_key)?;
    cx.set(target, pk, val_s, true)?;

    if key_len == 2 && cx.to_rust_string(final_key)? == "TZ" {
        let tz = cx.to_rust_string(val_s)?;
        sys::set_time_zone(cx, Some(&tz))?;
    }
    update_forced(cx, env_data, key_len)?;
    Ok(Local::boolean(true))
}

/// `set(target, key, val, receiver)` trap.
fn trap_set<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env_data = env_data_of(cx, &args)?;
    let (target, key, val, receiver) = (args.get(0), args.get(1), args.get(2), args.get(3));
    let proxy = cx
        .dense_element(env_data, PROXY)
        .unwrap_or(Local::undefined());
    if !receiver.is_same_bits(&proxy) {
        let target = cx.to_object(target)?;
        let name = name_of(cx, env_data, key)?;
        let pk = cx.to_property_key(name)?;
        let ok = cx.set_with_receiver(target, pk, val, receiver)?;
        return Ok(Local::boolean(ok));
    }
    set_env(cx, env_data, key, val)
}

/// `defineProperty(target, key, desc)` trap.
fn trap_define_property<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env_data = env_data_of(cx, &args)?;
    let key = args.get(1);
    let desc = cx.to_object(args.get(2))?;
    let has_val = cx.has_property(desc, "value")?;
    let valid = if has_val {
        let w = cx.get(desc, "writable")?;
        let e = cx.get(desc, "enumerable")?;
        let c = cx.get(desc, "configurable")?;
        cx.to_boolean(w) && cx.to_boolean(e) && cx.to_boolean(c)
    } else {
        false
    };
    if !valid {
        let is_accessor =
            !has_val && (cx.has_property(desc, "get")? || cx.has_property(desc, "set")?);
        let msg = if is_accessor {
            "'process.env' does not accept an accessor(getter/setter) descriptor"
        } else {
            "'process.env' only accepts a configurable, writable, and enumerable data descriptor"
        };
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            msg,
            "ERR_INVALID_OBJECT_DEFINE_PROPERTY",
        ));
    }
    let val = cx.get(desc, "value")?;
    set_env(cx, env_data, key, val)
}

/// `deleteProperty(target, key)` trap.
fn trap_delete_property<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env_data = env_data_of(cx, &args)?;
    let target = cx.to_object(args.get(0))?;
    let key = name_of(cx, env_data, args.get(1))?;
    let pk = cx.to_property_key(key)?;
    let _ = cx.delete(target, pk)?;
    if let Some(s) = key.as_string() {
        #[cfg(windows)]
        if let Some(names) = cx
            .dense_element(env_data, NAMES)
            .and_then(|v| v.as_object())
        {
            let upper = cx.to_rust_string(s)?.to_uppercase();
            let uk = cx.new_string(&upper)?;
            let upk = cx.to_property_key(uk)?;
            let _ = cx.delete(names, upk)?;
        }
        let len = cx.string_len(s);
        if len == 2 && cx.to_rust_string(s)? == "TZ" {
            sys::set_time_zone(cx, None)?;
        }
        update_forced(cx, env_data, len)?;
    }
    Ok(Local::boolean(true))
}

/// `preventExtensions()` trap.
fn trap_prevent_extensions<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_type_error("Cannot freeze"))
}

#[cfg(windows)]
fn trap_get_win<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env_data = env_data_of(cx, &args)?;
    let target = cx.to_object(args.get(0))?;
    let (key, receiver) = (args.get(1), args.get(2));
    let pk = cx.to_property_key(key)?;
    let val = cx.get(target, pk)?;
    if val.is_string() {
        return Ok(val);
    }
    if val.is_undefined() {
        let missing = cx
            .dense_element(env_data, MISSING)
            .unwrap_or(Local::undefined());
        if cx.is_strictly_equal(key, missing) {
            return Ok(val);
        }
    }
    let name = name_of(cx, env_data, key)?;
    if val.is_undefined() && cx.is_strictly_equal(name, key) {
        set_slot(cx, env_data, MISSING, key)?;
    }
    let name_key = cx.to_property_key(name)?;
    cx.get_with_receiver(target, name_key, receiver)
}

#[cfg(windows)]
fn trap_has_win<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env_data = env_data_of(cx, &args)?;
    let target = cx.to_object(args.get(0))?;
    let name = name_of(cx, env_data, args.get(1))?;
    let pk = cx.to_property_key(name)?;
    Ok(Local::boolean(cx.has_property(target, pk)?))
}

#[cfg(windows)]
fn trap_get_own_desc_win<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let env_data = env_data_of(cx, &args)?;
    let target = cx.to_object(args.get(0))?;
    let key = args.get(1);
    let pk = cx.to_property_key(key)?;
    let desc = match cx.get_own_property(target, pk)? {
        Some(d) => Some(d),
        None => {
            let name = name_of(cx, env_data, key)?;
            let name_key = cx.to_property_key(name)?;
            cx.get_own_property(target, name_key)?
        }
    };
    let Some(d) = desc else {
        return Ok(Local::undefined());
    };
    from_property_descriptor(cx, d)
}

#[cfg(windows)]
fn from_property_descriptor<'s>(cx: &mut Cx<'s>, d: PropertyDescriptor<'s>) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    if let Some(v) = d.value {
        cx.create_data_property_or_throw(o, "value", v)?;
    }
    if let Some(w) = d.writable {
        cx.create_data_property_or_throw(o, "writable", Local::boolean(w))?;
    }
    if let Some(g) = d.get {
        cx.create_data_property_or_throw(o, "get", g)?;
    }
    if let Some(s) = d.set {
        cx.create_data_property_or_throw(o, "set", s)?;
    }
    if let Some(e) = d.enumerable {
        cx.create_data_property_or_throw(o, "enumerable", Local::boolean(e))?;
    }
    if let Some(c) = d.configurable {
        cx.create_data_property_or_throw(o, "configurable", Local::boolean(c))?;
    }
    Ok(o.into())
}
