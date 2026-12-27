//! The removal of a folder with all that is in it, for the async forms: node's `rimraf`
//! (`lib/internal/fs/rimraf.js`), in turns of 2 ms.
//!
//! ```text
//!  path ─► is it a folder? no ─► unlink
//!                          yes ─► rmdir FIRST ─► done
//!                                            ─► ENOTDIR: nothing to do (`link/` on Linux)
//!                                            ─► EINVAL, EBUSY: the error, and nothing is gone (`.`, `a/..`)
//!                                            ─► it is not empty: open it, read its names, each in the same
//!                                               way, then rmdir again
//! ```
//!
//! So a path that `rmdir` refuses loses nothing. What is in a folder goes away through the open folder
//! ([`Folder`]) and not by its path: a link that another program puts at the place of a folder meanwhile is
//! taken away, and what is behind it stays (node follows it).

use std::ffi::OsString;
use std::io::{Error, Result};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ep9_os::files;
use ep9_os::folder::{Entry, Folder, Kind, Room};

use super::error::uv_of;

/// The file and the call that stopped a removal.
pub(super) struct Failed {
    pub(super) at: PathBuf,
    pub(super) syscall: &'static str,
    pub(super) error: Error,
}

/// A removal that is under way.
pub(super) struct Removal {
    /// The path of the program, with a separator at its end if there is one: on macOS `link/` is the folder
    /// that the link names, for `rmdir` too.
    top: PathBuf,
    /// The path of the folder that is open now (for the errors).
    at: PathBuf,
    /// The folders from the top one to it.
    open: Vec<Level>,
    room: Room,
    /// The first error. The rest of the files goes away all the same, as node's callbacks do it.
    first: Option<Failed>,
}

struct Level {
    /// `None`: closed for the ones below it (`OPEN`).
    folder: Option<Folder>,
    #[cfg(unix)]
    id: (u64, u64),
    /// The names that are to do, the next one at the end.
    names: Vec<Entry>,
    /// All names are read.
    read: bool,
}

/// How many folders are open at once: not one for each level, because a process may have few open files
/// (256 on macOS).
#[cfg(unix)]
const OPEN: usize = 32;

impl Level {
    fn new(folder: Folder) -> Result<Level> {
        Ok(Level {
            #[cfg(unix)]
            id: folder.id()?,
            folder: Some(folder),
            names: Vec::new(),
            read: false,
        })
    }
}

/// The error of a path that is not there. (Not only std's `NotFound`: on Windows a name that no file can
/// have, as `a*`, is ENOENT for libuv too.)
pub(super) fn gone(e: &Error) -> bool {
    uv_of(e).0 == "ENOENT"
}

/// node's `notEmptyErrorCodes`: a folder may have something in it. (EPERM on Windows: the program may not
/// delete the folder, so nothing in it goes away.)
fn not_empty(e: &Error) -> bool {
    matches!(uv_of(e).0, "ENOTEMPTY" | "EEXIST") || (cfg!(unix) && uv_of(e).0 == "EPERM")
}

/// It is no folder, but a file or a link.
fn no_folder(e: &Error) -> bool {
    matches!(uv_of(e).0, "ENOTDIR" | "ELOOP")
}

/// A turn ends when it took this long.
const TURN: std::time::Duration = std::time::Duration::from_millis(2);

impl Removal {
    /// Begins the removal of `top`. `None`: it is done, or there is nothing at `top`.
    pub(super) fn begin(top: &Path) -> std::result::Result<Option<Removal>, Failed> {
        let failed = |syscall, error| Failed {
            at: top.to_path_buf(),
            syscall,
            error,
        };
        let unlink = || match super::remove_file(top) {
            Err(e) if !gone(&e) => remove_read_only(top).map_err(|()| failed("unlink", e)),
            _ => Ok(()),
        };
        let info = match std::fs::symlink_metadata(top) {
            Err(e) if gone(&e) => return Ok(None),
            Ok(m) if m.is_dir() => m,
            _ => return unlink().map(|()| None),
        };
        match files::remove_dir(top) {
            Err(e) if not_empty(&e) => {}
            Err(e) if !gone(&e) && !no_folder(&e) => return Err(failed("rmdir", e)),
            _ => return Ok(None),
        }
        match Level::top(top, &info) {
            Ok(level) => Ok(Some(Removal {
                top: top.to_path_buf(),
                at: top.to_path_buf(),
                open: vec![level],
                room: Room::default(),
                first: None,
            })),
            Err(e) if gone(&e) => Ok(None),
            // (another program put a link at its place)
            Err(e) if no_folder(&e) => unlink().map(|()| None),
            Err(e) => Err(failed("scandir", e)),
        }
    }

