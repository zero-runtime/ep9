//! [`super`] on Windows.

use std::fs::{File, OpenOptions};
use std::io::{Error, Result};
use std::mem::{MaybeUninit, size_of};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER,
    ERROR_NOT_SUPPORTED, GENERIC_WRITE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_READONLY, FILE_BASIC_INFO, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_TYPE_PIPE, FILE_WRITE_ATTRIBUTES, FileBasicInfo, FileDispositionInfo,
    FileDispositionInfoEx, GetDiskFreeSpaceExW, GetDiskFreeSpaceW, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetFileType, GetVolumePathNameW, MOVEFILE_REPLACE_EXISTING,
    MoveFileExW, ReOpenFile, SetFileInformationByHandle,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Pipes::PeekNamedPipe;

use super::SystemStats;

pub(crate) fn error(code: u32) -> Error {
    Error::from_raw_os_error(code.cast_signed())
}

/// `path` as the system wants it: UTF-16 with a 0 at the end.
fn wide(path: &Path) -> Result<Vec<u16>> {
    let mut out: Vec<u16> = path.as_os_str().encode_wide().collect();
    if out.contains(&0) {
        return Err(error(ERROR_INVALID_PARAMETER));
    }
    out.push(0);
    Ok(out)
}

/// The result of a call that gives 0 when it fails.
fn check(result: i32) -> Result<()> {
    if result == 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

pub(super) fn access(path: &Path, mode: i32) -> Result<()> {
    let attributes = std::fs::symlink_metadata(path)?.file_attributes();
    let refused = mode & 2 != 0
        && attributes & FILE_ATTRIBUTE_READONLY != 0
        && attributes & FILE_ATTRIBUTE_DIRECTORY == 0;
    if refused {
        Err(error(ERROR_ACCESS_DENIED))
    } else {
        Ok(())
    }
}

pub(super) fn clone_file(_from: &File, _to: &File) -> Result<()> {
    Err(error(ERROR_NOT_SUPPORTED))
}

pub(super) fn system_stats(path: &Path) -> Result<SystemStats> {
    // (the calls below look at the volume only: the path has to be there)
    drop(open_for_attributes(path, true)?);
    let path = wide(path)?;
    let mut root = [0u16; 512];
    // SAFETY: `path` ends with a 0 and lives until the call ends; `root` has the length that is given.
    check(unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) })?;
    let (mut sectors, mut bytes, mut free, mut all) = (0, 0, 0, 0);
    // SAFETY: `root` ends with a 0 (the call above wrote it), and the four places live until the call
    // ends.
    check(unsafe {
        GetDiskFreeSpaceW(root.as_ptr(), &mut sectors, &mut bytes, &mut free, &mut all)
    })?;
    let (mut available, mut total, mut unused) = (0u64, 0u64, 0u64);
    // SAFETY: as above, with three places.
    check(unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut available, &mut total, &mut unused) })?;
    let size = (u64::from(sectors) * u64::from(bytes)).max(1);
    Ok(SystemStats {
        kind: 0,
        block_size: size,
        fragment_size: size,
        blocks: total / size,
        free: unused / size,
        available: available / size,
        files: 0,
        free_files: 0,
    })
}

/// (std's `rename` tries a second way when the system refuses: it then puts a folder at the place of an empty
/// one, and a file at the place of an open one. libuv has this one call.)
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both end with a 0 and live until the call ends.
    check(unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_REPLACE_EXISTING) })
}

/// Takes away an empty folder, also a read-only one, as libuv.
pub fn remove_dir(path: &Path) -> Result<()> {
    let r = std::fs::remove_dir(path);
    let refused = Some(ERROR_ACCESS_DENIED.cast_signed());
    if r.as_ref().is_err_and(|e| e.raw_os_error() == refused)
        && std::fs::symlink_metadata(path)?.file_attributes() & READ_ONLY_FOLDER == READ_ONLY_FOLDER
        && mark_folder(path, false).is_ok()
    {
        let again = std::fs::remove_dir(path);
        if again.is_err() {
            let _ = mark_folder(path, true);
        }
        return again;
    }
    r
}

