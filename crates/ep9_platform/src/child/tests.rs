use std::fs::File;
use std::io::Read as _;
use std::os::unix::process::CommandExt as _;
use std::process::Command;
use std::time::{Duration, Instant};

use super::super::Child;
use super::*;

fn texts(all: &[&str]) -> Vec<String> {
    all.iter()
        .map(|s| (*s).to_string())
        .collect::<Vec<String>>()
}

fn program(args: &[&str]) -> Program {
    Program {
        file: args[0].into(),
        args: texts(args),
        env: texts(&["PATH=/bin:/usr/bin"]),
        ..Program::default()
    }
}

fn shell(code: &str) -> Program {
    program(&["/bin/sh", "-c", code])
}

fn run(p: Program) -> Child {
    let stdio = vec![Slot::Null, Slot::Inherit, Slot::Inherit];
    start(p, stdio).unwrap().child
}

/// The output of a program, and its status.
fn output(p: Program) -> Result<(String, ExitStatus)> {
    let mut s = start(p, vec![Slot::Null, Slot::Pipe, Slot::Inherit])?;
    assert!(s.pipes[0].is_none() && s.pipes[2].is_none());
    let mut out = String::new();
    File::from(s.pipes[1].take().unwrap()).read_to_string(&mut out)?;
    Ok((out, s.child.wait()?))
}

fn error_of(p: Program) -> Option<i32> {
    output(p).unwrap_err().raw_os_error()
}

/// Runs the test `name` again in a process of its own: `f` changes that process before its start, and the
/// test sees the variable [`ALONE`].
fn alone(name: &str, f: impl FnMut() -> Result<()> + Send + Sync + 'static) {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args([&format!("child::sys::tests::{name}"), "--exact"])
        .env(ALONE, "1");
    // SAFETY: the tests here make 1 or 2 calls of the system in `f`.
    unsafe { c.pre_exec(f) };
    let out = c.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{out:?}");
}

const ALONE: &str = "EP9_PLATFORM_CHILD_ALONE";

/// The status is there after the wait, for the owner of the child; a signal reaches the child, also
/// between its end and the read of the status, and not after it.
#[test]
fn the_wait_leaves_the_status() {
    let mut child = run(shell("exit 7"));
    child.watch().unwrap().wait().unwrap();
    child.kill(0).unwrap();
    child.watch().unwrap().wait().unwrap();
    assert_eq!(child.try_end().unwrap().unwrap().code(), Some(7));
    assert_eq!(child.wait().unwrap().code(), Some(7));
    assert_eq!(child.kill(0).unwrap_err().raw_os_error(), Some(libc::ESRCH));

    let mut child = run(program(&["sleep", "100"]));
    assert!(child.try_end().unwrap().is_none());
    let watch = child.watch().unwrap();
    let thread = std::thread::spawn(move || watch.wait());
    child.kill(libc::SIGTERM).unwrap();
    thread.join().unwrap().unwrap();
    let end = child.try_end().unwrap().unwrap();
    assert_eq!(end.signal(), Some(libc::SIGTERM));
}

/// A status that somebody else took is an error, not the exit code 0, and no signal goes to the old id.
#[test]
fn a_lost_status_is_an_error() {
    let mut child = run(shell("exit 7"));
    let pid = child.id().cast_signed();
    assert_eq!(take(pid, 0).unwrap().unwrap().code(), Some(7));
    assert_eq!(
        child.try_end().unwrap_err().raw_os_error(),
        Some(libc::ECHILD)
    );
    assert_eq!(child.wait().unwrap_err().raw_os_error(), Some(libc::ECHILD));
    assert_eq!(child.kill(9).unwrap_err().raw_os_error(), Some(libc::ESRCH));
}

/// A parent can start this process with SIGCHLD ignored. Then the system would keep no status.
#[test]
fn an_ignored_sigchld_loses_no_status() {
    if std::env::var_os(ALONE).is_none() {
        return alone("an_ignored_sigchld_loses_no_status", || {
            // SAFETY: SIG_IGN is no code.
            unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN) };
            Ok(())
        });
    }
    let mut child = run(shell("exit 3"));
    child.watch().unwrap().wait().unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(3));
}

/// A signal that this process ignores from its start (`nohup`) has its default action in a child.
#[test]
fn a_child_has_the_default_signals() {
    if std::env::var_os(ALONE).is_none() {
        return alone("a_child_has_the_default_signals", || {
            // SAFETY: SIG_IGN is no code.
            unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
            Ok(())
        });
    }
    let (_, end) = output(shell("kill -HUP $$; exit 5")).unwrap();
    assert_eq!(end.signal(), Some(libc::SIGHUP));
}