    /// Goes on for one turn; true at the end.
    pub(super) fn turn(&mut self) -> bool {
        let start = Instant::now();
        loop {
            for _ in 0..8 {
                if !self.step() {
                    return true;
                }
            }
            if start.elapsed() >= TURN {
                return false;
            }
        }
    }

    /// The result, after the end.
    pub(super) fn result(self) -> std::result::Result<(), Failed> {
        self.first.map_or(Ok(()), Err)
    }

    /// Reads some names, takes away one file, or ends one folder. False: there is no folder any more.
    fn step(&mut self) -> bool {
        let Some(level) = self.open.last_mut() else {
            return false;
        };
        if !level.read {
            let more = match &mut level.folder {
                Some(folder) => folder.read(&mut self.room, &mut level.names),
                None => Ok(false),
            };
            match more {
                Ok(true) => {}
                Ok(false) => {
                    level.read = true;
                    level.names.reverse();
                }
                Err(e) => {
                    // (as node: nothing of it goes away)
                    level.read = true;
                    level.names.clear();
                    // (Linux: another program took the folder away)
                    if !gone(&e) {
                        self.fail(None, "scandir", e);
                    }
                }
            }
        } else if let Some((name, kind)) = level.names.pop() {
            if let Err((syscall, e)) = self.remove(&name, kind) {
                self.fail(Some(&name), syscall, e);
            }
        } else {
            self.end_folder();
        }
        true
    }

    /// The folder that is open now is done: the way back to the one above it, and its `rmdir`.
    fn end_folder(&mut self) {
        let Some(done) = self.open.pop() else { return };
        let r = match (self.open.last_mut(), self.at.file_name()) {
            (Some(above), Some(name)) => above
                .again(done, || from_top(&self.top, self.at.parent()))
                .and_then(|()| match &above.folder {
                    Some(folder) => folder.remove_folder(name),
                    None => Ok(()),
                }),
            _ => {
                drop(done);
                self.at.clone_from(&self.top);
                files::remove_dir(&self.top)
            }
        };
        if let Err(e) = r
            && !gone(&e)
        {
            self.fail(None, "rmdir", e);
        }
        self.at.pop();
    }

    /// Takes away `name` of the folder that is open now; a folder that is not empty is the open one then.
    fn remove(
        &mut self,
        name: &OsString,
        kind: Kind,
    ) -> std::result::Result<(), (&'static str, Error)> {
        let Some(folder) = self.open.last().and_then(|level| level.folder.as_ref()) else {
            return Ok(());
        };
        let unlink = |e: Option<Error>| match folder.remove_file(name) {
            Err(e2) if !gone(&e2) => Err(("unlink", e.unwrap_or(e2))),
            _ => Ok(()),
        };
        if kind != Kind::Folder {
            match folder.remove_file(name) {
                // (the file system did not say what it is: Linux EISDIR, macOS EPERM)
                Err(e) if kind == Kind::Unknown && matches!(uv_of(&e).0, "EISDIR" | "EPERM") => {
                    match folder.remove_folder(name) {
                        Err(e2) if not_empty(&e2) => {}
                        Err(e2) if no_folder(&e2) => return Err(("unlink", e)),
                        Err(e2) if !gone(&e2) => return Err(("rmdir", e2)),
                        _ => return Ok(()),
                    }
                }
                Err(e) if !gone(&e) => return Err(("unlink", e)),
                _ => return Ok(()),
            }
        } else {
            match folder.remove_folder(name) {
                Err(e) if not_empty(&e) => {}
                Err(e) if no_folder(&e) => return unlink(None),
                Err(e) if !gone(&e) => return Err(("rmdir", e)),
                _ => return Ok(()),
            }
        }
        match folder.folder(name).and_then(Level::new) {
            Ok(level) => {
                self.at.push(name);
                self.open.push(level);
                #[cfg(unix)]
                if let Some(at) = self.open.len().checked_sub(OPEN + 1)
                    && let Some(far) = self.open.get_mut(at)
                {
                    far.folder = None;
                }
                Ok(())
            }
            Err(e) if gone(&e) => Ok(()),
            // (another program put a link at its place)
            Err(e) if no_folder(&e) => unlink(Some(e)),
            Err(e) => Err(("scandir", e)),
        }
    }

