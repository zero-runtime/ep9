//! The win32 rules of `node:path` (lane L5 design section 8, stage 3: "posix; win32 on
//! Windows"): `path.win32` on every platform, and `node:path` itself on Windows. The functions
//! take the same steps as node 24's `lib/path.js` (MIT, Joyent and the node contributors),
//! so that ep9 gives node's results, in the odd cases too: a drive (`C:`) or a UNC
//! root (`\\server\share`), both separators (`\` and `/`), the reserved device names (`CON`,
//! `COM1:`, ...) and the `.\` guard of CVE-2024-36139.
//!
//! The text is UTF-8: every separator, drive letter, `:` and `.` is ASCII, so a byte offset of
//! one of them is a char boundary, and a byte scan finds what node's UTF-16 scan finds.
//! `relative` compares case-folded text, so it works on UTF-16 units, as node does.
//!
//! Copyright Joyent, Inc. and other Node contributors (the header of node's `lib/path.js`; MIT:
//! `THIRD-PARTY-LICENSE`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_builtins::string::to_lowercase;

/// The byte at `i`, or 0 past the end (0 is not a separator, a letter, `:` or `.`: the
/// comparisons of node's `NaN` past the end are all false, and so are these).
fn at(b: &[u8], i: usize) -> u8 {
    b.get(i).copied().unwrap_or(0)
}

/// `s.slice(a, e)` for byte offsets on char boundaries (an empty text if `a >= e`).
fn sl(s: &str, a: usize, e: usize) -> &str {
    let e = e.min(s.len());
    s.get(a.min(e)..e).unwrap_or_default()
}

fn is_sep(b: u8) -> bool {
    b == b'/' || b == b'\\'
}

fn is_drive_letter(b: u8) -> bool {
    b.is_ascii_alphabetic()
}

const RESERVED: [&str; 28] = [
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

/// node's `isWindowsReservedName(path, colonIndex)`: the text before the colon (`colon`, a
/// byte offset) is a reserved device name, case ignored. With no colon node takes
/// `path.slice(0, -1)`: all but the last UTF-16 unit.
fn reserved(path: &str, colon: Option<usize>) -> bool {
    let device = match colon {
        Some(c) => sl(path, 0, c),
        None => {
            let Some(last) = path.chars().next_back() else {
                return false;
            };
            if last.len_utf16() == 2 {
                // node keeps half of a surrogate pair: no name in the list ends so.
                return false;
            }
            sl(path, 0, path.len() - last.len_utf8())
        }
    };
    let upper = device.to_uppercase();
    RESERVED.contains(&upper.as_str())
}

/// The `\\server\share` scan of node's win32 rules, on a path that starts with 2 separators:
/// `(first, last, j)`: the server is `b[2..first]`, the share is `b[last..j]` (not empty; `j`
/// is the end or a separator). `None` if there is no server and share.
fn unc_scan(b: &[u8]) -> Option<(usize, usize, usize)> {
    let len = b.len();
    let mut j = 2;
    while j < len && !is_sep(at(b, j)) {
        j += 1;
    }
    if j >= len || j == 2 {
        return None;
    }
    let first = j;
    while j < len && is_sep(at(b, j)) {
        j += 1;
    }
    if j >= len || j == first {
        return None;
    }
    let last = j;
    while j < len && !is_sep(at(b, j)) {
        j += 1;
    }
    Some((first, last, j))
}

/// node's `normalizeString(path, allowAboveRoot, '\\', isPathSeparator)`: the segments with
/// `.` and empty segments dropped and `..` applied, joined by `\`. A `..` drops the segment
/// before it; with none before it, it stays if `above_root`.
fn normal_tail(path: &str, above_root: bool) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if above_root {
                    out.push("..");
                }
            }
            s => out.push(s),
        }
    }
    out.join("\\")
}

/// Where `win32.resolve` gets the process state: `process.cwd()`, the drive cwd of
/// `process.env['=C:']` (set by Windows shells), and whether this is Windows (node's fast path
/// gives the cwd with `/` made `\` only off Windows).
pub(crate) struct Cwd<'a> {
    pub(crate) cwd: &'a str,
    pub(crate) drive_cwd: &'a dyn Fn(&str) -> Option<String>,
    pub(crate) windows: bool,
}

