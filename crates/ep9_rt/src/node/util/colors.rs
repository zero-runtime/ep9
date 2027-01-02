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
// Ported for ep9 from Node.js lib/internal/tty.js (getColorDepth, hasColors) and
// lib/internal/util/colors.js (shouldColorize), v24.22.1. MIT (THIRD-PARTY-LICENSE, "Node.js").

//! Terminal color depth checks (`ep9:colors`): `getColorDepth`, `hasColors`, `forcedColorDepth`
//! and `shouldColorize`. Used by `node:tty`, `process` (`consoleState`), `util.styleText` and
//! `util.debuglog`.
//!
//! All pattern tests use plain hand-written scanners with no regular expressions.

use ep9_vm::{Args, Cx, HostTable, JsArray, JsKey, JsObject, JsResult, JsStr, Local};

use super::{ascii_slice, attach_prototype, old, set_slot, str_eq, validate_integer};
use crate::node::buffer::check::old_kind;
use crate::node::get;

const COLORS_2: i32 = 1;
const COLORS_16: i32 = 4;
const COLORS_256: i32 = 8;
const COLORS_16M: i32 = 24;

/// Slots of the `ep9:colors` closure data record (includes pre-interned env keys so hot calls
/// to `getColorDepth`/`hasColors` perform zero per-call key interns).
const KEEP: u64 = 0;
const WARNED: u64 = 1;
const OS_RELEASE: u64 = 2;
const PROCESS_CACHE: u64 = 3;
const K_FORCE_COLOR: u64 = 4;
const K_NODE_DISABLE_COLORS: u64 = 5;
const K_NO_COLOR: u64 = 6;
const K_TERM: u64 = 7;
const K_PLATFORM: u64 = 8;
const K_TMUX: u64 = 9;
const K_TF_BUILD: u64 = 10;
const K_AGENT_NAME: u64 = 11;
const K_CI: u64 = 12;
const K_CI_NAME: u64 = 13;
const K_TEAMCITY_VERSION: u64 = 14;
const K_TERM_PROGRAM: u64 = 15;
const K_TERM_PROGRAM_VERSION: u64 = 16;
const K_COLORTERM: u64 = 17;
const K_ENV: u64 = 18;

/// Packed names of `TERM_ENVS` (16-color and 24-bit entries, separated by `\0`, no relocations).
const TERM_16: &str = "\
eterm\0cons25\0console\0cygwin\0dtterm\0gnome\0hurd\0jfbterm\0konsole\0kterm\0mlterm\0putty\0st";
const TERM_16M: &str = "mosh\0rxvt-unicode-24bit\0terminator\0xterm-kitty";

/// Packed `CI_ENVS` names in node's order (depth 8 or 24 per entry).
const CI_ENV_NAMES: &str = "\
APPVEYOR\0BUILDKITE\0CIRCLECI\0DRONE\0GITEA_ACTIONS\0GITHUB_ACTIONS\0GITLAB_CI\0TRAVIS";
const CI_ENV_DEPTHS: [i32; 8] = [
    COLORS_256, COLORS_256, COLORS_16M, COLORS_256, COLORS_16M, COLORS_16M, COLORS_256, COLORS_256,
];

old_kind! {
    get_color_depth_fn => get_color_depth;
    has_colors_fn => has_colors;
}

fn colors_table(t: &mut HostTable) {
    t.file("node:internal/tty");
    old(t, "getColorDepth", 0, get_color_depth_fn);
    old(t, "hasColors", 2, has_colors_fn);
}