    /// An error of the folder that is open now, or of `name` in it.
    fn fail(&mut self, name: Option<&OsString>, syscall: &'static str, error: Error) {
        if self.first.is_none() {
            let at = name.map_or_else(|| self.at.clone(), |name| self.at.join(name));
            self.first = Some(Failed { at, syscall, error });
        }
    }
}

impl Level {
    /// Opens the folder `top` after its `rmdir` said that it is not empty. With a `/` at its end the system
    /// follows a link that another program put there meanwhile, so it is opened without one.
    #[cfg(not(target_os = "macos"))]
    fn top(top: &Path, _: &std::fs::Metadata) -> Result<Level> {
        Level::new(Folder::open(top.components().as_path())?)
    }

    /// Opens the folder `top`, if it is still the one of `info`: here `link/` is the folder that the link
    /// names, for `rmdir` too, and another program can put a link there meanwhile.
    #[cfg(target_os = "macos")]
    fn top(top: &Path, info: &std::fs::Metadata) -> Result<Level> {
        use std::os::unix::fs::MetadataExt as _;
        let level = Level::new(Folder::open(top)?)?;
        // (a device number has 32 bits with a sign)
        if level.id != (info.dev() & u64::from(u32::MAX), info.ino()) {
            return Err(Error::from_raw_os_error(16));
        }
        Ok(level)
    }

    /// Opens the folder again if it was closed: the one above `below`, if it is still the same. `other`: a second
    /// way to it.
    fn again(&mut self, below: Level, other: impl FnOnce() -> Result<Folder>) -> Result<()> {
        #[cfg(windows)]
        let _ = other;
        #[cfg(unix)]
        if self.folder.is_none() {
            let above = match below.folder.as_ref().map(Folder::parent) {
                Some(Err(e)) if !gone(&e) => return Err(e),
                Some(Ok(above)) => above,
                // (`below` is gone, so it does not name the folder above it)
                _ => other()?,
            };
            if above.id()? != self.id {
                // (another program moved the folder: the names here say nothing about its new place)
                return Err(Error::from_raw_os_error(16));
            }
            self.folder = Some(above);
        }
        drop(below);
        Ok(())
    }
}

/// Opens the folder `at` by the names from `top` on. (macOS: a folder that another program took away has no
/// folder above it.)
fn from_top(top: &Path, at: Option<&Path>) -> Result<Folder> {
    let mut folder = Folder::open(top)?;
    for name in at
        .and_then(|at| at.strip_prefix(top).ok())
        .into_iter()
        .flatten()
    {
        folder = folder.folder(name)?;
    }
    Ok(folder)
}

/// Windows: a second way for a file that `unlink` refuses, without its read-only mark. (std takes away such
/// a file on a new system.)
fn remove_read_only(at: &Path) -> std::result::Result<(), ()> {
    if cfg!(windows) && super::ops::change_mode(at, 0o666).is_ok() {
        return match super::remove_file(at) {
            Err(e) if !gone(&e) => Err(()),
            _ => Ok(()),
        };
    }
    Err(())
}

