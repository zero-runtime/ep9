//! Windows: a child of `std::process`.

use std::io::{Error, Result};
use std::os::windows::io::{AsHandle as _, AsRawHandle as _, OwnedHandle, RawHandle};
use std::process::ExitStatus;

use windows_sys::Win32::Foundation::{
    HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{
    GetStartupInfoW, INFINITE, STARTUPINFOW, WaitForSingleObject,
};

pub(super) type Watch = OwnedHandle;

#[derive(Debug)]
pub(super) struct Child(std::process::Child);

impl From<std::process::Child> for super::Started {
    fn from(mut child: std::process::Child) -> super::Started {
        super::Started {
            pipes: [
                child.stdin.take().map(OwnedHandle::from),
                child.stdout.take().map(OwnedHandle::from),
                child.stderr.take().map(OwnedHandle::from),
            ],
            child: super::Child(Child(child)),
        }
    }
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.0.id()
    }

    pub(super) fn kill(&mut self, signal: i32) -> Result<()> {
        match signal {
            0 => Ok(()),
            _ => self.0.kill(),
        }
    }

    pub(super) fn try_end(&mut self) -> Result<Option<ExitStatus>> {
        self.0.try_wait()
    }

    pub(super) fn wait(&mut self) -> Result<ExitStatus> {
        self.0.wait()
    }

    pub(super) fn watch(&self) -> Result<Watch> {
        self.0.as_handle().try_clone_to_owned()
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
    let mut all = startup_handles();
    all.push(std::io::stdin().as_raw_handle());
    all.push(std::io::stdout().as_raw_handle());
    all.push(std::io::stderr().as_raw_handle());
    for handle in all {
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            continue;
        }
        // SAFETY: the call reads no memory, and a value that is no open handle is an error. The flag
        // changes nothing in this process. (An error: that handle stays as it is, as in libuv.)
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// The handles of the descriptors that the parent gave with the C runtime's form (node and libuv do):
/// a count of 4 bytes, a byte of flags for each, then the handles.
fn startup_handles() -> Vec<RawHandle> {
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
    if count > 255 || size < COUNT + count * (1 + HANDLE) {
        return Vec::new();
    }
    let handles = rest.get(count..).unwrap_or_default();
    let handles = handles.as_chunks::<HANDLE>().0.iter().take(count);
    handles
        .map(|h| std::ptr::with_exposed_provenance_mut(usize::from_le_bytes(*h)))
        .collect()
}