/// Makes the record `K.mods["ep9:colors"]`: `{ getColorDepth, hasColors }`.
pub(crate) fn make_colors<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let k_force_color = cx.key("FORCE_COLOR").value();
    let k_node_disable = cx.key("NODE_DISABLE_COLORS").value();
    let k_no_color = cx.key("NO_COLOR").value();
    let k_term = cx.key("TERM").value();
    let k_platform = cx.key("platform").value();
    let k_tmux = cx.key("TMUX").value();
    let k_tf_build = cx.key("TF_BUILD").value();
    let k_agent_name = cx.key("AGENT_NAME").value();
    let k_ci = cx.key("CI").value();
    let k_ci_name = cx.key("CI_NAME").value();
    let k_teamcity = cx.key("TEAMCITY_VERSION").value();
    let k_term_prog = cx.key("TERM_PROGRAM").value();
    let k_term_prog_ver = cx.key("TERM_PROGRAM_VERSION").value();
    let k_colorterm = cx.key("COLORTERM").value();
    let k_env = cx.key("env").value();
    let data = cx.new_record(&[
        k.into(),
        Local::boolean(false),
        Local::undefined(),
        Local::undefined(),
        k_force_color,
        k_node_disable,
        k_no_color,
        k_term,
        k_platform,
        k_tmux,
        k_tf_build,
        k_agent_name,
        k_ci,
        k_ci_name,
        k_teamcity,
        k_term_prog,
        k_term_prog_ver,
        k_colorterm,
        k_env,
    ]);
    let o = cx.new_object();
    cx.define_host_members(o, colors_table, data)?;
    for name in ["getColorDepth", "hasColors"] {
        if let Some(f) = cx.get(o, name)?.as_object() {
            attach_prototype(cx, f)?;
        }
    }
    Ok(o.into())
}

#[inline(never)]
fn cached_key<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    slot: u64,
    fallback: &str,
) -> Local<'s, JsKey> {
    cx.dense_element(data, slot)
        .and_then(|v| cx.as_key(v))
        .unwrap_or_else(|| cx.key(fallback))
}

#[inline(never)]
fn env_get<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    obj: Local<'s>,
    slot: u64,
    fallback: &str,
) -> JsResult<Local<'s>> {
    let key = cached_key(cx, data, slot, fallback);
    cx.get_v(obj, key)
}

#[inline(never)]
fn env_has_own<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    obj: Local<'s, JsObject>,
    slot: u64,
    fallback: &str,
) -> JsResult<bool> {
    let key = cached_key(cx, data, slot, fallback);
    cx.has_own_property(obj, key)
}

/// `FORCE_COLOR` value -> color depth (1, 4, 8, or 24) with zero heap allocation on Latin1 strings.
pub(super) fn forced_color_depth<'s>(cx: &mut Cx<'s>, force: Local<'s>) -> JsResult<i32> {
    let Some(s) = force.as_string() else {
        return Ok(COLORS_2);
    };
    let len = cx.string_len(s);
    if len == 0 {
        return Ok(COLORS_16);
    }
    if len > 4 {
        return Ok(COLORS_2);
    }
    let flat = cx.flatten(s)?;
    let mut ascii_buf = [0u8; 32];
    Ok(match ascii_slice(cx.json_units(flat), &mut ascii_buf) {
        Some(b"1" | b"true") => COLORS_16,
        Some(b"2") => COLORS_256,
        Some(b"3") => COLORS_16M,
        _ => COLORS_2,
    })
}

/// node's `shouldColorize(stream)` (`lib/internal/util/colors.js`).
pub(in crate::node) fn should_colorize<'s>(
    cx: &mut Cx<'s>,
    process: Local<'s>,
    stream: Local<'s>,
) -> JsResult<bool> {
    let env = cx.get_v(process, "env")?;
    let force = cx.get_v(env, "FORCE_COLOR")?;
    if !force.is_undefined() {
        return Ok(forced_color_depth(cx, force)? > 2);
    }
    if stream.is_undefined_or_null() {
        return Ok(false);
    }
    let is_tty = cx.get_v(stream, "isTTY")?;
    if !cx.to_boolean(is_tty) {
        return Ok(false);
    }
    // Node checks `typeof stream.getColorDepth === 'function'` then reads and calls
    // `stream.getColorDepth() > 2` (two property reads + JS relational `>` including BigInt).
    let get_depth = cx.get_v(stream, "getColorDepth")?;
    if get_depth.is_callable() {
        let get_depth2 = cx.get_v(stream, "getColorDepth")?;
        let depth = cx.call(get_depth2, stream, &[])?;
        let num = cx.to_numeric(depth)?;
        let d = if cx.is_bigint(num) {
            cx.bigint_to_number(num)
        } else {
            num.as_number().unwrap_or(f64::NAN)
        };
        Ok(d > 2.0)
    } else {
        Ok(true)
    }
}

