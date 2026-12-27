//! [`super::Folder`] on Linux and macOS. The calls are in `unix.rs` of the crate (`at`).

use std::ffi::{CString, OsStr, OsString};
use std::fs::{File, Metadata};
use std::io::{Error, Result};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{Entry, Kind};
use crate::sys::at;

/// An open folder.
#[derive(Debug)]
pub struct Folder {
    file: File,
    #[cfg(not(target_os = "linux"))]
    names: Names,
}

/// The names that [`Folder::read`] gives. The stream has a file number of its own, so it goes away at its end: a
/// removal holds many folders open.
#[cfg(not(target_os = "linux"))]
#[derive(Debug)]
enum Names {
    Unread,
    Open(at::Names),
    End,
}

/// The bytes of one read of a folder: about 1,000 names.
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub struct Room(Vec<u8>);

#[cfg(target_os = "linux")]
impl Default for Room {
    fn default() -> Room {
        Room(vec![0; 32 * 1024])
    }
}

/// (The C library has the room.)
#[cfg(not(target_os = "linux"))]
#[derive(Debug, Default)]
pub struct Room(());

/// The most names of one [`Folder::read`].
#[cfg(not(target_os = "linux"))]
const NAMES: usize = 1000;

/// How [`Folder::file`] opens a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// To read. A pipe opens at once, and has no bytes.
    Read,
    /// To write at its end. A file that is not there is made.
    Append,
    /// A new one, to write. An error if the name is there.
    New,
}

/// The numbers of a file or a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// The file system, and the file in it. No other file has the same two as long as this one is open.
    pub id: (u64, u64),
    /// The user id.
    pub owner: u32,
    /// The kind (`S_IFMT`) and the rights.
    pub mode: u32,
    /// How many names it has.
    pub links: u64,
    pub len: u64,
    pub accessed: SystemTime,
    pub modified: SystemTime,
}

fn time(seconds: i64, nanos: i64) -> SystemTime {
    let whole = Duration::from_secs(seconds.unsigned_abs());
    let start = if seconds < 0 {
        UNIX_EPOCH.checked_sub(whole)
    } else {
        UNIX_EPOCH.checked_add(whole)
    };
    let nanos = Duration::from_nanos(u64::try_from(nanos).unwrap_or(0));
    start
        .and_then(|t| t.checked_add(nanos))
        .unwrap_or(UNIX_EPOCH)
}

impl From<&Metadata> for Info {
    fn from(md: &Metadata) -> Info {
        Info {
            id: (md.dev(), md.ino()),
            owner: md.uid(),
            mode: md.mode(),
            links: md.nlink(),
            len: md.size(),
            accessed: time(md.atime(), md.atime_nsec()),
            modified: time(md.mtime(), md.mtime_nsec()),
        }
    }
}

// (The types of the fields differ from system to system.)
#[allow(clippy::unnecessary_cast)]
impl From<&libc::stat> for Info {
    fn from(s: &libc::stat) -> Info {
        Info {
            id: (s.st_dev as u64, s.st_ino as u64),
            owner: s.st_uid,
            mode: s.st_mode as u32,
            links: s.st_nlink as u64,
            len: s.st_size as u64,
            accessed: time(s.st_atime as i64, s.st_atime_nsec as i64),
            modified: time(s.st_mtime as i64, s.st_mtime_nsec as i64),
        }
    }
}

fn c_name(name: &OsStr) -> Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| Error::from_raw_os_error(libc::EINVAL))
}

fn open_at(folder: Option<&File>, name: &OsStr) -> Result<Folder> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let file = at::open(folder, &c_name(name)?, flags, 0)?;
    Ok(Folder {
        file,
        #[cfg(not(target_os = "linux"))]
        names: Names::Unread,
    })
}

/// Does the volume that has `path` say who owns a file ([`Folder::keeps_owners`])?
pub fn keeps_owners(path: &Path) -> Result<bool> {
    #[cfg(target_os = "macos")]
    return at::keeps_owners_at(&c_name(path.as_os_str())?);
    #[cfg(not(target_os = "macos"))]
    c_name(path.as_os_str()).map(|_| true)
}

