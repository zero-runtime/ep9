//! kqueue for files, FSEvents for folders.

use std::ffi::{CStr, CString, OsStr, OsString, c_char, c_int, c_void};
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{AsRawFd, FromRawFd as _, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use super::{Event, Kind, Tell};

// ---- kqueue --------------------------------------------------------------------------------------

/// The watched files of one loop.
#[derive(Debug)]
pub struct Queue(OwnedFd);

/// An open file of a [`Queue`]. Its drop ends the watch.
#[derive(Debug)]
pub struct File(std::fs::File);

/// The file with this descriptor has changed.
#[derive(Clone, Copy, Debug)]
pub struct Fired {
    pub fd: RawFd,
    pub kind: Kind,
}

const NOTES: u32 = libc::NOTE_ATTRIB
    | libc::NOTE_WRITE
    | libc::NOTE_RENAME
    | libc::NOTE_DELETE
    | libc::NOTE_EXTEND
    | libc::NOTE_REVOKE;

fn entry(fd: RawFd, flags: u16, notes: u32) -> libc::kevent {
    libc::kevent {
        ident: fd.unsigned_abs() as usize,
        filter: libc::EVFILT_VNODE,
        flags,
        fflags: notes,
        data: 0,
        udata: null_mut(),
    }
}

impl Queue {
    pub fn new() -> Result<Queue> {
        // SAFETY: the call reads no memory.
        let fd = unsafe { libc::kqueue() };
        if fd == -1 {
            return Err(Error::last_os_error());
        }
        // SAFETY: the call gave this number to nobody else.
        let queue = Queue(unsafe { OwnedFd::from_raw_fd(fd) });
        // SAFETY: the descriptor is open; the call reads no memory. (A child gets no kqueue in any case.)
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        Ok(queue)
    }

    /// The next change of `file` is an event, one: then `file` waits for another [`Queue::add`] (libuv does
    /// it behind the callback, so that a callback that writes to its file does not call itself).
    pub fn add(&self, file: &File) -> Result<()> {
        let change = entry(file.fd(), libc::EV_ADD | libc::EV_ONESHOT, NOTES);
        loop {
            // SAFETY: `change` lives for the call, the list of the results is empty, and the 2 descriptors
            // are open.
            let r = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    &raw const change,
                    1,
                    null_mut(),
                    0,
                    null(),
                )
            };
            if r != -1 {
                return Ok(());
            }
            let e = Error::last_os_error();
            if e.kind() != ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    /// The files that changed, at most 64, in `out`, which is empty. `WouldBlock`: none.
    pub fn read(&self, out: &mut Vec<Fired>) -> Result<()> {
        let mut list = [entry(0, 0, 0); 64];
        let now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let n = loop {
            // SAFETY: `list` has room for 64 entries, and both live for the call.
            let n = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    null(),
                    0,
                    list.as_mut_ptr(),
                    64,
                    &raw const now,
                )
            };
            if n != -1 {
                break n;
            }
            let e = Error::last_os_error();
            if e.kind() != ErrorKind::Interrupted {
                return Err(e);
            }
        };
        out.extend(list.iter().take(n.unsigned_abs() as usize).map(|e| Fired {
            fd: RawFd::try_from(e.ident).unwrap_or(-1),
            kind: match e.fflags & (libc::NOTE_ATTRIB | libc::NOTE_EXTEND) {
                0 => Kind::Rename,
                _ => Kind::Change,
            },
        }));
        match out.is_empty() {
            true => Err(ErrorKind::WouldBlock.into()),
            false => Ok(()),
        }
    }
}

