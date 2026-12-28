// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/os.js (v24.22.1).

//! `node:os` in Rust (`HostTable` form) on `ep9_os`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::net::IpAddr;

use ep9_vm::{
    Args, Cx, HostForm, HostTable, JsArray, JsObject, JsResult, JsStr, JsString, Local, PropAttrs,
    WellKnownSymbol,
};

use super::buffer::{self, check::old_kind};
use super::errors::{self, validate};
use super::process::{object_from_template, object_from_template_below, push_idx, template_of};
use super::{get, sys, uv};

const FILE: &str = "node:os";

/// Slots in the `os` module record (`data`).
const KEEP: u64 = 0;
const PROCESS: u64 = 1;
const KEY_PLATFORM: u64 = 2;
const KEY_ARCH: u64 = 3;
const CONSTANTS: u64 = 4;
const TPL_TIMES: u64 = 5;
const TPL_CPU: u64 = 6;
const TPL_IPV4: u64 = 7;
const TPL_IPV6: u64 = 8;
const TPL_USER: u64 = 9;
const SLOTS: usize = 10;

/// The 14 functions that receive `[Symbol.toPrimitive] = () => f()`.
const TO_PRIMITIVE_NAMES: [&str; 14] = [
    "arch",
    "availableParallelism",
    "endianness",
    "freemem",
    "homedir",
    "hostname",
    "platform",
    "release",
    "tmpdir",
    "totalmem",
    "type",
    "uptime",
    "version",
    "machine",
];

old_kind! {
    arch_fn => arch_steps;
    cpus_fn => cpus_steps;
    endianness_fn => endianness_steps;
    get_priority_fn => get_priority_steps;
    homedir_fn => homedir_steps;
    hostname_fn => hostname_steps;
    loadavg_fn => loadavg_steps;
    network_interfaces_fn => network_interfaces_steps;
    platform_fn => platform_steps;
    set_priority_fn => set_priority_steps;
    tmpdir_fn => tmpdir_steps;
    user_info_fn => user_info_steps;
    uptime_fn => uptime_steps;
}

/// Fast path for `os.platform()` and `os.arch()` with no host frame while `process` is cached and
/// the property is still an own data property.
struct ShortProcessProp<const KEY: u64>;

impl<const KEY: u64> HostForm for ShortProcessProp<KEY> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = data.as_array()?;
        let proc = cx.record_item(data, PROCESS as usize)?.as_object()?;
        let key = cx.as_key(cx.record_item(data, KEY as usize)?)?;
        cx.stored_prop(proc.into(), key)
    }
}

/// Zero-load fast path for cached constant-string functions (`type`, `version`, `release`,
/// `machine`, `endianness`), where the closure data IS the JS string itself.
struct ShortSelf;

impl HostForm for ShortSelf {
    #[inline(always)]
    fn answer<'s>(
        _cx: &mut Cx<'s>,
        _this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        (!data.is_undefined()).then_some(data)
    }
}

fn exports_p1(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("arch", 0, arch_fn)
        .attrs(all)
        .constructs()
        .short::<ShortProcessProp<KEY_ARCH>>(0);
    t.method("availableParallelism", 0, available_parallelism)
        .attrs(all)
        .named("");
    t.method("cpus", 0, cpus_fn).attrs(all).constructs();
}

fn exports_endian(t: &mut HostTable) {
    t.file(FILE);
    t.method("endianness", 0, endianness_fn)
        .attrs(PropAttrs::ALL)
        .constructs()
        .short::<ShortSelf>(0);
}

fn exports_p2(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("freemem", 0, freemem).attrs(all).named("");
    t.method("getPriority", 1, get_priority_fn)
        .attrs(all)
        .constructs();
    t.method("homedir", 0, homedir_fn)
        .attrs(all)
        .named("wrappedFn")
        .constructs();
    t.method("hostname", 0, hostname_fn)
        .attrs(all)
        .named("wrappedFn")
        .constructs();
    t.method("loadavg", 0, loadavg_fn).attrs(all).constructs();
    t.method("networkInterfaces", 0, network_interfaces_fn)
        .attrs(all)
        .constructs();
    t.method("platform", 0, platform_fn)
        .attrs(all)
        .constructs()
        .short::<ShortProcessProp<KEY_PLATFORM>>(0);
}

fn exports_release(t: &mut HostTable) {
    t.file(FILE);
    t.method("release", 0, cached_self)
        .attrs(PropAttrs::ALL)
        .named("getOSRelease")
        .short::<ShortSelf>(0);
}