impl Folder {
    /// Opens the folder `path`; an error if it is a link.
    pub fn open(path: &Path) -> Result<Folder> {
        open_at(None, path.as_os_str())
    }

    /// Opens the folder `name` in this one; an error if it is a link.
    pub fn folder(&self, name: &OsStr) -> Result<Folder> {
        open_at(Some(&self.file), name)
    }

    /// The folder above.
    pub fn parent(&self) -> Result<Folder> {
        self.folder(OsStr::new(".."))
    }

    /// Which folder is it? The numbers of the file system and of the folder in it.
    pub fn id(&self) -> Result<(u64, u64)> {
        self.info().map(|info| info.id)
    }

    /// Does the volume of this folder say who owns a file? macOS can mount one with its owners ignored, as it does with
    /// most disk images and external disks: then it tells each user that he owns all of it, and lets him write. On
    /// Linux the mount decides the owner and the rights, and the kernel holds every user to them.
    pub fn keeps_owners(&self) -> Result<bool> {
        #[cfg(target_os = "macos")]
        return at::keeps_owners(&self.file);
        #[cfg(not(target_os = "macos"))]
        Ok(true)
    }

    pub fn info(&self) -> Result<Info> {
        self.file.metadata().map(|md| Info::from(&md))
    }

    /// The numbers of `name` itself, not of what a link names.
    pub fn info_of(&self, name: &OsStr) -> Result<Info> {
        at::info(&self.file, &c_name(name)?).map(|s| Info::from(&s))
    }

    /// Opens the file `name`; an error if it is a link.
    pub fn file(&self, name: &OsStr, open: Open) -> Result<File> {
        // (The open of a pipe waits for the other end without O_NONBLOCK. It changes nothing for a file.)
        let flags = match open {
            Open::Read => libc::O_RDONLY | libc::O_NONBLOCK,
            Open::Append => libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT | libc::O_NONBLOCK,
            Open::New => libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        };
        let flags = flags | libc::O_NOFOLLOW | libc::O_NOCTTY | libc::O_CLOEXEC;
        at::open(Some(&self.file), &c_name(name)?, flags, 0o600)
    }

    /// Opens the file `name` in the folder `folder` of this one, to read; an error if one of the two is a link.
    #[cfg(target_os = "macos")]
    pub fn file_in(&self, folder: &OsStr, name: &OsStr) -> Result<File> {
        // One call in the place of 3. (`O_NOFOLLOW_ANY`: no link counts in any part of the path.)
        let path = c_name(&[folder, name].join(OsStr::new("/")))?;
        let flags = libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC;
        at::open(Some(&self.file), &path, flags | libc::O_NOFOLLOW_ANY, 0)
    }

    /// Opens the file `name` in the folder `folder` of this one, to read; an error if one of the two is a link.
    #[cfg(not(target_os = "macos"))]
    pub fn file_in(&self, folder: &OsStr, name: &OsStr) -> Result<File> {
        self.folder(folder)?.file(name, Open::Read)
    }

    pub fn make_folder(&self, name: &OsStr) -> Result<()> {
        at::make_folder(&self.file, &c_name(name)?, 0o700)
    }

    /// Gives `from` the name `to`, both in this folder. The file that had the name goes away.
    pub fn rename(&self, from: &OsStr, to: &OsStr) -> Result<()> {
        at::rename(&self.file, &c_name(from)?, &c_name(to)?)
    }

    /// Adds the next names in the folder to `out`; false at the end.
    #[cfg(target_os = "linux")]
    pub fn read(&mut self, room: &mut Room, out: &mut Vec<Entry>) -> Result<bool> {
        let n = at::rows(&self.file, &mut room.0)?;
        entries(room.0.get(..n).unwrap_or_default(), out);
        Ok(n > 0)
    }

