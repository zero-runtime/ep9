//! [`super::Folder`] on Windows: files are opened relative to the handle of the folder (`NtCreateFile`;
//! no function of Win32 can do it), as itself and not what a link names, and go away by their handle.

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{Error, Result};
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT,
    FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_FILENAME_EXCED_RANGE, ERROR_NO_MORE_FILES, HANDLE,
    RtlNtStatusToDosError, STATUS_DELETE_PENDING, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FileFullDirectoryInfo, GetFileInformationByHandleEx,
    SYNCHRONIZE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use super::{Entry, Kind};
use crate::files::sys::{delete, error};

/// An open folder.
#[derive(Debug)]
pub struct Folder(File);

/// The bytes of one read of a folder: some hundred names. (The system wants the alignment of 8 bytes.)
#[derive(Debug)]
pub struct Room(Vec<u64>);

impl Default for Room {
    fn default() -> Room {
        Room(vec![0; 4 * 1024])
    }
}

const LIST: u32 = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

impl Folder {
    /// Opens the folder `path`; of a link, the link itself, which has nothing in it.
    pub fn open(path: &Path) -> Result<Folder> {
        OpenOptions::new()
            .access_mode(LIST)
            .share_mode(SHARE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map(Folder)
    }

    /// Opens the folder `name` in this one; of a link, the link itself, which has nothing in it.
    pub fn folder(&self, name: &OsStr) -> Result<Folder> {
        self.child(name, LIST, FILE_DIRECTORY_FILE).map(Folder)
    }

    /// Opens `name` in this folder.
    fn child(&self, name: &OsStr, access: u32, options: u32) -> Result<File> {
        let mut name: Vec<u16> = name.encode_wide().collect();
        let bytes = u16::try_from(name.len() * 2).map_err(|_| error(ERROR_FILENAME_EXCED_RANGE))?;
        let text = UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            Buffer: name.as_mut_ptr(),
        };
        let object = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: self.0.as_raw_handle(),
            ObjectName: &raw const text,
            Attributes: 0,
            SecurityDescriptor: null(),
            SecurityQualityOfService: null(),
        };
        let mut handle: HANDLE = null_mut();
        let mut state = IO_STATUS_BLOCK::default();
        let options = options
            | FILE_OPEN_REPARSE_POINT
            | FILE_OPEN_FOR_BACKUP_INTENT
            | FILE_SYNCHRONOUS_IO_NONALERT;
        // SAFETY: `object` names the handle of an open folder and `text`, whose units are those of
        // `name`; all of them, `handle` and `state` live until the call ends. The null pointers mean: no
        // size, no extended attributes.
        let status = unsafe {
            NtCreateFile(
                &raw mut handle,
                access | SYNCHRONIZE,
                &raw const object,
                &raw mut state,
                null(),
                0,
                SHARE,
                FILE_OPEN,
                options,
                null(),
                0,
            )
        };
        match status {
            // SAFETY: the call made this handle, and nothing else has it.
            0 => Ok(unsafe { File::from_raw_handle(handle) }),
            // (it is gone as soon as another program closes it)
            STATUS_DELETE_PENDING => Err(error(ERROR_FILE_NOT_FOUND)),
            // SAFETY: a function of one number.
            _ => Err(error(unsafe { RtlNtStatusToDosError(status) })),
        }
    }

    /// Adds the next names in the folder to `out`; false at the end.
    pub fn read(&mut self, room: &mut Room, out: &mut Vec<Entry>) -> Result<bool> {
        let bytes = size_of::<u64>() * room.0.len();
        // SAFETY: the handle is open, and the call writes at most `bytes` bytes to the start of `room`,
        // which nothing else uses until it ends.
        let r = unsafe {
            GetFileInformationByHandleEx(
                self.0.as_raw_handle(),
                FileFullDirectoryInfo,
                room.0.as_mut_ptr().cast(),
                bytes as u32,
            )
        };
        if r == 0 {
            let e = Error::last_os_error();
            // (the top folder of a drive with nothing in it: no file at all)
            let end =
                [ERROR_NO_MORE_FILES, ERROR_FILE_NOT_FOUND].map(|code| Some(code.cast_signed()));
            return if end.contains(&e.raw_os_error()) {
                Ok(false)
            } else {
                Err(e)
            };
        }
        // SAFETY: `room` has this many bytes, all of them written (zeros at first), and each byte is a u8.
        let bytes = unsafe { std::slice::from_raw_parts(room.0.as_ptr().cast::<u8>(), bytes) };
        entries(bytes, out);
        Ok(true)
    }

    /// Takes away the file or the link `name`, also a read-only one.
    pub fn remove_file(&self, name: &OsStr) -> Result<()> {
        self.remove(name, 0)
    }

    /// Takes away the empty folder `name`, also a read-only one, or a link to a folder.
    pub fn remove_folder(&self, name: &OsStr) -> Result<()> {
        self.remove(name, FILE_DIRECTORY_FILE)
    }

    fn remove(&self, name: &OsStr, options: u32) -> Result<()> {
        let access = DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES;
        delete(&self.child(name, access, options)?)
    }
}

