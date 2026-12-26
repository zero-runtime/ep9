//! The rules of libuv and of node for a child process on Windows, as plain functions on texts, so that
//! the tests run on each system (`src/win/process.c` of libuv; `IsWindowsBatchFile` of node).
//!
//! ```text
//!  is_batch   a .bat or .cmd file: node refuses it without a shell (cmd.exe reads its arguments again
//!             with rules of its own, so a quoted argument can run a command: CVE-2024-27980)
//!  search     the program for a name: only names with .com and .exe, or with the extension that is there;
//!             a name with a folder: no PATH. std::process would also look in the folder of this program
//!  quote      one argument of the command line, for a program that reads it as the C runtime does
//! ```

/// True for the name of a batch file. Spaces and dots at the end do not count: Windows drops them.
pub(super) fn is_batch(file: &str) -> bool {
    let name = file.trim_end_matches(|c: char| c == '.' || c.is_ascii_whitespace());
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
}

/// True for a path that std::process or the system takes letter by letter.
#[cfg(windows)]
pub(super) fn stays(file: &str) -> bool {
    let extension = file.rsplit_once('.').map_or("", |(_, e)| e);
    extension.eq_ignore_ascii_case("exe") || file.starts_with("\\\\?\\")
}

/// The name and the value of `NAME=value`. The first char can be a `=`: Windows has such names. `None`:
/// the name is empty, which Windows does not take.
pub(super) fn split_pair(pair: &str) -> Option<(&str, String)> {
    let mut places = pair.char_indices().skip(1);
    let (at, _) = places.find(|(_, c)| *c == '=')?;
    let (name, value) = pair.split_at_checked(at)?;
    Some((name, value.get(1..)?.to_string()))
}

/// The flags of the start. `detached`: no console, and a group of its own. `hide`: no window of the console;
/// but a child that shares a stream with this process may need our console (Ctrl+C), so it gets that one
/// (libuv).
pub(super) fn creation_flags(detached: bool, hide: bool, shares: bool) -> u32 {
    const DETACHED_PROCESS: u32 = 0x8;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    match (detached, hide && !shares) {
        (true, _) => DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
        (false, true) => CREATE_NO_WINDOW,
        (false, false) => 0,
    }
}

/// Where [`search`] looks.
pub(super) struct Places<'a> {
    /// The current folder of the child.
    pub(super) cwd: &'a str,
    /// Its `PATH`.
    pub(super) path: &'a str,
    /// A name with no folder is looked for in `cwd` first (Windows:
    /// `NeedCurrentDirectoryForExePath`).
    pub(super) cwd_first: bool,
}

/// The file that starts for the program name `file`; `is_file` says if there is a file with a name.
pub(super) fn search(
    file: &str,
    places: &Places<'_>,
    is_file: &mut dyn FnMut(&str) -> bool,
) -> Option<String> {
    if file.is_empty() || file == "." {
        return None;
    }
    let name = file.rsplit(['\\', '/', ':']).next().unwrap_or(file);
    let folder = file.get(..file.len() - name.len()).unwrap_or_default();
    // (a dot with nothing behind it is no extension)
    let has_extension = name.split_once('.').is_some_and(|(_, e)| !e.is_empty());
    let mut in_folder = |folder: &str| {
        let extensions: &[&str] = if has_extension {
            &["", ".com", ".exe"]
        } else {
            &[".com", ".exe"]
        };
        extensions.iter().find_map(|e| {
            // (one dot: `x.` is the program x.exe)
            let name = match e.is_empty() {
                true => name,
                false => name.strip_suffix('.').unwrap_or(name),
            };
            let full = join(places.cwd, folder, &format!("{name}{e}"));
            is_file(&full).then_some(full)
        })
    };
    if !folder.is_empty() {
        return in_folder(folder);
    }
    if places.cwd_first
        && let Some(found) = in_folder("")
    {
        return Some(found);
    }
    let mut rest = places.path;
    while !rest.is_empty() {
        // A folder can stand in quotes, with a `;` in it.
        // (one that nothing closes: to the end)
        let quoted = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest
                .get(1..)
                .and_then(|r| r.find(q))
                .map_or(rest.len(), |at| at + 1),
            _ => 0,
        };
        let end = rest
            .get(quoted..)
            .and_then(|r| r.find(';'))
            .map_or(rest.len(), |at| quoted + at);
        let folder = rest.get(..end).unwrap_or_default();
        rest = rest.get(end + 1..).unwrap_or_default();
        let folder = folder.strip_prefix(['"', '\'']).unwrap_or(folder);
        let folder = folder.strip_suffix(['"', '\'']).unwrap_or(folder);
        if !folder.is_empty()
            && let Some(found) = in_folder(folder)
        {
            return Some(found);
        }
    }
    None
}

