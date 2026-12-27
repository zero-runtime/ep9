//! The host functions of `process` and `node:os` that ask the system (node: `node_os.cc`,
//! `node_process_methods.cc`, `node_credentials.cc`), on `ep9_os`. A function that can fail gives the
//! `errno` of node, a negative number; `lib/process.js` and `lib/os.js` make the error of it.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::io::Result as IoResult;
use std::net::IpAddr;
use std::path::PathBuf;

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::process::chunk_bytes;
use super::{buffer, k_of, shared, uv};

/// The host functions of `lib/os.js`.
pub(super) const OS: [(&str, u32, HostFn); 12] = [
    ("load", 1, super::host_load),
    ("uname", 0, uname),
    ("hostname", 0, hostname),
    ("uptime", 0, uptime),
    ("loadavg", 0, loadavg),
    ("memory", 0, memory),
    ("cpus", 0, cpus),
    ("parallelism", 0, parallelism),
    ("interfaces", 0, interfaces),
    ("user", 1, user),
    ("getPriority", 1, get_priority),
    ("setPriority", 2, set_priority),
];

/// The host functions of `lib/process_more.js`.
pub(super) const PROCESS: [(&str, u32, HostFn); 12] = [
    ("usage", 0, usage),
    ("threadTime", 0, thread_time),
    ("rss", 0, rss),
    ("heap", 0, heap),
    ("memory", 0, memory),
    ("groups", 0, groups),
    ("setId", 2, set_id),
    ("setGroups", 1, set_groups),
    ("initGroups", 2, init_groups),
    ("reportFacts", 0, report_facts),
    ("rawDebug", 1, raw_debug),
    ("writeFile", 2, super::stdio::write_file),
];

/// An argument list for [`list`].
enum Item<'a> {
    Text(&'a str),
    Number(f64),
    Flag(bool),
    Undefined,
}

/// A new array of the items.
fn list<'s>(cx: &mut Cx<'s>, items: &[Item<'_>]) -> JsResult<Local<'s>> {
    let a = cx.new_array();
    for (i, item) in (0u64..).zip(items) {
        let v: Local<'s> = match item {
            Item::Text(s) => cx.new_string(s)?.into(),
            Item::Number(n) => Local::number(*n),
            Item::Flag(b) => Local::boolean(*b),
            Item::Undefined => Local::undefined(),
        };
        cx.create_data_property_index_or_throw(a, i, v)?;
    }
    Ok(a.into())
}

/// The value, or node's `errno`.
fn or_errno<'s, T>(
    r: IoResult<T>,
    f: impl FnOnce(T) -> JsResult<Local<'s>>,
) -> JsResult<Local<'s>> {
    match r {
        Ok(v) => f(v),
        Err(e) => Ok(Local::int32(uv::of(&e).1)),
    }
}

/// `n.uname()`: `[sysname, version, release, machine]`.
fn uname<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    or_errno(ep9_os::uname(), |u| {
        let all = [&u.sysname, &u.version, &u.release, &u.machine];
        list(cx, &all.map(|s| Item::Text(s)))
    })
}

fn hostname<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    or_errno(ep9_os::hostname(), |s| Ok(cx.new_string(&s)?.into()))
}

fn uptime<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    or_errno(ep9_os::uptime(), |s| Ok(Local::number(s)))
}

fn loadavg<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    list(cx, &ep9_os::load_average().map(Item::Number))
}

/// `n.memory()`: `[total, free, available, constrained]` in bytes.
pub(super) fn memory<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let m = ep9_os::memory();
    let all = [m.total, m.free, m.available, m.constrained];
    list(cx, &all.map(|n| Item::Number(n as f64)))
}

/// `n.cpus()`: 7 values per CPU: the model, the speed, the times user, nice, sys, idle, irq.
fn cpus<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // (an error gives an empty list, as in node)
    let all = ep9_os::cpus().unwrap_or_default();
    let mut items: Vec<Item<'_>> = Vec::new();
    for c in &all {
        items.push(Item::Text(&c.model));
        items.extend([c.speed_mhz, c.user, c.nice, c.sys, c.idle, c.irq].map(Item::Number));
    }
    list(cx, &items)
}

fn parallelism<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    Ok(Local::number(n as f64))
}

/// `n.interfaces()`: 7 values per address: the name, the address, the mask, the family, the hardware
/// address, internal, the scope (-1 for IPv4).
fn interfaces<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    or_errno(ep9_os::interfaces(), |all| {
        let texts = all.iter().map(|i| {
            let mac = i.mac.map(|b| format!("{b:02x}")).join(":");
            (i.address.to_string(), i.netmask.to_string(), mac)
        });
        let texts = texts.collect::<Vec<(String, String, String)>>();
        let mut items: Vec<Item<'_>> = Vec::new();
        for (i, (address, mask, mac)) in all.iter().zip(&texts) {
            items.extend([&i.name, address, mask].map(|s| Item::Text(s)));
            items.push(Item::Text(match i.address {
                IpAddr::V4(_) => "IPv4",
                IpAddr::V6(_) => "IPv6",
            }));
            items.push(Item::Text(mac));
            items.push(Item::Flag(i.internal));
            items.push(Item::Number(i.scope.map_or(-1.0, f64::from)));
        }
        list(cx, &items)
    })
}