impl AsRawFd for Queue {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

impl File {
    /// `None`: `path` is a folder ([`Folders`]).
    pub fn open(path: &Path) -> Result<Option<File>> {
        let file = std::fs::File::open(path)?;
        let is_folder = file.metadata().is_ok_and(|m| m.is_dir());
        Ok((!is_folder).then_some(File(file)))
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    /// Its name now; that of a file that is gone too.
    pub fn name(&self) -> Option<OsString> {
        let mut path = [0_u8; libc::PATH_MAX as usize];
        // SAFETY: the call writes at most PATH_MAX bytes, with a NUL, and the descriptor is open.
        let r = unsafe { libc::fcntl(self.fd(), libc::F_GETPATH, path.as_mut_ptr()) };
        if r == -1 {
            return None;
        }
        let path = CStr::from_bytes_until_nul(&path).ok()?.to_bytes();
        let name = path.rsplit(|b| *b == b'/').next().unwrap_or_default();
        Some(OsStr::from_bytes(name).to_owned())
    }
}

// ---- FSEvents ------------------------------------------------------------------------------------

type Ref = *const c_void;
type StreamCallback = unsafe extern "C" fn(
    stream: Ref,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
);

/// `FSEventStreamContext`.
#[repr(C)]
struct Context {
    version: isize,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(*const c_void)>,
    describe: Option<unsafe extern "C" fn(*const c_void) -> Ref>,
}

/// The functions of CoreFoundation and CoreServices. A program that watches no folder does not load these
/// libraries: with a link to them each start of ep9 would.
struct Api {
    array: unsafe extern "C" fn(Ref, *const Ref, isize, *const c_void) -> Ref,
    array_calls: *const c_void,
    release: unsafe extern "C" fn(Ref),
    text: unsafe extern "C" fn(Ref, *const c_char) -> Ref,
    create: unsafe extern "C" fn(Ref, StreamCallback, *const Context, Ref, u64, f64, u32) -> Ref,
    set_queue: unsafe extern "C" fn(Ref, *mut c_void),
    start: unsafe extern "C" fn(Ref) -> u8,
    stop: unsafe extern "C" fn(Ref),
    invalidate: unsafe extern "C" fn(Ref),
    release_stream: unsafe extern "C" fn(Ref),
}

// SAFETY: functions and a constant of libraries that are never unloaded.
unsafe impl Send for Api {}
// SAFETY: as above.
unsafe impl Sync for Api {}

fn api() -> Result<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    #[expect(
        clippy::missing_transmute_annotations,
        reason = "the field of `Api` says the type"
    )]
    let load = || {
        let open = |path: &CStr| {
            // SAFETY: `path` ends with a NUL; these libraries of the system run no code of this program.
            let lib = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
            (!lib.is_null()).then_some(lib)
        };
        let base =
            open(c"/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation")?;
        let services =
            open(c"/System/Library/Frameworks/CoreServices.framework/Versions/A/CoreServices")?;
        let find = |lib, name: &CStr| {
            // SAFETY: `lib` is open for ever, and `name` ends with a NUL.
            let p = unsafe { libc::dlsym(lib, name.as_ptr()) };
            (!p.is_null()).then_some(p)
        };
        // SAFETY: each name has the type that the headers of the system give it (CFArray.h, CFBase.h,
        // CFString.h, FSEvents.h).
        unsafe {
            use std::mem::transmute as of;
            Some(Api {
                array: of::<*mut c_void, _>(find(base, c"CFArrayCreate")?),
                array_calls: find(base, c"kCFTypeArrayCallBacks")?,
                release: of::<*mut c_void, _>(find(base, c"CFRelease")?),
                text: of::<*mut c_void, _>(find(
                    base,
                    c"CFStringCreateWithFileSystemRepresentation",
                )?),
                create: of::<*mut c_void, _>(find(services, c"FSEventStreamCreate")?),
                set_queue: of::<*mut c_void, _>(find(services, c"FSEventStreamSetDispatchQueue")?),
                start: of::<*mut c_void, _>(find(services, c"FSEventStreamStart")?),
                stop: of::<*mut c_void, _>(find(services, c"FSEventStreamStop")?),
                invalidate: of::<*mut c_void, _>(find(services, c"FSEventStreamInvalidate")?),
                release_stream: of::<*mut c_void, _>(find(services, c"FSEventStreamRelease")?),
            })
        }
    };
    // (libuv: UV_ENOSYS)
    let none = || Error::from_raw_os_error(libc::ENOSYS);
    API.get_or_init(load).as_ref().ok_or_else(none)
}

unsafe extern "C" {
    // (libSystem, which each program has)
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut c_void;
    fn dispatch_async_f(
        queue: *mut c_void,
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    );
    fn dispatch_release(object: *mut c_void);
}

const NO_DEFER: u32 = 0x2;
const FILE_EVENTS: u32 = 0x10;
const SINCE_NOW: u64 = u64::MAX;
/// The time that the system waits for more events, in seconds.
const LATENCY: f64 = 0.05;

const CREATED: u32 = 0x100;
const REMOVED: u32 = 0x200;
const INODE_META: u32 = 0x400;
const RENAMED: u32 = 0x800;
const MODIFIED: u32 = 0x1000;
const FINDER_INFO: u32 = 0x2000;
const CHANGE_OWNER: u32 = 0x4000;
const XATTR: u32 = 0x8000;
const IS_FOLDER: u32 = 0x2_0000;
/// Lost events, the end of the history, a volume that came or went, another root.
const OF_SYSTEM: u32 = 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x80;
const A_CHANGE: u32 = CHANGE_OWNER | FINDER_INFO | INODE_META | MODIFIED | XATTR;
const A_RENAME: u32 = CREATED | REMOVED | RENAMED;