/// Emits the one-time warning when `FORCE_COLOR` overrides `NODE_DISABLE_COLORS` or `NO_COLOR`.
fn warn_on_deactivated_colors<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    process: Local<'s>,
    env: Local<'s>,
) -> JsResult<()> {
    if cx.dense_element(data, WARNED).and_then(|v| v.as_bool()) == Some(true) {
        return Ok(());
    }
    let mut name = String::new();
    let disable = env_get(cx, data, env, K_NODE_DISABLE_COLORS, "NODE_DISABLE_COLORS")?;
    if !disable.is_undefined() {
        let disable2 = env_get(cx, data, env, K_NODE_DISABLE_COLORS, "NODE_DISABLE_COLORS")?;
        if !is_empty_str(cx, disable2) {
            name.push_str("NODE_DISABLE_COLORS");
        }
    }
    let no_color = env_get(cx, data, env, K_NO_COLOR, "NO_COLOR")?;
    if !no_color.is_undefined() {
        let no_color2 = env_get(cx, data, env, K_NO_COLOR, "NO_COLOR")?;
        if !is_empty_str(cx, no_color2) {
            if !name.is_empty() {
                name.push_str("' and '");
            }
            name.push_str("NO_COLOR");
        }
    }
    if !name.is_empty() {
        let msg = cx.new_string(&format!(
            "The '{name}' env is ignored due to the 'FORCE_COLOR' env being set."
        ))?;
        let kind = cx.new_string("Warning")?;
        let emit = cx.get_v(process, "emitWarning")?;
        cx.call(emit, process, &[msg.into(), kind.into()])?;
        set_slot(cx, data, WARNED, Local::boolean(true))?;
    }
    Ok(())
}

fn is_empty_str(cx: &Cx<'_>, v: Local<'_>) -> bool {
    v.as_string().is_some_and(|s| cx.string_len(s) == 0)
}

fn get_color_depth<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: colors record missing"));
    };
    let depth = get_color_depth_impl(cx, data, args.get(0))?;
    Ok(Local::int32(depth))
}

