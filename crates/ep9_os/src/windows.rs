//! Windows: the only unsafe code of the crate there. Every block is a call of the system with memory
//! that this function owns.

use std::cell::OnceCell;
use std::fs::File;
use std::io::{Error, ErrorKind, Read as _, Result, Write as _};
use std::mem::{ManuallyDrop, size_of, zeroed};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessorPerformanceInformation,
};
use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, ERROR_BUFFER_OVERFLOW, ERROR_INVALID_HANDLE,
    ERROR_INVALID_PARAMETER, ERROR_IO_PENDING, ERROR_NO_DATA, FILETIME, HANDLE, HMODULE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses,
    IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6,
};
use windows_sys::Win32::Security::TOKEN_READ;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType, ReadFile, WriteFile,
};
use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
    ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
    GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, INPUT_RECORD, KEY_EVENT,
    PeekConsoleInputW, ReadConsoleInputW, ReadConsoleW, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleMode, SetConsoleTitleW, WriteConsoleW,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, CancelSynchronousIo, GetOverlappedResult, OVERLAPPED,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::ProcessStatus::{
    K32EnumProcessModules, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_VALUE_TYPE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, GetComputerNameExW, GetNativeSystemInfo, GetTickCount64,
    GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW, PROCESSOR_ARCHITECTURE_AMD64,
    PROCESSOR_ARCHITECTURE_ARM64, SYSTEM_INFO,
};
use windows_sys::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetCurrentThread,
    GetCurrentThreadId, GetPriorityClass, GetProcessIoCounters, GetProcessTimes, GetThreadTimes,
    HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, INFINITE, IO_COUNTERS, NORMAL_PRIORITY_CLASS,
    OpenProcess, OpenProcessToken, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_INFORMATION, REALTIME_PRIORITY_CLASS, ResetEvent, SetEvent, SetPriorityClass,
    TerminateProcess, WaitForMultipleObjects, WaitForSingleObject,
};
use windows_sys::Win32::System::WindowsProgramming::{
    GetUserNameW, SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_CAPITAL, VK_CONTROL, VK_LWIN, VK_MENU, VK_NUMLOCK, VK_RWIN, VK_SCROLL, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::GetUserProfileDirectoryW;

use crate::pipe::event;
use crate::{Cpu, FdKind, Interface, Memory, TtyMode, Uname, Usage, User, Wait};

/// The result of a call that gives 0 and sets the last error.
fn check(r: i32) -> Result<()> {
    if r == 0 {
        Err(Error::last_os_error())
    } else {
        Ok(())
    }
}

fn code(e: u32) -> Error {
    Error::from_raw_os_error(e.cast_signed())
}

/// The text of UTF-16 units, up to the first 0.
fn text(units: &[u16]) -> String {
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(units.get(..end).unwrap_or_default())
}

/// `s` in UTF-16 with a 0 at its end.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A handle that this crate opened.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and open, and nobody has it after this.
        unsafe { CloseHandle(self.0) };
    }
}

// ---- files and terminals -------------------------------------------------------------------------

/// The handle of a standard stream.
fn handle(fd: i32) -> Result<HANDLE> {
    let which = match fd {
        0 => STD_INPUT_HANDLE,
        1 => STD_OUTPUT_HANDLE,
        2 => STD_ERROR_HANDLE,
        _ => return Err(code(ERROR_INVALID_HANDLE)),
    };
    // SAFETY: the call takes these 3 numbers and only reads.
    let h = unsafe { GetStdHandle(which) };
    if h == INVALID_HANDLE_VALUE || h.is_null() {
        Err(code(ERROR_INVALID_HANDLE))
    } else {
        Ok(h)
    }
}

pub(crate) fn console_mode(h: HANDLE) -> Option<u32> {
    let mut mode = 0;
    // SAFETY: `mode` lives for the call; a handle that is no console gives an error.
    (unsafe { GetConsoleMode(h, &raw mut mode) } != 0).then_some(mode)
}

/// (Asked once: the kind of an open file does not change.)
pub(crate) fn fd_kind(fd: i32) -> FdKind {
    static KIND: [OnceLock<FdKind>; 3] = [const { OnceLock::new() }; 3];
    let place = usize::try_from(fd).ok().and_then(|i| KIND.get(i));
    place.map_or(FdKind::Unknown, |k| *k.get_or_init(|| kind_now(fd)))
}

fn kind_now(fd: i32) -> FdKind {
    let Ok(h) = handle(fd) else {
        return FdKind::Unknown;
    };
    // SAFETY: the call only reads; a handle that is not open gives FILE_TYPE_UNKNOWN.
    match unsafe { GetFileType(h) } {
        FILE_TYPE_CHAR if console_mode(h).is_some() => FdKind::Tty,
        FILE_TYPE_CHAR | FILE_TYPE_DISK => FdKind::File,
        FILE_TYPE_PIPE => FdKind::Pipe,
        _ => FdKind::Unknown,
    }
}

