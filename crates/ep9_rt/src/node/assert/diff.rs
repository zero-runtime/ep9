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
// Ported for ep9 from Node.js lib/internal/assert/myers_diff.js and
// lib/internal/util/colors.js (v24.22.1).

//! Myers diff and ANSI color formatting for `AssertionError` messages. Pure Rust (holds no JS
//! references); polls interrupts so large diffs can be cancelled by worker termination.
//!
//! The Myers and linear-space Myers cores are non-generic and operate on indices (`u32`), avoiding
//! double monomorphization for `&str` lines and `u16` UTF-16 code units.

use ep9_vm::{Cx, JsResult, Local};

use crate::node::errors;

/// ANSI escape sequences of `lib/internal/util/colors.js`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Colors {
    pub(super) has_colors: bool,
}

impl Colors {
    pub(super) fn blue(self) -> &'static str {
        if self.has_colors { "\u{001b}[34m" } else { "" }
    }

    pub(super) fn green(self) -> &'static str {
        if self.has_colors { "\u{001b}[32m" } else { "" }
    }

    pub(super) fn white(self) -> &'static str {
        if self.has_colors { "\u{001b}[39m" } else { "" }
    }

    pub(super) fn red(self) -> &'static str {
        if self.has_colors { "\u{001b}[31m" } else { "" }
    }

    pub(super) fn gray(self) -> &'static str {
        if self.has_colors { "\u{001b}[90m" } else { "" }
    }
}

/// Edit operations produced by Myers diff (in reverse order, matching Node's `backtrack`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) enum Op {
    Delete,
    Nop,
    Insert,
}

/// One index-based edit step `(operation, actual_idx, expected_idx)`.
pub(in crate::node) type Edit = (Op, u32, u32);

const NOP_LINES_TO_COLLAPSE: usize = 5;

fn lines_equal(actual: &str, expected: &str, check_comma: bool) -> bool {
    if actual == expected {
        return true;
    }
    if check_comma {
        return (actual.len() + 1 == expected.len()
            && expected.starts_with(actual)
            && expected.ends_with(','))
            || (expected.len() + 1 == actual.len()
                && actual.starts_with(expected)
                && actual.ends_with(','));
    }
    false
}

/// Myers diff over lines (`&str`). Returns index steps in reverse order (from end to start).
pub(super) fn myers_diff_lines(
    cx: &mut Cx<'_>,
    actual: &[&str],
    expected: &[&str],
    check_comma: bool,
) -> JsResult<Vec<Edit>> {
    myers_diff(cx, actual.len(), expected.len(), &|i, j| {
        actual
            .get(i)
            .zip(expected.get(j))
            .is_some_and(|(&a, &b)| lines_equal(a, b, check_comma))
    })
}

/// Myers diff over UTF-16 code units (for colored single-line string diffs). Returns index steps
/// in reverse order.
pub(super) fn myers_diff_units(
    cx: &mut Cx<'_>,
    actual: &[u16],
    expected: &[u16],
) -> JsResult<Vec<Edit>> {
    myers_diff(cx, actual.len(), expected.len(), &|i, j| {
        actual
            .get(i)
            .zip(expected.get(j))
            .is_some_and(|(a, b)| a == b)
    })
}

/// Maximum edit distance kept in the flat `O(D^2)` trace (`4 * 2049^2 ≈ 16.8 MiB`, allocated
/// fallibly). Larger dissimilar inputs switch automatically to linear-space Myers (`O(N + M)`
/// memory) so a failed assertion can never exhaust native memory or abort on OOM.
const MAX_FLAT_TRACE_D: usize = 2048;

/// Allocates a `Vec<i32>` of `len` zeros with fallible allocation, throwing a JS `RangeError`
/// instead of aborting the process if native memory is exhausted.
fn try_zero_vec(cx: &mut Cx<'_>, len: usize) -> JsResult<Vec<i32>> {
    let mut v: Vec<i32> = Vec::<i32>::new();
    if v.try_reserve_exact(len).is_err() {
        return Err(cx.throw_range_error("myersDiff out of memory"));
    }
    v.resize(len, 0);
    Ok(v)
}