/// Takes away what is at `at` and all that is below it, in one step.
#[cfg(test)]
pub(super) fn remove_all(at: &Path) -> std::result::Result<(), Failed> {
    match Removal::begin(at)? {
        Some(mut removal) => {
            while !removal.turn() {}
            removal.result()
        }
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ep9-remove-{}-{name}", std::process::id()))
    }

    /// A folder with more levels than folders that are open at once goes away, and a link in it is not
    /// followed.
    #[test]
    fn a_deep_folder_goes_away() {
        let top = temp("deep");
        let kept = top.join("kept");
        let tree = top.join("tree");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("x"), "x").unwrap();
        let mut at = tree.clone();
        for i in 0..70 {
            at.push("d");
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join(format!("f{i}")), "x").unwrap();
            std::fs::create_dir(at.join("z")).unwrap();
            std::fs::write(at.join("z").join("y"), "x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&kept, tree.join("link")).unwrap();
        assert!(remove_all(&tree).is_ok());
        assert!(!tree.exists() && kept.join("x").exists());
        assert!(remove_all(&tree).is_ok(), "nothing is there");
        assert!(remove_all(&top).is_ok() && !top.exists());
    }

    /// The errors of `rmdir` after which the content goes away.
    #[test]
    fn the_errors_of_a_folder_with_content() {
        let codes = if cfg!(windows) {
            // ERROR_DIR_NOT_EMPTY, ERROR_ACCESS_DENIED: the user may not delete the folder
            [(145, true), (5, false)]
        } else {
            // ENOTEMPTY, EPERM
            let full = if cfg!(target_os = "macos") { 66 } else { 39 };
            [(full, true), (1, true)]
        };
        for (code, want) in codes {
            assert_eq!(not_empty(&Error::from_raw_os_error(code)), want, "{code}");
        }
    }

    /// A path whose `rmdir` fails for another reason than its content loses nothing.
    #[test]
    fn a_path_that_is_no_name_loses_nothing() {
        let top = temp("dots");
        std::fs::create_dir_all(top.join("d")).unwrap();
        std::fs::write(top.join("f"), "x").unwrap();
        std::fs::write(top.join("d").join("g"), "x").unwrap();
        #[cfg(unix)]
        for path in [top.join("."), top.join("d/.")] {
            // (`join` keeps the `.` at the end)
            let r = remove_all(&path);
            assert_eq!(
                r.err().map(|e| (uv_of(&e.error).0, e.syscall)),
                Some(("EINVAL", "rmdir"))
            );
        }
        #[cfg(target_os = "linux")]
        {
            std::os::unix::fs::symlink("d", top.join("link")).unwrap();
            for end in ["link/", "link//"] {
                let path = PathBuf::from(format!("{}/{end}", top.display()));
                assert!(remove_all(&path).is_ok());
            }
            assert!(top.join("link").exists());
        }
        // (macOS: the folder that the link names, itself too)
        #[cfg(target_os = "macos")]
        {
            std::fs::create_dir_all(top.join("e").join("in")).unwrap();
            std::os::unix::fs::symlink("e", top.join("link")).unwrap();
            assert!(remove_all(&PathBuf::from(format!("{}/link/", top.display()))).is_ok());
            assert!(!top.join("e").exists());
        }
        assert!(top.join("f").exists() && top.join("d").join("g").exists());
        assert!(remove_all(&top).is_ok() && !top.exists());
    }

    /// `at` is a link to the folder `to`.
    fn link(to: &Path, at: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, at).unwrap();
        #[cfg(windows)]
        files::make_junction(to, at).unwrap();
    }

    /// A folder `name` with 20 files.
    fn full(name: &Path) {
        std::fs::create_dir_all(name).unwrap();
        for i in 0..20 {
            std::fs::write(name.join(i.to_string()), "x").unwrap();
        }
    }

    fn count(at: &Path) -> usize {
        std::fs::read_dir(at).map_or(0, Iterator::count)
    }

    /// Another program puts a link at the place of a folder after its name was read, or while its files go
    /// away: nothing behind the link goes away.
    #[test]
    fn a_link_at_the_place_of_a_folder() {
        let (top, outside) = (temp("swap"), temp("outside"));
        full(&outside);
        // After how many steps the folder is swapped: from the start to the end of the removal.
        let mut swapped = 0;
        for steps in 0..60 {
            full(&top.join("sub"));
            let mut removal = Removal::begin(&top).ok().flatten().expect("a folder");
            let mut left = true;
            for _ in 0..steps {
                left = left && removal.step();
            }
            if std::fs::rename(top.join("sub"), top.join("away")).is_ok() {
                link(&outside, &top.join("sub"));
                swapped += 1;
            }
            while removal.step() {}
            assert_eq!(count(&outside), 20, "{steps}");
            let _ = std::fs::remove_dir_all(&top);
        }
        // (Windows: a folder with an open file in it keeps its name)
        assert!(swapped > 1, "{swapped}");
        std::fs::remove_dir_all(&outside).unwrap();
    }

    /// The same for the first folder, whose path has a `/` at its end, between its stat and its open.
    #[test]
    fn a_link_at_the_place_of_the_first_folder() {
        let (top, outside) = (temp("first"), temp("first-outside"));
        full(&top.join("a"));
        full(&outside);
        let path = top.join("a").join("");
        let info = std::fs::symlink_metadata(&path).unwrap();
        assert!(Level::top(&path, &info).is_ok());
        std::fs::rename(top.join("a"), top.join("away")).unwrap();
        link(&outside, &top.join("a"));
        let opened = Level::top(&path, &info).ok().and_then(|level| level.folder);
        assert_eq!(opened.is_some(), cfg!(windows));
        if let Some(mut link) = opened {
            // (Windows: the link itself, which has nothing in it)
            let mut names = Vec::new();
            while let Ok(true) = link.read(&mut Room::default(), &mut names) {}
            assert!(names.is_empty(), "{}", names.len());
        }
        assert!(remove_all(&top).is_ok() && count(&outside) == 20);
        std::fs::remove_dir_all(&outside).unwrap();
    }

    /// The same with a thread that swaps the folder all the time, 150 rounds.
    #[test]
    fn a_race_with_a_link() {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
        let (top, outside) = (temp("race"), temp("race-outside"));
        full(&outside);
        let (end, swapped) = (AtomicBool::new(false), AtomicU32::new(0));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let (sub, away, evil) = (top.join("sub"), top.join("away"), temp("race-link"));
                link(&outside, &evil);
                while !end.load(SeqCst) {
                    if std::fs::rename(&sub, &away).is_ok() && std::fs::rename(&evil, &sub).is_ok()
                    {
                        swapped.fetch_add(1, SeqCst);
                        link(&outside, &evil);
                    }
                }
                let _ = files::remove_dir(&evil);
                let _ = std::fs::remove_file(&evil);
            });
            let mut left = Vec::new();
            for _ in 0..150 {
                // (each of these calls can fail: the folder is swapped all the time)
                let sub = top.join("sub");
                let _ = std::fs::create_dir_all(&sub);
                for i in 0..20 {
                    let _ = std::fs::write(sub.join(i.to_string()), "x");
                }
                let _ = remove_all(&top);
                left.push(count(&outside));
            }
            end.store(true, SeqCst);
            assert!(left.iter().all(|n| *n == 20), "{left:?}");
        });
        assert!(swapped.load(SeqCst) > 1, "{swapped:?}");
        std::fs::remove_dir_all(&outside).unwrap();
        let _ = std::fs::remove_dir_all(&top);
    }

    /// Another removal takes the folder away in the middle: no error.
    #[cfg(unix)]
    #[test]
    fn two_removals_of_one_folder() {
        let top = temp("two");
        for steps in 0..50 {
            full(&top.join("a"));
            full(&top.join("b"));
            let mut removal = Removal::begin(&top).ok().flatten().expect("a folder");
            for _ in 0..steps {
                removal.step();
            }
            assert!(remove_all(&top).is_ok() && !top.exists());
            while removal.step() {}
            let r = removal.result().map_err(|e| (e.syscall, e.error));
            assert!(r.is_ok(), "{steps}: {r:?}");
        }
    }

    /// Two removals take turns in a tree with more levels than `OPEN`: a folder that one of them took away
    /// does not keep the other from the folders above it.
    #[test]
    fn two_removals_of_one_deep_tree() {
        let top = temp("two-deep");
        let mut bad = Vec::new();
        for steps in (1..60).step_by(3) {
            let mut at = top.clone();
            for _ in 0..70 {
                std::fs::create_dir_all(&at).unwrap();
                for name in ["a0", "z1", "m2", "03", "a4", "z5", "m6", "07"] {
                    std::fs::write(at.join(name), "").unwrap();
                }
                at.push("d");
            }
            let mut two = [(); 2].map(|()| Removal::begin(&top).ok().flatten().expect("a folder"));
            // (the second one begins later, as in a program)
            for _ in 0..steps {
                two[0].step();
            }
            let mut goes_on = [true; 2];
            while goes_on != [false; 2] {
                for (removal, goes_on) in two.iter_mut().zip(&mut goes_on) {
                    for _ in 0..steps {
                        *goes_on = removal.step();
                    }
                }
            }
            for (i, removal) in two.into_iter().enumerate() {
                if let Err(e) = removal.result() {
                    bad.push((steps, i, e.syscall, e.error.raw_os_error()));
                }
            }
            assert!(!top.exists(), "{steps}");
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    /// Another program moves a folder while the one above it is closed (`OPEN`). Its `..` is another folder then,
    /// with the same names in it: EBUSY, and nothing in that one goes away.
    #[cfg(unix)]
    #[test]
    fn another_folder_at_the_place_of_the_one_above() {
        let (top, other) = (temp("moved"), temp("moved-to"));
        let names = ["a0", "z1", "m2", "03", "a4", "z5", "m6", "07"];
        let files = |at: &Path| {
            std::fs::create_dir_all(at).unwrap();
            for name in names {
                std::fs::write(at.join(name), "").unwrap();
            }
        };
        let mut at = top.clone();
        for _ in 0..OPEN + 8 {
            files(&at);
            at.push("d");
        }
        files(&other);
        let mut removal = Removal::begin(&top).ok().flatten().expect("a folder");
        while removal.open.len() < OPEN + 8 {
            assert!(removal.step());
        }
        // The folders 0 to 7 are closed now; the one with the number 8 moves.
        let open: Vec<bool> = removal.open.iter().map(|l| l.folder.is_some()).collect();
        assert_eq!(open.get(7..9), Some(&[false, true][..]));
        let moved = top.join(["d"; 8].join("/"));
        std::fs::rename(&moved, other.join("d")).unwrap();
        while removal.step() {}
        let e = removal.result().expect_err("the folder moved");
        assert_eq!((uv_of(&e.error).0, e.syscall), ("EBUSY", "rmdir"));
        assert_eq!(e.at, moved);
        assert_eq!(count(&other), names.len() + 1, "all files, and the folder");
        assert!(remove_all(&top).is_ok() && remove_all(&other).is_ok());
    }

    /// The first error is the result, with its path; the other files go away.
    #[cfg(unix)]
    #[test]
    fn the_error_names_the_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let top = temp("error");
        std::fs::create_dir_all(top.join("a").join("closed")).unwrap();
        std::fs::write(top.join("a").join("closed").join("f"), "x").unwrap();
        std::fs::write(top.join("b"), "x").unwrap();
        let rights = |mode| {
            let to = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(top.join("a").join("closed"), to).unwrap();
        };
        rights(0o500);
        // (root may do it)
        if let Err(e) = remove_all(&top) {
            assert_eq!((uv_of(&e.error).0, e.syscall), ("EACCES", "unlink"));
            assert_eq!(e.at, top.join("a").join("closed").join("f"));
            assert!(!top.join("b").exists());
            rights(0o700);
            assert!(remove_all(&top).is_ok());
        }
        assert!(!top.exists());
    }
}