pub(crate) fn window_size(fd: i32) -> Result<(u32, u32)> {
    let h = handle(fd)?;
    // SAFETY: a CONSOLE_SCREEN_BUFFER_INFO has only numbers: zeros are a valid value.
    let mut i: CONSOLE_SCREEN_BUFFER_INFO = unsafe { zeroed() };
    // SAFETY: `i` lives for the call.
    check(unsafe { GetConsoleScreenBufferInfo(h, &raw mut i) })?;
    let rows = i32::from(i.srWindow.Bottom) - i32::from(i.srWindow.Top) + 1;
    Ok((
        u32::try_from(i.dwSize.X).unwrap_or(0),
        u32::try_from(rows).unwrap_or(0),
    ))
}

/// The mode of the console input before the first change.
static FIRST_MODE: OnceLock<u32> = OnceLock::new();

/// (The console input is one for the process, and its first mode is enough.)
#[derive(Default)]
pub(crate) struct TtyModes(());

impl TtyModes {
    pub(crate) fn set(&mut self, fd: i32, mode: TtyMode) -> Result<()> {
        if fd != 0 {
            return Err(Error::from(ErrorKind::InvalidInput));
        }
        let h = handle(fd)?;
        let now = console_mode(h).ok_or_else(|| code(ERROR_INVALID_HANDLE))?;
        let (flags, extra) = match mode {
            TtyMode::Normal => (
                ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT,
                0,
            ),
            // (the keys that have no character come as the escape sequences of a terminal)
            TtyMode::Raw => (ENABLE_WINDOW_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT),
            TtyMode::Io => return Err(Error::from(ErrorKind::Unsupported)),
        };
        if FIRST_MODE.set(now).is_ok() {
            unsafe extern "C" {
                /// (the C runtime, which std has too)
                fn atexit(f: extern "C" fn()) -> i32;
            }
            extern "C" fn run() {
                reset_ttys();
            }
            // SAFETY: `run` is a function with no arguments that lives as long as the process.
            unsafe { atexit(run) };
        }
        // SAFETY: the call takes a handle and flags.
        if extra != 0 && unsafe { SetConsoleMode(h, flags | extra) } != 0 {
            return Ok(());
        }
        // SAFETY: as above.
        check(unsafe { SetConsoleMode(h, flags) })
    }
}

pub(crate) fn reset_ttys() {
    if let Some(mode) = FIRST_MODE.get()
        && let Ok(h) = handle(0)
    {
        // SAFETY: the call takes a handle and flags.
        unsafe { SetConsoleMode(h, *mode) };
    }
}

pub(crate) fn prepare_terminal(fd: i32) {
    if let Ok(h) = handle(fd)
        && let Some(mode) = console_mode(h)
    {
        // SAFETY: the call takes a handle and flags. An old console refuses: then it shows the sequences.
        unsafe { SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) };
    }
}

// ---- reads and writes ----------------------------------------------------------------------------

/// The standard handle as a file of std. It is never closed.
fn file(fd: i32) -> Result<ManuallyDrop<File>> {
    // SAFETY: the handle is open as far as the process knows, and `ManuallyDrop` keeps it open. A handle
    // that is not open gives errors.
    Ok(ManuallyDrop::new(unsafe {
        File::from_raw_handle(handle(fd)?)
    }))
}

thread_local! {
    /// The event of the calls that this thread makes on pipes, one after the other. (A new one for each call would
    /// be 2 more calls of the system for each line of `console.log`.)
    static EVENT: OnceCell<OwnedHandle> = const { OnceCell::new() };
}

/// Makes one call on the pipe `h`: `call` gets the state of the call, which has the event of this thread. The count
/// of bytes. `bell`: this event ends the call, if the pipe was opened for overlapped calls.
///
/// (A call with no state, as those of std, waits for the open file itself. If the pipe was opened for overlapped
/// calls, the end of every other call on it ends that wait, also of one that another thread or program makes, and
/// even of a question about the file; std then ends the process.
///
/// The program that gave us the pipe can have bound the same open file to its completion port: node does so with
/// `stdio: [other.stdout]`, and with its own stdio that a child inherits. The end of a call with a state goes to that
/// port too, and that program takes our address for one of its own, and crashes. The lowest bit of the event stops
/// this; the system does not read it as a part of the handle.)
fn on_pipe(
    h: HANDLE,
    bell: Option<HANDLE>,
    call: impl FnOnce(*mut OVERLAPPED) -> i32,
) -> Result<usize> {
    let mut last = None;
    let kept = EVENT.try_with(|kept| {
        if kept.get().is_none() {
            let _ = kept.set(event()?);
        }
        kept.get().map_or(
            Err(Error::from(ErrorKind::Other)),
            |e| Ok(e.as_raw_handle()),
        )
    });
    let event = match kept {
        Ok(event) => event?,
        // (the thread is at its end, and its event is closed)
        Err(_) => last.insert(event()?).as_raw_handle(),
    };
    let mut state = OVERLAPPED {
        hEvent: event.map_addr(|a| a | 1),
        ..OVERLAPPED::default()
    };
    if call(&raw mut state) == 0 {
        let e = Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_IO_PENDING.cast_signed()) {
            return Err(e);
        }
        if let Some(bell) = bell {
            let both = [event, bell];
            // SAFETY: the 2 handles are open for the whole call, and the list has 2 of them.
            let r = unsafe { WaitForMultipleObjects(2, both.as_ptr(), 0, INFINITE) };
            if r != WAIT_OBJECT_0 {
                // SAFETY: `state` is that of the call that goes on. (An error: it has ended.)
                unsafe { CancelIoEx(h, &raw const state) };
            }
        }
    }
    let mut n = 0;
    // SAFETY: `state` is that of the call above, with the event of this thread, which no other call uses now. This
    // waits for the end of the call: the system does not use its memory any more when this function comes back.
    check(unsafe { GetOverlappedResult(h, &raw const state, &raw mut n, 1) })?;
    Ok(n as usize)
}

