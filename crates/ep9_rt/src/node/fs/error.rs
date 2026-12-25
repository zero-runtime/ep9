//! The error of a failed file operation in node's form: libuv's code, number and text.
//!
//! ```text
//!  std::io::Error ─► the system's number ─► uv_of: (code, errno, text) ─► `CODE: text, syscall 'path'`
//!                                                                         errno, code, syscall, path
//! ```
//!
//! On unix `errno` is the system's number with a minus. On Windows libuv has numbers of its own,
//! and maps each Win32 error to a code (`uv_translate_sys_error`); a few operations have a rule of
//! their own (`src/win/fs.c`), which the callers in `fs.rs` name.

use std::io::Error;

use ep9_vm::{Cx, ErrorKind, Local, Throw};

/// A libuv error: its code, its number (node's `errno`), its text.
pub(super) type Uv = (&'static str, i32, &'static str);

/// One row: the code, the number on Linux, on macOS and in libuv on Windows, the text.
type Row = (&'static str, i32, i32, i32, &'static str);

const ROWS: [Row; 37] = [
    ("EPERM", 1, 1, -4048, "operation not permitted"),
    ("ENOENT", 2, 2, -4058, "no such file or directory"),
    ("EINTR", 4, 4, -4072, "interrupted system call"),
    ("EIO", 5, 5, -4070, "i/o error"),
    ("ENXIO", 6, 6, -4033, "no such device or address"),
    ("E2BIG", 7, 7, -4093, "argument list too long"),
    ("EBADF", 9, 9, -4083, "bad file descriptor"),
    ("EAGAIN", 11, 35, -4088, "resource temporarily unavailable"),
    ("ENOMEM", 12, 12, -4057, "not enough memory"),
    ("EACCES", 13, 13, -4092, "permission denied"),
    (
        "EFAULT",
        14,
        14,
        -4074,
        "bad address in system call argument",
    ),
    ("EBUSY", 16, 16, -4082, "resource busy or locked"),
    ("EEXIST", 17, 17, -4075, "file already exists"),
    ("EXDEV", 18, 18, -4037, "cross-device link not permitted"),
    ("ENODEV", 19, 19, -4059, "no such device"),
    ("ENOTDIR", 20, 20, -4052, "not a directory"),
    ("EISDIR", 21, 21, -4068, "illegal operation on a directory"),
    ("EINVAL", 22, 22, -4071, "invalid argument"),
    ("ENFILE", 23, 23, -4061, "file table overflow"),
    ("EMFILE", 24, 24, -4066, "too many open files"),
    ("ENOTTY", 25, 25, -4029, "inappropriate ioctl for device"),
    ("ETXTBSY", 26, 26, -4039, "text file is busy"),
    ("EFBIG", 27, 27, -4036, "file too large"),
    ("ENOSPC", 28, 28, -4055, "no space left on device"),
    ("ESPIPE", 29, 29, -4041, "invalid seek"),
    ("EROFS", 30, 30, -4043, "read-only file system"),
    ("EMLINK", 31, 31, -4032, "too many links"),
    ("EPIPE", 32, 32, -4047, "broken pipe"),
    ("ENAMETOOLONG", 36, 63, -4064, "name too long"),
    ("ENOSYS", 38, 78, -4054, "function not implemented"),
    ("ENOTEMPTY", 39, 66, -4051, "directory not empty"),
    (
        "ELOOP",
        40,
        62,
        -4067,
        "too many symbolic links encountered",
    ),
    (
        "EOVERFLOW",
        75,
        84,
        -4026,
        "value too large for defined data type",
    ),
    (
        "ENOTSUP",
        95,
        45,
        -4049,
        "operation not supported on socket",
    ),
    ("EILSEQ", 84, 92, -4027, "illegal byte sequence"),
    ("ECANCELED", 125, 89, -4081, "operation canceled"),
    ("UNKNOWN", i32::MAX, i32::MAX, -4094, "unknown error"),
];