/// `path.win32.resolve(...parts)`.
pub(crate) fn resolve(parts: &[String], cx: &Cwd<'_>) -> String {
    let mut device = String::new();
    let mut tail = String::new();
    let mut absolute = false;
    // `k` is node's `i + 1`: `k == 0` is node's `i == -1` (the cwd).
    for k in (0..=parts.len()).rev() {
        let path: String = if let Some(p) = k.checked_sub(1).and_then(|i| parts.get(i)) {
            if p.is_empty() {
                continue;
            }
            p.clone()
        } else if device.is_empty() {
            let cwd = cx.cwd;
            let only_dot =
                parts.len() == 1 && parts.first().is_some_and(|p| p.is_empty() || p == ".");
            if parts.is_empty() || (only_dot && is_sep(at(cwd.as_bytes(), 0))) {
                return if cx.windows {
                    cwd.to_string()
                } else {
                    cwd.replace('/', "\\")
                };
            }
            cwd.to_string()
        } else {
            // The drive's own cwd, else the process cwd; the drive root if that is on
            // another drive.
            let p = (cx.drive_cwd)(&device)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| cx.cwd.to_string());
            if to_lowercase(sl(&p, 0, 2)) != to_lowercase(&device) && at(p.as_bytes(), 2) == b'\\' {
                format!("{device}\\")
            } else {
                p
            }
        };
        let b = path.as_bytes();
        let len = b.len();
        let mut root_end = 0;
        let mut dev = String::new();
        let mut is_abs = false;
        let code = at(b, 0);
        if len == 1 {
            if is_sep(code) {
                root_end = 1;
                is_abs = true;
            }
        } else if is_sep(code) {
            is_abs = true;
            if is_sep(at(b, 1)) {
                if let Some((first, last, j)) = unc_scan(b) {
                    let server = sl(&path, 2, first);
                    if server != "." && server != "?" {
                        dev = format!("\\\\{server}\\{}", sl(&path, last, j));
                        root_end = j;
                    } else {
                        dev = format!("\\\\{server}");
                        root_end = 4;
                    }
                }
            } else {
                root_end = 1;
            }
        } else if is_drive_letter(code) && at(b, 1) == b':' {
            dev = sl(&path, 0, 2).to_string();
            root_end = 2;
            if len > 2 && is_sep(at(b, 2)) {
                is_abs = true;
                root_end = 3;
            }
        }
        if !dev.is_empty() {
            if device.is_empty() {
                device = dev;
            } else if to_lowercase(&dev) != to_lowercase(&device) {
                // Another device: this part does not apply.
                continue;
            }
        }
        if absolute {
            if !device.is_empty() {
                break;
            }
        } else {
            tail = format!("{}\\{tail}", sl(&path, root_end, len));
            absolute = is_abs;
            if is_abs && !device.is_empty() {
                break;
            }
        }
    }
    let t = normal_tail(&tail, !absolute);
    if absolute {
        format!("{device}\\{t}")
    } else {
        let s = format!("{device}{t}");
        if s.is_empty() { ".".to_string() } else { s }
    }
}

