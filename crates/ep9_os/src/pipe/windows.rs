//! Windows.

use std::io::{Error, ErrorKind, Result};
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::ptr::null;
use std::sync::{Arc, Weak};

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, WAIT_FAILED, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

/// A new event, which stays on until a call resets it.
pub(crate) fn event() -> Result<OwnedHandle> {
    // SAFETY: the 2 pointers may be null: no access rules and no name.
    let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
    if handle.is_null() {
        return Err(Error::last_os_error());
    }
    // SAFETY: the call gave this handle to nobody else.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

#[derive(Debug)]
pub(super) struct Bell(OwnedHandle);

impl Bell {
    pub(super) fn new() -> Result<Bell> {
        event().map(Bell)
    }

    pub(super) fn ring(&self) {
        // SAFETY: the event is open.
        unsafe { SetEvent(self.0.as_raw_handle()) };
    }

    pub(super) fn raw(&self) -> *mut std::ffi::c_void {
        self.0.as_raw_handle()
    }
}

/// The end of a pipe with at most one call on it.
#[derive(Debug)]
struct Calls {
    end: Arc<OwnedHandle>,
    event: Arc<OwnedHandle>,
    /// A box. The system writes to it while `runs`.
    state: *mut OVERLAPPED,
    runs: bool,
    rang: bool,
}

// SAFETY: `state` is a box that only this value has, and a call can end on another thread than the one that
// started it.
unsafe impl Send for Calls {}

impl Calls {
    fn new(end: OwnedHandle) -> Result<Calls> {
        Ok(Calls {
            end: Arc::new(end),
            event: Arc::new(event()?),
            state: Box::into_raw(Box::default()),
            runs: false,
            rang: false,
        })
    }

    /// Starts a call: `call` gets the handle and the state. False: it goes on, and [`Calls::result`] ends it.
    fn start(
        &mut self,
        call: impl FnOnce(*mut std::ffi::c_void, *mut OVERLAPPED) -> i32,
    ) -> Result<bool> {
        if self.runs {
            return Err(ErrorKind::ResourceBusy.into());
        }
        let fresh = OVERLAPPED {
            hEvent: self.event.as_raw_handle(),
            ..OVERLAPPED::default()
        };
        // SAFETY: no call runs, so the box is ours alone.
        unsafe { self.state.write(fresh) };
        if call(self.end.as_raw_handle(), self.state) != 0 {
            self.runs = true;
            return Ok(true);
        }
        let e = Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_IO_PENDING.cast_signed()) {
            self.runs = true;
            return Ok(false);
        }
        Err(e)
    }

    /// Waits for the end of the call that runs; false: the bell.
    fn wait(&mut self, bell: &Bell) -> Result<bool> {
        let both = [self.event.as_raw_handle(), bell.0.as_raw_handle()];
        // SAFETY: the 2 handles are open for the whole call, and the list has 2 of them.
        let r = unsafe {
            if self.rang {
                WaitForSingleObject(both[0], super::AFTER_THE_BELL)
            } else {
                WaitForMultipleObjects(2, both.as_ptr(), 0, INFINITE)
            }
        };
        if r == WAIT_FAILED {
            return Err(Error::last_os_error());
        }
        self.rang |= r != WAIT_OBJECT_0;
        Ok(r == WAIT_OBJECT_0)
    }

    fn cancel(&self) {
        // SAFETY: the handle is open, and `state` is that of its call. (An error: it has ended.)
        unsafe { CancelIoEx(self.end.as_raw_handle(), self.state) };
    }

    /// The count of bytes of the call, which has ended or ends now: from here on the system does not use
    /// its memory.
    fn result(&mut self) -> Result<usize> {
        let mut count = 0;
        // SAFETY: `state` is that of the last call of this handle, with an event of its own.
        let r =
            unsafe { GetOverlappedResult(self.end.as_raw_handle(), self.state, &raw mut count, 1) };
        self.runs = false;
        match r {
            0 => Err(Error::last_os_error()),
            _ => Ok(count as usize),
        }
    }
}

impl Drop for Calls {
    fn drop(&mut self) {
        if self.runs {
            self.cancel();
            let _ = self.result();
        }
        // SAFETY: a box of this value; no call runs any more.
        drop(unsafe { Box::from_raw(self.state) });
    }
}

#[derive(Debug)]
pub(super) struct Reader(Calls);