    /// Adds the next names in the folder to `out`; false at the end.
    #[cfg(not(target_os = "linux"))]
    pub fn read(&mut self, _room: &mut Room, out: &mut Vec<Entry>) -> Result<bool> {
        if matches!(self.names, Names::Unread) {
            self.names = Names::Open(at::Names::of(&self.file)?);
        }
        for _ in 0..NAMES {
            let Names::Open(names) = &mut self.names else {
                return Ok(false);
            };
            let Some((name, kind)) = names.next()? else {
                self.names = Names::End;
                return Ok(false);
            };
            if !matches!(&name[..], b"." | b"..") {
                out.push((OsString::from_vec(name), kind_of(kind)));
            }
        }
        Ok(true)
    }

    /// Takes away the file or the link `name`.
    pub fn remove_file(&self, name: &OsStr) -> Result<()> {
        at::remove(&self.file, &c_name(name)?, 0)
    }

    /// Takes away the empty folder `name`.
    pub fn remove_folder(&self, name: &OsStr) -> Result<()> {
        at::remove(&self.file, &c_name(name)?, libc::AT_REMOVEDIR)
    }
}

fn kind_of(kind: u8) -> Kind {
    match kind {
        libc::DT_DIR => Kind::Folder,
        libc::DT_UNKNOWN => Kind::Unknown,
        _ => Kind::File,
    }
}

/// Reads the rows of `getdents64`: the number of the file (8 bytes), a place (8), the length of the row
/// (2), the kind (1), the name and a 0. Without `.` and `..`. A row that does not fit ends the list.
#[cfg(target_os = "linux")]
fn entries(mut rest: &[u8], out: &mut Vec<Entry>) {
    while let Some((head, _)) = rest.split_first_chunk::<19>() {
        let [.., low, high, kind] = *head;
        let len = usize::from(u16::from_ne_bytes([low, high]));
        let Some((row, after)) = rest.split_at_checked(len.max(head.len())) else {
            return;
        };
        let name = row.get(head.len()..).unwrap_or_default();
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        if !matches!(name, b"." | b"..") {
            out.push((OsString::from_vec(name.to_vec()), kind_of(kind)));
        }
        rest = after;
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn row(name: &[u8], kind: u8) -> Vec<u8> {
        let len = (19 + name.len() + 1).next_multiple_of(8);
        let mut row = vec![7; 16];
        row.extend(u16::try_from(len).unwrap_or(0).to_ne_bytes());
        row.push(kind);
        row.extend(name);
        row.resize(len, 0);
        row
    }

    #[test]
    fn the_rows_of_the_kernel() {
        let mut bytes = row(b".", libc::DT_DIR);
        bytes.extend(row(b"..", libc::DT_DIR));
        bytes.extend(row(b"a", libc::DT_REG));
        bytes.extend(row(b"\xff name", libc::DT_DIR));
        bytes.extend(row(b"...", libc::DT_LNK));
        bytes.extend(row(b"twelve bytes", libc::DT_UNKNOWN));
        let of = |bytes: &[u8]| {
            let mut out = Vec::new();
            entries(bytes, &mut out);
            out
        };
        let name = |bytes: &[u8]| OsString::from_vec(bytes.to_vec());
        let all = [
            (name(b"a"), Kind::File),
            (name(b"\xff name"), Kind::Folder),
            (name(b"..."), Kind::File),
            (name(b"twelve bytes"), Kind::Unknown),
        ];
        assert_eq!(of(&bytes), all);
        // (every cut of the bytes: no panic, and only whole rows)
        for end in 0..bytes.len() {
            assert!(all.starts_with(&of(&bytes[..end])));
        }
        assert!(of(&[0; 64]).iter().all(|(name, _)| name.is_empty()));
    }
}

#[cfg(all(test, not(target_os = "linux")))]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    /// The stream of the names, with its file number, is gone at the end of the names.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn a_folder_that_was_read_has_one_number() {
        let top = std::env::temp_dir().canonicalize().unwrap();
        let mut folder = Folder::open(&top).unwrap();
        let (mut room, mut out) = (Room::default(), Vec::new());
        while folder.read(&mut room, &mut out).unwrap() {}
        assert!(matches!(folder.names, Names::End));
        let n = out.len();
        assert!(!folder.read(&mut room, &mut out).unwrap() && out.len() == n);
    }
}