/// Non-generic core Myers diff over indices `0..actual_len` and `0..expected_len`: uses an exact
/// flat trace up to `MAX_FLAT_TRACE_D` (matching Node's exact tie-breaking in <= 4.2 MiB) and
/// switches to linear-space divide-and-conquer Myers (`O(N + M)` memory) for larger edit
/// distances. Polls interrupts every 1,024 diagonal/snake steps.
#[cold]
#[inline(never)]
pub(in crate::node) fn myers_diff(
    cx: &mut Cx<'_>,
    actual_len: usize,
    expected_len: usize,
    eq: &dyn Fn(usize, usize) -> bool,
) -> JsResult<Vec<Edit>> {
    let max = actual_len.saturating_add(expected_len);

    if max > i32::MAX as usize {
        return Err(errors::out_of_range(
            cx,
            &"myersDiff input size".into(),
            "< 2^31",
            Local::number(max as f64),
        ));
    }

    let v_len = max
        .checked_mul(2)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| cx.throw_range_error("myersDiff input size overflow"))?;
    let mut v: Vec<i32> = try_zero_vec(cx, v_len)?;
    // Flat trace: level `d` occupies `trace[d*d .. (d+1)*(d+1)]` representing diagonals `-d..=d`.
    let mut trace: Vec<i32> = Vec::<i32>::new();
    let mut work = 0u32;

    for diff_level in 0..=max {
        if diff_level > MAX_FLAT_TRACE_D {
            drop(trace);
            drop(v);
            return myers_diff_linear_core(cx, actual_len, expected_len, eq);
        }
        cx.poll_interrupt()?;

        let lo = max - diff_level;
        let hi = max + diff_level + 1;
        if let Some(slice) = v.get(lo..hi) {
            if trace.try_reserve(slice.len()).is_err() {
                drop(trace);
                drop(v);
                return myers_diff_linear_core(cx, actual_len, expected_len, eq);
            }
            trace.extend_from_slice(slice);
        }
        let levels = diff_level + 1;

        let d = diff_level as isize;
        let mut diag = -d;
        while diag <= d {
            work = work.wrapping_add(1);
            if work & 1023 == 0 {
                cx.poll_interrupt()?;
            }
            let offset = (diag + max as isize) as usize;
            let prev_off = offset
                .checked_sub(1)
                .and_then(|i| v.get(i))
                .copied()
                .unwrap_or(0);
            let next_off = v.get(offset + 1).copied().unwrap_or(0);
            let mut x = if diag == -d || (diag != d && prev_off < next_off) {
                next_off as isize
            } else {
                prev_off as isize + 1
            };
            let mut y = x - diag;

            while x >= 0
                && y >= 0
                && (x as usize) < actual_len
                && (y as usize) < expected_len
                && eq(x as usize, y as usize)
            {
                x += 1;
                y += 1;
                work = work.wrapping_add(1);
                if work & 1023 == 0 {
                    cx.poll_interrupt()?;
                }
            }

            if let Some(slot) = v.get_mut(offset) {
                *slot = x as i32;
            }

            if x >= actual_len as isize && y >= expected_len as isize {
                return backtrack_core(cx, &trace, levels, actual_len, expected_len);
            }
            diag += 2;
        }
    }

    let empty: Vec<Edit> = Vec::<Edit>::new();
    Ok(empty)
}

