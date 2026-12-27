//! `fs.copyFile`: libuv's `uv_fs_copyfile` with the bits of `fs.constants.COPYFILE_*`.
//!
//! ```text
//!  unix     open src, open dest (not emptied yet)
//!             ─► one file: nothing to do
//!             ─► empty dest, give it the owner and the mode of src
//!             ─► a clone, if it is asked for ─► else the bytes
//!           an error after dest was opened: dest goes away
//!  Windows  CopyFileW
//! ```
//!
//! | The async forms: a large file to | How |
//! |---|---|
//! | a new file, Linux and macOS | a clone if the file system can make one, else at most 16 MB of the kernel's copy or 1 MB of reads and writes for each POLL phase |
//! | a file that is there | a thread (`work.rs`): ext4 writes a file that was cut to 0 bytes to the disk at its close, and that is one call of 3 s for 1 GB |
//! | Windows | a thread: `CopyFileW` is one call |

use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::path::Path;

use ep9_os::files::Times;
use ep9_vm::{Args, Cx, JsResult, Local};

use super::error::{Uv, throw_uv_pair, uv, uv_of};
#[cfg(unix)]
use super::shared;
#[cfg(unix)]
use super::work::{self, Work};
use super::work::{By, Call, by};
use super::{int, path_of};

const EXCL: i32 = 1;
#[cfg(unix)]
const CLONE: i32 = 2;
const CLONE_ONLY: i32 = 4;
/// Not a bit of node: after an error `dest` stays, as with the C++ library that node uses for `cpSync`.
pub(super) const KEEP: i32 = 1 << 16;

/// The bytes of one step. A smaller file is copied in one step.
const STEP: u64 = 1 << 20;

/// `m.copyFile(src, dest, mode, step, id)`. `step`, `id`: see `work.rs`.
pub(super) fn host_copy_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (path, dest) = (path_of(cx, args.get(0))?, path_of(cx, args.get(1))?);
    let mode = int(args.get(2));
    let made = by(cx, &args, 3, None, |_| {
        let copy = one_call(&path.at, &dest.at).then(|| Call::Copy {
            src: path.at.clone(),
            dest: dest.at.clone(),
            mode,
        });
        copy.ok_or(By::Here)
    });
    let r = match made? {
        By::Thread(step) => return Ok(step),
        By::Made(r) => r.map(|_| ()),
        #[cfg(windows)]
        By::Here => copy_file(&path.at, &dest.at, mode),
        #[cfg(unix)]
        By::Here => {
            let begun = match work::take(cx, &args, 4)? {
                Some(Work::Copy(copy)) => Ok(Some(copy)),
                _ if !args.get(3).is_callable() => {
                    copy_file(&path.at, &dest.at, mode).map(|()| None)
                }
                _ => FileCopy::begin(&path.at, &dest.at, mode, true),
            };
            match begun {
                Ok(Some(mut copy)) => loop {
                    match copy.step() {
                        Ok(true) => break Ok(()),
                        Ok(false) if shared(cx)?.files.works.ending() => {}
                        Ok(false) => return work::again(cx, &args, 3, Work::Copy(copy)),
                        Err(e) => break Err(e),
                    }
                },
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            }
        }
    };
    match r {
        Ok(()) => Ok(Local::undefined()),
        Err(e) => {
            let uv = copy_error(&e);
            let (path, dest) = (path.shown(), dest.shown());
            Err(throw_uv_pair(cx, uv, "copyfile", &path, &dest))
        }
    }
}

/// Is the copy of `src` to `dest` a long call that has no form in steps?
fn one_call(src: &Path, dest: &Path) -> bool {
    let info = |at: &Path| std::fs::metadata(at).ok();
    // (a FIFO opens when another program opens its other end)
    let special = |m: &std::fs::Metadata| !m.is_file() && !m.is_dir();
    let (src, dest) = (info(src), info(dest));
    if src.as_ref().is_some_and(special) || dest.as_ref().is_some_and(special) {
        return true;
    }
    let size = |m: Option<std::fs::Metadata>| m.filter(|m| m.is_file()).map_or(0, |m| m.len());
    size(src) > STEP && (cfg!(windows) || size(dest) > 0)
}

/// The libuv error of [`copy_file`]: ENOSYS for a clone that libuv does not make on this system.
pub(super) fn copy_error(e: &Error) -> Uv {
    if e.raw_os_error().is_none() && e.kind() == ErrorKind::Unsupported {
        return uv("ENOSYS");
    }
    uv_of(e)
}

