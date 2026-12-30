#[cfg(unix)]
use std::io::Read as _;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;

/// A program that copies its stdin to its stdout (`cat`), and the 2 pipes.
fn cat() -> (Child, PipeWriter, PipeReader) {
    let mut command = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/d", "/c", "more"]);
        c
    } else {
        Command::new("cat")
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (i, o) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let writer = PipeWriter::new(i.into()).unwrap();
    (child, writer, PipeReader::new(o.into()).unwrap())
}

/// A program that neither reads nor writes for a long time.
fn sleeper() -> (Child, PipeWriter, PipeReader) {
    let mut command = if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-Command", "Start-Sleep 60"]);
        c
    } else {
        let mut c = Command::new("sleep");
        c.arg("60");
        c
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (i, o) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let writer = PipeWriter::new(i.into()).unwrap();
    (child, writer, PipeReader::new(o.into()).unwrap())
}

fn end(mut child: Child) {
    let _ = child.kill();
    child.wait().unwrap();
}

#[test]
#[cfg_attr(miri, ignore)]
fn bytes_go_through() {
    let (child, mut writer, mut reader) = cat();
    let bell = Bell::new().unwrap();
    assert!(writer.start(b"one line\n".to_vec()).unwrap());
    assert!(writer.start(Vec::new()).unwrap());
    drop(writer);
    let mut all: Vec<u8> = Vec::new();
    let mut buf = [0; 100];
    while let Some(n @ 1..) = reader.read(&mut buf, &bell).unwrap() {
        all.extend_from_slice(&buf[..n]);
    }
    // (`more` adds an empty line)
    let text = String::from_utf8(all).unwrap();
    assert_eq!(text.trim_end(), "one line");
    assert_eq!(reader.read(&mut buf, &bell).unwrap(), Some(0));
    end(child);
}

/// A start never waits, also if nobody reads; the bytes that fit are in the pipe when it comes back, also
/// if the writer goes away then. The rest needs the reader.
#[test]
#[cfg_attr(miri, ignore)]
fn a_start_writes_in_the_call() {
    let (child, mut writer, _reader) = sleeper();
    assert!(writer.start(vec![b'x'; 5000]).unwrap());
    let begin = Instant::now();
    assert!(!writer.start(vec![b'y'; 5_000_000]).unwrap());
    assert!(begin.elapsed() < Duration::from_secs(5));
    end(child);

    // The own pipe: what is in it after the call, with no other thread.
    #[cfg(unix)]
    {
        let (mut from, to) = std::io::pipe().unwrap();
        let mut writer = PipeWriter::new(to.into()).unwrap();
        assert!(writer.start(b"in the call".to_vec()).unwrap());
        drop(writer);
        let mut text = String::new();
        from.read_to_string(&mut text).unwrap();
        assert_eq!(text, "in the call");
    }
}

/// A start writes no more than a pipe holds, also if the reader is as fast as the writer: the thread of the
/// loop goes on.
#[cfg(unix)]
#[test]
#[cfg_attr(miri, ignore)]
fn a_fast_reader_holds_no_start() {
    let (mut from, to) = std::io::pipe().unwrap();
    let reader =
        std::thread::spawn(move || std::io::copy(&mut from, &mut std::io::sink()).unwrap());
    let bell = Bell::new().unwrap();
    let mut writer = PipeWriter::new(to.into()).unwrap();
    for _ in 0..500 {
        assert!(!writer.start(vec![b'x'; 65_537]).unwrap());
        assert!(writer.finish(&bell).unwrap().is_some());
    }
    drop(writer);
    assert_eq!(reader.join().unwrap(), 500 * 65_537);
}

/// A large text to a program that copies it: the rest goes out in `finish`.
#[test]
#[cfg_attr(miri, ignore)]
fn the_rest_goes_out() {
    let (child, mut writer, mut reader) = cat();
    let line = "a line of a text that is long enough\r\n";
    let text = line.repeat(20_000);
    let bell = Arc::new(Bell::new().unwrap());
    let done = writer.start(text.clone().into_bytes()).unwrap();
    assert!(!done);
    let heard = Arc::clone(&bell);
    let thread = std::thread::spawn(move || writer.finish(&heard).unwrap());
    let mut all: Vec<u8> = Vec::new();
    let mut buf = vec![0; 1 << 16];
    while let Some(n @ 1..) = reader.read(&mut buf, &bell).unwrap() {
        all.extend_from_slice(&buf[..n]);
    }
    assert_eq!(thread.join().unwrap(), Some(()));
    let got = String::from_utf8(all).unwrap();
    assert_eq!(got.matches(line.trim_end()).count(), 20_000);
    end(child);
}