/// One read of a pipe; 0: its end.
pub(crate) fn read_pipe(h: HANDLE, buf: &mut [u8]) -> Result<usize> {
    let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    let to = buf.as_mut_ptr();
    // SAFETY: the pointer and the length are those of `buf`, and `on_pipe` comes back after the end of the call.
    let r = on_pipe(h, None, |state| unsafe {
        ReadFile(h, to, len, null_mut(), state)
    });
    match r {
        // The other end is closed: that is the end of a pipe.
        Err(e) if e.raw_os_error() == Some(ERROR_BROKEN_PIPE.cast_signed()) => Ok(0),
        r => r,
    }
}

/// One write to a pipe.
pub(crate) fn write_pipe(h: HANDLE, bytes: &[u8]) -> Result<usize> {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    // SAFETY: the pointer and the length are those of `bytes`, and `on_pipe` comes back after the end of the call.
    on_pipe(h, None, |state| unsafe {
        WriteFile(h, bytes.as_ptr(), len, null_mut(), state)
    })
}

/// What the last read of the console left: a high surrogate whose other half comes with the next read, and
/// bytes that did not fit.
#[derive(Default)]
pub(crate) struct Input {
    high: Option<u16>,
    bytes: Vec<u8>,
}

impl Input {
    pub(crate) fn read(&mut self, fd: i32, buf: &mut [u8]) -> Result<usize> {
        match fd_kind(fd) {
            FdKind::Tty => self.read_console(handle(fd)?, buf),
            FdKind::Pipe => read_pipe(handle(fd)?, buf),
            _ => file(fd)?.read(buf),
        }
    }

    fn read_console(&mut self, h: HANDLE, buf: &mut [u8]) -> Result<usize> {
        while self.bytes.is_empty() {
            let mut units = [0u16; 4096];
            let mut n = 0;
            // SAFETY: the call writes at most the count of units that it gets, the length of `units`; `n`
            // lives for the call.
            check(unsafe {
                ReadConsoleW(
                    h,
                    units.as_mut_ptr().cast(),
                    units.len() as u32,
                    &raw mut n,
                    null(),
                )
            })?;
            if n == 0 {
                // Ctrl+C ended the read; its handler does the rest.
                return Err(Error::from(ErrorKind::Interrupted));
            }
            let mut all: Vec<u16> = Vec::from_iter(self.high.take());
            all.extend_from_slice(units.get(..n as usize).unwrap_or_default());
            if let Some(last) = all.last().copied().filter(|u| (0xD800..0xDC00).contains(u)) {
                self.high = Some(last);
                all.pop();
            }
            self.bytes = String::from_utf16_lossy(&all).into_bytes();
        }
        let n = buf.len().min(self.bytes.len());
        for (to, from) in buf.iter_mut().zip(self.bytes.drain(..n)) {
            *to = from;
        }
        Ok(n)
    }
}

/// The first bytes of a character whose other bytes come with the next write to the console.
#[derive(Default)]
pub(crate) struct Output {
    left: Vec<u8>,
}

impl Output {
    /// (node makes the pipes of the standard streams blocking on Windows, so a write waits there too.)
    pub(crate) fn write_now(&mut self, fd: i32, bytes: &[u8]) -> Result<usize> {
        self.write_all(fd, bytes).map(|()| bytes.len())
    }

    pub(crate) fn write_some(&mut self, fd: i32, bytes: &[u8]) -> Result<usize> {
        self.write_now(fd, bytes)
    }

    pub(crate) fn write_all(&mut self, fd: i32, bytes: &[u8]) -> Result<()> {
        match fd_kind(fd) {
            FdKind::Tty => {}
            FdKind::Pipe => {
                let mut rest = bytes;
                while !rest.is_empty() {
                    match write_pipe(handle(fd)?, rest)? {
                        0 => return Err(Error::from(ErrorKind::WriteZero)),
                        n => rest = rest.get(n..).unwrap_or_default(),
                    }
                }
                return Ok(());
            }
            _ => return file(fd)?.write_all(bytes),
        }
        self.left.extend_from_slice(bytes);
        let next = self
            .left
            .split_off(self.left.len() - crate::unfinished(&self.left));
        let bytes = std::mem::replace(&mut self.left, next);
        write_console(handle(fd)?, &String::from_utf8_lossy(&bytes))
    }
}