/// `n.user(buffers)`: `[uid, gid, name, home, shell]`; the texts as Buffers if `buffers`.
fn user<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let as_buffer = cx.to_boolean(args.get(0));
    or_errno(ep9_os::user(), |u| {
        let a = cx.new_array();
        let shell = u.shell.as_deref();
        for (i, n) in [(0, u.uid), (1, u.gid)] {
            cx.create_data_property_index_or_throw(a, i, Local::number(n as f64))?;
        }
        for (i, text) in [(2, Some(&*u.name)), (3, Some(&*u.home)), (4, shell)] {
            let v = match text {
                None => Local::null(),
                Some(b) if as_buffer => buffer::new_buffer(cx, k, b)?,
                Some(b) => cx.new_string(&String::from_utf8_lossy(b))?.into(),
            };
            cx.create_data_property_index_or_throw(a, i, v)?;
        }
        Ok(a.into())
    })
}

/// `n.getPriority(pid)`: `[priority]`, or the errno.
fn get_priority<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    or_errno(ep9_os::priority(uv::int(args.get(0))), |p| {
        list(cx, &[Item::Number(f64::from(p))])
    })
}

/// `n.setPriority(pid, priority)`: 0, or the errno.
fn set_priority<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = ep9_os::set_priority(uv::int(args.get(0)), uv::int(args.get(1)));
    or_errno(r, |()| Ok(Local::int32(0)))
}

pub(super) fn ppid<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(ep9_os::parent_pid() as f64))
}

/// `n.setTimeZone(name)`: `process.env.TZ` has a new value, or none (undefined).
pub(super) fn set_time_zone<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if shared(cx)?.workers.is_worker() {
        // node: `process.env` of a worker is a copy, and the zone belongs to the process.
        return Ok(Local::undefined());
    }
    let zone = match args.get(0).as_string() {
        Some(s) => Some(cx.to_rust_string(s)?),
        None => None,
    };
    ep9_platform::time::set_time_zone(zone.as_deref());
    cx.local_tz_changed();
    Ok(Local::undefined())
}

/// `n.chdir(dir)`: 0, or the errno.
pub(super) fn chdir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let dir = cx.to_rust_string(args.get(0))?;
    let dir = match dir.is_empty() {
        true => PathBuf::new(),
        false => rt.proc.cwd.join(dir),
    };
    let moved = ep9_os::set_current_dir(&dir).and_then(|()| std::env::current_dir());
    or_errno(moved, |now| {
        rt.proc.cwd.set(now);
        Ok(Local::int32(0))
    })
}

/// `n.umask(mask)`: sets it (undefined: only reads it) and gives the old one.
pub(super) fn umask<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mask = args.get(0).as_number().map(|n| n as u32);
    Ok(Local::number(f64::from(ep9_os::umask(mask))))
}

/// `n.usage()`: the 16 values of `process.resourceUsage()` in its order.
fn usage<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    or_errno(ep9_os::usage(), |u| {
        let all = [
            u.user_us,
            u.system_us,
            u.max_rss_kib,
            u.shared_memory,
            u.unshared_data,
            u.unshared_stack,
            u.minor_faults,
            u.major_faults,
            u.swaps,
            u.fs_reads,
            u.fs_writes,
            u.ipc_sent,
            u.ipc_received,
            u.signals,
            u.voluntary_switches,
            u.involuntary_switches,
        ];
        list(cx, &all.map(|n| Item::Number(n as f64)))
    })
}

/// `n.threadTime()`: `[user, system]` in microseconds.
fn thread_time<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    or_errno(ep9_os::thread_time(), |(u, s)| {
        list(cx, &[u, s].map(|n| Item::Number(n as f64)))
    })
}

fn rss<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    or_errno(ep9_os::resident_memory(), |n| Ok(Local::number(n as f64)))
}

/// `n.heap()`: `[committed, external]` in bytes.
fn heap<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (committed, external) = cx.heap_bytes();
    list(cx, &[committed, external].map(|n| Item::Number(n as f64)))
}

/// `n.ids()`: `[uid, euid, gid, egid]`; undefined on Windows.
pub(super) fn ids<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    #[cfg(unix)]
    {
        use ep9_os::ids::{effective_gid, effective_uid, gid, uid};
        let all = [uid(), effective_uid(), gid(), effective_gid()];
        list(cx, &all.map(|n| Item::Number(f64::from(n))))
    }
    #[cfg(not(unix))]
    {
        let _ = cx;
        Ok(Local::undefined())
    }
}

/// `n.groups()`: the numbers, or the errno.
fn groups<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    #[cfg(unix)]
    return or_errno(ep9_os::ids::groups(), |g| {
        let g = g.iter().map(|n| Item::Number(f64::from(*n)));
        let g = g.collect::<Vec<Item<'_>>>();
        list(cx, &g)
    });
    #[cfg(not(unix))]
    list(cx, &[])
}

