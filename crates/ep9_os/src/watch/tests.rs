#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(any(target_os = "macos", windows))]
use std::sync::mpsc;
#[cfg(any(target_os = "macos", windows))]
use std::time::Duration;

use super::*;

/// A folder of its own for the test `name`.
fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ep9-os-watch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

#[cfg(target_os = "linux")]
#[test]
#[cfg_attr(miri, ignore)]
fn the_queue_tells_the_events_of_a_folder() {
    let dir = folder("queue");
    let queue = Queue::new().unwrap();
    let watch = queue.add(&dir).unwrap();
    let mut buf = vec![0; 4096];
    let none = queue.read(&mut buf).unwrap_err();
    assert_eq!(none.kind(), std::io::ErrorKind::WouldBlock);
    std::fs::write(dir.join("a"), "1").unwrap();
    std::fs::remove_file(dir.join("a")).unwrap();
    std::fs::remove_dir(&dir).unwrap();
    let n = queue.read(&mut buf).unwrap();
    let mut rest = buf.get(..n).unwrap();
    let mut seen = Vec::new();
    while let Some((raw, size)) = Queue::first(rest) {
        assert_eq!(raw.watch, watch);
        seen.push((raw.kind, raw.name.map(ToOwned::to_owned), raw.ended));
        rest = rest.get(size..).unwrap();
    }
    assert!(rest.is_empty());
    let a = || Some(OsString::from("a"));
    let want = vec![
        (Kind::Rename, a(), false),
        (Kind::Change, a(), false),
        (Kind::Rename, a(), false),
        (Kind::Rename, None, false),
        (Kind::Rename, None, true),
    ];
    assert_eq!(seen, want);
    assert_eq!(name_of(&dir).to_str(), dir.file_name().unwrap().to_str());
    assert_eq!(name_of(std::path::Path::new("a/")), "");
}

/// An event has 16 bytes and its name; a piece of one is none.
#[cfg(target_os = "linux")]
#[test]
fn a_cut_event_is_none() {
    assert!(Queue::first(&[]).is_none());
    let mut bytes = Vec::new();
    for word in [1_u32, 2, 0, 16] {
        bytes.extend(word.to_ne_bytes());
    }
    assert!(Queue::first(&bytes).is_none());
    bytes.extend([0; 16]);
    assert!(Queue::first(&bytes).is_some_and(|(raw, size)| size == 32 && raw.kind == Kind::Change));
}

