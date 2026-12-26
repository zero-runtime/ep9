//! `ep9 check`: which program it starts, and that the program gets the arguments, the folder and the
//! standard files of ep9, and ep9 its status. The checker is a small program (`check/fake.rs`) that says
//! what it got; the test with the real tsrs is `.github/scripts/tsrs-smoke.sh`.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead as _, BufReader, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::Duration;

const EXE: &str = std::env::consts::EXE_SUFFIX;

/// The folder of the tests, on the volume of the build: a hard link can go from there to here.
fn root() -> &'static Path {
    Path::new(env!("CARGO_TARGET_TMPDIR"))
}

/// The compiled `check/fake.rs`.
fn fake() -> &'static Path {
    static FAKE: OnceLock<PathBuf> = OnceLock::new();
    FAKE.get_or_init(|| {
        let made = root().join(format!("fake_tsrs_{}{EXE}", std::process::id()));
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let out = Command::new(rustc)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["--edition=2024", "tests/check/fake.rs", "-o"])
            .arg(&made)
            .output()
            .expect("rustc starts");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        // One file stays in the target folder, not one of each run.
        let fake = root().join(format!("fake_tsrs{EXE}"));
        match std::fs::rename(&made, &fake) {
            Ok(()) => fake,
            Err(_) => made,
        }
    })
}

