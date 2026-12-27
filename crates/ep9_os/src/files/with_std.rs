//! The functions that Linux has its own form of (`linux.rs`), as std has them.

use std::fs::{File, FileTimes};
use std::io::Result;
use std::path::Path;

use super::Times;

/// Another name of a file; of a link itself, if `from` is one.
pub fn hard_link(from: &Path, to: &Path) -> Result<()> {
    std::fs::hard_link(from, to)
}

pub fn sync_data(file: &File) -> Result<()> {
    if cfg!(windows) {
        return file.sync_data();
    }
    super::sync_all(file)
}

pub fn set_len(file: &File, size: u64) -> Result<()> {
    file.set_len(size)
}

fn std_times(times: &Times) -> FileTimes {
    let mut out = FileTimes::new();
    if let Some(t) = times.accessed {
        out = out.set_accessed(t);
    }
    if let Some(t) = times.modified {
        out = out.set_modified(t);
    }
    out
}

pub fn set_times(path: &Path, times: &Times, follow: bool) -> Result<()> {
    let times = std_times(times);
    if follow {
        std::fs::set_times(path, times)
    } else {
        std::fs::set_times_nofollow(path, times)
    }
}

pub fn set_file_times(file: &File, times: &Times) -> Result<()> {
    file.set_times(std_times(times))
}

#[cfg(unix)]
pub use unix::*;

#[cfg(unix)]
mod unix {
    use std::fs::{File, Permissions};
    use std::io::Result;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    pub fn rename(from: &Path, to: &Path) -> Result<()> {
        std::fs::rename(from, to)
    }

    pub fn remove_dir(path: &Path) -> Result<()> {
        std::fs::remove_dir(path)
    }

    pub fn symlink(target: &Path, link: &Path) -> Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    pub fn chmod(path: &Path, mode: u32) -> Result<()> {
        std::fs::set_permissions(path, Permissions::from_mode(mode))
    }

    pub fn fchmod(file: &File, mode: u32) -> Result<()> {
        file.set_permissions(Permissions::from_mode(mode))
    }

    pub fn chown(path: &Path, uid: Option<u32>, gid: Option<u32>) -> Result<()> {
        std::os::unix::fs::chown(path, uid, gid)
    }

    pub fn lchown(path: &Path, uid: Option<u32>, gid: Option<u32>) -> Result<()> {
        std::os::unix::fs::lchown(path, uid, gid)
    }

    pub fn fchown(file: &File, uid: Option<u32>, gid: Option<u32>) -> Result<()> {
        std::os::unix::fs::fchown(file, uid, gid)
    }

    /// A copy that goes on: the buffer of its reads and writes.
    #[derive(Debug, Default)]
    pub struct Copying(Vec<u8>);

    impl Copying {
        /// Copies the next bytes of `from` to `to`, at most `most`; their count, 0 at the end.
        pub fn next(&mut self, from: &File, to: &File, most: u64) -> Result<u64> {
            let count = usize::try_from(most).unwrap_or(usize::MAX);
            super::super::read_and_write(from, to, count, &mut self.0)
        }
    }
}