/// The bell ends a read and a finish that wait; later ones come back too, after a short time. The writer
/// goes away with a call that runs.
#[test]
#[cfg_attr(miri, ignore)]
fn the_bell() {
    let (child, mut writer, mut reader) = sleeper();
    let bell = Arc::new(Bell::new().unwrap());
    assert!(!writer.start(vec![b'x'; 5_000_000]).unwrap());
    let begin = Instant::now();
    let threads = [
        std::thread::spawn({
            let bell = Arc::clone(&bell);
            move || {
                assert_eq!(writer.finish(&bell).unwrap(), None);
                assert_eq!(writer.finish(&bell).unwrap(), None);
            }
        }),
        std::thread::spawn({
            let bell = Arc::clone(&bell);
            move || {
                let mut buf = [0; 10];
                for _ in 0..3 {
                    assert_eq!(reader.read(&mut buf, &bell).unwrap(), None);
                }
            }
        }),
    ];
    std::thread::sleep(Duration::from_millis(100));
    assert!(threads.iter().all(|t| !t.is_finished()));
    bell.ring();
    bell.ring();
    for t in threads {
        t.join().unwrap();
    }
    assert!(begin.elapsed() < Duration::from_secs(20));
    end(child);
}

/// After the bell bytes still come through: only one of the pipes of a child was closed.
#[test]
#[cfg_attr(miri, ignore)]
fn bytes_after_the_bell() {
    let (child, mut writer, mut reader) = cat();
    let bell = Bell::new().unwrap();
    bell.ring();
    assert!(writer.start(b"text\n".to_vec()).unwrap());
    drop(writer);
    let mut all: Vec<u8> = Vec::new();
    let mut buf = [0; 100];
    loop {
        match reader.read(&mut buf, &bell).unwrap() {
            Some(0) => break,
            Some(n) => all.extend_from_slice(&buf[..n]),
            None => {}
        }
    }
    assert_eq!(String::from_utf8(all).unwrap().trim_end(), "text");
    end(child);
}

/// Another thread knows that a finish which waits comes back now. It holds no pipe open.
#[test]
#[cfg_attr(miri, ignore)]
fn a_probe() {
    #[cfg(target_os = "macos")]
    const CHILD: &str = "EP9_OS_PIPE_PROBE";
    #[cfg(target_os = "macos")]
    const DONE: i32 = 42;
    #[cfg(target_os = "macos")]
    {
        // macOS has no atomic pipe2(O_CLOEXEC), so a sibling test's `std::process` child can
        // inherit a pipe fd and keep it open. Isolate the pipe in a child process and signal
        // completion via a distinct exit code so this parent opens no capture pipes or temp files.
        if std::env::var_os(CHILD).is_none() {
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "pipe::tests::a_probe", "--nocapture"])
                .stdout(Stdio::null())
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(DONE), "{status:?}");
            return;
        }
    }
    let (child, mut writer, _reader) = sleeper();
    let probe = writer.probe();
    assert!(!writer.start(vec![b'x'; 5_000_000]).unwrap());
    assert!(!probe.ends());
    end(child);
    let begin = Instant::now();
    while !probe.ends() {
        // (unix: at once)
        assert!(cfg!(windows) && begin.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(writer.finish(&Bell::new().unwrap()).is_err());
    drop(writer);
    assert!(!probe.ends());
    #[cfg(target_os = "macos")]
    if std::env::var_os(CHILD).is_some() {
        std::process::exit(DONE);
    }
}

/// The reader is gone: an error, and no signal ends this process.
#[test]
#[cfg_attr(miri, ignore)]
fn a_broken_pipe() {
    let (child, mut writer, _reader) = sleeper();
    assert!(!writer.start(vec![b'x'; 5_000_000]).unwrap());
    end(child);
    let e = writer.finish(&Bell::new().unwrap()).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe);
    let e = writer.start(vec![b'x']).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe);
}
