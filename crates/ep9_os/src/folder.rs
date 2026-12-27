//! An open folder. What is in it is reached through the folder itself and not by a path.
//!
//! ```text
//!  remove "t/sub/f"        the system looks up t and sub again: if another program put a link at the
//!                          place of `sub`, the file f behind the link goes away
//!  `sub` is a [`Folder`]   remove "f" in it: it stays the folder that was opened, whatever has its name now
//! ```
//!
//! So a removal never leaves the tree, and a folder that was checked once needs no second check. No function here
//! follows a link: a link is a file, and a link in the place of a folder or of a file does not open (on Windows
//! it opens as itself, a folder with nothing in it). A name is one name: the caller gives no `/`.
//!
//! `rm` of `node:fs` goes through it on all systems, the code cache of the binary on Linux and macOS: only there it
//! opens and makes files. What it makes is for this user only: a folder has the rights 0o700, a file 0o600.

use std::ffi::OsString;

#[cfg(unix)]
#[path = "folder/unix.rs"]
mod sys;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "folder/windows.rs"]
mod sys;

pub use sys::{Folder, Room};
#[cfg(unix)]
pub use sys::{Info, Open, keeps_owners};

/// What the folder says about a name in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// No folder: a file, a link, a pipe.
    File,
    Folder,
    /// Some file systems do not say it.
    Unknown,
}