/// node's `getColorDepth(env = process.env)` (`lib/internal/tty.js`).
fn get_color_depth_impl<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    env_arg: Local<'s>,
) -> JsResult<i32> {
    let process = match cx.dense_element(data, PROCESS_CACHE) {
        Some(p) if !p.is_undefined() => p,
        _ => {
            let Some(k) = cx.dense_element(data, KEEP).and_then(|v| v.as_object()) else {
                return Err(cx.throw_type_error("ep9_rt: colors keep table missing"));
            };
            let p = get(cx, k, "node:process")?;
            set_slot(cx, data, PROCESS_CACHE, p)?;
            p
        }
    };
    let env = if env_arg.is_undefined() {
        env_get(cx, data, process, K_ENV, "env")?
    } else {
        env_arg
    };

    // 1. FORCE_COLOR (node reads twice: `if (env.FORCE_COLOR !== undefined) switch (env.FORCE_COLOR)`).
    let force = env_get(cx, data, env, K_FORCE_COLOR, "FORCE_COLOR")?;
    if !force.is_undefined() {
        let force2 = env_get(cx, data, env, K_FORCE_COLOR, "FORCE_COLOR")?;
        let depth = forced_color_depth(cx, force2)?;
        if depth > COLORS_2 {
            warn_on_deactivated_colors(cx, data, process, env)?;
        }
        return Ok(depth);
    }

    // 2. NODE_DISABLE_COLORS, NO_COLOR, TERM === 'dumb'.
    let disable = env_get(cx, data, env, K_NODE_DISABLE_COLORS, "NODE_DISABLE_COLORS")?;
    if !disable.is_undefined() {
        let disable2 = env_get(cx, data, env, K_NODE_DISABLE_COLORS, "NODE_DISABLE_COLORS")?;
        if !is_empty_str(cx, disable2) {
            return Ok(COLORS_2);
        }
    }
    let no_color = env_get(cx, data, env, K_NO_COLOR, "NO_COLOR")?;
    if !no_color.is_undefined() {
        let no_color2 = env_get(cx, data, env, K_NO_COLOR, "NO_COLOR")?;
        if !is_empty_str(cx, no_color2) {
            return Ok(COLORS_2);
        }
    }
    let term_dumb = env_get(cx, data, env, K_TERM, "TERM")?;
    if str_eq(cx, term_dumb, "dumb")? {
        return Ok(COLORS_2);
    }

    // 3. Windows release check.
    let platform = env_get(cx, data, process, K_PLATFORM, "platform")?;
    if str_eq(cx, platform, "win32")? {
        if let Some(depth) = cx
            .dense_element(data, OS_RELEASE)
            .and_then(|v| v.as_number())
        {
            return Ok(depth as i32);
        }
        let Some(k) = cx.dense_element(data, KEEP).and_then(|v| v.as_object()) else {
            return Err(cx.throw_type_error("ep9_rt: colors keep table missing"));
        };
        let os = get(cx, k, "node:os")?;
        let rel_fn = cx.get_v(os, "release")?;
        let rel = cx.call(rel_fn, os, &[])?;
        if rel.is_undefined_or_null() {
            return Err(cx.throw_type_error("Cannot convert undefined or null to object"));
        }
        let rel_str = cx.to_rust_string(rel)?;
        let depth = windows_color_depth(&rel_str);
        set_slot(cx, data, OS_RELEASE, Local::int32(depth))?;
        return Ok(depth);
    }

    // 4. TMUX.
    let tmux = env_get(cx, data, env, K_TMUX, "TMUX")?;
    if cx.to_boolean(tmux) {
        return Ok(COLORS_16M);
    }

    // 5. Azure DevOps: hasOwn(env, 'TF_BUILD') && hasOwn(env, 'AGENT_NAME').
    let env_obj = cx.to_object(env)?;
    if env_has_own(cx, data, env_obj, K_TF_BUILD, "TF_BUILD")?
        && env_has_own(cx, data, env_obj, K_AGENT_NAME, "AGENT_NAME")?
    {
        return Ok(COLORS_16);
    }

    // 6. CI.
    if env_has_own(cx, data, env_obj, K_CI, "CI")? {
        for (name, depth) in CI_ENV_NAMES.split('\0').zip(CI_ENV_DEPTHS) {
            if cx.has_own_property(env_obj, name)? {
                return Ok(depth);
            }
        }
        let ci_name = env_get(cx, data, env, K_CI_NAME, "CI_NAME")?;
        if str_eq(cx, ci_name, "codeship")? {
            return Ok(COLORS_256);
        }
        return Ok(COLORS_2);
    }

    // 7. TEAMCITY_VERSION ('TEAMCITY_VERSION' in env).
    let Some(in_obj) = env.as_object() else {
        let shown = cx.display(env);
        return Err(cx.throw_type_error(&format!(
            "Cannot use 'in' operator to search for 'TEAMCITY_VERSION' in {shown}"
        )));
    };
    let k_teamcity = cached_key(cx, data, K_TEAMCITY_VERSION, "TEAMCITY_VERSION");
    if cx.has_property(in_obj, k_teamcity)? {
        let tv = cx.get_v(env, k_teamcity)?;
        let s = cx.to_rust_string(tv)?;
        return Ok(if is_teamcity_9_plus(&s) {
            COLORS_16
        } else {
            COLORS_2
        });
    }

    // 8. TERM_PROGRAM.
    let tp = env_get(cx, data, env, K_TERM_PROGRAM, "TERM_PROGRAM")?;
    if let Some(tp_s) = tp.as_string() {
        let flat = cx.flatten(tp_s)?;
        let mut ascii_buf = [0u8; 32];
        match ascii_slice(cx.json_units(flat), &mut ascii_buf) {
            Some(b"iTerm.app") => {
                let ver = env_get(
                    cx,
                    data,
                    env,
                    K_TERM_PROGRAM_VERSION,
                    "TERM_PROGRAM_VERSION",
                )?;
                if !cx.to_boolean(ver) {
                    return Ok(COLORS_256);
                }
                let ver2 = env_get(
                    cx,
                    data,
                    env,
                    K_TERM_PROGRAM_VERSION,
                    "TERM_PROGRAM_VERSION",
                )?;
                let s = cx.to_rust_string(ver2)?;
                return Ok(if is_iterm_0_to_2(&s) {
                    COLORS_256
                } else {
                    COLORS_16M
                });
            }
            Some(b"HyperTerm" | b"MacTerm") => return Ok(COLORS_16M),
            Some(b"Apple_Terminal") => return Ok(COLORS_256),
            _ => {}
        }
    }

    // 9. COLORTERM === 'truecolor' || COLORTERM === '24bit'.
    let ct1 = env_get(cx, data, env, K_COLORTERM, "COLORTERM")?;
    if str_eq(cx, ct1, "truecolor")? {
        return Ok(COLORS_16M);
    }
    let ct2 = env_get(cx, data, env, K_COLORTERM, "COLORTERM")?;
    if str_eq(cx, ct2, "24bit")? {
        return Ok(COLORS_16M);
    }

    // 10. TERM (zero-allocation Latin1 fast path for common `xterm-256*` / `*truecolor*`).
    let term_v = env_get(cx, data, env, K_TERM, "TERM")?;
    if cx.to_boolean(term_v) {
        let t1 = env_get(cx, data, env, K_TERM, "TERM")?;
        let has_truecolor = match t1.as_string() {
            Some(s) => {
                let flat = cx.flatten(s)?;
                match cx.json_units(flat) {
                    JsStr::Latin1(b) => b.windows(9).any(|w| w == b"truecolor"),
                    JsStr::Utf16(_) => cx.to_rust_string(s)?.contains("truecolor"),
                }
            }
            None => cx.to_rust_string(t1)?.contains("truecolor"),
        };
        if has_truecolor {
            return Ok(COLORS_16M);
        }
        let t2 = env_get(cx, data, env, K_TERM, "TERM")?;
        let is_xterm_256 = match t2.as_string() {
            Some(s) => {
                let flat = cx.flatten(s)?;
                match cx.json_units(flat) {
                    JsStr::Latin1(b) => b.starts_with(b"xterm-256"),
                    JsStr::Utf16(_) => cx.to_rust_string(s)?.starts_with("xterm-256"),
                }
            }
            None => cx.to_rust_string(t2)?.starts_with("xterm-256"),
        };
        if is_xterm_256 {
            return Ok(COLORS_256);
        }
        let t3 = env_get(cx, data, env, K_TERM, "TERM")?;
        let lower = if let Some(s) = t3.as_string() {
            cx.to_rust_string(s)?.to_lowercase()
        } else {
            let f = cx.get_v(t3, "toLowerCase")?;
            let r = cx.call(f, t3, &[])?;
            cx.to_rust_string(r)?
        };
        if let Some(depth) = lookup_term(&lower) {
            return Ok(depth);
        }
        if term_matches_16(&lower) {
            return Ok(COLORS_16);
        }
    }

    // 11. Any truthy COLORTERM -> 16 colors.
    let ct_any = env_get(cx, data, env, K_COLORTERM, "COLORTERM")?;
    if cx.to_boolean(ct_any) {
        return Ok(COLORS_16);
    }
    Ok(COLORS_2)
}

