//! The win32 rules against node: the tables are the results of node v24.22.2 (M: a script
//! that calls `path.win32` on the Mac, with `process.cwd` replaced by each cwd of the table;
//! `path.win32` is pure apart from the cwd). The e2e program `node/path_win32.js` checks the
//! cwd-free forms against node 24.22.1 on the VM and on Windows.

use super::*;

fn cwd_of(cwd: &str) -> Cwd<'_> {
    Cwd {
        cwd,
        drive_cwd: &|_| None,
        windows: false,
    }
}

#[test]
fn one_argument_rules_give_node_results() {
    for &(p, norm, abs, dir, base, ext) in cases::ONE {
        assert_eq!(normalize(p), norm, "normalize {p:?}");
        assert_eq!(is_absolute(p), abs, "isAbsolute {p:?}");
        assert_eq!(dirname(p), dir, "dirname {p:?}");
        assert_eq!(basename(p, None), base, "basename {p:?}");
        assert_eq!(extname(p), ext, "extname {p:?}");
    }
    for &(p, want) in cases::PARSE {
        assert_eq!(parse(p), want.map(String::from), "parse {p:?}");
    }
    for &(p, sfx, want) in cases::SUFFIX {
        assert_eq!(basename(p, Some(sfx)), want, "basename {p:?} {sfx:?}");
    }
    for &(parts, want) in cases::JOIN {
        let parts: Vec<String> = parts.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(join(&parts), want, "join {parts:?}");
    }
}

#[test]
fn cwd_rules_give_node_results() {
    for &(cwd, parts, want) in cases::RESOLVE {
        let parts: Vec<String> = parts.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(
            resolve(&parts, &cwd_of(cwd)),
            want,
            "resolve {parts:?} from {cwd:?}"
        );
    }
    for &(cwd, from, to, want) in cases::RELATIVE {
        assert_eq!(
            relative(from, to, &cwd_of(cwd)),
            want,
            "relative {from:?} {to:?} from {cwd:?}"
        );
    }
    for &(cwd, p, want) in cases::NAMESPACED {
        assert_eq!(
            to_namespaced_path(p, &cwd_of(cwd)),
            want,
            "toNamespacedPath {p:?} from {cwd:?}"
        );
    }
}