/// A name in a folder.
pub type Entry = (OsString, Kind);

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;
    use std::ffi::OsStr;
    use std::io::ErrorKind;
    #[cfg(unix)]
    use std::io::{Read as _, Write as _};
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt as _, symlink};

    /// A new folder, on Unix by a path with no link in it.
    fn temp(name: &str) -> std::path::PathBuf {
        let name = format!("ep9_os-folder-{}-{name}", std::process::id());
        let above = std::env::temp_dir();
        #[cfg(unix)]
        let above = above.canonicalize().unwrap();
        let path = above.join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir(&path).unwrap();
        path
    }

    fn names(folder: &mut Folder) -> Vec<Entry> {
        let (mut room, mut out) = (Room::default(), Vec::new());
        while folder.read(&mut room, &mut out).unwrap() {}
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn kind<T>(r: std::io::Result<T>) -> Option<ErrorKind> {
        r.err().map(|e| e.kind())
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn names_and_removals() {
        let top = temp("a");
        std::fs::create_dir_all(top.join("sub")).unwrap();
        for name in ["b", "\u{e9}t\u{e9}", "a long name with spaces"] {
            std::fs::write(top.join(name), "x").unwrap();
        }
        std::fs::write(top.join("sub").join("in"), "x").unwrap();
        let mut folder = Folder::open(&top).unwrap();
        let list = names(&mut folder);
        assert_eq!(list.len(), 4);
        for (name, kind) in &list {
            let want = if name == "sub" {
                Kind::Folder
            } else {
                Kind::File
            };
            assert!(*kind == want || *kind == Kind::Unknown, "{name:?} {kind:?}");
        }
        let sub = OsStr::new("sub");
        assert!(folder.remove_folder(sub).is_err(), "it is not empty");
        assert!(folder.remove_file(sub).is_err() || cfg!(windows));
        let none = OsStr::new("none");
        assert_eq!(kind(folder.remove_file(none)), Some(ErrorKind::NotFound));
        assert!(folder.folder(OsStr::new("b")).is_err(), "a file");
        // The folder keeps its place when its name changes.
        let mut inner = folder.folder(sub).unwrap();
        std::fs::rename(top.join("sub"), top.join("other")).unwrap();
        assert_eq!(names(&mut inner).len(), 1);
        inner.remove_file(OsStr::new("in")).unwrap();
        drop(inner);
        folder.remove_folder(OsStr::new("other")).unwrap();
        for (name, _) in list.iter().filter(|(name, _)| name != "sub") {
            folder.remove_file(name).unwrap();
        }
        drop(folder);
        crate::files::remove_dir(&top).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn many_names_come_in_parts() {
        let top = temp("many");
        for i in 0..3000 {
            std::fs::write(top.join(format!("a name of some length {i}")), "").unwrap();
        }
        let mut folder = Folder::open(&top).unwrap();
        let (mut room, mut out) = (Room::default(), Vec::new());
        assert!(folder.read(&mut room, &mut out).unwrap());
        assert!(out.len() < 3000, "one step has a limit");
        while folder.read(&mut room, &mut out).unwrap() {}
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out.dedup();
        assert_eq!(out.len(), 3000);
        for (name, _) in &out {
            folder.remove_file(name).unwrap();
        }
        drop(folder);
        crate::files::remove_dir(&top).unwrap();
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_link_is_no_folder_and_no_file() {
        let (top, outside) = (temp("l"), temp("outside"));
        std::fs::write(outside.join("keep"), "x").unwrap();
        symlink(&outside, top.join("link")).unwrap();
        symlink(outside.join("keep"), top.join("file")).unwrap();
        assert!(Folder::open(&top.join("link")).is_err());
        let folder = Folder::open(&top).unwrap();
        let (link, file) = (OsStr::new("link"), OsStr::new("file"));
        assert!(folder.folder(link).is_err());
        assert!(folder.remove_folder(link).is_err());
        for open in [Open::Read, Open::Append, Open::New] {
            assert!(folder.file(file, open).is_err(), "{open:?}");
        }
        // (a file in a folder: a link in each of the 2 places)
        let (sub, keep) = (OsStr::new("sub"), OsStr::new("keep"));
        std::fs::create_dir(top.join("sub")).unwrap();
        symlink(outside.join("keep"), top.join("sub").join("file")).unwrap();
        std::fs::write(top.join("sub").join("keep"), "y").unwrap();
        assert!(folder.file_in(link, keep).is_err());
        assert!(folder.file_in(sub, file).is_err());
        assert_eq!(kind(folder.file_in(sub, link)), Some(ErrorKind::NotFound));
        let mut text = String::new();
        let mut inner = folder.file_in(sub, keep).unwrap();
        inner.read_to_string(&mut text).unwrap();
        assert_eq!(text, "y");
        for name in [link, file] {
            assert_eq!(folder.info_of(name).unwrap().mode & 0o170_000, 0o120_000);
            folder.remove_file(name).unwrap();
        }
        assert_eq!(std::fs::read(outside.join("keep")).unwrap(), b"x");
        // (the way back to the folder above, and the same folder found again)
        folder.make_folder(OsStr::new("d")).unwrap();
        let inner = folder.folder(OsStr::new("d")).unwrap();
        assert_eq!(inner.parent().unwrap().id().unwrap(), folder.id().unwrap());
        assert_ne!(inner.id().unwrap(), folder.id().unwrap());
        std::fs::remove_dir_all(&top).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore)]
    fn files_of_a_folder_that_moved() {
        let top = temp("files");
        std::fs::create_dir(top.join("a")).unwrap();
        let folder = Folder::open(&top.join("a")).unwrap();
        // Another folder takes its place.
        std::fs::rename(top.join("a"), top.join("b")).unwrap();
        std::fs::create_dir(top.join("a")).unwrap();
        let name = OsStr::new;
        let text = |file: &str| {
            let mut text = String::new();
            let mut file = folder.file(name(file), Open::Read).unwrap();
            file.read_to_string(&mut text).unwrap();
            text
        };
        for part in ["one ", "two"] {
            let mut file = folder.file(name("log"), Open::Append).unwrap();
            file.write_all(part.as_bytes()).unwrap();
        }
        assert_eq!(text("log"), "one two");
        let missing = folder.file(name("none"), Open::Read);
        assert_eq!(kind(missing), Some(ErrorKind::NotFound));
        let mut new = folder.file(name("new"), Open::New).unwrap();
        new.write_all(b"new").unwrap();
        let again = folder.file(name("new"), Open::New);
        assert_eq!(kind(again), Some(ErrorKind::AlreadyExists));
        folder.rename(name("new"), name("log")).unwrap();
        assert_eq!(text("log"), "new");
        folder.make_folder(name("sub")).unwrap();
        let again = folder.make_folder(name("sub"));
        assert_eq!(kind(again), Some(ErrorKind::AlreadyExists));
        assert!(std::fs::read_dir(top.join("a")).unwrap().next().is_none());

        // The numbers are those of std.
        for file in ["log", "sub"] {
            let info = folder.info_of(name(file)).unwrap();
            let md = std::fs::symlink_metadata(top.join("b").join(file)).unwrap();
            assert_eq!(info, Info::from(&md), "{file}");
            assert_eq!(info.mode & 0o77, 0, "for this user only");
            assert_eq!((info.owner, info.len), (md.uid(), md.len()));
        }
        assert!(folder.info_of(name("none")).is_err());
        assert_eq!(folder.info().unwrap().id, folder.id().unwrap());
        std::fs::remove_dir_all(&top).unwrap();
    }

    /// The open of a pipe with no writer does not wait.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_pipe_opens_at_once() {
        let top = temp("pipe");
        let made = std::process::Command::new("mkfifo")
            .arg(top.join("p"))
            .status();
        if made.is_ok_and(|s| s.success()) {
            let folder = Folder::open(&top).unwrap();
            let file = folder.file(OsStr::new("p"), Open::Read).unwrap();
            assert!(!file.metadata().unwrap().is_file());
            // (Nor that to write with no reader.)
            drop(file);
            assert!(folder.file(OsStr::new("p"), Open::Append).is_err());
        }
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_removed_and_not_followed() {
        let (top, outside) = (temp("j"), temp("outside"));
        std::fs::write(outside.join("keep"), "x").unwrap();
        crate::files::make_junction(&outside, &top.join("link")).unwrap();
        // It opens as itself: a folder with nothing in it.
        assert!(names(&mut Folder::open(&top.join("link")).unwrap()).is_empty());
        let folder = Folder::open(&top).unwrap();
        let link = OsStr::new("link");
        assert!(names(&mut folder.folder(link).unwrap()).is_empty());
        folder.remove_folder(link).unwrap();
        assert!(outside.join("keep").exists());
        // A read-only file and a read-only folder go away too.
        let read_only = |at: &std::path::Path| {
            let mut rights = std::fs::metadata(at).unwrap().permissions();
            rights.set_readonly(true);
            std::fs::set_permissions(at, rights).unwrap();
        };
        std::fs::write(top.join("f"), "x").unwrap();
        std::fs::create_dir(top.join("d")).unwrap();
        read_only(&top.join("f"));
        read_only(&top.join("d"));
        folder.remove_file(OsStr::new("f")).unwrap();
        folder.remove_folder(OsStr::new("d")).unwrap();
        drop(folder);
        read_only(&top);
        crate::files::remove_dir(&top).unwrap();
        assert!(!top.exists());
        std::fs::remove_dir_all(&outside).unwrap();
    }
}