/// `folder` + `name`, where a folder that is not absolute starts at `cwd` (`search_path_join_test`).
fn join(cwd: &str, folder: &str, name: &str) -> String {
    let is_slash = |c: char| matches!(c, '\\' | '/');
    let drive = |p: &str| {
        let mut c = p.chars();
        c.next()
            .filter(char::is_ascii_alphabetic)
            .filter(|_| c.next() == Some(':'))
    };
    let (base, folder) = if folder.starts_with("\\\\") || folder.starts_with("//") {
        // A share: `\\server\share\..`
        ("", folder)
    } else if folder.starts_with(is_slash) {
        // From the root of the drive of `cwd`.
        (
            cwd.get(..2)
                .filter(|_| drive(cwd).is_some())
                .unwrap_or_default(),
            folder,
        )
    } else if let Some(letter) = drive(folder) {
        let rest = folder.get(2..).unwrap_or_default();
        let same = drive(cwd).is_some_and(|c| c.eq_ignore_ascii_case(&letter));
        if same && !rest.starts_with(is_slash) {
            // `c:folder` on the drive of `cwd`.
            (cwd, rest)
        } else {
            ("", folder)
        }
    } else {
        (cwd, folder)
    };
    let mut out = String::with_capacity(base.len() + folder.len() + name.len() + 2);
    out.push_str(base);
    if !base.is_empty() && !folder.starts_with(is_slash) && !base.ends_with(is_slash) {
        out.push('\\');
    }
    out.push_str(folder);
    if !folder.is_empty() && !folder.ends_with(is_slash) && !folder.ends_with(':') {
        out.push('\\');
    }
    out.push_str(name);
    out
}

/// One argument for the command line (`quote_cmd_arg`): the C runtime of the child gives it back as it
/// was.
pub(super) fn quote(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".into();
    }
    if !arg.contains([' ', '\t', '"']) {
        return arg.into();
    }
    if !arg.contains(['"', '\\']) {
        return format!("\"{arg}\"");
    }
    // A backslash is only special before a quote: there each one has to be doubled, and the quote gets
    // one more.
    let mut out = String::with_capacity(arg.len() + 8);
    out.push('"');
    let mut slashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            slashes += 1;
            out.push(c);
            continue;
        }
        if c == '"' {
            out.extend(std::iter::repeat_n('\\', slashes + 1));
        }
        slashes = 0;
        out.push(c);
    }
    // (the quote at the end is one too)
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

