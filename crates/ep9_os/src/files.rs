//! Calls on files: those that std has no stable form of (`access`, the clone of a file, the numbers of a file
//! system; on Windows the identity of a file, a junction, the read-only mark of an open file), and those that
//! std has, in a form that costs nothing at the start of a program (`files/linux.rs`).

use std::fs::File;
use std::io;
use std::path::Path;
use std::time::SystemTime;

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
#[path = "files/linux.rs"]
pub(crate) mod sys;
#[cfg(all(unix, not(target_os = "linux")))]
#[allow(unsafe_code)]
#[path = "files/macos.rs"]
pub(crate) mod sys;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "files/windows.rs"]
pub(crate) mod sys;
#[cfg(not(target_os = "linux"))]
#[path = "files/with_std.rs"]
mod with_std;

#[cfg(all(unix, not(target_os = "linux")))]
pub use sys::clone_to;
#[cfg(target_os = "linux")]
pub use sys::{
    Copying, chmod, chown, fchmod, fchown, hard_link, lchown, remove_dir, rename, set_file_times,
    set_len, set_times, symlink, sync_data,
};
#[cfg(windows)]
pub use sys::{FileId, id, make_junction, open_for_attributes, remove_dir, rename, set_read_only};
#[cfg(not(target_os = "linux"))]
pub use with_std::*;

/// The times of a file that a call sets. `None`: this one stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Times {
    pub accessed: Option<SystemTime>,
    pub modified: Option<SystemTime>,
}

/// Can this process read (4), write (2) or run (1) the file `path`? The bits of `mode`; 0: is it there?
/// On Windows only a read-only file refuses, and only bit 2.
pub fn access(path: &Path, mode: i32) -> io::Result<()> {
    sys::access(path, mode)
}

/// `to` shares the blocks of `from` until one of them changes (Linux, on a file system that can do it).
pub fn clone_file(from: &File, to: &File) -> io::Result<()> {
    sys::clone_file(from, to)
}

/// The bytes and the numbers of the file go to the disk (`fsync`).
pub fn sync_all(file: &File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    return sys::sync(file);
    #[cfg(not(target_os = "macos"))]
    file.sync_all()
}

/// The numbers of a file system (`statfs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemStats {
    pub kind: u64,
    pub block_size: u64,
    pub fragment_size: u64,
    pub blocks: u64,
    pub free: u64,
    pub available: u64,
    pub files: u64,
    pub free_files: u64,
}

/// The file system that has `path`.
pub fn system_stats(path: &Path) -> io::Result<SystemStats> {
    sys::system_stats(path)
}

/// Is the file a terminal?
fn is_terminal(file: &File) -> bool {
    #[cfg(target_os = "linux")]
    return sys::is_terminal(file);
    #[cfg(not(target_os = "linux"))]
    std::io::IsTerminal::is_terminal(file)
}

/// Can a call on this file wait for another program: is it a pipe, a socket or (`write`: not) a terminal?
/// It stays so as long as the file is open.
pub fn is_pipe(file: &File, write: bool) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt as _;
        let Ok(kind) = file.metadata().map(|m| m.file_type()) else {
            return false;
        };
        kind.is_fifo() || kind.is_socket() || (!write && kind.is_char_device() && is_terminal(file))
    }
    #[cfg(windows)]
    {
        sys::is_pipe(file) || (!write && is_terminal(file))
    }
}

/// The most bytes that a pipe takes at once if it takes any (POSIX: at least 512).
#[cfg(unix)]
const AT_ONCE: usize = 512;

/// `file` is a pipe ([`is_pipe`]): will a read end now, because bytes or the end are there?
/// (False for a terminal: it is asked nothing.)
pub fn can_read_now(file: &File) -> bool {
    #[cfg(unix)]
    return !is_terminal(file) && sys::ready(file, false);
    #[cfg(windows)]
    sys::can_read_now(file)
}

/// `file` is a pipe ([`is_pipe`]): will a write of `count` bytes end now, because there is room? (Windows
/// has no question for it: false.)
pub fn can_write_now(file: &File, count: usize) -> bool {
    #[cfg(unix)]
    return count <= AT_ONCE && sys::ready(file, true);
    #[cfg(windows)]
    {
        let _ = (file, count);
        false
    }
}