/// Linear-space Myers divide-and-conquer (Myers 1986 §4b): `O(N + M)` memory with fallible
/// allocation and periodic interrupt polling, used when edit distance exceeds `MAX_FLAT_TRACE_D`.
#[cold]
#[inline(never)]
fn myers_diff_linear_core(
    cx: &mut Cx<'_>,
    actual_len: usize,
    expected_len: usize,
    eq: &dyn Fn(usize, usize) -> bool,
) -> JsResult<Vec<Edit>> {
    let max = actual_len.saturating_add(expected_len);
    let buf_len = max
        .checked_mul(2)
        .and_then(|n| n.checked_add(3))
        .ok_or_else(|| cx.throw_range_error("myersDiff input size overflow"))?;
    let mut vf: Vec<i32> = try_zero_vec(cx, buf_len)?;
    let mut vb: Vec<i32> = try_zero_vec(cx, buf_len)?;
    let mut out: Vec<Edit> = Vec::<Edit>::new();
    if out.try_reserve(max).is_err() {
        return Err(cx.throw_range_error("myersDiff out of memory"));
    }
    let mut work = 0u32;
    linear_recurse_core(
        cx,
        0,
        actual_len,
        0,
        expected_len,
        eq,
        &mut vf,
        &mut vb,
        &mut out,
        &mut work,
    )?;
    // Callers expect steps in reverse order (matching `backtrack_core`).
    out.reverse();
    Ok(out)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn linear_recurse_core(
    cx: &mut Cx<'_>,
    mut a0: usize,
    a1: usize,
    mut b0: usize,
    b1: usize,
    eq: &dyn Fn(usize, usize) -> bool,
    vf: &mut [i32],
    vb: &mut [i32],
    out: &mut Vec<Edit>,
    work: &mut u32,
) -> JsResult<()> {
    cx.check_native_stack()?;
    cx.poll_interrupt()?;

    // Strip common prefix.
    while a0 < a1 && b0 < b1 && eq(a0, b0) {
        out.push((Op::Nop, a0 as u32, b0 as u32));
        a0 += 1;
        b0 += 1;
        *work = work.wrapping_add(1);
        if *work & 1023 == 0 {
            cx.poll_interrupt()?;
        }
    }

    // Strip common suffix.
    let mut a_end = a1;
    let mut b_end = b1;
    while a_end > a0 && b_end > b0 && eq(a_end - 1, b_end - 1) {
        a_end -= 1;
        b_end -= 1;
        *work = work.wrapping_add(1);
        if *work & 1023 == 0 {
            cx.poll_interrupt()?;
        }
    }

    if a0 == a_end {
        for j in b0..b_end {
            out.push((Op::Delete, 0, j as u32));
        }
    } else if b0 == b_end {
        for i in a0..a_end {
            out.push((Op::Insert, i as u32, 0));
        }
    } else {
        let (x, y, u, v) = find_middle_snake_core(cx, a0, a_end, b0, b_end, eq, vf, vb, work)?;
        linear_recurse_core(cx, a0, a0 + x, b0, b0 + y, eq, vf, vb, out, work)?;
        let snake_len = u.saturating_sub(x).min(v.saturating_sub(y));
        for i in 0..snake_len {
            out.push((Op::Nop, (a0 + x + i) as u32, (b0 + y + i) as u32));
        }
        linear_recurse_core(cx, a0 + u, a_end, b0 + v, b_end, eq, vf, vb, out, work)?;
    }

    let suff = a1 - a_end;
    for i in 0..suff {
        out.push((Op::Nop, (a_end + i) as u32, (b_end + i) as u32));
    }
    Ok(())
}

/// Finds a middle snake `(x, y) -> (u, v)` relative to `(a0..a1, b0..b1)` in `O(N + M)` space.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn find_middle_snake_core(
    cx: &mut Cx<'_>,
    a0: usize,
    a1: usize,
    b0: usize,
    b1: usize,
    eq: &dyn Fn(usize, usize) -> bool,
    vf: &mut [i32],
    vb: &mut [i32],
    work: &mut u32,
) -> JsResult<(usize, usize, usize, usize)> {
    let n = (a1 - a0) as isize;
    let m = (b1 - b0) as isize;
    let delta = n - m;
    let odd = (delta & 1) != 0;
    let max_d = (n + m + 1) / 2;
    let off = (max_d + 1) as usize;

    if let Some(s) = vf.get_mut(off + 1) {
        *s = 0;
    }
    if let Some(s) = vb.get_mut(off + 1) {
        *s = 0;
    }

    for d in 0..=max_d {
        // Forward step: scan `k` descending (`+d` down to `-d`) so larger `k` (deletes before
        // inserts) wins ties, matching flat Myers's edit ordering on asymmetric diffs.
        let mut k = d;
        while k >= -d {
            *work = work.wrapping_add(1);
            if *work & 1023 == 0 {
                cx.poll_interrupt()?;
            }
            let ki = (k + off as isize) as usize;
            let down = k == -d
                || (k != d
                    && vf.get(ki - 1).copied().unwrap_or(0) < vf.get(ki + 1).copied().unwrap_or(0));
            let x_start = if down {
                vf.get(ki + 1).copied().unwrap_or(0) as isize
            } else {
                vf.get(ki - 1).copied().unwrap_or(0) as isize + 1
            };
            let y_start = x_start - k;
            let mut x = x_start;
            let mut y = y_start;
            while x < n && y < m && eq(a0 + x as usize, b0 + y as usize) {
                x += 1;
                y += 1;
                *work = work.wrapping_add(1);
                if *work & 1023 == 0 {
                    cx.poll_interrupt()?;
                }
            }
            if let Some(s) = vf.get_mut(ki) {
                *s = x as i32;
            }
            if odd && k >= delta - (d - 1) && k <= delta + (d - 1) {
                let bk = ((delta - k) + off as isize) as usize;
                let bx = n - vb.get(bk).copied().unwrap_or(0) as isize;
                if x >= bx {
                    return Ok((
                        x_start.clamp(0, n) as usize,
                        y_start.clamp(0, m) as usize,
                        x.clamp(0, n) as usize,
                        y.clamp(0, m) as usize,
                    ));
                }
            }
            k -= 2;
        }

        // Backward step.
        let mut k = -d;
        while k <= d {
            *work = work.wrapping_add(1);
            if *work & 1023 == 0 {
                cx.poll_interrupt()?;
            }
            let ki = (k + off as isize) as usize;
            let down = k == -d
                || (k != d
                    && vb.get(ki - 1).copied().unwrap_or(0) < vb.get(ki + 1).copied().unwrap_or(0));
            let rx_start = if down {
                vb.get(ki + 1).copied().unwrap_or(0) as isize
            } else {
                vb.get(ki - 1).copied().unwrap_or(0) as isize + 1
            };
            let ry_start = rx_start - k;
            let mut rx = rx_start;
            let mut ry = ry_start;
            while rx < n && ry < m && eq(a0 + (n - 1 - rx) as usize, b0 + (m - 1 - ry) as usize) {
                rx += 1;
                ry += 1;
                *work = work.wrapping_add(1);
                if *work & 1023 == 0 {
                    cx.poll_interrupt()?;
                }
            }
            if let Some(s) = vb.get_mut(ki) {
                *s = rx as i32;
            }
            if !odd && k >= delta - d && k <= delta + d {
                let fk = ((delta - k) + off as isize) as usize;
                let fx = vf.get(fk).copied().unwrap_or(0) as isize;
                let bx = n - rx;
                if fx >= bx {
                    let by = m - ry;
                    let ex = (n - rx_start).clamp(0, n) as usize;
                    let ey = (m - ry_start).clamp(0, m) as usize;
                    return Ok((bx.clamp(0, n) as usize, by.clamp(0, m) as usize, ex, ey));
                }
            }
            k += 2;
        }
    }
    Ok((0, 0, 0, 0))
}