fn exports_p3(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("setPriority", 2, set_priority_fn)
        .attrs(all)
        .constructs();
    t.method("tmpdir", 0, tmpdir_fn).attrs(all).constructs();
    t.method("totalmem", 0, totalmem).attrs(all).named("");
}

fn exports_type(t: &mut HostTable) {
    t.file(FILE);
    t.method("type", 0, cached_self)
        .attrs(PropAttrs::ALL)
        .named("getOSType")
        .short::<ShortSelf>(0);
}

fn exports_p4(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.method("userInfo", 1, user_info_fn)
        .attrs(all)
        .constructs();
    t.method("uptime", 0, uptime_fn)
        .attrs(all)
        .named("wrappedFn")
        .constructs();
}

fn exports_version(t: &mut HostTable) {
    t.file(FILE);
    t.method("version", 0, cached_self)
        .attrs(PropAttrs::ALL)
        .named("getOSVersion")
        .short::<ShortSelf>(0);
}

fn exports_machine(t: &mut HostTable) {
    t.file(FILE);
    t.method("machine", 0, cached_self)
        .attrs(PropAttrs::ALL)
        .named("getMachine")
        .short::<ShortSelf>(0);
}

fn exports_p5(t: &mut HostTable) {
    t.file(FILE);
    let fixed_cfg = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: true,
    };
    let fixed_const = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: false,
    };
    t.item("constants", CONSTANTS as u32).attrs(fixed_const);
    t.text("EOL", if cfg!(windows) { "\r\n" } else { "\n" })
        .attrs(fixed_cfg);
    t.text(
        "devNull",
        if cfg!(windows) {
            "\\\\.\\nul"
        } else {
            "/dev/null"
        },
    )
    .attrs(fixed_cfg);
}

/// Makes the exports of `node:os`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    // node asks for uname once when the module loads.
    let u = match ep9_os::uname() {
        Ok(u) => u,
        Err(e) => return Err(errors::throw_system_error(cx, uv::of(&e).1, "uv_os_uname")),
    };
    let os_type = cx.new_string(&u.sysname)?;
    let os_version = cx.new_string(&u.version)?;
    let os_release = cx.new_string(&u.release)?;
    let os_machine = cx.new_string(&u.machine)?;
    let endian = cx.new_string("LE")?;
    let constants = sys::constants(cx)?;
    let key_platform = cx.key("platform");
    let key_arch = cx.key("arch");

    let items: [Local<'s>; SLOTS] = [
        k.into(),            // KEEP
        Local::undefined(),  // PROCESS
        key_platform.into(), // KEY_PLATFORM
        key_arch.into(),     // KEY_ARCH
        constants.into(),    // CONSTANTS
        Local::undefined(),  // TPL_TIMES
        Local::undefined(),  // TPL_CPU
        Local::undefined(),  // TPL_IPV4
        Local::undefined(),  // TPL_IPV6
        Local::undefined(),  // TPL_USER
    ];
    let data = cx.new_record(&items);

    let exports = cx.new_object();
    cx.define_host_members(exports, exports_p1, data)?;
    cx.define_host_members(exports, exports_endian, endian)?;
    cx.define_host_members(exports, exports_p2, data)?;
    cx.define_host_members(exports, exports_release, os_release)?;
    cx.define_host_members(exports, exports_p3, data)?;
    cx.define_host_members(exports, exports_type, os_type)?;
    cx.define_host_members(exports, exports_p4, data)?;
    cx.define_host_members(exports, exports_version, os_version)?;
    cx.define_host_members(exports, exports_machine, os_machine)?;
    cx.define_host_members(exports, exports_p5, data)?;

    let sym_to_prim = cx.well_known_symbol(WellKnownSymbol::TO_PRIMITIVE);
    for name in TO_PRIMITIVE_NAMES {
        if let Some(func) = cx.get(exports, name)?.as_object() {
            let tp = cx.new_builtin_closure(to_primitive, "", 0, func);
            cx.create_data_property_or_throw(func, sym_to_prim, tp)?;
        }
    }
    Ok(exports.into())
}

/// `f[Symbol.toPrimitive] = () => f()`.
fn to_primitive<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = cx.closure_data(args.callee());
    cx.call(f, Local::undefined(), &[])
}

fn data_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    cx.closure_data(args.callee())
        .as_array()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: os function has no record"))
}

fn set_slot<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    slot: u64,
    v: Local<'s>,
) -> JsResult<()> {
    if !cx.set_dense_item(data, slot, v) {
        cx.create_data_property_index_or_throw(data, slot, v)?;
    }
    Ok(())
}

fn keep_of<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s, JsObject>> {
    cx.dense_element(data, KEEP)
        .and_then(|v| v.as_object())
        .ok_or_else(|| cx.throw_type_error("ep9_rt: os record has no keep table"))
}