/// node's `hasColors(count, env)` (`lib/internal/tty.js`).
fn has_colors<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let Some(data) = cx.closure_data(args.callee()).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: colors record missing"));
    };
    let mut count = args.get(0);
    let mut env = args.get(1);
    if env.is_undefined() && (count.is_undefined() || (count.is_object() && !count.is_callable())) {
        env = count;
        count = Local::number(16.0);
    } else {
        validate_integer(cx, count, "count", 2.0, 9_007_199_254_740_991.0)?;
    }
    let depth = get_color_depth_impl(cx, data, env)?;
    let limit = f64::from(1u32 << (depth as u32));
    Ok(Local::boolean(count.as_number().unwrap_or(16.0) <= limit))
}

// ---- hand-written scanners (no regular expressions) ---------------------------------------------

/// Windows OS release `"major.minor.build..."` -> 4, 8, or 24.
fn windows_color_depth(release: &str) -> i32 {
    let mut parts = release.split('.');
    let major = parts.next().and_then(parse_js_num).unwrap_or(f64::NAN);
    let _minor = parts.next();
    let build = parts.next().and_then(parse_js_num).unwrap_or(f64::NAN);
    if major >= 10.0 {
        if build >= 14931.0 {
            return COLORS_16M;
        }
        if build >= 10586.0 {
            return COLORS_256;
        }
    }
    COLORS_16
}

