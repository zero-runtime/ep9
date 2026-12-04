//! `node:os` (lane L5 design section 8, stage 3: Rust): `EOL`, `platform()`, `arch()`,
//! `type()`, `homedir()`, `tmpdir()`, `cpus()`, `endianness()`, `availableParallelism()`.
//! `cpus()` gives one entry per CPU with no model, speed or times (only its length is node's).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::object_of;
use super::process::{arch, platform};

pub(crate) fn make<'s>(cx: &mut Cx<'s>, _k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    let table: [(&str, u32, HostFn); 8] = [
        ("platform", 0, os_platform),
        ("arch", 0, os_arch),
        ("type", 0, os_type),
        ("homedir", 0, homedir),
        ("tmpdir", 0, tmpdir),
        ("cpus", 0, cpus),
        ("endianness", 0, endianness),
        ("availableParallelism", 0, available_parallelism),
    ];
    let o = object_of(cx, &table, Local::undefined())?;
    let eol = cx.new_string(if cfg!(windows) { "\r\n" } else { "\n" })?;
    cx.create_data_property_or_throw(o, "EOL", eol)?;
    Ok(o)
}

fn text<'s>(cx: &mut Cx<'s>, s: &str) -> JsResult<Local<'s>> {
    Ok(cx.new_string(s)?.into())
}

fn os_platform<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    text(cx, platform())
}

fn os_arch<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    text(cx, arch())
}

/// node's `os.type()`: the kernel name.
fn os_type<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = match std::env::consts::OS {
        "macos" => "Darwin",
        "linux" => "Linux",
        "windows" => "Windows_NT",
        "freebsd" => "FreeBSD",
        other => other,
    };
    text(cx, t)
}

/// `os.homedir()`: `HOME` (`USERPROFILE` on Windows), as node reads it first.
fn homedir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let h = std::env::var(var).unwrap_or_default();
    text(cx, &h)
}

/// `os.tmpdir()` (node's posix rule): `TMPDIR`, `TMP` or `TEMP`, else `/tmp`; one trailing
/// `/` is dropped (not from `/` itself).
fn tmpdir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "/tmp".to_string());
    let d = if d.len() > 1 && d.ends_with('/') {
        d.get(..d.len() - 1).unwrap_or_default().to_string()
    } else {
        d
    };
    text(cx, &d)
}

fn cpu_count() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

/// `os.cpus()`: one `{ model, speed, times }` per CPU.
fn cpus<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let a = cx.new_array();
    for i in 0..cpu_count() {
        let c = cx.new_object();
        let m = cx.new_string("")?;
        cx.create_data_property_or_throw(c, "model", m)?;
        cx.create_data_property_or_throw(c, "speed", Local::int32(0))?;
        let times = cx.new_object();
        for key in ["user", "nice", "sys", "idle", "irq"] {
            cx.create_data_property_or_throw(times, key, Local::int32(0))?;
        }
        cx.create_data_property_or_throw(c, "times", times)?;
        cx.create_data_property_index_or_throw(a, i as u64, c)?;
    }
    Ok(a.into())
}

fn endianness<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    text(
        cx,
        if cfg!(target_endian = "big") {
            "BE"
        } else {
            "LE"
        },
    )
}

fn available_parallelism<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::number(cpu_count() as f64))
}