fn write_console(h: HANDLE, text: &str) -> Result<()> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut rest = units.as_slice();
    while !rest.is_empty() {
        // (an old console takes at most 64 KB at once; never cut a pair of surrogates)
        let mut len = rest.len().min(8192);
        if len < rest.len()
            && rest
                .get(len - 1)
                .is_some_and(|u| (0xD800..0xDC00).contains(u))
        {
            len -= 1;
        }
        let mut n = 0;
        // SAFETY: the call reads `len` units, at most the length of `rest`; `n` lives for the call.
        check(unsafe { WriteConsoleW(h, rest.as_ptr().cast(), len as u32, &raw mut n, null()) })?;
        rest = rest.get(n as usize..).unwrap_or_default();
    }
    Ok(())
}

pub(crate) fn shutdown_write(_fd: i32) {}

/// How long [`Gate::cancel`] tries to end a read that has not begun.
const SOON: Duration = Duration::from_millis(20);

/// Waits for input on a standard handle, and another thread can end the wait.
#[derive(Debug)]
pub struct Gate {
    cancelled: AtomicBool,
    /// Ends the wait for a pipe that was opened for overlapped calls.
    bell: OwnedHandle,
    /// The thread that waits now; 0: none.
    thread: AtomicU32,
}

impl Gate {
    pub fn new() -> Result<Gate> {
        Ok(Gate {
            cancelled: AtomicBool::new(false),
            bell: event()?,
            thread: AtomicU32::new(0),
        })
    }

    /// Ends the wait that lasts now, or the next one. A read that already waits in the system for a line
    /// of the console goes on: what it gets is not lost, the next [`crate::Input::read`] is this one.
    pub fn cancel(&self) {
        use windows_sys::Win32::System::Threading::THREAD_TERMINATE;
        self.cancelled.store(true, Ordering::SeqCst);
        // SAFETY: the event is open.
        unsafe { SetEvent(self.bell.as_raw_handle()) };
        let id = self.thread.load(Ordering::SeqCst);
        if id == 0 {
            return;
        }
        // SAFETY: the call takes numbers; it gives null if the thread is gone.
        let h = unsafe { OpenThread(THREAD_TERMINATE, 0, id) };
        if h.is_null() {
            return;
        }
        let h = Owned(h);
        // The thread may be between its check of the flag and the read: try until it saw one of them. But while
        // another thread or program reads the pipe, the read does not begin, and nothing ends it before that one.
        // Then the wait goes on: it takes no input, and gives `Cancelled` at its end.
        let began = Instant::now();
        while self.thread.load(Ordering::SeqCst) == id && began.elapsed() < SOON {
            // SAFETY: the handle has the right that this call needs. It ends a read of that thread, and the
            // thread makes only the reads of `wait` while its number is in `thread`.
            if unsafe { CancelSynchronousIo(h.0) } != 0 {
                return;
            }
            std::thread::yield_now();
        }
    }

    /// Waits until `fd` has input, or its end, or [`Gate::cancel`].
    pub fn wait(&self, fd: i32) -> Result<Wait> {
        let kind = fd_kind(fd);
        if kind == FdKind::Pipe {
            // SAFETY: no arguments: the number of this thread.
            let id = unsafe { GetCurrentThreadId() };
            let (h, bell) = (handle(fd)?, self.bell.as_raw_handle());
            // SAFETY: the event is open.
            unsafe { ResetEvent(bell) };
            self.thread.store(id, Ordering::SeqCst);
            if !self.cancelled.load(Ordering::SeqCst) {
                // A read of 0 bytes ends when the pipe has some. (An error: the read that comes next has it too.)
                // SAFETY: 0 bytes, so the null buffer is not used.
                let _ = on_pipe(h, Some(bell), |state| unsafe {
                    ReadFile(h, null_mut(), 0, null_mut(), state)
                });
            }
            self.thread.store(0, Ordering::SeqCst);
        }
        if kind == FdKind::Tty {
            let h = handle(fd)?;
            let mut ready = false;
            while !ready && !self.cancelled.load(Ordering::SeqCst) {
                // SAFETY: the handle of the console input can be waited for: it is ready when an event is
                // there. The wait takes at most 100 ms.
                ready = unsafe { WaitForSingleObject(h, 100) } == WAIT_OBJECT_0 && key_waits(h)?;
            }
        }
        if self.cancelled.swap(false, Ordering::SeqCst) {
            return Ok(Wait::Cancelled);
        }
        Ok(Wait::Ready)
    }
}