fn trace_get(trace: &[i32], level: usize, diag: isize) -> i32 {
    let d = level as isize;
    if diag < -d || diag > d {
        return 0;
    }
    let idx = level * level + (diag + d) as usize;
    trace.get(idx).copied().unwrap_or(0)
}

#[cold]
#[inline(never)]
fn backtrack_core(
    cx: &mut Cx<'_>,
    trace: &[i32],
    levels: usize,
    actual_len: usize,
    expected_len: usize,
) -> JsResult<Vec<Edit>> {
    let mut x = actual_len as isize;
    let mut y = expected_len as isize;
    let mut result: Vec<Edit> = Vec::<Edit>::new();
    let cap = actual_len.saturating_add(expected_len);
    if result.try_reserve(cap).is_err() {
        return Err(cx.throw_range_error("myersDiff out of memory"));
    }

    for diff_level in (0..levels).rev() {
        let d = diff_level as isize;
        let diag = x - y;

        let prev_diag = if diag == -d
            || (diag != d
                && trace_get(trace, diff_level, diag - 1) < trace_get(trace, diff_level, diag + 1))
        {
            diag + 1
        } else {
            diag - 1
        };

        let prev_x = trace_get(trace, diff_level, prev_diag) as isize;
        let prev_y = prev_x - prev_diag;

        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            result.push((Op::Nop, x as u32, y as u32));
        }

        if diff_level > 0 {
            if x > prev_x {
                x -= 1;
                result.push((Op::Insert, x as u32, 0));
            } else {
                y -= 1;
                result.push((Op::Delete, 0, y as u32));
            }
        }
    }

    Ok(result)
}