/// The whole copy at once.
#[cfg(unix)]
pub(super) fn copy_file(src: &Path, dest: &Path, mode: i32) -> Result<()> {
    if let Some(mut copy) = FileCopy::begin(src, dest, mode, false)? {
        while copy.bytes(u64::MAX)? > 0 {}
    }
    Ok(())
}

/// A copy whose bytes are under way.
#[cfg(unix)]
pub(super) struct FileCopy {
    from: File,
    to: File,
    /// `dest`, if an error takes it away: a file (libuv takes away a device too, if the user may do it).
    dest: Option<std::path::PathBuf>,
    /// The bytes that are to come at most.
    left: u64,
    copying: ep9_os::files::Copying,
}

#[cfg(windows)]
pub(super) type FileCopy = std::convert::Infallible;

#[cfg(unix)]
impl FileCopy {
    /// All but the bytes. `None`: there is nothing more to do. `steps`: the bytes come in steps, so a clone
    /// is worth a try also where the program did not ask for it.
    fn begin(src: &Path, dest: &Path, mode: i32, steps: bool) -> Result<Option<FileCopy>> {
        use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

        let from = File::open(src)?;
        let info = from.metadata()?;
        if cfg!(target_os = "macos") && mode & CLONE_ONLY != 0 {
            return Err(refused(dest, mode, Error::from(ErrorKind::Unsupported)));
        }
        if info.is_dir() {
            // (EISDIR; macOS: ENOTSUP)
            let code = if cfg!(target_os = "macos") { 45 } else { 21 };
            return Err(refused(dest, mode, Error::from_raw_os_error(code)));
        }
        #[cfg(target_os = "macos")]
        if steps && info.is_file() && info.len() > STEP {
            // (an error, also for a file that is there: the usual way finds out what it is)
            if ep9_os::files::clone_to(&from, dest).is_ok() {
                return Ok(None);
            }
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).mode(info.mode() & 0o7777);
        let to = if mode & EXCL != 0 {
            options.create_new(true).open(dest)?
        } else {
            options.create(true).truncate(false).open(dest)?
        };
        let old = to.metadata()?;
        if (old.dev(), old.ino()) == (info.dev(), info.ino()) {
            return Ok(None);
        }
        let copy = FileCopy {
            from,
            to,
            dest: (old.is_file() && mode & KEEP == 0).then(|| dest.to_path_buf()),
            // (Linux: the bytes that the file has now, as libuv: another program can make it longer all the
            // time, and a file of /proc has the size 0)
            left: if cfg!(target_os = "linux") {
                info.len()
            } else {
                u64::MAX
            },
            copying: ep9_os::files::Copying::default(),
        };
        // (not for a new file: ext4 writes a file that was cut to 0 bytes to the disk at its close; a device
        // gives EINVAL here, as in node)
        let cut = old.len() > 0 || !old.is_file();
        // (`KEEP`: the C++ library of macOS sets the mode first, so a file of another user keeps its bytes)
        let first = if mode & KEEP != 0 && old.is_file() && cut {
            ep9_os::files::fchmod(&copy.to, info.mode() & 0o7777)
        } else {
            Ok(())
        };
        let ready = first.and_then(|()| copy.make_ready(&info, cut));
        let ready = ready.and_then(|()| {
            let ask = mode & (CLONE | CLONE_ONLY) != 0;
            let large = steps && info.len() > KERNEL_STEP;
            if !ask && !(cfg!(target_os = "linux") && large) {
                return Ok(false);
            }
            match ep9_os::files::clone_file(&copy.from, &copy.to) {
                Err(e) if mode & CLONE_ONLY != 0 => Err(e),
                r => Ok(r.is_ok()),
            }
        });
        match ready {
            Ok(true) => Ok(None),
            Ok(false) => Ok(Some(copy)),
            Err(e) => Err(copy.failed(e)),
        }
    }

    /// `to` is empty and has the times, the owner and the mode of `from`.
    fn make_ready(&self, info: &std::fs::Metadata, cut: bool) -> Result<()> {
        use ep9_os::files;
        use std::os::unix::fs::MetadataExt as _;
        if cut {
            files::set_len(&self.to, 0)?;
        }
        // (before the bytes, as libuv: the time of the last access stays, a write makes the other new)
        let _ = files::set_file_times(&self.to, &file_times(info));
        let _ = files::fchown(&self.to, Some(info.uid()), Some(info.gid()));
        files::fchmod(&self.to, info.mode() & 0o7777)
    }