/// True if a key that gives input waits at the console. Takes the events in front of it away: a read of a
/// line ignores them (a key that goes up, the mouse, the focus, a new size) and waits for a whole line, which
/// nothing can end. The Return that ended the last line goes up after it: with that event alone a program that
/// has paused its stdin would take the next line, which another program may wait for.
fn key_waits(h: HANDLE) -> Result<bool> {
    loop {
        // SAFETY: an INPUT_RECORD has only numbers: zeros are a valid value.
        let mut e: INPUT_RECORD = unsafe { zeroed() };
        let mut n = 0;
        // SAFETY: the call writes at most one record to `e`; `n` lives for the call.
        check(unsafe { PeekConsoleInputW(h, &raw mut e, 1, &raw mut n) })?;
        if n == 0 {
            return Ok(false);
        }
        if u32::from(e.EventType) == KEY_EVENT {
            // SAFETY: the type says which part of the union is there, and a character is a number.
            let (key, unit) = unsafe {
                let key = e.Event.KeyEvent;
                (key, key.uChar.UnicodeChar)
            };
            let input = match key.wVirtualKeyCode {
                // (Alt and the digits of a character: it comes when Alt goes up)
                VK_MENU => unit != 0,
                VK_SHIFT | VK_CONTROL | VK_CAPITAL | VK_NUMLOCK | VK_SCROLL | VK_LWIN | VK_RWIN => {
                    false
                }
                _ => key.bKeyDown != 0,
            };
            if input {
                return Ok(true);
            }
        }
        // SAFETY: as above. The event is there, so the call does not wait.
        check(unsafe { ReadConsoleInputW(h, &raw mut e, 1, &raw mut n) })?;
    }
}

// ---- the facts of the system ---------------------------------------------------------------------

/// A text in the registry of the machine.
pub(crate) fn registry_text(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut out = [0u16; 512];
    let mut size = size_of::<[u16; 512]>() as u32;
    let mut kind: REG_VALUE_TYPE = 0;
    // SAFETY: the names end with a 0; `out` and `size` live for the call, and `size` is the size of `out`.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            &raw mut kind,
            out.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    (r == 0).then(|| text(&out))
}

fn registry_number(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let mut out = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: as in `registry_text`; null: the kind of the value is not wanted.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut out).cast(),
            &raw mut size,
        )
    };
    (r == 0).then_some(out)
}

pub(crate) fn uname() -> Result<Uname> {
    // SAFETY: an OSVERSIONINFOW has only numbers: zeros are a valid value.
    let mut v: OSVERSIONINFOW = unsafe { zeroed() };
    v.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
    // SAFETY: `v` lives for the call and says its size.
    unsafe { RtlGetVersion(&raw mut v) };
    let mut version = registry_text(
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "ProductName",
    )
    .unwrap_or_default();
    // (the registry of Windows 11 still says 10)
    if v.dwMajorVersion == 10
        && v.dwBuildNumber >= 22000
        && let Some(rest) = version.strip_prefix("Windows 10")
    {
        version = format!("Windows 11{rest}");
    }
    let pack = text(&v.szCSDVersion);
    if !pack.is_empty() {
        if !version.is_empty() {
            version.push(' ');
        }
        version.push_str(&pack);
    }
    let (machine, _) = system();
    Ok(Uname {
        sysname: "Windows_NT".into(),
        release: format!(
            "{}.{}.{}",
            v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber
        ),
        version,
        machine: machine.into(),
    })
}

/// The name of the processor and the count of CPUs.
fn system() -> (&'static str, u32) {
    // SAFETY: a SYSTEM_INFO has only numbers and pointers: zeros are a valid value.
    let mut i: SYSTEM_INFO = unsafe { zeroed() };
    // SAFETY: `i` lives for the call.
    unsafe { GetNativeSystemInfo(&raw mut i) };
    // SAFETY: both variants of the union are numbers.
    let name = match unsafe { i.Anonymous.Anonymous.wProcessorArchitecture } {
        PROCESSOR_ARCHITECTURE_AMD64 => "x86_64",
        PROCESSOR_ARCHITECTURE_ARM64 => "arm64",
        _ => "unknown",
    };
    (name, i.dwNumberOfProcessors)
}

pub(crate) fn hostname() -> Result<String> {
    let mut buf = [0u16; 256];
    let mut n = buf.len() as u32;
    // SAFETY: `buf` and `n` live for the call, and `n` is the length of `buf`.
    check(unsafe {
        GetComputerNameExW(
            ComputerNamePhysicalDnsHostname,
            buf.as_mut_ptr(),
            &raw mut n,
        )
    })?;
    Ok(text(&buf))
}

pub(crate) fn uptime() -> Result<f64> {
    // SAFETY: no arguments.
    Ok(unsafe { GetTickCount64() } as f64 / 1000.0)
}

pub(crate) fn load_average() -> [f64; 3] {
    [0.0; 3]
}

pub(crate) fn memory() -> Memory {
    // SAFETY: a MEMORYSTATUSEX has only numbers: zeros are a valid value.
    let mut m: MEMORYSTATUSEX = unsafe { zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `m` lives for the call and says its size. After an error the numbers stay 0.
    unsafe { GlobalMemoryStatusEx(&raw mut m) };
    Memory {
        total: m.ullTotalPhys,
        free: m.ullAvailPhys,
        available: m.ullAvailPhys,
        constrained: 0,
    }
}

fn memory_counters() -> Result<PROCESS_MEMORY_COUNTERS> {
    // SAFETY: the struct has only numbers: zeros are a valid value.
    let mut c: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `c` lives for the call, and `size` is its size.
    check(unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &raw mut c, size) })?;
    Ok(c)
}