/// Formats a UTF-16 code-unit diff with ANSI colors (`printSimpleMyersDiff`), preserving lone
/// surrogates identically to Node's `actual.split('')` diff. Uses checked sizes and fallible
/// reservation so oversized inputs throw a JS `RangeError` instead of aborting on OOM.
#[cold]
#[inline(never)]
pub(super) fn print_simple_myers_diff(
    cx: &mut Cx<'_>,
    actual: &[u16],
    expected: &[u16],
    diff: &[Edit],
    colors: Colors,
) -> JsResult<Vec<u16>> {
    // At most 11 UTF-16 units per step (`\x1b[32m` + unit + `\x1b[39m`) plus leading `\n`.
    let cap = diff
        .len()
        .checked_mul(11)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| cx.throw_range_error("myersDiff output too large"))?;
    let mut out: Vec<u16> = Vec::<u16>::new();
    if out.try_reserve_exact(cap).is_err() {
        return Err(cx.throw_range_error("myersDiff out of memory"));
    }
    out.push(u16::from(b'\n'));
    let white = colors.white();
    for &(op, ai, bi) in diff.iter().rev() {
        let (color, unit) = match op {
            Op::Insert => (
                colors.green(),
                actual.get(ai as usize).copied().unwrap_or(0),
            ),
            Op::Delete => (
                colors.red(),
                expected.get(bi as usize).copied().unwrap_or(0),
            ),
            Op::Nop => (white, actual.get(ai as usize).copied().unwrap_or(0)),
        };
        out.extend(color.encode_utf16());
        out.push(unit);
        out.extend(white.encode_utf16());
    }
    Ok(out)
}

fn line_for_edit<'a>(
    actual: &[&'a str],
    expected: &[&'a str],
    check_comma: bool,
    edit: Edit,
) -> &'a str {
    let (op, ai, bi) = edit;
    match op {
        Op::Insert => actual.get(ai as usize).copied().unwrap_or(""),
        Op::Delete => expected.get(bi as usize).copied().unwrap_or(""),
        Op::Nop => {
            let a = actual.get(ai as usize).copied().unwrap_or("");
            if check_comma && !a.ends_with(',') {
                expected.get(bi as usize).copied().unwrap_or(a)
            } else {
                a
            }
        }
    }
}

