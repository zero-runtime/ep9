//! An open folder. What is in it is reached through the folder itself and not by a path.
//!
//! ```text
//!  remove "t/sub/f"        the system looks up t and sub again: if another program put a link at the
//!                          place of `sub`, the file f behind the link goes away
//!  `sub` is a [`Folder`]   remove "f" in it: it stays the folder that was opened, whatever has its name now
//! ```
//!
//! So a removal never leaves the tree. No function here follows a link: a link is a file, and a link in the
//! place of a folder does not open.

use std::ffi::OsString;

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
#[path = "folder/linux.rs"]
mod sys;
#[cfg(all(unix, not(target_os = "linux")))]
#[allow(unsafe_code)]
#[path = "folder/macos.rs"]
mod sys;
#[cfg(windows)]
#[allow(unsafe_code)]
#[path = "folder/windows.rs"]
mod sys;

pub use sys::{Folder, Room};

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

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ep9_os-folder-{}-{name}", std::process::id()))
    }

    fn names(folder: &mut Folder) -> Vec<Entry> {
        let (mut room, mut out) = (Room::default(), Vec::new());
        while folder.read(&mut room, &mut out).unwrap() {}
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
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
        let kind = |r: std::io::Result<()>| r.map_err(|e| e.kind());
        let sub = OsStr::new("sub");
        assert!(folder.remove_folder(sub).is_err(), "it is not empty");
        assert!(folder.remove_file(sub).is_err() || cfg!(windows));
        assert_eq!(
            kind(folder.remove_file(OsStr::new("none"))),
            Err(ErrorKind::NotFound)
        );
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
        std::fs::create_dir(&top).unwrap();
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
    fn a_link_is_no_folder() {
        let (top, outside) = (temp("l"), temp("outside"));
        std::fs::create_dir(&top).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep"), "x").unwrap();
        crate::files::symlink(&outside, &top.join("link")).unwrap();
        assert!(Folder::open(&top.join("link")).is_err());
        let folder = Folder::open(&top).unwrap();
        let link = OsStr::new("link");
        assert!(folder.folder(link).is_err());
        assert!(folder.remove_folder(link).is_err());
        folder.remove_file(link).unwrap();
        assert!(outside.join("keep").exists());
        // (the way back to the folder above, and the same folder found again)
        std::fs::create_dir(top.join("d")).unwrap();
        let inner = folder.folder(OsStr::new("d")).unwrap();
        assert_eq!(inner.parent().unwrap().id().unwrap(), folder.id().unwrap());
        assert_ne!(inner.id().unwrap(), folder.id().unwrap());
        std::fs::remove_dir_all(&top).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_removed_and_not_followed() {
        let (top, outside) = (temp("j"), temp("outside"));
        std::fs::create_dir(&top).unwrap();
        std::fs::create_dir(&outside).unwrap();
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