pub(crate) fn resident_memory() -> Result<u64> {
    memory_counters().map(|c| c.WorkingSetSize as u64)
}

pub(crate) fn cpus() -> Result<Vec<Cpu>> {
    let (_, count) = system();
    let zero = SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION {
        IdleTime: 0,
        KernelTime: 0,
        UserTime: 0,
        Reserved1: [0; 2],
        Reserved2: 0,
    };
    let mut list = vec![zero; count as usize];
    let size = count * size_of::<SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION>() as u32;
    let mut got = 0;
    // SAFETY: `list` and `got` live for the call, and `size` is the size of `list` in bytes.
    let r = unsafe {
        NtQuerySystemInformation(
            SystemProcessorPerformanceInformation,
            list.as_mut_ptr().cast(),
            size,
            &raw mut got,
        )
    };
    if r < 0 {
        return Err(Error::other(format!("NtQuerySystemInformation: {r:#x}")));
    }
    // (the unit is 100 ns; the kernel time has the idle time in it; Reserved1 is the time of DPCs and
    // interrupts)
    let ms = |t: i64| (t / 10_000) as f64;
    let one = |(i, t): (usize, &SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION)| {
        let key = format!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\{i}");
        Cpu {
            model: registry_text(&key, "ProcessorNameString").unwrap_or_default(),
            speed_mhz: f64::from(registry_number(&key, "~MHz").unwrap_or(0)),
            user: ms(t.UserTime),
            nice: 0.0,
            sys: ms(t.KernelTime - t.IdleTime),
            idle: ms(t.IdleTime),
            irq: ms(t.Reserved1[1]),
        }
    };
    Ok(list.iter().enumerate().map(one).collect())
}

/// The address in `sa`, and the scope of an IPv6 one.
///
/// # Safety
/// `sa` is null or points to a socket address of the size that its family has.
unsafe fn address(sa: *const SOCKADDR) -> Option<(IpAddr, Option<u32>)> {
    if sa.is_null() {
        return None;
    }
    // SAFETY: not null; each address starts with its family.
    match unsafe { (*sa).sa_family } {
        AF_INET => {
            // SAFETY: the family says that it is a SOCKADDR_IN; a union of numbers.
            let a = unsafe {
                sa.cast::<SOCKADDR_IN>()
                    .read_unaligned()
                    .sin_addr
                    .S_un
                    .S_addr
            };
            Some((Ipv4Addr::from(a.to_ne_bytes()).into(), None))
        }
        AF_INET6 => {
            // SAFETY: the family says that it is a SOCKADDR_IN6.
            let a = unsafe { sa.cast::<SOCKADDR_IN6>().read_unaligned() };
            // SAFETY: all variants of both unions are numbers.
            let (ip, scope) = unsafe { (a.sin6_addr.u.Byte, a.Anonymous.sin6_scope_id) };
            Some((Ipv6Addr::from(ip).into(), Some(scope)))
        }
        _ => None,
    }
}

/// The mask with `bits` ones at its start, for an address like `of`.
fn netmask(of: IpAddr, bits: u8) -> IpAddr {
    let bits = u32::from(bits);
    match of {
        IpAddr::V4(_) => Ipv4Addr::from(!u32::MAX.checked_shr(bits).unwrap_or(0)).into(),
        IpAddr::V6(_) => Ipv6Addr::from(!u128::MAX.checked_shr(bits).unwrap_or(0)).into(),
    }
}

pub(crate) fn interfaces() -> Result<Vec<Interface>> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 << 10;
    // (units of 8 bytes: the entries need that alignment)
    let mut buf: Vec<u64>;
    loop {
        buf = vec![0; (size as usize).div_ceil(8)];
        // SAFETY: `buf` and `size` live for the call, and `size` is at most the size of `buf`.
        let r = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC),
                flags,
                null(),
                buf.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        match r {
            0 => break,
            ERROR_BUFFER_OVERFLOW => {}
            ERROR_NO_DATA => return Ok(Vec::new()),
            e => return Err(code(e)),
        }
    }
    let mut out: Vec<Interface> = Vec::new();
    let mut at: *const IP_ADAPTER_ADDRESSES_LH = buf.as_ptr().cast();
    while !at.is_null() {
        // SAFETY: `at` is an entry of the list in `buf`, which lives until this returns.
        let a = unsafe { &*at };
        at = a.Next;
        if a.OperStatus != IfOperStatusUp {
            continue;
        }
        // SAFETY: the name is a text in `buf` with a 0 at its end.
        let name = unsafe {
            let len = (0..).take_while(|i| *a.FriendlyName.add(*i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(a.FriendlyName, len))
        };
        let mac = a.PhysicalAddress.first_chunk::<6>().copied();
        let mac = mac.filter(|_| a.PhysicalAddressLength == 6);
        let mut one = a.FirstUnicastAddress;
        while !one.is_null() {
            // SAFETY: an entry of the list in `buf`.
            let u = unsafe { &*one };
            one = u.Next;
            // SAFETY: the address of an entry has the size of its family.
            if let Some((address, scope)) = unsafe { address(u.Address.lpSockaddr) } {
                out.push(Interface {
                    name: name.clone(),
                    address,
                    netmask: netmask(address, u.OnLinkPrefixLength),
                    mac: mac.unwrap_or_default(),
                    internal: a.IfType == IF_TYPE_SOFTWARE_LOOPBACK,
                    scope,
                });
            }
        }
    }
    Ok(out)
}

