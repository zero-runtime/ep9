//! ReadDirectoryChangesW: one call for each folder, all at one completion port, and one thread that takes the
//! ends of the calls, tells the events and starts the next call.
//!
//! ```text
//!  add     opens the folder ─► the first call ─► a box `Call` belongs to the system now
//!  thread  the end of a call ─► the box is back ─► its events ─► the folder is open? the next call : drop the box
//!  remove  closes the folder: the system ends its call, and the thread gets the box
//!  drop    all folders close, then a message ends the thread behind the last call
//! ```

use std::ffi::{OsStr, OsString, c_void};
use std::io::{Error, ErrorKind, Result};
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_DIRECTORY, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED,
    FILE_ACTION_REMOVED, FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME,
    FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_CREATION,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_ACCESS,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SECURITY, FILE_NOTIFY_CHANGE_SIZE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileStandardInfo,
    GetFileInformationByHandle, GetFileInformationByHandleEx, GetLongPathNameW, GetShortPathNameW,
    OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows_sys::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, OVERLAPPED, PostQueuedCompletionStatus,
};
use windows_sys::Win32::System::Threading::INFINITE;

use super::{Event, Kind, Tell};

/// The size of the buffer of a call in words of 4 bytes (libuv: 4,096 bytes).
const WORDS: usize = 1024;

const ALL: u32 = FILE_NOTIFY_CHANGE_FILE_NAME
    | FILE_NOTIFY_CHANGE_DIR_NAME
    | FILE_NOTIFY_CHANGE_ATTRIBUTES
    | FILE_NOTIFY_CHANGE_SIZE
    | FILE_NOTIFY_CHANGE_LAST_WRITE
    | FILE_NOTIFY_CHANGE_LAST_ACCESS
    | FILE_NOTIFY_CHANGE_CREATION
    | FILE_NOTIFY_CHANGE_SECURITY;

type Wide = Vec<u16>;

/// `text` with a NUL at its end.
fn wide(text: &OsStr) -> Wide {
    text.encode_wide().chain([0]).collect::<Wide>()
}

/// What is watched.
enum Aim {
    /// The folder with this path (no NUL).
    Folder(Wide),
    /// A file in the folder: its name, and its short name if it has one.
    File(Wide, Option<Wide>),
}

struct Folder {
    /// `None`: the watch has ended.
    dir: Mutex<Option<OwnedHandle>>,
    aim: Aim,
    recursive: bool,
    tell: Tell,
}

impl Folder {
    fn lock(&self) -> MutexGuard<'_, Option<OwnedHandle>> {
        self.dir.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A call of ReadDirectoryChangesW. `state` is the first field: the pointer that the port gives is that of the box.
#[repr(C)]
struct Call {
    state: OVERLAPPED,
    buffer: [u32; WORDS],
    folder: Arc<Folder>,
}

struct Port {
    port: OwnedHandle,
    /// The calls that the system has.
    calls: AtomicUsize,
}

/// The last id, and the open folders by id.
type Open = (u64, Vec<(u64, Arc<Folder>)>);

/// The watched folders of one loop.
pub struct Folders {
    port: Arc<Port>,
    open: Mutex<Open>,
}

impl std::fmt::Debug for Folders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Folders").finish_non_exhaustive()
    }
}

/// Opens the folder `path` (with its NUL), or a file: only to ask what it is.
fn open(path: &[u16]) -> Result<(OwnedHandle, bool)> {
    // SAFETY: `path` ends with a NUL and lives for the call; the 2 other pointers may be null.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_DELETE | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(Error::last_os_error());
    }
    // SAFETY: the call gave this handle to nobody else.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open, and `info` lives for the call.
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &raw mut info) } == 0 {
        return Err(Error::last_os_error());
    }
    Ok((
        handle,
        info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
    ))
}

/// The end of a path behind its last separator, and what is before it.
fn split(path: &[u16]) -> (Option<&[u16]>, &[u16]) {
    let slash = |c: &u16| *c == u16::from(b'\\') || *c == u16::from(b'/');
    match path.iter().rposition(slash) {
        Some(at) => (path.get(..=at), path.get(at + 1..).unwrap_or_default()),
        None => (None, path),
    }
}

/// Calls a function of the system that writes a path: with no room it says how much it needs.
fn path_of(call: impl Fn(*mut u16, u32) -> u32) -> Option<Wide> {
    let size = call(null_mut(), 0);
    if size == 0 {
        return None;
    }
    let mut out = vec![0; size as usize];
    let len = call(out.as_mut_ptr(), size);
    if len == 0 || len >= size {
        return None;
    }
    out.truncate(len as usize);
    Some(out)
}

