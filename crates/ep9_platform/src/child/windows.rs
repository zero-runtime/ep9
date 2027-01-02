//! Windows: the start of a child as libuv does it, its end.
//!
//! ```text
//!  the numbers 0 to 2     STARTUPINFO.hStdInput, hStdOutput, hStdError
//!  all numbers            STARTUPINFO.lpReserved2, in the form of the C runtime (node and libuv read it):
//!                         a count of 4 bytes, a byte of flags for each, then the handles
//!  the handles            copies that a child may inherit, and PROC_THREAD_ATTRIBUTE_HANDLE_LIST names them: no
//!                         other handle of this process goes into the child, whatever another thread does
//! ```

use std::ffi::c_void;
use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};
use std::os::windows::process::ExitStatusExt as _;
use std::process::ExitStatus;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_INVALID_HANDLE, GENERIC_READ, GENERIC_WRITE,
    HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_TYPE_CHAR,
    FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, GetStartupInfoW, INFINITE,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTF_USESHOWWINDOW,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::{Slot, Started};

/// What a child starts with.
#[derive(Clone, Debug, Default)]
pub struct Program {
    /// The path of the file, with its extension.
    pub file: String,
    /// The command line: the name of the program first, each part in quotes if it needs them.
    pub line: String,
    /// The names and the values of its environment.
    pub env: Vec<(String, String)>,
    /// The folder of the child; `None`: that of this process.
    pub cwd: Option<String>,
    /// The flags of `CreateProcessW`.
    pub flags: u32,
    /// Its window does not show (`SW_HIDE`).
    pub hide: bool,
}

// The flags of the C runtime for a descriptor.
const OPEN: u8 = 0x01;
const IS_PIPE: u8 = 0x08;
const IS_DEVICE: u8 = 0x40;

/// The most descriptors of a child (the count that the C runtime reads).
const MOST: usize = 255;

fn done(r: i32) -> Result<()> {
    match r {
        0 => Err(Error::last_os_error()),
        _ => Ok(()),
    }
}

/// A text for the system: with a 0 at its end, and none in it.
fn wide(text: &str) -> Result<Vec<u16>> {
    if text.contains('\0') {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(std::ffi::OsStr::new(text)
        .encode_wide()
        .chain([0])
        .collect())
}

/// A copy of `handle`; a child can inherit it if `inherit`.
fn copy(handle: RawHandle, inherit: bool) -> Result<OwnedHandle> {
    let mut new: HANDLE = null_mut();
    // SAFETY: both process handles are the one of this process, which needs no close; `new` lives for the call. A
    // value that is no open handle is an error.
    done(unsafe {
        let me = GetCurrentProcess();
        DuplicateHandle(
            me,
            handle,
            me,
            &raw mut new,
            0,
            i32::from(inherit),
            DUPLICATE_SAME_ACCESS,
        )
    })?;
    // SAFETY: the handle is new, and nobody else has it.
    Ok(unsafe { OwnedHandle::from_raw_handle(new) })
}

/// A new pipe for both ways: our end, which takes overlapped calls, and the end of the child, which takes them only if
/// `overlapped`: most programs read and write their streams with plain ones. (`uv__create_pipe_pair`: an anonymous pipe
/// has one way, and no overlapped calls.)
pub fn connection(overlapped: bool) -> Result<(OwnedHandle, File)> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    const ROOM: u32 = 1 << 16;
    // ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY: somebody has a pipe with this name.
    const TAKEN: [Option<i32>; 2] = [Some(5), Some(231)];
    let (ours, name) = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let time = time.map_or(0, |t| t.subsec_nanos());
        let name = format!(r"\\.\pipe\ep9-child-{}-{n}-{time:x}", std::process::id());
        let name = wide(&name)?;
        // SAFETY: the name lives for the call, and null stands for the default access rules.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                ROOM,
                ROOM,
                0,
                null(),
            )
        };
        if handle != INVALID_HANDLE_VALUE {
            // SAFETY: the handle is new, and nobody else has it.
            break (unsafe { OwnedHandle::from_raw_handle(handle) }, name);
        }
        let e = Error::last_os_error();
        if !TAKEN.contains(&e.raw_os_error()) {
            return Err(e);
        }
    };
    let access = GENERIC_READ | GENERIC_WRITE;
    // SAFETY: the name lives for the call; null stands for the default access rules and for no template.
    let theirs = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            0,
            null(),
            OPEN_EXISTING,
            if overlapped { FILE_FLAG_OVERLAPPED } else { 0 },
            null_mut(),
        )
    };
    if theirs == INVALID_HANDLE_VALUE {
        return Err(Error::last_os_error());
    }
    // SAFETY: as above.
    Ok((ours, unsafe { File::from_raw_handle(theirs) }))
}