    /// Copies some bytes, at most `most`; their count, 0 at the end.
    fn bytes(&mut self, most: u64) -> Result<u64> {
        let most = most.min(self.left);
        if most == 0 {
            return Ok(0);
        }
        match self.copying.next(&self.from, &self.to, most) {
            Ok(n) => {
                self.left = self.left.saturating_sub(n);
                Ok(n)
            }
            Err(e) => Err(self.failed(e)),
        }
    }

    /// One step of the async forms; true at the end.
    pub(super) fn step(&mut self) -> Result<bool> {
        let mut count = 0;
        while count < STEP {
            match self.bytes(KERNEL_STEP)? {
                0 => return Ok(true),
                n => count += n,
            }
        }
        Ok(self.left == 0)
    }

    /// `dest` goes away.
    fn failed(&self, e: Error) -> Error {
        if let Some(dest) = &self.dest {
            let _ = std::fs::remove_file(dest);
        }
        e
    }
}

/// The most bytes that the kernel copies in one step.
#[cfg(unix)]
const KERNEL_STEP: u64 = 16 << 20;

/// The error of a copy that cannot be: that of `dest`, or `e`. (libuv opens `dest` first, and takes it away
/// after the error: a file that was there is gone. Here it stays.)
#[cfg(unix)]
fn refused(dest: &Path, mode: i32, e: Error) -> Error {
    match std::fs::symlink_metadata(dest) {
        Ok(_) if mode & EXCL != 0 => Error::from_raw_os_error(17),
        Ok(_) if dest.is_dir() => Error::from_raw_os_error(21),
        Ok(_) => e,
        // (the folder that is to have it)
        Err(of_dest) if of_dest.kind() != ErrorKind::NotFound => of_dest,
        Err(_) => match std::fs::metadata(dest.parent().unwrap_or(dest)) {
            Ok(_) => e,
            Err(of_folder) => of_folder,
        },
    }
}

/// libuv on Windows: `CopyFileW`, which keeps the time and the attributes.
#[cfg(windows)]
pub(super) fn copy_file(src: &Path, dest: &Path, mode: i32) -> Result<()> {
    if mode & CLONE_ONLY != 0 {
        return Err(Error::from(ErrorKind::Unsupported));
    }
    let excl = mode & EXCL != 0;
    if excl {
        // The new file takes the place, so no other program can come between; the copy writes over it.
        drop(File::open(src)?);
        drop(File::create_new(dest)?);
    }
    match std::fs::copy(src, dest) {
        Ok(_) => Ok(()),
        // (a file that is in use: is it a copy of a file to itself?)
        Err(e) if !excl && e.raw_os_error() == Some(32) && super::cp::same(src, dest) => Ok(()),
        Err(e) => {
            if excl {
                let _ = std::fs::remove_file(dest);
            }
            Err(e)
        }
    }
}

/// The times of a file, for another one.
pub(super) fn file_times(info: &std::fs::Metadata) -> Times {
    Times {
        accessed: info.accessed().ok(),
        modified: info.modified().ok(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// The steps give the same file as one copy, and no step is large.
    #[test]
    fn a_large_file_in_steps() {
        let at = |name: &str| {
            std::env::temp_dir().join(format!("ep9-copy-{}-{name}", std::process::id()))
        };
        let (src, dest) = (at("a"), at("b"));
        let size = 40_000_001_usize;
        let bytes = (0..size).map(|i| (i % 241) as u8).collect::<Vec<u8>>();
        std::fs::write(&src, &bytes).unwrap();
        // (a file that is there: no clone on macOS; and one that is not)
        for old in [Some("old"), None] {
            let _ = std::fs::remove_file(&dest);
            if let Some(old) = old {
                std::fs::write(&dest, old).unwrap();
            }
            if let Some(mut copy) = FileCopy::begin(&src, &dest, 0, true).unwrap() {
                let mut steps = 1;
                while !copy.step().unwrap() {
                    steps += 1;
                }
                assert!((3..=40).contains(&steps), "{steps}");
            }
            assert!(std::fs::read(&dest).unwrap() == bytes);
        }
        assert!(FileCopy::begin(&src, &dest, EXCL, true).is_err());
        assert!(std::fs::read(&dest).unwrap() == bytes, "the file stays");
        std::fs::remove_file(&src).unwrap();
        std::fs::remove_file(&dest).unwrap();
    }
}