impl Folders {
    pub fn new() -> Result<Folders> {
        // SAFETY: no file and no older port: a new port.
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, null_mut(), 0, 1) };
        if port.is_null() {
            return Err(Error::last_os_error());
        }
        let port = Arc::new(Port {
            // SAFETY: the call gave this handle to nobody else.
            port: unsafe { OwnedHandle::from_raw_handle(port) },
            calls: AtomicUsize::new(0),
        });
        let of_thread = Arc::clone(&port);
        std::thread::Builder::new()
            .name("fs.watch".into())
            .stack_size(256 * 1024)
            .spawn(move || run(&of_thread))?;
        Ok(Folders {
            port,
            open: Mutex::default(),
        })
    }

    /// Watches `path`, a folder or a file: its number.
    pub fn add(&self, path: &Path, recursive: bool, tell: Tell) -> Result<u64> {
        let given = wide(path.as_os_str());
        if given.iter().rev().skip(1).any(|c| *c == 0) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let whole = given.split_last().map_or(&[][..], |(_, path)| path);
        let (mut dir, is_folder) = open(&given)?;
        let aim = if is_folder {
            Aim::Folder(whole.to_vec())
        } else {
            // SAFETY: `given` ends with a NUL, and `to` has room for `size` units or is null with 0.
            let short = path_of(|to, size| unsafe { GetShortPathNameW(given.as_ptr(), to, size) });
            let (parent, name) = split(whole);
            // (a name with no folder: the folder of the process)
            let parent = match parent {
                Some(parent) => parent.iter().copied().chain([0]).collect::<Wide>(),
                None => wide(OsStr::new(".")),
            };
            let (folder, is_folder) = open(&parent)?;
            if !is_folder {
                return Err(Error::from_raw_os_error(ERROR_DIRECTORY.cast_signed()));
            }
            dir = folder;
            Aim::File(name.to_vec(), short.map(|short| split(&short).1.to_vec()))
        };
        // SAFETY: both handles are open.
        let port = unsafe {
            CreateIoCompletionPort(dir.as_raw_handle(), self.port.port.as_raw_handle(), CALL, 0)
        };
        if port.is_null() {
            return Err(Error::last_os_error());
        }
        let folder = Arc::new(Folder {
            dir: Mutex::new(Some(dir)),
            aim,
            recursive,
            tell,
        });
        let call = Box::new(Call {
            state: OVERLAPPED::default(),
            buffer: [0; WORDS],
            folder: Arc::clone(&folder),
        });
        start(&self.port, call).map_err(|(e, _)| e)?;
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.0 += 1;
        let id = open.0;
        open.1.push((id, folder));
        Ok(id)
    }

    /// Ends the watch `id`: its folder is closed when this comes back. An event that the thread tells now can
    /// still come.
    pub fn remove(&self, id: u64) {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = open.1.iter().position(|f| f.0 == id) {
            let (_, folder) = open.1.swap_remove(at);
            drop(open);
            folder.lock().take();
        }
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let open = self.open.get_mut().unwrap_or_else(PoisonError::into_inner);
        for (_, folder) in open.1.drain(..) {
            folder.lock().take();
        }
        // SAFETY: the port is open; the message has no memory.
        unsafe { PostQueuedCompletionStatus(self.port.port.as_raw_handle(), 0, END, null()) };
    }
}

/// The keys of the messages of the port.
const CALL: usize = 1;
const END: usize = 2;

/// Starts the call `call`; with an error the box comes back. Nothing for a folder that is closed.
fn start(port: &Port, mut call: Box<Call>) -> std::result::Result<(), (Error, Box<Call>)> {
    let folder = Arc::clone(&call.folder);
    let dir = folder.lock();
    let Some(dir) = &*dir else {
        return Ok(());
    };
    call.state = OVERLAPPED::default();
    port.calls.fetch_add(1, Ordering::AcqRel);
    let call = Box::into_raw(call);
    // SAFETY: the box belongs to the system from here on, until the port gives its pointer back; the folder is
    // open, and the lock keeps it open for the call.
    let ok = unsafe {
        ReadDirectoryChangesW(
            dir.as_raw_handle(),
            (&raw mut (*call).buffer).cast::<c_void>(),
            (WORDS * 4) as u32,
            i32::from(folder.recursive),
            ALL,
            null_mut(),
            (&raw mut (*call).state).cast(),
            None,
        )
    };
    if ok == 0 {
        let e = Error::last_os_error();
        port.calls.fetch_sub(1, Ordering::AcqRel);
        // SAFETY: the call did not start, so the port never gives this pointer.
        return Err((e, unsafe { Box::from_raw(call) }));
    }
    Ok(())
}