#[cfg(unix)]
fn id_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<ep9_os::ids::Id> {
    Ok(match v.as_string() {
        Some(s) => ep9_os::ids::Id::Name(cx.to_rust_string(s)?),
        None => ep9_os::ids::Id::Number(v.as_number().unwrap_or(0.0) as u32),
    })
}

/// `n.setId(which, id)` (0 to 3: uid, euid, gid, egid): 0, 1 (no such user or group), or the errno.
fn set_id<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    #[cfg(unix)]
    {
        use ep9_os::ids;
        let id = id_of(cx, args.get(1))?;
        let r = match uv::int(args.get(0)) {
            0 => ids::set_uid(&id),
            1 => ids::set_effective_uid(&id),
            2 => ids::set_gid(&id),
            _ => ids::set_effective_gid(&id),
        };
        or_errno(r, |found| Ok(Local::int32(i32::from(!found))))
    }
    #[cfg(not(unix))]
    {
        let _ = (cx, args);
        Ok(Local::int32(1))
    }
}

/// `n.setGroups(ids)`: 0, 1 + the place of a group that is not there, or the errno.
fn set_groups<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    #[cfg(unix)]
    if let Some(a) = args.get(0).as_object() {
        let len = cx.get(a, "length")?.as_number().unwrap_or(0.0) as u64;
        let mut all: Vec<ep9_os::ids::Id> = Vec::new();
        for i in 0..len {
            let v = cx.get_index(a, i)?;
            all.push(id_of(cx, v)?);
        }
        return Ok(match ep9_os::ids::set_groups(&all) {
            Ok(()) => Local::int32(0),
            Err(Ok(i)) => Local::number(i as f64 + 1.0),
            Err(Err(e)) => Local::int32(uv::of(&e).1),
        });
    }
    let _ = (cx, args);
    Ok(Local::int32(0))
}

/// `n.initGroups(user, group)`: 0, 1 (no such user), 2 (no such group), or the errno.
fn init_groups<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    #[cfg(unix)]
    {
        let (user, group) = (id_of(cx, args.get(0))?, id_of(cx, args.get(1))?);
        Ok(Local::int32(
            match ep9_os::ids::init_groups(&user, &group) {
                Ok(()) => 0,
                Err(Ok(no_user)) => 2 - i32::from(no_user),
                Err(Err(e)) => uv::of(&e).1,
            },
        ))
    }
    #[cfg(not(unix))]
    {
        let _ = (cx, args);
        Ok(Local::int32(1))
    }
}

/// `n.reportFacts()`: what only a report shows: `[glibc version, the loaded libraries, the limits (3
/// values each: the name, the soft and the hard limit; undefined: no limit)]`.
fn report_facts<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let glibc: Local<'s> = match ep9_os::glibc_version() {
        Some(v) => cx.new_string(&v)?.into(),
        None => Local::undefined(),
    };
    let objects = ep9_os::shared_objects();
    let objects = objects.iter().map(|s| Item::Text(s));
    let objects = objects.collect::<Vec<Item<'_>>>();
    let objects = list(cx, &objects)?;
    let value = |v: Option<u64>| v.map_or(Item::Undefined, |n| Item::Number(n as f64));
    let mut limits: Vec<Item<'_>> = Vec::new();
    for (name, soft, hard) in ep9_os::limits() {
        limits.extend([Item::Text(name), value(soft), value(hard)]);
    }
    let limits = list(cx, &limits)?;
    let all = cx.new_array();
    for (i, v) in (0u64..).zip([glibc, objects, limits]) {
        cx.create_data_property_index_or_throw(all, i, v)?;
    }
    Ok(all.into())
}

/// `n.rawDebug(text)`: to stderr, never through a stream.
pub(super) fn raw_debug<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut bytes = chunk_bytes(cx, args.get(0))?;
    bytes.push(b'\n');
    shared(cx)?.out.print_err(&bytes);
    Ok(Local::undefined())
}

/// `os.constants`: `errno`, `signals`, `priority`, `dlopen` and `UV_UDP_REUSEADDR`.
pub(super) fn constants<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    const PRIORITY: &str = "PRIORITY_LOW 19 PRIORITY_BELOW_NORMAL 10 PRIORITY_NORMAL 0 \
        PRIORITY_ABOVE_NORMAL -7 PRIORITY_HIGH -14 PRIORITY_HIGHEST -20";
    let o = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(o, "UV_UDP_REUSEADDR", Local::int32(4))?;
    let dlopen = uv::numbers(cx, uv::DLOPEN)?;
    cx.create_data_property_or_throw(o, "dlopen", dlopen)?;
    let errno = uv::numbers(cx, uv::ERRNO)?;
    cx.create_data_property_or_throw(o, "errno", errno)?;
    let signals = super::signals::table(cx)?;
    cx.create_data_property_or_throw(o, "signals", signals)?;
    let priority = uv::numbers(cx, PRIORITY)?;
    cx.create_data_property_or_throw(o, "priority", priority)?;
    Ok(o)
}
