//! Calls on files that std has no stable form of: `access`, the clone of a file, the numbers of a file
//! system; on Windows the identity of a file, a junction, the read-only mark of an open file.

use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(unix)]
#[allow(unsafe_code)]
#[path = "files/unix.rs"]
mod sys;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "files/windows.rs"]
mod sys;

#[cfg(windows)]
pub use sys::{FileId, id, make_junction, open_for_attributes, set_read_only};

/// Can this process read (4), write (2) or run (1) the file `path`? The bits of `mode`; 0: is it there?
/// On Windows only a read-only file refuses, and only bit 2.
pub fn access(path: &Path, mode: i32) -> io::Result<()> {
    sys::access(path, mode)
}

/// `to` shares the blocks of `from` until one of them changes (Linux, on a file system that can do it).
pub fn clone_file(from: &File, to: &File) -> io::Result<()> {
    sys::clone_file(from, to)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ep9_os-{}-{name}", std::process::id()))
    }

    #[test]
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
