//! Shared OS helpers for `node:process` and `node:os` (node: `node_os.cc`,
//! `node_process_methods.cc`, `node_credentials.cc`), on `ep9_os`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::path::PathBuf;

use ep9_vm::{Cx, HostTable, JsObject, JsResult, Local, PropAttrs};

use super::{shared, uv};

/// Updates the process time zone when `process.env.TZ` is set or deleted.
pub(super) fn set_time_zone(cx: &mut Cx<'_>, zone: Option<&str>) -> JsResult<()> {
    if shared(cx)?.workers.is_worker() {
        // node: `process.env` of a worker is a copy, and the zone belongs to the process.
        return Ok(());
    }
    ep9_platform::time::set_time_zone(zone);
    cx.local_tz_changed();
    Ok(())
}

/// Changes the current working directory; returns 0 on success or a negative libuv errno.
pub(super) fn chdir(cx: &mut Cx<'_>, dir: &str) -> JsResult<i32> {
    let rt = shared(cx)?;
    let target = if dir.is_empty() {
        PathBuf::new()
    } else {
        rt.proc.cwd.join(dir)
    };
    match ep9_os::set_current_dir(&target).and_then(|()| std::env::current_dir()) {
        Ok(now) => {
            rt.proc.cwd.set(now);
            Ok(0)
        }
        Err(e) => Ok(uv::of(&e).1),
    }
}

/// Writes `text` followed by `\n` directly to stderr, bypassing any stream. On Windows each `\n` is `\r\n`: node writes
/// this text with `fwrite`, and the stderr of the C library is in text mode there.
pub(super) fn raw_debug_line(cx: &mut Cx<'_>, text: &str) -> JsResult<()> {
    let mut line = String::with_capacity(text.len() + 2);
    line.push_str(text);
    line.push('\n');
    if cfg!(windows) {
        line = line.replace('\n', "\r\n");
    }
    shared(cx)?.out.print_err(line.as_bytes());
    Ok(())
}

const PRIORITY: &str = "PRIORITY_LOW 19 PRIORITY_BELOW_NORMAL 10 PRIORITY_NORMAL 0 \
    PRIORITY_ABOVE_NORMAL -7 PRIORITY_HIGH -14 PRIORITY_HIGHEST -20";

const FIXED_ENUM: PropAttrs = PropAttrs {
    writable: false,
    enumerable: true,
    configurable: false,
};

fn add_numbers(t: &mut HostTable, table: &'static str) {
    let mut words = table.split_ascii_whitespace();
    while let (Some(name), Some(n)) = (words.next(), words.next()) {
        t.number(name, f64::from(n.parse::<i32>().unwrap_or(0)))
            .attrs(FIXED_ENUM);
    }
}

/// The names of `dlopen`, `errno` and `priority` in `os.constants`.
pub(super) fn number_names() -> [impl Iterator<Item = &'static str>; 3] {
    [uv::DLOPEN, uv::ERRNO, PRIORITY].map(|t| t.split_ascii_whitespace().step_by(2))
}

fn dlopen_table(t: &mut HostTable) {
    add_numbers(t, uv::DLOPEN);
}

fn errno_table(t: &mut HostTable) {
    add_numbers(t, uv::ERRNO);
}

fn priority_table(t: &mut HostTable) {
    add_numbers(t, PRIORITY);
}

fn constants_table(t: &mut HostTable) {
    t.number("UV_UDP_REUSEADDR", 4.0).attrs(FIXED_ENUM);
    t.item("dlopen", 0).attrs(PropAttrs::ALL);
    t.item("errno", 1).attrs(PropAttrs::ALL);
    t.item("signals", 2).attrs(PropAttrs::ALL);
    t.item("priority", 3).attrs(PropAttrs::ALL);
}

fn numbers_obj<'s>(cx: &mut Cx<'s>, table: fn(&mut HostTable)) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object_with_proto(Local::null());
    cx.define_host_members(o, table, Local::undefined())?;
    Ok(o)
}

/// `os.constants`: `errno`, `signals` (frozen), `priority`, `dlopen` and `UV_UDP_REUSEADDR`.
#[inline(never)]
pub(super) fn constants<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let dlopen = numbers_obj(cx, dlopen_table)?;
    let errno = numbers_obj(cx, errno_table)?;
    let signals = super::signals::frozen_table(cx)?;
    let priority = numbers_obj(cx, priority_table)?;
    let items = cx.new_record(&[dlopen.into(), errno.into(), signals.into(), priority.into()]);
    let o = cx.new_object_with_proto(Local::null());
    cx.define_host_members(o, constants_table, items)?;
    Ok(o)
}

/// Node's `getCIDR(address, netmask, family)` (`lib/internal/util.js`): `address/ones`, or `None`
/// for a mask with a `1` bit after a `0` bit.
pub(super) fn get_cidr(address: &str, netmask: &str, is_ipv6: bool) -> Option<String> {
    let (sep, radix, group_len): (char, u32, u32) =
        if is_ipv6 { (':', 16, 16) } else { ('.', 10, 8) };
    let mut ones: u32 = 0;
    let mut has_zeros = false;
    for part in netmask.split(sep) {
        if part.is_empty() {
            continue;
        }
        if has_zeros {
            if part != "0" {
                return None;
            }
            continue;
        }
        let binary = u32::from_str_radix(part, radix).ok()?;
        let binary_ones = binary.count_ones();
        ones += binary_ones;
        if binary_ones != group_len {
            // Equivalent to `binary.toString(2).includes('01')`.
            if binary != 0 {
                let shifted = binary >> binary.trailing_zeros();
                if shifted & (shifted + 1) != 0 {
                    return None;
                }
            }
            has_zeros = true;
        }
    }
    Some(format!("{address}/{ones}"))
}

#[cfg(test)]
mod tests {
    use super::get_cidr;

    #[test]
    fn cidr_masks() {
        assert_eq!(
            get_cidr("127.0.0.1", "255.0.0.0", false).as_deref(),
            Some("127.0.0.1/8")
        );
        assert_eq!(
            get_cidr("192.168.1.5", "255.255.255.0", false).as_deref(),
            Some("192.168.1.5/24")
        );
        assert_eq!(
            get_cidr("10.0.0.1", "255.255.128.0", false).as_deref(),
            Some("10.0.0.1/17")
        );
        assert_eq!(get_cidr("10.0.0.1", "255.0.255.0", false), None);
        assert_eq!(get_cidr("10.0.0.1", "255.129.0.0", false), None);
        assert_eq!(
            get_cidr("::1", "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", true).as_deref(),
            Some("::1/128")
        );
        assert_eq!(
            get_cidr("fe80::1", "ffff:ffff:ffff:ffff::", true).as_deref(),
            Some("fe80::1/64")
        );
    }
}