/// Returns `node:process`, caching it in `data[PROCESS]` on first access.
fn process_of<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s, JsObject>> {
    if let Some(p) = cx
        .record_item(data, PROCESS as usize)
        .and_then(|v| v.as_object())
    {
        return Ok(p);
    }
    let k = keep_of(cx, data)?;
    let p = get(cx, k, "node:process")?;
    let p = cx.to_object(p)?;
    set_slot(cx, data, PROCESS, p.into())?;
    Ok(p)
}

/// Returns `process.env`.
fn env_of<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    let p = process_of(cx, data)?;
    cx.get(p, "env")
}

fn cached_self<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.closure_data(args.callee()))
}

fn endianness_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    Ok(cx.closure_data(args.callee()))
}

fn proc_prop_steps<'s>(
    cx: &mut Cx<'s>,
    args: Args<'s>,
    key_slot: usize,
    name: &str,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let p = process_of(cx, data)?;
    if let Some(k) = cx.record_item(data, key_slot).and_then(|v| cx.as_key(v))
        && let Some(v) = cx.stored_prop(p.into(), k)
    {
        return Ok(v);
    }
    cx.get(p, name)
}

fn arch_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    proc_prop_steps(cx, args, KEY_ARCH as usize, "arch")
}

fn platform_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    proc_prop_steps(cx, args, KEY_PLATFORM as usize, "platform")
}

fn available_parallelism<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    Ok(Local::number(n as f64))
}

fn freemem<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(ep9_os::memory().free as f64))
}

fn totalmem<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(ep9_os::memory().total as f64))
}

#[inline(never)]
fn hostname_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    match ep9_os::hostname() {
        Ok(s) => Ok(cx.new_string(&s)?.into()),
        Err(e) => Err(errors::throw_system_error(
            cx,
            uv::of(&e).1,
            "uv_os_gethostname",
        )),
    }
}

#[inline(never)]
fn uptime_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    match ep9_os::uptime() {
        Ok(s) => Ok(Local::number(s)),
        Err(e) => Err(errors::throw_system_error(cx, uv::of(&e).1, "uv_uptime")),
    }
}

#[inline(never)]
fn loadavg_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    let avg = ep9_os::load_average();
    let arr = cx.new_array();
    for (i, n) in (0u64..).zip(avg) {
        push_idx(cx, arr, i, Local::number(n))?;
    }
    Ok(arr.into())
}

/// `os.homedir()` (lib/os.js + libuv `uv_os_homedir`).
#[inline(never)]
fn homedir_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let env = env_of(cx, data)?;
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let dir = cx.get_v(env, var)?;
    if !dir.is_undefined() {
        if cfg!(windows) {
            let short = match dir.as_string() {
                Some(s) => cx.string_len(s) < 3,
                None => cx
                    .get_v(dir, "length")?
                    .as_number()
                    .is_some_and(|n| n < 3.0),
            };
            if short {
                return Err(errors::throw_system_error(cx, -4058, "uv_os_homedir"));
            }
        }
        return Ok(dir);
    }
    match ep9_os::user() {
        Ok(u) => Ok(cx.new_string(&String::from_utf8_lossy(&u.home))?.into()),
        Err(e) => Err(errors::throw_system_error(
            cx,
            uv::of(&e).1,
            "uv_os_homedir",
        )),
    }
}

/// Strips one trailing separator from `s` by UTF-16 code unit (preserving lone surrogates).
fn trim_trailing_sep<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    sep: u8,
    keep_drive: bool,
) -> JsResult<Local<'s>> {
    let len = cx.string_len(s);
    if len <= 1 {
        return Ok(s.into());
    }
    let flat = cx.flatten(s)?;
    let strip = match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            bytes.last() == Some(&sep)
                && (!keep_drive || bytes.get(len.saturating_sub(2)) != Some(&b':'))
        }
        JsStr::Utf16(units) => {
            units.last() == Some(&u16::from(sep))
                && (!keep_drive || units.get(len.saturating_sub(2)) != Some(&u16::from(b':')))
        }
    };
    if strip {
        Ok(cx.substring(s, 0, len - 1)?.into())
    } else {
        Ok(s.into())
    }
}