fn parse_js_num(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return Some(0.0);
    }
    t.parse::<f64>().ok()
}

/// Exact match for `/^(9\.(0*[1-9]\d*)\.|\d{2,}\.)/`.
fn is_teamcity_9_plus(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() >= 4 && b.first() == Some(&b'9') && b.get(1) == Some(&b'.') {
        let mut i = 2;
        while b.get(i) == Some(&b'0') {
            i += 1;
        }
        if b.get(i).is_some_and(|&c| matches!(c, b'1'..=b'9')) {
            i += 1;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if b.get(i) == Some(&b'.') {
                return true;
            }
        }
    }
    let mut digits = 0;
    while b.get(digits).is_some_and(u8::is_ascii_digit) {
        digits += 1;
    }
    digits >= 2 && b.get(digits) == Some(&b'.')
}

/// Exact match for `/^[0-2]\./`.
fn is_iterm_0_to_2(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && matches!(b.first(), Some(b'0'..=b'2')) && b.get(1) == Some(&b'.')
}

fn lookup_term(lower: &str) -> Option<i32> {
    if TERM_16.split('\0').any(|k| k == lower) {
        return Some(COLORS_16);
    }
    if TERM_16M.split('\0').any(|k| k == lower) {
        return Some(COLORS_16M);
    }
    None
}

/// Exact match for node's `TERM_ENVS_REG_EXP`:
/// `[/ansi/, /color/, /linux/, /direct/, /^con[0-9]*x[0-9]/, /^rxvt/, /^screen/, /^xterm/, /^vt100/, /^vt220/]`.
fn term_matches_16(lower: &str) -> bool {
    if lower.contains("ansi")
        || lower.contains("color")
        || lower.contains("linux")
        || lower.contains("direct")
        || lower.starts_with("rxvt")
        || lower.starts_with("screen")
        || lower.starts_with("xterm")
        || lower.starts_with("vt100")
        || lower.starts_with("vt220")
    {
        return true;
    }
    if let Some(rest) = lower.strip_prefix("con") {
        let b = rest.as_bytes();
        let mut i = 0;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if b.get(i) == Some(&b'x') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teamcity_scanner_matches_node_regex() {
        for (s, want) in [
            ("9.1.0", true),
            ("9.01.0", true),
            ("9.00010.2", true),
            ("9.0.0", false),
            ("9.00.0", false),
            ("9.1", false),
            ("10.0", true),
            ("00.0", true),
            ("100.1", true),
            ("8.9.1", false),
            ("1.0.0", false),
            ("", false),
            ("9.", false),
        ] {
            assert_eq!(is_teamcity_9_plus(s), want, "{s:?}");
        }
    }

    #[test]
    fn iterm_and_term_scanners_match_node() {
        for (s, want) in [
            ("0.1", true),
            ("1.0", true),
            ("2.9", true),
            ("3.0", false),
            ("20.0", false),
            ("", false),
            ("2", false),
        ] {
            assert_eq!(is_iterm_0_to_2(s), want, "{s:?}");
        }
        for (s, want) in [
            ("con80x25", true),
            ("conx0", true),
            ("con123x9abc", true),
            ("con80x", false),
            ("conx", false),
            ("xterm-new", true),
            ("vt100-am", true),
            ("vt220", true),
            ("screen-bce", true),
            ("rxvt-unicode", true),
            ("foo-ansi-bar", true),
            ("mycolor", true),
            ("linux", true),
            ("direct-mode", true),
            ("unknown", false),
        ] {
            assert_eq!(term_matches_16(s), want, "{s:?}");
        }
        for (s, want) in [
            ("10.0.14931", 24),
            ("10.0.14931.1.2", 24),
            ("10.0.10586.99", 8),
            ("10.0.10585.1", 4),
            ("6.3.9600", 4),
            ("10.0", 4),
        ] {
            assert_eq!(windows_color_depth(s), want, "{s:?}");
        }
    }
}