struct Folder {
    id: u64,
    /// The path with no links.
    real: Vec<u8>,
    recursive: bool,
    tell: Tell,
}

/// A stream that runs. Only code on the queue touches it.
struct Stream(Ref);

// SAFETY: a stream can be used from any thread; here only one at a time does it.
unsafe impl Send for Stream {}

#[derive(Default)]
struct State {
    folders: Vec<Folder>,
    last: u64,
    /// The stream does not have the folders of `folders`.
    stale: bool,
    stream: Option<Stream>,
}

struct Shared {
    queue: *mut c_void,
    state: Mutex<State>,
}

// SAFETY: a dispatch queue is made for use from each thread.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: the queue of this value. Work that waits there holds the queue itself.
        unsafe { dispatch_release(self.queue) };
    }
}

/// The watched folders of one loop: one stream for all, as the system has room for a few hundred streams of a
/// process.
pub struct Folders(Arc<Shared>);

impl std::fmt::Debug for Folders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Folders").finish_non_exhaustive()
    }
}

impl Folders {
    pub fn new() -> Result<Folders> {
        api()?;
        // SAFETY: the label ends with a NUL; no attributes: one call after the other.
        let queue = unsafe { dispatch_queue_create(c"ep9.fs.watch".as_ptr(), null()) };
        if queue.is_null() {
            return Err(ErrorKind::OutOfMemory.into());
        }
        Ok(Folders(Arc::new(Shared {
            queue,
            state: Mutex::default(),
        })))
    }

    /// Watches the folder `path`: its number. The watch begins a moment later, on another thread.
    pub fn add(&self, path: &Path, recursive: bool, tell: Tell) -> Result<u64> {
        let real = std::fs::canonicalize(path)?;
        let id = {
            let mut state = self.0.lock();
            state.last += 1;
            let id = state.last;
            state.folders.push(Folder {
                id,
                real: real.as_os_str().as_bytes().to_vec(),
                recursive,
                tell,
            });
            state.stale = true;
            id
        };
        self.renew();
        Ok(id)
    }

    /// Ends the watch `id`: when this comes back, no event of it comes any more.
    pub fn remove(&self, id: u64) {
        let old = {
            let mut state = self.0.lock();
            let at = state.folders.iter().position(|f| f.id == id);
            state.stale |= at.is_some();
            at.map(|at| state.folders.remove(at))
        };
        if old.is_some() {
            self.renew();
        }
    }

    /// Makes the stream again, on the queue. Many calls in a row make it once.
    fn renew(&self) {
        let shared = Arc::into_raw(Arc::clone(&self.0));
        // SAFETY: the queue is open, and `renew` takes the count of `shared` back.
        unsafe { dispatch_async_f(self.0.queue, shared.cast_mut().cast(), renew) };
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        {
            let mut state = self.0.lock();
            state.folders.clear();
            state.stale = true;
        }
        self.renew();
    }
}

unsafe extern "C" fn renew(shared: *mut c_void) {
    // SAFETY: `Folders::renew` gave this count away for this call.
    let shared = unsafe { Arc::from_raw(shared.cast::<Shared>()) };
    let (old, paths) = {
        let mut state = shared.lock();
        if !std::mem::take(&mut state.stale) {
            return;
        }
        let paths: Vec<Vec<u8>> = state.folders.iter().map(|f| f.real.clone()).collect();
        (state.stream.take(), paths)
    };
    let Ok(api) = api() else {
        return;
    };
    if let Some(Stream(old)) = old {
        // SAFETY: a stream that runs, and nobody else has it.
        unsafe {
            (api.stop)(old);
            (api.invalidate)(old);
            (api.release_stream)(old);
        }
    }
    if paths.is_empty() {
        return;
    }
    let made = start(api, &shared, &paths);
    let mut state = shared.lock();
    match made {
        Ok(stream) => state.stream = Some(stream),
        Err(code) => {
            for folder in &state.folders {
                (folder.tell)(Err(Error::from_raw_os_error(code)));
            }
        }
    }
}