/// Reads the rows of `FILE_FULL_DIR_INFO`: at 0 the distance of the next row (0: the last one), at 56 the
/// attributes, at 60 the length of the name in bytes, at 68 the name. Without `.` and `..`. A row that does
/// not fit ends the list.
fn entries(mut rest: &[u8], out: &mut Vec<Entry>) {
    let number = |row: &[u8], at: usize| {
        let bytes = row.get(at..)?.first_chunk::<4>()?;
        Some(u32::from_ne_bytes(*bytes))
    };
    loop {
        let (Some(next), Some(attributes), Some(len)) =
            (number(rest, 0), number(rest, 56), number(rest, 60))
        else {
            return;
        };
        let Some(name) = rest.get(68..).and_then(|name| name.get(..len as usize)) else {
            return;
        };
        let (units, _) = name.as_chunks::<2>();
        let units: Vec<u16> = units.iter().map(|u| u16::from_ne_bytes(*u)).collect();
        let name = OsString::from_wide(&units);
        if name != "." && name != ".." {
            // (a link to a folder too: it goes away as a folder does, and what it names stays)
            let kind = if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
                Kind::File
            } else {
                Kind::Folder
            };
            out.push((name, kind));
        }
        match rest.get(next as usize..) {
            Some(after) if next != 0 => rest = after,
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, attributes: u32, last: bool) -> Vec<u8> {
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_ne_bytes).collect();
        let len = (68 + name.len()).next_multiple_of(8);
        let next = if last { 0 } else { len as u32 };
        let mut row = next.to_ne_bytes().to_vec();
        row.resize(56, 7);
        row.extend(attributes.to_ne_bytes());
        row.extend((name.len() as u32).to_ne_bytes());
        row.extend([0; 4]);
        row.extend(name);
        row.resize(len, 0);
        row
    }

    #[test]
    fn the_rows_of_the_system() {
        let mut bytes = row(".", FILE_ATTRIBUTE_DIRECTORY, false);
        bytes.extend(row("..", FILE_ATTRIBUTE_DIRECTORY, false));
        bytes.extend(row("a", 32, false));
        bytes.extend(row("\u{e9} name", FILE_ATTRIBUTE_DIRECTORY, true));
        bytes.extend([9; 40]);
        let of = |bytes: &[u8]| {
            let mut out = Vec::new();
            entries(bytes, &mut out);
            out
        };
        let all = [
            (OsString::from("a"), Kind::File),
            (OsString::from("\u{e9} name"), Kind::Folder),
        ];
        assert_eq!(of(&bytes), all);
        for end in 0..bytes.len() {
            assert!(all.starts_with(&of(&bytes[..end])));
        }
    }
}