impl Reader {
    pub(super) fn new(end: OwnedHandle) -> Result<Reader> {
        Calls::new(end).map(Reader)
    }

    pub(super) fn probe(&self) -> ReadProbe {
        ReadProbe(Arc::downgrade(&self.0.end))
    }

    pub(super) fn read(&mut self, buf: &mut [u8], bell: &Bell) -> Result<Option<usize>> {
        let calls = &mut self.0;
        let (to, len) = (buf.as_mut_ptr(), buf.len());
        let len = u32::try_from(len).unwrap_or(u32::MAX);
        let r = calls.start(|end, state| {
            // SAFETY: the pointer and the length are those of `buf`, and this function comes back only
            // after the end of the call. The count of bytes comes with `state`.
            unsafe { ReadFile(end, to, len, std::ptr::null_mut(), state) }
        });
        let r = r.and_then(|done| {
            let ready = if done { Ok(true) } else { calls.wait(bell) };
            if !matches!(ready, Ok(true)) {
                calls.cancel();
            }
            let count = calls.result();
            ready.and(count)
        });
        match r {
            Ok(count) => Ok(Some(count)),
            Err(e) => match e.raw_os_error().map(i32::cast_unsigned) {
                Some(ERROR_OPERATION_ABORTED) => Ok(None),
                Some(ERROR_BROKEN_PIPE) => Ok(Some(0)),
                _ => Err(e),
            },
        }
    }
}

#[derive(Debug)]
pub(super) struct ReadProbe(Weak<OwnedHandle>);

impl ReadProbe {
    pub(super) fn has_ready(&self) -> bool {
        let Some(end) = self.0.upgrade() else {
            return false;
        };
        let mut avail = 0u32;
        // SAFETY: `end` is open for the call, and `avail` is a valid out pointer. No wait.
        let ok = unsafe {
            PeekNamedPipe(
                end.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &raw mut avail,
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            avail > 0
        } else {
            Error::last_os_error()
                .raw_os_error()
                .map(i32::cast_unsigned)
                == Some(ERROR_BROKEN_PIPE)
        }
    }
}

#[derive(Debug)]
pub(super) struct Probe(Weak<OwnedHandle>);

impl Probe {
    pub(super) fn ends(&self) -> bool {
        // SAFETY: the event is open for the call. No wait.
        let set = |e: Arc<OwnedHandle>| unsafe { WaitForSingleObject(e.as_raw_handle(), 0) };
        self.0.upgrade().map(set) == Some(WAIT_OBJECT_0)
    }
}

/// (the drop of `calls` comes first: then the system does not use `bytes` any more)
#[derive(Debug)]
pub(super) struct Writer {
    calls: Calls,
    bytes: Vec<u8>,
    /// How many of them are out.
    done: usize,
}

impl Writer {
    pub(super) fn new(end: OwnedHandle) -> Result<Writer> {
        Ok(Writer {
            calls: Calls::new(end)?,
            bytes: Vec::new(),
            done: 0,
        })
    }

    pub(super) fn probe(&self) -> Probe {
        Probe(Arc::downgrade(&self.calls.event))
    }

    pub(super) fn start(&mut self, bytes: Vec<u8>) -> Result<bool> {
        if self.calls.runs {
            return Err(ErrorKind::ResourceBusy.into());
        }
        (self.bytes, self.done) = (bytes, 0);
        self.push()
    }

    /// Writes until all is out (true) or a call goes on.
    fn push(&mut self) -> Result<bool> {
        loop {
            let rest = self.bytes.get(self.done..).unwrap_or_default();
            if rest.is_empty() {
                self.bytes = Vec::new();
                return Ok(true);
            }
            let len = u32::try_from(rest.len()).unwrap_or(1 << 30);
            let done = self.calls.start(|end, state| {
                // SAFETY: the pointer and the length are a part of `bytes`, which stays as it is until the
                // end of the call: `finish` takes its result, or the drop of `calls` ends it.
                unsafe { WriteFile(end, rest.as_ptr(), len, std::ptr::null_mut(), state) }
            })?;
            if !done {
                return Ok(false);
            }
            self.done += self.calls.result()?;
        }
    }

    pub(super) fn finish(&mut self, bell: &Bell) -> Result<Option<()>> {
        loop {
            if self.calls.runs {
                if !self.calls.wait(bell)? {
                    return Ok(None);
                }
                self.done += self.calls.result()?;
            }
            if self.push()? {
                return Ok(Some(()));
            }
        }
    }
}