/// The code that libuv gives a Win32 error (`src/win/error.c`, the errors of files).
fn code_of_win32(n: i32) -> &'static str {
    match n {
        1 => "EISDIR",
        2 | 3 | 15 | 123 | 126 | 161 | 203 | 267 | 4392 => "ENOENT",
        4 => "EMFILE",
        5 | 1314 => "EPERM",
        6 | 1004 => "EBADF",
        8 | 14 => "ENOMEM",
        13 | 87 | 1464 => "EINVAL",
        17 => "EXDEV",
        19 => "EROFS",
        32 | 33 | 231 => "EBUSY",
        39 | 82 | 112 | 277 | 1100 => "ENOSPC",
        50 => "ENOTSUP",
        80 | 183 => "EEXIST",
        145 => "ENOTEMPTY",
        206 => "ENAMETOOLONG",
        230 | 232 | 233 => "EPIPE",
        740 | 998 | 1920 => "EACCES",
        995 => "ECANCELED",
        1921 => "ELOOP",
        23 | 1106 | 1111 | 1117 | 1129 | 1166 | 1167 => "EIO",
        _ => "UNKNOWN",
    }
}

/// The libuv error with the code `code`.
pub(super) fn uv(code: &str) -> Uv {
    let row = ROWS.iter().find(|r| r.0 == code);
    let (code, linux, mac, win, text) =
        row.copied()
            .unwrap_or(("UNKNOWN", i32::MAX, i32::MAX, -4094, "unknown error"));
    let errno = if cfg!(windows) {
        win
    } else if cfg!(target_os = "macos") {
        -mac
    } else {
        -linux
    };
    (code, errno, text)
}

/// The libuv error of an I/O error.
pub(super) fn uv_of(e: &Error) -> Uv {
    use std::io::ErrorKind as K;
    let Some(n) = e.raw_os_error() else {
        // An error that Rust made itself.
        return uv(match e.kind() {
            K::NotFound => "ENOENT",
            K::InvalidInput => "EINVAL",
            K::Unsupported => "ENOTSUP",
            _ => "EIO",
        });
    };
    if cfg!(windows) {
        return uv(code_of_win32(n));
    }
    let mac = cfg!(target_os = "macos");
    let row = ROWS.iter().find(|r| n == if mac { r.2 } else { r.1 });
    match row {
        Some(r) => (r.0, -n, r.4),
        None => ("UNKNOWN", -n, "unknown error"),
    }
}

/// Throws node's `UVException`: `uv` in `syscall`, on `path` if there is one.
pub(super) fn throw_uv(cx: &mut Cx<'_>, uv: Uv, syscall: &str, path: Option<&str>) -> Throw {
    let rest = [
        ("code", Some(uv.0)),
        ("syscall", Some(syscall)),
        ("path", path),
    ];
    throw_with(cx, uv, syscall, path, rest)
}

/// The error of a call with two paths (`rename`, `link`): `CODE: text, syscall 'path' -> 'dest'`.
pub(super) fn throw_uv_pair(
    cx: &mut Cx<'_>,
    uv: Uv,
    syscall: &str,
    path: &str,
    dest: &str,
) -> Throw {
    let rest = [
        ("code", Some(uv.0)),
        ("syscall", Some(syscall)),
        ("path", Some(path)),
        ("dest", Some(dest)),
    ];
    let msg = format!("{}: {}, {syscall} '{path}' -> '{dest}'", uv.0, uv.2);
    throw_text(cx, &msg, uv.1, rest)
}

/// The error of a step of `fs.cpSync` that node's binding does with the C++ library
/// (`ThrowStdErrException`): `CODE, text 'path'`, and a number with no minus.
pub(super) fn throw_cp(cx: &mut Cx<'_>, uv: Uv, syscall: &str, path: &str) -> Throw {
    let (code, errno, text) = library(uv);
    let rest = [
        ("code", Some(code)),
        ("path", Some(path)),
        ("syscall", Some(syscall)),
    ];
    throw_text(cx, &format!("{code}, {text} '{path}'"), errno.abs(), rest)
}