/// A drive-relative path (`C:a`) takes the drive's own cwd (`process.env['=C:']`), and the
/// drive root if that cwd is on another drive; node's fast path keeps a Windows cwd as it is.
#[test]
fn drive_cwd_and_the_windows_cwd() {
    let drive = |d: &str| (d.eq_ignore_ascii_case("C:")).then(|| r"C:\dc".to_string());
    let c = Cwd {
        cwd: r"D:\w",
        drive_cwd: &drive,
        windows: true,
    };
    let r = |parts: &[&str]| {
        resolve(
            &parts.iter().map(|s| (*s).to_string()).collect::<Vec<_>>(),
            &c,
        )
    };
    assert_eq!(r(&["C:a"]), r"C:\dc\a");
    assert_eq!(r(&["c:a"]), r"c:\dc\a");
    assert_eq!(r(&["E:a"]), r"E:\a");
    assert_eq!(r(&["D:a"]), r"D:\w\a");
    assert_eq!(r(&[]), r"D:\w");
    let slash = Cwd {
        cwd: "/w/x",
        drive_cwd: &|_| None,
        windows: true,
    };
    assert_eq!(resolve(&[], &slash), "/w/x");
    assert_eq!(resolve(&[], &cwd_of("/w/x")), r"\w\x");
    assert_eq!(posix_cwd(r"D:\a\b"), "/a/b");
    assert_eq!(posix_cwd(r"D:\"), "/");
    assert_eq!(posix_cwd(r"\\srv\sh\x"), "//srv/sh/x");
    assert_eq!(posix_cwd("D:"), ":");
}

#[rustfmt::skip]
mod cases {
/// (path, normalize, isAbsolute, dirname, basename, extname)
pub(super) const ONE: &[(&str, &str, bool, &str, &str, &str)] = &[
    ("", ".", false, ".", "", ""),
    (".", ".", false, ".", ".", ""),
    ("..", "..", false, ".", "..", ""),
    ("/", "\\", true, "/", "", ""),
    ("\\", "\\", true, "\\", "", ""),
    ("//", "\\", true, "/", "", ""),
    ("\\\\", "\\", true, "\\", "", ""),
    ("///", "\\", true, "/", "", ""),
    ("a", "a", false, ".", "a", ""),
    ("C:", "C:.", false, "C:", "", ""),
    ("C:\\", "C:\\", true, "C:\\", "", ""),
    ("C:/", "C:\\", true, "C:/", "", ""),
    ("c:\\a\\b", "c:\\a\\b", true, "c:\\a", "b", ""),
    ("C:a\\b", "C:a\\b", false, "C:a", "b", ""),
    ("C:\\a\\..\\..\\b", "C:\\b", true, "C:\\a\\..\\..", "b", ""),
    ("C:..\\a", "C:..\\a", false, "C:..", "a", ""),
    ("\\\\server\\share", "\\\\server\\share\\", true, "\\\\server\\share", "share", ""),
    ("\\\\server\\share\\", "\\\\server\\share\\", true, "\\\\server\\share\\", "share", ""),
    ("\\\\server\\share\\a\\b", "\\\\server\\share\\a\\b", true, "\\\\server\\share\\a", "b", ""),
    ("//server/share/a/../b", "\\\\server\\share\\b", true, "//server/share/a/..", "b", ""),
    ("\\\\server", "\\server", true, "\\", "server", ""),
    ("\\\\server\\", "\\server\\", true, "\\", "server", ""),
    ("\\\\?\\C:\\a\\b", "\\\\?\\C:\\a\\b", true, "\\\\?\\C:\\a", "b", ""),
    ("\\\\.\\PHYSICALDRIVE0", "\\\\.\\PHYSICALDRIVE0", true, "\\\\.\\PHYSICALDRIVE0", "PHYSICALDRIVE0", ""),
    ("\\\\?\\COM1:", "\\\\?\\COM1:\\", true, "\\\\?\\COM1:", "COM1:", ""),
    ("\\\\?\\COM1:\\x", "\\\\?\\COM1:\\x", true, "\\\\?\\COM1:\\", "x", ""),
    ("a/b\\c/", "a\\b\\c\\", false, "a/b", "c", ""),
    ("a\\..\\..\\b", "..\\b", false, "a\\..\\..", "b", ""),
    ("./a", "a", false, ".", "a", ""),
    (".\\a\\", "a\\", false, ".", "a", ""),
    ("x.tar.gz", "x.tar.gz", false, ".", "x.tar.gz", ".gz"),
    (".bashrc", ".bashrc", false, ".", ".bashrc", ""),
    ("a\\.b.c", "a\\.b.c", false, "a", ".b.c", ".c"),
    ("C:\\x.txt", "C:\\x.txt", true, "C:\\", "x.txt", ".txt"),
    ("C:x.txt", "C:x.txt", false, "C:", "x.txt", ".txt"),
    ("C:\\a\\b.c\\", "C:\\a\\b.c\\", true, "C:\\a", "b.c", ".c"),
    ("foo:bar", "foo:bar", false, ".", "foo:bar", ""),
    ("a:b:c", "a:b:c", false, "a:", "b:c", ""),
    ("x\\y:z", "x\\y:z", false, "x", "y:z", ""),
    ("CON", "CON", false, ".", "CON", ""),
    ("CON:", ".\\CON:.", false, ".", "CON:", ""),
    ("con:x", ".\\con:x", false, ".", "con:x", ""),
    ("COM1:\\x", ".\\COM1:x", false, "COM1:", "x", ""),
    ("NULL", ".\\NULL", false, ".", "NULL", ""),
    ("CONx", ".\\CONx", false, ".", "CONx", ""),
    ("a\\CON:b", "a\\CON:b", false, "a", "CON:b", ""),
    ("LPT1:", ".\\LPT1:.", false, ".", "LPT1:", ""),
    ("c:/../a", "c:\\a", true, "c:/..", "a", ""),
    ("/a/b/", "\\a\\b\\", true, "/a", "b", ""),
    ("file..", "file..", false, ".", "file..", "."),
    ("...", "...", false, ".", "...", "."),
    ("..a", "..a", false, ".", "..a", ".a"),
    ("a..", "a..", false, ".", "a..", "."),
    ("C:\\..", "C:\\", true, "C:\\", "..", ""),
    ("\\a\\..\\..", "\\", true, "\\a\\..", "..", ""),
    ("\u{e9}\\\u{fc}.txt", "\u{e9}\\\u{fc}.txt", false, "\u{e9}", "\u{fc}.txt", ".txt"),
    ("\u{23a}\\B", "\u{23a}\\B", false, "\u{23a}", "B", ""),
    ("C:\\a\\.", "C:\\a", true, "C:\\a", ".", ""),
    ("a/./b/../../..", "..", false, "a/./b/../..", "..", ""),
    ("C:foo:", "C:foo:", false, "C:", "foo:", ""),
    ("x:", "x:.", false, "x:", "", ""),
    ("ab:\\c", ".\\ab:\\c", false, "ab:", "c", ""),
    ("\\\\s\\sh\\..\\..\\x", "\\\\s\\sh\\x", true, "\\\\s\\sh\\..\\..", "x", ""),
    ("C:\\\\\\a//b", "C:\\a\\b", true, "C:\\\\\\a/", "b", ""),
    ("\\\\.\\", "\\", true, "\\", ".", ""),
    ("\\\\?\\UNC\\s\\sh\\a", "\\\\?\\UNC\\s\\sh\\a", true, "\\\\?\\UNC\\s\\sh", "a", ""),
];
/// (path, parse: root, dir, base, ext, name)
pub(super) const PARSE: &[(&str, [&str; 5])] = &[
    ("", ["", "", "", "", ""]),
    (".", ["", "", ".", "", "."]),
    ("..", ["", "", "..", "", ".."]),
    ("/", ["/", "/", "", "", ""]),
    ("\\", ["\\", "\\", "", "", ""]),
    ("//", ["/", "/", "", "", ""]),
    ("\\\\", ["\\", "\\", "", "", ""]),
    ("///", ["/", "/", "", "", ""]),
    ("a", ["", "", "a", "", "a"]),
    ("C:", ["C:", "C:", "", "", ""]),
    ("C:\\", ["C:\\", "C:\\", "", "", ""]),
    ("C:/", ["C:/", "C:/", "", "", ""]),
    ("c:\\a\\b", ["c:\\", "c:\\a", "b", "", "b"]),
    ("C:a\\b", ["C:", "C:a", "b", "", "b"]),
    ("C:\\a\\..\\..\\b", ["C:\\", "C:\\a\\..\\..", "b", "", "b"]),
    ("C:..\\a", ["C:", "C:..", "a", "", "a"]),
    ("\\\\server\\share", ["\\\\server\\share", "\\\\server\\share", "", "", ""]),
    ("\\\\server\\share\\", ["\\\\server\\share\\", "\\\\server\\share\\", "", "", ""]),
    ("\\\\server\\share\\a\\b", ["\\\\server\\share\\", "\\\\server\\share\\a", "b", "", "b"]),
    ("//server/share/a/../b", ["//server/share/", "//server/share/a/..", "b", "", "b"]),
    ("\\\\server", ["\\", "\\", "server", "", "server"]),
    ("\\\\server\\", ["\\", "\\", "server", "", "server"]),
    ("\\\\?\\C:\\a\\b", ["\\\\?\\C:\\", "\\\\?\\C:\\a", "b", "", "b"]),
    ("\\\\.\\PHYSICALDRIVE0", ["\\\\.\\PHYSICALDRIVE0", "\\\\.\\PHYSICALDRIVE0", "", "", ""]),
    ("\\\\?\\COM1:", ["\\\\?\\COM1:", "\\\\?\\COM1:", "", "", ""]),
    ("\\\\?\\COM1:\\x", ["\\\\?\\COM1:\\", "\\\\?\\COM1:\\", "x", "", "x"]),
    ("a/b\\c/", ["", "a/b", "c", "", "c"]),
    ("a\\..\\..\\b", ["", "a\\..\\..", "b", "", "b"]),
    ("./a", ["", ".", "a", "", "a"]),
    (".\\a\\", ["", ".", "a", "", "a"]),
    ("x.tar.gz", ["", "", "x.tar.gz", ".gz", "x.tar"]),
    (".bashrc", ["", "", ".bashrc", "", ".bashrc"]),
    ("a\\.b.c", ["", "a", ".b.c", ".c", ".b"]),
    ("C:\\x.txt", ["C:\\", "C:\\", "x.txt", ".txt", "x"]),
    ("C:x.txt", ["C:", "C:", "x.txt", ".txt", "x"]),
    ("C:\\a\\b.c\\", ["C:\\", "C:\\a", "b.c", ".c", "b"]),
    ("foo:bar", ["", "", "foo:bar", "", "foo:bar"]),
    ("a:b:c", ["a:", "a:", "b:c", "", "b:c"]),
    ("x\\y:z", ["", "x", "y:z", "", "y:z"]),
    ("CON", ["", "", "CON", "", "CON"]),
    ("CON:", ["", "", "CON:", "", "CON:"]),
    ("con:x", ["", "", "con:x", "", "con:x"]),
    ("COM1:\\x", ["", "COM1:", "x", "", "x"]),
    ("NULL", ["", "", "NULL", "", "NULL"]),
    ("CONx", ["", "", "CONx", "", "CONx"]),
    ("a\\CON:b", ["", "a", "CON:b", "", "CON:b"]),
    ("LPT1:", ["", "", "LPT1:", "", "LPT1:"]),
    ("c:/../a", ["c:/", "c:/..", "a", "", "a"]),
    ("/a/b/", ["/", "/a", "b", "", "b"]),
    ("file..", ["", "", "file..", ".", "file."]),
    ("...", ["", "", "...", ".", ".."]),
    ("..a", ["", "", "..a", ".a", "."]),
    ("a..", ["", "", "a..", ".", "a."]),
    ("C:\\..", ["C:\\", "C:\\", "..", "", ".."]),
    ("\\a\\..\\..", ["\\", "\\a\\..", "..", "", ".."]),
    ("\u{e9}\\\u{fc}.txt", ["", "\u{e9}", "\u{fc}.txt", ".txt", "\u{fc}"]),
    ("\u{23a}\\B", ["", "\u{23a}", "B", "", "B"]),
    ("C:\\a\\.", ["C:\\", "C:\\a", ".", "", "."]),
    ("a/./b/../../..", ["", "a/./b/../..", "..", "", ".."]),
    ("C:foo:", ["C:", "C:", "foo:", "", "foo:"]),
    ("x:", ["x:", "x:", "", "", ""]),
    ("ab:\\c", ["", "ab:", "c", "", "c"]),
    ("\\\\s\\sh\\..\\..\\x", ["\\\\s\\sh\\", "\\\\s\\sh\\..\\..", "x", "", "x"]),
    ("C:\\\\\\a//b", ["C:\\", "C:\\\\\\a/", "b", "", "b"]),
    ("\\\\.\\", ["\\", "\\", ".", "", "."]),
    ("\\\\?\\UNC\\s\\sh\\a", ["\\\\?\\UNC\\", "\\\\?\\UNC\\s\\sh", "a", "", "a"]),
];
/// (path, suffix, basename)
pub(super) const SUFFIX: &[(&str, &str, &str)] = &[
    ("C:\\a\\b.js", ".js", "b"),
    ("b.js", "b.js", ""),
    ("a\\b.js\\", ".js", "b"),
    ("C:b.js", ".js", "b"),
    ("x.js", "s", "x.j"),
    ("aaa", "a", "aa"),
    ("\\\\s\\sh\\f.md", ".md", "f"),
    ("C:", ":", ""),
    ("a/b", "x/b", "b"),
    ("a\\b.js", "", "b.js"),
    ("\u{e9}/", "\u{20ac}\u{e9}", "\u{e9}/"),
    ("C:\\", "\\", "\\"),
    ("b.js", "xb.js", "b.js"),
];
/// (parts, join)
pub(super) const JOIN: &[(&[&str], &str)] = &[
    (&["a", "b"], "a\\b"),
    (&["//server", "share"], "\\\\server\\share\\"),
    (&["\\\\server", "share", "x"], "\\\\server\\share\\x"),
    (&["/", "/a"], "\\a"),
    (&["//", "a"], "\\a"),
    (&["///a", "b"], "\\a\\b"),
    (&["C:", "a"], "C:\\a"),
    (&["C:\\", ".."], "C:\\"),
    (&["a", "", "b\\"], "a\\b\\"),
    (&[""], "."),
    (&[], "."),
    (&["CON:", "x/y"], "CON:\\x\\y"),
    (&["a", "COM1:x", "b/c"], "a\\COM1:x\\b\\c"),
    (&["\\\\?\\C:", "a"], "\\\\?\\C:\\a"),
    (&["c:", "..", "x"], "c:\\x"),
    (&["a", "C:\\b"], ".\\a\\C:\\b"),
    (&["\\\\", "srv", "sh"], "\\srv\\sh"),
    (&["x:", "y"], "x:\\y"),
    (&["./", ".."], ".."),
];
/// (cwd, parts, resolve)
pub(super) const RESOLVE: &[(&str, &[&str], &str)] = &[
    ("D:\\w\\x", &[], "D:\\w\\x"),
    ("D:\\w\\x", &[""], "D:\\w\\x"),
    ("D:\\w\\x", &["."], "D:\\w\\x"),
    ("D:\\w\\x", &["a"], "D:\\w\\x\\a"),
    ("D:\\w\\x", &["a", "..", "..", ".."], "D:\\"),
    ("D:\\w\\x", &["C:\\a", "b"], "C:\\a\\b"),
    ("D:\\w\\x", &["C:a"], "C:\\a"),
    ("D:\\w\\x", &["D:a"], "D:\\w\\x\\a"),
    ("D:\\w\\x", &["d:a"], "d:\\w\\x\\a"),
    ("D:\\w\\x", &["\\a"], "D:\\a"),
    ("D:\\w\\x", &["/a", "b"], "D:\\a\\b"),
    ("D:\\w\\x", &["C:\\a", "D:b"], "D:\\w\\x\\b"),
    ("D:\\w\\x", &["C:\\a", "c:b"], "c:\\a\\b"),
    ("D:\\w\\x", &["\\\\srv\\sh\\a", "..\\.."], "\\\\srv\\sh\\"),
    ("D:\\w\\x", &["\\\\?\\C:\\a", "b"], "\\\\?\\C:\\a\\b"),
    ("D:\\w\\x", &["\\\\.\\dev", "x"], "\\\\.\\dev\\x"),
    ("D:\\w\\x", &["a", "C:"], "C:\\a"),
    ("D:\\w\\x", &["C:\\a", "\\b"], "C:\\b"),
    ("D:\\w\\x", &["C:", "."], "C:\\"),
    ("D:\\w\\x", &["\\\\srv\\other", "y"], "\\\\srv\\other\\y"),
    ("/w/x", &[], "\\w\\x"),
    ("/w/x", &[""], "\\w\\x"),
    ("/w/x", &["."], "\\w\\x"),
    ("/w/x", &["a"], "\\w\\x\\a"),
    ("/w/x", &["a", "..", "..", ".."], "\\"),
    ("/w/x", &["C:\\a", "b"], "C:\\a\\b"),
    ("/w/x", &["C:a"], "C:\\w\\x\\a"),
    ("/w/x", &["D:a"], "D:\\w\\x\\a"),
    ("/w/x", &["d:a"], "d:\\w\\x\\a"),
    ("/w/x", &["\\a"], "\\a"),
    ("/w/x", &["/a", "b"], "\\a\\b"),
    ("/w/x", &["C:\\a", "D:b"], "D:\\w\\x\\b"),
    ("/w/x", &["C:\\a", "c:b"], "c:\\a\\b"),
    ("/w/x", &["\\\\srv\\sh\\a", "..\\.."], "\\\\srv\\sh\\"),
    ("/w/x", &["\\\\?\\C:\\a", "b"], "\\\\?\\C:\\a\\b"),
    ("/w/x", &["\\\\.\\dev", "x"], "\\\\.\\dev\\x"),
    ("/w/x", &["a", "C:"], "C:\\w\\x\\a"),
    ("/w/x", &["C:\\a", "\\b"], "C:\\b"),
    ("/w/x", &["C:", "."], "C:\\w\\x"),
    ("/w/x", &["\\\\srv\\other", "y"], "\\\\srv\\other\\y"),
    ("\\\\srv\\sh\\w", &[], "\\\\srv\\sh\\w"),
    ("\\\\srv\\sh\\w", &[""], "\\\\srv\\sh\\w"),
    ("\\\\srv\\sh\\w", &["."], "\\\\srv\\sh\\w"),
    ("\\\\srv\\sh\\w", &["a"], "\\\\srv\\sh\\w\\a"),
    ("\\\\srv\\sh\\w", &["a", "..", "..", ".."], "\\\\srv\\sh\\"),
    ("\\\\srv\\sh\\w", &["C:\\a", "b"], "C:\\a\\b"),
    ("\\\\srv\\sh\\w", &["C:a"], "C:a"),
    ("\\\\srv\\sh\\w", &["D:a"], "D:a"),
    ("\\\\srv\\sh\\w", &["d:a"], "d:a"),
    ("\\\\srv\\sh\\w", &["\\a"], "\\\\srv\\sh\\a"),
    ("\\\\srv\\sh\\w", &["/a", "b"], "\\\\srv\\sh\\a\\b"),
    ("\\\\srv\\sh\\w", &["C:\\a", "D:b"], "D:b"),
    ("\\\\srv\\sh\\w", &["C:\\a", "c:b"], "c:\\a\\b"),
    ("\\\\srv\\sh\\w", &["\\\\srv\\sh\\a", "..\\.."], "\\\\srv\\sh\\"),
    ("\\\\srv\\sh\\w", &["\\\\?\\C:\\a", "b"], "\\\\?\\C:\\a\\b"),
    ("\\\\srv\\sh\\w", &["\\\\.\\dev", "x"], "\\\\.\\dev\\x"),
    ("\\\\srv\\sh\\w", &["a", "C:"], "C:a"),
    ("\\\\srv\\sh\\w", &["C:\\a", "\\b"], "C:\\b"),
    ("\\\\srv\\sh\\w", &["C:", "."], "C:"),
    ("\\\\srv\\sh\\w", &["\\\\srv\\other", "y"], "\\\\srv\\other\\y"),
];
/// (cwd, from, to, relative)
pub(super) const RELATIVE: &[(&str, &str, &str, &str)] = &[
    ("D:\\w\\x", "C:\\a\\b", "C:\\a\\c", "..\\c"),
    ("D:\\w\\x", "C:\\a", "C:\\a\\b\\c", "b\\c"),
    ("D:\\w\\x", "C:\\a\\b\\c", "C:\\a", "..\\.."),
    ("D:\\w\\x", "C:\\", "C:\\foo", "foo"),
    ("D:\\w\\x", "C:\\foo", "C:\\", ".."),
    ("D:\\w\\x", "C:\\foo", "D:\\foo", "D:\\foo"),
    ("D:\\w\\x", "c:\\A\\b", "C:\\a\\B", ""),
    ("D:\\w\\x", "C:\\foo", "C:\\foobar", "..\\foobar"),
    ("D:\\w\\x", "\\\\s\\sh\\a", "\\\\s\\sh\\b", "..\\b"),
    ("D:\\w\\x", "\\\\s\\sh", "\\\\s\\sh\\x", "x"),
    ("D:\\w\\x", "a", "b", "..\\b"),
    ("D:\\w\\x", "a\\b", "a", ".."),
    ("D:\\w\\x", "", "x", "x"),
    ("D:\\w\\x", "C:\\\u{130}\\a", "C:\\i\u{307}\\b", "..\\b"),
    ("D:\\w\\x", "C:\\\u{23a}\\x", "C:\\\u{2c65}\\y", "..\\y"),
    ("D:\\w\\x", "C:\\\u{a7dd}\\a", "C:\\\u{277}\\b", "..\\..\\\u{277}\\b"),
    ("D:\\w\\x", "C:\\a", "C:\\a", ""),
    ("D:\\w\\x", "C:\\a\\", "C:\\a", ""),
    ("D:\\w\\x", "\\\\s\\sh\\", "\\\\s\\sh\\a", "a"),
    ("D:\\w\\x", "C:\\a\\b", "C:\\x\\y", "..\\..\\x\\y"),
    ("D:\\w\\x", "C:\\\u{130}x", "C:\\\u{130}x\\q", "q"),
    ("D:\\w\\x", "C:\\a\\\u{130}", "C:\\a", ".."),
    ("/w/x", "C:\\a\\b", "C:\\a\\c", "..\\c"),
    ("/w/x", "C:\\a", "C:\\a\\b\\c", "b\\c"),
    ("/w/x", "C:\\a\\b\\c", "C:\\a", "..\\.."),
    ("/w/x", "C:\\", "C:\\foo", "foo"),
    ("/w/x", "C:\\foo", "C:\\", ".."),
    ("/w/x", "C:\\foo", "D:\\foo", "D:\\foo"),
    ("/w/x", "c:\\A\\b", "C:\\a\\B", ""),
    ("/w/x", "C:\\foo", "C:\\foobar", "..\\foobar"),
    ("/w/x", "\\\\s\\sh\\a", "\\\\s\\sh\\b", "..\\b"),
    ("/w/x", "\\\\s\\sh", "\\\\s\\sh\\x", "x"),
    ("/w/x", "a", "b", "..\\b"),
    ("/w/x", "a\\b", "a", ".."),
    ("/w/x", "", "x", "x"),
    ("/w/x", "C:\\\u{130}\\a", "C:\\i\u{307}\\b", "..\\b"),
    ("/w/x", "C:\\\u{23a}\\x", "C:\\\u{2c65}\\y", "..\\y"),
    ("/w/x", "C:\\a", "C:\\a", ""),
    ("/w/x", "C:\\a\\", "C:\\a", ""),
    ("/w/x", "\\\\s\\sh\\", "\\\\s\\sh\\a", "a"),
    ("/w/x", "C:\\a\\b", "C:\\x\\y", "..\\..\\x\\y"),
    ("/w/x", "C:\\\u{130}x", "C:\\\u{130}x\\q", "q"),
    ("/w/x", "C:\\a\\\u{130}", "C:\\a", ".."),
];
/// (cwd, path, toNamespacedPath)
pub(super) const NAMESPACED: &[(&str, &str, &str)] = &[
    ("D:\\w\\x", "", ""),
    ("D:\\w\\x", "a", "\\\\?\\D:\\w\\x\\a"),
    ("D:\\w\\x", "C:\\a", "\\\\?\\C:\\a"),
    ("D:\\w\\x", "C:a", "\\\\?\\C:\\a"),
    ("D:\\w\\x", "\\\\s\\sh\\x", "\\\\?\\UNC\\s\\sh\\x"),
    ("D:\\w\\x", "\\\\?\\C:\\a", "\\\\?\\C:\\a"),
    ("D:\\w\\x", "\\\\.\\pipe\\x", "\\\\.\\pipe\\x"),
    ("D:\\w\\x", "/a", "\\\\?\\D:\\a"),
    ("D:\\w\\x", "C:", "\\\\?\\C:\\"),
    ("D:\\w\\x", "C:\\", "\\\\?\\C:\\"),
    ("/w/x", "", ""),
    ("/w/x", "a", "\\w\\x\\a"),
    ("/w/x", "C:\\a", "\\\\?\\C:\\a"),
    ("/w/x", "C:a", "\\\\?\\C:\\w\\x\\a"),
    ("/w/x", "\\\\s\\sh\\x", "\\\\?\\UNC\\s\\sh\\x"),
    ("/w/x", "\\\\?\\C:\\a", "\\\\?\\C:\\a"),
    ("/w/x", "\\\\.\\pipe\\x", "\\\\.\\pipe\\x"),
    ("/w/x", "/a", "/a"),
    ("/w/x", "C:", "\\\\?\\C:\\w\\x"),
    ("/w/x", "C:\\", "\\\\?\\C:\\"),
    ("\\\\srv\\sh\\w", "", ""),
    ("\\\\srv\\sh\\w", "a", "\\\\?\\UNC\\srv\\sh\\w\\a"),
    ("\\\\srv\\sh\\w", "C:\\a", "\\\\?\\C:\\a"),
    ("\\\\srv\\sh\\w", "C:a", "C:a"),
    ("\\\\srv\\sh\\w", "\\\\s\\sh\\x", "\\\\?\\UNC\\s\\sh\\x"),
    ("\\\\srv\\sh\\w", "\\\\?\\C:\\a", "\\\\?\\C:\\a"),
    ("\\\\srv\\sh\\w", "\\\\.\\pipe\\x", "\\\\.\\pipe\\x"),
    ("\\\\srv\\sh\\w", "/a", "\\\\?\\UNC\\srv\\sh\\a"),
    ("\\\\srv\\sh\\w", "C:", "C:"),
    ("\\\\srv\\sh\\w", "C:\\", "\\\\?\\C:\\"),
];
}