/// A new stream for `paths`, or the number of an error.
fn start(api: &Api, shared: &Arc<Shared>, paths: &[Vec<u8>]) -> std::result::Result<Stream, c_int> {
    let mut texts: Vec<Ref> = Vec::with_capacity(paths.len());
    for path in paths {
        let Ok(path) = CString::new(path.as_slice()) else {
            continue;
        };
        // SAFETY: `path` ends with a NUL and lives for the call.
        let text = unsafe { (api.text)(null(), path.as_ptr()) };
        if !text.is_null() {
            texts.push(text);
        }
    }
    let whole = texts.len() == paths.len();
    let count = isize::try_from(texts.len()).unwrap_or(0);
    // SAFETY: `texts` has `count` strings. The array holds each of them, so this code gives its own away.
    let list = unsafe {
        let list = (api.array)(null(), texts.as_ptr(), count, api.array_calls);
        for text in texts {
            (api.release)(text);
        }
        list
    };
    if list.is_null() {
        return Err(libc::ENOMEM);
    }
    // The system takes and gives back each count itself, also in a call that fails: with no `retain` here such
    // a call would still give one back, which nobody took.
    unsafe extern "C" fn keep_shared(shared: *const c_void) -> *const c_void {
        // SAFETY: `info` of the context, which `start` or an older count keeps for this call.
        unsafe { Arc::increment_strong_count(shared.cast::<Shared>()) };
        shared
    }
    unsafe extern "C" fn drop_shared(shared: *const c_void) {
        // SAFETY: gives back a count of `keep_shared`.
        unsafe { Arc::decrement_strong_count(shared.cast::<Shared>()) };
    }
    let context = Context {
        version: 0,
        info: Arc::as_ptr(shared).cast_mut().cast(),
        retain: Some(keep_shared),
        release: Some(drop_shared),
        describe: None,
    };
    let flags = NO_DEFER | FILE_EVENTS;
    // SAFETY: `context` and `list` live for the call, which copies the one and holds the other.
    let stream = unsafe {
        let stream = match whole {
            true => (api.create)(
                null(),
                on_events,
                &raw const context,
                list,
                SINCE_NOW,
                LATENCY,
                flags,
            ),
            false => null(),
        };
        (api.release)(list);
        stream
    };
    if stream.is_null() {
        return Err(libc::ENOMEM);
    }
    // SAFETY: a new stream that nobody else has.
    unsafe {
        (api.set_queue)(stream, shared.queue);
        if (api.start)(stream) == 0 {
            (api.invalidate)(stream);
            (api.release_stream)(stream);
            // (libuv: UV_EMFILE. The system has no room for one more stream)
            return Err(libc::EMFILE);
        }
    }
    Ok(Stream(stream))
}

/// The events of the stream (`uv__fsevents_event_cb`).
unsafe extern "C" fn on_events(
    _stream: Ref,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    _ids: *const u64,
) {
    // SAFETY: the stream holds a count of `info` as long as it lives, and it calls only while it lives.
    let shared = unsafe { &*info.cast::<Shared>() };
    // SAFETY: the system gives `count` texts that end with a NUL, and `count` flags.
    let (paths, flags) = unsafe {
        (
            std::slice::from_raw_parts(paths.cast::<*const c_char>(), count),
            std::slice::from_raw_parts(flags, count),
        )
    };
    let state = shared.lock();
    for folder in &state.folders {
        for (path, flags) in paths.iter().zip(flags) {
            // SAFETY: as above.
            let path = unsafe { CStr::from_ptr(*path) }.to_bytes();
            if let Some(event) = event_for(path, *flags, &folder.real, folder.recursive) {
                (folder.tell)(Ok(event));
            }
        }
    }
}

/// What a watch of `real` hears of a change of `path`.
pub(super) fn event_for(path: &[u8], flags: u32, real: &[u8], recursive: bool) -> Option<Event> {
    if flags & OF_SYSTEM != 0 {
        return None;
    }
    let mut flags = flags;
    let name = if real == b"/" {
        path
    } else {
        match path.strip_prefix(real)? {
            // (the folder itself: its own name. "Created" and "removed" are always set and say nothing)
            [] => {
                flags &= !A_RENAME;
                path.rsplit(|b| *b == b'/').next().unwrap_or_default()
            }
            [b'/', name @ ..] => name,
            // (another folder whose name begins with this one)
            _ => return None,
        }
    };
    if !recursive && name.iter().skip(1).any(|b| *b == b'/') {
        return None;
    }
    let is_change = flags & A_RENAME == 0 && (flags & A_CHANGE != 0 || flags & IS_FOLDER == 0);
    Some(Event {
        kind: if is_change {
            Kind::Change
        } else {
            Kind::Rename
        },
        name: (!name.is_empty()).then(|| OsStr::from_bytes(name).to_owned()),
    })
}