/// `os.tmpdir()` (lib/os.js).
#[inline(never)]
fn tmpdir_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let env = env_of(cx, data)?;
    if cfg!(windows) {
        let mut path = cx.get_v(env, "TEMP")?;
        if !cx.to_boolean(path) {
            path = cx.get_v(env, "TMP")?;
        }
        let s = if cx.to_boolean(path) {
            cx.to_string(path)?
        } else {
            let mut root = cx.get_v(env, "SystemRoot")?;
            if !cx.to_boolean(root) {
                root = cx.get_v(env, "windir")?;
            }
            let root_s = cx.to_string(root)?;
            let tail = cx.new_string("\\temp")?;
            cx.concat_all(&[root_s, tail])?
        };
        return trim_trailing_sep(cx, s, b'\\', true);
    }
    let mut found: Option<Local<'s>> = None;
    for name in ["TMPDIR", "TMP", "TEMP"] {
        let v = cx.get_v(env, name)?;
        if !v.is_undefined_or_null() && !v.as_string().is_some_and(|s| cx.string_len(s) == 0) {
            found = Some(v);
            break;
        }
    }
    let Some(dir) = found else {
        return Ok(cx.new_string("/tmp")?.into());
    };
    let s = cx.to_string(dir)?;
    trim_trailing_sep(cx, s, b'/', false)
}

/// Formats a 6-byte MAC address as `aa:bb:cc:dd:ee:ff` with zero heap allocation.
fn format_mac(mac: [u8; 6]) -> [u8; 17] {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let hex = |n: u8| -> u8 { HEX.get(usize::from(n & 0xf)).copied().unwrap_or(b'0') };
    [
        hex(mac[0] >> 4),
        hex(mac[0]),
        b':',
        hex(mac[1] >> 4),
        hex(mac[1]),
        b':',
        hex(mac[2] >> 4),
        hex(mac[2]),
        b':',
        hex(mac[3] >> 4),
        hex(mac[3]),
        b':',
        hex(mac[4] >> 4),
        hex(mac[4]),
        b':',
        hex(mac[5] >> 4),
        hex(mac[5]),
    ]
}

/// `os.cpus()` (lib/os.js).
#[inline(never)]
fn cpus_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let all = ep9_os::cpus().unwrap_or_default();
    let times_names = ["user", "nice", "sys", "idle", "irq"];
    let cpu_names = ["model", "speed", "times"];
    let times_tpl = template_of(cx, data, TPL_TIMES, &times_names)?;
    let cpu_tpl = template_of(cx, data, TPL_CPU, &cpu_names)?;

    let result = cx.new_array();
    for (i, c) in (0u64..).zip(&all) {
        let model = cx.new_string(&c.model)?;
        let times = object_from_template(
            cx,
            times_tpl,
            &times_names,
            &[
                Local::number(c.user),
                Local::number(c.nice),
                Local::number(c.sys),
                Local::number(c.idle),
                Local::number(c.irq),
            ],
        )?;
        let entry = object_from_template(
            cx,
            cpu_tpl,
            &cpu_names,
            &[model.into(), Local::number(c.speed_mhz), times.into()],
        )?;
        push_idx(cx, result, i, entry.into())?;
    }
    Ok(result.into())
}

/// `os.networkInterfaces()` (lib/os.js).
#[inline(never)]
fn network_interfaces_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let all = match ep9_os::interfaces() {
        Ok(all) => all,
        Err(e) => {
            return Err(errors::throw_system_error(
                cx,
                uv::of(&e).1,
                "uv_interface_addresses",
            ));
        }
    };
    let ipv4_names = ["address", "netmask", "family", "mac", "internal", "cidr"];
    let ipv6_names = [
        "address", "netmask", "family", "mac", "internal", "cidr", "scopeid",
    ];
    let ipv4_tpl = template_of(cx, data, TPL_IPV4, &ipv4_names)?;
    let ipv6_tpl = template_of(cx, data, TPL_IPV6, &ipv6_names)?;

    let result = cx.new_object();
    for iface in &all {
        let addr_str = iface.address.to_string();
        let mask_str = iface.netmask.to_string();
        let is_v6 = matches!(iface.address, IpAddr::V6(_));
        let mac_buf = format_mac(iface.mac);
        let mac_str = core::str::from_utf8(&mac_buf).unwrap_or("00:00:00:00:00:00");
        let cidr_val: Local<'s> = match sys::get_cidr(&addr_str, &mask_str, is_v6) {
            Some(c) => cx.new_string(&c)?.into(),
            None => Local::null(),
        };
        let address = cx.new_string(&addr_str)?;
        let netmask = cx.new_string(&mask_str)?;
        let family = cx.new_string(if is_v6 { "IPv6" } else { "IPv4" })?;
        let mac = cx.new_string(mac_str)?;
        let internal = Local::boolean(iface.internal);

        let entry = match iface.scope {
            Some(scope) => object_from_template(
                cx,
                ipv6_tpl,
                &ipv6_names,
                &[
                    address.into(),
                    netmask.into(),
                    family.into(),
                    mac.into(),
                    internal,
                    cidr_val,
                    Local::number(f64::from(scope)),
                ],
            )?,
            None => object_from_template(
                cx,
                ipv4_tpl,
                &ipv4_names,
                &[
                    address.into(),
                    netmask.into(),
                    family.into(),
                    mac.into(),
                    internal,
                    cidr_val,
                ],
            )?,
        };

        let name_key = cx.new_string(&iface.name)?;
        let prop_key = cx.to_property_key(name_key)?;
        if cx.has_own_property(result, prop_key)?
            && let Some(arr) = cx.get(result, prop_key)?.as_array()
        {
            let len = cx.array_length(arr).unwrap_or(0);
            push_idx(cx, arr, len, entry.into())?;
        } else {
            let arr = cx.new_array();
            push_idx(cx, arr, 0, entry.into())?;
            cx.create_data_property_or_throw(result, prop_key, arr)?;
        }
    }
    Ok(result.into())
}