/// `path.win32.normalize(p)`.
pub(crate) fn normalize(p: &str) -> String {
    let b = p.as_bytes();
    let len = b.len();
    if len == 0 {
        return ".".to_string();
    }
    let code = at(b, 0);
    if len == 1 {
        return if code == b'/' {
            "\\".to_string()
        } else {
            p.to_string()
        };
    }
    let mut root_end = 0;
    let mut device: Option<String> = None;
    let mut is_abs = false;
    if is_sep(code) {
        is_abs = true;
        if is_sep(at(b, 1)) {
            if let Some((first, last, j)) = unc_scan(b) {
                let server = sl(p, 2, first);
                if server == "." || server == "?" {
                    // A device root (`\\.\PHYSICALDRIVE0`); `\\?\COM1:` keeps the device name.
                    let possible = p.find(':').map_or("", |c| sl(p, 4, c + 1));
                    if !possible.is_empty() && reserved(possible, Some(possible.len() - 1)) {
                        device = Some(format!("\\\\?\\{possible}"));
                        root_end = 4 + possible.len();
                    } else {
                        device = Some(format!("\\\\{server}"));
                        root_end = 4;
                    }
                } else if j == len {
                    // A UNC root only.
                    return format!("\\\\{server}\\{}\\", sl(p, last, len));
                } else {
                    device = Some(format!("\\\\{server}\\{}", sl(p, last, j)));
                    root_end = j;
                }
            }
        } else {
            root_end = 1;
        }
    } else if let Some(c) = p.find(':').filter(|&c| c > 0) {
        if is_drive_letter(code) && c == 1 {
            device = Some(sl(p, 0, 2).to_string());
            root_end = 2;
            if len > 2 && is_sep(at(b, 2)) {
                is_abs = true;
                root_end = 3;
            }
        } else if reserved(p, Some(c)) {
            device = Some(sl(p, 0, c + 1).to_string());
            root_end = c + 1;
        }
    }
    let mut tail = if root_end < len {
        normal_tail(sl(p, root_end, len), !is_abs)
    } else {
        String::new()
    };
    if tail.is_empty() && !is_abs {
        tail = ".".to_string();
    }
    if !tail.is_empty() && is_sep(at(b, len - 1)) {
        tail.push('\\');
    }
    if !is_abs && device.is_none() && p.contains(':') {
        // CVE-2024-36139: a relative tail must not read as a drive path.
        let tb = tail.as_bytes();
        if is_drive_letter(at(tb, 0)) && at(tb, 1) == b':' {
            return format!(".\\{tail}");
        }
        for (i, _) in p.match_indices(':') {
            if i == len - 1 || is_sep(at(b, i + 1)) {
                return format!(".\\{tail}");
            }
        }
    }
    if reserved(p, p.find(':')) {
        return format!(".\\{}{tail}", device.as_deref().unwrap_or_default());
    }
    match device {
        None if is_abs => format!("\\{tail}"),
        None => tail,
        Some(d) if is_abs => format!("{d}\\{tail}"),
        Some(d) => format!("{d}{tail}"),
    }
}

/// `path.win32.isAbsolute(p)`.
pub(crate) fn is_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    let code = at(b, 0);
    !b.is_empty()
        && (is_sep(code)
            || (b.len() > 2 && is_drive_letter(code) && at(b, 1) == b':' && is_sep(at(b, 2))))
}

/// `path.win32.join(...parts)`.
pub(crate) fn join(parts: &[String]) -> String {
    let path: Vec<&str> = parts
        .iter()
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .collect();
    let Some(first) = path.first() else {
        return ".".to_string();
    };
    let mut joined = path.join("\\");
    // A joined path must not start with 2 separators (normalize would read a UNC root), unless
    // the first part starts with exactly 2 and then a non-separator: a UNC path meant so.
    let fb = first.as_bytes();
    let mut needs_replace = true;
    let mut slashes = 0;
    if is_sep(at(fb, 0)) {
        slashes += 1;
        if fb.len() > 1 && is_sep(at(fb, 1)) {
            slashes += 1;
            if fb.len() > 2 {
                if is_sep(at(fb, 2)) {
                    slashes += 1;
                } else {
                    needs_replace = false;
                }
            }
        }
    }
    if needs_replace {
        let jb = joined.as_bytes();
        while slashes < jb.len() && is_sep(at(jb, slashes)) {
            slashes += 1;
        }
        if slashes >= 2 {
            joined = format!("\\{}", sl(&joined, slashes, joined.len()));
        }
    }
    // A part with a reserved device name before a colon: no normalization.
    let has_reserved = joined
        .split('\\')
        .filter(|s| !s.is_empty())
        .any(|part| part.find(':').is_some_and(|c| reserved(part, Some(c))));
    if has_reserved {
        return joined.replace('/', "\\");
    }
    normalize(&joined)
}

fn g16(v: &[u16], i: usize) -> u16 {
    v.get(i).copied().unwrap_or(0)
}

fn s16(v: &[u16], a: usize, e: usize) -> String {
    let e = e.min(v.len());
    String::from_utf16_lossy(v.get(a.min(e)..e).unwrap_or_default())
}