/// Copies at most `most` bytes with one read; their count, 0 at the end.
#[cfg(unix)]
fn read_and_write(
    mut from: &File,
    mut to: &File,
    most: usize,
    buf: &mut Vec<u8>,
) -> io::Result<u64> {
    use std::io::{Read as _, Write as _};
    if buf.is_empty() {
        buf.resize(1 << 18, 0);
    }
    let room = most.min(buf.len());
    loop {
        match from.read(buf.get_mut(..room).unwrap_or_default()) {
            Ok(n) => {
                to.write_all(buf.get(..n).unwrap_or_default())?;
                return Ok(n as u64);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    //! Miri runs the tests that ask the system for nothing (`miri, ignore`: it knows few of these calls).
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ep9_os-{}-{name}", std::process::id()))
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn access_of_a_file() {
        let path = temp("access");
        let missing = access(&path, 0).map_err(|e| e.kind());
        assert_eq!(missing, Err(io::ErrorKind::NotFound));
        std::fs::write(&path, "x").unwrap();
        assert!(access(&path, 0).is_ok());
        assert!(access(&path, 6).is_ok());
        std::fs::remove_file(&path).unwrap();
        assert!(access(Path::new("a\0b"), 0).is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_clone_has_the_bytes_or_fails() {
        let (from, to) = (temp("from"), temp("to"));
        std::fs::write(&from, "some bytes").unwrap();
        let src = File::open(&from).unwrap();
        let dst = File::create(&to).unwrap();
        // (not every file system can do it)
        if clone_file(&src, &dst).is_ok() {
            assert_eq!(std::fs::read(&to).unwrap(), b"some bytes");
        }
        drop((src, dst));
        std::fs::remove_file(&from).unwrap();
        std::fs::remove_file(&to).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn names_and_folders() {
        let dir = temp("names");
        std::fs::create_dir(&dir).unwrap();
        let (a, b, c) = (dir.join("a"), dir.join("b"), dir.join("c"));
        std::fs::write(&a, "x").unwrap();
        hard_link(&a, &b).unwrap();
        rename(&b, &c).unwrap();
        assert!(!b.exists());
        assert_eq!(std::fs::read(&c).unwrap(), b"x");
        assert_eq!(
            rename(&b, &c).map_err(|e| e.kind()),
            Err(io::ErrorKind::NotFound)
        );
        assert_eq!(
            hard_link(&a, &c).map_err(|e| e.kind()),
            Err(io::ErrorKind::AlreadyExists)
        );
        // (a folder with files in it, a file, a folder)
        assert!(remove_dir(&dir).is_err() && dir.exists());
        assert!(remove_dir(&a).is_err() && a.exists());
        std::fs::remove_file(&a).unwrap();
        std::fs::remove_file(&c).unwrap();
        remove_dir(&dir).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn times_and_length() {
        use std::time::{Duration, UNIX_EPOCH};
        let path = temp("times");
        std::fs::write(&path, "0123456789").unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        set_len(&file, 4).unwrap();
        sync_data(&file).unwrap();
        sync_all(&file).unwrap();
        #[cfg(target_os = "macos")]
        for sync in [sync_data, sync_all] {
            sync(&File::open("/dev/null").unwrap()).unwrap();
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"0123");
        assert!(set_len(&file, u64::MAX).is_err());

        let at = |s: u64| Some(UNIX_EPOCH + Duration::from_secs(s) + Duration::from_millis(250));
        let read = || {
            let m = std::fs::metadata(&path).unwrap();
            (m.accessed().ok(), m.modified().ok())
        };
        let both = Times {
            accessed: at(1_000_000_000),
            modified: at(1_100_000_000),
        };
        set_times(&path, &both, true).unwrap();
        assert_eq!(read(), (both.accessed, both.modified));
        // (None: this one stays)
        let one = Times {
            accessed: None,
            modified: at(1_200_000_000),
        };
        set_file_times(&file, &one).unwrap();
        assert_eq!(read(), (both.accessed, one.modified));
        assert!(set_times(&temp("no file"), &both, true).is_err());
        drop(file);
        std::fs::remove_file(&path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore)]
    fn links_modes_and_owners() {
        use std::os::unix::fs::MetadataExt as _;
        use std::time::{Duration, UNIX_EPOCH};
        let (path, link) = (temp("mode"), temp("mode-link"));
        std::fs::write(&path, "x").unwrap();
        symlink(&path, &link).unwrap();
        assert_eq!(std::fs::read_link(&link).unwrap(), path);
        let info = || std::fs::metadata(&path).unwrap();
        chmod(&link, 0o640).unwrap();
        assert_eq!(info().mode() & 0o7777, 0o640);
        let file = File::open(&path).unwrap();
        fchmod(&file, 0o600).unwrap();
        assert_eq!(info().mode() & 0o7777, 0o600);
        // (the owner that it has, and no change)
        let (uid, gid) = (Some(info().uid()), Some(info().gid()));
        chown(&path, uid, None).unwrap();
        lchown(&link, None, gid).unwrap();
        fchown(&file, uid, gid).unwrap();
        assert_eq!((Some(info().uid()), Some(info().gid())), (uid, gid));

        let old = info().modified().unwrap();
        let time = UNIX_EPOCH - Duration::from_millis(1_500);
        let times = Times {
            accessed: None,
            modified: Some(time),
        };
        set_times(&link, &times, false).unwrap();
        assert_eq!(info().modified().unwrap(), old);
        let of_link = std::fs::symlink_metadata(&link).unwrap();
        assert_eq!(of_link.modified().unwrap(), time);
        std::fs::remove_file(&link).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(chmod(&path, 0o600).is_err() && symlink(Path::new("a\0b"), &path).is_err());
    }

    /// Copies until the end, or `limit` bytes, in steps of `most`.
    #[cfg(unix)]
    fn copy(from: &File, to: &File, limit: u64, most: u64) -> io::Result<()> {
        let (mut copying, mut left) = (Copying::default(), limit);
        while left > 0 {
            match copying.next(from, to, left.min(most))? {
                0 => break,
                n => left -= n,
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_copy_has_all_bytes_from_the_place_on() {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let (from, to) = (temp("copy-from"), temp("copy-to"));
        let all = u64::MAX;
        for size in [0, 1, 511, 512, 513, 300_000] {
            let bytes: Vec<u8> = (0..size).map(|i: u32| (i % 251) as u8).collect();
            std::fs::write(&from, &bytes).unwrap();
            for most in [all, 70_000] {
                let (src, dest) = (File::open(&from).unwrap(), File::create(&to).unwrap());
                copy(&src, &dest, all, most).unwrap();
                assert!(std::fs::read(&to).unwrap() == bytes, "{size}");
            }
            let mut src = File::open(&from).unwrap();
            let start = u64::from(size / 3);
            src.seek(SeekFrom::Start(start)).unwrap();
            copy(&src, &File::create(&to).unwrap(), all, all).unwrap();
            let rest = &bytes[start as usize..];
            assert!(std::fs::read(&to).unwrap() == rest, "{size}");
            // (a file that grows while it is copied: only the bytes that it had)
            let half = bytes.len() / 2;
            let (src, dest) = (File::open(&from).unwrap(), File::create(&to).unwrap());
            copy(&src, &dest, half as u64, all).unwrap();
            assert!(std::fs::read(&to).unwrap() == bytes[..half], "{size}");
        }
        // The kernel says of these files that they have no bytes, or it cannot copy them itself.
        #[cfg(target_os = "linux")]
        {
            let src = File::open("/proc/self/mounts").unwrap();
            copy(&src, &File::create(&to).unwrap(), all, all).unwrap();
            assert!(std::fs::metadata(&to).unwrap().len() > 0);
        }
        let mut pair = std::io::pipe().unwrap();
        std::io::Write::write_all(&mut pair.1, b"in a pipe").unwrap();
        drop(pair.1);
        let mut text = String::new();
        let src = File::from(std::os::fd::OwnedFd::from(pair.0));
        copy(&src, &File::create(&to).unwrap(), all, all).unwrap();
        File::open(&to).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "in a pipe");
        // (a file that was opened only to read)
        let (src, dest) = (File::open(&from).unwrap(), File::open(&to).unwrap());
        assert!(copy(&src, &dest, 9, all).is_err());
        // (macOS: a new file with shared blocks, if the file system can do it)
        #[cfg(target_os = "macos")]
        {
            assert!(clone_to(&src, &to).is_err(), "it is there");
            std::fs::remove_file(&to).unwrap();
            if clone_to(&src, &to).is_ok() {
                assert_eq!(std::fs::read(&to).unwrap(), std::fs::read(&from).unwrap());
            } else {
                std::fs::write(&to, "").unwrap();
            }
        }
        std::fs::remove_file(&from).unwrap();
        std::fs::remove_file(&to).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_pipe_says_if_a_call_would_wait() {
        #[cfg(unix)]
        type Owned = std::os::fd::OwnedFd;
        #[cfg(windows)]
        type Owned = std::os::windows::io::OwnedHandle;
        let (read, write) = std::io::pipe().unwrap();
        let (read, write) = (
            File::from(Owned::from(read)),
            File::from(Owned::from(write)),
        );
        assert!(is_pipe(&read, false) && is_pipe(&write, true));
        assert!(!can_read_now(&read), "no bytes yet");
        assert_eq!(can_write_now(&write, 9), cfg!(unix));
        assert!(!can_write_now(&write, 100_000));
        std::io::Write::write_all(&mut &write, b"x").unwrap();
        assert!(can_read_now(&read));
        std::io::Read::read_exact(&mut &read, &mut [0]).unwrap();
        assert!(!can_read_now(&read));
        drop(write);
        assert!(can_read_now(&read), "the end");
        let path = temp("no-pipe");
        std::fs::write(&path, "x").unwrap();
        assert!(!is_pipe(&File::open(&path).unwrap(), false));
        std::fs::remove_file(&path).unwrap();
    }

    /// The kernel and the C library agree on what a terminal is.
    #[cfg(target_os = "linux")]
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_terminal() {
        use std::io::IsTerminal as _;
        for (path, is) in [("/dev/ptmx", true), ("/dev/null", false)] {
            let file = File::options().read(true).write(true).open(path);
            let file = file.unwrap();
            assert_eq!((is_terminal(&file), file.is_terminal()), (is, is), "{path}");
            assert_eq!(is_pipe(&file, false), is, "{path}");
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn the_numbers_of_a_file_system() {
        let s = system_stats(&std::env::temp_dir()).unwrap();
        assert!(
            s.block_size > 0 && s.blocks >= s.free && s.free >= s.available,
            "{s:?}"
        );
        assert!(system_stats(&temp("none")).is_err());
    }

    #[cfg(windows)]
    #[test]
    #[cfg_attr(miri, ignore)]
    fn identity_junction_and_read_only() {
        let (dir, a, b, link) = (temp("d"), temp("a"), temp("b"), temp("j"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(&a, "a").unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        let id_of = |p: &Path| id(&open_for_attributes(p, true).unwrap()).unwrap();
        assert_eq!(
            (id_of(&a).device, id_of(&a).index),
            (id_of(&b).device, id_of(&b).index)
        );
        assert_ne!(id_of(&a).index, id_of(&dir).index);
        assert_eq!(id_of(&a).links, 2);

        std::fs::write(dir.join("x"), "x").unwrap();
        make_junction(&dir, &link).unwrap();
        assert_eq!(std::fs::read(link.join("x")).unwrap(), b"x");
        assert_eq!(std::fs::read_link(&link).unwrap(), dir);
        assert_eq!(id_of(&link).index, id_of(&dir).index);
        assert!(make_junction(Path::new("x"), &temp("k")).is_err());
        std::fs::remove_dir(&link).unwrap();

        // (libuv: no folder takes the place of another one, not even of an empty one)
        std::fs::create_dir(&link).unwrap();
        assert!(rename(&dir, &link).is_err() && dir.join("x").exists());
        remove_dir(&link).unwrap();

        let file = File::open(&a).unwrap();
        set_read_only(&file, true).unwrap();
        assert!(std::fs::metadata(&a).unwrap().permissions().readonly());
        assert!(access(&a, 2).is_err() && access(&a, 4).is_ok());
        set_read_only(&file, false).unwrap();
        assert!(access(&a, 2).is_ok());
        drop(file);
        std::fs::remove_file(&a).unwrap();
        std::fs::remove_file(&b).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