const READ_ONLY_FOLDER: u32 = FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_DIRECTORY;

/// Sets or takes away the read-only mark of a folder.
fn mark_folder(path: &Path, on: bool) -> Result<()> {
    let folder = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    mark(&folder, on)
}

/// Takes away an open file, a link or an empty folder, also a read-only one: its name is free at once, as on
/// unix, or on an old file system when the last program closes it. `file`: opened with the rights to delete
/// it and to read and write its attributes.
pub(crate) fn delete(file: &File) -> Result<()> {
    let info = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    // SAFETY: the handle is open during the call, and `info` is the struct of this class with its size.
    let r = check(unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    });
    // (libuv: the codes of a file system that does not know this)
    let unknown = [
        ERROR_INVALID_FUNCTION,
        ERROR_NOT_SUPPORTED,
        ERROR_INVALID_PARAMETER,
    ];
    match &r {
        Err(e)
            if unknown
                .map(|c| Some(c.cast_signed()))
                .contains(&e.raw_os_error()) => {}
        _ => return r,
    }
    let read_only = basic_info(file)?.FileAttributes & FILE_ATTRIBUTE_READONLY != 0;
    if read_only {
        mark(file, false)?;
    }
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: as above.
    let r = check(unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    });
    if r.is_err() && read_only {
        let _ = mark(file, true);
    }
    r
}

/// Is it a pipe or a socket?
pub(super) fn is_pipe(file: &File) -> bool {
    // SAFETY: the handle is open during the call.
    let kind = unsafe { GetFileType(file.as_raw_handle()) };
    kind == FILE_TYPE_PIPE
}

/// Are there bytes in the pipe, or its end? (A socket or a terminal gives an error: no.)
pub(super) fn can_read_now(file: &File) -> bool {
    let mut count = 0;
    // SAFETY: the handle is open during the call; there is no buffer, and `count` lives until the call ends.
    let r = check(unsafe {
        PeekNamedPipe(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &raw mut count,
            null_mut(),
        )
    });
    match r {
        Ok(()) => count > 0,
        Err(e) => e.raw_os_error() == Some(ERROR_BROKEN_PIPE.cast_signed()),
    }
}

/// Opens `path` (a folder too) only to ask what it is; `follow`: a link gives the file that it names.
pub fn open_for_attributes(path: &Path, follow: bool) -> Result<File> {
    let flags = if follow {
        FILE_FLAG_BACKUP_SEMANTICS
    } else {
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
    };
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(flags)
        .open(path)
}

/// Which file is it? Two files with the same `device` and `index` are one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    pub device: u64,
    pub index: u64,
    pub links: u64,
    /// The last change of the file or of what is known about it: steps of 100 ns since 1601.
    pub changed: i64,
}

/// The identity of an open file.
pub fn id(file: &File) -> Result<FileId> {
    let handle = file.as_raw_handle();
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    // SAFETY: the handle is open during the call, and `info` has the size and the alignment of the
    // struct that the call writes.
    check(unsafe { GetFileInformationByHandle(handle, info.as_mut_ptr()) })?;
    // SAFETY: the call wrote the struct, and zeros are a value of each of its fields.
    let info = unsafe { info.assume_init() };
    Ok(FileId {
        device: u64::from(info.dwVolumeSerialNumber),
        index: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
        links: u64::from(info.nNumberOfLinks),
        changed: basic_info(file)?.ChangeTime,
    })
}

fn basic_info(file: &File) -> Result<FILE_BASIC_INFO> {
    let mut info = MaybeUninit::<FILE_BASIC_INFO>::zeroed();
    // SAFETY: the handle is open during the call, and `info` has the size (given) and the alignment of
    // the struct that the call writes for this class.
    check(unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            info.as_mut_ptr().cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    })?;
    // SAFETY: the call wrote the struct, and zeros are a value of each of its fields.
    Ok(unsafe { info.assume_init() })
}