/// Formats a line diff (`printMyersDiff`), collapsing long unchanged runs. Uses fallible
/// reservation so huge line diffs throw a JS `RangeError` instead of aborting on OOM.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn print_myers_diff(
    cx: &mut Cx<'_>,
    actual: &[&str],
    expected: &[&str],
    check_comma: bool,
    diff: &[Edit],
    operator: &str,
    colors: Colors,
) -> JsResult<(String, bool)> {
    let mut message = String::new();
    let mut skipped = false;
    let mut nop_count: usize = 0;

    let white = colors.white();
    let blue = colors.blue();
    let green = colors.green();
    let red = colors.red();
    let gray = colors.gray();

    for diff_idx in (0..diff.len()).rev() {
        let Some(&edit) = diff.get(diff_idx) else {
            break;
        };
        let operation = edit.0;
        let value = line_for_edit(actual, expected, check_comma, edit);
        let prev_op = if diff_idx + 1 < diff.len() {
            diff.get(diff_idx + 1).map(|e| e.0)
        } else {
            None
        };

        if prev_op == Some(Op::Nop) && operation != Op::Nop {
            if nop_count == NOP_LINES_TO_COLLAPSE + 1 {
                if let Some(&e1) = diff.get(diff_idx + 1) {
                    let v1 = line_for_edit(actual, expected, check_comma, e1);
                    try_push_all(cx, &mut message, &[white, "  ", v1, "\n"])?;
                }
            } else if nop_count == NOP_LINES_TO_COLLAPSE + 2 {
                if let Some(&e2) = diff.get(diff_idx + 2) {
                    let v2 = line_for_edit(actual, expected, check_comma, e2);
                    try_push_all(cx, &mut message, &[white, "  ", v2, "\n"])?;
                }
                if let Some(&e1) = diff.get(diff_idx + 1) {
                    let v1 = line_for_edit(actual, expected, check_comma, e1);
                    try_push_all(cx, &mut message, &[white, "  ", v1, "\n"])?;
                }
            } else if nop_count >= NOP_LINES_TO_COLLAPSE + 3 {
                try_push_all(cx, &mut message, &[blue, "...", white, "\n"])?;
                if let Some(&e1) = diff.get(diff_idx + 1) {
                    let v1 = line_for_edit(actual, expected, check_comma, e1);
                    try_push_all(cx, &mut message, &[white, "  ", v1, "\n"])?;
                }
                skipped = true;
            }
            nop_count = 0;
        }

        match operation {
            Op::Insert => {
                if operator == "partialDeepStrictEqual" {
                    let prefix = if colors.has_colors { " " } else { "+" };
                    try_push_all(cx, &mut message, &[gray, prefix, " ", value, white, "\n"])?;
                } else {
                    try_push_all(cx, &mut message, &[green, "+", white, " ", value, "\n"])?;
                }
            }
            Op::Delete => {
                try_push_all(cx, &mut message, &[red, "-", white, " ", value, "\n"])?;
            }
            Op::Nop => {
                if nop_count < NOP_LINES_TO_COLLAPSE {
                    try_push_all(cx, &mut message, &[white, "  ", value, "\n"])?;
                }
                nop_count += 1;
            }
        }
    }

    let trimmed = trim_end_js(&message);
    let mut out = String::new();
    let out_len = trimmed
        .len()
        .checked_add(1)
        .ok_or_else(|| cx.throw_range_error("myersDiff output too large"))?;
    if out.try_reserve_exact(out_len).is_err() {
        return Err(cx.throw_range_error("myersDiff out of memory"));
    }
    out.push('\n');
    out.push_str(trimmed);
    Ok((out, skipped))
}

#[cold]
#[inline(never)]
fn try_push_all(cx: &mut Cx<'_>, out: &mut String, parts: &[&str]) -> JsResult<()> {
    let mut add = 0usize;
    for &part in parts {
        add = add
            .checked_add(part.len())
            .ok_or_else(|| cx.throw_range_error("myersDiff output too large"))?;
    }
    if out.try_reserve(add).is_err() {
        return Err(cx.throw_range_error("myersDiff out of memory"));
    }
    for &part in parts {
        out.push_str(part);
    }
    Ok(())
}

/// ECMAScript `String.prototype.trimEnd` (WhiteSpace + LineTerminator).
fn trim_end_js(s: &str) -> &str {
    s.trim_end_matches(is_js_whitespace)
}