/// `path.win32.relative(from, to)` (both resolved first; case is ignored).
pub(crate) fn relative(from: &str, to: &str, cx: &Cwd<'_>) -> String {
    if from == to {
        return String::new();
    }
    let from_orig = resolve(&[from.to_string()], cx);
    let to_orig = resolve(&[to.to_string()], cx);
    if from_orig == to_orig {
        return String::new();
    }
    let from_low = to_lowercase(&from_orig);
    let to_low = to_lowercase(&to_orig);
    if from_low == to_low {
        return String::new();
    }
    let u = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let (fo, tor, f, t) = (u(&from_orig), u(&to_orig), u(&from_low), u(&to_low));
    if fo.len() != f.len() || tor.len() != t.len() {
        // The case fold changed a length: compare whole segments.
        let mut fs: Vec<&str> = from_orig.split('\\').collect();
        if fs.last() == Some(&"") {
            fs.pop();
        }
        let mut ts: Vec<&str> = to_orig.split('\\').collect();
        if ts.last() == Some(&"") {
            ts.pop();
        }
        let length = fs.len().min(ts.len());
        let i = fs
            .iter()
            .zip(ts.iter())
            .take_while(|(a, b)| to_lowercase(a) == to_lowercase(b))
            .count();
        let rest = ts.get(i..).unwrap_or_default().join("\\");
        if i == 0 {
            return to_orig;
        }
        if i == length {
            if ts.len() > length {
                return rest;
            }
            if fs.len() > length {
                return format!("{}..", "..\\".repeat(fs.len() - 1 - i));
            }
            return String::new();
        }
        return format!("{}{rest}", "..\\".repeat(fs.len() - i));
    }
    const BS: u16 = b'\\' as u16;
    let mut from_start = 0;
    while from_start < f.len() && g16(&f, from_start) == BS {
        from_start += 1;
    }
    let mut from_end = f.len();
    while from_end > from_start + 1 && g16(&f, from_end - 1) == BS {
        from_end -= 1;
    }
    let from_len = from_end - from_start;
    let mut to_start = 0;
    while to_start < t.len() && g16(&t, to_start) == BS {
        to_start += 1;
    }
    let mut to_end = t.len();
    while to_end > to_start + 1 && g16(&t, to_end - 1) == BS {
        to_end -= 1;
    }
    let to_len = to_end - to_start;
    let length = from_len.min(to_len);
    let mut last_common: Option<usize> = None;
    let mut i = 0;
    while i < length {
        let c = g16(&f, from_start + i);
        if c != g16(&t, to_start + i) {
            break;
        }
        if c == BS {
            last_common = Some(i);
        }
        i += 1;
    }
    let last_common = if i == length {
        if to_len > length {
            if g16(&t, to_start + i) == BS {
                // `from` is the base of `to`.
                return s16(&tor, to_start + i + 1, tor.len());
            }
            if i == 2 {
                // `from` is the drive root.
                return s16(&tor, to_start + i, tor.len());
            }
        }
        let mut lc = last_common;
        if from_len > length {
            if g16(&f, from_start + i) == BS {
                // `to` is the base of `from`.
                lc = Some(i);
            } else if i == 2 {
                // `to` is the drive root.
                lc = Some(3);
            }
        }
        lc.unwrap_or(0)
    } else {
        match last_common {
            Some(lc) => lc,
            // No common separator: the original `to`.
            None => return to_orig,
        }
    };
    let mut out = String::new();
    for k in (from_start + last_common + 1)..=from_end {
        if k == from_end || g16(&f, k) == BS {
            out.push_str(if out.is_empty() { ".." } else { "\\.." });
        }
    }
    let mut start = to_start + last_common;
    if !out.is_empty() {
        return format!("{out}{}", s16(&tor, start, to_end));
    }
    if g16(&tor, start) == BS {
        start += 1;
    }
    s16(&tor, start, to_end)
}