/// Sets or takes away the read-only mark of an open file, also of one that was opened only to read.
pub fn set_read_only(file: &File, on: bool) -> Result<()> {
    // SAFETY: the handle is open during the call.
    let handle = unsafe {
        ReOpenFile(
            file.as_raw_handle(),
            FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
            0,
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(Error::last_os_error());
    }
    // SAFETY: the call above made this handle, and nothing else closes it.
    let file = unsafe { File::from_raw_handle(handle) };
    mark(&file, on)
}

/// (see [`set_read_only`]) `file`: opened with the rights to read and write its attributes.
fn mark(file: &File, on: bool) -> Result<()> {
    let mut info = basic_info(file)?;
    let mut attributes = info.FileAttributes & !FILE_ATTRIBUTE_READONLY;
    if on {
        attributes |= FILE_ATTRIBUTE_READONLY;
    }
    // (0 for the attributes and for a time: no change of it)
    info = FILE_BASIC_INFO {
        CreationTime: 0,
        LastAccessTime: 0,
        LastWriteTime: 0,
        ChangeTime: 0,
        FileAttributes: if attributes == 0 {
            FILE_ATTRIBUTE_NORMAL
        } else {
            attributes
        },
    };
    // SAFETY: the handle is open during the call, and `info` is the struct of this class with its size.
    check(unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw const info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    })
}

const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

/// Makes the folder `link` a junction to the folder `target`, a full path (libuv's
/// `fs__create_junction`).
pub fn make_junction(target: &Path, link: &Path) -> Result<()> {
    let wide_target = wide(target)?;
    let text = wide_target.split_last().map_or(&[][..], |(_, text)| text);
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    let long = text.strip_prefix(prefix.as_slice());
    let name = long.unwrap_or(text);
    let is = |at: usize, c: char| name.get(at) == Some(&(c as u16));
    let drive = is(1, ':') && (is(2, '\\') || is(2, '/'));
    if long.is_none() && !drive {
        return Err(error(ERROR_INVALID_PARAMETER));
    }
    // One separator for a row of them.
    let mut plain: Vec<u16> = Vec::new();
    for unit in name {
        let unit = if *unit == u16::from(b'/') {
            u16::from(b'\\')
        } else {
            *unit
        };
        if unit != u16::from(b'\\') || plain.last() != Some(&unit) {
            plain.push(unit);
        }
    }
    let mut inner: Vec<u16> = r"\??\".encode_utf16().collect();
    inner.extend(&plain);

    // REPARSE_DATA_BUFFER of a mount point: tag (4 bytes), length of the rest (2), 0 (2), then the
    // places and lengths in bytes of the 2 names (2 each), then the names, each with a 0.
    let bytes = |units: usize| u16::try_from(units * 2).map_err(|_| error(ERROR_INVALID_PARAMETER));
    let names = inner.len() + 1 + plain.len() + 1;
    let mut data: Vec<u16> = vec![
        (IO_REPARSE_TAG_MOUNT_POINT & 0xFFFF) as u16,
        (IO_REPARSE_TAG_MOUNT_POINT >> 16) as u16,
        bytes(4 + names)?,
        0,
        0,
        bytes(inner.len())?,
        bytes(inner.len() + 1)?,
        bytes(plain.len())?,
    ];
    data.extend(&inner);
    data.push(0);
    data.extend(&plain);
    data.push(0);
    let size = u32::from(bytes(data.len())?);

    std::fs::create_dir(link)?;
    let made = (|| {
        let folder = OpenOptions::new()
            .access_mode(GENERIC_WRITE)
            .share_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(link)?;
        let mut written = 0;
        // SAFETY: the handle is open during the call; the input is `data` with its size, there is no
        // output, `written` lives until the call ends, and with no OVERLAPPED the call waits.
        check(unsafe {
            DeviceIoControl(
                folder.as_raw_handle(),
                FSCTL_SET_REPARSE_POINT,
                data.as_ptr().cast(),
                size,
                null_mut(),
                0,
                &mut written,
                null_mut(),
            )
        })
    })();
    if made.is_err() {
        let _ = std::fs::remove_dir(link);
    }
    made
}