#[cfg(target_os = "macos")]
#[test]
#[cfg_attr(miri, ignore)]
fn the_queue_tells_one_change_of_a_file() {
    let dir = folder("queue");
    let path = dir.join("a");
    std::fs::write(&path, "1").unwrap();
    assert!(File::open(&dir).unwrap().is_none());
    let file = File::open(&path).unwrap().unwrap();
    let queue = Queue::new().unwrap();
    queue.add(&file).unwrap();
    let read = || {
        let mut out = Vec::new();
        let r = queue.read(&mut out);
        r.map(|()| out)
    };
    assert_eq!(read().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    std::fs::write(&path, "22").unwrap();
    let one = read().unwrap();
    assert!(matches!(one.as_slice(), [f] if f.fd == file.fd() && f.kind == Kind::Change));
    std::fs::write(&path, "333").unwrap();
    assert!(read().is_err(), "it was not added again");
    queue.add(&file).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(!read().unwrap().is_empty());
    assert_eq!(file.name().unwrap(), "a");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The rules of libuv for the paths that the stream gives.
#[cfg(target_os = "macos")]
#[test]
fn the_events_of_a_stream() {
    const FILE: u32 = 0x1_0000;
    const FOLDER: u32 = 0x2_0000;
    let see = |path: &str, flags: u32, real: &str, recursive: bool| {
        let e = sys::event_for(path.as_bytes(), flags, real.as_bytes(), recursive)?;
        Some((e.kind, e.name.map(|n| n.into_string().unwrap())))
    };
    let named = |kind, name: &str| Some((kind, Some(name.to_owned())));
    assert_eq!(
        see("/a/b", FILE | 0x100, "/a", false),
        named(Kind::Rename, "b")
    );
    assert_eq!(
        see("/a/b", FILE | 0x1000, "/a", false),
        named(Kind::Change, "b")
    );
    assert_eq!(see("/a/b", FOLDER, "/a", false), named(Kind::Rename, "b"));
    assert_eq!(
        see("/a/b", FOLDER | 0x4000, "/a", false),
        named(Kind::Change, "b")
    );
    assert_eq!(see("/a/b/c", FILE | 0x1000, "/a", false), None);
    assert_eq!(
        see("/a/b/c", FILE | 0x1000, "/a", true),
        named(Kind::Change, "b/c")
    );
    assert_eq!(see("/ab/c", FILE | 0x1000, "/a", true), None);
    assert_eq!(
        see("/x/a", FOLDER | 0x200, "/x/a", false),
        named(Kind::Rename, "a")
    );
    assert_eq!(
        see("/x/a", FILE | 0x200, "/x/a", false),
        named(Kind::Change, "a")
    );
    assert_eq!(see("/a/b", 0x2, "/a", true), None);
    assert_eq!(
        see("/a", FILE | 0x1000, "/", false),
        named(Kind::Change, "/a")
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
#[cfg_attr(miri, ignore)]
fn folders_tell_of_their_files() {
    let dir = folder("folders");
    let inner = dir.join("inner");
    std::fs::create_dir(&inner).unwrap();
    let folders = Folders::new().unwrap();
    let (tx, rx) = mpsc::channel::<(u8, OsString)>();
    let add = |n: u8, recursive: bool| {
        let tx = tx.clone();
        let tell: Tell = Box::new(move |event| {
            if let Ok(Event {
                name: Some(name), ..
            }) = event
            {
                let _ = tx.send((n, name));
            }
        });
        folders.add(&dir, recursive, tell).unwrap()
    };
    let (flat, deep) = (add(1, false), add(2, true));
    let in_inner = std::path::Path::new("inner").join("f").into_os_string();
    // (the watch of macOS begins a moment after the call, also between the two writes: both come again until each
    // event is there)
    let want: [(u8, OsString); 3] = [(1, "a".into()), (2, "a".into()), (2, in_inner.clone())];
    let mut seen = Vec::new();
    for _ in 0..100 {
        std::fs::write(dir.join("a"), "1").unwrap();
        std::fs::write(inner.join("f"), "1").unwrap();
        while let Ok(event) = rx.recv_timeout(Duration::from_millis(100)) {
            seen.push(event);
        }
        if want.iter().all(|event| seen.contains(event)) {
            break;
        }
    }
    assert!(want.iter().all(|event| seen.contains(event)), "{seen:?}");
    assert!(!seen.contains(&(1, in_inner)), "{seen:?}");
    folders.remove(flat);
    folders.remove(deep);
    while rx.recv_timeout(Duration::from_millis(300)).is_ok() {}
    std::fs::write(dir.join("b"), "1").unwrap();
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    drop(folders);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A path that is too long for a stream, because the system takes each syllable apart: an error, and each count of
/// the shared state is given back once.
#[cfg(target_os = "macos")]
#[test]
fn a_path_that_no_stream_takes_is_an_error() {
    let mut dir = folder("long");
    let top = dir.clone();
    for _ in 0..4 {
        dir.push("\u{d55c}".repeat(40));
    }
    std::fs::create_dir_all(&dir).unwrap();
    for _ in 0..20 {
        let folders = Folders::new().unwrap();
        let (tell, told) = mpsc::channel();
        folders
            .add(&dir, false, Box::new(move |e| _ = tell.send(e.is_err())))
            .unwrap();
        assert!(told.recv_timeout(Duration::from_secs(20)).unwrap());
        drop(folders);
        // (the last count is gone: the sender in it, too)
        let end = told.recv_timeout(Duration::from_secs(20)).unwrap_err();
        assert_eq!(end, mpsc::RecvTimeoutError::Disconnected);
    }
    std::fs::remove_dir_all(&top).unwrap();
}