/// `path.win32.toNamespacedPath(p)` for a string `p`: the `\\?\` form of a drive or UNC path.
pub(crate) fn to_namespaced_path(p: &str, cx: &Cwd<'_>) -> String {
    if p.is_empty() {
        return String::new();
    }
    let r = resolve(&[p.to_string()], cx);
    if r.encode_utf16().count() <= 2 {
        return p.to_string();
    }
    let b = r.as_bytes();
    if at(b, 0) == b'\\' {
        if at(b, 1) == b'\\' && at(b, 2) != b'?' && at(b, 2) != b'.' {
            return format!("\\\\?\\UNC\\{}", sl(&r, 2, r.len()));
        }
    } else if is_drive_letter(at(b, 0)) && at(b, 1) == b':' && at(b, 2) == b'\\' {
        return format!("\\\\?\\{r}");
    }
    r
}

/// `path.win32.dirname(p)`.
pub(crate) fn dirname(p: &str) -> String {
    let b = p.as_bytes();
    let len = b.len();
    if len == 0 {
        return ".".to_string();
    }
    let code = at(b, 0);
    if len == 1 {
        return if is_sep(code) {
            p.to_string()
        } else {
            ".".to_string()
        };
    }
    let mut root_end: Option<usize> = None;
    let mut offset = 0;
    if is_sep(code) {
        root_end = Some(1);
        offset = 1;
        if is_sep(at(b, 1))
            && let Some((_, _, j)) = unc_scan(b)
        {
            if j == len {
                // A UNC root only.
                return p.to_string();
            }
            // The separator after the UNC root is part of the root.
            root_end = Some(j + 1);
            offset = j + 1;
        }
    } else if is_drive_letter(code) && at(b, 1) == b':' {
        let r = if len > 2 && is_sep(at(b, 2)) { 3 } else { 2 };
        root_end = Some(r);
        offset = r;
    }
    let mut end = None;
    let mut matched_slash = true;
    for i in (offset..len).rev() {
        if is_sep(at(b, i)) {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end.or(root_end) {
        Some(e) => sl(p, 0, e).to_string(),
        None => ".".to_string(),
    }
}

/// `path.win32.basename(p, suffix)`.
pub(crate) fn basename(p: &str, suffix: Option<&str>) -> String {
    let b = p.as_bytes();
    let mut start = 0;
    let mut matched_slash = true;
    if b.len() >= 2 && is_drive_letter(at(b, 0)) && at(b, 1) == b':' {
        start = 2;
    }
    if let Some(sfx) =
        suffix.filter(|s| !s.is_empty() && s.encode_utf16().count() <= p.encode_utf16().count())
    {
        if sfx == p {
            return String::new();
        }
        let sb = sfx.as_bytes();
        // The suffix bytes still to match, from its end.
        let mut ext_left = Some(sb.len());
        let mut end: Option<usize> = None;
        let mut first_non_slash_end: Option<usize> = None;
        for i in (start..b.len()).rev() {
            let c = at(b, i);
            if is_sep(c) {
                if !matched_slash {
                    start = i + 1;
                    break;
                }
            } else {
                if first_non_slash_end.is_none() {
                    matched_slash = false;
                    first_non_slash_end = Some(i + 1);
                }
                if let Some(n) = ext_left.filter(|&n| n > 0) {
                    if c == at(sb, n - 1) {
                        ext_left = Some(n - 1);
                        if n == 1 {
                            end = Some(i);
                        }
                    } else {
                        ext_left = None;
                        end = first_non_slash_end;
                    }
                }
            }
        }
        let end = match end {
            Some(e) if e == start => first_non_slash_end.unwrap_or(b.len()),
            Some(e) => e,
            None => b.len(),
        };
        return sl(p, start, end).to_string();
    }
    let mut end = None;
    for i in (start..b.len()).rev() {
        if is_sep(at(b, i)) {
            if !matched_slash {
                start = i + 1;
                break;
            }
        } else if end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        }
    }
    match end {
        Some(e) => sl(p, start, e).to_string(),
        None => String::new(),
    }
}

/// The scan of `extname` and `parse` from `root` (the end of the root): `(start_part,
/// start_dot, end)` of the last segment (`end` is `None` if it has no non-separator).
fn last_part(b: &[u8], root: usize) -> (usize, Option<usize>, Option<usize>, i8) {
    let mut start_dot = None;
    let mut start_part = root;
    let mut end = None;
    let mut matched_slash = true;
    // node's `preDotState`: 0 none seen, 1 dots before the dot, -1 a non-dot before it.
    let mut pre_dot: i8 = 0;
    for i in (root..b.len()).rev() {
        let c = at(b, i);
        if is_sep(c) {
            if !matched_slash {
                start_part = i + 1;
                break;
            }
            continue;
        }
        if end.is_none() {
            matched_slash = false;
            end = Some(i + 1);
        }
        if c == b'.' {
            if start_dot.is_none() {
                start_dot = Some(i);
            } else if pre_dot != 1 {
                pre_dot = 1;
            }
        } else if start_dot.is_some() {
            pre_dot = -1;
        }
    }
    (start_part, start_dot, end, pre_dot)
}

/// No extension: no dot, a dot only at the start of the segment, or the segment `..`.
fn no_ext(start_part: usize, start_dot: Option<usize>, end: usize, pre_dot: i8) -> Option<usize> {
    let dot = start_dot?;
    if pre_dot == 0 || (pre_dot == 1 && dot + 1 == end && dot == start_part + 1) {
        return None;
    }
    Some(dot)
}

/// `path.win32.extname(p)`.
pub(crate) fn extname(p: &str) -> String {
    let b = p.as_bytes();
    let start = if b.len() >= 2 && at(b, 1) == b':' && is_drive_letter(at(b, 0)) {
        2
    } else {
        0
    };
    let (start_part, start_dot, end, pre_dot) = last_part(b, start);
    match end.and_then(|e| Some((no_ext(start_part, start_dot, e, pre_dot)?, e))) {
        Some((dot, e)) => sl(p, dot, e).to_string(),
        None => String::new(),
    }
}

/// `path.win32.parse(p)`: root, dir, base, ext, name.
pub(crate) fn parse(p: &str) -> [String; 5] {
    let b = p.as_bytes();
    let len = b.len();
    if len == 0 {
        return Default::default();
    }
    let code = at(b, 0);
    if len == 1 {
        if is_sep(code) {
            return [
                p.into(),
                p.into(),
                String::new(),
                String::new(),
                String::new(),
            ];
        }
        return [
            String::new(),
            String::new(),
            p.into(),
            String::new(),
            p.into(),
        ];
    }
    let mut root_end = 0;
    if is_sep(code) {
        root_end = 1;
        if is_sep(at(b, 1))
            && let Some((_, _, j)) = unc_scan(b)
        {
            root_end = if j == len { j } else { j + 1 };
        }
    } else if is_drive_letter(code) && at(b, 1) == b':' {
        if len <= 2 || (len == 3 && is_sep(at(b, 2))) {
            return [
                p.into(),
                p.into(),
                String::new(),
                String::new(),
                String::new(),
            ];
        }
        root_end = if is_sep(at(b, 2)) { 3 } else { 2 };
    }
    let root = sl(p, 0, root_end).to_string();
    let (start_part, start_dot, end, pre_dot) = last_part(b, root_end);
    let (mut base, mut ext, mut name) = (String::new(), String::new(), String::new());
    if let Some(e) = end {
        base = sl(p, start_part, e).to_string();
        match no_ext(start_part, start_dot, e, pre_dot) {
            None => name = base.clone(),
            Some(dot) => {
                name = sl(p, start_part, dot).to_string();
                ext = sl(p, dot, e).to_string();
            }
        }
    }
    let dir = if start_part > 0 && start_part != root_end {
        sl(p, 0, start_part - 1).to_string()
    } else {
        root.clone()
    };
    [root, dir, base, ext, name]
}

/// node's `posixCwd()` on Windows: the cwd with `\` made `/`, from its first `/` (the drive
/// dropped), so that `path.posix.resolve` gives a posix path there too.
pub(crate) fn posix_cwd(cwd: &str) -> String {
    let s = cwd.replace('\\', "/");
    match s.find('/') {
        Some(i) => sl(&s, i, s.len()).to_string(),
        // node's `slice(-1)`: the last UTF-16 unit.
        None => s.chars().next_back().map(String::from).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests;