/// The standard handle of this process with the number `i`; `None`: it has none.
fn standard(i: usize) -> Option<RawHandle> {
    let which = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    // SAFETY: the call takes a number only.
    let handle = unsafe { GetStdHandle(*which.get(i)?) };
    (!handle.is_null() && handle != INVALID_HANDLE_VALUE).then_some(handle)
}

fn bad_number() -> Error {
    Error::from_raw_os_error(ERROR_INVALID_HANDLE.cast_signed())
}

fn nothing(i: usize) -> Result<OwnedHandle> {
    let mut how = File::options();
    let file = how.read(true).write(i > 0).open("NUL")?;
    copy(file.as_raw_handle(), true)
}

/// The handles of a child, and what the C runtime wants to know about each.
#[derive(Default)]
struct Handles {
    all: Vec<(u8, Option<OwnedHandle>)>,
}

impl Handles {
    fn push(&mut self, handle: Option<OwnedHandle>) {
        let flags = match &handle {
            None => 0,
            // SAFETY: the handle is open.
            Some(h) => match unsafe { GetFileType(h.as_raw_handle()) } {
                FILE_TYPE_DISK => OPEN,
                FILE_TYPE_PIPE => OPEN | IS_PIPE,
                FILE_TYPE_CHAR => OPEN | IS_DEVICE,
                _ => OPEN | IS_DEVICE,
            },
        };
        self.all.push((flags, handle));
    }

    fn raw(&self, i: usize) -> HANDLE {
        let handle = self.all.get(i).and_then(|(_, h)| h.as_ref());
        handle.map_or(INVALID_HANDLE_VALUE, |h| h.as_raw_handle())
    }

    /// The text for `lpReserved2`.
    fn text(&self) -> Vec<u8> {
        let count = self.all.len();
        let mut text = Vec::with_capacity(size_of::<u32>() + count * (1 + size_of::<usize>()));
        text.extend_from_slice(&(count as u32).to_le_bytes());
        text.extend(self.all.iter().map(|(flags, _)| *flags));
        for i in 0..count {
            text.extend_from_slice(&self.raw(i).expose_provenance().to_le_bytes());
        }
        text
    }

    /// The handles that the child inherits. (No handle twice: each one is a copy of its own.)
    fn list(&self) -> Vec<HANDLE> {
        let open = self.all.iter().filter_map(|(_, h)| h.as_ref());
        open.map(|h| h.as_raw_handle()).collect::<Vec<HANDLE>>()
    }
}

/// The attributes of a start: the handles that the child inherits.
struct Attributes {
    /// (`usize`: the alignment of a pointer)
    memory: Vec<usize>,
}

impl Attributes {
    /// `handles` must live as long as the value.
    fn new(handles: &[HANDLE]) -> Result<Attributes> {
        let mut size = 0;
        // SAFETY: null asks for the size only, which the call writes to `size`. (It says that it failed.)
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &raw mut size) };
        let mut all = Attributes {
            memory: vec![0; size.div_ceil(size_of::<usize>())],
        };
        // SAFETY: the memory has `size` bytes and lives as long as the list.
        let made =
            done(unsafe { InitializeProcThreadAttributeList(all.at(), 1, 0, &raw mut size) });
        if let Err(e) = made {
            all.memory = Vec::new();
            return Err(e);
        }
        let attribute = PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize;
        // SAFETY: the list was made above, and the caller keeps `handles` until its end.
        done(unsafe {
            UpdateProcThreadAttribute(
                all.at(),
                0,
                attribute,
                handles.as_ptr().cast::<c_void>(),
                size_of_val(handles),
                null_mut(),
                null(),
            )
        })?;
        Ok(all)
    }

    fn at(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.memory.as_mut_ptr().cast::<c_void>()
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        if !self.memory.is_empty() {
            // SAFETY: the list was made in this memory.
            unsafe { DeleteProcThreadAttributeList(self.at()) };
        }
    }
}

/// The environment as the system wants it: `NAME=value` with a 0 behind each, in the order of the names, and a 0.
fn environment(mut env: Vec<(String, String)>) -> Result<Vec<u16>> {
    env.sort_by_cached_key(|(name, _)| name.to_uppercase().encode_utf16().collect::<Vec<u16>>());
    let mut text = Vec::new();
    for (name, value) in &env {
        text.extend(wide(&format!("{name}={value}"))?);
    }
    if text.is_empty() {
        text.push(0);
    }
    text.push(0);
    Ok(text)
}