/// The same error as the JS part of node makes it (`fs.writeSync`): the code is the last property.
pub(super) fn throw_uv_of_js(cx: &mut Cx<'_>, uv: Uv, syscall: &str) -> Throw {
    let rest = [
        ("syscall", Some(syscall)),
        ("code", Some(uv.0)),
        ("path", None),
    ];
    throw_with(cx, uv, syscall, None, rest)
}

/// The error of `fs.rmSync`, which is not one of libuv: node's binding removes with the C++ library.
/// Its number has no minus, and its text has another form.
pub(super) fn throw_rm(cx: &mut Cx<'_>, uv: Uv, path: &str) -> Throw {
    let (code, errno, text) = library(uv);
    let rest = [
        ("code", Some(code)),
        ("path", Some(path)),
        ("syscall", Some("rm")),
    ];
    let msg = format!("{code}, {text}: '{path}'");
    throw_text(cx, &msg, errno.abs(), rest)
}

/// The code, the number and the text that the C++ library has for an error.
fn library((code, errno, text): Uv) -> Uv {
    // (the C numbers of Windows, where a file that is in use is "Permission denied" too)
    match code {
        "EPERM" | "EACCES" | "EBUSY" if cfg!(windows) => ("EPERM", 1, "Permission denied"),
        "EACCES" => (code, errno, "Permission denied"),
        "EPERM" => (code, errno, "Operation not permitted"),
        "ENOTEMPTY" => (
            code,
            if cfg!(windows) { 41 } else { errno },
            "Directory not empty",
        ),
        "ENOTDIR" => (code, errno, "Not a directory"),
        "EEXIST" => (code, errno, "File exists"),
        "ENOENT" => (code, errno, "No such file or directory"),
        _ => (code, errno, text),
    }
}

fn throw_with(
    cx: &mut Cx<'_>,
    (code, errno, text): Uv,
    syscall: &str,
    path: Option<&str>,
    rest: [(&str, Option<&str>); 3],
) -> Throw {
    let mut msg = format!("{code}: {text}, {syscall}");
    if let Some(p) = path {
        msg.extend([" '", p, "'"]);
    }
    throw_text(cx, &msg, errno, rest)
}

/// Throws an `Error` with the text `msg`, the property `errno` and then those of `rest`.
fn throw_text<const N: usize>(
    cx: &mut Cx<'_>,
    msg: &str,
    errno: i32,
    rest: [(&str, Option<&str>); N],
) -> Throw {
    let t = cx.throw_error(ErrorKind::Error, msg);
    let err = match cx.catch_exception(t) {
        Ok(v) => v,
        Err(t) => return t,
    };
    if let Some(o) = err.as_object() {
        let _ = cx.set(o, "errno", Local::int32(errno), false);
        for (key, v) in rest {
            if let Some(v) = v
                && let Ok(v) = cx.new_string(v)
            {
                let _ = cx.set(o, key, v, false);
            }
        }
    }
    cx.throw(err)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::*;

    /// Each code has one row, and the rows of a system do not share a number.
    #[test]
    fn the_rows_are_distinct() {
        for (i, a) in ROWS.iter().enumerate() {
            for b in ROWS.iter().skip(i + 1) {
                assert!(
                    a.0 != b.0 && a.1 != b.1 && a.2 != b.2 && a.3 != b.3,
                    "{a:?} {b:?}"
                );
            }
        }
        for n in 0..12_000 {
            let code = code_of_win32(n);
            assert!(ROWS.iter().any(|r| r.0 == code), "{n} {code}");
        }
    }

    #[test]
    fn the_codes_of_this_system() {
        let e = std::fs::read("a file that is not there").expect_err("no file");
        let (code, errno, text) = uv_of(&e);
        let n = if cfg!(windows) { -4058 } else { -2 };
        assert_eq!(
            (code, errno, text),
            ("ENOENT", n, "no such file or directory")
        );
        assert_eq!(uv("EISDIR").0, "EISDIR");
        assert_eq!(uv("no code").0, "UNKNOWN");
        assert_eq!(
            uv_of(&Error::from(std::io::ErrorKind::InvalidInput)).0,
            "EINVAL"
        );
    }
}