/// `os.setPriority([pid, ]priority)` (lib/os.js).
#[inline(never)]
fn set_priority_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (pid_arg, prio_arg) = if args.get(1).is_undefined() {
        (Local::int32(0), args.get(0))
    } else {
        (args.get(0), args.get(1))
    };
    let pid = validate::integer(cx, pid_arg, "pid".into(), validate::INT32)? as i32;
    let priority = validate::integer(cx, prio_arg, "priority".into(), (-20.0, 19.0))? as i32;
    if let Err(e) = ep9_os::set_priority(pid, priority) {
        return Err(errors::throw_system_error(
            cx,
            uv::of(&e).1,
            "uv_os_setpriority",
        ));
    }
    Ok(Local::undefined())
}

/// `os.getPriority([pid])` (lib/os.js).
#[inline(never)]
fn get_priority_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let pid_arg = args.get(0);
    let pid = if pid_arg.is_undefined() {
        0
    } else {
        validate::integer(cx, pid_arg, "pid".into(), validate::INT32)? as i32
    };
    match ep9_os::priority(pid) {
        Ok(p) => Ok(Local::int32(p)),
        Err(e) => Err(errors::throw_system_error(
            cx,
            uv::of(&e).1,
            "uv_os_getpriority",
        )),
    }
}

/// `os.userInfo([options])` (lib/os.js).
#[inline(never)]
fn user_info_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let opts = args.get(0);
    let encoding_val = if opts.is_object() && !opts.is_callable() {
        cx.get_v(opts, "encoding")?
    } else {
        Local::undefined()
    };

    enum Mode {
        Utf8,
        Buffer,
        Encoded(buffer::Enc),
    }

    let mode = match encoding_val.as_string() {
        None => Mode::Utf8,
        Some(s) => {
            let enc = cx.to_rust_string(s)?;
            if enc == "utf8" || enc == "utf-8" {
                Mode::Utf8
            } else if enc.eq_ignore_ascii_case("buffer") {
                Mode::Buffer
            } else {
                let parsed = buffer::name_enc(cx, encoding_val)?.unwrap_or(buffer::Enc::Utf8);
                Mode::Encoded(parsed)
            }
        }
    };

    let u = match ep9_os::user() {
        Ok(u) => u,
        Err(e) => {
            return Err(errors::throw_system_error(
                cx,
                uv::of(&e).1,
                "uv_os_get_passwd",
            ));
        }
    };
    let k = keep_of(cx, data)?;
    let field = |cx: &mut Cx<'s>, bytes: &[u8]| -> JsResult<Local<'s>> {
        match mode {
            Mode::Utf8 => Ok(cx.new_string(&String::from_utf8_lossy(bytes))?.into()),
            Mode::Buffer => buffer::new_buffer(cx, k, bytes),
            Mode::Encoded(enc) => buffer::bytes_text(cx, bytes.to_vec(), enc),
        }
    };
    let username = field(cx, &u.name)?;
    let homedir = field(cx, &u.home)?;
    let shell = match u.shell.as_deref() {
        Some(b) => field(cx, b)?,
        None => Local::null(),
    };

    let user_names = ["uid", "gid", "username", "homedir", "shell"];
    let user_vals = [
        Local::number(u.uid as f64),
        Local::number(u.gid as f64),
        username,
        homedir,
        shell,
    ];
    let user_tpl = template_of(cx, data, TPL_USER, &user_names)?;
    let out = object_from_template_below(cx, Local::null(), user_tpl, &user_names, &user_vals)?;
    Ok(out.into())
}