/// Starts a child. No handle of this process goes into it but those of `slots`: the first one is its number 0.
pub fn start(program: Program, slots: Vec<Slot>) -> Result<Started> {
    super::prepare();
    if slots.len() > MOST {
        return Err(ErrorKind::Unsupported.into());
    }
    let mut pipes = Vec::with_capacity(slots.len());
    let mut theirs = Handles::default();
    for (i, slot) in slots.into_iter().enumerate() {
        let mut ours = None;
        let handle = match slot {
            Slot::Nothing if i > 2 => None,
            Slot::Nothing | Slot::Null => Some(nothing(i)?),
            // (a process with no console has no standard handles)
            Slot::Inherit if i < 3 => match standard(i) {
                Some(handle) => Some(copy(handle, true)?),
                None => None,
            },
            Slot::Inherit => Some(copy(given_handle(i).ok_or_else(bad_number)?, true)?),
            Slot::File(f) => Some(copy(f.as_raw_handle(), true)?),
            Slot::Pipe => {
                let (our, their) = connection(false)?;
                ours = Some(our);
                Some(copy(their.as_raw_handle(), true)?)
            }
        };
        pipes.push(ours);
        theirs.push(handle);
    }
    let (list, mut text) = (theirs.list(), theirs.text());
    let (file, mut line) = (wide(&program.file)?, wide(&program.line)?);
    let env = environment(program.env)?;
    let cwd = program.cwd.as_deref().map(wide).transpose()?;
    let mut how = STARTUPINFOEXW::default();
    how.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    how.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    if program.hide {
        // (wShowWindow is 0: SW_HIDE)
        how.StartupInfo.dwFlags |= STARTF_USESHOWWINDOW;
    }
    how.StartupInfo.hStdInput = theirs.raw(0);
    how.StartupInfo.hStdOutput = theirs.raw(1);
    how.StartupInfo.hStdError = theirs.raw(2);
    how.StartupInfo.cbReserved2 = u16::try_from(text.len()).map_err(Error::other)?;
    how.StartupInfo.lpReserved2 = text.as_mut_ptr();
    let mut attributes = match list.is_empty() {
        true => None,
        false => Some(Attributes::new(&list)?),
    };
    how.lpAttributeList = attributes.as_mut().map_or(null_mut(), Attributes::at);
    let mut made = PROCESS_INFORMATION::default();
    let flags = program.flags | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
    // SAFETY: each text has a 0 at its end, and all of them live for the call, as do `how`, the list of the handles
    // and the handles. `line` may be written to. Null stands for the default access rules.
    let started = done(unsafe {
        CreateProcessW(
            file.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            i32::from(!list.is_empty()),
            flags,
            env.as_ptr().cast::<c_void>(),
            cwd.as_ref().map_or(null(), |c| c.as_ptr()),
            (&raw const how).cast::<STARTUPINFOW>(),
            &raw mut made,
        )
    });
    drop(attributes);
    started?;
    // SAFETY: the 2 handles are new, and nobody else has them.
    let process = unsafe {
        drop(OwnedHandle::from_raw_handle(made.hThread));
        OwnedHandle::from_raw_handle(made.hProcess)
    };
    let child = super::Child(Child {
        process,
        pid: made.dwProcessId,
        end: None,
    });
    Ok(Started { child, pipes })
}

pub(super) type Watch = OwnedHandle;

#[derive(Debug)]
pub(super) struct Child {
    process: OwnedHandle,
    pid: u32,
    end: Option<ExitStatus>,
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.pid
    }

    pub(super) fn kill(&mut self, signal: i32) -> Result<()> {
        if signal == 0 {
            return Ok(());
        }
        // SAFETY: the handle is that of our child, with all rights.
        let r = done(unsafe { TerminateProcess(self.process.as_raw_handle(), 1) });
        match r {
            // (ERROR_ACCESS_DENIED: it has ended)
            Err(e) if e.raw_os_error() == Some(5) && self.try_end()?.is_some() => Ok(()),
            r => r,
        }
    }

    pub(super) fn try_end(&mut self) -> Result<Option<ExitStatus>> {
        if self.end.is_some() {
            return Ok(self.end);
        }
        // SAFETY: the handle is open. No wait.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => return Ok(None),
            WAIT_OBJECT_0 => {}
            _ => return Err(Error::last_os_error()),
        }
        let mut code = 0;
        // SAFETY: the handle is open, and `code` lives for the call.
        done(unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &raw mut code) })?;
        self.end = Some(ExitStatus::from_raw(code));
        Ok(self.end)
    }

    pub(super) fn wait(&mut self) -> Result<ExitStatus> {
        wait(copy(self.process.as_raw_handle(), false)?)?;
        self.try_end()?.ok_or_else(|| ErrorKind::Other.into())
    }

    pub(super) fn watch(&self) -> Result<Watch> {
        copy(self.process.as_raw_handle(), false)
    }
}