// ---- users, priority -----------------------------------------------------------------------------

pub(crate) fn user() -> Result<User> {
    let mut token: HANDLE = null_mut();
    // SAFETY: `token` lives for the call.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_READ, &raw mut token) })?;
    let token = Owned(token);
    let mut n = 0;
    // SAFETY: a null buffer: the call fails and gives the length that it needs.
    unsafe { GetUserProfileDirectoryW(token.0, null_mut(), &raw mut n) };
    let mut home = vec![0u16; n as usize];
    // SAFETY: `home` and `n` live for the call, and `n` is the length of `home`.
    check(unsafe { GetUserProfileDirectoryW(token.0, home.as_mut_ptr(), &raw mut n) })?;
    let mut name = [0u16; 257];
    let mut n = name.len() as u32;
    // SAFETY: as above.
    check(unsafe { GetUserNameW(name.as_mut_ptr(), &raw mut n) })?;
    Ok(User {
        uid: -1,
        gid: -1,
        name: text(&name).into_bytes(),
        home: text(&home).into_bytes(),
        shell: None,
    })
}

/// The classes of Windows and the nice values that libuv gives them.
const CLASSES: [(i32, u32); 6] = [
    (-20, REALTIME_PRIORITY_CLASS),
    (-14, HIGH_PRIORITY_CLASS),
    (-7, ABOVE_NORMAL_PRIORITY_CLASS),
    (0, NORMAL_PRIORITY_CLASS),
    (10, BELOW_NORMAL_PRIORITY_CLASS),
    (19, IDLE_PRIORITY_CLASS),
];

fn process(pid: i32, access: u32) -> Result<Owned> {
    let pid = if pid == 0 {
        std::process::id()
    } else {
        pid.cast_unsigned()
    };
    // SAFETY: the call takes numbers.
    let h = unsafe { OpenProcess(access, 0, pid) };
    if h.is_null() {
        // (no such process)
        let e = Error::last_os_error();
        let gone = e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32);
        return Err(if gone { ErrorKind::NotFound.into() } else { e });
    }
    Ok(Owned(h))
}

pub(crate) fn priority(pid: i32) -> Result<i32> {
    let p = process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    // SAFETY: the handle is open and has the right to ask.
    let class = unsafe { GetPriorityClass(p.0) };
    check(class.cast_signed())?;
    Ok(CLASSES.iter().find(|c| c.1 == class).map_or(19, |c| c.0))
}

pub(crate) fn set_priority(pid: i32, priority: i32) -> Result<()> {
    if !(-20..=19).contains(&priority) {
        return Err(Error::from(ErrorKind::InvalidInput));
    }
    // The last class whose value is not above `priority`.
    let class = CLASSES.iter().rfind(|c| c.0 <= priority);
    let class = class.map_or(IDLE_PRIORITY_CLASS, |c| c.1);
    let p = process(pid, PROCESS_SET_INFORMATION)?;
    // SAFETY: the handle is open and has the right to set.
    check(unsafe { SetPriorityClass(p.0, class) })
}

// ---- this process --------------------------------------------------------------------------------

/// Microseconds; as libuv, exact only to 1 ms.
fn us(t: FILETIME) -> u64 {
    let v = u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    v / 10_000 * 1000
}

pub(crate) fn usage() -> Result<Usage> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut start, mut end, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the 4 results live for the call.
    check(unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &raw mut start,
            &raw mut end,
            &raw mut kernel,
            &raw mut user,
        )
    })?;
    // SAFETY: the struct has only numbers: zeros are a valid value.
    let mut io: IO_COUNTERS = unsafe { zeroed() };
    // SAFETY: `io` lives for the call.
    check(unsafe { GetProcessIoCounters(GetCurrentProcess(), &raw mut io) })?;
    let m = memory_counters()?;
    Ok(Usage {
        user_us: us(user),
        system_us: us(kernel),
        max_rss_kib: m.PeakWorkingSetSize as u64 / 1024,
        major_faults: u64::from(m.PageFaultCount),
        fs_reads: io.ReadOperationCount,
        fs_writes: io.WriteOperationCount,
        ..Usage::default()
    })
}

pub(crate) fn thread_time() -> Result<(u64, u64)> {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut start, mut end, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the 4 results live for the call.
    check(unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &raw mut start,
            &raw mut end,
            &raw mut kernel,
            &raw mut user,
        )
    })?;
    Ok((us(user), us(kernel)))
}