pub(super) fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\x0b' | '\x0c' | '\r' | ' ' | '\u{00a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use ep9_vm::{Isolate, IsolateConfig};

    use super::*;

    fn apply_edits(a: &[u16], b: &[u16], steps: &[Edit]) -> (Vec<u16>, Vec<u16>, usize) {
        let mut act: Vec<u16> = Vec::<u16>::new();
        let mut exp: Vec<u16> = Vec::<u16>::new();
        let mut edits = 0usize;
        for &(op, ai, bi) in steps.iter().rev() {
            match op {
                Op::Nop => {
                    act.push(a.get(ai as usize).copied().expect("ai"));
                    exp.push(b.get(bi as usize).copied().expect("bi"));
                }
                Op::Insert => {
                    act.push(a.get(ai as usize).copied().expect("ai"));
                    edits += 1;
                }
                Op::Delete => {
                    exp.push(b.get(bi as usize).copied().expect("bi"));
                    edits += 1;
                }
            }
        }
        (act, exp, edits)
    }

    #[test]
    fn linear_myers_matches_flat_edit_distance_and_reconstructs() {
        let mut iso = Isolate::new(IsolateConfig::default()).expect("isolate");
        iso.with_cx(|cx| {
            let mut seed = 0x1234_5678u64;
            let mut next = || {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                (seed >> 33) as usize
            };
            // Verify against exact flat Myers across 60 varied pairs (incl. tiny, asymmetric, identical, disjoint).
            for case in 0..60 {
                let n = if case < 4 { case } else { next() % 18 };
                let m = if case < 4 { 3 - case } else { next() % 18 };
                let alpha = if case % 3 == 0 { 2 } else { 5 };
                let a: Vec<u16> = (0..n)
                    .map(|_| (b'a' + (next() % alpha) as u8) as u16)
                    .collect::<Vec<u16>>();
                let b: Vec<u16> = (0..m)
                    .map(|_| (b'a' + (next() % alpha) as u8) as u16)
                    .collect::<Vec<u16>>();
                let eq = |i: usize, j: usize| a.get(i) == b.get(j);
                let flat = myers_diff(cx, a.len(), b.len(), &eq)?;
                let lin = myers_diff_linear_core(cx, a.len(), b.len(), &eq)?;
                let (fa, fe, f_edits) = apply_edits(&a, &b, &flat);
                let (la, le, l_edits) = apply_edits(&a, &b, &lin);
                assert_eq!((fa, fe), (a.clone(), b.clone()));
                assert_eq!((la, le), (a, b));
                assert_eq!(l_edits, f_edits, "case {case} edit distance mismatch");
            }
            // Verify large asymmetric input (> MAX_FLAT_TRACE_D): all actual inserts precede expected delete.
            let big_a: Vec<u16> = vec![u16::from(b'a'); 2100];
            let big_b: Vec<u16> = vec![u16::from(b'b'); 1];
            let steps = myers_diff_units(cx, &big_a, &big_b)?;
            let (ra, re, edits) = apply_edits(&big_a, &big_b, &steps);
            assert_eq!((ra, re, edits), (big_a, big_b, 2101));
            // Reverse order (`steps[0]` is the final edit): the trailing `'b'` delete comes last.
            assert_eq!(steps.first().map(|e| e.0), Some(Op::Delete));
            assert!(
                steps
                    .get(1..)
                    .is_some_and(|rest| rest.iter().all(|e| e.0 == Op::Insert))
            );
            // Verify minimal edit distance above MAX_FLAT_TRACE_D with repeated tail tokens.
            let mut rep_a: Vec<u16> = vec![u16::from(b'x'); 1025];
            rep_a.extend("cacbbcacbcbaccccac".encode_utf16());
            let mut rep_b: Vec<u16> = vec![u16::from(b'y'); 1025];
            rep_b.extend("ccaacccbcbcbac".encode_utf16());
            let rep_steps = myers_diff_linear_core(cx, rep_a.len(), rep_b.len(), &|i, j| {
                rep_a.get(i) == rep_b.get(j)
            })?;
            let (rra, rrb, rep_edits) = apply_edits(&rep_a, &rep_b, &rep_steps);
            assert_eq!((rra, rrb, rep_edits), (rep_a, rep_b, 2060));
            Ok(())
        })
        .expect("diff test");
    }
}