/// The thread of the port.
fn run(port: &Port) {
    let mut ends = false;
    while !ends || port.calls.load(Ordering::Acquire) > 0 {
        let (mut bytes, mut key, mut state) = (0_u32, 0_usize, null_mut::<OVERLAPPED>());
        // SAFETY: the port is open, and the 3 places live for the call.
        let ok = unsafe {
            GetQueuedCompletionStatus(
                port.port.as_raw_handle(),
                &raw mut bytes,
                &raw mut key,
                &raw mut state,
                INFINITE,
            )
        };
        let result = match ok {
            0 => Err(Error::last_os_error()),
            _ => Ok(bytes as usize),
        };
        if state.is_null() {
            // (the message of the drop; or the port itself has failed)
            if key != END {
                return;
            }
            ends = true;
            continue;
        }
        port.calls.fetch_sub(1, Ordering::AcqRel);
        // SAFETY: only calls of `start` have a state, and this is the end of one: the box is ours again.
        let call = unsafe { Box::from_raw(state.cast::<Call>()) };
        if call.folder.lock().is_none() {
            continue;
        }
        if !tell_all(&call, result) {
            continue;
        }
        if let Err((e, call)) = start(port, call) {
            // (libuv: the same way as the end of a call. The folder can be deleted since)
            tell_all(&call, Err(e));
        }
    }
}

/// Tells the events of a call that has ended; false: it was an error, and no call comes behind it.
fn tell_all(call: &Call, result: Result<usize>) -> bool {
    let folder = &*call.folder;
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(e) => {
            let gone = e.raw_os_error() == Some(ERROR_ACCESS_DENIED.cast_signed());
            (folder.tell)(match &folder.aim {
                // (the watched folder was deleted: no error)
                Aim::Folder(path) if gone && is_deleted(folder) => Ok(Event {
                    kind: Kind::Rename,
                    name: Some(OsString::from_wide(path)),
                }),
                _ => Err(e),
            });
            return false;
        }
    };
    if bytes == 0 {
        // (more changes than the buffer has room for)
        (folder.tell)(Ok(Event {
            kind: Kind::Change,
            name: None,
        }));
        return true;
    }
    let words = call.buffer.get(..bytes.div_ceil(4)).unwrap_or(&call.buffer);
    let mut at = 0;
    while let Some((next, action, name)) = entry(words, at) {
        if let Some(event) = event_of(&folder.aim, action, &name) {
            (folder.tell)(Ok(event));
        }
        if next == 0 {
            break;
        }
        at += next as usize / 4;
    }
    true
}

/// The entry `FILE_NOTIFY_INFORMATION` at the word `at`: the bytes to the next one, the action, the name.
fn entry(words: &[u32], at: usize) -> Option<(u32, u32, Wide)> {
    let [next, action, len] = words.get(at..at + 3)?.try_into().ok()?;
    let units = len as usize / 2;
    let text = words.get(at + 3..at + 3 + units.div_ceil(2))?;
    let mut name: Wide = text
        .iter()
        .flat_map(|w| [*w as u16, (*w >> 16) as u16])
        .collect::<Wide>();
    name.truncate(units);
    Some((next, action, name))
}

/// `_wcsnicmp` of names that have the same length (ASCII letters in both cases, as the locale "C" has them).
fn same(a: &[u16], b: &[u16]) -> bool {
    let low = |c: &u16| match *c {
        65..=90 => *c + 32,
        c => c,
    };
    a.len() == b.len() && a.iter().map(low).eq(b.iter().map(low))
}

fn event_of(aim: &Aim, action: u32, name: &[u16]) -> Option<Event> {
    let name = match aim {
        Aim::File(own, short) => {
            if !same(own, name) && !short.as_ref().is_some_and(|short| same(short, name)) {
                return None;
            }
            OsString::from_wide(own)
        }
        Aim::Folder(dir) => match action {
            FILE_ACTION_REMOVED | FILE_ACTION_RENAMED_OLD_NAME => OsString::from_wide(name),
            _ => OsString::from_wide(&long_name(dir, name).unwrap_or_else(|| name.to_vec())),
        },
    };
    let kind = match action {
        FILE_ACTION_ADDED
        | FILE_ACTION_REMOVED
        | FILE_ACTION_RENAMED_OLD_NAME
        | FILE_ACTION_RENAMED_NEW_NAME => Kind::Rename,
        FILE_ACTION_MODIFIED => Kind::Change,
        _ => return None,
    };
    Some(Event {
        kind,
        name: Some(name),
    })
}

/// The long form of `name` in the folder `dir`, if the file is there: the system can give a name of the form 8.3.
fn long_name(dir: &[u16], name: &[u16]) -> Option<Wide> {
    let path: Wide = [dir, &[u16::from(b'\\')], name, &[0]].concat();
    // SAFETY: `path` ends with a NUL, and `to` has room for `size` units or is null with 0.
    let long = path_of(|to, size| unsafe { GetLongPathNameW(path.as_ptr(), to, size) })?;
    if long.len() <= dir.len() || !same(long.get(..dir.len())?, dir) {
        return None;
    }
    let from = match dir.last() {
        Some(last) if *last == u16::from(b'\\') => dir.len(),
        _ => dir.len() + 1,
    };
    long.get(from..).map(<[u16]>::to_vec)
}

/// The watched folder waits for its deletion.
fn is_deleted(folder: &Folder) -> bool {
    let dir = folder.lock();
    let Some(dir) = &*dir else {
        return false;
    };
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the folder is open, and `info` has the size that the call gets.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            dir.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    ok != 0 && info.Directory != 0 && info.DeletePending != 0
}