/// A folder of one test, with an ep9 of its own: `ep9/ep9`, `work/` (the current folder), and what the
/// test adds. It goes away at the end.
struct Place(PathBuf);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Place {
    fn new(name: &str) -> Self {
        let dir = root().join(format!("check_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let place = Self(dir);
        place.link(env!("CARGO_BIN_EXE_ep9").as_ref(), &format!("ep9/ep9{EXE}"));
        std::fs::create_dir_all(place.path("work")).unwrap();
        place
    }

    fn path(&self, name: &str) -> PathBuf {
        // (`join` of one part after the other: a separator of this system between them)
        name.split('/').fold(self.0.clone(), |dir, n| dir.join(n))
    }

    /// A link and not a copy: Linux does not start a file that a process has open for writing, and a
    /// process that another test starts at that time can hold it for a moment.
    fn link(&self, from: &Path, to: &str) -> PathBuf {
        let to = self.path(to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::hard_link(from, &to).unwrap();
        to
    }

    /// A fake checker at `to`.
    fn checker(&self, to: &str) -> PathBuf {
        self.link(fake(), &format!("{to}{EXE}"))
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let file = self.path(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        file
    }

    /// ep9 in the folder `work`, with no EP9_TSRS and an empty PATH.
    fn ep9(&self) -> Command {
        let mut ep9 = Command::new(self.path(&format!("ep9/ep9{EXE}")));
        ep9.current_dir(self.path("work"))
            .env_remove("EP9_TSRS")
            .env("PATH", "")
            .stdin(Stdio::null());
        ep9
    }

    /// `ep9 check <args>` with a checker beside ep9.
    fn check<A: AsRef<OsStr>>(&self, args: &[A]) -> Command {
        if !self.path(&format!("ep9/tsrs{EXE}")).exists() {
            self.checker("ep9/tsrs");
        }
        let mut ep9 = self.ep9();
        ep9.arg("check").args(args);
        ep9
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

/// (status, stdout, stderr)
fn run(command: &mut Command) -> (Option<i32>, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = command.output().expect("ep9 starts");
    (status.code(), text(&stdout), text(&stderr))
}

/// The program that ran, from the first line of its output.
fn program(command: &mut Command) -> String {
    let (status, out, err) = run(command);
    assert_eq!((status, err.as_str()), (Some(0), ""), "{out}");
    let line = out.lines().next().unwrap_or("");
    line.strip_prefix("program ").expect(&out).to_string()
}

fn debug(path: &Path) -> String {
    format!("{:?}", path.as_os_str())
}

/// There is no checker, and the status for that.
const NONE: i32 = 127;
/// There is a file, but it does not start.
const NO_START: i32 = 126;

/// ep9 starts nothing, says `want` and ends with `status`.
fn refused(command: &mut Command, status: i32, want: &[&str]) {
    let (code, out, err) = run(command);
    assert_eq!((code, out.as_str()), (Some(status), ""), "{err}");
    assert!(err.starts_with("ep9 check: "), "{err}");
    for want in want {
        assert!(err.contains(want), "no {want:?} in: {err}");
    }
}

#[test]
fn the_arguments_go_through() {
    let place = Place::new("arguments");
    let mut args: Vec<OsString> = [
        "-p",
        "a folder/tsconfig.json",
        "",
        " ",
        "\"quoted\"",
        "a \"b\" c",
        "'single'",
        "back\\",
        "back \\",
        "two\\\\",
        "\\\"",
        "C:\\a folder\\",
        "\u{65e5}\u{672c}\u{8a9e}",
        "e\u{301} \u{1f600}",
        "%PATH%",
        "$HOME",
        "^&|<>()!",
        "*.ts",
        "@file",
        "a\tb",
        "a\nb",
        "--",
        "--help",
        "--version",
        "check",
        "run",
        "-e",
        "--tier=baseline",
        "--inspect",
    ]
    .map(OsString::from)
    .to_vec();
    // A name that is no Unicode text.
    #[cfg(unix)]
    args.push(std::os::unix::ffi::OsStringExt::from_vec(vec![
        b'a', 0xff, b'b',
    ]));
    #[cfg(windows)]
    args.push(std::os::windows::ffi::OsStringExt::from_wide(&[
        0x61, 0xd800, 0x62,
    ]));
    args.push("--status=0".into());
    let (status, out, err) = run(&mut place.check(&args));
    assert_eq!((status, err.as_str()), (Some(0), ""), "{out}");
    let work = std::fs::canonicalize(place.path("work")).unwrap();
    let mut lines = out.lines();
    assert!(lines.next().unwrap().starts_with("program "));
    let folder = lines.next().unwrap();
    // (`canonicalize` of Windows gives the form \\?\C:\)
    let folder = folder.strip_prefix("folder \"").unwrap();
    assert!(debug(&work).ends_with(folder), "{folder} is not {work:?}");
    let added = ["--noEmit", "true"].map(OsString::from);
    let want = added.iter().chain(&args);
    let want: Vec<String> = want.map(|a| format!("argument {a:?}")).collect();
    assert_eq!(lines.collect::<Vec<_>>(), want);
}

/// tsrs alone writes a.js beside a.ts, also over an a.js that somebody wrote by hand; `ep9 check` does not,
/// with type errors (status 2) and without.
#[test]
fn a_check_writes_no_file() {
    let place = Place::new("files");
    place.file("work/a.ts", "export const a = 1;\n");
    let added = "argument \"--noEmit\"\nargument \"true\"\n";
    let builds = "ep9 check: with -b tsrs builds the projects, so this call can write files\n";
    for (args, writes, says) in [
        (&[][..], false, ""),
        (&["--status=2"], false, ""),
        (&["-p", "tsconfig.json", "--status=0"], false, ""),
        // Not the value of the added word.
        (&["false"], false, ""),
        // -b counts as the first argument only.
        (&["-p", ".", "-b"], false, ""),
        (&["--noEmit"], false, ""),
        (&["-b", "--noEmit"], false, ""),
        // What the user says.
        (&["--noEmit", "false"], true, ""),
        (&["-p", ".", "-noemit", "false"], true, ""),
        (&["-b"], true, builds),
        (&["--build", "lib"], true, builds),
        (&["-B", "--status=2"], true, builds),
    ] {
        let by_hand = place.file("work/a.js", "// by hand\n");
        let (status, out, err) = run(&mut place.check(args));
        let want = i32::from(args.contains(&"--status=2")) * 2;
        assert_eq!(
            (status, err.as_str()),
            (Some(want), says),
            "{args:?}: {out}"
        );
        let now = std::fs::read_to_string(by_hand).unwrap();
        assert_eq!(now != "// by hand\n", writes, "{args:?}: {now}");
        // As the first argument, if the user does not decide.
        let front = !args.contains(&"--noEmit") && !writes;
        assert_eq!(out.contains(added), front, "{args:?}: {out}");
        let files = std::fs::read_dir(place.path("work")).unwrap().count();
        assert_eq!(files, 2, "{args:?}");
    }
}

#[test]
fn the_status_and_the_standard_files() {
    let place = Place::new("status");
    for status in [0, 1, 2, 3, 7, 127, 255] {
        let got = run(&mut place.check(&[format!("--status={status}")]));
        assert_eq!(got.0, Some(status));
    }
    // A Windows status has 32 bits: 0xC0000005 is a wrong memory access.
    #[cfg(windows)]
    for status in [256, 0x10000, 0xC000_0005_u32 as i32, -1] {
        let got = run(&mut place.check(&[format!("--status={status}")]));
        assert_eq!(got.0, Some(status));
    }
    let mut ep9 = place.check(&["--copy"]);
    ep9.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = ep9.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"line 1\nline 2\n").unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = text(&out.stdout);
    assert!(stdout.ends_with("stdin line 1\nline 2\n"), "{stdout}");
    assert_eq!(text(&out.stderr), "this is stderr\n");
}

/// EP9_TSRS, then beside ep9, then PATH.
#[test]
fn the_places_in_their_order() {
    let place = Place::new("order");
    let second = place.checker("path 2/tsrs");
    let path =
        |place: &Place| std::env::join_paths([place.path("path 1"), place.path("path 2")]).unwrap();
    assert_eq!(
        program(place.ep9().arg("check").env("PATH", path(&place))),
        debug(&second)
    );
    let first = place.checker("path 1/tsrs");
    assert_eq!(
        program(place.ep9().arg("check").env("PATH", path(&place))),
        debug(&first)
    );
    let beside = place.checker("ep9/tsrs");
    let mut ep9 = place.ep9();
    ep9.arg("check").env("PATH", path(&place));
    assert_eq!(program(&mut ep9), debug(&beside));
    // An empty variable is as none.
    assert_eq!(program(ep9.env("EP9_TSRS", "")), debug(&beside));
    let named = place.checker("named/other name");
    assert_eq!(program(ep9.env("EP9_TSRS", &named)), debug(&named));
    // A path from the current folder is a path too: the user names the file.
    let near = place.checker("work/near/tsrs");
    let relative = Path::new("near").join(format!("tsrs{EXE}"));
    let got = program(ep9.env("EP9_TSRS", relative));
    assert!(
        got.ends_with(&debug(&near)[debug(&place.0).len()..]),
        "{got}"
    );
}

/// Behind a link to ep9 the folder of the real file counts, on each system.
#[test]
fn beside_the_real_file() {
    let place = Place::new("link");
    let real = place.checker("ep9/tsrs");
    place.checker("bin/tsrs");
    let link = place.path(&format!("bin/ep9{EXE}"));
    let target = Path::new("..").join("ep9").join(format!("ep9{EXE}"));
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, &link).unwrap();
    #[cfg(windows)]
    if let Err(error) = std::os::windows::fs::symlink_file(target, &link) {
        eprintln!("skip: this user can make no link: {error}");
        return;
    }
    let got = program(
        Command::new(&link)
            .arg("check")
            .current_dir(place.path("work"))
            .env_remove("EP9_TSRS")
            .env("PATH", ""),
    );
    let got = Path::new(got.trim_matches('"')).canonicalize().unwrap();
    assert_eq!(got, real.canonicalize().unwrap());
}

/// A file of the project does not run because it has the right name.
#[test]
fn the_current_folder_is_no_place() {
    let place = Place::new("folder");
    place.checker("work/tsrs");
    place.checker("work/bin/tsrs");
    for path in [&[][..], &["", ".", "bin", "./bin", ".."]] {
        let path = std::env::join_paths(path).unwrap();
        let mut ep9 = place.ep9();
        ep9.arg("check").env("PATH", &path);
        refused(
            &mut ep9,
            NONE,
            &[
                "was not found",
                "absolute folders of PATH",
                "npm install -g tsrs",
                "EP9_TSRS",
            ],
        );
    }
    let mut ep9 = place.ep9();
    ep9.arg("check").env_remove("PATH");
    refused(&mut ep9, NONE, &["was not found"]);
    let bare = format!("tsrs{EXE}");
    let mut ep9 = place.ep9();
    ep9.arg("check").env("EP9_TSRS", &bare);
    refused(&mut ep9, NONE, &["must be a path", &format!("./{bare}")]);
}

/// A wrong EP9_TSRS is an error, also with a checker in the other places.
#[test]
fn a_wrong_variable() {
    let place = Place::new("wrong");
    place.checker("path/tsrs");
    let mut ep9 = place.check(&["--status=0"]);
    ep9.env("PATH", place.path("path"));
    ep9.env("EP9_TSRS", place.path(&format!("none/tsrs{EXE}")));
    refused(&mut ep9, NONE, &["EP9_TSRS is \"", "none"]);
    let folder = place.path(&format!("a folder{EXE}"));
    std::fs::create_dir_all(&folder).unwrap();
    refused(ep9.env("EP9_TSRS", &folder), NO_START, &["not a file"]);
    #[cfg(unix)]
    {
        let plain = place.file("plain", "text");
        ep9.env("EP9_TSRS", &plain);
        refused(&mut ep9, NO_START, &["not executable"]);
        // In PATH such a file is passed over.
        place.file("path 0/tsrs", "text");
        let path = std::env::join_paths([place.path("path 0"), place.path("path")]).unwrap();
        let mut ep9 = place.ep9();
        std::fs::remove_file(place.path("ep9/tsrs")).unwrap();
        let got = program(ep9.arg("check").env("PATH", path));
        assert_eq!(got, debug(&place.path("path/tsrs")));
    }
}

/// The file is there and allowed, but the system does not start it. No shell gets it then.
#[test]
fn a_program_that_does_not_start() {
    let place = Place::new("start");
    for (n, text) in ["#!/no/such/interpreter\n", "echo a shell ran\n", ""]
        .iter()
        .enumerate()
    {
        let file = place.file(&format!("bad {n}/tsrs{EXE}"), text);
        #[cfg(unix)]
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let mut ep9 = place.ep9();
        ep9.arg("check").env("EP9_TSRS", &file);
        refused(&mut ep9, NO_START, &["bad ", "does not start: "]);
    }
}

/// cmd.exe reads characters of the arguments as commands, so no script runs, wherever it is.
#[cfg(windows)]
#[test]
fn no_script_on_windows() {
    let place = Place::new("script");
    for name in ["tsrs.cmd", "tsrs.bat", "tsrs.com", "tsrs", "tsrs.exe.cmd"] {
        for dir in ["path", "work", "ep9"] {
            place.file(&format!("{dir}/{name}"), "@echo a script ran\r\n");
        }
    }
    let mut ep9 = place.ep9();
    ep9.args(["check", "a&echo b"])
        .env("PATH", place.path("path"));
    refused(&mut ep9, NONE, &["was not found", "tsrs.exe"]);
    for name in [
        "tsrs.cmd",
        "tsrs.BAT",
        "tsrs",
        "tsrs.cmd ",
        "tsrs.cmd.",
        "tsrs.cmd . .",
    ] {
        // (as text: `join` keeps the end too, but this shows what the variable holds)
        let mut file = place.path("path").into_os_string();
        file.push(format!("\\{name}"));
        ep9.env("EP9_TSRS", file);
        refused(&mut ep9, NO_START, &["only a file .exe"]);
    }
    // `set EP9_TSRS="C:\...\tsrs.exe"` in cmd.exe keeps the quotes.
    let mut quoted = OsString::from("\"");
    quoted.push(place.checker("quoted/tsrs"));
    quoted.push("\"");
    refused(ep9.env("EP9_TSRS", quoted), NONE, &["has no quotes"]);
    // `set EP9_TSRS=C:\...\tsrs.exe && ep9 check` in cmd.exe leaves a space at the end.
    let mut named = place.checker("named/TSRS").into_os_string();
    named.push(" ");
    assert!(program(ep9.env("EP9_TSRS", named)).ends_with("TSRS.exe\""));
}

/// npm puts a .cmd into PATH; ep9 does not start it, but says where the program behind it is.
#[cfg(windows)]
#[test]
fn the_program_behind_the_script_of_npm() {
    let place = Place::new("npm");
    for (dir, exe) in [
        // npm install -g tsrs
        ("a", "a/node_modules/tsrs/node_modules/@tsrs/win32-x64/tsrs"),
        ("b", "b/node_modules/@tsrs/win32-arm64/tsrs"),
        // npm install tsrs, then `npm run` or npx
        ("c/node_modules/.bin", "c/node_modules/@tsrs/win32-x64/tsrs"),
    ] {
        place.file(&format!("{dir}/tsrs.cmd"), "@echo a script ran\r\n");
        let mut ep9 = place.ep9();
        ep9.arg("check").env("PATH", place.path(dir));
        refused(&mut ep9, NONE, &["was not found", "npm install -g tsrs"]);
        let exe = place.checker(exe);
        let here = format!("npm has it here: {}\n", exe.display());
        refused(&mut ep9, NONE, &["was not found", &here, "Set EP9_TSRS"]);
        assert_eq!(program(ep9.env("EP9_TSRS", &exe)), debug(&exe));
    }
}

#[test]
fn the_help() {
    let place = Place::new("help");
    for flag in ["--help", "-h"] {
        let (status, out, err) = run(place.ep9().args(["check", flag]));
        assert_eq!((status, err.as_str()), (Some(0), ""));
        for want in [
            "usage: ep9 check",
            "EP9_TSRS",
            "npm install -g tsrs",
            "--noEmit",
            "127",
        ] {
            assert!(out.contains(want), "{out}");
        }
    }
    // With more arguments it is a question to the checker.
    let (_, out, _) = run(&mut place.check(&["--help", "--all"]));
    assert!(
        out.ends_with("argument \"--help\"\nargument \"--all\"\n"),
        "{out}"
    );
    let (_, out, _) = run(place.ep9().arg("--help"));
    assert!(out.contains("       ep9 check [arguments"), "{out}");
}

/// The word wins over a file with this name, and only as the first argument.
#[test]
fn a_file_named_check() {
    let place = Place::new("word");
    place.file("work/check", "console.log('the file ran');\n");
    place.file("work/check.js", "console.log('the file ran');\n");
    let (status, out, _) = run(&mut place.check(&["--status=5"]));
    assert_eq!(status, Some(5));
    assert!(out.contains("argument \"--status=5\""), "{out}");
    place.file("work/check", "print('the file ran');\n");
    for args in [&["./check"][..], &["--strict", "check"]] {
        let got = run(place.ep9().args(args));
        assert_eq!(got, (Some(0), "the file ran\n".into(), String::new()));
    }
    let got = run(place.ep9().args(["run", "check.js"]));
    assert_eq!(got, (Some(0), "the file ran\n".into(), String::new()));
}

/// Starts `ep9 check <what>` in a process group of its own and waits for the checker; the number of
/// the checker, and what it writes later, up to the end of the last process that has its stdout.
fn started(place: &Place, what: &str) -> (Child, u32, mpsc::Receiver<String>) {
    let mut ep9 = place.check(&[what]);
    ep9.stdout(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut ep9, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut ep9, 0x200); // CREATE_NEW_PROCESS_GROUP
    let mut child = ep9.spawn().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.starts_with("ready ") {
        line.clear();
        assert_ne!(out.read_line(&mut line).unwrap(), 0, "the checker ended");
    }
    let number = line["ready ".len()..].trim().parse().unwrap();
    (child, number, later(out))
}

/// What `out` gives up to its end, read by a thread.
fn later(mut out: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (send, rest) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = out.read_to_string(&mut text);
        let _ = send.send(text);
    });
    rest
}

/// The rest of the output. The checker would wait 90 seconds: an end before that is the end of all.
fn rest(rest: &mpsc::Receiver<String>) -> String {
    rest.recv_timeout(Duration::from_secs(45))
        .expect("a checker without its ep9 is still there")
}

/// Whoever ends ep9 ends the checker.
#[test]
fn a_killed_ep9_leaves_no_checker() {
    let place = Place::new("kill");
    let (mut child, _, out) = started(&place, "--wait");
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(rest(&out), "");
}

/// ep9 is killed when it has just let the checker run: the checker belongs to it then too. That moment is
/// 60 microseconds long, so a job of the test tells of the birth of the checker, and the kills are spread
/// over the time in which the moment lies.
#[cfg(windows)]
#[test]
fn a_kill_at_the_birth_of_the_checker() {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle as _;
    use std::time::Instant;
    type Handle = *mut c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(security: *const c_void, name: *const u16) -> Handle;
        fn CreateIoCompletionPort(file: Handle, port: Handle, key: usize, threads: u32) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, data: *const Handle, size: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn GetQueuedCompletionStatus(
            port: Handle,
            message: *mut u32,
            key: *mut usize,
            process: *mut usize,
            milliseconds: u32,
        ) -> i32;
    }
    const NEW_PROCESS: u32 = 6;
    let null = std::ptr::null_mut();
    // SAFETY: a new job with no name, and a new port with no file (-1).
    let (job, port) = unsafe {
        let port = CreateIoCompletionPort(-1_isize as Handle, null, 0, 1);
        (CreateJobObjectW(null, std::ptr::null()), port)
    };
    let to_port = [null, port]; // JOBOBJECT_ASSOCIATE_COMPLETION_PORT: a key and the port; its class is 7
    // SAFETY: an open job, and the two words of this class with their size.
    let set = unsafe { SetInformationJobObject(job, 7, to_port.as_ptr(), 16) };
    assert_ne!(set, 0, "{}", std::io::Error::last_os_error());
    let place = Place::new("birth");
    let mut births = 0;
    // Starts ep9; the time of the birth of the checker.
    let mut start = || {
        let mut ep9 = place.check(&["--wait"]);
        let child = ep9.stdout(Stdio::piped()).spawn().unwrap();
        // SAFETY: two open handles, of a job and of a process.
        unsafe { AssignProcessToJobObject(job, child.as_raw_handle()) };
        // It asks again and again and does not sleep: the time to wake a thread would blur the moment. With
        // no message in 2 seconds ep9 was faster than the job, and the round counts for nothing.
        let begin = Instant::now();
        while begin.elapsed() < Duration::from_secs(2) {
            let (mut message, mut key, mut process) = (0, 0, 0);
            // SAFETY: an open port, and three places of this function.
            let got =
                unsafe { GetQueuedCompletionStatus(port, &mut message, &mut key, &mut process, 0) };
            if got != 0 && message == NEW_PROCESS && process != child.id() as usize {
                births += 1;
                break;
            }
        }
        (child, Instant::now())
    };
    // The time from the birth to the first line, on this machine. The moment comes after 0.25 to 0.42 of it
    // (seen on 3 processors, with a job that takes the checker after its start).
    let mut to_line = Duration::MAX;
    for _ in 0..5 {
        let (mut child, birth) = start();
        let mut first = [0];
        child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut first)
            .unwrap();
        to_line = to_line.min(birth.elapsed());
        child.kill().unwrap();
        child.wait().unwrap();
    }
    for step in 0..150 {
        let (mut child, birth) = start();
        while birth.elapsed() < to_line * (120 + step) / 600 {
            std::hint::spin_loop();
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let text = rest(&later(child.stdout.take().unwrap()));
        assert!(!text.contains("nobody ended"), "step {step}: {text}");
    }
    assert!(births > 100, "only {births} births seen");
}

#[cfg(unix)]
#[test]
fn a_signal_ends_both() {
    use std::os::unix::process::ExitStatusExt as _;
    let place = Place::new("signal");
    for (name, signal) in [("INT", 2), ("TERM", 15), ("HUP", 1)] {
        let (mut child, number, out) = started(&place, "--wait");
        // One process: the checker took the place of ep9.
        assert_eq!(number, child.id());
        // The terminal sends Ctrl-C to the group.
        let sent = Command::new("/bin/kill")
            .args([format!("-{name}"), "--".into(), format!("-{number}")])
            .status()
            .unwrap();
        assert!(sent.success());
        assert_eq!(child.wait().unwrap().signal(), Some(signal));
        assert_eq!(rest(&out), "");
    }
    // ep9 ignores SIGPIPE, as every Rust program; the checker does not (`tsrs ... | head -1`).
    let mut sh = place.ep9();
    sh.args(["check", "-c", "kill -PIPE $$; echo alive", "--noEmit"])
        .env("EP9_TSRS", "/bin/sh");
    let got = sh.output().unwrap();
    assert_eq!((got.status.signal(), &got.stdout[..]), (Some(13), &b""[..]));
    // What a shell makes of a checker that dies by a signal.
    for signal in [2, 6, 9, 15] {
        let mut sh = Command::new("/bin/sh");
        sh.args(["-c", "\"$0\" check --raise=\"$1\" > /dev/null; echo $?"])
            .arg(place.path("ep9/ep9"))
            .arg(signal.to_string())
            .env_remove("EP9_TSRS");
        assert_eq!(run(&mut sh).1, format!("{}\n", 128 + signal));
    }
}

#[cfg(windows)]
#[test]
fn ctrl_break_ends_both() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GenerateConsoleCtrlEvent(event: u32, group: u32) -> i32;
    }
    // Ctrl-Break and not Ctrl-C: a new process group does not get the second one. Both go the same way.
    let press = |group: u32| {
        // SAFETY: a call with two numbers; the group is the one of a child of this test.
        let sent = unsafe { GenerateConsoleCtrlEvent(1, group) };
        assert_ne!(sent, 0, "{}", std::io::Error::last_os_error());
    };
    let place = Place::new("break");
    // A checker that has no handler, as tsrs: STATUS_CONTROL_C_EXIT for both.
    let (mut child, _, out) = started(&place, "--wait");
    press(child.id());
    assert_eq!(child.wait().unwrap().code(), Some(0xC000_013A_u32 as i32));
    assert_eq!(rest(&out), "");
    // One that needs time for its end: ep9 waits for it and has its status.
    let (mut child, _, out) = started(&place, "--slow-end");
    // ep9 takes its handler just after the start; on a loaded machine the checker can be ready before.
    std::thread::sleep(Duration::from_millis(300));
    press(child.id());
    assert_eq!(child.wait().unwrap().code(), Some(7));
    assert_eq!(text(rest(&out).as_bytes()), "the end\n");
}