/// The C library of Windows keeps the mask, and knows only the 2 bits "read" and "write" of the owner; new
/// files do not use it (as node there: `process.umask()` is 0).
pub(crate) fn umask(mask: Option<u32>) -> u32 {
    unsafe extern "C" {
        fn _umask(mode: i32) -> i32;
    }
    // (another thread would see the 0 of a read)
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the function takes a number and gives the one before; it uses no memory of the caller.
    let set = |m: u32| unsafe { _umask(m.cast_signed()) }.cast_unsigned();
    match mask {
        Some(m) => set(m & 0o600),
        // (there is no call that only reads it: node does the same)
        None => {
            let old = set(0);
            set(old);
            old
        }
    }
}

pub(crate) fn parent_pid() -> i64 {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: the call takes numbers.
    let h = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if h == INVALID_HANDLE_VALUE {
        return -1;
    }
    let h = Owned(h);
    // SAFETY: the struct has only numbers: zeros are a valid value.
    let mut e: PROCESSENTRY32W = unsafe { zeroed() };
    e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: `e` lives for the calls and says its size.
    let mut more = unsafe { Process32FirstW(h.0, &raw mut e) };
    while more != 0 {
        if e.th32ProcessID == std::process::id() {
            return i64::from(e.th32ParentProcessID);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(h.0, &raw mut e) };
    }
    -1
}

pub(crate) fn shared_objects() -> Vec<String> {
    let mut list: Vec<HMODULE> = vec![null_mut(); 256];
    loop {
        let size = (list.len() * size_of::<HMODULE>()) as u32;
        let mut need = 0;
        // SAFETY: `list` and `need` live for the call, and `size` is the size of `list` in bytes.
        let r = unsafe {
            K32EnumProcessModules(GetCurrentProcess(), list.as_mut_ptr(), size, &raw mut need)
        };
        if r == 0 {
            return Vec::new();
        }
        list.resize(need as usize / size_of::<HMODULE>(), null_mut());
        if need <= size {
            break;
        }
    }
    let name = |m: &HMODULE| {
        let mut buf = vec![0u16; 1024];
        // SAFETY: the call writes at most the length of `buf`; a library that is gone gives 0.
        let n = unsafe { GetModuleFileNameW(*m, buf.as_mut_ptr(), buf.len() as u32) };
        (n != 0).then(|| text(&buf))
    };
    list.iter().filter_map(name).collect()
}

pub(crate) fn glibc_version() -> Option<String> {
    None
}

pub(crate) fn limits() -> Vec<crate::Limit> {
    Vec::new()
}

pub(crate) fn set_current_dir(dir: &std::path::Path) -> Result<()> {
    std::env::set_current_dir(dir)
}

pub(crate) fn set_title(title: &str) {
    let title = wide(title);
    // SAFETY: the text ends with a 0 and lives for the call. Without a console the call fails.
    unsafe { SetConsoleTitleW(title.as_ptr()) };
}

/// Nothing: only glibc needs it.
pub(crate) fn return_big_blocks() {}

pub(crate) fn exit_now(status: i32) -> ! {
    reset_ttys();
    // SAFETY: the handle of this process needs no close and has every right; the call takes numbers.
    unsafe { TerminateProcess(GetCurrentProcess(), status.cast_unsigned()) };
    // (it only comes back if the process could not be ended)
    std::process::abort()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        let v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert_eq!(netmask(v4, 8).to_string(), "255.0.0.0");
        assert_eq!(netmask(v4, 0).to_string(), "0.0.0.0");
        assert_eq!(netmask(v4, 32).to_string(), "255.255.255.255");
        assert_eq!(
            netmask(IpAddr::V6(Ipv6Addr::LOCALHOST), 64).to_string(),
            "ffff:ffff:ffff:ffff::"
        );
    }

    /// The program that gave us a pipe can have bound it to its completion port: the end of a call of ours must not
    /// come there.
    #[test]
    fn a_call_on_a_pipe_tells_a_completion_port_nothing() {
        use std::process::{Command, Stdio};
        use windows_sys::Win32::System::IO::{CreateIoCompletionPort, GetQueuedCompletionStatus};
        // (the own ends of std take overlapped calls; `sort` gives back what it got)
        let mut child = Command::new("sort")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let (to, from) = (stdin.as_raw_handle(), stdout.as_raw_handle());
        // SAFETY: the 2 handles are open, and no call runs on them. The first call makes the port.
        let port = Owned(unsafe { CreateIoCompletionPort(to, null_mut(), 0, 0) });
        assert!(!port.0.is_null(), "{}", Error::last_os_error());
        // SAFETY: as above, and the port is open.
        let bound = unsafe { CreateIoCompletionPort(from, port.0, 0, 0) };
        assert_eq!(bound, port.0, "{}", Error::last_os_error());

        assert_eq!(write_pipe(to, b"x\r\n").unwrap(), 3);
        drop(stdin);
        assert!(read_pipe(from, &mut [0; 9]).unwrap() > 0);
        assert!(child.wait().unwrap().success());
        let (mut n, mut key, mut state) = (0, 0, null_mut());
        // SAFETY: the port is open, and the 3 places live for the call, which does not wait.
        let r = unsafe {
            GetQueuedCompletionStatus(port.0, &raw mut n, &raw mut key, &raw mut state, 0)
        };
        assert!(r == 0 && state.is_null(), "a call of {n} bytes is there");
    }
}