/// The variables that a program needs on Windows: libuv adds them to an environment that does not have
/// them.
#[cfg(windows)]
pub(super) const REQUIRED_ENV: [&str; 11] = [
    "HOMEDRIVE",
    "HOMEPATH",
    "LOGONSERVER",
    "PATH",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "USERDOMAIN",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
];

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn batch_files() {
        for yes in [
            "a.bat",
            "A.CMD",
            "c:\\x y\\a.Bat",
            "a.exe.cmd",
            "a.bat. .",
            "a.cmd  ",
            ".bat",
        ] {
            assert!(is_batch(yes), "{yes}");
        }
        for no in [
            "a",
            "a.exe",
            "bat",
            "a.batx",
            "a.bat.exe",
            "a.cmd\\b",
            "",
            ".",
            "a.bat:x",
        ] {
            assert!(!is_batch(no), "{no}");
        }
    }

    #[test]
    fn pairs() {
        for (pair, name, value) in [
            ("a=b=c", "a", "b=c"),
            ("=C:=C:\\x", "=C:", "C:\\x"),
            ("a=", "a", ""),
        ] {
            assert_eq!(split_pair(pair), Some((name, value.to_string())), "{pair}");
        }
        for none in ["=x", "=", "a", ""] {
            assert_eq!(split_pair(none), None, "{none}");
        }
    }

    /// A child that has a stream of this process stays in our console, also with `windowsHide`.
    #[test]
    fn consoles() {
        assert_eq!(creation_flags(false, true, true), 0);
        assert_eq!(creation_flags(false, true, false), 0x0800_0000);
        assert_eq!(creation_flags(false, false, false), 0);
        for hide in [true, false] {
            assert_eq!(creation_flags(true, hide, hide), 0x208);
        }
    }

    /// The names that [`search`] asks for, in order; the file `there` is there.
    fn asked(
        file: &str,
        path: &str,
        cwd_first: bool,
        there: &str,
    ) -> (Vec<String>, Option<String>) {
        let mut names: Vec<String> = Vec::new();
        let places = Places {
            cwd: "C:\\work",
            path,
            cwd_first,
        };
        let found = search(file, &places, &mut |name| {
            names.push(name.into());
            name == there
        });
        (names, found)
    }

    #[test]
    fn the_search() {
        let (names, found) = asked("node", "C:\\a;;\"C:\\b;c\";d\\;'E:\\q'", true, "");
        assert_eq!(
            names,
            [
                "C:\\work\\node.com",
                "C:\\work\\node.exe",
                "C:\\a\\node.com",
                "C:\\a\\node.exe",
                "C:\\b;c\\node.com",
                "C:\\b;c\\node.exe",
                "C:\\work\\d\\node.com",
                "C:\\work\\d\\node.exe",
                "E:\\q\\node.com",
                "E:\\q\\node.exe",
            ]
        );
        assert_eq!(found, None);
        let (names, found) = asked("a.b", "C:\\a", false, "C:\\a\\a.b.exe");
        assert_eq!(names, ["C:\\a\\a.b", "C:\\a\\a.b.com", "C:\\a\\a.b.exe"]);
        assert_eq!(found.as_deref(), Some("C:\\a\\a.b.exe"));
        // A name with a folder: no PATH.
        for (file, want) in [
            (".\\x.exe", "C:\\work\\.\\x.exe"),
            ("s/x.exe", "C:\\work\\s/x.exe"),
            ("\\x.exe", "C:\\x.exe"),
            ("D:\\x.exe", "D:\\x.exe"),
            ("D:x.exe", "D:x.exe"),
            ("c:x.exe", "C:\\work\\x.exe"),
            ("\\\\srv\\s\\x.exe", "\\\\srv\\s\\x.exe"),
        ] {
            let (names, found) = asked(file, "C:\\a", true, want);
            assert_eq!(found.as_deref(), Some(want), "{file} {names:?}");
        }
        for none in ["", "."] {
            assert_eq!(asked(none, "C:\\a", true, "C:\\a\\x.").1, None, "{none}");
        }
        // A dot at the end is no extension, and it is not doubled.
        let (names, found) = asked("x.", "C:\\a", false, "C:\\a\\x.exe");
        assert_eq!(names, ["C:\\a\\x.com", "C:\\a\\x.exe"]);
        assert_eq!(found.as_deref(), Some("C:\\a\\x.exe"));
        // A quote that nothing closes goes to the end.
        assert_eq!(asked("x", "C:\\a;\"C:\\b;C:\\c", false, "").0.len(), 4);
    }

    /// The arguments that the C runtime reads from a command line (the rules of `CommandLineToArgvW`
    /// after the program name).
    fn parse(line: &str) -> Vec<String> {
        let (mut out, mut arg, mut some) = (Vec::new(), String::new(), false);
        let (mut quoted, mut slashes) = (false, 0);
        for c in line.chars() {
            match c {
                '\\' => {
                    slashes += 1;
                    some = true;
                    continue;
                }
                '"' => {
                    arg.push_str(&"\\".repeat(slashes / 2));
                    if slashes % 2 == 1 {
                        arg.push('"');
                    } else {
                        quoted = !quoted;
                    }
                    some = true;
                }
                ' ' | '\t' if !quoted => {
                    arg.push_str(&"\\".repeat(slashes));
                    if some {
                        out.push(std::mem::take(&mut arg));
                    }
                    some = false;
                }
                _ => {
                    arg.push_str(&"\\".repeat(slashes));
                    arg.push(c);
                    some = true;
                }
            }
            slashes = 0;
        }
        arg.push_str(&"\\".repeat(slashes));
        if some {
            out.push(arg);
        }
        out
    }

    /// Each text of up to 6 of the special chars comes back as it was, between 2 other arguments.
    #[test]
    fn a_quoted_argument_comes_back() {
        for (arg, want) in [
            ("", "\"\""),
            ("a\\b", "a\\b"),
            ("a b", "\"a b\""),
            ("a\"b", "\"a\\\"b\""),
            ("a b\\", "\"a b\\\\\""),
            ("a\\\\\"b", "\"a\\\\\\\\\\\"b\""),
        ] {
            assert_eq!(quote(arg), want);
        }
        let chars = ['a', ' ', '"', '\\', '\t'];
        for n in 0..5usize.pow(6) {
            let mut arg = String::new();
            let mut left = n;
            while left > 0 {
                arg.push(chars[left % 5]);
                left /= 5;
            }
            let line = format!("x {} y", quote(&arg));
            assert_eq!(parse(&line), ["x", &arg, "y"], "{line}");
        }
    }
}