/// A stop is no end (macOS: waitid comes back for it too).
#[test]
fn a_stopped_child_has_not_ended() {
    let mut child = run(program(&["sleep", "100"]));
    let watch = child.watch().unwrap();
    let thread = std::thread::spawn(move || watch.wait());
    child.kill(libc::SIGSTOP).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!thread.is_finished());
    assert!(child.try_end().unwrap().is_none());
    child.kill(libc::SIGCONT).unwrap();
    child.kill(libc::SIGTERM).unwrap();
    thread.join().unwrap().unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
}

/// The arguments, the environment in its order, the folder.
#[test]
fn what_a_child_gets() {
    let mut p = program(&["other name", "-c", "echo \"$0 $1 $#\"; pwd", "a b", "", "é"]);
    p.file = "sh".into();
    p.cwd = Some("/usr".into());
    assert_eq!(output(p).unwrap().0, "a b  2\n/usr\n");
    let mut p = program(&["env"]);
    let env = ["Z=1", "PATH=/nowhere:/usr/bin:/bin", "B=x=y", "A=", "Z=2"];
    p.env = texts(&env);
    assert_eq!(output(p).unwrap().0, env.join("\n") + "\n");
}

/// The errors of the start, as `execvp` gives them; and no process stays behind.
#[test]
fn a_start_that_fails() {
    let dir = std::env::temp_dir().join(format!("ep9-child-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let here = dir.display().to_string();
    std::fs::write(dir.join("text"), "echo \"$0 $1\"\n").unwrap();
    assert_eq!(error_of(program(&["/no/such"])), Some(libc::ENOENT));
    assert_eq!(error_of(program(&["no-such-program"])), Some(libc::ENOENT));
    assert_eq!(error_of(program(&[""])), Some(libc::ENOENT));
    assert_eq!(error_of(program(&["/bin/sh/x"])), Some(libc::ENOTDIR));
    // A file that nobody may run: EACCES, also if a later folder of PATH does not have it.
    let mut p = program(&["text"]);
    p.env = vec![format!("PATH={here}:/bin")];
    assert_eq!(error_of(p.clone()), Some(libc::EACCES));
    // No `#!` line.
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(dir.join("text"), mode).unwrap();
    p.args.push("one".into());
    if cfg!(target_os = "linux") {
        assert_eq!(output(p).unwrap().0, format!("{here}/text one\n"));
    } else {
        assert_eq!(error_of(p), Some(libc::ENOEXEC));
    }
    let mut p = shell("exit 0");
    p.cwd = Some(format!("{here}/none"));
    assert_eq!(error_of(p), Some(libc::ENOENT));
    let p = program(&["/bin/sh", "a\0b"]);
    let e = output(p).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A descriptor with no close-on-exec, as a parent leaves it, is not open in a child.
#[test]
fn a_child_gets_no_descriptor_of_the_parent() {
    if std::env::var_os(ALONE).is_none() {
        return alone("a_child_gets_no_descriptor_of_the_parent", || {
            for fd in [5, 9] {
                // SAFETY: dup2 reads no memory; this process has no use of the 2 numbers.
                unsafe { libc::dup2(1, fd) };
            }
            Ok(())
        });
    }
    let code = "for i in 5 9; do test -e /dev/fd/$i && echo open $i; done; echo end";
    assert_eq!(output(shell(code)).unwrap().0, "end\n");
}

/// The pipes work also if they get the numbers 0 to 2, because these are free.
#[test]
fn free_numbers_below_3() {
    if std::env::var_os(ALONE).is_none() {
        return alone("free_numbers_below_3", || Ok(()));
    }
    // SAFETY: the test harness writes to 1 after this test only: the copy goes back there.
    let kept = unsafe {
        let kept = libc::fcntl(1, libc::F_DUPFD_CLOEXEC, 100);
        libc::close(0);
        libc::close(1);
        kept
    };
    let p = shell("read -r line; echo \"got $line\"; echo error >&2");
    let mut s = start(p, vec![Slot::Pipe, Slot::Pipe, Slot::Pipe]).unwrap();
    let mut pipes = s.pipes.drain(..).map(|p| File::from(p.unwrap()));
    let [i, o, e] = std::array::from_fn(|_| pipes.next().unwrap());
    assert!(i.as_raw_fd() < 3 || o.as_raw_fd() < 3);
    std::io::Write::write_all(&mut { i }, b"text\n").unwrap();
    let all = [o, e].map(|mut f| {
        let mut out = String::new();
        f.read_to_string(&mut out).unwrap();
        out
    });
    // SAFETY: as above.
    unsafe { libc::dup2(kept, 1) };
    assert_eq!(all, ["got text\n", "error\n"]);
    assert!(s.child.wait().unwrap().success());
}

/// The slots from number 3 on: a pipe, a free number, a file, and a descriptor that this process has with the same
/// number.
#[test]
fn more_than_3_descriptors() {
    if std::env::var_os(ALONE).is_none() {
        return alone("more_than_3_descriptors", || {
            // SAFETY: dup2 reads no memory; this process has no use of the number.
            unsafe { libc::dup2(1, 7) };
            Ok(())
        });
    }
    let (mut from, to) = std::io::pipe().unwrap();
    let to = File::from(OwnedFd::from(to));
    let code = "echo three >&3; echo five >&5; test -e /dev/fd/4 || echo no four >&5; test -e /dev/fd/7 && echo seven >&5";
    let slots = vec![
        Slot::Null,
        Slot::Inherit,
        Slot::Inherit,
        Slot::Pipe,
        Slot::Nothing,
        Slot::File(to),
        Slot::Nothing,
        Slot::Inherit,
    ];
    let mut s = start(shell(code), slots).unwrap();
    let mut three = String::new();
    let pipe = s.pipes[3].take().unwrap();
    File::from(pipe).read_to_string(&mut three).unwrap();
    let mut five = String::new();
    from.read_to_string(&mut five).unwrap();
    assert!(s.child.wait().unwrap().success());
    assert_eq!(
        (three.as_str(), five.as_str()),
        ("three\n", "five\nno four\nseven\n")
    );
    let e = start(
        shell(""),
        vec![
            Slot::Null,
            Slot::Null,
            Slot::Null,
            Slot::Nothing,
            Slot::Inherit,
            Slot::Inherit,
        ],
    );
    let e = e.map(|_| ()).unwrap_err();
    assert_eq!(e.raw_os_error(), Some(libc::EBADF));
}

/// The child is the leader of its session.
#[test]
fn a_session_of_its_own() {
    for session in [true, false] {
        let mut p = program(&["sleep", "100"]);
        p.session = session;
        let mut child = run(p);
        let pid = child.id().cast_signed();
        // SAFETY: getsid reads no memory.
        let is_leader = unsafe { libc::getsid(pid) } == pid;
        child.kill(9).unwrap();
        child.wait().unwrap();
        assert_eq!(is_leader, session);
    }
}

/// Root can start a child as another user; it is in no group of root then, also with `gid` alone.
#[test]
fn another_user() {
    let ids = |uid, gid| {
        let mut p = shell("echo $(id -u) $(id -G)");
        (p.uid, p.gid) = (uid, gid);
        output(p)
    };
    // SAFETY: geteuid reads no memory.
    if unsafe { libc::geteuid() } == 0 {
        assert_eq!(ids(None, Some(1234)).unwrap().0, "0 1234\n");
        assert_eq!(ids(Some(1235), Some(1234)).unwrap().0, "1235 1234\n");
    } else {
        let e = ids(Some(0), None).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EPERM));
    }
}

/// A pipe of one child does not get into a child that another thread starts at the same time: its reader
/// would wait for that one too.
#[test]
fn starts_on_2_threads() {
    let long = std::thread::spawn(|| {
        let mut all: Vec<Child> = Vec::new();
        for _ in 0..100 {
            all.push(run(program(&["/bin/sleep", "20"])));
        }
        all
    });
    let begin = Instant::now();
    for _ in 0..100 {
        assert_eq!(output(shell("echo x")).unwrap().0, "x\n");
    }
    assert!(begin.elapsed() < Duration::from_secs(19));
    for mut child in long.join().unwrap() {
        child.kill(9).unwrap();
        child.wait().unwrap();
    }
}

/// A pipe that another thread makes at the same moment does not get into a child, also on macOS, where it has
/// no close-on-exec for a moment: its reader would wait for the end of that child. (The limit is far above the
/// life of the children that other tests start with `std::process`, which can get such a pipe.)
#[test]
fn a_child_gets_no_pipe_of_another_thread() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DONE: AtomicBool = AtomicBool::new(false);
    let pipes = std::thread::spawn(|| {
        let mut slow = 0;
        while !DONE.load(Ordering::Relaxed) {
            let (mut reader, writer) = std::io::pipe().unwrap();
            drop(writer);
            let begin = Instant::now();
            assert_eq!(reader.read(&mut [0; 8]).unwrap(), 0);
            slow += u32::from(begin.elapsed() > Duration::from_secs(10));
        }
        slow
    });
    let mut all: Vec<Child> = Vec::new();
    for _ in 0..200 {
        all.push(run(program(&["/bin/sleep", "30"])));
    }
    DONE.store(true, Ordering::Relaxed);
    assert_eq!(pipes.join().unwrap(), 0);
    for mut child in all {
        child.kill(9).unwrap();
        child.wait().unwrap();
    }
}