pub(super) fn wait(process: Watch) -> Result<()> {
    // SAFETY: `process` is an open handle of a process for the whole call.
    match unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) } {
        WAIT_OBJECT_0 => Ok(()),
        _ => Err(Error::last_os_error()),
    }
}

pub(super) fn prepare() {
    let mut all: Vec<RawHandle> = startup_handles().collect();
    all.extend((0..3).filter_map(standard));
    for handle in all {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            continue;
        }
        // SAFETY: the call reads no memory, and a value that is no open handle is an error. The flag
        // changes nothing in this process. (An error: that handle stays as it is, as in libuv.)
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// How many descriptors the parent of this process gave.
pub fn given_count() -> usize {
    startup_handles().count()
}

/// A copy of the handle that the parent of this process gave as the descriptor `i`. `None`: it gave none.
pub fn given(i: usize) -> Option<OwnedHandle> {
    copy(given_handle(i)?, false).ok()
}

fn given_handle(i: usize) -> Option<RawHandle> {
    let handle = startup_handles().nth(i)?;
    (!handle.is_null() && handle != INVALID_HANDLE_VALUE).then_some(handle)
}

/// The handles of the descriptors that the parent gave with the C runtime's form (node and libuv do).
fn startup_handles() -> impl Iterator<Item = RawHandle> {
    static ALL: OnceLock<Vec<usize>> = OnceLock::new();
    let all = ALL.get_or_init(read_startup_handles);
    all.iter()
        .map(|h| std::ptr::with_exposed_provenance_mut(*h))
}

fn read_startup_handles() -> Vec<usize> {
    const COUNT: usize = size_of::<u32>();
    const HANDLE: usize = size_of::<usize>();
    let mut info = STARTUPINFOW::default();
    // SAFETY: `info` is a live STARTUPINFOW of this frame, which the call fills.
    unsafe { GetStartupInfoW(&raw mut info) };
    let size = usize::from(info.cbReserved2);
    if info.lpReserved2.is_null() || size < COUNT {
        return Vec::new();
    }
    // SAFETY: the system says that `size` bytes are at `lpReserved2`; they belong to the start record
    // of this process, which nobody changes or frees.
    let bytes = unsafe { std::slice::from_raw_parts(info.lpReserved2.cast_const(), size) };
    let Some((count, rest)) = bytes.split_first_chunk::<COUNT>() else {
        return Vec::new();
    };
    let count = u32::from_le_bytes(*count) as usize;
    // (a text of another form: no handles. libuv takes at most 255 too)
    if count > MOST || size < COUNT + count * (1 + HANDLE) {
        return Vec::new();
    }
    let handles = rest.get(count..).unwrap_or_default();
    let handles = handles.as_chunks::<{ HANDLE }>().0.iter().take(count);
    handles.map(|h| usize::from_le_bytes(*h)).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::io::{Read as _, Write as _};

    use super::*;

    fn cmd(line: &str) -> Program {
        let root = std::env::var("SystemRoot").unwrap();
        let path = format!(r"{root}\System32");
        Program {
            file: format!(r"{path}\cmd.exe"),
            line: format!("cmd.exe {line}"),
            env: vec![
                ("SystemRoot".into(), root),
                ("PATH".into(), path),
                ("EP9_A".into(), "b c".into()),
            ],
            ..Program::default()
        }
    }

    /// The streams, the environment and the status of a child.
    #[test]
    fn a_child_has_its_streams() {
        let slots = vec![Slot::Pipe, Slot::Pipe, Slot::Null];
        let mut s = start(cmd("/d /c \"echo %EP9_A%& more& exit 7\""), slots).unwrap();
        let mut to = File::from(s.pipes[0].take().unwrap());
        let mut from = File::from(s.pipes[1].take().unwrap());
        to.write_all(b"text\r\n").unwrap();
        drop(to);
        let mut out = String::new();
        // (the end of a pipe is an error of the system for a plain read)
        let mut bytes = [0; 256];
        while let Ok(n @ 1..) = from.read(&mut bytes) {
            out.push_str(&String::from_utf8_lossy(&bytes[..n]));
        }
        assert!(
            out.starts_with("b c\r\n") && out.contains("text"),
            "{out:?}"
        );
        assert_eq!(s.child.wait().unwrap().code(), Some(7));
        assert!(s.pipes[2].is_none());
    }

    #[test]
    fn a_file_that_is_no_program() {
        let mut p = cmd("");
        p.file = r"C:\no\such\file.exe".into();
        let e = start(p, vec![Slot::Null, Slot::Null, Slot::Null]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::NotFound);
    }
}
